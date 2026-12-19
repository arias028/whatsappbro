use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot};
use whatsapp_rust::download::MediaType;
use whatsapp_rust::features::PresencePolicy;
use whatsapp_rust::features::message_edit::{
    SecretEncKind, decrypt_secret_encrypted_with_fallback, extract_envelope,
    extract_secret_encrypted,
};
use whatsapp_rust::media::{
    AudioOptions, DocumentOptions, ImageOptions, VideoOptions, audio_message, document_message,
    image_message, video_message,
};
use whatsapp_rust::pair::NATIVE_CAMERA_DEEP_LINK_PREFIX;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::{
    Bot, BotHandle, Client, Jid, MessageBuilderExt, MessageExt, MessageField, SendOptions, wa,
};
use whatsapp_rust::send::{PinDuration, RevokeType};
use whatsapp_rust::types::events as wa_events;
use whatsapp_rust::types::message::{EncMediaType, MessageInfo, MessageSource};
use whatsapp_rust::types::presence::{ChatActivity, PresenceStatus, ReceiptType};
use whatsapp_rust::upload::UploadOptions;
use whatsapp_rust::wacore::download::{DownloadWriter, Downloadable};
use whatsapp_rust::wacore::history_sync::{HistorySyncStream, MAX_DECOMPRESSED};
use whatsapp_rust::wacore::iq::abprops;
use whatsapp_rust::wacore::store::DevicePropsOverride;
use whatsapp_rust::wacore_binary::jid::JidExt;
use whatsapp_rust::waproto::protobuf::Message as _;
use whatsapp_rust::{MediaRetryResult, MediaReuploadRequest};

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
    pub(super) async fn handle_session_deletion(&mut self, generation: u64, event: Arc<wa_events::Event>) {
        if generation == self.privacy_generation {
            self.handle_wa_event(event).await;
        }
    }

    /// Takes an event only from the connection that is still this account's.
    /// A callback from a stopped connection can be queued while the account
    /// unlinks; settling it afterwards would file its chats, notices or
    /// receipts into the archive of the account that replaced it.
    pub(super) async fn whatsapp_event(&mut self, session: u64, event: Arc<wa_events::Event>) {
        if session == self.account_session {
            self.handle_wa_event(event).await;
        }
    }

    pub(super) async fn handle_wa_event(&mut self, event: Arc<wa_events::Event>) {
        use wa_events::Event as E;
        match &*event {
            // Call signaling. An `<offer>` that should ring, and the `accept`/`reject`/`terminate`
            // that decide the call this worker already owns: the peer's answer is the only thing
            // that moves a call out of dialing, never the fact that dialing started.
            E::IncomingCall(call) => self.call_signaling(call).await,
            E::MissedCall(call) => {
                // A call that rang here is filed as it ends, under its own chat (a group call's
                // under its group); the notice is filed only for a call this device never rang.
                if !self.call_resolved(&call.call_id, None) {
                    self.missed_call_entry(call);
                }
            }
            E::CallLogSync(sync) => self.call_log_entry(
                &sync.call_id,
                Some(&sync.call_creator_jid),
                Some(sync.from_me),
                &sync.record,
            ),
            E::CallLogHistory(history) => {
                if let Some(call_id) = history.record.call_id.clone() {
                    self.call_log_entry(
                        &call_id,
                        history.call_creator_jid.as_ref(),
                        history.from_me,
                        &history.record,
                    );
                }
            }
            E::CallEndedElsewhere(call) => {
                self.call_resolved(
                    &call.call_id,
                    Some(match call.outcome {
                        whatsapp_rust::types::call::ElsewhereOutcome::Rejected => {
                            crate::calls::CallOutcome::DeclinedElsewhere
                        }
                        _ => crate::calls::CallOutcome::AnsweredElsewhere,
                    }),
                );
            }
            E::PairingQrCode(qr) => {
                // The prefix lets the phone camera open WhatsApp at Linked devices.
                self.qr = Some(format!("{NATIVE_CAMERA_DEEP_LINK_PREFIX}{}", qr.code));
                let status = self.unlinked();
                self.set_status(status);
            }
            E::PairingCode(code) => {
                self.pair_code = Some(code.code.clone());
                let status = self.unlinked();
                self.set_status(status);
            }
            E::PairingCodeError(error) => {
                self.pair_code = None;
                self.pairing_phone = None;
                self.emit(Event::Error(format!(
                    "Could not link by phone number: {}",
                    error.error
                )));
                let status = self.unlinked();
                self.set_status(status);
                // A failed phone-number request can be the last thing that
                // connection does: its QR refs may already be spent, which
                // leaves nothing to show and no code to scan. A fresh client
                // brings the QR screen back instead of an empty spinner.
                if self.qr.is_none() {
                    let _ = self.commands.send(Command::Relink);
                }
            }
            E::PairingQrCodesExhausted(exhausted) => {
                self.qr = None;
                let status = self.unlinked();
                self.set_status(status);
                // WhatsApp answers six QR refs and then ends the connection.
                // A QR-only link is shut down for good at that point, and a
                // shut-down client refuses to connect again, so reconnecting
                // it left the linking screen on "Waiting for a code from
                // WhatsApp…" forever. Only a new client over the same device
                // store asks for a fresh set of refs.
                if exhausted.disconnected {
                    let _ = self.commands.send(Command::Relink);
                }
            }
            E::PairSuccess(pair) => {
                self.qr = None;
                self.pair_code = None;
                self.pairing_phone = None;
                self.remember_identity(Some(pair.id.clone()), Some(pair.lid.clone()), None);
                self.set_status(LinkStatus::Connecting);
            }
            E::Connected(_) => {
                let (pn, lid, name) = match &self.client {
                    Some(client) => (client.pn(), client.lid(), Some(client.push_name())),
                    None => (None, None, None),
                };
                self.remember_identity(pn, lid, name);
                self.set_status(LinkStatus::Connected);
                self.fetch_blocklist();
                self.retry_message_removals();
                // A new connection may reach a phone that was away before.
                self.older_warned.clear();
                self.refresh_legacy_preferences();
                self.retry_avatars();
                self.pump_read_sync();
                self.pump_favorite_chats();
                self.poll_history.reconnect(Instant::now());
                self.push_favorites();
                self.fetch_missing_favorites();
                self.recover_favorites();
                self.recover_first_names();
                self.recover_stars();
                self.recover_link_previews();
                self.hatch_bootstrapped = false;
                self.sync_wasa_secrets();
                self.load_ai_bots();
                self.emit_status_privacy();
                self.emit_statuses();
                let _ = self.archive.retry_poll_votes();
                self.pump_poll_votes();
                if let Some(client) = self.client.clone() {
                    let me = self.me_pn.clone().and_then(|pn| Self::jid_of(&pn));
                    let commands = self.commands.clone();
                    self.presence_generation = self.presence_generation.wrapping_add(1);
                    self.online_sent = None;
                    self.presence_in_flight = false;
                    self.presence_refresh_pending = false;
                    self.announce_presence(self.online_wanted);
                    spawn_pin_limit_check(client.clone(), self.events.clone(), self.waker.clone());
                    spawn_calling_gate_log(client.clone());
                    let channels = self.commands.clone();
                    let followed = client.clone();
                    self.channel_list_generation = self.channel_list_generation.wrapping_add(1);
                    let generation = self.channel_list_generation;
                    tokio::spawn(async move {
                        // A channel's Mute lives on the channel, not in the
                        // chat's app state, so read it from the server.
                        match followed.newsletter().list_subscribed().await {
                            Ok(list) => {
                                let pictures = list
                                    .iter()
                                    .map(|channel| {
                                        (
                                            channel.jid.to_string(),
                                            super::super::ChannelPicture::of(channel),
                                        )
                                    })
                                    .collect();
                                // History sync often carries no channel name,
                                // which leaves only the bare id to show. Every
                                // id goes, named or not: the list is also what
                                // tells a followed channel from a stale one.
                                let names = list
                                    .iter()
                                    .map(|channel| (channel.jid.to_string(), channel.name.clone()))
                                    .collect();
                                let mutes = list
                                    .into_iter()
                                    .filter_map(|channel| {
                                        Some((channel.jid.to_string(), channel.muted?))
                                    })
                                    .collect();
                                let _ = channels.send(Command::ChannelNames { generation, names });
                                let _ = channels.send(Command::ChannelMutes(mutes));
                                let _ = channels.send(Command::ChannelPictures(Some(pictures)));
                            }
                            Err(error) => {
                                log::debug!("followed channels not listed: {error}");
                                let _ = channels.send(Command::ChannelPictures(None));
                            }
                        }
                    });
                    tokio::spawn(async move {
                        publish_account_privacy(&client, &commands).await;
                        if let Some(me) = me {
                            match client
                                .contacts()
                                .get_user_info(std::slice::from_ref(&me))
                                .await
                            {
                                Ok(info) => {
                                    let about = info
                                        .get(&me)
                                        .and_then(|info| info.status.clone())
                                        .filter(|about| !about.is_empty());
                                    let _ = commands.send(Command::MeInfo { about });
                                }
                                Err(error) => log::debug!("own info not fetched: {error}"),
                            }
                        }
                    });
                }
            }
            E::Disconnected(disconnected) => {
                if matches!(self.status, LinkStatus::Connected | LinkStatus::Connecting) {
                    self.set_status(LinkStatus::Disconnected {
                        reason: disconnected.reason.to_string(),
                    });
                }
            }
            E::LoggedOut(_) => self.on_logged_out().await,
            E::ConnectFailure(failure) => {
                if !failure.reason.is_logged_out() {
                    let detail = failure
                        .message
                        .as_ref()
                        .map(|message| format!(": {message}"))
                        .unwrap_or_default();
                    self.emit(Event::Error(format!(
                        "WhatsApp connection failed ({:?}){detail}",
                        failure.reason
                    )));
                }
            }
            E::StreamReplaced(_) => {
                self.emit(Event::Error(
                    "Another WhatsApp Web session replaced this one".to_owned(),
                ));
            }
            E::TemporaryBan(ban) => {
                self.set_status(LinkStatus::Failed(format!(
                    "WhatsApp has temporarily blocked this account ({:?})",
                    ban.code
                )));
            }
            E::ClientOutdated(_) => {
                self.set_status(LinkStatus::Failed(
                    "WhatsApp rejected this version of WhatsappBro. Update the app".to_owned(),
                ));
            }
            E::Messages(batch) => {
                for inbound in batch.messages.iter() {
                    self.ingest(&inbound.message, &inbound.info);
                }
            }
            E::UndecryptableMessage(undecryptable) => {
                self.ingest_undecryptable(
                    &undecryptable.info,
                    undecryptable.unavailable_type,
                    undecryptable.decrypt_fail_mode,
                );
            }
            E::Receipt(receipt) => self.on_receipt(receipt),
            E::ChatPresence(presence) => {
                self.learn_source(&presence.source);
                // Match WhatsApp: only other participants appear as typing,
                // including when our presence arrives from a linked device.
                if self.is_me(&self.canonical(&presence.source.sender)) {
                    return;
                }
                self.emit(Event::Typing {
                    chat: self.canonical(&presence.source.chat),
                    sender: self.canonical(&presence.source.sender),
                    activity: match presence.state {
                        ChatActivity::Typing => Some(crate::model::ChatActivity::Typing),
                        ChatActivity::RecordingAudio => {
                            Some(crate::model::ChatActivity::RecordingAudio)
                        }
                        _ => None,
                    },
                });
            }
            E::Presence(presence) => {
                self.emit(Event::Presence {
                    id: self.canonical(&presence.from),
                    online: presence.status != PresenceStatus::Unavailable,
                    last_seen: presence.last_seen.map(|when| when.as_secs()),
                });
            }
            E::ContactUpdate(update) => self.on_contact_update(update),
            E::GroupUpdate(update) => {
                let chat = self.canonical(&update.group_jid);
                use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction;
                // A group made on the phone can announce itself before any
                // message arrives; without a row the metadata has nowhere to land.
                // The row is dated by the notice, or it would sort last.
                if matches!(&*update.action, GroupNotificationAction::Create { .. })
                    && !self.predates_removal(&chat, update.timestamp.as_secs())
                {
                    self.ensure_chat(&chat, None);
                    let _ = self
                        .archive
                        .touch_activity(&chat, update.timestamp.as_secs());
                    self.emit_chat(&chat);
                }
                if let GroupNotificationAction::Description { description, .. } = &*update.action {
                    *self.description_generation.entry(chat.clone()).or_default() += 1;
                    self.ensure_chat(&chat, None);
                    if self
                        .archive
                        .set_group_description(&chat, description.as_deref().unwrap_or_default())
                        .is_ok()
                    {
                        self.emit_chat(&chat);
                    }
                }
                if let GroupNotificationAction::Ephemeral { expiration, .. } = &*update.action {
                    let timestamp = update.timestamp.as_secs();
                    // Message removal does not order a timer setting, so a
                    // newer setting that predates a clear still applies. Only
                    // a chat removed outright is not brought back by one.
                    let deleted = self.archive.chat(&chat).ok().flatten().is_none()
                        && self.predates_removal(&chat, timestamp);
                    if !deleted {
                        self.ensure_chat(&chat, None);
                        let accepted = self
                            .archive
                            .set_ephemeral(&chat, *expiration, timestamp)
                            .unwrap_or(false);
                        log::debug!(
                            target: "whatsappbro::disappearing",
                            "group timer update: duration={expiration}s timestamp={timestamp} accepted={accepted}"
                        );
                        if accepted {
                            // The actor may arrive as a LID or a phone number.
                            // With neither, the notice names nobody rather than
                            // claiming we made a change we did not.
                            // A notice may name the actor only by a privacy
                            // id. The notification carries the phone number
                            // beside it, so learn the pair and name the
                            // contact rather than "Unknown".
                            if let (Some(lid), Some(pn)) =
                                (&update.participant, &update.participant_pn)
                            {
                                self.learn_pair(lid, pn);
                            }
                            let raw_actor = update
                                .participant_pn
                                .as_ref()
                                .or(update.participant.as_ref());
                            let actor =
                                raw_actor.map(|jid| self.canonical(jid)).unwrap_or_default();
                            let from_me = !actor.is_empty() && actor == self.me();
                            // Two notifications without an id must not share a
                            // key: the fallback carries the timestamp, action,
                            // actor and duration that tell them apart. The key
                            // uses the server's own actor id, not the resolved
                            // name, so learning a privacy-id mapping cannot
                            // change it and duplicate the notice on redelivery.
                            let key_actor = raw_actor
                                .map(|jid| jid.to_string())
                                .unwrap_or_else(|| "unknown".to_owned());
                            let id = match update.notification_id.as_deref() {
                                Some(notification) => format!(
                                    "{}{}-{}",
                                    crate::model::TIMER_NOTICE_PREFIX,
                                    notification,
                                    update.action_index
                                ),
                                None => format!(
                                    "{}{}-{}-{}-{}",
                                    crate::model::TIMER_NOTICE_PREFIX,
                                    timestamp,
                                    update.action_index,
                                    key_actor,
                                    expiration
                                ),
                            };
                            self.file_timer_notice(
                                &chat,
                                &id,
                                actor,
                                from_me,
                                timestamp,
                                *expiration,
                                update.notify.as_deref(),
                            );
                            self.emit_chat(&chat);
                        }
                    }
                }
                // Who may edit the group's info changes at once; the refresh
                // below confirms it along with everything else.
                let locked = match &*update.action {
                    GroupNotificationAction::Locked { .. } => Some(true),
                    GroupNotificationAction::Unlocked => Some(false),
                    _ => None,
                };
                if let Some(locked) = locked
                    && self.archive.set_info_locked(&chat, locked).is_ok()
                {
                    self.emit_chat(&chat);
                }
                self.request_group_info(&chat, true);
            }
            E::ArchiveUpdate(update) => {
                let chat = self.canonical(&update.jid);
                // The update can arrive before history creates the chat.
                self.ensure_chat(&chat, None);
                let _ = self.archive.set_archived_at(
                    &chat,
                    update.action.archived.unwrap_or(false),
                    update.timestamp.as_millis(),
                );
                self.emit_chat(&chat);
            }
            E::PinUpdate(update) => {
                let chat = self.canonical(&update.jid);
                self.ensure_chat(&chat, None);
                let _ = self.archive.set_pinned_at(
                    &chat,
                    update.action.pinned.unwrap_or(false),
                    update.timestamp.as_millis(),
                );
                self.emit_chat(&chat);
            }
            E::MuteUpdate(update) => {
                let chat = self.canonical(&update.jid);
                // App state keeps mutes of channels long unfollowed, and a
                // channel's own Mute comes from the server's list instead.
                // Such a mute must not file an empty "Unknown" channel.
                if chat.ends_with("@newsletter") && matches!(self.archive.chat(&chat), Ok(None)) {
                    return;
                }
                self.ensure_chat(&chat, None);
                let until = if update.action.muted.unwrap_or(false) {
                    Some(seconds(update.action.mute_end_timestamp.unwrap_or(0)))
                } else {
                    None
                };
                let _ =
                    self.archive
                        .set_muted_at(&chat, until, update.timestamp.as_millis());
                self.emit_chat(&chat);
            }
            E::RemoveRecentStickerUpdate(update) => self.recent_sticker_removed(update),
            E::FavoriteStickerUpdate(update) => self.favorite_sticker_update(update),
            E::FavoritesUpdate(update) => self.favorite_chats_update(update),
            E::StarUpdate(update) => self.star_update(update),
            E::LockChatUpdate(update) => {
                let chat = self.canonical(&update.jid);
                self.ensure_chat(&chat, None);
                let locked = update.action.locked.unwrap_or(false);
                let _ =
                    self.archive
                        .set_locked_at(&chat, locked, update.timestamp.as_millis());
                self.emit_chat(&chat);
            }
            E::DeleteChatUpdate(update) => {
                log::info!("chat removal: received delete update");
                let chat = self.canonical_sync_chat(&update.jid).await;
                let through = removal_point(
                    update
                        .action
                        .message_range
                        .as_option()
                        .and_then(|range| range.last_message_timestamp),
                    update.timestamp.as_secs(),
                );
                self.remove_chat(&chat, through, update.delete_media);
            }
            E::ClearChatUpdate(update) => {
                log::info!("chat removal: received clear update");
                let chat = self.canonical_sync_chat(&update.jid).await;
                let through = removal_point(
                    update
                        .action
                        .message_range
                        .as_option()
                        .and_then(|range| range.last_message_timestamp),
                    update.timestamp.as_secs(),
                );
                let _ = self.empty_chat(&chat, through, update.delete_media);
            }
            E::DeleteMessageForMeUpdate(update) => {
                self.canonical_sync_chat(&update.chat_jid).await;
                let outcome =
                    self.delete_message_here(&update.chat_jid.to_string(), &update.message_id);
                // One line per deletion, with no ids, numbers or contents:
                // enough to tell one that named no copy here from one that
                // never arrived, whichever account it came to.
                log::info!(
                    "message removal: phone deleted a message for me, from_me={} full_sync={} here={outcome:?}",
                    update.from_me,
                    update.from_full_sync
                );
            }
            E::MarkChatAsReadUpdate(update) => {
                let chat = self.canonical(&update.jid);
                self.ensure_chat(&chat, None);
                if update.action.read.unwrap_or(true) {
                    let through = update
                        .action
                        .message_range
                        .as_option()
                        .and_then(|range| range.last_message_timestamp);
                    if let Some(through) = through {
                        let _ = self.archive.mark_read_through(&chat, seconds(through));
                    } else {
                        let _ = self.archive.mark_read(&chat);
                    }
                    let _ = self.archive.set_marked_unread(&chat, false);
                } else {
                    // Marked unread on another device: the empty dot, as the
                    // phone shows it, with any real count kept.
                    let _ = self.archive.finish_read_sync(&chat, i64::MAX);
                    let _ = self.archive.set_marked_unread(&chat, true);
                }
                self.emit_chat(&chat);
            }
            E::HistorySync(lazy) => self.on_history_sync(lazy).await,
            E::StatusPrivacyUpdate(update) => {
                self.emit(Event::StatusPrivacy(statuses::summarize_privacy(Some(
                    &update.action,
                ))));
            }
            E::DisappearingModeChanged(update) => {
                // This is a contact's default for new conversations, not a
                // timer change in an existing chat. Per-chat changes arrive
                // as EPHEMERAL_SETTING or a typed group Ephemeral action.
                let id = self.canonical(&update.from);
                let timestamp = update.setting_timestamp.as_secs();
                if self.is_me(&id) {
                    let stored = self
                        .archive
                        .meta("default_ephemeral_setting_timestamp")
                        .ok()
                        .flatten()
                        .and_then(|value| value.parse::<i64>().ok())
                        .unwrap_or_default();
                    if timestamp >= stored {
                        let _ = self
                            .archive
                            .set_meta("default_ephemeral_expiration", &update.duration.to_string());
                        let _ = self.archive.set_meta(
                            "default_ephemeral_setting_timestamp",
                            &timestamp.to_string(),
                        );
                    }
                }
            }
            E::PictureUpdate(update) => {
                let id = self.canonical(&update.jid);
                self.refresh_avatar(id, update.removed);
            }
            E::UserAboutUpdate(update) if self.is_me(&self.canonical(&update.jid)) => {
                let _ = self.archive.set_meta("me_about", &update.status);
                self.me_about = Some(update.status.clone()).filter(|about| !about.is_empty());
                self.emit(self.me_event());
            }
            E::UnarchiveChatsSettingUpdate(update) => {
                match self.archive.set_unarchive_chats_at(
                    update.unarchive_chats,
                    update.timestamp.as_millis(),
                ) {
                    Ok(unarchive) => {
                        self.phone_unarchive_chats = Some(unarchive);
                        self.phone_unarchive_unread = false;
                    }
                    Err(error) => {
                        log::warn!("could not store the phone's archive setting: {error}")
                    }
                }
            }
            E::DisableLinkPreviewsUpdate(update) => {
                // The phone has spoken, stored or not, so the end of a
                // snapshot must not take its silence for the default.
                self.link_previews_unknown = false;
                match self.archive.set_link_previews_disabled_at(
                    update.previews_disabled,
                    update.timestamp.as_millis(),
                ) {
                    Ok(disabled) => {
                        self.link_previews_disabled = disabled;
                        self.emit(Event::LinkPreviewsDisabled(disabled));
                    }
                    Err(error) => {
                        log::warn!("could not store the phone's link preview setting: {error}")
                    }
                }
            }
            E::SelfPushNameUpdated(update) => {
                self.me_name = Some(update.new_name.clone());
                let _ = self.archive.set_meta("me_name", &update.new_name);
                self.emit(self.me_event());
                self.push_name_synced();
            }
            E::OfflineSyncCompleted(_) => self.emit_chats(),
            E::ServerAck(ack) => self.server_ack(ack),
            _ => {}
        }
    }

    /// Sends a new display name and About text; each `None` stays as it is.
    pub(super) fn set_profile(&mut self, name: Option<String>, about: Option<String>) {
        let Some(client) = self.client.clone() else {
            self.emit(Event::Error(
                "Connect to WhatsApp to change your profile.".to_owned(),
            ));
            return;
        };
        let commands = self.commands.clone();
        let events = self.events.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            let profile = client.profile();
            let mut saved_name = None;
            if let Some(name) = name {
                match profile.set_push_name(&name).await {
                    Ok(outcome) => {
                        if let whatsapp_rust::PushNameOutcome::SyncPending { source } = outcome {
                            log::warn!("name changed, but not yet synced to the phone: {source}");
                        }
                        saved_name = Some(name);
                    }
                    Err(error) => {
                        let _ = events
                            .send(Event::Error(format!("Could not change your name: {error}")));
                    }
                }
            }
            let mut saved_about = None;
            if let Some(about) = about {
                match profile.set_status_text(&about).await {
                    Ok(()) => saved_about = Some(about),
                    Err(error) => {
                        let _ = events.send(Event::Error(format!(
                            "Could not change your About: {error}"
                        )));
                    }
                }
            }
            if saved_name.is_some() || saved_about.is_some() {
                let _ = commands.send(Command::ProfileSaved {
                    name: saved_name,
                    about: saved_about,
                    picture: false,
                });
            }
            waker.wake();
        });
    }

    pub(super) fn remember_identity(&mut self, pn: Option<Jid>, lid: Option<Jid>, name: Option<String>) {
        if let Some(pn) = pn {
            let pn = pn.to_non_ad_string();
            let _ = self.archive.set_meta("me_pn", &pn);
            self.me_pn = Some(pn);
        }
        if let Some(lid) = lid {
            let lid = lid.to_non_ad_string();
            let _ = self.archive.set_meta("me_lid", &lid);
            self.me_lid = Some(lid);
        }
        if let (Some(pn), Some(lid)) = (self.me_pn.clone(), self.me_lid.clone())
            && let (Some(pn), Some(lid)) = (Self::jid_of(&pn), Self::jid_of(&lid))
        {
            self.learn_pair(&lid, &pn);
        }
        if let Some(name) = name.filter(|name| !name.is_empty()) {
            let _ = self.archive.set_meta("me_name", &name);
            self.me_name = Some(name);
        }
        self.emit(self.me_event());
    }

    pub(super) async fn on_logged_out(&mut self) {
        self.stop_chat_export().await;
        self.contact_generation = self.contact_generation.wrapping_add(1);
        self.privacy_generation = self.privacy_generation.wrapping_add(1);
        self.message_removals_in_flight.clear();
        self.send_turns.clear();
        // End any call the old account was on before its data is cleared. A runtime left standing
        // would keep running for an account that is gone, hold the next account's calls off, and
        // later write its record into the archive this logout is about to clear.
        self.shutdown_call().await;
        self.edits.clear();
        self.sticker_download_failed.clear();
        self.sticker_clicked.clear();
        self.sticker_retried.clear();
        self.sticker_arrivals = 0;
        self.stop_bot().await;
        if let Err(error) = self.archive.clear() {
            log::warn!("could not clear the archive: {error}");
        }
        self.lid_to_pn.clear();
        self.contacts.clear();
        self.group_info_requested.clear();
        self.group_info_queue.clear();
        self.group_info_tries.clear();
        self.group_info_retry.clear();
        self.presence_subscribed.clear();
        self.read_sync = ReadSync::default();
        self.favorite_chats = Default::default();
        self.poll_sending.clear();
        self.interactive_sending.clear();
        self.poll_history = Default::default();
        self.prefetch.reset_session();
        self.late_older.clear();
        self.older_ids_match = false;
        self.forward_queue = None;
        self.pending_older.clear();
        self.pending_avatars.clear();
        // A star request belongs to the account that just left. A task that
        // finishes after logout must not write the next account, whose
        // generations start over.
        self.star_generation.clear();
        self.archive_requests.clear();
        self.pin_generation.clear();
        // Pin answers carry the same session as star answers.
        self.star_session = self.star_session.wrapping_add(1);
        // A change or ack sent under the old account belongs to that account:
        // the next one must not inherit it, and a completion it discarded
        // cannot clear the saving state itself, so the interface drops that
        // with the rest of the account's state on logout.
        self.awaiting_ack.clear();
        self.early_acks.clear();
        self.account_session = self.account_session.wrapping_add(1);
        self.group_pictures_sent.clear();
        self.me_pn = None;
        self.me_lid = None;
        self.me_name = None;
        self.me_about = None;
        self.qr = None;
        self.pair_code = None;
        self.pairing_phone = None;
        self.set_syncing(false);
        let session = self.dirs.session_db();
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut path = session.clone().into_os_string();
            path.push(suffix);
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_dir_all(self.dirs.avatar_cache_dir());
        let _ = std::fs::remove_dir_all(self.dirs.media_cache_dir());
        self.emit(Event::Chats(Vec::new()));
        self.emit_labels();
        self.emit(Event::Drafts(Vec::new()));
        self.privacy_ready = false;
        self.privacy_confirmed = false;
        self.privacy_snapshot = false;
        self.phone_unarchive_chats = None;
        self.phone_unarchive_unread = false;
        // The next account's phone has said nothing yet.
        self.link_previews_disabled = true;
        self.link_previews_unknown = true;
        self.link_previews_reading = false;
        self.emit(Event::LinkPreviewsDisabled(true));
        // Reads for the unlinked account must not be answered for the next.
        self.withheld_pages.clear();
        self.early.clear();
        self.privacy_reveal_at = None;
        self.privacy_attempts = 0;
        self.privacy_warned = false;
        self.privacy_recovering = false;
        self.privacy_retry = Instant::now();
        self.set_status(LinkStatus::LoggedOut);
        // Recreate the store so the next connection starts linking.
        self.start_bot().await;
    }

    pub(super) fn on_contact_update(&mut self, update: &wa_events::ContactUpdate) {
        if let (Some(lid), Some(pn)) = (&update.action.lid_jid, &update.action.pn_jid)
            && let (Some(lid), Some(pn)) = (Self::jid_of(lid), Self::jid_of(pn))
        {
            self.learn_pair(&lid, &pn);
        }
        let id = self.canonical(&update.jid);
        let name = update
            .action
            .full_name
            .clone()
            .or_else(|| update.action.first_name.clone())
            .filter(|name| !name.is_empty());
        let first_name = update
            .action
            .first_name
            .clone()
            .filter(|first| name.is_some() && !first.is_empty());
        let contact = self.contacts.entry(id.clone()).or_insert_with(|| Contact {
            id: id.clone(),
            ..Contact::default()
        });
        if contact.full_name == name && contact.first_name == first_name {
            return;
        }
        contact.full_name = name;
        contact.first_name = first_name;
        let contact = contact.clone();
        if let Err(error) = self.archive.upsert_contact(&contact) {
            log::warn!("could not save a contact: {error}");
        }
        self.emit(Event::Contacts(vec![contact]));
        self.refresh_chat_name(&id);
    }

    pub(super) fn on_receipt(&mut self, receipt: &wa_events::Receipt) {
        self.learn_source(&receipt.source);
        let chat = self.canonical(&receipt.source.chat);
        log::debug!(
            "receipt {:?} from {} (chat {chat}, from me: {}, offline: {}) for {:?}",
            receipt.r#type,
            receipt.source.sender,
            receipt.source.is_from_me,
            receipt.offline,
            receipt.message_ids
        );
        let status = match receipt.r#type {
            ReceiptType::Delivered => Delivery::Delivered,
            // An inactive-device receipt still means delivered.
            ReceiptType::Inactive => Delivery::Delivered,
            ReceiptType::Read => Delivery::Read,
            ReceiptType::Played => Delivery::Played,
            ReceiptType::ReadSelf | ReceiptType::PlayedSelf => {
                if receipt.source.chat.is_status_broadcast() {
                    for id in &receipt.message_ids {
                        if self.archive.mark_status_viewed(id).unwrap_or(false)
                            && let Ok(Some(item)) = self.archive.status_by_id(id)
                        {
                            self.emit(Event::StatusUpdated(item));
                        }
                    }
                    return;
                }
                let played = receipt.r#type == ReceiptType::PlayedSelf;
                // The receipt time is when the phone read, not the position
                // it read through. A delayed receipt must leave newer messages.
                let mut read = vec![chat.clone()];
                for id in &receipt.message_ids {
                    // A contact's broadcast-list message is filed in the chat
                    // with them, while its read names the list.
                    let chat = if receipt.source.chat.is_broadcast_list() {
                        self.archive
                            .broadcast_list_chat(&chat, id)
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| chat.clone())
                    } else {
                        chat.clone()
                    };
                    match self.archive.message(&chat, id) {
                        Ok(Some(message)) if !message.from_me => {
                            let _ = self.archive.mark_read_to(&chat, id);
                            if played {
                                self.store_played(&chat, id);
                            }
                        }
                        // Offline, messages are filed in batches after their
                        // receipts: the read applies once the message is.
                        Ok(None) if !receipt.source.chat.is_status_broadcast() => {
                            self.early.wait_read(&chat, id, played);
                        }
                        _ => {}
                    }
                    if !read.contains(&chat) {
                        read.push(chat);
                    }
                }
                for chat in read {
                    self.emit_chat(&chat);
                }
                return;
            }
            // Own-device delivery counts as read only in the self chat.
            ReceiptType::Sender if chat == self.me() => Delivery::Read,
            _ => return,
        };
        let at = receipt.timestamp.as_secs();
        if ChatKind::from_id(&chat) == ChatKind::Group {
            let recipient = self.canonical(&receipt.source.sender);
            if self.is_me(&recipient) {
                return;
            }
            for id in &receipt.message_ids {
                // A receipt for a message we have not archived yet is kept
                // until the message arrives; see `settle_early_receipts`.
                if self
                    .archive
                    .message(&chat, id)
                    .ok()
                    .flatten()
                    .is_some_and(|row| !row.from_me)
                {
                    continue;
                }
                match self
                    .archive
                    .group_receipt(&chat, id, &recipient, status, at)
                {
                    Ok(true) => self.emit_message(&chat, id),
                    Ok(false) => {}
                    Err(error) => log::warn!("could not file a group receipt: {error}"),
                }
                if self.watching_receipts(&chat, id) {
                    self.emit_receipts();
                }
            }
            self.emit_chat(&chat);
            return;
        }
        let mut newest = 0;
        let mut changed = 0;
        for id in &receipt.message_ids {
            if !receipt.source.chat.is_status_broadcast()
                && matches!(self.archive.message(&chat, id), Ok(None))
            {
                let recipient = chat.clone();
                if let Err(error) = self.archive.file_receipt(&chat, id, &recipient, status, at) {
                    log::warn!("could not keep an early receipt: {error}");
                }
                continue;
            }
            match self.archive.set_status(&chat, id, status, at) {
                Ok(true) => {
                    changed += 1;
                    self.emit_message(&chat, id);
                }
                Ok(false) => {}
                Err(_error) => log::warn!("could not file a receipt"),
            }
            if let Ok(Some(message)) = self.archive.message(&chat, id) {
                newest = newest.max(message.timestamp);
            }
        }
        log::debug!(
            "receipt moved {changed} of {} messages in {chat} to {status:?}",
            receipt.message_ids.len()
        );
        // Read receipts advance all earlier messages.
        if status >= Delivery::Read
            && newest > 0
            && let Ok(ids) = self.archive.advance_statuses(&chat, newest, status, at)
        {
            for id in ids {
                self.emit_message(&chat, &id);
            }
        }
        self.emit_chat(&chat);
    }

    /// Hourly, as opening the archive only does it at startup.
    pub(super) fn prune_waiting_receipts(&mut self) {
        if self.receipts_pruned.elapsed() < Duration::from_secs(60 * 60) {
            return;
        }
        self.receipts_pruned = Instant::now();
        self.early.prune(Instant::now());
        if let Err(error) = self.archive.prune_waiting_receipts() {
            log::warn!("could not drop stale receipts: {error}");
        }
    }

    pub(super) fn watching_receipts(&self, chat: &str, id: &str) -> bool {
        self.receipts_watch
            .as_ref()
            .is_some_and(|(watched, message)| watched == chat && message == id)
    }

    /// Sends the followed message's receipts, with privacy ids resolved as far
    /// as they are known.
    pub(super) fn emit_receipts(&self) {
        let Some((chat, message)) = self.receipts_watch.clone() else {
            return;
        };
        let recipients = match self.archive.receipts(&chat, &message) {
            Ok(recipients) => recipients,
            Err(error) => {
                log::warn!("could not load a message's receipts: {error}");
                return;
            }
        };
        let recipients = recipients
            .into_iter()
            .map(|recipient| crate::model::Recipient {
                id: self.canonical_str(&recipient.id),
                ..recipient
            })
            .filter(|recipient| !self.is_me(&recipient.id))
            .collect();
        self.emit(Event::Receipts(crate::model::MessageReceipts {
            chat,
            message,
            recipients,
        }));
    }

    /// Applies receipts that arrived before one of our messages. Messages we
    /// send from another device reach us after their recipients' receipts
    /// often enough: receipts are handled while messages are still decrypted.
    ///
    /// Such a group message has no saved audience. The group's current members
    /// are the best record of who it went to, so they become its audience;
    /// without one, its ticks could never pass "sent".
    pub(super) fn settle_early_receipts(&mut self, chat: &str, id: &str) {
        if !matches!(self.archive.message(chat, id), Ok(Some(_))) {
            return;
        }
        if ChatKind::from_id(chat) == ChatKind::Group {
            if !self.archive.has_group_audience(chat, id).unwrap_or(true) {
                let members = self
                    .archive
                    .chat(chat)
                    .ok()
                    .flatten()
                    .map(|chat| chat.participants)
                    .unwrap_or_default();
                if !members.is_empty() {
                    self.save_group_recipients(chat, id, &members);
                }
            }
            match self.archive.settle_group(chat, id) {
                Ok(true) => self.emit_message(chat, id),
                Ok(false) => {}
                Err(error) => log::warn!("could not apply early group receipts: {error}"),
            }
            if self.watching_receipts(chat, id) {
                self.emit_receipts();
            }
            return;
        }
        match self.archive.settle_direct(chat, id) {
            Ok(Some((status, at))) => {
                self.emit_message(chat, id);
                // As with a live read receipt, earlier messages were read too.
                if status >= Delivery::Read
                    && let Ok(Some(message)) = self.archive.message(chat, id)
                    && let Ok(ids) =
                        self.archive
                            .advance_statuses(chat, message.timestamp, status, at)
                {
                    for id in ids {
                        self.emit_message(chat, &id);
                    }
                }
                self.emit_chat(chat);
            }
            Ok(None) => {}
            Err(error) => log::warn!("could not apply early receipts: {error}"),
        }
    }

    /// Keeps the members' receipts the phone reported for one of our older
    /// group messages. They may be only some of the members.
    pub(super) fn file_history_receipts(&mut self, chat: &str, id: &str, receipts: &[wa::UserReceipt]) {
        let mut rows = Vec::new();
        for receipt in receipts {
            let recipient = self.canonical_str(&receipt.user_jid);
            if self.is_me(&recipient) {
                continue;
            }
            for (status, at) in [
                (Delivery::Delivered, receipt.receipt_timestamp),
                (Delivery::Read, receipt.read_timestamp),
                (Delivery::Played, receipt.played_timestamp),
            ] {
                if let Some(at) = at {
                    rows.push((recipient.clone(), status, at));
                }
            }
        }
        if rows.is_empty() {
            return;
        }
        match self.archive.file_receipts(chat, id, &rows) {
            Ok(true) => self.emit_message(chat, id),
            Ok(false) => {}
            Err(error) => log::warn!("could not keep history receipts: {error}"),
        }
    }

    /// Returns raw mention tokens and canonical ids.
    pub(super) fn mentions_of(&self, raw: &[String]) -> Vec<MentionRef> {
        raw.iter()
            .filter_map(|jid| {
                if jid == crate::mentions::ALL_ID {
                    return Some(crate::mentions::everyone_ref());
                }
                let user = jid.split('@').next()?.to_owned();
                if user.is_empty() {
                    return None;
                }
                Some(MentionRef {
                    user,
                    id: self.canonical_str(jid),
                })
            })
            .collect()
    }

    /// Whether this chat may mention everyone and `text` carries `@all`.
    pub(super) fn wants_mention_all(&self, chat: &str, text: &str) -> bool {
        crate::mentions::has_everyone_token(text)
            && self
                .archive
                .chat(chat)
                .ok()
                .flatten()
                .is_some_and(|chat| chat.can_mention_everyone())
    }

}
