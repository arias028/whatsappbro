use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot};
use whatsapp_rust::features::PresencePolicy;
use whatsapp_rust::pair::NATIVE_CAMERA_DEEP_LINK_PREFIX;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::{Client, Jid, SendOptions};
use whatsapp_rust::send::{PinDuration, RevokeType};
use whatsapp_rust::wacore::store::DevicePropsOverride;

use super::super::{
    Command, Event, GroupEdit, LinkStatus, MessageRemovalOutcome, Refusal, SendTurn, Unsent, Waker,
    read_sync::ReadSync,
};
use super::*;
use crate::app::PAGE;
use crate::archive::Archive;
use crate::model::UploadGate;
use crate::model::{
    ATTACHMENT_DOWNLOAD_LIMIT, Chat, ChatId, ChatKind, Contact, Content, Delivery, Gif, GifError,
    GifPage, LIVE_LOCATION_LIMIT, LinkPreview, Media, MentionRef, Message, Quoted, Reaction,
};
use crate::paths::AccountDirs;
use crate::privacy::{self, PrivacyChoice, PrivacyKind};

impl Worker {
    pub(super) async fn handle_command(&mut self, command: Command) {
        let destination = match &command {
            Command::SendText { chat, .. }
            | Command::ReplyInteractive { chat, .. }
            | Command::SendVoice { chat, .. }
            | Command::SendFiles { chat, .. }
            | Command::SendImage { chat, .. }
            | Command::SendSticker { chat, .. }
            | Command::SendGif { chat, .. }
            | Command::SendLocation { chat, .. }
            | Command::CreatePoll { chat, .. } => Some(chat),
            // A batch goes to every recipient or to none of them.
            Command::Forward { to_chats, .. } => to_chats
                .iter()
                .find(|chat| !self.forward_writable(chat))
                .or_else(|| to_chats.first()),
            Command::React { chat, .. }
            | Command::VotePoll { chat, .. }
            | Command::EditText { chat, .. }
            | Command::SendStickerPack { chat, .. }
            | Command::StickerMade {
                chat: Some(chat), ..
            } if self.blocklist.contains(&self.canonical_str(chat)) => Some(chat),
            _ => None,
        };
        let writable = |chat: &str| match &command {
            Command::Forward { .. } => self.forward_writable(chat),
            _ => self.destination_writable(chat),
        };
        if let Some(chat) = destination
            && !writable(chat)
        {
            if self.blocklist.contains(&self.canonical_str(chat)) {
                self.refuse_blocked(command);
                return;
            }
            let error = "This conversation is read-only in WhatsappBro".to_owned();
            if matches!(&command, Command::CreatePoll { .. }) {
                self.emit(Event::PollCreated {
                    chat: chat.clone(),
                    error: Some(error),
                });
            } else {
                self.emit(Event::Error(error));
            }
            return;
        }
        match command {
            Command::FetchBlocklist => self.fetch_blocklist(),
            Command::SetBlocked { chat, blocked } => self.set_blocked(chat, blocked),
            Command::BlocklistFetched { generation, result } => {
                self.blocklist_fetched(generation, result).await
            }
            Command::BlockedSet {
                generation,
                chat,
                blocked,
                result,
            } => self.blocked_set(generation, chat, blocked, result),
            Command::StartCall {
                chat,
                video,
                generation,
                cancel,
            } => self.start_call(chat, video, generation, cancel).await,
            Command::JoinCallLink {
                token,
                video,
                generation,
                cancel,
            } => self.join_call_link(token, video, generation, cancel).await,
            Command::AnswerCall => self.answer_call().await,
            Command::DeclineCall => self.decline_call().await,
            Command::HangupCall => self.hangup_call().await,
            Command::SetCallMuted(muted) => self.set_call_muted(muted).await,
            Command::SetCallCamera(on) => self.set_call_camera(on).await,
            Command::SetCallMicrophone(device) => self.set_call_microphone(device),
            Command::SetCallSpeaker(device) => self.set_call_speaker(device),
            Command::SetCallCameraDevice(device) => self.set_call_camera_device(device).await,
            Command::RefreshCallDevices => {
                self.emit_call_devices().await;
            }
            Command::LoadCallLog => self.emit_call_log(),
            Command::RefreshPoll { chat, message } => self.refresh_poll(chat, message),
            Command::PollHistoryFailed {
                chat,
                message,
                requested,
            } => {
                self.poll_history
                    .fail(&chat, &message, requested, Instant::now());
                self.emit_message(&chat, &message);
                self.pump_poll_history();
            }
            Command::CreatePoll { chat, draft } => self.create_poll(chat, draft),
            Command::PollCreated {
                chat,
                draft,
                result,
            } => self.poll_created(chat, draft, result),
            Command::VotePoll {
                chat,
                message,
                choices,
            } => self.vote_poll(chat, message, choices),
            Command::PollVoted {
                chat,
                message,
                choices,
                at,
                result,
            } => self.poll_voted(chat, message, choices, at, result),
            Command::PollDecoded { vote, choices } => self.poll_decoded(vote, choices),
            Command::SendText {
                chat,
                text,
                quoting,
                mentions,
                preview,
            } => self.send_text(chat, text, quoting, mentions, preview),
            Command::FetchLinkPreview { url } => self.fetch_link_preview(url),
            Command::SendLocation {
                chat,
                latitude,
                longitude,
                quoting,
            } => self.send_location(chat, latitude, longitude, quoting),
            Command::ReplyInteractive {
                chat,
                message,
                button,
                choice,
            } => {
                self.reply_interactive(chat, message, button, choice);
            }
            Command::Forward {
                from_chat,
                messages,
                to_chats,
            } => self.forward_to_chats(from_chat, messages, to_chats),
            Command::ForwardLimit {
                from_chat,
                messages,
            } => {
                let limit = self.forward_limit(&from_chat, &messages);
                self.emit(Event::ForwardLimit {
                    from_chat,
                    messages,
                    limit,
                });
            }
            // Stores the open chat's unsent text, or clears it when empty.
            Command::SaveDraft { chat, text } => {
                let at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_secs() as i64)
                    .unwrap_or_default();
                if let Err(error) = self.archive.set_draft(&chat, &text, at) {
                    eprintln!("draft not stored: {error}");
                }
            }
            Command::Composing { chat, composing } => {
                let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
                    return;
                };
                tokio::spawn(async move {
                    let result = if composing {
                        client.chatstate().send_composing(&jid).await
                    } else {
                        client.chatstate().send_paused(&jid).await
                    };
                    if let Err(error) = result {
                        log::debug!("chat state not sent: {error}");
                    }
                });
            }
            Command::MarkRead { chat, receipts } => self.mark_read(chat, receipts),
            Command::MarkUnread(chat) => match self.archive.mark_unread(&chat) {
                Ok(marked) => {
                    self.emit_chat(&chat);
                    if marked {
                        self.pump_read_sync();
                    }
                }
                Err(error) => self.emit(Event::Error(error.to_string())),
            },
            Command::WatchReceipts(watch) => {
                self.receipts_watch = watch;
                self.emit_receipts();
            }
            Command::ReadSyncFinished {
                chat,
                through,
                success,
            } => {
                if !self
                    .read_sync
                    .finish(&chat, through, success, Instant::now())
                {
                    return;
                }
                if success {
                    let _ = self.archive.finish_read_sync(&chat, through);
                    self.pump_read_sync();
                }
            }
            Command::UnreadSyncFinished {
                chat,
                marked_at,
                success,
            } => {
                if !self
                    .read_sync
                    .finish_unread(&chat, marked_at, success, Instant::now())
                {
                    return;
                }
                if success {
                    let _ = self.archive.finish_unread_sync(&chat, marked_at);
                    self.pump_read_sync();
                }
            }
            Command::LoadChat { chat, before } => self.load_chat(chat, before),
            Command::SetChatExportAllowed(allowed) => {
                self.chat_export.allowed = allowed;
                if !allowed {
                    self.stop_chat_export().await;
                }
            }
            Command::ExportChat {
                request,
                chat,
                include_media,
            } => self.begin_chat_export(request, chat, include_media).await,
            Command::CancelChatExport => self.stop_chat_export().await,
            Command::ChatExportTarget {
                request,
                include_media,
                target,
            } => self.chat_export_target(request, include_media, target),
            Command::ChatExportProgress { request, counts } => {
                self.chat_export_progress(request, counts)
            }
            Command::ChatExportFinished { request, result } => {
                self.chat_export_finished(request, result)
            }
            Command::LoadPins(chat) => self.emit_pins(&chat),
            Command::FetchOlder { chat, explicit } => {
                let _ = self.fetch_older(chat, explicit, false);
            }
            Command::ReloadHistory { chat, message } => self.reload_history(chat, message),
            Command::SetHistoryPrefetch { on, focused } => {
                self.prefetch.configure(on, focused);
            }
            Command::LoadUntil { chat, id, before } => self.load_until(chat, id, before),
            Command::SearchMessages { query } => self.search_messages(query),
            Command::SearchChatMessages {
                chat,
                query,
                from,
                until,
            } => self.search_chat_messages(chat, query, from, until),
            Command::LoadStarred => self.emit_starred(),
            Command::SetStar {
                chat,
                message,
                starred,
            } => self.set_star(chat, message, starred),
            Command::Starred {
                chat,
                message,
                starred,
                generation,
                session,
                result,
            } => {
                if self.star_session != session
                    || self
                        .star_generation
                        .get(&(chat.clone(), message.clone()))
                        .copied()
                        != Some(generation)
                {
                    return;
                }
                if let Err(error) = &result {
                    self.emit(Event::Error(error.clone()));
                } else {
                    // Only a confirmed star reaches the archive, so the list
                    // never claims something WhatsApp refused. The time is the
                    // moment of this answer: an older phone event cannot undo it.
                    let written =
                        self.archive
                            .set_star(&chat, &message, starred, crate::util::now(), false);
                    match written {
                        Ok(true) => self.emit(Event::StarChanged {
                            chat,
                            message,
                            starred,
                            local: true,
                        }),
                        Ok(false) => {}
                        Err(error) => self.emit(Event::Error(error.to_string())),
                    }
                }
            }
            Command::ListChatShared { chat, request } => self.load_chat_media(chat, request),
            Command::EnsureChat { chat, name } => {
                let is_new = self.archive.chat(&chat).ok().flatten().is_none();
                if let Err(error) = self.archive.ensure_chat(&chat, &name) {
                    log::warn!("could not create the chat: {error}");
                } else if is_new
                    && ChatKind::from_id(&chat) == ChatKind::Direct
                    && let Some(expiration) = self.default_ephemeral_expiration()
                {
                    let timestamp = self
                        .archive
                        .meta("default_ephemeral_setting_timestamp")
                        .ok()
                        .flatten()
                        .and_then(|value| value.parse().ok())
                        .unwrap_or_default();
                    let _ = self.archive.set_ephemeral(&chat, expiration, timestamp);
                }
            }
            Command::Download {
                manual,
                card,
                chat,
                message,
            } => self.download_media(chat, message, card, manual),
            Command::FetchAvatar { id, full } => self.fetch_avatar(id, full),
            Command::LoadChatMedia { chat, around } => self.emit_chat_media(chat, around),
            Command::EditText {
                chat,
                id,
                text,
                mentions,
            } => self.edit_text(chat, id, text, mentions),
            Command::EditSettled {
                chat,
                id,
                generation,
                accepted,
            } => self.edit_settled(chat, id, generation, accepted),
            Command::Revoke { chat, id } => self.revoke(chat, id),
            Command::DeleteLocal { chat, id } => {
                self.delete_message_for_me(chat, id);
            }
            Command::MessageDeletedForMe {
                generation,
                chat,
                id,
                outcome,
            } => {
                if generation != self.privacy_generation {
                    return;
                }
                self.message_removals_in_flight
                    .remove(&(chat.clone(), id.clone()));
                match outcome {
                    MessageRemovalOutcome::Accepted => {
                        self.delete_message_here(&chat, &id);
                    }
                    MessageRemovalOutcome::Uncertain => self.emit(Event::Error(
                        "Could not confirm the deletion. It will be retried after reconnecting"
                            .into(),
                    )),
                }
            }
            Command::PickFiles { chat, documents } => {
                let commands = self.commands.clone();
                tokio::task::spawn_blocking(move || {
                    let paths = rfd::FileDialog::new()
                        .set_title("Send to WhatsApp")
                        .pick_files()
                        .unwrap_or_default();
                    let _ = commands.send(Command::Picked {
                        chat,
                        paths,
                        documents,
                    });
                });
            }
            Command::LoadStorageStats { token } => self.measure_storage(token, false),
            Command::ClearMediaCache { token } => self.measure_storage(token, true),
            Command::StorageMeasured {
                stats,
                token,
                cleared,
            } => {
                if cleared {
                    // The archive forgets the files that are gone, so they
                    // download again instead of drawing as broken.
                    self.relocate_media();
                }
                self.emit(Event::StorageStats {
                    stats,
                    token,
                    cleared,
                });
            }
            Command::Picked {
                chat,
                paths,
                documents,
            } => self.emit(Event::Picked {
                chat,
                paths,
                documents,
            }),
            Command::SendFiles {
                chat,
                paths,
                documents,
                view_once,
                caption,
                mentions,
                quoting,
            } => {
                self.send_files(
                    chat,
                    paths,
                    FileSendOptions {
                        documents,
                        view_once,
                    },
                    caption,
                    mentions,
                    quoting,
                );
            }
            Command::SendImage {
                chat,
                width,
                height,
                rgba,
                view_once,
                caption,
                mentions,
                quoting,
            } => self.send_pasted_image(
                chat, width, height, rgba, view_once, caption, mentions, quoting,
            ),
            Command::Outbound {
                chat,
                row,
                raw,
                turn,
            } => self.outbound(chat, *row, raw, turn),
            Command::SendSticker {
                chat,
                path,
                quoting,
            } => self.send_sticker(chat, path, quoting),
            Command::SaveSticker { path } => self.favorite_sticker(&path),
            Command::RemoveRecentSticker { path } => self.remove_recent_sticker(&path),
            Command::ForgetSticker { path } => self.unfavorite_sticker(&path),
            Command::FavoritePushed {
                hash,
                updated_at,
                result,
            } => self.favorite_pushed(&hash, updated_at, result),
            Command::FavoritesPushed => self.favorites_pushed(),
            Command::FavoriteFetched { hash, result } => self.favorite_fetched(&hash, result),
            Command::FavoritesRecovered { complete } => self.favorites_recovered(complete),
            Command::FirstNamesRecovered { complete } => self.first_names_recovered(complete),
            Command::StarsRecovered { complete } => self.stars_recovered(complete),
            Command::ImportStickerUrl { url } => {
                let commands = self.commands.clone();
                let packs = self.packs_dir();
                tokio::task::spawn_blocking(move || {
                    let result = super::super::sticker_import::import_signal_pack(&url, &packs);
                    let _ = commands.send(Command::StickerPackImported { result });
                });
            }
            Command::SetProxy(setting) => {
                crate::proxy::configure(&setting);
                // Reconnect so the WhatsApp connection uses the new route.
                if self.handle.is_some() {
                    self.stop_bot().await;
                    self.start_bot().await;
                }
            }
            Command::SetDownloadFolder(folder) => {
                // Interrupted downloads leave hidden staging files behind.
                if let Some(folder) = &folder
                    && self.cleaned_download_folders.insert(folder.clone())
                {
                    discard_attachment_staging(folder);
                    download_folders::discard_staging(folder, &self.dirs.id, self.me_pn.as_deref());
                }
                self.download_folder = folder;
            }
            Command::SetKeepChatsArchived(keep) => self.keep_chats_archived = keep,
            Command::Resumed => self.resumed(),
            Command::SetChatSound { chat, sound } => {
                let _ = self.archive.set_notification_sound(&chat, sound.as_ref());
                self.emit_chat(&chat);
            }
            Command::SetChatVoiceSpeed { chat, speed } => {
                if let Err(error) = self.archive.set_voice_speed(&chat, speed) {
                    log::warn!("could not store the chat's voice speed: {error}");
                }
                self.emit_chat(&chat);
            }
            Command::PickChatSound(chat) => {
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Choose a notification sound")
                        .add_filter("Audio", &["wav", "mp3", "ogg", "oga"])
                        .pick_file()
                    {
                        let _ = events.send(Event::ChatSoundPicked { chat, path });
                        waker.wake();
                    }
                });
            }
            Command::PickDownloadFolder => {
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Choose a folder for downloads")
                        .pick_folder()
                    {
                        let _ = events.send(Event::DownloadFolderPicked(path));
                        waker.wake();
                    }
                });
            }
            Command::PickWallpaperImage => {
                let dirs = self.dirs.clone();
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    let Some(path) = rfd::FileDialog::new()
                        .set_title("Choose a wallpaper image")
                        .add_filter("Images", &["jpg", "jpeg", "png", "webp", "gif"])
                        .pick_file()
                    else {
                        return;
                    };
                    let result = crate::wallpaper::import(&path, &dirs.state);
                    let _ = events.send(Event::WallpaperImagePicked(result));
                    waker.wake();
                });
            }
            Command::RemoveWallpaperImage => crate::wallpaper::remove(&self.dirs.state),
            Command::SetProfile { name, about } => self.set_profile(name, about),
            Command::PickProfilePicture => {
                let commands = self.commands.clone();
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    let Some(path) = rfd::FileDialog::new()
                        .set_title("Choose a profile picture")
                        .add_filter("Images", &["jpg", "jpeg", "png", "webp", "gif"])
                        .pick_file()
                    else {
                        return;
                    };
                    match profile_picture_jpeg(&path) {
                        Ok(bytes) => {
                            let _ = commands.send(Command::SetProfilePicture(bytes));
                        }
                        Err(error) => {
                            let _ = events
                                .send(Event::Error(format!("Could not use this picture: {error}")));
                        }
                    }
                    waker.wake();
                });
            }
            Command::SetProfilePicture(bytes) => {
                let Some(client) = self.client.clone() else {
                    self.emit(Event::Error(
                        "Connect to WhatsApp to change your profile picture.".to_owned(),
                    ));
                    return;
                };
                let commands = self.commands.clone();
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::spawn(async move {
                    match client.profile().set_profile_picture(bytes).await {
                        Ok(_) => {
                            let _ = commands.send(Command::ProfileSaved {
                                name: None,
                                about: None,
                                picture: true,
                            });
                        }
                        Err(error) => {
                            let _ = events.send(Event::Error(format!(
                                "Could not change your profile picture: {error}"
                            )));
                        }
                    }
                    waker.wake();
                });
            }
            Command::SetGroupName { chat, name } => self.set_group_name(chat, name),
            Command::SetGroupDescription { chat, description } => {
                self.set_group_description(chat, description);
            }
            Command::GroupInviteLink { chat, reset } => self.group_invite_link(chat, reset),
            Command::AddGroupMembers { chat, members } => self.add_group_members(chat, members),
            Command::SetGroupPermission {
                chat,
                permission,
                members,
            } => self.set_group_permission(chat, permission, members),
            Command::ChangeGroupMember {
                chat,
                member,
                change,
            } => self.change_group_member(chat, member, change),
            Command::GroupManaged { chat, answer } => self.group_managed(chat, answer),
            Command::PickGroupPicture(chat) => {
                if !self.may_edit_group(&chat) {
                    return;
                }
                let commands = self.commands.clone();
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    let Some(path) = rfd::FileDialog::new()
                        .set_title("Choose a group photo")
                        .add_filter("Images", &["jpg", "jpeg", "png", "webp", "gif"])
                        .pick_file()
                    else {
                        return;
                    };
                    match profile_picture_jpeg(&path) {
                        Ok(jpeg) => {
                            let _ = commands.send(Command::SetGroupPicture {
                                chat,
                                jpeg: Some(jpeg),
                            });
                        }
                        Err(error) => {
                            let _ = events
                                .send(Event::Error(format!("Could not use this picture: {error}")));
                        }
                    }
                    waker.wake();
                });
            }
            Command::SetGroupPicture { chat, jpeg } => self.set_group_picture(chat, jpeg),
            Command::PickNewGroupPicture => self.pick_new_group_picture(),
            Command::CreateGroup {
                request,
                subject,
                members,
                picture,
            } => self.create_group(request, subject, members, picture),
            Command::GroupCreated {
                request,
                result,
                picture,
            } => self.group_created(request, result, picture),
            Command::GroupEdited {
                chat,
                edit,
                session,
                result,
            } => {
                // A completion from a departed session belongs to the account
                // that left; it must not clear the next one's state.
                if session == self.account_session {
                    self.group_edited(chat, edit, result);
                }
            }
            Command::SetDisappearingTimer { chat, seconds } => {
                self.set_disappearing_timer(chat, seconds)
            }
            Command::TimerSet {
                chat,
                session,
                seconds,
                result,
            } => self.timer_set(chat, session, seconds, result),
            Command::ProfileSaved {
                name,
                about,
                picture,
            } => {
                if let Some(name) = name {
                    let _ = self.archive.set_meta("me_name", &name);
                    self.me_name = Some(name);
                }
                if let Some(about) = about {
                    let _ = self.archive.set_meta("me_about", &about);
                    self.me_about = Some(about).filter(|about| !about.is_empty());
                }
                if picture {
                    let me = self.me();
                    let _ = std::fs::remove_file(self.avatar_file(&me, false));
                    let _ = std::fs::remove_file(self.avatar_file(&me, true));
                    self.fetch_avatar(me.clone(), false);
                    self.fetch_avatar(me, true);
                }
                self.emit(self.me_event());
            }
            Command::PickNotificationSound { mention } => {
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Choose a notification sound")
                        .add_filter("Audio", &["wav", "mp3", "ogg", "oga"])
                        .pick_file()
                    {
                        let _ = events.send(Event::NotificationSoundPicked { mention, path });
                        waker.wake();
                    }
                });
            }
            Command::SaveAttachmentAs { source, name } => {
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    let mut dialog = rfd::FileDialog::new()
                        .set_title("Save attachment")
                        .set_file_name(&name);
                    if let Some(downloads) = directories::UserDirs::new()
                        .and_then(|dirs| dirs.download_dir().map(Path::to_path_buf))
                    {
                        dialog = dialog.set_directory(downloads);
                    }
                    // Cancelling the dialog saves nothing and says nothing.
                    let Some(target) = dialog.save_file() else {
                        return;
                    };
                    let event = match std::fs::copy(&source, &target) {
                        Ok(_) => Event::Info(format!(
                            "Saved {}",
                            target.file_name().map_or_else(
                                || name.clone(),
                                |name| name.to_string_lossy().into_owned()
                            )
                        )),
                        Err(error) => {
                            Event::Error(format!("Could not save the attachment: {error}"))
                        }
                    };
                    let _ = events.send(event);
                    waker.wake();
                });
            }
            Command::AttachmentMissing {
                chat,
                message,
                card,
                path,
            } => self.attachment_missing(&chat, &message, card, &path),
            Command::OpenLog(path) => {
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    if let Err(error) = crate::opener::open_or_reveal(&path) {
                        let _ = events.send(Event::Error(error));
                        waker.wake();
                    }
                });
            }
            Command::SaveAttachments { files } => {
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    let mut dialog = rfd::FileDialog::new().set_title("Save album");
                    if let Some(downloads) = directories::UserDirs::new()
                        .and_then(|dirs| dirs.download_dir().map(Path::to_path_buf))
                    {
                        dialog = dialog.set_directory(downloads);
                    }
                    let Some(folder) = dialog.pick_folder() else {
                        return;
                    };
                    let mut saved = 0usize;
                    let mut failed = Vec::new();
                    for (source, name) in files {
                        match save_album_copy(&source, &folder, &name) {
                            Ok(_) => saved += 1,
                            Err(error) => failed.push(format!("{name}: {error}")),
                        }
                    }
                    let event = if failed.is_empty() {
                        Event::Info(format!("Saved {saved} album attachments"))
                    } else {
                        Event::Error(format!(
                            "Saved {saved} album attachments; {} could not be saved: {}",
                            failed.len(),
                            failed.join("; ")
                        ))
                    };
                    let _ = events.send(event);
                    waker.wake();
                });
            }
            Command::PrepareClipboardImage(path) => {
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    let result = image::open(&path)
                        .map_err(|error| error.to_string())
                        .map(|img| {
                            let rgba = img.to_rgba8();
                            let (width, height) = rgba.dimensions();
                            crate::model::DecodedImage {
                                width: width as usize,
                                height: height as usize,
                                bytes: rgba.into_raw(),
                            }
                        });
                    let _ = events.send(Event::ClipboardImage(result));
                    waker.wake();
                });
            }
            Command::PickStickerPicture => {
                let commands = self.commands.clone();
                tokio::task::spawn_blocking(move || {
                    let result = match rfd::FileDialog::new()
                        .set_title("Make a sticker")
                        .add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "gif"])
                        .pick_file()
                    {
                        Some(path) => std::fs::read(&path)
                            .map_err(|error| error.to_string())
                            .and_then(|bytes| super::super::sticker_maker::inspect(&bytes))
                            .map(|(width, height, transparent)| (path, width, height, transparent)),
                        // Ignore file-picker cancellation.
                        None => Err(String::new()),
                    };
                    let _ = commands.send(Command::StickerPicturePicked { result });
                });
            }
            Command::StickerPicturePicked { result } => match result {
                Ok((path, width, height, transparent)) => self.emit(Event::StickerPicture {
                    path,
                    width,
                    height,
                    transparent,
                }),
                Err(error) if error.is_empty() => {}
                Err(error) => self.emit(Event::Error(error)),
            },
            Command::MakeSticker {
                source,
                crop,
                transparent,
                emojis,
                chat,
                quoting,
            } => {
                let commands = self.commands.clone();
                let dir = self.dirs.sticker_cache_dir().join("made");
                tokio::task::spawn_blocking(move || {
                    let result = std::fs::read(&source)
                        .map_err(|error| error.to_string())
                        .and_then(|bytes| {
                            super::super::sticker_maker::make(&bytes, crop, transparent, &emojis)
                        })
                        .and_then(|sticker| {
                            std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
                            let hash = super::super::sticker_store::content_hash(&sticker);
                            let path = dir.join(format!("{hash}.webp"));
                            std::fs::write(&path, sticker).map_err(|error| error.to_string())?;
                            Ok(path)
                        });
                    let _ = commands.send(Command::StickerMade {
                        result,
                        chat,
                        quoting,
                    });
                });
            }
            Command::StickerMade {
                result,
                chat,
                quoting,
            } => match (result, chat) {
                (Ok(path), Some(chat)) => self.send_sticker(chat, path, quoting),
                (Ok(path), None) => {
                    self.favorite_sticker(&path);
                    self.emit(Event::Info("Added to favorites".to_owned()));
                }
                (Err(error), _) => {
                    self.emit(Event::Error(format!("Could not make the sticker: {error}")))
                }
            },
            Command::PreparePicturePreview {
                target,
                width,
                height,
                rgba,
            } => {
                let commands = self.commands.clone();
                tokio::task::spawn_blocking(move || {
                    let image = super::super::picture_edit::preview(width, height, &rgba);
                    let _ = commands.send(Command::PicturePreviewReady { target, image });
                });
            }
            Command::PicturePreviewReady { target, image } => {
                self.emit(Event::PicturePreviewReady { target, image });
            }
            Command::InspectPicture { target, path } => {
                let commands = self.commands.clone();
                tokio::task::spawn_blocking(move || {
                    let result = std::fs::read(&path)
                        .map_err(|error| error.to_string())
                        .and_then(|bytes| super::super::picture_edit::inspect(&bytes));
                    let _ = commands.send(Command::PictureInspected { target, result });
                });
            }
            Command::PictureInspected { target, result } => {
                self.emit(Event::PictureInspected { target, result });
            }
            Command::ApplyPictureEdit {
                target,
                source,
                width,
                height,
                crop,
                turns,
            } => {
                let commands = self.commands.clone();
                let dir = self.dirs.media_cache_dir().join("edited");
                tokio::task::spawn_blocking(move || {
                    let result =
                        super::super::picture_edit::write(&source, width, height, crop, turns, &dir);
                    let _ = commands.send(Command::PictureEdited { target, result });
                });
            }
            Command::PictureEdited { target, result } => {
                self.emit(Event::PictureEdited { target, result });
            }
            Command::PickStickerArchive => {
                let commands = self.commands.clone();
                let packs = self.packs_dir();
                tokio::task::spawn_blocking(move || {
                    let result = match rfd::FileDialog::new()
                        .set_title("Add a sticker pack")
                        .add_filter("Sticker packs", &["wastickers", "zip"])
                        .pick_file()
                    {
                        Some(path) => super::super::sticker_import::import_archive(&path, &packs),
                        // Ignore file-picker cancellation.
                        None => Err(String::new()),
                    };
                    let _ = commands.send(Command::StickerPackImported { result });
                });
            }
            Command::SaveContact {
                id,
                full_name,
                first_name,
                to_phone,
            } => {
                self.save_contact(id, full_name, first_name, to_phone);
            }
            Command::ContactSaved {
                generation,
                id,
                name,
                first_name,
                error,
            } => {
                if generation != self.contact_generation {
                    return;
                }
                if let Some(error) = error {
                    self.emit(Event::Error(format!("Could not save contact: {error}")));
                    return;
                }
                let contact = Contact {
                    id: id.clone(),
                    full_name: Some(name.clone()),
                    first_name: first_name.filter(|first| !first.is_empty()),
                    push_name: None,
                };
                if let Err(error) = self.archive.upsert_contact(&contact) {
                    log::warn!("could not store the contact: {error}");
                }
                // Preserve the stored push name during contact updates.
                let stored = self.archive.contact(&id).ok().flatten().unwrap_or(contact);
                self.emit(Event::Contacts(vec![stored]));
                self.emit(Event::Info(format!("Added {name} to contacts")));
                self.emit_chat(&id);
            }
            Command::NewContact {
                request,
                phone,
                full_name,
                first_name,
                to_phone,
            } => {
                let Some(phone) = crate::util::international_phone(&phone) else {
                    self.emit(Event::ContactFailed {
                        request,
                        error: "Enter a valid international phone number".to_owned(),
                    });
                    return;
                };
                let Some(client) = self.client.clone() else {
                    self.emit(Event::ContactFailed {
                        request,
                        error: "Not connected to WhatsApp".to_owned(),
                    });
                    return;
                };
                let commands = self.commands.clone();
                let jid = Jid::pn(&phone);
                let generation = self.contact_generation;
                tokio::spawn(async move {
                    // Use WhatsApp's registration check before opening the chat, and open it
                    // under the number the check answers with, which need not be the one typed.
                    let registered = client
                        .contacts()
                        .is_on_whatsapp(&[jid])
                        .await
                        .map(|results| {
                            results
                                .iter()
                                .find(|result| result.is_registered)
                                .map(|result| {
                                    registered_number(&phone, &result.jid, result.pn_jid.as_ref())
                                })
                        })
                        .map_err(|_| "Could not check the number. Please try again.".to_owned());
                    let _ = commands.send(Command::ContactChecked {
                        generation,
                        request,
                        phone,
                        full_name,
                        first_name,
                        to_phone,
                        registered,
                    });
                });
            }
            Command::ContactChecked {
                generation,
                request,
                phone,
                full_name,
                first_name,
                to_phone,
                registered,
            } => {
                if generation != self.contact_generation {
                    return;
                }
                let number = match registered {
                    Ok(Some(number)) => number,
                    Ok(None) => {
                        self.emit(Event::ContactFailed {
                            request,
                            error: "This number is not on WhatsApp".to_owned(),
                        });
                        return;
                    }
                    Err(error) => {
                        self.emit(Event::ContactFailed { request, error });
                        return;
                    }
                };
                if number != phone {
                    log::info!("the number typed is registered on WhatsApp in another form");
                }
                let id = format!("{number}@s.whatsapp.net");
                if let Some(full_name) = full_name.clone() {
                    self.save_contact(id.clone(), full_name, first_name, to_phone);
                }
                self.emit(Event::ContactReady {
                    request,
                    id,
                    name: full_name,
                });
            }
            Command::StickerPackImported { result } => match result {
                Ok(name) => {
                    self.emit_stickers();
                    self.emit(Event::Info(format!("Added sticker pack \"{name}\"")));
                }
                Err(error) if error.is_empty() => self.emit_stickers(),
                Err(error) => {
                    self.emit(Event::Error(format!("Could not add sticker pack: {error}")))
                }
            },
            Command::DeleteStickerPack { dir } => {
                let root = self.packs_dir();
                if dir.starts_with(&root) && dir != root && std::fs::remove_dir_all(&dir).is_ok() {
                    self.emit_stickers();
                }
            }
            Command::SendVoice {
                chat,
                samples,
                quoting,
            } => self.send_voice(chat, samples, quoting),
            Command::MarkPlayed {
                chat,
                message,
                sender,
                receipts,
            } => {
                self.store_played(&chat, &message);
                if receipts {
                    self.mark_played(chat, message, sender);
                }
            }
            Command::SendGif { chat, gif, quoting } => self.send_gif(chat, gif, quoting),
            Command::SearchGifs {
                query,
                key,
                offset,
                request,
            } => {
                let commands = self.commands.clone();
                let dir = self.dirs.cache.join("gifs");
                tokio::task::spawn_blocking(move || {
                    let results = search_gifs(&query, &key, &dir, offset);
                    let _ = commands.send(Command::GifResults {
                        query,
                        offset,
                        request,
                        results,
                    });
                });
            }
            Command::FetchGifAnimation { id, url, extension } => {
                let commands = self.commands.clone();
                let dir = self.dirs.cache.join("gifs");
                tokio::task::spawn_blocking(move || {
                    let _ = std::fs::create_dir_all(&dir);
                    let path = gif_path(&dir, &id, &extension);
                    let path = if path.exists() {
                        Some(path)
                    } else {
                        fetch_gif(&url, &path)
                    };
                    let _ = commands.send(Command::GifAnimated { id, path });
                });
            }
            Command::ReceiptsPrivacy { disabled } => {
                self.emit(Event::ReceiptsPrivacy { disabled });
            }
            Command::AccountPrivacy { values, failed } => {
                self.emit(Event::AccountPrivacy { values, failed });
            }
            Command::FetchAccountPrivacy => {
                if let Some(client) = self.client.clone() {
                    let commands = self.commands.clone();
                    tokio::spawn(async move {
                        publish_account_privacy(&client, &commands).await;
                    });
                }
            }
            Command::SetAccountPrivacy { kind, choice } => self.set_account_privacy(kind, choice),
            Command::AccountPrivacySaved { kind } => {
                self.emit(Event::AccountPrivacySaved { kind });
            }
            Command::AccountPrivacyFailed { kind } => {
                self.emit(Event::AccountPrivacyFailed { kind });
                self.emit(Event::Error("Could not update privacy settings.".into()));
            }
            Command::SetOnline(online) => self.set_online(online),
            // Only meaningful while the archive cannot be opened.
            Command::StartOverArchive => {}
            Command::PreviewInvite(code) => {
                let Some(client) = self.client.clone() else {
                    self.emit(Event::InvitePreview {
                        code,
                        result: Err("WhatsappBro is not connected to WhatsApp".to_owned()),
                    });
                    return;
                };
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::spawn(async move {
                    let result = client
                        .groups()
                        .get_invite_info(&code)
                        .await
                        .map(|group| crate::model::InviteInfo {
                            id: group.id.to_string(),
                            subject: group.subject.unwrap_or_default(),
                            description: group.description.filter(|text| !text.trim().is_empty()),
                            members: group
                                .participant_count
                                .map_or(group.participants.len(), |size| size as usize),
                            approval: group.membership_approval,
                        })
                        .map_err(|error| invite_error(&error.to_string()));
                    let _ = events.send(Event::InvitePreview { code, result });
                    waker.wake();
                });
            }
            Command::JoinInvite(code) => {
                let Some(client) = self.client.clone() else {
                    self.emit(Event::InviteJoined {
                        code,
                        result: Err("WhatsappBro is not connected to WhatsApp".to_owned()),
                    });
                    return;
                };
                let commands = self.commands.clone();
                tokio::spawn(async move {
                    use whatsapp_rust::JoinGroupResult;
                    let result = match client.groups().join_with_invite_code(&code).await {
                        Ok(JoinGroupResult::Joined(jid)) => Ok((jid.to_string(), false)),
                        Ok(JoinGroupResult::PendingApproval(jid)) => Ok((jid.to_string(), true)),
                        Err(error) => Err(invite_error(&error.to_string())),
                    };
                    let _ = commands.send(Command::InviteJoined { code, result });
                });
            }
            Command::InviteJoined { code, result } => {
                let result = result.map(|(id, pending)| {
                    if !pending {
                        self.ensure_chat(&id, None);
                        self.request_group_info(&id, true);
                        self.emit_chat(&id);
                    }
                    (id, pending)
                });
                self.emit(Event::InviteJoined { code, result });
            }
            Command::InspectUpdate => {
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    let result = crate::updates::updater()
                        .map_err(|error| format!("{error:#}"))
                        .and_then(|updater| {
                            updater.installation().map_err(|reason| reason.to_string())
                        });
                    let _ = events.send(Event::UpdateSupport(result));
                    waker.wake();
                });
            }
            Command::DownloadUpdate { release, source } => {
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    let result = crate::updates::updater()
                        .and_then(|updater| {
                            updater
                                .with_source(source)
                                .download(&release, |received, total| {
                                    let _ = events.send(Event::UpdateProgress { received, total });
                                    waker.wake();
                                })
                        })
                        .map(Box::new)
                        .map_err(|error| format!("{error:#}"));
                    let _ = events.send(Event::UpdateDownloaded(result));
                    waker.wake();
                });
            }
            Command::InstallUpdate {
                prepared,
                arguments,
            } => {
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    let result = crate::updates::updater()
                        .and_then(|updater| updater.handoff(*prepared, arguments))
                        .map_err(|error| format!("{error:#}"));
                    let _ = events.send(Event::UpdateInstalling(result));
                    waker.wake();
                });
            }
            Command::CheckForUpdates { manual } => {
                let events = self.events.clone();
                let waker = self.waker.clone();
                tokio::task::spawn_blocking(move || {
                    let result = crate::updates::updater()
                        .and_then(|updater| updater.check())
                        .map_err(|error| format!("{error:#}"));
                    match &result {
                        Ok(Some(release)) => {
                            log::info!("newer release available on GitHub: v{}", release.version);
                        }
                        Ok(None) => log::debug!("this is the newest release"),
                        Err(error) => {
                            log::warn!("could not check for a newer release: {error}")
                        }
                    }
                    let _ = events.send(Event::UpdateChecked { result, manual });
                    waker.wake();
                });
            }
            Command::GifResults {
                query,
                offset,
                request,
                results,
            } => {
                self.emit(Event::Gifs {
                    query,
                    offset,
                    request,
                    results,
                });
            }
            Command::GifAnimated { id, path } => {
                self.emit(Event::GifAnimated { id, path });
            }
            Command::ViewStickerPack { chat, message } => self.view_sticker_pack(&chat, &message),
            Command::StickerPackViewed { result } => {
                self.emit(Event::StickerPackPreview(result));
            }
            Command::AddStickerPack { dir, name } => self.add_sticker_pack(&dir, &name),
            Command::SendStickerPack { chat, dir } => self.send_sticker_pack(chat, dir),
            Command::CreateStickerPack { name } => {
                match super::super::sticker_store::create_local_pack(
                    &self.packs_dir(),
                    &name,
                    crate::util::now(),
                ) {
                    Ok(_) => self.emit_stickers(),
                    Err(error) => {
                        self.emit(Event::Error(format!("Could not create the pack: {error}")))
                    }
                }
            }
            Command::SetStickerPack {
                pack,
                sticker,
                member,
            } => {
                // Restrict changes to folders in the pack directory.
                let root = self.packs_dir();
                if pack.starts_with(&root) && pack != root {
                    if let Err(error) = super::super::sticker_store::set_member(&pack, &sticker, member) {
                        log::warn!("could not file a sticker in its pack: {error}");
                    }
                    self.emit_stickers();
                }
            }
            Command::RecentStickers => {
                self.fetch_missing_stickers();
                self.emit_stickers();
            }
            Command::StickerFetched { hash, result } => {
                self.sticker_fetches.remove(&hash);
                match &result {
                    Ok(path) => {
                        if self.archive.set_sticker_path(&hash, path).is_err() {
                            log::warn!("could not file a sticker");
                        }
                    }
                    Err(error) if sticker_pace::rate_limited(error) => {
                        log::warn!("sticker downloads paused: the server asked to slow down");
                        self.sticker_pace.limited(Instant::now());
                        self.sticker_resume = true;
                    }
                    Err(_error) => {
                        log::warn!("could not fetch a sticker");
                        self.sticker_failed.insert(hash);
                    }
                }
                let arrived = result.is_ok();
                // The next missing ones take the freed places.
                self.fetch_missing_stickers();
                self.picker_sticker_settled(arrived);
            }
            Command::MeInfo { about } => {
                self.me_about = about;
                match &self.me_about {
                    Some(about) => {
                        let _ = self.archive.set_meta("me_about", about);
                    }
                    None => {
                        let _ = self.archive.set_meta("me_about", "");
                    }
                }
                self.emit(self.me_event());
            }
            Command::React {
                chat,
                message,
                emoji,
            } => self.react(chat, message, emoji),
            Command::LeaveGroup { chat, archive } => {
                self.leave_group(chat, archive).await;
            }
            Command::SetArchived(chat, archived) => {
                self.archive_on_phone(&chat, archived);
            }
            Command::Archived {
                chat,
                archived,
                at,
                request,
                result,
            } => self.archived(chat, archived, at, request, result),
            Command::DeleteChat(chat) => {
                // The phone deletes first. Deleting here while offline would
                // leave the chat on the phone, and the next sync would bring
                // it back despite the dialog saying it was deleted there too.
                let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
                    self.emit(Event::Error(
                        "Connect to WhatsApp to delete this chat".to_owned(),
                    ));
                    return;
                };
                let through = clear_boundary(self.archive.messages(&chat, None, 1))
                    .unwrap_or_else(crate::util::now);
                let commands = self.commands.clone();
                tokio::spawn(async move {
                    let deleted = client
                        .chat_actions()
                        .delete_chat(
                            &jid,
                            true,
                            Some(whatsapp_rust::message_range(through, None, Vec::new())),
                        )
                        .await
                        .is_ok();
                    let _ = commands.send(Command::ChatDeleted {
                        chat,
                        deleted,
                        through,
                    });
                });
            }
            Command::ChatDeleted {
                chat,
                deleted,
                through,
            } => {
                if deleted {
                    self.remove_chat(&chat, through, true);
                } else {
                    log::warn!("the phone did not delete a chat");
                    self.emit(Event::Error(
                        "The phone did not delete this chat. Try again when connected".to_owned(),
                    ));
                }
            }
            Command::ClearChat(chat) => {
                // The phone clears first, for the same reason it deletes
                // first: clearing here while offline would leave the messages
                // on the phone, and the next sync would bring them back
                // despite the dialog saying they were cleared there too.
                let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
                    self.emit(Event::Error(
                        "Connect to WhatsApp to clear this chat".to_owned(),
                    ));
                    return;
                };
                let Some(through) = clear_boundary(self.archive.messages(&chat, None, 1)) else {
                    // Without the boundary this archive would be cleared through
                    // a time it never agreed to, and the two sides would drift
                    // while the dialog said they matched. Nothing is cleared
                    // anywhere.
                    log::warn!("could not read the boundary of a chat to clear");
                    self.emit(Event::Error(
                        "Could not read this chat's messages. Try again".to_owned(),
                    ));
                    return;
                };
                let commands = self.commands.clone();
                tokio::spawn(async move {
                    let cleared = client
                        .chat_actions()
                        .clear_chat_with_options(
                            &jid,
                            whatsapp_rust::ClearChatOptions::default()
                                .with_starred_messages(whatsapp_rust::StarredMessages::Delete)
                                .with_media(whatsapp_rust::MediaDeletion::Delete),
                            Some(whatsapp_rust::message_range(through, None, Vec::new())),
                        )
                        .await
                        .is_ok();
                    let _ = commands.send(Command::ChatCleared {
                        chat,
                        cleared,
                        through,
                    });
                });
            }
            Command::ChatCleared {
                chat,
                cleared,
                through,
            } => {
                if cleared {
                    if !self.empty_chat(&chat, through, true) {
                        // The phone has cleared it; say so rather than leave
                        // the messages here looking as if nothing happened.
                        self.emit(Event::Error(
                            "The phone cleared this chat, but WhatsappBro could not clear it here"
                                .to_owned(),
                        ));
                    }
                } else {
                    log::warn!("the phone did not clear a chat");
                    self.emit(Event::Error(
                        "The phone did not clear this chat. Try again when connected".to_owned(),
                    ));
                }
            }
            Command::SetPinned(chat, pinned) => {
                let _ = self.archive.set_pinned(&chat, pinned);
                self.emit_chat(&chat);
                self.tell_phone(&chat, move |client, jid| async move {
                    if pinned {
                        client.chat_actions().pin_chat(&jid).await
                    } else {
                        client.chat_actions().unpin_chat(&jid).await
                    }
                    .map_err(|error| error.to_string())
                });
            }
            Command::SetMessagePinned {
                chat,
                message,
                pinned,
            } => self.set_pin(chat, message, pinned),
            Command::MessagePinned {
                chat,
                message,
                pinned,
                at,
                generation,
                session,
                expires_at,
                result,
            } => {
                if self.star_session != session
                    || self
                        .pin_generation
                        .get(&(chat.clone(), message.clone()))
                        .copied()
                        != Some(generation)
                {
                    return;
                }
                if let Err(error) = &result {
                    self.emit(Event::Error(error.clone()));
                } else {
                    let written = if pinned {
                        self.archive.pin(&chat, &message, at, expires_at)
                    } else {
                        self.archive.unpin(&chat, &message, at)
                    };
                    match written {
                        Ok(true) => {
                            self.emit(Event::PinChanged {
                                chat: chat.clone(),
                                message,
                                pinned,
                            });
                            self.emit_pins(&chat);
                        }
                        Ok(false) => {}
                        Err(error) => self.emit(Event::Error(error.to_string())),
                    }
                }
            }
            Command::LoadAiBots => self.load_ai_bots(),
            Command::AiBotsLoaded { bots, error } => self.ai_bots_loaded(bots, error),
            Command::WasaSecretsLoaded { secrets } => self.wasa_secrets_loaded(secrets),
            Command::LoadStatuses => {
                self.emit_status_privacy();
                self.emit_statuses();
            }
            Command::MarkStatusViewed { author, id } => self.mark_status_viewed(author, id),
            Command::DownloadStatusMedia { id } => self.download_status_media(id),
            Command::StatusMediaDownloaded { id, result } => {
                self.status_media_downloaded(id, result);
            }
            Command::PostTextStatus {
                text,
                background_argb,
                font,
            } => self.post_text_status(text, background_argb, font),
            Command::PostMediaStatus { path, caption } => self.post_media_status(path, caption),
            Command::StatusPosted { item, raw } => self.status_posted(item, raw),
            Command::StatusPostFailed { error } => self.status_post_failed(error),
            Command::DeleteStatus { id } => self.delete_status(id),
            Command::ReplyToStatus {
                author,
                status_id,
                text,
            } => self.reply_to_status(author, status_id, text),
            Command::ChannelMutes(mutes) => {
                for (chat, muted) in mutes {
                    let Ok(Some(known)) = self.archive.chat(&chat) else {
                        continue;
                    };
                    // Mirror the phone's channel Mute without echoing it back.
                    if muted != known.muted(crate::util::now()) {
                        let _ = self.archive.set_muted(&chat, muted.then_some(0));
                        self.emit_chat(&chat);
                    }
                }
            }
            Command::ChannelNames { generation, names } => {
                if generation != self.channel_list_generation {
                    return;
                }
                self.drop_unfollowed_empty_channels(&names);
                for (chat, name) in names {
                    if name.trim().is_empty() {
                        continue;
                    }
                    let Ok(Some(known)) = self.archive.chat(&chat) else {
                        continue;
                    };
                    if name != known.name {
                        let _ = self.archive.rename_chat(&chat, &name);
                        self.emit_chat(&chat);
                    }
                }
            }
            Command::ChannelPictures(list) => self.channel_pictures_listed(list),
            Command::SetFavorite(chat, favorite) => self.set_favorite_chat(&chat, favorite),
            Command::FavoritesSent {
                through,
                at,
                success,
            } => self.favorites_sent(through, at, success),
            Command::SetMuted(chat, until) => {
                let _ = self.archive.set_muted(&chat, until);
                self.emit_chat(&chat);
                let channel = chat.ends_with("@newsletter");
                self.tell_phone(&chat, move |client, jid| async move {
                    // A channel also keeps its own mute on the server, which
                    // WhatsApp Web toggles as the channel's Mute.
                    if channel
                        && let Err(error) = client
                            .newsletter()
                            .set_admin_mute(&jid, until.is_some())
                            .await
                    {
                        log::debug!("channel mute not sent: {error}");
                    }
                    match until {
                        None => client.chat_actions().unmute_chat(&jid).await,
                        Some(0) => client.chat_actions().mute_chat(&jid).await,
                        Some(seconds) => {
                            client
                                .chat_actions()
                                .mute_chat_until(&jid, seconds * 1000)
                                .await
                        }
                    }
                    .map_err(|error| error.to_string())
                });
            }
            Command::CreateLabel { name, color_hex } => self.create_label(name, color_hex),
            Command::UpdateLabel {
                id,
                name,
                color_hex,
            } => match self.archive.update_label(&id, &name, &color_hex) {
                Ok(true) => self.emit_labels(),
                Ok(false) => log::info!("label not updated: gone, empty, or taken"),
                Err(error) => log::warn!("could not update label: {error}"),
            },
            Command::DeleteLabel(id) => match self.archive.delete_label(&id) {
                Ok(true) => self.emit_labels(),
                Ok(false) => {}
                Err(error) => log::warn!("could not delete label: {error}"),
            },
            Command::SetChatLabels { chat, labels } => {
                if let Err(error) = self.archive.set_chat_labels(&chat, &labels) {
                    log::warn!("could not assign labels: {error}");
                }
                self.emit_chat(&chat);
            }
            Command::SetLocked(chat, locked) => {
                let _ = self.archive.set_locked(&chat, locked);
                self.emit_chat(&chat);
                self.tell_phone(&chat, move |client, jid| async move {
                    if locked {
                        client.chat_actions().lock_chat(&jid).await
                    } else {
                        client.chat_actions().unlock_chat(&jid).await
                    }
                    .map_err(|error| error.to_string())
                });
            }
            Command::PairWithPhone(phone) => {
                let Some(client) = self.client.clone() else {
                    self.emit(Event::Error("Not connected to WhatsApp yet".to_owned()));
                    return;
                };
                self.pairing_phone = Some(phone.clone());
                self.pair_code = None;
                let status = self.unlinked();
                self.set_status(status);
                let commands = self.commands.clone();
                tokio::spawn(async move {
                    let result = client
                        .pair_with_code(PairCodeOptions {
                            phone_number: phone,
                            ..Default::default()
                        })
                        .await
                        .map_err(|error| error.to_string());
                    let _ = commands.send(Command::PairCode { result });
                });
            }
            Command::PairCode { result } => match result {
                Ok(code) => {
                    self.pair_code = Some(code);
                    let status = self.unlinked();
                    self.set_status(status);
                }
                Err(error) => {
                    self.pairing_phone = None;
                    self.emit(Event::Error(format!(
                        "Could not link by phone number: {error}"
                    )));
                    let status = self.unlinked();
                    self.set_status(status);
                }
            },
            Command::Unlink => {
                if let Some(client) = self.client.clone() {
                    // The logged-out event clears this side either way; a
                    // phone that never confirmed may still list the device.
                    let report = client.logout().await;
                    if let whatsapp_rust::DeregistrationOutcome::Failed { source } =
                        &report.deregistration
                    {
                        log::warn!("the phone did not confirm the unlink: {source}");
                    }
                } else {
                    self.on_logged_out().await;
                }
            }
            Command::RemoveAccount => {
                // A link that does not answer must not keep the account:
                // the folders go once the backend stops either way.
                if let Some(client) = self.client.clone()
                    && tokio::time::timeout(Duration::from_secs(15), client.logout())
                        .await
                        .is_err()
                {
                    log::warn!("unlinking a removed account timed out");
                }
                self.stop_bot().await;
                self.emit(Event::AccountRemoved);
            }
            Command::Reconnect => {
                if let Some(client) = self.client.clone() {
                    tokio::spawn(async move { client.reconnect_immediately().await });
                } else {
                    self.start_bot().await;
                }
            }
            Command::Relink => {
                self.stop_bot().await;
                self.start_bot().await;
            }
            Command::Shutdown => {}
            Command::OlderSent {
                chat,
                serial,
                request,
            } => self.older_sent(chat, serial, request),
            Command::OlderFailed {
                chat,
                serial,
                error,
            } => self.older_failed(chat, serial, error),
            Command::GroupInfoFailed {
                chat,
                permanent,
                request_generation,
            } => {
                if request_generation == self.group_info_generation.get(&chat).copied().unwrap_or(0)
                {
                    self.handle_failed_group(chat, permanent);
                }
            }
            Command::Sent { chat, id, error } => {
                let completed = self.interactive_sending.iter().find_map(
                    |((pending_chat, source), pending_id)| {
                        (pending_chat == &chat && pending_id == &id).then(|| source.clone())
                    },
                );
                if let Some(message) = completed {
                    self.interactive_sending
                        .remove(&(chat.clone(), message.clone()));
                    self.emit(Event::InteractiveReplyState {
                        chat: chat.clone(),
                        message,
                        pending: false,
                    });
                }
                if id.is_empty() {
                    // This is a command failure, not a failed message send.
                    if let Some(error) = error {
                        self.emit(Event::Error(error));
                    }
                    return;
                }
                let status = match &error {
                    Some(_) => Delivery::Failed,
                    None => Delivery::Sent,
                };
                if error.is_some() {
                    // A failed send is never acked; a retry stores the row again.
                    self.awaiting_ack.remove(&id);
                }
                let _ = self
                    .archive
                    .set_status(&chat, &id, status, crate::util::now());
                self.emit_message(&chat, &id);
                self.emit_chat(&chat);
                self.advance_serial_forward(&id);
                if let Some(error) = error {
                    self.emit(Event::Error(format!("Message not sent: {error}")));
                }
            }
            Command::Downloaded {
                card,
                chat,
                id,
                result,
            } => self.downloaded(chat, id, card, result),
            Command::DownloadMotion { chat, message } => self.download_motion(chat, message),
            Command::MotionDownloaded { chat, id, result } => {
                let result = result.and_then(|path| {
                    let saved = self.archive.put_motion_path(&chat, &id, Some(&path));
                    confirmed_download(path, saved)
                });
                self.emit(Event::Motion {
                    chat,
                    message: id,
                    result,
                });
            }
            Command::DownloadStickerAudio { chat, message } => {
                self.download_sticker_audio(chat, message);
            }
            Command::StickerAudioDownloaded { chat, id, result } => {
                self.emit(Event::StickerAudio {
                    chat,
                    message: id,
                    result,
                });
            }
            Command::AvatarFetched { id, full, path } => {
                self.emit(Event::Avatar { id, full, path })
            }
            Command::AvatarFailed { id, full } => {
                *self.pending_avatars.entry((id, full)).or_insert(0) += 1;
            }
            Command::LearnNumbers(numbers) => {
                for (lid, pn) in numbers {
                    self.learn_lid(&lid, &pn);
                }
            }
            Command::GroupRecipients {
                chat,
                id,
                recipients,
                lids,
                stored,
            } => {
                for (lid, pn) in lids {
                    self.learn_lid(&lid, &pn);
                }
                let saved = self.save_group_recipients(&chat, &id, &recipients);
                let _ = stored.send(saved);
            }
            Command::GroupInfo {
                chat,
                name,
                description,
                description_generation,
                request_generation,
                participants,
                read_only,
                ephemeral_expiration,
                ephemeral_setting_timestamp,
                leave_generation,
                info_locked,
                admin,
                subject_generation,
                settings,
                settings_generation,
            } => {
                if request_generation != self.group_info_generation.get(&chat).copied().unwrap_or(0)
                {
                    return;
                }
                // A snapshot asked for before a rename made here was confirmed
                // may still carry the old subject: keep ours.
                let name = name.filter(|_| {
                    subject_generation >= self.subject_generation.get(&chat).copied().unwrap_or(0)
                });
                if name.as_deref().is_none_or(|name| name.trim().is_empty()) {
                    self.handle_failed_group(chat.clone(), false);
                } else {
                    self.group_info_tries.remove(&chat);
                    self.group_info_retry.retain(|(_, id)| id != &chat);
                }
                // A snapshot asked for before a permission or member change
                // made here was accepted may predate it: keep what we filed.
                let current = settings_generation
                    >= self.settings_generation.get(&chat).copied().unwrap_or(0);
                let participants = if current {
                    participants
                } else {
                    self.archive
                        .chat(&chat)
                        .ok()
                        .flatten()
                        .map(|row| row.participants)
                        .unwrap_or(participants)
                };
                let _ =
                    self.archive
                        .set_group_info(&chat, name.as_deref(), &participants, read_only);
                if current {
                    let _ = self.archive.set_group_rights(&chat, info_locked, admin);
                    let _ = self.archive.set_group_settings(&chat, &settings);
                }
                if description_generation
                    >= self.description_generation.get(&chat).copied().unwrap_or(0)
                {
                    let _ = self.archive.set_group_description(&chat, &description);
                }
                // Metadata that lists us again means we are back in, so a
                // remembered leave no longer holds. Only a snapshot asked for
                // after the leave counts: one already in flight when it was
                // confirmed still lists us and would undo it.
                if leave_generation >= self.leave_generation.get(&chat).copied().unwrap_or(0)
                    && participants.iter().any(|id| self.is_me(id))
                {
                    let _ = self.archive.set_left(&chat, false);
                }
                if let Some(expiration) = ephemeral_expiration {
                    let _ = self.archive.set_ephemeral(
                        &chat,
                        expiration,
                        ephemeral_setting_timestamp.unwrap_or_default(),
                    );
                }
                self.emit_chat(&chat);
            }
        }
    }
}
