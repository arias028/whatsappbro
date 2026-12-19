use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::*;
use crate::account::Account;
use crate::audio::{Player, Recorder};
use crate::backend::{Backend, Command, Event, LinkStatus, Refusal, Unsent, Waker};
use crate::i18n::Locale;
use crate::image_preview::PreviewState;
use crate::model::{
    AccountId, Action, Chat, ChatFilter, ChatId, ChatMedia, Contact, Content, Delivery, Dialog,
    Gif, GifError, GifPage, InfoPanel, InfoView, Label, Media, MediaState, Message, Page, PickerTab,
    Scroll, SidebarDisplayMode, StickerPack, StickerShelf, Toast, ToastKind,
};
use crate::nav::{History, Location};
use crate::paths::AppDirs;
use crate::settings::{AccountRoster, NotificationSound, Settings, ThemeChoice};
use crate::single_instance::{ControlCommand, Guard};
use crate::theme::{self, Palette};

impl App {
    pub(super) fn apply_actions(&mut self, ctx: &egui::Context) {
        let deferred = std::mem::take(&mut self.deferred_account_actions);
        for (id, action) in deferred {
            let Some(index) = self.accounts.iter().position(|account| account.id == id) else {
                continue;
            };
            let previous = self.active;
            self.active = index;
            self.apply(action, ctx);
            self.active = previous;
        }
        let mut actions = std::mem::take(&mut self.actions);
        while !actions.is_empty() {
            for action in actions.drain(..) {
                self.apply(action, ctx);
                self.record_location();
            }
            actions = std::mem::take(&mut self.actions);
        }
        // A frame with no queued action still fixes the opening place, so the
        // first navigation has somewhere to return to.
        self.record_location();
    }

    /// Applies one model action after drawing the views, respecting the app lock and account state.
    pub(super) fn apply(&mut self, action: Action, ctx: &egui::Context) {
        if self.app_lock.is_locked() && !allowed_while_locked(&action) {
            // A clicked notification opens its message once unlocked, and a
            // link opens the chat it named; the rest would show or change
            // what the lock hides.
            match action {
                Action::OpenMessage { chat, message } => {
                    let account = self.account().id.clone();
                    self.app_lock.defer(crate::app_lock::Deferred::Message(
                        crate::notify::NotificationTarget {
                            account,
                            chat,
                            message: Some(message),
                        },
                    ));
                }
                Action::StartChat { id, .. } => {
                    // The name is the number, which the chat carries, so
                    // nothing extra has to be kept for the replay.
                    self.app_lock
                        .defer(crate::app_lock::Deferred::Chat(crate::target::Request {
                            chat: id,
                            text: None,
                        }));
                }
                Action::OpenUrl(url) => {
                    // Only an invite link is held: it is what a launch
                    // argument may carry. A link from a message stays
                    // unreachable while locked.
                    if let Some(code) = crate::safety::group_invite_code(&url) {
                        self.app_lock.defer(crate::app_lock::Deferred::Invite(code));
                    }
                }
                Action::PrefillComposer { chat, text } => {
                    // The chat it belongs to arrives in the request the
                    // StartChat above is holding; a template without its
                    // chat has nowhere to go.
                    self.app_lock.defer_text(&chat, text);
                }
                _ => {}
            }
            return;
        }
        let Some(action) = self.apply_call_action(action, ctx) else {
            return;
        };
        let reply_send = match &action {
            Action::SendText { chat, quoting, .. } | Action::SendLocation { chat, quoting, .. } => {
                Some((chat.as_str(), quoting.as_ref()))
            }
            Action::SendPending { chat, .. } => Some((chat.as_str(), self.reply_to.as_ref())),
            Action::SendGif(_) | Action::SendSticker(_) | Action::MakeSticker { send: true } => {
                self.open_chat
                    .as_deref()
                    .map(|chat| (chat, self.reply_to.as_ref()))
            }
            _ => None,
        };
        if let Some((chat, Some(target))) = reply_send
            && !self.reply_source_visible(target, chat)
        {
            let chat = chat.to_owned();
            let target = target.clone();
            let unsent = match &action {
                Action::SendText { text, .. } => Unsent::Text(text.clone()),
                Action::SendPending { caption, .. } => Unsent::Text(caption.clone()),
                // The dialog comes back with the spot, as for any refusal.
                Action::SendLocation {
                    latitude,
                    longitude,
                    ..
                } => Unsent::Location {
                    latitude: *latitude,
                    longitude: *longitude,
                },
                _ => Unsent::Text(String::new()),
            };
            self.send_refused(chat, Some(target), unsent, Refusal::QuoteUnavailable);
            return;
        }
        let destination = match &action {
            Action::SendText { chat, .. }
            | Action::SendLocation { chat, .. }
            | Action::ReplyInteractive { chat, .. }
            | Action::CreatePoll { chat, .. }
            | Action::VotePoll { chat, .. }
            | Action::React { chat, .. } => Some(chat.as_str()),
            Action::SendPending { account, chat, .. } if account == &self.account().id => {
                Some(chat.as_str())
            }
            Action::SendGif(_)
            | Action::SendSticker(_)
            | Action::StartRecording
            | Action::MakeSticker { send: true } => self.open_chat.as_deref(),
            _ => None,
        };
        if destination.is_some_and(|chat| self.blocklist.contains(chat)) {
            self.toast_error(crate::i18n::gettext(
                self.locale,
                "Unblock this contact to send messages.",
            ));
            return;
        }
        match action {
            Action::FetchBlocklist => self.backend.send(Command::FetchBlocklist),
            Action::SetBlocked { chat, blocked } => {
                if self.is_connected() && self.blocklist.editable() {
                    self.backend.send(Command::SetBlocked { chat, blocked });
                }
            }
            Action::Open(page) => {
                let opens_chats = page == Page::Chats;
                // Privacy can change on the phone at any time, and nothing
                // announces it: read it again whenever Settings opens.
                if page == Page::Settings && self.page != Page::Settings && self.is_connected() {
                    self.backend.send(Command::FetchAccountPrivacy);
                }
                // The cache grows with every download: measure it again
                // whenever Settings opens.
                if page == Page::Settings && self.page != Page::Settings {
                    self.storage_token += 1;
                    let token = self.storage_token;
                    self.backend.send(Command::LoadStorageStats { token });
                }
                // The Calls page reads the account's calls as it opens, and
                // opens on the call history rather than the new-call list.
                if page == Page::Calls {
                    self.backend.send(Command::LoadCallLog);
                    if self.page != Page::Calls {
                        self.new_call = false;
                        self.picked_call = None;
                    }
                    // The rail's destinations take turns: Calls replaces the
                    // starred messages as it replaces the chats.
                    self.show_starred = false;
                }
                if page == Page::Status {
                    self.backend.send(Command::LoadStatuses);
                    self.show_starred = false;
                    self.show_archived = false;
                }
                if page == Page::Ai {
                    if !self.ai_bots_loaded && !self.ai_bots_loading {
                        self.backend.send(Command::LoadAiBots);
                    }
                    if self.page != Page::Ai {
                        self.picked_ai_bot = None;
                    }
                    self.show_starred = false;
                    self.show_archived = false;
                }
                // Typed passwords do not wait in a form nobody sees.
                if page != Page::Settings && !self.app_lock.checking() {
                    self.app_lock.form = None;
                }
                if matches!(self.dialog, Some(Dialog::NewContact)) {
                    self.cancel_contact_dialog_request();
                }
                if self.page != page {
                    // A menu asked for on the page being left is not opened
                    // later.
                    self.open_message_menu = None;
                }
                self.page = page;
                self.dialog = None;
                self.emoji_start = None;
                self.mention_start = None;
                if opens_chats {
                    // Settings open unfiltered next time.
                    self.settings_search.clear();
                    self.refocus_composer(ctx);
                }
            }
            Action::ToggleSettings => {
                // The button that opened settings closes them again, and
                // closing lands on what was showing, exactly as Escape does.
                let page = if self.page == Page::Settings {
                    Page::Chats
                } else {
                    Page::Settings
                };
                self.apply(Action::Open(page), ctx);
            }
            Action::OpenChat(id) => {
                // A chat where someone mentioned us opens at the mention, as
                // on WhatsApp, rather than at the first unread message.
                let mention = self
                    .chat(&id)
                    .filter(|_| self.open_chat.as_deref() != Some(id.as_str()))
                    .and_then(|chat| chat.unread_mention.clone());
                match mention {
                    Some(message) => self.apply(Action::OpenMessage { chat: id, message }, ctx),
                    None => self.open_chat(id),
                }
            }
            // Applied by `apply_call_action` before anything else.
            Action::StartCall(_)
            | Action::AnswerCall
            | Action::DeclineCall
            | Action::HangupCall
            | Action::StartVideoCall(_)
            | Action::SetCallMuted(_)
            | Action::SetCallCamera(_)
            | Action::SetCallMicrophone(_)
            | Action::SetCallSpeaker(_)
            | Action::SetCallCameraDevice(_)
            | Action::LeaveCallSurface
            | Action::ReturnToCall
            | Action::ToggleCallFullscreen => {}
            Action::PickCall { chat, message } => {
                self.new_call = false;
                self.picked_call = Some((chat.clone(), message.clone()));
                if self.chat(&chat).is_some() {
                    self.apply(Action::OpenMessage { chat, message }, ctx);
                } else {
                    // A call from the phone's log with nobody we chat with.
                    let name = self.display_name(&chat);
                    self.apply(
                        Action::StartChat {
                            id: chat,
                            name,
                            dismiss_dialog: false,
                        },
                        ctx,
                    );
                }
            }
            Action::ShowNewCall(open) => {
                self.new_call = open;
                self.new_call_search.clear();
            }
            Action::RefreshAiBots => {
                self.ai_bots_loading = true;
                self.ai_bots_error = None;
                self.backend.send(Command::LoadAiBots);
            }
            Action::MarkStatusViewed { author, id } => {
                if let Some(item) = self.statuses.iter_mut().find(|s| s.id == id) {
                    item.viewed = true;
                }
                self.backend.send(Command::MarkStatusViewed { author, id });
            }
            Action::DownloadStatusMedia { id } => {
                self.backend.send(Command::DownloadStatusMedia { id });
            }
            Action::PostTextStatus {
                text,
                background_argb,
                font,
            } => {
                self.backend.send(Command::PostTextStatus {
                    text,
                    background_argb,
                    font,
                });
            }
            Action::PostMediaStatus { path, caption } => {
                self.backend.send(Command::PostMediaStatus { path, caption });
            }
            Action::DeleteStatus { id } => {
                self.statuses.retain(|s| s.id != id);
                self.backend.send(Command::DeleteStatus { id });
            }
            Action::ReplyToStatus {
                author,
                status_id,
                text,
            } => {
                self.backend.send(Command::ReplyToStatus {
                    author,
                    status_id,
                    text,
                });
            }
            Action::PlayStatusVideo { id, path } => {
                self.player.stop();
                self.voice_chat = None;
                self.voice_wanted = None;
                self.video.set_expanded(true);
                let key = format!("status:{id}");
                if self.video.message() != Some(key.as_str())
                    || self.video.path() != Some(path.as_path())
                {
                    self.video.toggle(&key, &path);
                }
                self.video.resume();
                self.video_chat = Some("status@broadcast".to_owned());
            }
            Action::SetStatusVideoPaused(paused) => {
                if self.video_chat.as_deref() == Some("status@broadcast") {
                    if paused {
                        self.video.pause();
                    } else {
                        self.video.resume();
                    }
                }
            }
            Action::StopStatusVideo => {
                if self.video_chat.as_deref() == Some("status@broadcast") {
                    self.video.stop();
                    self.video_chat = None;
                }
            }
            Action::PickAiBot { id, name } => {
                self.picked_ai_bot = Some(id.clone());
                if self.chat(&id).is_none() {
                    self.chats.push(Chat::new(id.clone(), name.clone()));
                    self.backend.send(Command::EnsureChat {
                        chat: id.clone(),
                        name,
                    });
                }
                self.open_chat(id);
            }
            Action::NavigateBack => self.navigate_back(ctx),
            Action::NavigateForward => self.navigate_forward(ctx),
            Action::StartChat {
                id,
                name,
                dismiss_dialog,
            } => {
                if self.chat(&id).is_none() {
                    self.chats.push(Chat::new(id.clone(), name.clone()));
                    self.backend.send(Command::EnsureChat {
                        chat: id.clone(),
                        name,
                    });
                }
                self.open_chat(id);
                if dismiss_dialog {
                    self.dialog = None;
                }
            }
            Action::PrefillComposer { chat, text } => {
                // The composer belongs to whoever is reading: a template is
                // only a start, and only where nothing is already written.
                if self.open_chat.as_deref() != Some(chat.as_str()) {
                    // The chat was not opened. `open_chat` refuses a locked
                    // chat outside its folder, and the reader is still in
                    // another one: its text must not go there.
                    return;
                }
                if self.editing.is_none()
                    && self.composer.trim().is_empty()
                    && self.recording.is_none()
                    && self.reply_to.is_none()
                    && !self.drafts.contains_key(&chat)
                {
                    self.composer = text.clone();
                    self.prefilled = Some((chat, text));
                    self.composer_mentions.clear();
                    self.emoji_start = None;
                    self.mention_start = None;
                    self.focus_composer = true;
                }
            }
            Action::MessageYourself => {
                if let Some(id) = self.me.clone() {
                    if self.chat(&id).is_some_and(|chat| chat.locked) && !self.locked_folder_open()
                    {
                        self.apply(Action::OpenLockedFolder, ctx);
                    } else {
                        self.apply(
                            Action::StartChat {
                                id,
                                name: "You".to_owned(),
                                dismiss_dialog: true,
                            },
                            ctx,
                        );
                    }
                }
            }
            Action::OpenMessage { chat, message } => {
                // A stored cross-chat quote may outlive its locally deleted source.
                if self.chat(&chat).is_none() {
                    return;
                }
                // A result picked in the search pane keeps the keyboard in
                // the pane, so the arrows can walk on to the next one.
                let from_pane =
                    self.chat_search_visible() && self.open_chat.as_deref() == Some(chat.as_str());
                // So does a reader in this chat's message list: the list
                // follows to the message instead (`follow_message` below).
                let from_list =
                    self.messages_focused && self.open_chat.as_deref() == Some(chat.as_str());
                self.open_chat(chat.clone());
                // A locked chat stays shut outside its folder, even for a
                // notification clicked before the chat was locked.
                if self.open_chat.as_deref() != Some(chat.as_str()) {
                    return;
                }
                if from_pane || from_list {
                    self.focus_composer = false;
                }
                // Keep the search result, not the chat end, in view.
                self.scroll_to_bottom = false;
                self.at_bottom = false;
                self.scroll_anchor = Some(message.clone());
                self.jump_highlight = Some(JumpHighlight::new(chat.clone(), message.clone()));
                self.follow_message(&chat, &message);
                let load = {
                    let conversation = self.conversations.entry(chat.clone()).or_default();
                    if conversation.message(&message).is_none() && !conversation.loading_older {
                        conversation.messages.first().map(|oldest| {
                            conversation.loading_older = true;
                            (oldest.timestamp, oldest.id.clone())
                        })
                    } else {
                        None
                    }
                };
                if let Some(before) = load {
                    self.backend.send(Command::LoadUntil {
                        chat,
                        id: message,
                        before,
                    });
                }
            }
            Action::CloseChat => {
                self.close_info();
                // A narrow window's Back from a picked call returns to the
                // call history.
                self.picked_call = None;
                self.open_message_menu = None;
                if let Some(chat) = self.open_chat.take() {
                    self.invalidate_composer_undo();
                    self.save_attachment_draft(&chat);
                    self.stop_composing(&chat);
                    let draft = std::mem::take(&mut self.composer);
                    if self.is_untouched_prefill(&chat, &draft) {
                        // A link's text is not the reader's; theirs stays.
                        self.composer_mentions.clear();
                    } else if self.editing.take().is_none() && !draft.trim().is_empty() {
                        self.drafts.insert(chat.clone(), draft);
                        let mentions = std::mem::take(&mut self.composer_mentions);
                        self.draft_mentions.insert(chat.clone(), mentions);
                    } else {
                        self.composer_mentions.clear();
                    }
                    self.store_draft(&chat, self.drafts.get(&chat).map_or("", String::as_str));
                }
                self.reply_to = None;
                // A pending quote belongs to the chat being left, like the
                // quote it would start.
                self.reply_when_loaded = None;
                self.emoji_start = None;
                self.mention_start = None;
                self.reaction_target = None;
                self.reaction_anchor = None;
                self.emoji_jump = None;
            }
            Action::SendText {
                chat,
                text,
                quoting,
            } => {
                self.send_text(chat, text, quoting);
                self.reply_to = None;
            }
            Action::SendLocation {
                chat,
                latitude,
                longitude,
                quoting,
            } => {
                self.send_location(chat, latitude, longitude, quoting);
                self.reply_to = None;
                self.location_draft.clear();
                self.dialog = None;
            }
            Action::RefreshPoll { chat, message } => {
                if let Some(row) = self
                    .conversations
                    .get_mut(&chat)
                    .and_then(|chat| chat.message_mut(&message))
                    && let Content::Poll { state, .. } = &mut row.content
                {
                    state.refreshing = true;
                }
                self.backend.send(Command::RefreshPoll { chat, message });
            }
            Action::ReplyInteractive {
                chat,
                message,
                button,
                choice,
            } => {
                if self.link.is_connected() && self.chat(&chat).is_some_and(|chat| chat.can_send())
                {
                    self.backend.send(Command::ReplyInteractive {
                        chat,
                        message,
                        button,
                        choice,
                    });
                    self.follow_outgoing();
                }
            }
            Action::CreatePoll { chat, draft } => {
                if !self.poll_creating {
                    match draft.validated() {
                        Ok(draft) => {
                            self.poll_creating = true;
                            self.backend.send(Command::CreatePoll { chat, draft });
                            self.follow_sent_chat();
                        }
                        Err(error) => self.toast_error(error),
                    }
                }
            }
            Action::VotePoll {
                chat,
                message,
                choices,
            } => {
                if self.poll_voting.insert((chat.clone(), message.clone())) {
                    self.backend.send(Command::VotePoll {
                        chat,
                        message,
                        choices,
                    });
                }
            }
            Action::Composing { chat, composing } => {
                if composing {
                    self.note_keystroke();
                } else {
                    self.stop_composing(&chat);
                }
            }
            Action::MarkRead(chat) => self.mark_read(&chat),
            Action::MarkUnread(chat) => self.mark_unread(&chat),
            Action::LoadOlder { chat, explicit } => self.load_older(&chat, explicit),
            Action::FetchOlder(chat) => self.fetch_older(&chat, true),
            Action::ReloadHistory { chat, message } => {
                if !self.is_connected() {
                    return;
                }
                let Some(conversation) = self.conversations.get_mut(&chat) else {
                    return;
                };
                if conversation.fetching_phone {
                    self.toast("History is already being requested for this chat");
                    return;
                }
                if conversation.message(&message).is_none() {
                    return;
                }
                conversation.fetching_phone = true;
                conversation.phone_explicit = true;
                self.backend.send(Command::ReloadHistory { chat, message });
                self.toast("Requesting earlier messages from your phone");
            }
            Action::ToggleMotion { chat, message } => {
                let playing = (chat, message);
                if self.motion_playing.as_ref() == Some(&playing) {
                    self.motion_playing = None;
                    return;
                }
                let (chat, message) = playing.clone();
                self.motion_playing = Some(playing);
                if self
                    .motion_mut(&chat, &message)
                    .is_some_and(|motion| motion.path.is_none())
                {
                    self.actions.push(Action::DownloadMotion { chat, message });
                }
            }
            Action::DownloadMotion { chat, message } => {
                let Some(motion) = self.motion_mut(&chat, &message) else {
                    return;
                };
                if matches!(motion.state, MediaState::Downloading) {
                    return;
                }
                motion.state = MediaState::Downloading;
                self.backend.send(Command::DownloadMotion { chat, message });
            }
            Action::PlayStickerAudio { chat, message } => {
                let key = crate::ui::conversation::sticker_audio_key(&message);
                if self.player.current() == Some(key.as_str()) && self.player.is_playing() {
                    self.player.stop();
                    self.sticker_audio_wanted = None;
                    return;
                }
                let cached = self
                    .sticker_audio_mut(&chat, &message)
                    .and_then(|audio| audio.path.as_ref().filter(|p| p.is_file()).cloned());
                if let Some(path) = cached {
                    self.sticker_audio_wanted = None;
                    self.play_sticker_audio_file(&message, &path);
                    return;
                }
                let Some(audio) = self.sticker_audio_mut(&chat, &message) else {
                    return;
                };
                if matches!(audio.state, MediaState::Downloading) {
                    self.sticker_audio_wanted = Some((chat, message));
                    return;
                }
                audio.state = MediaState::Downloading;
                self.sticker_audio_wanted = Some((chat.clone(), message.clone()));
                self.backend
                    .send(Command::DownloadStickerAudio { chat, message });
            }
            Action::Download {
                manual,
                card,
                chat,
                message,
            } => {
                // The viewer browses the album the archive holds, which reaches
                // older messages than the loaded transcript: the message may be
                // absent from `conversations` and still be in the archive, where
                // the worker reads the download keys. Only the state drawn in
                // the chat needs the message here, so it is updated when it is
                // present, and the command goes out either way.
                if let Some(media) = self
                    .conversations
                    .get_mut(&chat)
                    .and_then(|conversation| conversation.message_mut(&message))
                    .and_then(|message| message.content.media_at_mut(card))
                {
                    // The limit spares the disk and the link from what nobody
                    // asked for; a file the reader clicked downloads whole.
                    if !manual && !media.is_within_download_limit() {
                        let notice =
                            "This attachment is larger than the 64 MiB automatic download limit";
                        media.state = MediaState::Failed(notice.into());
                        self.viewer_media_state
                            .insert(message.clone(), MediaState::Failed(notice.into()));
                        return;
                    }
                    if matches!(media.state, MediaState::Downloading) {
                        self.viewer_media_state
                            .insert(message.clone(), MediaState::Downloading);
                        return;
                    }
                    media.state = MediaState::Downloading;
                }
                self.viewer_media_state
                    .insert(message.clone(), MediaState::Downloading);
                self.backend.send(Command::Download {
                    manual,
                    card,
                    chat,
                    message,
                });
            }
            Action::UnreadableMedia {
                chat,
                message,
                path,
            } => {
                // The file may come back under the same name, which must be
                // decoded afresh rather than answered with this failure.
                crate::animation::forget(ctx, &path);
                crate::image_cache::forget(ctx, &crate::util::image_uri(&path));
                let Some(media) = self
                    .conversations
                    .get_mut(&chat)
                    .and_then(|conversation| conversation.message_mut(&message))
                    .and_then(|message| message.content.media_at_mut(None))
                    .filter(|media| media.path.as_ref() == Some(&path))
                else {
                    return;
                };
                media.path = None;
                if path.is_file() {
                    // A file that does not decode is not fetched again on its
                    // own, or one that never decodes would download forever:
                    // the bubble offers the retry, as a failed download does.
                    log::warn!("a downloaded attachment could not be displayed");
                    media.state = MediaState::Failed("WhatsappBro could not display this file".into());
                } else if !matches!(media.state, MediaState::Downloading) {
                    // Gone from the disk: it downloads again like any
                    // attachment that was never downloaded.
                    media.state = MediaState::Idle;
                }
            }
            Action::PreviewImage {
                path,
                chat,
                message,
                card,
            } => {
                if crate::image_preview::can_view(&path) && path.is_file() {
                    self.open_viewer(
                        PreviewState::new(Some(path), chat, message).with_card(card),
                        ctx,
                    );
                } else {
                    self.actions.push(Action::OpenFile(path));
                }
            }
            Action::ZoomImageBy(factor) => {
                if let Some(preview) = &mut self.image_preview {
                    preview.zoom_by(factor);
                }
            }
            Action::ZoomImageIn => {
                if let Some(preview) = &mut self.image_preview {
                    preview.zoom_in();
                }
            }
            Action::ZoomImageOut => {
                if let Some(preview) = &mut self.image_preview {
                    preview.zoom_out();
                }
            }
            Action::FitImage => {
                if let Some(preview) = &mut self.image_preview {
                    preview.fit();
                }
            }
            Action::ImageActualSize => {
                if let Some(preview) = &mut self.image_preview {
                    preview.actual_size();
                }
            }
            Action::CloseImagePreview => {
                // The viewer owned the clip on screen, so leaving it releases
                // the player: a clip that kept playing had its sound over the
                // chat, and over the next picture opened from the strip.
                self.video.stop();
                self.video.set_expanded(false);
                self.image_preview = None;
                self.viewer_media.clear();
                self.viewer_media_chat = None;
                self.viewer_media_state.clear();
                self.refocus_composer(ctx);
            }
            Action::PreviewSticker(path) => {
                if path.is_file() {
                    self.sticker_view = Some(crate::image_preview::StickerPreview::new(path));
                    self.dialog = None;
                    self.picker = None;
                    // As for the image preview: the composer must not take
                    // Enter in the frame before the modal is known, and
                    // anything else keeps focus until the card takes it when
                    // the keys or a screen reader opened it.
                    let composer = crate::ui::conversation::composer_id();
                    let followed = crate::ui::overlay::followed(ctx);
                    ctx.memory_mut(|memory| {
                        if let Some(focused) = memory.focused()
                            && (focused == composer || !followed)
                        {
                            memory.surrender_focus(focused);
                        }
                    });
                }
            }
            Action::PreviewSoundSticker {
                path,
                chat,
                message,
            } => {
                if path.is_file() {
                    self.sticker_view = Some(
                        crate::image_preview::StickerPreview::new(path)
                            .with_sound(chat.clone(), message.clone()),
                    );
                    self.dialog = None;
                    self.picker = None;
                    let composer = crate::ui::conversation::composer_id();
                    let followed = crate::ui::overlay::followed(ctx);
                    ctx.memory_mut(|memory| {
                        if let Some(focused) = memory.focused()
                            && (focused == composer || !followed)
                        {
                            memory.surrender_focus(focused);
                        }
                    });
                    // Auto-play the sticker sound when opening its modal.
                    let key = crate::ui::conversation::sticker_audio_key(&message);
                    if self.player.current() != Some(key.as_str()) || !self.player.is_playing() {
                        self.actions
                            .push(Action::PlayStickerAudio { chat, message });
                    }
                }
            }
            Action::CloseStickerPreview => {
                self.sticker_audio_wanted = None;
                if let Some(preview) = self.sticker_view.take()
                    && let Some((_, msg_id)) = preview.sound()
                {
                    let key = crate::ui::conversation::sticker_audio_key(msg_id);
                    if self.player.current() == Some(key.as_str()) {
                        self.player.stop();
                    }
                }
                self.refocus_composer(ctx);
            }
            Action::ViewImage { message, card } => {
                if self.image_preview.is_none() {
                    return;
                }
                let Some(item) = self
                    .viewer_media
                    .iter()
                    .find(|item| item.id == message && item.card == card)
                    .cloned()
                else {
                    // The photo on screen, back from its motion clip, even
                    // when the album does not hold it.
                    if let Some(preview) = &mut self.image_preview
                        && preview.message() == message
                        && preview.motion().is_some()
                    {
                        self.video.stop();
                        let path = preview.path().map(std::path::Path::to_path_buf);
                        preview.show_item(path, message);
                    }
                    return;
                };
                // Stepping away from a clip that was playing stops it, and so
                // does going back from a motion clip to its photo.
                if self.video.message() != Some(item.id.as_str())
                    || self
                        .image_preview
                        .as_ref()
                        .is_some_and(|preview| preview.motion().is_some())
                {
                    self.video.stop();
                }
                // An item whose file is not here yet is shown for what it is
                // and offered for download. It is not shown as the picture
                // that happens to be on screen: that would be another file
                // under this item's name.
                let path = item.path.clone();
                if let Some(preview) = &mut self.image_preview {
                    preview.show_album_item(path, item.id.clone(), item.card);
                }
            }
            Action::ViewerStep(step) => {
                let Some(preview) = self.image_preview.as_ref() else {
                    return;
                };
                // A chat that is gone, or locked outside the open folder,
                // shows nothing more of its album: the viewer closes instead.
                if self
                    .chat(preview.chat())
                    .is_none_or(|chat| chat.locked && !self.locked_folder_open())
                {
                    self.apply(Action::CloseImagePreview, ctx);
                    return;
                }
                let Some(index) = preview.position(&self.viewer_media) else {
                    return;
                };
                // Stepping stops at either end of the album, as it always has.
                let Some(next) = index
                    .checked_add_signed(isize::from(step))
                    .filter(|next| *next < self.viewer_media.len())
                else {
                    return;
                };
                let item = self.viewer_media[next].clone();
                // Stepping away from a clip that was playing stops it, so its
                // sound does not carry over a photo.
                if self.video.message() != Some(item.id.as_str()) || preview.motion().is_some() {
                    self.video.stop();
                }
                // As above: a missing file keeps its own state.
                let path = item.path.clone();
                if let Some(preview) = &mut self.image_preview {
                    preview.show_album_item(path, item.id.clone(), item.card);
                }
            }
            Action::OpenFile(path) => {
                let allowed = crate::safety::can_open_attachment(&path);
                if allowed && matches!(path.try_exists(), Ok(false)) {
                    self.attachment_missing(path);
                } else if allowed && path.is_file() {
                    if let Err(error) = open::that_detached(&path) {
                        self.toast_error(format!("Could not open the attachment: {error}"));
                    }
                } else {
                    self.toast("For safety, open this file yourself from its folder");
                    if let Some(folder) = path.parent() {
                        self.actions.push(Action::OpenFolder(folder.to_owned()));
                    }
                }
            }
            Action::OpenLog(path) => self.backend.send(Command::OpenLog(path)),
            Action::ExportChat {
                chat,
                include_media,
            } => {
                if self.chat(&chat).is_some_and(|chat| !chat.locked) && self.chat_export.is_none() {
                    self.sync_chat_export_permission();
                    self.chat_export_sequence = self.chat_export_sequence.wrapping_add(1);
                    let request = self.chat_export_sequence;
                    self.chat_export = Some((request, Default::default()));
                    self.backend.send(Command::ExportChat {
                        request,
                        chat,
                        include_media,
                    });
                }
            }
            Action::CancelChatExport => self.backend.send(Command::CancelChatExport),
            Action::SaveAttachmentAs { path, name } => {
                self.backend
                    .send(Command::SaveAttachmentAs { source: path, name });
            }
            Action::SaveAttachments { files } => {
                self.backend.send(Command::SaveAttachments { files });
            }
            Action::OpenFolder(path) => {
                if path.is_dir() {
                    if let Err(error) = open::that_detached(&path) {
                        self.toast_error(format!("Could not open the folder: {error}"));
                    }
                } else {
                    self.toast_error("The folder is unavailable");
                }
            }
            Action::OpenUrl(url) => {
                if let Some((token, video)) = crate::safety::call_link(&url) {
                    if crate::calls::group_calls_enabled() {
                        self.join_call_link(token, video);
                    } else {
                        self.toast(crate::i18n::gettext(
                            self.locale,
                            "WhatsappBro can't join group calls yet: open the link on your phone.",
                        ));
                    }
                } else if let Some(code) = crate::safety::group_invite_code(&url) {
                    self.invite = Some(crate::model::GroupInvite {
                        code: code.clone(),
                        state: crate::model::InviteState::Loading,
                    });
                    self.dialog = Some(Dialog::JoinGroup);
                    self.backend.send(Command::PreviewInvite(code));
                } else if let Some(url) = crate::safety::external_url(&url) {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                } else {
                    self.toast_error("This link type cannot be opened from WhatsappBro");
                }
            }
            Action::CopyText(text) => {
                ctx.copy_text(text);
                self.toast("Copied");
            }
            Action::CopyImage(path) => {
                self.backend.send(Command::PrepareClipboardImage(path));
            }
            Action::DismissToast(index) => {
                if index < self.toasts.len() {
                    self.toasts.remove(index);
                }
            }
            Action::Reply(id) => {
                // Replying while editing starts a new message: the edited
                // text must not go out as the reply.
                if self.editing.take().is_some() {
                    self.composer.clear();
                    self.composer_mentions.clear();
                    self.emoji_start = None;
                    self.mention_start = None;
                    self.set_composer_cursor(ctx, 0);
                }
                self.reply_to = Some(id.clone().into());
                self.focus_composer = true;
                let loaded = self.open_chat.as_deref().is_some_and(|chat| {
                    self.conversations
                        .get(chat)
                        .is_some_and(|conversation| conversation.message(&id).is_some())
                });
                if !loaded && let Some(chat) = self.open_chat.clone() {
                    // A starred row can reply before its chat has paged to
                    // the message. The quote starts again once that page arrives.
                    self.reply_when_loaded = Some((chat, id));
                } else {
                    self.reply_when_loaded = None;
                }
            }
            Action::ReplyPrivately { chat, message } => {
                if self.open_chat.as_deref() != Some(chat.as_str())
                    || self
                        .chat(&chat)
                        .is_some_and(|source| source.locked && !self.locked_folder_open())
                {
                    return;
                }
                let Some(original) = self
                    .conversations
                    .get(&chat)
                    .and_then(|conversation| conversation.message(&message))
                    .cloned()
                else {
                    return;
                };
                let Some(recipient) = original.private_reply_recipient().map(str::to_owned) else {
                    return;
                };
                if self.chat(&recipient).is_some_and(|chat| {
                    chat.read_only || (chat.locked && !self.locked_folder_open())
                }) {
                    return;
                }
                let name = self.display_name_or(&recipient, original.sender_name.as_deref());
                self.apply(
                    Action::StartChat {
                        id: recipient.clone(),
                        name,
                        dismiss_dialog: true,
                    },
                    ctx,
                );
                if self.open_chat.as_deref() == Some(recipient.as_str()) {
                    self.reply_to = Some(crate::model::ReplyTarget {
                        id: message,
                        chat: Some(chat),
                    });
                    self.focus_composer = true;
                }
            }
            Action::CancelReply => {
                self.reply_to = None;
                self.reply_when_loaded = None;
            }
            Action::DismissLinkPreview => {
                if let Some(chat) = self.open_chat.clone()
                    && self.preview_for(&chat, &self.composer).is_some()
                    && let Some(shown) = self.composer_preview.as_mut()
                {
                    shown.state = LinkPreviewState::Dismissed;
                }
            }
            Action::SetStar {
                chat,
                message,
                starred,
            } => {
                self.backend.send(Command::SetStar {
                    chat,
                    message,
                    starred,
                });
            }
            Action::ToggleForwardRecipient(id) => {
                if !matches!(self.dialog, Some(Dialog::Forward { .. }))
                    || self.forward_reviewing
                    || self.blocklist.contains(&id)
                    || !self.chat(&id).is_some_and(Chat::can_send)
                {
                    return;
                }
                if self.forward_recipients.contains(&id) {
                    self.forward_recipients.retain(|recipient| recipient != &id);
                } else if self.forward_limit == 1 {
                    // A message that may go to one chat only: the new choice
                    // replaces the old one, as a radio button would.
                    self.forward_recipients = vec![id];
                } else if self.forward_recipients.len() < self.forward_limit {
                    self.forward_recipients.push(id);
                }
            }
            Action::ReviewForward => {
                if matches!(self.dialog, Some(Dialog::Forward { .. }))
                    && self.forward_recipients.len() > 1
                {
                    self.forward_reviewing = true;
                }
            }
            Action::BackToForwardSelection => self.forward_reviewing = false,
            Action::ConfirmForward => {
                let Some(Dialog::Forward { chat, messages }) = self.dialog.clone() else {
                    return;
                };
                // One recipient goes at once; several only from their
                // confirmation.
                let confirmed = match self.forward_recipients.len() {
                    0 => false,
                    1 => true,
                    _ => self.forward_reviewing,
                };
                if !confirmed
                    || messages.is_empty()
                    || self.forward_recipients.len() > self.forward_limit
                {
                    return;
                }
                // Recheck the complete selection before dispatch. A destination may
                // have become locked or read-only while the review was open.
                let writable: std::collections::HashSet<_> = self
                    .chats
                    .iter()
                    .filter(|chat| {
                        crate::ui::dialogs::forwardable(chat) && !self.blocklist.contains(&chat.id)
                    })
                    .map(|chat| chat.id.clone())
                    .collect();
                let count = self.forward_recipients.len();
                self.forward_recipients.retain(|id| writable.contains(id));
                if self.forward_recipients.len() != count {
                    self.forward_reviewing = false;
                    self.toast_error(
                        crate::i18n::gettext(self.locale, "A selected chat is no longer writable")
                            .into_owned(),
                    );
                    return;
                }
                let to_chats = std::mem::take(&mut self.forward_recipients);
                self.backend.send(Command::Forward {
                    from_chat: chat,
                    messages,
                    to_chats,
                });
                self.follow_sent_chat();
                self.dialog = None;
                self.forward_search.clear();
                self.forward_reviewing = false;
                self.selection = None;
            }
            Action::StartSelection => {
                // Choosing it again keeps what is already ticked.
                if let Some(chat) = self.open_chat.clone()
                    && self
                        .selection
                        .as_ref()
                        .is_none_or(|(selected, _)| *selected != chat)
                {
                    self.selection = Some((chat, Vec::new()));
                    self.selection_anchor = None;
                }
            }
            Action::SelectMessage(id) => {
                if let Some(chat) = self.open_chat.clone()
                    && self
                        .conversations
                        .get(&chat)
                        .and_then(|conversation| conversation.message(&id))
                        .is_some_and(|message| can_select(&message.content))
                {
                    self.selection = Some((chat, vec![id.clone()]));
                    self.selection_anchor = Some(id);
                }
            }
            Action::SelectRange(id) => {
                let Some((chat, ids)) = self.selection.clone() else {
                    return;
                };
                let Some(conversation) = self.conversations.get(chat.as_str()) else {
                    return;
                };
                let anchor = self.selection_anchor.clone().unwrap_or_else(|| id.clone());
                let mut ids = ids;
                add_range(&conversation.messages, &mut ids, &anchor, &id);
                self.selection = Some((chat, ids));
                self.selection_anchor = Some(id);
            }
            Action::SweepMessages { anchor, to } => {
                let Some(chat) = self.open_chat.clone() else {
                    return;
                };
                // A sweep adds to what was selected when it began, so
                // dragging back leaves out the rows it passes again.
                if self
                    .sweep
                    .as_ref()
                    .is_none_or(|sweep| sweep.chat != chat || sweep.anchor != anchor)
                {
                    let base = self
                        .selection
                        .as_ref()
                        .filter(|(selected, _)| *selected == chat)
                        .map(|(_, ids)| ids.clone())
                        .unwrap_or_default();
                    self.sweep = Some(Sweep {
                        chat: chat.clone(),
                        anchor: anchor.clone(),
                        to: to.clone(),
                        base,
                    });
                }
                {
                    let Some(sweep) = self.sweep.as_mut() else {
                        return;
                    };
                    sweep.to.clone_from(&to);
                }
                let base = self
                    .sweep
                    .as_ref()
                    .map(|sweep| sweep.base.clone())
                    .unwrap_or_default();
                let range = self.conversations.get(chat.as_str()).map(|conversation| {
                    let mut ids = base;
                    add_range(&conversation.messages, &mut ids, &anchor, &to);
                    ids
                });
                let Some(ids) = range else {
                    return;
                };
                // An open selection stays open, as its check boxes do, even
                // with nothing in it.
                let open = self
                    .selection
                    .as_ref()
                    .is_some_and(|(selected, _)| *selected == chat);
                self.selection = (open || !ids.is_empty()).then_some((chat, ids));
                self.selection_anchor = Some(to);
            }
            Action::EndSweep => self.sweep = None,
            Action::ToggleSelected(id) => {
                let mut next = self.selection.clone();
                if let Some((chat, ids)) = next.as_mut() {
                    let selectable = self
                        .conversations
                        .get(chat.as_str())
                        .and_then(|conversation| conversation.message(&id))
                        .is_some_and(|message| can_select(&message.content));
                    if !selectable {
                        return;
                    }
                    self.selection_anchor = Some(id.clone());
                    if let Some(index) = ids.iter().position(|selected| *selected == id) {
                        ids.remove(index);
                    } else {
                        ids.push(id);
                        if let Some(conversation) = self.conversations.get(chat.as_str()) {
                            let position = |id: &String| {
                                conversation
                                    .messages
                                    .iter()
                                    .position(|message| message.id == *id)
                                    .unwrap_or(usize::MAX)
                            };
                            ids.sort_by_key(position);
                        }
                    }
                }
                self.selection = next;
            }
            Action::CancelSelection => {
                self.selection = None;
                self.sweep = None;
            }
            Action::Edit(id) => {
                let open = self.open_chat.clone();
                let text =
                    open.as_deref()
                        .and_then(|chat| self.conversations.get(chat))
                        .and_then(|conversation| conversation.message(&id))
                        .and_then(|message| match &message.content {
                            Content::Text { text, .. } => Some(text.clone()),
                            _ => None,
                        })
                        .or_else(|| {
                            let chat = open.as_deref()?;
                            let entry = self.starred.iter().find(|entry| {
                                entry.message.chat == chat && entry.message.id == id
                            })?;
                            match &entry.message.content {
                                Content::Text { text, .. } => Some(text.clone()),
                                _ => None,
                            }
                        });
                if let Some(text) = text {
                    self.editing = Some(id);
                    self.composer_tools_open = false;
                    self.reply_to = None;
                    let cursor = text.chars().count();
                    self.composer = text;
                    self.composer_mentions.clear();
                    self.emoji_start = None;
                    self.mention_start = None;
                    self.set_composer_cursor(ctx, cursor);
                    self.focus_composer = true;
                }
            }
            Action::CancelEdit => {
                if self.editing.take().is_some() {
                    self.composer.clear();
                    self.composer_mentions.clear();
                    self.emoji_start = None;
                    self.mention_start = None;
                    self.set_composer_cursor(ctx, 0);
                }
            }
            Action::DeleteForEveryone { chat, id } => {
                if let Some(message) = self
                    .conversations
                    .get_mut(&chat)
                    .and_then(|conversation| conversation.message_mut(&id))
                {
                    message.content = Content::Revoked;
                }
                self.prune_selection();
                self.forget_star(&chat, &id);
                self.backend.send(Command::Revoke { chat, id });
            }
            Action::DeleteForMe { chat, id } => {
                // The message stays until WhatsApp accepts the deletion.
                // `Event::MessageDeleted` removes it and prunes the selection.
                self.backend.send(Command::DeleteLocal { chat, id });
            }
            Action::Attach { documents } => {
                if let Some(chat) = self.open_chat.clone() {
                    self.backend.send(Command::PickFiles { chat, documents });
                }
            }
            Action::SetComposerTools(open) => {
                self.composer_tools_open = open;
                if open {
                    self.picker = None;
                    self.reaction_target = None;
                    self.reaction_anchor = None;
                }
            }
            Action::SendFiles(paths) => {
                self.stage_files(paths);
                if !self.pending.is_empty() {
                    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("composer-text")));
                }
            }
            Action::SendPending {
                account,
                chat,
                caption,
                mentions,
            } => self.send_pending(account, chat, caption, mentions),
            Action::RemovePending(index) => {
                if index < self.pending.len() {
                    self.pending.remove(index);
                    self.pending_view_once &= !self.pending.is_empty();
                    self.forget_unstaged_pictures();
                }
            }
            Action::SetPendingViewOnce(view_once) => {
                self.set_pending_view_once(view_once);
            }
            Action::EditPicture(target) => {
                // Whatever was being waited for is not what is wanted now.
                self.picture_inspecting = None;
                self.picture_edit_followed = Some(crate::ui::overlay::followed(ctx));
                // Read out before anything is written back, so the borrow of
                // the strip ends here.
                let pasted = match self.staged_at(target) {
                    Some(at) => match &self.pending[at].item {
                        Pending::Picture {
                            width,
                            height,
                            rgba,
                            ..
                        } => Some((*width as u32, *height as u32, rgba.clone())),
                        Pending::File(_) | Pending::Document(_) => None,
                    },
                    None => None,
                };
                let file = match self.staged_at(target) {
                    Some(at) => match &self.pending[at].item {
                        Pending::File(path) => Some(path.clone()),
                        Pending::Picture { .. } | Pending::Document(_) => None,
                    },
                    None => None,
                };
                if let Some((width, height, rgba)) = pasted {
                    self.picture_edit = Some(crate::model::PictureEdit::new(
                        target,
                        crate::model::PictureSource::Pasted(rgba),
                        width,
                        height,
                    ));
                } else if let Some(path) = file {
                    // A picture that was cropped before opens on the original
                    // with the crop it had, so cropping it again does not
                    // stack another lossy pass on the one before it.
                    if let Some(origin) = self.picture_origins.get(&target).cloned() {
                        self.picture_edit = Some(crate::model::PictureEdit {
                            target,
                            source: origin.source,
                            width: origin.width,
                            height: origin.height,
                            crop: origin.crop,
                            turns: origin.turns,
                        });
                    } else if Pending::is_picture_file(&path) {
                        // Its size has to be read before the cropper can open
                        // on it, and only this answer may open it.
                        self.picture_inspecting = Some(target);
                        self.backend.send(Command::InspectPicture { target, path });
                    }
                }
            }
            Action::ApplyPictureEdit => {
                if let Some(edit) = self.picture_edit.take() {
                    // Held against the attachment until the file lands, so a
                    // second edit started meanwhile cannot take its origin.
                    self.picture_applying.insert(
                        edit.target,
                        crate::model::PictureOrigin {
                            source: edit.source.clone(),
                            width: edit.width,
                            height: edit.height,
                            crop: edit.crop,
                            turns: edit.turns,
                        },
                    );
                    self.backend.send(Command::ApplyPictureEdit {
                        target: edit.target,
                        source: edit.source,
                        width: edit.width,
                        height: edit.height,
                        crop: edit.crop,
                        turns: edit.turns,
                    });
                }
            }
            Action::CancelPictureEdit => {
                self.picture_edit = None;
                self.picture_inspecting = None;
            }
            Action::ClearPending => {
                self.composer.clear();
                self.composer_mentions.clear();
                self.emoji_start = None;
                self.mention_start = None;
                self.reply_to = None;
                if let Some(chat) = self.open_chat.clone() {
                    self.drafts.remove(&chat);
                    self.draft_mentions.remove(&chat);
                    self.store_draft(&chat, "");
                }
                self.pending.clear();
                self.pending_view_once = false;
                self.forget_unstaged_pictures();
            }
            Action::PlayVoice { message, path } => self.play_voice(message, path),
            Action::PlayVideo { message, path } => self.play_video(message, path),
            Action::PlayVideoWhenDownloaded(message) => {
                self.voice_chat = None;
                self.voice_wanted = None;
                self.video_wanted = self.open_chat.clone().map(|chat| (chat, message));
            }
            Action::SeekVideo { message, fraction } => self.video.seek(&message, fraction),
            Action::ToggleVideoSound => self.video.toggle_mute(),
            Action::CycleVideoSpeed => self.video.cycle_speed(),
            Action::ExpandVideo { message, path } => self.expand_video(message, path, ctx),
            Action::SeekVoice {
                message,
                path,
                fraction,
            } => {
                // One sound at a time, and the clip the reader picked wins
                // over one a run is still fetching.
                self.video.stop();
                self.voice_wanted = None;
                self.voice_chat = self.open_chat.clone();
                self.voice_clip_chat = self.open_chat.clone();
                self.sync_voice_speed();
                if let Err(error) = self.player.seek(&message, &path, fraction) {
                    self.toast_error(error);
                }
            }
            other => self.apply_more_action(other, ctx),
        }
    }
}
