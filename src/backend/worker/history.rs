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
    pub(super) async fn on_history_sync(&mut self, lazy: &wa_events::LazyHistorySync) {
        // The id of the request an on-demand chunk answers.
        let session = lazy.peer_data_request_session_id().map(str::to_owned);
        let on_demand =
            lazy.sync_type() == ON_DEMAND || lazy.peer_data_request_session_id().is_some();
        if !on_demand {
            self.sync_deadline = Some(Instant::now() + SYNC_QUIET);
            self.set_syncing(true);
            if let Some(progress) = lazy.progress() {
                self.emit(Event::SyncProgress(progress.min(100)));
            }
        }
        let compressed = lazy.compressed_bytes().clone();
        let parsed = tokio::task::spawn_blocking(move || parse_history(&compressed)).await;
        match parsed {
            Ok(Ok((parsed, history_statuses))) => {
                if on_demand {
                    log::info!(
                        "poll recovery: on-demand history received; chats={}, messages={}, standalone_votes={}",
                        parsed.chats.len(),
                        parsed
                            .chats
                            .iter()
                            .map(|chat| chat.messages.len())
                            .sum::<usize>(),
                        parsed
                            .chats
                            .iter()
                            .map(|chat| chat.poll_updates.len())
                            .sum::<usize>()
                    );
                    for chat in &parsed.chats {
                        log::info!(
                            "history reload: parsed entries={}, visible={}, reactions={}, votes={}, counts={:?}",
                            chat.diagnostics.entries,
                            chat.messages.len(),
                            chat.reactions.len(),
                            chat.poll_updates.len(),
                            chat.diagnostics,
                        );
                    }
                }
                let filed = self.apply_history(parsed, !on_demand);
                self.ingest_history_statuses(history_statuses);
                if on_demand {
                    self.answer_older(filed, session.as_deref());
                }
            }
            Ok(Err(error)) => {
                log::warn!("a history chunk could not be read");
                self.emit(Event::Error(format!(
                    "Could not read part of the chat history: {error}"
                )));
            }
            Err(_error) => log::warn!("history parsing worker failed"),
        }
        if !on_demand && lazy.progress().is_some_and(|progress| progress >= 100) {
            self.sync_deadline = Some(Instant::now() + Duration::from_secs(3));
        }
        self.emit_chats();
    }

    /// Archives a history chunk. `metadata` controls chat-state updates.
    /// Returns each chat's message count and whether the phone has more.
    ///
    /// The chunk commits once. Committed statement by statement, a first
    /// sync rewrote and re-encrypted the same chat, index and table pages
    /// for every message it filed, and wrote many times the archive's size
    /// (#839). A write that fails still rolls back alone.
    pub(super) fn apply_history(
        &mut self,
        parsed: ParsedHistory,
        metadata: bool,
    ) -> Vec<(ChatId, usize, Option<bool>)> {
        self.in_one_commit(|worker| worker.file_history(parsed, metadata))
    }

    /// Runs `work` with its archive writes committed together at the end.
    pub(super) fn in_one_commit<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        let batched = self.open_batch();
        let result = work(self);
        self.close_batch(batched);
        result
    }

    /// Starts archive writes that commit together at `close_batch`. Should
    /// the batch not open, each write commits on its own as before.
    pub(super) fn open_batch(&self) -> bool {
        match self.archive.begin_batch() {
            Ok(()) => true,
            Err(error) => {
                log::warn!("archive writes not batched: {error}");
                false
            }
        }
    }

    pub(super) fn close_batch(&self, batched: bool) {
        if batched && let Err(error) = self.archive.end_batch() {
            log::warn!("could not commit a batch of archive writes: {error}");
        }
    }

    pub(super) fn file_history(
        &mut self,
        parsed: ParsedHistory,
        metadata: bool,
    ) -> Vec<(ChatId, usize, Option<bool>)> {
        // Chats whose listed pictures, documents or links changed, told
        // once each rather than once per imported message.
        let mut media_changed_in: HashSet<ChatId> = HashSet::new();
        for (lid, pn) in &parsed.lids {
            if let (Some(lid), Some(pn)) = (Self::jid_of(lid), Self::jid_of(pn)) {
                self.learn_pair(&lid, &pn);
            }
        }
        if !parsed.stickers.is_empty() {
            log::info!(
                "the phone listed {} recently used stickers",
                parsed.stickers.len()
            );
        }
        for sticker in &parsed.stickers {
            let Some(hash) = sticker_hash(
                sticker.file_sha256.as_deref(),
                sticker.file_enc_sha256.as_deref(),
            ) else {
                continue;
            };
            if let Err(_error) = self.archive.upsert_phone_sticker(
                &hash,
                &sticker.encode_to_vec(),
                seconds(sticker.last_sticker_sent_ts.unwrap_or(0)),
                sticker.weight.unwrap_or(0.0),
            ) {
                log::warn!("could not store a sticker");
            }
        }
        for chat in &parsed.chats {
            if let (Some(lid), Some(pn)) = (&chat.lid_jid, &chat.pn_jid)
                && let (Some(lid), Some(pn)) = (Self::jid_of(lid), Self::jid_of(pn))
            {
                self.learn_pair(&lid, &pn);
            }
        }
        let mut filed = Vec::new();
        for (id, name) in &parsed.push_names {
            let id = self.canonical_str(id);
            self.remember_push_name(&id, name);
        }
        for mut chat in parsed.chats {
            let id = self.canonical_str(&chat.id);
            if id.ends_with("@broadcast") {
                continue;
            }
            let existing = self.archive.chat(&id).ok().flatten();
            if let Some(through) = self.archive.removal_point(&id).ok().flatten() {
                chat.messages.retain(|message| message.timestamp > through);
                // Nothing newer than the deletion: leave the chat deleted.
                if existing.is_none() && chat.messages.is_empty() {
                    continue;
                }
            }
            if metadata || existing.is_none() {
                let subject_known = chat.name.is_some()
                    || existing
                        .as_ref()
                        .is_some_and(|chat| chat.group_subject_known);
                let named_channel = existing
                    .as_ref()
                    .filter(|known| known.is_channel() && keeps_its_name(known));
                let name = match chat.name {
                    // The server's list names a channel; history may not.
                    _ if named_channel.is_some() => named_channel
                        .map(|known| known.name.clone())
                        .unwrap_or_default(),
                    Some(name) if ChatKind::from_id(&id) == ChatKind::Group => name,
                    Some(name) if !name.is_empty() => {
                        // Prefer the phone's address-book name for direct chats.
                        let contact = self.contacts.entry(id.clone()).or_insert_with(|| Contact {
                            id: id.clone(),
                            full_name: None,
                            first_name: None,
                            push_name: None,
                        });
                        if contact.full_name.is_none()
                            && !name
                                .chars()
                                .all(|c| c.is_ascii_digit() || c == '+' || c == ' ')
                        {
                            contact.full_name = Some(name.clone());
                            let contact = contact.clone();
                            let _ = self.archive.upsert_contact(&contact);
                            self.emit(Event::Contacts(vec![contact]));
                        }
                        self.chat_name(&id, None)
                    }
                    _ => existing
                        .as_ref()
                        .map_or_else(|| self.chat_name(&id, None), |chat| chat.name.clone()),
                };
                let mut row = Chat::new(id.clone(), name);
                row.group_subject_known = subject_known;
                row.last_activity = chat.last_activity;
                row.unread = existing.as_ref().map_or(0, |existing| existing.unread);
                row.archived = chat
                    .archived
                    .unwrap_or_else(|| existing.as_ref().is_some_and(|row| row.archived));
                row.pinned_at = chat
                    .pinned_at
                    .unwrap_or_else(|| existing.as_ref().map_or(0, |row| row.pinned_at));
                row.pinned = chat.pinned_at.map_or_else(
                    || existing.as_ref().is_some_and(|row| row.pinned),
                    |when| when > 0,
                );
                row.muted_until = chat
                    .muted_until
                    .unwrap_or_else(|| existing.as_ref().and_then(|row| row.muted_until));
                row.locked = chat
                    .locked
                    .unwrap_or_else(|| existing.as_ref().is_some_and(|row| row.locked));
                if self.archive.upsert_chat(&row).is_err() {
                    log::warn!("could not store a chat");
                    continue;
                }
                // History has no lock timestamp, so it must not supersede
                // an app-state update already received from the phone.
                if let Some(locked) = chat.locked {
                    let _ = self.archive.set_locked_snapshot(&id, locked);
                }
            }
            if let Some(expiration) = chat.ephemeral_expiration {
                let _ = self.archive.set_ephemeral(
                    &id,
                    expiration,
                    chat.ephemeral_setting_timestamp.unwrap_or_default(),
                );
            }
            if ChatKind::from_id(&id) == ChatKind::Group {
                self.request_group_info(&id, false);
            }
            let count = chat.messages.len();
            let mut added = 0;
            let mut repeated = 0;
            let mut removed = 0;
            let mut failed = 0;
            let mut secrets = HashMap::new();
            let mut sealed = 0;
            let mut unopened = 0;
            // The chunk's own secrets first: an encrypted edit may come
            // before the original it was made with.
            for message in &chat.messages {
                if let Some(secret) = message
                    .poll_secret
                    .as_deref()
                    .filter(|secret| secret.len() == 32)
                {
                    secrets.insert(message.id.clone(), secret.to_vec());
                }
            }
            for mut message in chat.messages {
                if self.message_was_removed(&id, &message.id) {
                    removed += 1;
                    continue;
                }
                if let Some(edit) = message.sealed_edit.take() {
                    sealed += 1;
                    let Some((body, secret)) = self.open_history_edit(
                        &id,
                        &message.id,
                        message.sender.as_deref(),
                        message.from_me,
                        &edit,
                        &secrets,
                    ) else {
                        // Without the original's secret there is nothing
                        // to show; the original, if filed, stays as it was.
                        unopened += 1;
                        continue;
                    };
                    if !fill_from_edit(&mut message, &body, secret) {
                        unopened += 1;
                        continue;
                    }
                }
                if let Some(secret) = message
                    .poll_secret
                    .as_deref()
                    .filter(|secret| secret.len() == 32)
                {
                    secrets.insert(message.id.clone(), secret.to_vec());
                }
                let poll_creator = if message.from_me {
                    self.me()
                } else {
                    message.sender.clone().unwrap_or_else(|| chat.id.clone())
                };
                let sender = if message.from_me {
                    self.me()
                } else {
                    message
                        .sender
                        .as_deref()
                        .map(|sender| self.canonical_str(sender))
                        .unwrap_or_else(|| id.clone())
                };
                if let Some(push_name) = message.push_name.as_deref()
                    && !message.from_me
                {
                    self.remember_push_name(&sender, push_name);
                }
                let reactions = message
                    .reactions
                    .into_iter()
                    .map(|(who, from_me, emoji)| Reaction {
                        sender: if from_me {
                            self.me()
                        } else {
                            who.as_deref()
                                .map(|who| self.canonical_str(who))
                                .unwrap_or_else(|| id.clone())
                        },
                        from_me,
                        emoji,
                    })
                    .collect();
                let quoted = message.quoted.map(|quoted| {
                    let sender = self.canonical_str(&quoted.sender);
                    Quoted {
                        chat: quoted.chat.as_deref().map(|chat| self.canonical_str(chat)),
                        sender_name: self.name_for(&sender),
                        sender,
                        ..quoted
                    }
                });
                let mentions = self.mentions_of(&message.mentions);
                // A direct chat's receipt times date its ticks. A group's may
                // be partial, so they only fill in "Message info".
                let group = ChatKind::from_id(&id) == ChatKind::Group;
                // A zero timestamp means the time is unknown: kept, it would
                // win `min()` and date the tick to the Unix epoch.
                let first = |at: fn(&wa::UserReceipt) -> Option<i64>| {
                    message
                        .receipts
                        .iter()
                        .filter_map(at)
                        .filter(|&at| at > 0)
                        .min()
                };
                let read = matches!(message.status, Delivery::Read | Delivery::Played);
                let delivered_at = first(|receipt| receipt.receipt_timestamp)
                    .filter(|_| !group && (read || message.status == Delivery::Delivered));
                let read_at = first(|receipt| receipt.read_timestamp).filter(|_| !group && read);
                let mut row = Message {
                    id: message.id,
                    chat: id.clone(),
                    sender,
                    sender_name: if message.from_me {
                        None
                    } else {
                        message.push_name
                    },
                    from_me: message.from_me,
                    timestamp: message.timestamp,
                    content: message.content,
                    status: message.status,
                    delivered_at,
                    read_at,
                    quoted,
                    reactions,
                    history_order: message.history_order,
                    edited: message.edited,
                    mentions,
                    forwarded: message.forwarded,
                    thumbnail: message.thumbnail,
                };
                let mut poll_history_received = false;
                let raw =
                    ensure_message_secret(message.raw, secrets.get(&row.id).map(Vec::as_slice));
                if matches!(row.content, Content::Poll { .. }) {
                    if let Ok(raw) = wa::Message::decode_from_slice(&raw) {
                        self.remember_poll(
                            &row,
                            &raw,
                            &poll_creator,
                            message.poll_secret.as_deref(),
                        );
                    }
                    poll_history_received = self.history_poll_votes(&row, &message.poll_votes);
                }
                // History replays and on-demand chunks can repeat a message the
                // archive already holds; keep the files it already downloaded.
                let mut keep_raw = false;
                let mut existed = false;
                let mut live_location_changed = false;
                let existing = self.archive.message(&id, &row.id).ok().flatten();
                // A transcript already on screen is not paged again, so a
                // status history moves forward, such as a voice message the
                // phone played, is sent to it.
                let status_advanced = existing
                    .as_ref()
                    .is_some_and(|existing| existing.status < row.status);
                // What the info panel listed for this row before it lands,
                // so a change to its pictures, documents or links is told.
                let before = existing.as_ref().map(|existing| existing.content.clone());
                if let Some(existing) = existing {
                    existed = true;
                    row.content.keep_local_paths(&existing.content);
                    keep_live_location_notice(&mut row.content, &existing);
                    // A repeated original must not undo a later edit or revoke.
                    if (existing.edited && !row.edited)
                        || matches!(existing.content, Content::Revoked)
                    {
                        row.content = existing.content.clone();
                        row.edited = existing.edited;
                        row.quoted = existing.quoted;
                        row.mentions = existing.mentions;
                        row.thumbnail = existing.thumbnail.clone();
                        keep_raw = true;
                    }
                    live_location_changed = matches!(
                        (&existing.content, &row.content),
                        (Content::LiveLocation { .. }, Content::LiveLocation { .. })
                    ) && existing.content != row.content;
                }
                if let Err(error) = self
                    .archive
                    .insert_message(&row, (!keep_raw).then_some(raw.as_slice()))
                {
                    failed += 1;
                    log::warn!("could not store a history message: {error}");
                } else {
                    if live_location_changed || status_advanced {
                        self.emit_message(&id, &row.id);
                    }
                    self.retire_local_call_twins(&row);
                    if existed {
                        repeated += 1;
                    } else {
                        added += 1;
                    }
                    if before.as_ref() != Some(&row.content)
                        && (before.as_ref().is_some_and(Content::listable)
                            || row.content.listable())
                    {
                        media_changed_in.insert(id.clone());
                    }
                }
                self.settle_early_events(&id, &row.id);
                if group {
                    self.file_history_receipts(&id, &row.id, &message.receipts);
                }
                if matches!(row.content, Content::Poll { .. }) {
                    if poll_history_received {
                        let _ = self.archive.mark_poll_history(&id, &row.id);
                        self.poll_history.finish(&id, &row.id);
                    }
                    self.emit_message(&id, &row.id);
                }
            }
            if !metadata && self.pending_older.contains_key(&id) {
                log::info!(
                    "history reload: archived added={added}, repeated={repeated}, removed={removed}, failed={failed}"
                );
            }
            if sealed > 0 {
                log::info!("history: encrypted edits={sealed}, not opened={unopened}");
            }
            for reaction in chat.reactions {
                self.apply_history_reaction(&id, reaction, &secrets);
            }
            let had_pins = !chat.pins.is_empty();
            for pin in chat.pins {
                let written = if pin.pinned {
                    let secs = if pin.duration_secs == 0 {
                        PIN_SECS
                    } else {
                        i64::from(pin.duration_secs)
                    };
                    self.archive.pin_from(
                        &id,
                        &pin.target,
                        pin.at,
                        pin.at.saturating_add(secs),
                        &pin.pinner,
                    )
                } else {
                    self.archive
                        .set_pin(&id, &pin.target, false, pin.at, 0, &pin.pinner)
                };
                if let Err(error) = written {
                    log::warn!("could not store a history pin: {error}");
                }
            }
            if had_pins {
                self.emit_pins(&id);
            }
            for update in chat.poll_updates {
                let sender = if update.from_me {
                    self.me()
                } else {
                    update.sender.unwrap_or_else(|| chat.id.clone())
                };
                self.ingest_poll_vote(
                    &id,
                    &update.id,
                    &sender,
                    update.from_me,
                    update.timestamp,
                    &update.update,
                );
            }
            for revoked in chat.revoked {
                if self
                    .archive
                    .message(&id, &revoked)
                    .ok()
                    .flatten()
                    .is_some_and(|old| old.content.listable())
                {
                    media_changed_in.insert(id.clone());
                }
                let _ = self
                    .archive
                    .set_content(&id, &revoked, &Content::Revoked, false);
            }
            for clip in chat.clips {
                let sender = if clip.from_me {
                    self.me()
                } else {
                    clip.sender
                        .as_deref()
                        .map(|sender| self.canonical_str(sender))
                        .unwrap_or_else(|| id.clone())
                };
                self.file_motion_clip(&id, &clip.parent, &sender, &clip.raw);
            }
            if (metadata || existing.is_none())
                && let Some(snapshot_unread) = chat.unread
            {
                if snapshot_unread == 0 {
                    let _ = self
                        .archive
                        .mark_history_read_through(&id, chat.last_activity);
                } else {
                    let unread = self
                        .archive
                        .history_unread(&id, snapshot_unread)
                        .unwrap_or(0);
                    let unread = existing
                        .as_ref()
                        .map_or(unread, |existing| existing.unread.max(unread));
                    let _ = self.archive.set_unread(&id, unread);
                }
            }
            if (metadata || existing.is_none())
                && let Some(marked) = chat.marked_unread
            {
                let _ = self.archive.history_marked_unread(&id, marked);
            }
            if chat.more_on_phone == Some(false) {
                // The phone holds nothing older (or will not share it): later
                // sessions skip asking instead of waiting out a silent phone.
                let _ = self.archive.set_history_start(&id);
            }
            filed.push((id, count, chat.more_on_phone));
        }
        self.pump_poll_votes();
        self.pump_poll_history();
        for (id, _, _) in &filed {
            self.emit_chat(id);
        }
        for chat in media_changed_in {
            self.emit(Event::ChatSharedChanged(chat));
        }
        filed
    }

    /// Completes the requests an on-demand history chunk answers. `session`
    /// is the id of the request the phone says it is answering.
    pub(super) fn answer_older(&mut self, filed: Vec<(ChatId, usize, Option<bool>)>, session: Option<&str>) {
        for (chat, count, more_on_phone) in filed {
            let more = count > 0 && more_on_phone != Some(false);
            if count > 0 {
                // The phone answers for this chat again; a later silence is news.
                self.older_warned.remove(&chat);
            }
            match self.owner_of_answer(&chat, session) {
                AnswerOwner::Pending => {
                    let Some(request) = self.pending_older.remove(&chat) else {
                        continue;
                    };
                    if request.background {
                        // A background page fills the archive without moving
                        // the view. The app only learns that the archive holds
                        // more than it has paged.
                        self.prefetch.finish_history(&chat, more, Instant::now());
                        self.emit(Event::OlderFetched {
                            chat,
                            more,
                            silent: true,
                        });
                        continue;
                    }
                    let (before_time, before_id) = request.before;
                    match self
                        .archive
                        .messages(&chat, Some((before_time, &before_id)), 500)
                    {
                        Ok(mut messages) => {
                            log::info!("history reload: displaying rows={}", messages.len());
                            for message in &mut messages {
                                self.polish(message);
                            }
                            self.emit(Event::Messages {
                                chat: chat.clone(),
                                messages,
                                older: true,
                                complete: false,
                            })
                        }
                        Err(error) => log::warn!("could not read older messages: {error}"),
                    }
                    self.emit(Event::OlderFetched {
                        chat,
                        more,
                        silent: false,
                    });
                }
                AnswerOwner::Late(index) => {
                    // The answer to a request that already timed out is
                    // archived; tell the app to page again. A reader's
                    // request shows it, a background one stays quiet.
                    let late = self.late_older.remove(index);
                    let silent = late.as_ref().is_none_or(|late| late.background);
                    if late.is_some_and(|late| late.background) {
                        self.prefetch.answered_late(&chat);
                    }
                    self.emit(Event::OlderFetched { chat, more, silent });
                }
                AnswerOwner::Unclaimed => {
                    // Nobody here asked for this page (a poll's history
                    // request, or one from before a restart). It is archived
                    // all the same, so the app pages the archive again, but
                    // it is nobody's answer.
                    self.emit(Event::OlderFetched {
                        chat,
                        more,
                        silent: true,
                    });
                }
            }
        }
    }

    /// Which request an answer for `chat` belongs to. The phone names the
    /// request it answers, so an answer is matched by that id first: a late
    /// answer to a request that timed out is then never taken for a newer one
    /// of the same chat. Until an answer has been seen to carry a known id,
    /// an answer is matched by its chat, which is what the phone's ordering
    /// allows and what this worker did before ids were kept.
    pub(super) fn owner_of_answer(&mut self, chat: &str, session: Option<&str>) -> AnswerOwner {
        let pending = self.pending_older.get(chat);
        if let Some(id) = session {
            if pending.is_some_and(|request| request.request.as_deref() == Some(id)) {
                self.older_ids_match = true;
                return AnswerOwner::Pending;
            }
            if let Some(index) = self
                .late_older
                .iter()
                .position(|late| late.chat == chat && late.request.as_deref() == Some(id))
            {
                self.older_ids_match = true;
                return AnswerOwner::Late(index);
            }
            if self.older_ids_match {
                // The id is none of ours. Only a request whose send has not
                // returned yet has no id to compare, and may be this one.
                return if pending.is_some_and(|request| request.request.is_none()) {
                    AnswerOwner::Pending
                } else {
                    AnswerOwner::Unclaimed
                };
            }
        }
        if pending.is_some() {
            return AnswerOwner::Pending;
        }
        match self.late_older.iter().position(|late| late.chat == chat) {
            Some(index) => AnswerOwner::Late(index),
            None => AnswerOwner::Unclaimed,
        }
    }

    /// Remembers a request that timed out, in case its answer still comes.
    pub(super) fn remember_late(&mut self, chat: ChatId, request: OlderRequest) {
        if self.late_older.len() >= LATE_OLDER_LIMIT {
            self.late_older.pop_front();
        }
        self.late_older.push_back(LateOlder {
            chat,
            serial: request.serial,
            background: request.background,
            request: request.request,
        });
    }

    /// Times out unanswered phone-history requests.
    pub(super) fn expire_older_requests(&mut self) {
        let expired: Vec<ChatId> = self
            .pending_older
            .iter()
            .filter(|(_, request)| request.asked.elapsed() > PHONE_PATIENCE)
            .map(|(chat, _)| chat.clone())
            .collect();
        for chat in expired {
            let Some(request) = self.pending_older.remove(&chat) else {
                continue;
            };
            let (explicit, background) = (request.explicit, request.background);
            self.remember_late(chat.clone(), request);
            if background {
                // Only this chat backs off; the others keep the normal
                // background pace. Nothing is shown for the failed request.
                self.prefetch.timeout_history(&chat, Instant::now());
                self.emit(Event::OlderFetched {
                    chat,
                    more: true,
                    silent: true,
                });
                continue;
            }
            self.emit(Event::OlderFetched {
                chat: chat.clone(),
                more: true,
                silent: false,
            });
            // A phone often leaves an automatic request for a short or empty
            // chat unanswered when it has nothing to add, so only a request
            // the reader made reports the silence, once per chat; later
            // retries back off quietly.
            if explicit && self.older_warned.insert(chat) {
                self.emit(Event::Error(
                    "Your phone did not send older messages. Check that it is online".to_owned(),
                ));
            }
        }
    }

    /// Asks the phone for messages before the archive's earliest one.
    /// `background` marks a prefetch request: it never moves the view and its
    /// failures stay quiet. Returns whether a request was sent.
    pub(super) fn fetch_older(&mut self, chat: ChatId, explicit: bool, background: bool) -> bool {
        if let Some(request) = self.pending_older.get_mut(&chat) {
            // The reader scrolled up while an automatic request was waiting.
            request.explicit |= explicit;
            if !background && request.background {
                // The reader takes the background request over: its answer
                // is the page they are waiting for, and it no longer counts
                // as the background's.
                request.background = false;
                self.prefetch.promote(&chat);
            }
            return false;
        }
        if self.archive.history_start(&chat).unwrap_or(false) {
            // The phone already said it has nothing older.
            if !background {
                self.emit(Event::OlderFetched {
                    chat,
                    more: false,
                    silent: false,
                });
            }
            return false;
        }
        // Chats without messages request history from the current time.
        let (id, from_me, timestamp) = match self.archive.oldest(&chat) {
            Ok(Some(oldest)) => (oldest.id, oldest.from_me, oldest.timestamp),
            _ => (String::new(), false, crate::util::now()),
        };
        self.request_history(chat, id, from_me, timestamp, explicit, background)
    }

    pub(super) fn reload_history(&mut self, chat: ChatId, message: String) {
        if let Some(request) = self.pending_older.get(&chat) {
            if !request.background {
                return;
            }
            // A background request is in the way of one the reader made.
            // It steps aside and its answer, if it comes, stays quiet.
            if let Some(request) = self.pending_older.remove(&chat) {
                self.prefetch.promote(&chat);
                self.remember_late(chat.clone(), request);
            }
        }
        let Ok(Some(anchor)) = self.archive.message(&chat, &message) else {
            self.emit(Event::OlderFetched {
                chat,
                more: true,
                silent: false,
            });
            self.emit(Event::Error(
                "This message is no longer in the archive".into(),
            ));
            return;
        };
        // This repairs gaps inside existing history, even when the phone has
        // already told us there is nothing before the start of the chat.
        self.older_warned.remove(&chat);
        self.request_history(
            chat,
            anchor.id,
            anchor.from_me,
            anchor.timestamp,
            true,
            false,
        );
    }

    pub(super) fn request_history(
        &mut self,
        chat: ChatId,
        id: String,
        from_me: bool,
        timestamp: i64,
        explicit: bool,
        background: bool,
    ) -> bool {
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            // Offline requests retry after reconnection; the banner shows state.
            if !background {
                self.emit(Event::OlderFetched {
                    chat,
                    more: true,
                    silent: false,
                });
            }
            return false;
        };
        self.older_serial += 1;
        let serial = self.older_serial;
        self.pending_older.insert(
            chat.clone(),
            OlderRequest {
                asked: Instant::now(),
                before: (timestamp, id.clone()),
                explicit,
                background,
                serial,
                request: None,
            },
        );
        let commands = self.commands.clone();
        tokio::spawn(async move {
            match client
                // Despite its `Ms` name, the protocol field takes Unix seconds.
                // https://github.com/tulir/whatsmeow/commit/54650307d891f89ab346a57953d316106caee371
                .fetch_message_history(&jid, &id, from_me, timestamp, PHONE_BATCH)
                .await
            {
                Ok(request) => {
                    let _ = commands.send(Command::OlderSent {
                        chat,
                        serial,
                        request,
                    });
                }
                Err(error) => {
                    log::warn!("could not request older messages");
                    let _ = commands.send(Command::OlderFailed {
                        chat,
                        serial,
                        error: format!("Could not request older messages from your phone: {error}"),
                    });
                }
            }
        });
        true
    }

    /// Records the id a history request went out under, so its answer can be
    /// matched to it.
    pub(super) fn older_sent(&mut self, chat: ChatId, serial: u64, request: String) {
        if let Some(pending) = self
            .pending_older
            .get_mut(&chat)
            .filter(|pending| pending.serial == serial)
        {
            pending.request = Some(request);
        } else if let Some(late) = self
            .late_older
            .iter_mut()
            .find(|late| late.serial == serial)
        {
            late.request = Some(request);
        }
    }

    /// A history request that could not be sent. Only the request it belongs
    /// to is finished: a newer request for the same chat keeps waiting.
    pub(super) fn older_failed(&mut self, chat: ChatId, serial: u64, error: String) {
        if !self
            .pending_older
            .get(&chat)
            .is_some_and(|pending| pending.serial == serial)
        {
            // Its timeout has already been reported.
            self.late_older.retain(|late| late.serial != serial);
            return;
        }
        let Some(request) = self.pending_older.remove(&chat) else {
            return;
        };
        if request.background {
            self.prefetch.fail_history(&chat, Instant::now());
            self.emit(Event::OlderFetched {
                chat,
                more: true,
                silent: true,
            });
            return;
        }
        self.emit(Event::OlderFetched {
            chat: chat.clone(),
            more: true,
            silent: false,
        });
        // Automatic requests retry quietly, as their timeouts do.
        if request.explicit && self.older_warned.insert(chat) {
            self.emit(Event::Error(error));
        }
    }

    /// Fills the archive slowly: one phone-history request every twenty
    /// seconds at most, and only while no other history request is out, so a
    /// reader scrolling up does not run into the phone's rate limit. The
    /// chats to ask come from the queue `prefetch::State` keeps in memory.
    pub(super) fn pump_prefetch(&mut self) {
        if !self.status.is_connected() || !self.prefetch.on {
            return;
        }
        if self.prefetch.needs_chats() {
            self.refresh_prefetch_queue();
        }
        let busy = !self.pending_older.is_empty() || self.poll_history.in_flight();
        let Some(chat) = self.prefetch.next_history(Instant::now(), busy) else {
            return;
        };
        if self.archive.history_start(&chat).unwrap_or(false) {
            // The phone has said this chat has nothing older.
            self.prefetch.exhaust(&chat);
            return;
        }
        if self.fetch_older(chat.clone(), false, true) {
            self.prefetch.start_history(chat);
        } else {
            self.prefetch.defer(&chat);
        }
    }

    /// Builds the prefetch queue from the archive's chat list, without
    /// sending that list to the interface again.
    pub(super) fn refresh_prefetch_queue(&mut self) {
        match self.archive.chats() {
            Ok(mut chats) => {
                chats.retain(|chat| chat.last.is_some() || self.canonical_str(&chat.id) == chat.id);
                self.prefetch.set_chats(&chats);
            }
            Err(error) => log::warn!("could not list chats: {error}"),
        }
    }

    // --- commands --------------------------------------------------------

    /// Saves a validated contact through the current account and tags its asynchronous completion.
    pub(super) fn save_contact(
        &mut self,
        id: String,
        full_name: String,
        first_name: Option<String>,
        to_phone: bool,
    ) {
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&id)) else {
            self.emit(Event::Error("Not connected to WhatsApp".to_owned()));
            return;
        };
        let commands = self.commands.clone();
        let generation = self.contact_generation;
        tokio::spawn(async move {
            let error = client
                .chat_actions()
                .save_contact(&jid, Some(full_name.clone()), first_name.clone(), to_phone)
                .await
                .err()
                .map(|error| error.to_string());
            let _ = commands.send(Command::ContactSaved {
                generation,
                id,
                name: full_name,
                first_name,
                error,
            });
        });
    }
}
