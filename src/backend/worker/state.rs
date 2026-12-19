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
    pub(super) fn ephemeral_expiration(&self, chat: &str) -> Option<u32> {
        self.archive
            .ephemeral_expiration(chat)
            .ok()
            .flatten()
            .filter(|expiration| *expiration > 0)
    }

    pub(super) fn default_ephemeral_expiration(&self) -> Option<u32> {
        self.archive
            .meta("default_ephemeral_expiration")
            .ok()
            .flatten()
            .and_then(|value| value.parse().ok())
    }

    pub(super) fn apply_ephemeral(&self, chat: &str, message: &mut wa::Message) -> Option<u32> {
        apply_ephemeral_expiration(message, self.ephemeral_expiration(chat))
    }

    pub(super) fn emit(&self, mut event: Event) {
        if let Event::Syncing(syncing) = &mut event {
            *syncing |= !self.privacy_ready;
        }
        // An upgraded archive has no reliable lock state until the library's
        // authenticated replay has completed. Keep private content off the UI
        // and out of notifications during recovery, including failed retries.
        // A call is withheld too: its chat may be locked, and until the lock collection is loaded
        // the interface cannot know it, so an incoming call would take the window and name a
        // hidden caller. It is re-sent from `reveal_private_content` once the locks are known, so
        // a call that arrived mid-recovery still rings rather than being lost.
        if !self.privacy_ready
            && matches!(
                event,
                Event::Blocklist { .. }
                    | Event::BlocklistMapped { .. }
                    | Event::Chats(_)
                    | Event::Drafts(_)
                    | Event::ChatHits { .. }
                    | Event::ChatUpdated(_)
                    | Event::Messages { .. }
                    | Event::MessageUpdated(_)
                    | Event::Incoming { .. }
                    | Event::Contacts(_)
                    | Event::SearchHits { .. }
                    | Event::Labels(_)
                    | Event::Typing { .. }
                    | Event::Call(_)
                    | Event::PhoneOnlyCall(_)
                    | Event::CallDevices(_)
                    | Event::StarredList(_)
                    | Event::Pins { .. }
                    | Event::ChatShared { .. }
                    | Event::ChatSharedChanged(_)
                    | Event::ChatMedia { .. }
            )
        {
            return;
        }
        let _ = self.events.send(event);
        self.waker.wake();
    }

    /// Syncs a chat setting to the phone without blocking the worker.
    pub(super) fn tell_phone<F, Fut>(&self, chat: &str, call: F)
    where
        F: FnOnce(Arc<Client>, Jid) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(chat)) else {
            return;
        };
        tokio::spawn(async move {
            if call(client, jid).await.is_err() {
                log::warn!("could not synchronize a chat preference");
            }
        });
    }

    /// The chat's newest message the phone has: a send still pending or
    /// failed here may never have reached it, and a disappearing-timer notice
    /// was filed under an id the phone never issued. Either is no boundary
    /// there, though the notice keeps its place in the transcript.
    pub(super) fn newest_on_phone(&self, chat: &str) -> Result<Option<Message>, rusqlite::Error> {
        Ok(self
            .archive
            .messages(chat, None, PHONE_RANGE_LOOKBACK)?
            .into_iter()
            .rev()
            .find(Message::known_to_phone))
    }

    /// Stars or unstars one message for every linked device.
    pub(super) fn next_star_generation(&mut self, chat: &str, id: &str) -> u64 {
        let slot = self
            .star_generation
            .entry((chat.to_owned(), id.to_owned()))
            .or_insert(0);
        *slot = slot.wrapping_add(1);
        *slot
    }

    pub(super) fn set_star(&mut self, chat: ChatId, id: String, starred: bool) {
        let generation = self.next_star_generation(&chat, &id);
        let session = self.star_session;
        let commands = self.commands.clone();
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            // The batch counts every attempt, so a refusal it never heard
            // about would leave its toast open. Report it like any other.
            let _ = commands.send(Command::Starred {
                chat,
                message: id,
                starred,
                generation,
                session,
                result: Err("Not connected to WhatsApp".to_owned()),
            });
            return;
        };
        let Ok(Some(target)) = self.archive.message(&chat, &id) else {
            let _ = commands.send(Command::Starred {
                chat,
                message: id,
                starred,
                generation,
                session,
                result: Err("This message is not on this computer".to_owned()),
            });
            return;
        };
        let from_me = target.from_me;
        let participant = (jid.is_group() && !from_me)
            .then(|| target.sender.clone())
            .and_then(|sender| Self::jid_of(&sender));
        tokio::spawn(async move {
            let actions = client.chat_actions();
            let target = whatsapp_rust::MessageId::new(&id).and_then(|message_id| {
                whatsapp_rust::MessageRef::new(&jid, message_id, participant.as_ref(), from_me)
            });
            let result = match target {
                Ok(target) if starred => actions
                    .star_message(&target)
                    .await
                    .map_err(|error| error.to_string()),
                Ok(target) => actions
                    .unstar_message(&target)
                    .await
                    .map_err(|error| error.to_string()),
                // Only an empty id or a group message without its author fails here.
                Err(error) => Err(error.to_string()),
            };
            let _ = commands.send(Command::Starred {
                chat,
                message: id,
                starred,
                generation,
                session,
                result,
            });
        });
    }

    /// A star or unstar made on the phone, or on another linked device.
    pub(super) fn star_update(&mut self, update: &wa_events::StarUpdate) {
        let chat = self.canonical(&update.chat_jid);
        let id = update.message_id.clone();
        let starred = update.action.starred.unwrap_or(false);
        let at = update.timestamp.as_secs();
        // An older event loses to the stored time and must not cancel a
        // request that is still in flight. Only a row that actually changed
        // retires that request.
        match self
            .archive
            .set_star(&chat, &id, starred, at, update.from_full_sync)
        {
            Ok(true) => {
                self.next_star_generation(&chat, &id);
                self.emit(Event::StarChanged {
                    chat,
                    message: id,
                    starred,
                    local: false,
                });
            }
            Ok(false) => {}
            Err(error) => log::warn!("could not store a star from the phone: {error}"),
        }
    }

    /// Deletes attachment files that belonged to a removed chat. Only the
    /// app's own media cache is touched; anything the user saved elsewhere
    /// stays where it is.
    pub(super) fn drop_cached_media(&self, paths: &[std::path::PathBuf]) {
        let Ok(cache) = self.dirs.media_cache_dir().canonicalize() else {
            return;
        };
        for path in paths {
            let Ok(path) = path.canonicalize() else {
                continue;
            };
            if !path.starts_with(&cache) {
                continue;
            }
            if let Err(error) = std::fs::remove_file(path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("could not remove a cached attachment");
            }
        }
    }

    /// Deletes a chat and stops everything that could still bring it back.
    pub(super) fn remove_chat(&mut self, chat: &str, through: i64, delete_media: bool) {
        // A group we left would otherwise keep being asked for metadata and
        // log a 403 or 404 for every attempt.
        self.group_info_queue.retain(|id| id != chat);
        self.group_info_retry.retain(|(_, id)| id != chat);
        self.group_info_requested.remove(chat);
        self.group_info_tries.remove(chat);
        self.cancel_chat_export_for(chat);
        match self.archive.remove_chat_through(chat, through, true) {
            Ok(removed) => {
                self.pending_older.remove(chat);
                self.late_older.retain(|late| late.chat != chat);
                self.prefetch.forget_chat(chat);
                if delete_media {
                    self.drop_cached_media(&removed.media);
                }
                if removed.existed {
                    if self.archive.chat(chat).ok().flatten().is_none() {
                        self.cancel_archive(chat);
                        log::info!("chat removal: deleted cached chat");
                        self.emit(Event::ChatRemoved {
                            chat: chat.to_owned(),
                        });
                    } else {
                        log::info!("chat removal: retained messages newer than deletion boundary");
                        self.emit(Event::ChatCleared {
                            chat: chat.to_owned(),
                            through,
                        });
                        self.emit_chat(chat);
                        // The older pictures, documents and links went with
                        // the deletion; a full removal closes the panel
                        // through `ChatRemoved` instead.
                        self.emit(Event::ChatSharedChanged(chat.to_owned()));
                    }
                } else {
                    log::info!("chat removal: no matching cached chat");
                }
            }
            Err(_error) => log::warn!("could not delete a chat"),
        }
    }

    /// Empties a chat while keeping it listed.
    /// Empties a chat through `through`; false when the archive could not.
    pub(super) fn empty_chat(&mut self, chat: &str, through: i64, delete_media: bool) -> bool {
        self.cancel_chat_export_for(chat);
        match self.archive.remove_chat_through(chat, through, false) {
            Ok(removed) => {
                self.pending_older.remove(chat);
                self.late_older.retain(|late| late.chat != chat);
                self.prefetch.forget_chat(chat);
                if delete_media {
                    self.drop_cached_media(&removed.media);
                }
                if removed.existed {
                    self.emit(Event::ChatCleared {
                        chat: chat.to_owned(),
                        through,
                    });
                    self.emit_chat(chat);
                    self.emit(Event::ChatSharedChanged(chat.to_owned()));
                }
                true
            }
            Err(_error) => {
                log::warn!("could not clear a chat");
                false
            }
        }
    }

    /// Whether a message predates the deletion or clear of its chat.
    pub(super) fn predates_removal(&self, chat: &str, timestamp: i64) -> bool {
        self.archive
            .removal_point(chat)
            .ok()
            .flatten()
            .is_some_and(|through| timestamp <= through)
    }

    /// Blocks a deleted message's replay, failing closed if the barrier cannot be read.
    pub(super) fn message_was_removed(&self, chat: &str, id: &str) -> bool {
        match self.archive.message_removed(chat, id) {
            Ok(removed) => removed,
            Err(_) => {
                log::warn!("could not check a message's deletion state");
                true
            }
        }
    }

    pub(super) fn emit_chats(&mut self) {
        self.emit_chats_mapped(None);
    }

    pub(super) fn emit_chats_mapped(&mut self, mapping: Option<(ChatId, ChatId)>) {
        match self.archive.chats() {
            Ok(mut chats) => {
                // Early preference sync can create an empty privacy-id row.
                // Once mapped, its preferences live on the canonical chat.
                chats.retain(|chat| chat.last.is_some() || self.canonical_str(&chat.id) == chat.id);
                for chat in &mut chats {
                    self.polish_chat(chat);
                }
                self.prefetch.set_chats(&chats);
                self.emit(match mapping {
                    Some((from, to)) => Event::BlocklistMapped {
                        from,
                        to,
                        chats,
                        state: self.blocklist.clone(),
                    },
                    None => Event::Chats(chats),
                });
                self.emit_labels();
                self.emit(Event::Drafts(self.archive.drafts().unwrap_or_default()));
            }
            Err(error) => log::warn!("could not list chats: {error}"),
        }
    }

    /// Every label in creation order, so the UI can draw tabs and menus.
    pub(super) fn emit_labels(&self) {
        match self.archive.labels() {
            Ok(labels) => self.emit(Event::Labels(labels)),
            Err(error) => log::warn!("could not list labels: {error}"),
        }
    }

    /// Creates a label. The app refuses a full set or a taken name first,
    /// in the user's language; the archive checks again and says nothing.
    pub(super) fn create_label(&mut self, name: String, color_hex: String) {
        match self
            .archive
            .create_label(&name, &color_hex, crate::util::now())
        {
            Ok(Some(_)) => self.emit_labels(),
            Ok(None) => log::info!("label not created: full, empty, or taken"),
            Err(error) => log::warn!("could not create label: {error}"),
        }
    }

    /// Hands the starred list to the interface.
    pub(super) fn emit_starred(&mut self) {
        match self.archive.starred(STARRED_LIMIT) {
            Ok(list) => self.emit(Event::StarredList(list)),
            Err(error) => self.emit(Event::Error(error.to_string())),
        }
    }

    pub(super) fn emit_chat(&self, id: &str) {
        match self.archive.chat(id) {
            Ok(Some(mut chat)) => {
                if chat.locked {
                    self.cancel_chat_export_for(id);
                }
                self.polish_chat(&mut chat);
                self.emit(Event::ChatUpdated(Box::new(chat)));
            }
            _ => self.cancel_chat_export_for(id),
        }
    }

    /// Hands the chat's viewer album to the interface, centred on `around`
    /// when the viewer opened on a message rather than on the newest page.
    pub(super) fn emit_chat_media(&mut self, chat: ChatId, around: Option<String>) {
        let page = match around.as_deref() {
            Some(message) => {
                self.archive
                    .gallery_around(&chat, message, crate::archive::GALLERY_PAGE)
            }
            None => self
                .archive
                .gallery_media(&chat, crate::archive::GALLERY_PAGE),
        };
        match page {
            Ok(items) => self.emit(Event::ChatMedia {
                chat,
                around,
                items,
            }),
            Err(error) => self.emit(Event::Error(error.to_string())),
        }
    }

    /// Resolves phone numbers in chat-row previews.
    pub(super) fn polish_chat(&self, chat: &mut Chat) {
        if let Some(last) = chat.last.as_mut() {
            last.summary = self.pn_tokens(&last.summary);
            last.full = self.pn_tokens(&last.full);
        }
        chat.labels = self.archive.chat_labels(&chat.id).unwrap_or_default();
        if chat.is_group() && chat.unread > 0 {
            let ours: Vec<&str> = [self.me_pn.as_deref(), self.me_lid.as_deref()]
                .into_iter()
                .flatten()
                .collect();
            chat.unread_mention = self
                .archive
                .unread_mention(&chat.id, chat.unread, &ours)
                .unwrap_or_default();
        }
    }

    pub(super) fn emit_message(&self, chat: &str, id: &str) {
        if let Ok(Some(mut message)) = self.archive.message(chat, id) {
            self.polish(&mut message);
            self.emit(Event::MessageUpdated(Box::new(message)));
        }
    }

    /// Settles what a server ack is for: a message of ours waiting for its
    /// server time, a direct disappearing-timer change waiting for acceptance,
    /// or neither yet, held briefly in case the timer change names it.
    pub(super) fn server_ack(&mut self, ack: &wa_events::ServerAck) {
        if ack.class.as_deref() != Some("message") {
            return;
        }
        match self.awaiting_ack.get(&ack.id).cloned() {
            Some(AwaitingAck::Message(chat)) => self.place_sent_message(chat, ack),
            Some(AwaitingAck::Timer(_)) => self.settle_timer_ack(ack),
            // An ack can outrun the completion that names the timer change it
            // belongs to; hold it briefly, bounded in time and count.
            None => self.hold_early_ack(ack),
        }
    }

    /// Moves a message we sent to the time WhatsApp's server acknowledged it.
    /// Only the first ack with a time counts: a resend after a retry receipt
    /// is acked again, later, and must not move the message down the chat.
    /// An ack without a usable time leaves the message waiting for one.
    pub(super) fn place_sent_message(&mut self, chat: ChatId, ack: &wa_events::ServerAck) {
        let Some(at) = ack.timestamp.filter(|_| ack.error.is_none()) else {
            return;
        };
        match self.archive.restamp_sent(&chat, &ack.id, at.as_secs()) {
            Ok(changed) => {
                self.awaiting_ack.remove(&ack.id);
                if changed {
                    self.emit_message(&chat, &ack.id);
                    self.emit_chat(&chat);
                }
            }
            // Still awaited, so a later ack can place it.
            Err(error) => log::warn!("could not move a sent message to the server's time: {error}"),
        }
    }

    /// Tells the interface that what the info panel lists for `chat` may
    /// have changed, when a message went from or to a picture, a video, a
    /// document or a linked text.
    pub(super) fn media_changed(&self, chat: &str, old: Option<&Content>, new: Option<&Content>) {
        if old.is_some_and(Content::listable) || new.is_some_and(Content::listable) {
            self.emit(Event::ChatSharedChanged(chat.to_owned()));
        }
    }

    pub(super) fn set_status(&mut self, status: LinkStatus) {
        if self.status != status {
            log::info!("link: {}", status.log_label());
            if matches!(status, LinkStatus::Connected) {
                // The phone may have history for us again.
                self.prefetch.on_connected();
            }
            // Dropping the link ends what was in flight. An idle list has
            // nothing new to tell the window.
            let mut blocks_changed = false;
            if !status.is_connected() {
                blocks_changed = self.blocklist.loading || self.blocklist.pending;
                self.blocklist.invalidate();
                if matches!(status, LinkStatus::LoggedOut) {
                    blocks_changed |= self.blocklist.ids.take().is_some();
                }
            }
            self.status = status.clone();
            self.emit(Event::Link(status));
            if blocks_changed {
                self.publish_blocklist(None);
            }
        }
    }

    /// Reconnects a connected link after the machine woke up, as the system
    /// reports it (fastframe-power's `Resumed`, on Linux and Windows). See
    /// `link_watch`.
    pub(super) fn resumed(&mut self) {
        let Some(client) = self
            .client
            .clone()
            .filter(|_| matches!(self.status, LinkStatus::Connected))
        else {
            return;
        };
        log::info!("link: the machine woke up, reconnecting");
        self.set_status(LinkStatus::Connecting);
        tokio::spawn(async move { client.reconnect_immediately().await });
    }

    /// Reconnects a link that the machine slept under (macOS, where the
    /// system does not report the wake yet), or that has received nothing
    /// for longer than a working one can, or whose socket was lost without a
    /// matching disconnect event. See `link_watch`.
    pub(super) fn watch_link(&mut self) {
        let client = self
            .client
            .clone()
            .filter(|_| matches!(self.status, LinkStatus::Connected));
        let frames = client.as_ref().map(|client| client.stats().frames_received);
        let verdict = self.link_watch.check(
            Instant::now(),
            std::time::SystemTime::now(),
            frames,
            client
                .as_ref()
                .is_some_and(|client| client.is_socket_connected()),
        );
        let Some(client) = client else {
            return;
        };
        match verdict {
            link_watch::Verdict::Healthy => return,
            link_watch::Verdict::Slept(asleep) => {
                log::info!(
                    "link: resumed after {} s asleep, reconnecting",
                    asleep.as_secs()
                );
            }
            link_watch::Verdict::Silent(quiet) => {
                log::warn!(
                    "link: nothing received for {} s, reconnecting",
                    quiet.as_secs()
                );
            }
            link_watch::Verdict::SocketLost => {
                log::warn!("link: socket disconnected while reported connected, reconnecting");
            }
        }
        self.set_status(LinkStatus::Connecting);
        tokio::spawn(async move { client.reconnect_immediately().await });
    }

    pub(super) fn set_syncing(&mut self, syncing: bool) {
        if self.syncing != syncing {
            self.syncing = syncing;
            self.emit(Event::Syncing(syncing));
        }
    }

    pub(super) fn unlinked(&self) -> LinkStatus {
        LinkStatus::Unlinked {
            qr: self.qr.clone(),
            pair_code: self.pair_code.clone(),
            pairing_phone: self.pairing_phone.clone(),
        }
    }

    /// Canonical id used for our account.
    pub(super) fn me(&self) -> String {
        self.me_pn
            .clone()
            .or_else(|| self.me_lid.clone())
            .unwrap_or_else(|| "me".to_owned())
    }

    /// Our identity for the interface, with the privacy id that mentions
    /// of us may carry instead of the phone number.
    pub(super) fn me_event(&self) -> Event {
        Event::Me {
            id: self.me(),
            lid: self.me_lid.clone(),
            name: self.me_name.clone(),
            about: self.me_about.clone(),
        }
    }

    pub(super) fn is_me(&self, id: &str) -> bool {
        self.me_pn.as_deref() == Some(id) || self.me_lid.as_deref() == Some(id)
    }

    pub(super) fn load_state(&mut self) {
        self.me_pn = self.archive.meta("me_pn").ok().flatten();
        self.me_lid = self.archive.meta("me_lid").ok().flatten();
        self.me_name = self.archive.meta("me_name").ok().flatten();
        // An empty value records that the account has no About text.
        self.me_about = self
            .archive
            .meta("me_about")
            .ok()
            .flatten()
            .filter(|about| !about.is_empty());
        if let Ok(lids) = self.archive.lids() {
            self.lid_to_pn = lids.into_iter().collect();
        }
        if let Ok(contacts) = self.archive.contacts() {
            self.contacts = contacts
                .into_iter()
                .map(|contact| (contact.id.clone(), contact))
                .collect();
        }
        if let Some(raw) = self
            .archive
            .meta(hatch::WASA_SECRETS_META_KEY)
            .ok()
            .flatten()
            && let Ok(secrets) = serde_json::from_str::<HashMap<ChatId, hatch::WasaRootSecret>>(&raw)
        {
            self.wasa_secrets = secrets;
        }
        if let Some(raw) = self
            .archive
            .meta(hatch::HATCH_IDENTITY_META_KEY)
            .ok()
            .flatten()
            && let Ok(identity) = serde_json::from_str::<hatch::HatchIdentity>(&raw)
        {
            if !identity.name.is_empty()
                && let Ok(Some(chat)) = self.archive.chat(bot_replies::HATCH_BOT_FBID_JID)
                && chat.name != identity.name
            {
                let _ = self
                    .archive
                    .rename_chat(bot_replies::HATCH_BOT_FBID_JID, &identity.name);
            }
            self.hatch_identity = Some(identity);
        }
        self.retry_confirmed_message_removals();
        if self.me_pn.is_some() || self.me_lid.is_some() {
            self.emit(self.me_event());
        }
        self.emit(Event::LinkPreviewsDisabled(self.link_previews_disabled));
        self.emit(Event::Contacts(self.contacts.values().cloned().collect()));
        self.emit_chats();
        self.emit_statuses();
    }

    /// Measures the media cache off the runtime, emptying it first when
    /// `clear`, and hands the result back as `Command::StorageMeasured`.
    pub(super) fn measure_storage(&mut self, token: u64, clear: bool) {
        let dir = self.dirs.media_cache_dir();
        let commands = self.commands.clone();
        tokio::task::spawn_blocking(move || {
            if clear && clear_media(&dir).is_err() {
                log::warn!("could not delete every cached attachment");
            }
            let stats = match measure_media(&dir) {
                Ok(stats) => Some(stats),
                Err(_) => {
                    log::warn!("could not measure the attachment cache");
                    None
                }
            };
            let _ = commands.send(Command::StorageMeasured {
                stats,
                token,
                cleared: clear,
            });
        });
    }

    /// The file of this name in the media cache, if the attachment has one.
    pub(super) fn cached_copy(&self, path: &Path) -> Option<PathBuf> {
        let name = path.file_name()?;
        Some(self.dirs.media_cache_dir().join(name)).filter(|copy| copy.exists())
    }

    /// Mends one attachment the reader failed to open, as `relocate_media`
    /// does for all of them at startup. Only the file the archive still names
    /// counts, and only if it is really gone: a newer download stays.
    pub(super) fn attachment_missing(&mut self, chat: &str, id: &str, card: Option<usize>, path: &Path) {
        if !self.privacy_ready
            || !matches!(path.try_exists(), Ok(false))
            || !matches!(
                self.archive.message(chat, id),
                Ok(Some(row)) if row.content.place_of_file(path) == Some(card)
            )
        {
            return;
        }
        let copy = self.cached_copy(path);
        if matches!(
            self.archive
                .put_media_path_at(chat, id, card, copy.as_deref()),
            Ok(Some(_))
        ) {
            self.emit_message(chat, id);
        }
    }


    pub(super) async fn start_bot(&mut self) {
        let path = self.dirs.session_db();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let store = match device_store::open(&path).await {
            Ok(store) => store,
            Err(error) => {
                self.set_status(LinkStatus::Failed(format!(
                    "Could not open the device store: {error}"
                )));
                return;
            }
        };
        let sender = self.wa_sender.clone();
        let builder = host_owned_presence(Bot::builder().with_backend(store))
            .with_watched_ab_props([
                abprops::web::AURA_PINNED_CHATS_BENEFIT_ACTIVE,
                abprops::web::ENABLE_WEB_CALLING,
                abprops::web::ENABLE_WEB_GROUP_CALLING,
            ]);
        let builder = match crate::proxy::for_whatsapp() {
            Some(proxy) => {
                log::info!("connecting through the proxy {}", proxy.redacted());
                builder
                    .with_transport_factory(crate::proxy::ProxyTransportFactory::new(proxy))
                    .with_http_client(whatsapp_rust::http::UreqHttpClient::with_agent(
                        crate::proxy::agent(),
                    ))
            }
            // Every address the host resolves to is dialed, not only the first
            // one, so a network whose IPv6 does not answer still links over
            // IPv4 (#212).
            None => builder
                .with_transport_factory(crate::transport::HappyEyeballsTransportFactory::new()),
        };
        let bot = builder
            // WhatsApp reads the linked-device name, version, and icon at pairing.
            .with_device_props(
                DevicePropsOverride::new()
                    .with_os(device_name())
                    .with_version(app_version())
                    .with_platform_type(wa::device_props::PlatformType::DESKTOP),
            )
            .with_event_handler(UiEvents {
                sender,
                generation: self.privacy_generation,
                session: self.account_session,
            })
            .build()
            .await;
        match bot {
            Ok(bot) => {
                let handle = bot.spawn();
                self.client = Some(handle.client());
                self.handle = Some(handle);
                self.set_status(LinkStatus::Connecting);
            }
            Err(error) => self.set_status(LinkStatus::Failed(format!(
                "Could not start WhatsApp: {error}"
            ))),
        }
    }

    /// New downloads use account/chat folders inside the chosen destination.
    /// An unavailable destination falls back to the cache, so an unplugged
    /// drive does not stop downloads.
    pub(super) fn download_dir(&self, chat: &str) -> PathBuf {
        if let Some(root) = &self.download_folder {
            let chat = self.canonical_str(chat);
            let name = self
                .contact_name(&chat)
                .or_else(|| {
                    self.archive
                        .chat(&chat)
                        .ok()
                        .flatten()
                        .map(|chat| chat.name)
                })
                .unwrap_or_else(|| self.chat_name(&chat, None));
            let account =
                download_folders::account_folder(root, &self.dirs.id, self.me_pn.as_deref());
            let folder = download_folders::chat_folder(&self.archive, &account, &chat, &name);
            if download_folders::create_folder(root, &folder).is_ok() {
                return folder;
            }
            log::warn!("the download folder is unavailable; using the cache");
        }
        self.dirs.media_cache_dir()
    }

    pub(super) fn set_online(&mut self, online: bool) {
        if self.online_wanted != online {
            self.online_wanted = online;
            self.online_changed = Instant::now();
        }
        // Coming back is announced at once; leaving waits for the tick, so a
        // quick switch to another window does not flap.
        if online || self.unavailable_due() {
            self.announce_presence(online);
        }
    }

    /// Announces the current state, once the offline linger has elapsed.
    pub(super) fn settle_presence(&mut self) {
        if self.online_wanted || self.unavailable_due() {
            self.announce_presence(self.online_wanted);
        }
    }

    pub(super) fn unavailable_due(&self) -> bool {
        !self.online_wanted
            && self.online_sent != Some(false)
            && self.online_changed.elapsed() >= PRESENCE_LINGER
    }

    /// WhatsApp holds back push notifications on the phone while a linked
    /// device is available, as WhatsApp Web does while its tab has focus.
    pub(super) fn announce_presence(&mut self, online: bool) {
        if self.online_sent == Some(online)
            || self.presence_in_flight
            || !matches!(self.status, LinkStatus::Connected)
        {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        self.presence_in_flight = true;
        let generation = self.presence_generation;
        let sender = self.wa_sender.clone();
        tokio::spawn(async move {
            let presence = client.presence();
            let result = if online {
                presence.set_available().await
            } else {
                presence.set_unavailable().await
            };
            if let Err(error) = &result {
                log::debug!("presence not announced: {error}");
            }
            let _ = sender.send(RuntimeEvent::PresenceSent {
                generation,
                online,
                succeeded: result.is_ok(),
            });
        });
    }

    pub(super) fn presence_sent(&mut self, generation: u64, online: bool, succeeded: bool) {
        if generation != self.presence_generation {
            return;
        }
        self.presence_in_flight = false;
        if self.presence_refresh_pending {
            self.presence_refresh_pending = false;
            self.online_sent = None;
            self.announce_presence(self.online_wanted);
        } else if succeeded {
            self.online_sent = Some(online);
            self.settle_presence();
        }
    }

    pub(super) fn push_name_synced(&mut self) {
        self.online_sent = None;
        if self.presence_in_flight {
            self.presence_refresh_pending = true;
        } else {
            self.announce_presence(self.online_wanted);
        }
    }

    pub(super) fn refresh_legacy_preferences(&mut self) {
        if self.privacy_confirmed
            || self.privacy_recovering
            || Instant::now() < self.privacy_retry
            || !matches!(self.status, LinkStatus::Connected)
        {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        if !self.privacy_ready && self.privacy_reveal_at.is_none() {
            self.privacy_reveal_at = Some(Instant::now() + PRIVACY_GRACE);
        }
        self.privacy_recovering = true;
        let sender = self.wa_sender.clone();
        let generation = self.privacy_generation;
        // Chat locks live in RegularLow. A snapshot discards and rebuilds the
        // collection, which only an archive that predates lock mirroring needs;
        // an incremental sync waits for the library's own first sync instead of
        // racing it.
        let mode = if self.privacy_snapshot {
            whatsapp_rust::AppStateResyncMode::Snapshot
        } else {
            whatsapp_rust::AppStateResyncMode::Incremental
        };
        if !self.privacy_ready {
            self.emit(Event::Syncing(true));
        }
        // An upgraded archive also recovers mute settings and pin order from
        // RegularHigh once, but only the lock collection holds content back.
        let mut collections = vec![whatsapp_rust::WAPatchName::RegularLow];
        if self.privacy_snapshot {
            collections.push(whatsapp_rust::WAPatchName::RegularHigh);
        }
        tokio::spawn(async move {
            use whatsapp_rust::WAPatchName;
            let (locks, complete) = match client.resync_app_state(collections, mode).await {
                Ok(report) => {
                    if !report.all_synced() {
                        log::warn!(
                            "chat settings recovery incomplete ({mode:?}): fatal {:?}, retryable {:?}, skipped {:?}",
                            report.fatal,
                            report.retryable,
                            report.skipped
                        );
                    }
                    (
                        report.synced.contains(&WAPatchName::RegularLow),
                        report.all_synced(),
                    )
                }
                Err(error) => {
                    log::warn!("chat settings recovery failed ({mode:?}): {error}");
                    (false, false)
                }
            };
            // Use the same queue as the replayed mutations, so lock updates
            // are applied before the completion marker can expose chat rows.
            let _ = sender.send(RuntimeEvent::PreferencesRecovered {
                generation,
                locks,
                complete,
            });
        });
    }

    /// `locks` says the lock collection synced; `complete` that everything
    /// requested did, so the one-time recovery need not run again.
    pub(super) fn preferences_recovered(&mut self, generation: u64, locks: bool, complete: bool) {
        // A completed task from an unlinked device cannot authorize showing
        // chats belonging to the next linked account.
        if generation != self.privacy_generation {
            return;
        }
        self.privacy_recovering = false;
        if locks
            && (!complete
                || self
                    .archive
                    .set_meta("chat_privacy_ready_v1", "complete")
                    .is_ok())
        {
            // Without `complete` the marker stays unset, so the next start
            // retries the settings this run could not recover.
            self.privacy_confirmed = true;
            self.privacy_snapshot = false;
            self.privacy_reveal_at = None;
            self.reveal_private_content();
        } else {
            self.privacy_attempts = self.privacy_attempts.saturating_add(1);
            self.privacy_retry = Instant::now() + privacy_backoff(self.privacy_attempts);
            log::warn!(
                "chat lock state recovery failed (attempt {}); retrying later",
                self.privacy_attempts
            );
            // Waiting longer does not help a failed sync: show what is known.
            self.reveal_unconfirmed();
        }
    }

    pub(super) fn reveal_unconfirmed_after_grace(&mut self) {
        if self
            .privacy_reveal_at
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.reveal_unconfirmed();
        }
    }

    /// Shows chats whose lock state could not be confirmed yet. Chats already
    /// known to be locked stay hidden, and later lock updates still apply.
    pub(super) fn reveal_unconfirmed(&mut self) {
        self.privacy_reveal_at = None;
        if self.privacy_ready {
            return;
        }
        self.reveal_private_content();
        if !self.privacy_warned {
            self.privacy_warned = true;
            self.emit(Event::Info(
                "Couldn't confirm which chats are locked on your phone yet. Chats locked there may appear until they sync."
                    .to_owned(),
            ));
        }
    }

    pub(super) fn reveal_private_content(&mut self) {
        if self.privacy_ready {
            return;
        }
        self.privacy_ready = true;
        self.load_state();
        self.publish_blocklist(None);
        self.emit(Event::Syncing(self.syncing));
        // A call that was withheld while the locks were unknown is re-sent now that they are: the
        // chat it belongs to can finally be judged private or not, so it rings against the right
        // lock state instead of being dropped for the whole recovery.
        self.replay_call();
        // The picker may have been sent an empty Received shelf meanwhile.
        self.emit_stickers();
        self.emit_starred();
        // Answer the reads made while content was withheld, now that the
        // chat list they belong to has been sent.
        for page in std::mem::take(&mut self.withheld_pages) {
            match page {
                WithheldPage::Page(chat, before) => self.send_page(&chat, before),
                WithheldPage::Until(chat, id, before) => self.load_until(chat, id, before),
                WithheldPage::Media(chat, request) => self.load_chat_media(chat, request),
            }
        }
    }

    pub(super) async fn stop_bot(&mut self) {
        self.blocklist.invalidate();
        self.client = None;
        // A batch still going belongs to the session that was sending it, and
        // every send is its own task: one can report its tick after this
        // returns, up to the shutdown timeout. With the queue dropped the ack
        // finds nothing to advance, instead of resuming the batch through the
        // session that comes next. Message ids are fresh per send, so an ack
        // can never match a job queued after the stop.
        self.abandon_forwards();
        // Acks belong to the session that sent; the next one never answers.
        self.clear_timer_saving();
        self.awaiting_ack.clear();
        self.early_acks.clear();
        if let Some(handle) = self.handle.take()
            && tokio::time::timeout(Duration::from_secs(5), handle.shutdown())
                .await
                .is_err()
        {
            log::warn!("the WhatsApp connection did not stop in time");
        }
    }

    // --- ids -------------------------------------------------------------

    pub(super) fn learn_lid(&mut self, lid: &str, pn: &str) {
        if lid.is_empty() || pn.is_empty() {
            return;
        }
        if self.lid_to_pn.get(lid).is_some_and(|known| known == pn) {
            return;
        }
        let changed = match self.archive.put_lid(lid, pn) {
            Ok(changed) => changed,
            Err(error) => {
                log::warn!("could not remember an id mapping: {error}");
                return;
            }
        };
        self.lid_to_pn.insert(lid.to_owned(), pn.to_owned());
        let chat = format!("{pn}@s.whatsapp.net");
        let lid_chat = format!("{lid}@lid");
        let blocks_changed = self.blocklist.ids.as_mut().is_some_and(|ids| {
            let removed = ids.remove(&lid_chat);
            if removed {
                ids.insert(chat.clone());
            }
            removed
        });
        if changed || blocks_changed {
            // Separate events could expose either the old or the new id
            // without its lock for one frame. Apply both snapshots together.
            self.emit_chats_mapped(Some((lid_chat.clone(), chat.clone())));
        }
        match self.archive.removed_message_ids(&chat) {
            Ok(ids) => {
                for id in ids {
                    for alias in [&chat, &lid_chat] {
                        self.emit(Event::MessageDeleted {
                            chat: alias.clone(),
                            id: id.clone(),
                        });
                    }
                }
            }
            Err(_) => self.emit(Event::Error("Could not refresh deleted messages".into())),
        }
        // Receipts filed under the privacy id may name messages archived
        // under the phone number.
        for id in self.archive.waiting_receipts(&chat).unwrap_or_default() {
            self.settle_early_receipts(&chat, &id);
        }
        let mapped = self.canonical_str(&lid_chat);
        for id in self.early.rekey(&lid_chat, &mapped) {
            if matches!(self.archive.message(&mapped, &id), Ok(Some(_))) {
                self.settle_early_events(&mapped, &id);
                self.emit_message(&mapped, &id);
                self.emit_chat(&mapped);
            }
        }
        if self.receipts_watch.is_some() {
            self.emit_receipts();
        }
    }

    pub(super) fn learn_pair(&mut self, a: &Jid, b: &Jid) {
        if a.is_lid() && b.is_pn() {
            self.learn_lid(a.user_base(), b.user_base());
        } else if a.is_pn() && b.is_lid() {
            self.learn_lid(b.user_base(), a.user_base());
        }
    }

    pub(super) fn learn_source(&mut self, source: &MessageSource) {
        if let Some(alt) = &source.sender_alt {
            let sender = source.sender.clone();
            self.learn_pair(&sender, alt);
        }
        if let Some(alt) = &source.recipient_alt {
            let chat = source
                .recipient
                .clone()
                .unwrap_or_else(|| source.chat.clone());
            self.learn_pair(&chat, alt);
        }
    }

    /// Returns the archive id for a JID, resolving known privacy ids.
    pub(super) fn canonical(&self, jid: &Jid) -> String {
        if jid.is_lid()
            && let Some(pn) = self.lid_to_pn.get(jid.user_base())
        {
            let pn = format!("{pn}@s.whatsapp.net");
            return if self.is_me(&pn) { self.me() } else { pn };
        }
        let id = jid.to_non_ad_string();
        if self.is_me(&id) {
            return self.me();
        }
        id
    }

    pub(super) fn canonical_str(&self, id: &str) -> String {
        match id.parse::<Jid>() {
            Ok(jid) => self.canonical(&jid),
            Err(_) => id.to_owned(),
        }
    }

    /// The archive id of the chat a message belongs in. A contact's message
    /// to one of their broadcast lists arrives addressed to the list, and
    /// WhatsApp shows it in the chat with that contact, so it goes there.
    /// Our own messages to a list stay under the list, as they always have.
    ///
    /// A recovered list message can come back without its sender. It goes
    /// where its placeholder waits, and is not filed at all when there is
    /// none, rather than under the list: `None`.
    pub(super) fn message_chat(&self, info: &MessageInfo) -> Option<String> {
        let source = &info.source;
        let Some(list) = received_through_list(source) else {
            return Some(self.canonical(&source.chat));
        };
        let owner = self.canonical(
            source
                .broadcast_list_owner
                .as_ref()
                .unwrap_or(&source.sender),
        );
        if Self::jid_of(&owner).is_some_and(|jid| jid.is_pn() || jid.is_lid()) {
            return Some(owner);
        }
        self.archive
            .broadcast_list_chat(&list, &info.id)
            .ok()
            .flatten()
    }

    /// Files a received broadcast-list message with the list it came
    /// through. A read or reaction our phone sent for it before it arrived
    /// waits under the list, and moves to the chat the message goes in
    /// before filing. What was removed from the list chat an earlier
    /// version kept, the chat cleared or deleted past it, or the message
    /// deleted there, does not come back in the sender's chat. A message
    /// the sender's chat already holds, such as a placeholder waiting for
    /// it, is not coming back, so it still fills in.
    pub(super) fn archive_list_message(
        &mut self,
        list: Option<String>,
        message: Message,
        raw: Option<Vec<u8>>,
        push_name: Option<&str>,
        poll_baseline: bool,
    ) {
        let (chat, id) = (message.chat.clone(), message.id.clone());
        if let Some(list) = &list {
            let held = matches!(self.archive.message(&chat, &id), Ok(Some(_)));
            if !held
                && (self.predates_removal(list, message.timestamp)
                    || self.message_was_removed(list, &id))
            {
                return;
            }
            if let Some(played) = self.early.take_read(list, &id) {
                self.early.wait_read(&chat, &id, played);
            }
            for mut reaction in self.early.take_reactions(list, &id) {
                reaction.chat = chat.clone();
                self.early.wait_reaction(reaction);
            }
        }
        self.archive_message(message, raw, push_name, poll_baseline);
        if let Some(list) = list
            && let Err(error) = self.archive.set_broadcast_list(&chat, &id, &list)
        {
            log::warn!("could not remember a broadcast list: {error}");
        }
    }

    /// Server updates and the blocklist may name a privacy id before a message
    /// teaches the UI its mapping. Consult the library's persisted mapping too.
    pub(super) async fn canonical_sync_chat(&mut self, jid: &Jid) -> String {
        if jid.is_lid()
            && !self.lid_to_pn.contains_key(jid.user_base())
            && let Some(client) = self.client.clone()
        {
            match client.get_lid_pn_entry(jid).await {
                Ok(Some(entry)) => self.learn_lid(&entry.lid, &entry.phone_number),
                Ok(None) => log::info!("privacy mapping not yet available"),
                Err(_) => log::warn!("could not resolve privacy mapping"),
            }
        }
        self.canonical(jid)
    }

    pub(super) fn jid_of(id: &str) -> Option<Jid> {
        id.parse().ok()
    }

    pub(super) fn set_account_privacy(&self, kind: PrivacyKind, choice: PrivacyChoice) {
        let Some((category, value)) = privacy::wire_set(kind, choice) else {
            let _ = self.commands.send(Command::AccountPrivacyFailed { kind });
            return;
        };
        let Some(client) = self.client.clone() else {
            self.emit(Event::Error("Not connected to WhatsApp".into()));
            let _ = self.commands.send(Command::AccountPrivacyFailed { kind });
            return;
        };
        let commands = self.commands.clone();
        tokio::spawn(async move {
            match client.set_privacy_setting(category, value).await {
                Ok(_) => {
                    let _ = commands.send(Command::AccountPrivacySaved { kind });
                }
                Err(error) => {
                    log::debug!("privacy setting not written: {error}");
                    let _ = commands.send(Command::AccountPrivacyFailed { kind });
                }
            }
        });
    }

    // --- names -----------------------------------------------------------

    pub(super) fn contact_name(&self, id: &str) -> Option<String> {
        self.contacts.get(id).and_then(Contact::label)
    }

    /// Resolves a name for a quote or mention.
    pub(super) fn name_for(&self, id: &str) -> Option<String> {
        if self.is_me(id) || id == self.me() {
            return Some("You".to_owned());
        }
        if let Some(name) = self.contact_name(id) {
            return Some(name);
        }
        crate::model::phone_of(id).map(crate::util::phone)
    }

    /// The name each person `base` mentions goes by here, keyed by the user
    /// part its `@` token shows: their contact name, else the name on their
    /// profile, else their formatted number. Our own mention is our profile
    /// name, never "You", which would read as the forwarder. A privacy id
    /// with none of these keeps its token.
    pub(super) fn forward_mention_names(&self, base: &wa::Message) -> Vec<(String, String)> {
        let nonempty = |name: &Option<String>| name.clone().filter(|name| !name.is_empty());
        mentioned_of(base)
            .into_iter()
            .filter_map(|jid| {
                let user = jid.split('@').next().filter(|user| !user.is_empty())?;
                let id = self.canonical_str(&jid);
                let phone = || crate::model::phone_of(&id).map(crate::util::phone);
                let name = if id == self.me() || self.is_me(&id) {
                    nonempty(&self.me_name).or_else(phone)
                } else {
                    let contact = self.contacts.get(&id).or_else(|| self.contacts.get(&jid));
                    contact
                        .and_then(|contact| {
                            nonempty(&contact.full_name).or_else(|| nonempty(&contact.push_name))
                        })
                        .or_else(phone)
                }?;
                Some((user.to_owned(), name))
            })
            .collect()
    }

    /// Returns the best current chat name.
    pub(super) fn chat_name(&self, id: &str, push_name: Option<&str>) -> String {
        if id == self.me() {
            return "You".to_owned();
        }
        if id == bot_replies::HATCH_BOT_FBID_JID
            && let Some(identity) = self.hatch_identity.as_ref()
            && !identity.name.is_empty()
        {
            return identity.name.clone();
        }
        if let Some(bot) = self.ai_bots.get(id)
            && !bot.name.is_empty()
        {
            return bot.name.clone();
        }
        if let Some(name) = self
            .contacts
            .get(id)
            .and_then(|contact| contact.full_name.clone())
            .filter(|name| !name.is_empty())
        {
            return name;
        }
        if let Some(digits) = crate::model::phone_of(id) {
            return crate::util::phone(digits);
        }
        if let Some(name) = push_name
            .filter(|name| !name.is_empty())
            .or_else(|| self.contacts.get(id)?.push_name.as_deref())
        {
            return format!("~{name}");
        }
        fallback_name(id)
    }

    pub(super) fn remember_push_name(&mut self, id: &str, push_name: &str) {
        if push_name.is_empty() || id == self.me() {
            return;
        }
        let contact = self
            .contacts
            .entry(id.to_owned())
            .or_insert_with(|| Contact {
                id: id.to_owned(),
                full_name: None,
                first_name: None,
                push_name: None,
            });
        if contact.push_name.as_deref() == Some(push_name) {
            return;
        }
        contact.push_name = Some(push_name.to_owned());
        let contact = contact.clone();
        if let Err(error) = self.archive.upsert_contact(&contact) {
            log::warn!("could not save a contact: {error}");
        }
        self.emit(Event::Contacts(vec![contact]));
        self.refresh_chat_name(id);
    }

    /// Mutes synced for channels we no longer follow used to file them as
    /// empty conversations, which the list could only name "Unknown". Once the
    /// server has listed the followed ones, drop the others that never held a
    /// message, as the phone does not show them either. No removal barrier
    /// is kept, so following one again later brings its history back.
    pub(super) fn drop_unfollowed_empty_channels(&mut self, followed: &[(String, String)]) {
        let Ok(chats) = self.archive.chats() else {
            return;
        };
        for chat in chats {
            if !chat.is_channel()
                || chat.last.is_some()
                || chat.last_activity != 0
                || followed.iter().any(|(id, _)| *id == chat.id)
            {
                continue;
            }
            if self
                .archive
                .delete_chat(&chat.id)
                .is_ok_and(|removed| removed.existed)
            {
                self.cancel_archive(&chat.id);
                self.emit(Event::ChatRemoved { chat: chat.id });
            }
        }
    }

    /// Replaces a fallback chat name when a better one is known.
    pub(super) fn refresh_chat_name(&mut self, id: &str) {
        let Ok(Some(chat)) = self.archive.chat(id) else {
            return;
        };
        if keeps_its_name(&chat) {
            return;
        }
        let name = self.chat_name(id, None);
        if name != chat.name {
            let _ = self.archive.rename_chat(id, &name);
            self.emit_chat(id);
        }
    }

    pub(super) fn ensure_chat(&mut self, id: &str, push_name: Option<&str>) {
        match self.archive.chat(id) {
            Ok(Some(chat)) => {
                if !keeps_its_name(&chat) {
                    let name = self.chat_name(id, push_name);
                    if name != chat.name {
                        let _ = self.archive.rename_chat(id, &name);
                    }
                }
            }
            Ok(None) => {
                let name = self.chat_name(id, push_name);
                if self.archive.ensure_chat(id, &name).is_err() {
                    log::warn!("could not create a chat");
                }
            }
            Err(_error) => log::warn!("could not read a chat"),
        }
        if ChatKind::from_id(id) == ChatKind::Group {
            self.request_group_info(id, false);
        }
    }

    /// Queues a group metadata request, at the front when `force` is true.
    pub(super) fn request_group_info(&mut self, id: &str, force: bool) {
        if force {
            // Invalidate in-flight replies as soon as a replacement is queued.
            *self.group_info_generation.entry(id.to_owned()).or_default() += 1;
            self.group_info_requested.remove(id);
            self.group_info_retry.retain(|(_, chat)| chat != id);
            self.group_info_queue.retain(|chat| chat != id);
            self.group_info_tries.remove(id);
        } else {
            if self.group_info_retry.iter().any(|(_, chat)| chat == id) {
                return;
            }
            let known = self.archive.chat(id).ok().flatten().is_some_and(|chat| {
                // Older archives used "Group" as an unknown placeholder.
                // Fetch it once to distinguish that from a real subject.
                !chat.name.trim().is_empty()
                    && (chat.group_subject_known || chat.name != "Group")
                    && !chat.participants.is_empty()
                    // Archives from before group editing do not know who may
                    // edit a group's info; a group we left has nothing to ask.
                    && (chat.info_locked.is_some() || chat.left)
                    && (chat.group_description.is_some() || chat.left)
                    // Nor its permissions and admins, before group management.
                    && (chat.group_settings.is_some() || chat.left)
            });
            if known {
                return;
            }
        }
        if !self.group_info_requested.insert(id.to_owned()) {
            return;
        }
        if force {
            self.group_info_queue.push_front(id.to_owned());
        } else {
            self.group_info_queue.push_back(id.to_owned());
        }
    }

    /// Group metadata retry delay.
    pub(super) fn group_retry_delay(tries: u32) -> Duration {
        Duration::from_secs(30 * 2u64.pow(tries.saturating_sub(1).min(5)))
            .min(Duration::from_secs(600))
    }

    /// Sends a limited number of group metadata requests per tick.
    pub(super) fn pump_group_info(&mut self) {
        let now = Instant::now();
        let due: Vec<String> = {
            let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.group_info_retry)
                .into_iter()
                .partition(|(at, _)| *at <= now);
            self.group_info_retry = later;
            due.into_iter().map(|(_, id)| id).collect()
        };
        for id in due {
            if self.group_info_requested.insert(id.clone()) {
                self.group_info_queue.push_back(id);
            }
        }
        for _ in 0..2 {
            let Some(id) = self.group_info_queue.pop_front() else {
                return;
            };
            // A late failure can requeue a group deleted in the meantime.
            if self.archive.removal_point(&id).ok().flatten().is_some()
                && self.archive.chat(&id).ok().flatten().is_none()
            {
                self.group_info_requested.remove(&id);
                continue;
            }
            self.query_group_info(&id);
        }
    }

    /// Schedules metadata retry with backoff, or stops on permanent failure.
    pub(super) fn handle_failed_group(&mut self, chat: String, permanent: bool) {
        self.group_info_retry.retain(|(_, id)| id != &chat);
        self.group_info_requested.remove(&chat);
        if permanent {
            self.group_info_tries.remove(&chat);
            self.group_info_requested.insert(chat);
        } else {
            let tries = self.group_info_tries.entry(chat.clone()).or_insert(0);
            *tries += 1;
            if *tries <= 7 {
                self.group_info_retry
                    .push((Instant::now() + Self::group_retry_delay(*tries), chat));
            } else {
                self.group_info_requested.insert(chat);
            }
        }
    }

    /// Requests metadata for one group.
    pub(super) fn query_group_info(&mut self, id: &str) {
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(id)) else {
            // Requeue until the link is available.
            self.group_info_requested.remove(id);
            let tries = self.group_info_tries.entry(id.to_owned()).or_insert(0);
            *tries += 1;
            self.group_info_retry.push((
                Instant::now() + Self::group_retry_delay(*tries),
                id.to_owned(),
            ));
            return;
        };
        let commands = self.commands.clone();
        let chat = id.to_owned();
        // Retries and forced refreshes each own their completion.
        let request_generation = self.group_info_generation.entry(chat.clone()).or_default();
        *request_generation += 1;
        let request_generation = *request_generation;
        // The answer can land after a leave confirmed while it was in flight.
        let leave_generation = self.leave_generation.get(id).copied().unwrap_or(0);
        // Likewise after a rename made here, which the answer may predate.
        let subject_generation = self.subject_generation.get(id).copied().unwrap_or(0);
        let description_generation = self.description_generation.get(id).copied().unwrap_or(0);
        let settings_generation = self.settings_generation.get(id).copied().unwrap_or(0);
        let me: Vec<String> = [self.me_pn.clone(), self.me_lid.clone()]
            .into_iter()
            .flatten()
            .collect();
        let lids = self.lid_to_pn.clone();
        tokio::spawn(async move {
            match client.groups().fetch_metadata(&jid).await {
                Ok(metadata) => {
                    let (participants, admin) =
                        new_group::group_members(&metadata.participants, &me, &lids);
                    let settings = group_admin::settings_of(&metadata, &lids);
                    let numbers = new_group::known_numbers(&metadata.participants);
                    if !numbers.is_empty() {
                        let _ = commands.send(Command::LearnNumbers(numbers));
                    }
                    let _ = commands.send(Command::GroupInfo {
                        leave_generation,
                        chat,
                        // Empty subjects leave cached titles intact and retry.
                        name: Some(metadata.subject.clone().unwrap_or_default()),
                        description: metadata
                            .description
                            .filter(|text| !text.trim().is_empty())
                            .unwrap_or_default(),
                        description_generation,
                        request_generation,
                        participants,
                        read_only: metadata.is_announcement && !admin,
                        // GroupEphemeralSettings carries a trigger mode, not a
                        // timestamp; a zero setting timestamp keeps later
                        // authoritative updates (protocol messages) able to
                        // override the value fetched here.
                        ephemeral_expiration: metadata
                            .ephemeral
                            .as_ref()
                            .and_then(|value| value.expiration),
                        ephemeral_setting_timestamp: None,
                        info_locked: metadata.is_locked,
                        admin,
                        subject_generation,
                        settings,
                        settings_generation,
                    });
                }
                Err(error) => {
                    let text = error.to_string();
                    // Missing, forbidden, and unauthorized groups do not retry.
                    let permanent = ["item-not-found", "forbidden", "not-authorized"]
                        .iter()
                        .any(|word| text.contains(word));
                    log::warn!("could not fetch group metadata");
                    let _ = commands.send(Command::GroupInfoFailed {
                        chat,
                        permanent,
                        request_generation,
                    });
                }
            }
        });
    }
}
