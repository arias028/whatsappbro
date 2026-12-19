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
    pub(super) fn ingest(&mut self, message: &Arc<wa::Message>, info: &MessageInfo) {
        self.learn_source(&info.source);
        if info.source.chat.is_status_broadcast() || info.is_status_stanza {
            self.ingest_status(message, info);
            return;
        }
        let Some(chat) = self.message_chat(info) else {
            log::debug!("a broadcast-list message without its sender was not filed");
            return;
        };
        // A list's disappearing timer is not that of the chat its messages
        // are filed in.
        let list = received_through_list(&info.source);
        let from_me = info.source.is_from_me;
        let sender = if from_me {
            self.me()
        } else if list.is_some() {
            // The person whose chat it is, even when it came back without
            // its sender.
            chat.clone()
        } else {
            self.canonical(&info.source.sender)
        };
        let push_name = (!info.push_name.is_empty()).then(|| info.push_name.clone());
        let base = message.get_base_message();
        // Our phone's reaction to a contact's list message names the list,
        // and the message is in the chat with them.
        let chat = if from_me
            && info.source.chat.is_broadcast_list()
            && let Some(target) = reaction_target(base)
            && let Ok(Some(filed)) = self
                .archive
                .broadcast_list_chat(&info.source.chat.to_non_ad_string(), &target)
        {
            filed
        } else {
            chat
        };
        // An edit, a deletion or a reaction naming a message an earlier
        // version left in the list chat finds it there.
        let chat = match (&list, message_target(base)) {
            (Some(list), Some(target))
                if matches!(self.archive.message(&chat, &target), Ok(None))
                    && matches!(self.archive.message(list, &target), Ok(Some(_))) =>
            {
                list.clone()
            }
            _ => chat,
        };
        if let Some(expiration) = base.get_ephemeral_expiration()
            && list.is_none()
            && self
                .archive
                .ephemeral_expiration(&chat)
                .ok()
                .flatten()
                .is_none()
        {
            self.ensure_chat(&chat, push_name.as_deref());
            let _ = self.archive.set_ephemeral(&chat, expiration, 0);
        }

        if let Some(protocol) = base.protocol_message.as_option() {
            use wa::message::protocol_message::Type;
            if protocol.r#type == Some(Type::AI_METADATA_OPERATION) {
                if let Some(sync) = protocol
                    .ai_metadata_operation
                    .as_option()
                    .and_then(|op| op.hatch_metadata_sync.as_option())
                {
                    self.handle_hatch_metadata_sync(sync);
                }
                return;
            }
            if protocol.r#type == Some(Type::EPHEMERAL_SETTING) {
                if list.is_some() {
                    return;
                }
                if let Some(expiration) = protocol.ephemeral_expiration {
                    let timestamp = protocol
                        .ephemeral_setting_timestamp
                        .unwrap_or_else(|| info.timestamp.as_secs());
                    let used_fallback = protocol.ephemeral_setting_timestamp.is_none();
                    // Message removal does not order a timer setting, so a
                    // newer setting that predates a clear still applies. Only
                    // a chat removed outright is not brought back by one.
                    if self.archive.chat(&chat).ok().flatten().is_none()
                        && self.predates_removal(&chat, timestamp)
                    {
                        return;
                    }
                    self.ensure_chat(&chat, push_name.as_deref());
                    let accepted = self
                        .archive
                        .set_ephemeral(&chat, expiration, timestamp)
                        .unwrap_or(false);
                    log::debug!(
                        target: "whatsappbro::disappearing",
                        "protocol timer update: duration={expiration}s timestamp={timestamp} fallback_timestamp={used_fallback} accepted={accepted}"
                    );
                    if accepted {
                        self.file_timer_notice(
                            &chat,
                            &format!("{}{}", crate::model::TIMER_NOTICE_PREFIX, info.id),
                            sender.clone(),
                            from_me,
                            timestamp,
                            expiration,
                            push_name.as_deref(),
                        );
                        self.emit_chat(&chat);
                    }
                } else {
                    log::debug!(
                        target: "whatsappbro::disappearing",
                        "protocol timer update missing expiration"
                    );
                }
                return;
            }
            let Some(target) = protocol.key.as_option().and_then(|key| key.id.clone()) else {
                return;
            };
            match protocol.r#type {
                Some(Type::REVOKE) => {
                    let old = self.archive.message(&chat, &target).ok().flatten();
                    // A late answer to an edit sent from here must not
                    // replace what the phone did since.
                    self.edits.remove(&(chat.clone(), target.clone()));
                    if let Ok(true) =
                        self.archive
                            .set_content(&chat, &target, &Content::Revoked, false)
                    {
                        self.emit_message(&chat, &target);
                        self.emit_chat(&chat);
                        self.media_changed(&chat, old.as_ref().map(|old| &old.content), None);
                    }
                }
                Some(Type::MESSAGE_EDIT) => {
                    self.edits.remove(&(chat.clone(), target.clone()));
                    if let Some(edited) = protocol.edited_message.as_option()
                        && let Some(mut content) = classify(edited)
                    {
                        let mentions =
                            self.mentions_of(&recorded_mention_ids(edited.get_base_message()));
                        // Preserve downloaded media when updating a caption.
                        let existing = self.archive.message(&chat, &target).ok().flatten();
                        if let Some(existing) = &existing {
                            content.keep_local_paths(&existing.content);
                        }
                        let updated = if info.bot_info.is_some()
                            || crate::model::is_bot_jid(&chat)
                            || edited.get_base_message().rich_response_message.is_set()
                        {
                            // Streaming AI response chunks update the target bubble
                            // and its raw protobuf without tagging it as user-edited.
                            let raw = edited.encode_to_vec();
                            self.archive
                                .set_content_and_raw(&chat, &target, &content, false, Some(&raw))
                                .unwrap_or(false)
                        } else {
                            self.archive
                                .set_edited_content(&chat, &target, &content, &mentions)
                                .unwrap_or(false)
                        };
                        if updated {
                            self.emit_message(&chat, &target);
                            self.emit_chat(&chat);
                            self.media_changed(
                                &chat,
                                existing.as_ref().map(|existing| &existing.content),
                                Some(&content),
                            );
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if let Some(reaction) = base.reaction_message.as_option() {
            self.store_plain_reaction(
                &chat,
                &sender,
                from_me,
                reaction,
                info.timestamp.as_millis(),
            );
            return;
        }
        if base.enc_reaction_message.is_set() {
            self.store_enc_reaction(
                &chat,
                &sender,
                from_me,
                base,
                info.timestamp.as_millis(),
            );
            return;
        }
        if let Some(update) = base.poll_update_message.as_option() {
            self.ingest_poll_vote(
                &chat,
                &info.id,
                &info.source.sender.to_non_ad_string(),
                from_me,
                info.timestamp.as_secs(),
                update,
            );
            return;
        }
        if let Some(pin) = base.pin_in_chat_message.as_option() {
            self.ingest_pin(
                &chat,
                pin,
                base,
                info.timestamp.as_secs(),
                &sender,
                from_me,
            );
            return;
        }
        if self.update_live_location(&chat, &sender, base, info) {
            return;
        }
        if let Some((parent, clip)) = motion_clip(base) {
            self.file_motion_clip(&chat, &parent, &sender, &clip);
            return;
        }
        let Some(mut content) = classify(message) else {
            return;
        };
        if let Content::PhoneOnly { live_location, .. } = &mut content
            && info.media_type == Some(EncMediaType::LiveLocation)
        {
            *live_location = true;
            if self.absorb_masked_live_location(&chat, &sender, &info.id, info) {
                return;
            }
        }
        let quoted = self.quoted_of(base);
        let mentions = self.mentions_of(&recorded_mention_ids(base));
        let row = Message {
            id: info.id.to_string(),
            chat: chat.clone(),
            sender,
            sender_name: if from_me {
                None
            } else {
                push_name.as_ref().map(ToString::to_string)
            },
            from_me,
            timestamp: info.timestamp.as_secs(),
            content,
            status: if from_me {
                Delivery::Sent
            } else {
                Delivery::None
            },
            delivered_at: None,
            read_at: None,
            quoted,
            reactions: Vec::new(),
            history_order: None,
            edited: false,
            mentions,
            forwarded: forwarded_of(base),
            thumbnail: thumbnail_of(base),
        };
        let is_poll = matches!(row.content, Content::Poll { .. });
        self.remember_poll(&row, message, &info.source.sender.to_non_ad_string(), None);
        // A new, normally delivered creation has no earlier votes to recover.
        // Offline delivery, PDO recovery and replay of an archived poll do not
        // establish that baseline: they may already have votes on the phone.
        let poll_baseline = is_poll
            && !info.is_offline
            && info.unavailable_request_id.is_none()
            && matches!(self.archive.message(&chat, &row.id), Ok(None));
        // A placeholder stored while the message could not be opened does
        // not count: this is the first time its content arrives.
        let sent_elsewhere = from_me
            && match self.archive.message(&chat, &row.id) {
                Ok(None) => true,
                Ok(Some(stored)) => stored.content.is_placeholder(),
                Err(_) => false,
            };
        let id = row.id.clone();
        self.archive_list_message(
            list,
            row,
            Some(message.encode_to_vec()),
            push_name.as_deref(),
            poll_baseline,
        );
        if sent_elsewhere {
            self.settle_early_receipts(&chat, &id);
        }
        if is_poll {
            self.pump_poll_votes();
        }
    }

    /// Applies a live location position to the share it belongs to, so a
    /// moving sender keeps one bubble and one archive row. Returns false when
    /// the message starts a share, which is then stored like any other.
    pub(super) fn update_live_location(
        &mut self,
        chat: &str,
        sender: &str,
        base: &wa::Message,
        info: &MessageInfo,
    ) -> bool {
        let Some((mut content, reference)) = live_location_of(base) else {
            return false;
        };
        let now = info.timestamp.as_secs();
        if let Content::LiveLocation { updated, .. } = &mut content {
            *updated = now;
        }
        let Some((mut share, named)) = self.live_share(chat, sender, &info.id, reference, now)
        else {
            return false;
        };
        if !live_location_newer(&share, &content) {
            // A position the named share already has, or an older one,
            // changes nothing. One that only looks like it continues the
            // sender's latest share starts a new share instead.
            return named;
        }
        share.content = content;
        if let Some(thumbnail) = thumbnail_of(base) {
            share.thumbnail = Some(thumbnail);
        }
        // The row keeps its start time, so a moving share does not reorder
        // the chat list or the conversation.
        if let Err(error) = self.archive.insert_message(&share, None) {
            log::warn!("could not store a live location update: {error}");
            return true;
        }
        self.emit_message(chat, &share.id);
        true
    }

    /// Whether a masked live location only continues the share `sender`
    /// last posted in this chat. Linked devices cannot follow the position,
    /// so a share keeps the one bubble it started with: the card it already
    /// shows keeps its last position and says the newer ones are on the
    /// phone, and a share this device was never able to read keeps its
    /// single placeholder.
    pub(super) fn absorb_masked_live_location(
        &mut self,
        chat: &str,
        sender: &str,
        id: &str,
        info: &MessageInfo,
    ) -> bool {
        let now = info.timestamp.as_secs();
        if self.mark_share_on_the_phone(chat, sender, now) {
            return true;
        }
        let Ok(Some(latest)) = self.archive.latest_id_from(chat, sender) else {
            return false;
        };
        if latest == id {
            return false;
        }
        self.archive
            .message(chat, &latest)
            .ok()
            .flatten()
            .is_some_and(|message| {
                matches!(
                    message.content,
                    Content::PhoneOnly {
                        live_location: true,
                        ..
                    }
                ) && info.timestamp.as_secs() - message.timestamp <= LIVE_LOCATION_LIMIT
            })
    }

    /// Whether the sender's share in this chat is a card, marking it as the
    /// one that cannot follow the phone's newer positions, and whether the
    /// position that arrived belongs to it. That card is the share's whole
    /// row, so it owns the fact instead of the chat growing a second bubble.
    pub(super) fn mark_share_on_the_phone(&mut self, chat: &str, sender: &str, now: i64) -> bool {
        let since = now - LIVE_LOCATION_LIMIT;
        let Ok(Some(latest)) = self.archive.unique_live_location(chat, sender, since) else {
            return false;
        };
        let Ok(Some(mut share)) = self.archive.message(chat, &latest) else {
            return false;
        };
        // The share's newest position may be newer than this event: a masked
        // event that arrives out of order says nothing about positions the
        // card already shows, so it must not claim the phone holds them.
        if live_location_time(&share) > now {
            return false;
        }
        if share.content.live_location_over(share.timestamp, now) {
            return false;
        }
        let Content::LiveLocation { newer_on_phone, .. } = &mut share.content else {
            return false;
        };
        if *newer_on_phone {
            return true;
        }
        *newer_on_phone = true;
        if let Err(error) = self.archive.insert_message(&share, None) {
            log::warn!("could not store a live location position notice: {error}");
        }
        self.emit_message(chat, &latest);
        true
    }

    /// The stored live location that a position from `sender` updates: the
    /// message it names, the same message again, or the sender's share in
    /// this chat that last moved within [`LIVE_LOCATION_GAP`]. The flag tells
    /// whether the position named its share.
    pub(super) fn live_share(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        reference: Option<String>,
        now: i64,
    ) -> Option<(Message, bool)> {
        let ours = |message: &Message| {
            message.sender == sender && matches!(message.content, Content::LiveLocation { .. })
        };
        for candidate in reference.iter().map(String::as_str).chain([id]) {
            if let Ok(Some(message)) = self.archive.message(chat, candidate)
                && ours(&message)
            {
                return Some((message, true));
            }
        }
        let latest = self
            .archive
            .latest_live_location(chat, sender, now - LIVE_LOCATION_LIMIT)
            .ok()??;
        let message = self.archive.message(chat, &latest).ok()??;
        let moving = !message.content.live_location_over(message.timestamp, now)
            && now - live_location_time(&message) <= LIVE_LOCATION_GAP;
        moving.then_some((message, false))
    }

    pub(super) fn store_plain_reaction(
        &mut self,
        chat: &str,
        sender: &str,
        from_me: bool,
        reaction: &wa::message::ReactionMessage,
        sent_at: i64,
    ) {
        let Some(target) = reaction
            .key
            .as_option()
            .and_then(|key| key.id.clone())
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        let emoji = reaction_emoji(reaction.text.as_deref(), reaction.grouping_key.as_deref())
            .unwrap_or_default();
        let sent_at = reaction.sender_timestamp_ms.unwrap_or(sent_at);
        let body = HistoryReactionBody::Plain(emoji);
        let reaction = WaitingReaction::new(chat, &target, sender, from_me, body, sent_at);
        self.file_reaction(reaction, None);
    }

    pub(super) fn store_enc_reaction(
        &mut self,
        chat: &str,
        sender: &str,
        from_me: bool,
        message: &wa::Message,
        sent_at: i64,
    ) {
        let Some(env) = extract_secret_encrypted(message) else {
            return;
        };
        if env.kind != SecretEncKind::EncReaction {
            return;
        }
        let Some(target) = env.target_id().filter(|id| !id.is_empty()) else {
            return;
        };
        let body = HistoryReactionBody::Encrypted {
            payload: env.enc_payload.to_vec(),
            iv: env.enc_iv.to_vec(),
        };
        let reaction = WaitingReaction::new(chat, target, sender, from_me, body, sent_at);
        self.file_reaction(reaction, None);
    }

    /// Applies a reaction, or its removal. One whose target is not filed yet
    /// waits for it in `early`: offline, messages are filed in batches, and a
    /// reaction's target may only come with history.
    pub(super) fn file_reaction(
        &mut self,
        reaction: WaitingReaction,
        secrets: Option<&HashMap<String, Vec<u8>>>,
    ) {
        if matches!(
            self.archive.message(&reaction.chat, &reaction.target),
            Ok(None)
        ) {
            self.early.wait_reaction(reaction);
            return;
        }
        let WaitingReaction {
            chat,
            target,
            sender,
            from_me,
            body,
            sent_at,
            ..
        } = reaction;
        if let Some(updated) = self.apply_reaction(&chat, &target, &sender, from_me, body, secrets)
        {
            // As on WhatsApp, someone reacting to one of our messages brings
            // the chat up the list; history (which passes its secrets) and a
            // removed reaction do not.
            let raised = secrets.is_none()
                && !from_me
                && updated.from_me
                && updated
                    .reactions
                    .iter()
                    .any(|reaction| reaction.sender == sender && !reaction.emoji.is_empty());
            self.emit(Event::MessageUpdated(Box::new(updated)));
            if raised {
                let at = (sent_at / 1000).min(crate::util::now());
                if let Err(error) = self.archive.touch_activity(&chat, at) {
                    log::warn!("could not date a chat by its reaction: {error}");
                }
                self.emit_chat(&chat);
            }
        }
    }

    pub(super) fn apply_reaction(
        &self,
        chat: &str,
        target: &str,
        sender: &str,
        from_me: bool,
        body: HistoryReactionBody,
        secrets: Option<&HashMap<String, Vec<u8>>>,
    ) -> Option<Message> {
        let emoji = match body {
            HistoryReactionBody::Plain(emoji) => emoji,
            HistoryReactionBody::Encrypted { payload, iv } => {
                self.decrypt_enc_reaction(chat, target, sender, &payload, &iv, secrets)?
            }
        };
        match self
            .archive
            .set_reaction(chat, target, sender, from_me, &emoji)
        {
            Ok(updated) => updated,
            Err(error) => {
                log::warn!("could not store a reaction: {error}");
                None
            }
        }
    }

    /// Applies the phone's read and the reactions that arrived before this
    /// message was filed. Returns whether the phone had read it.
    pub(super) fn settle_early_events(&mut self, chat: &str, id: &str) -> bool {
        let Ok(Some(message)) = self.archive.message(chat, id) else {
            return false;
        };
        let read = self.early.take_read(chat, id).filter(|_| !message.from_me);
        if read.is_some() {
            let _ = self.archive.mark_read_to(chat, id);
        }
        if read == Some(true) {
            self.store_played(chat, id);
        }
        for waiting in self.early.take_reactions(chat, id) {
            // The sender's privacy id may have been mapped since.
            let sender = self.canonical_str(&waiting.sender);
            self.apply_reaction(chat, id, &sender, waiting.from_me, waiting.body, None);
        }
        read.is_some()
    }

    /// Files an incoming voice message as played, here or on another device,
    /// and tells the interface when that is news.
    pub(super) fn store_played(&self, chat: &str, id: &str) {
        match self.archive.mark_played(chat, id) {
            Ok(true) => self.emit_message(chat, id),
            Ok(false) => {}
            Err(error) => log::warn!("could not store a played voice message: {error}"),
        }
    }

    /// Opens an edit history carries encrypted (#582) with the secret of the
    /// message it edits: from this chunk, the archive, or the history entry
    /// itself. Only the author edits a message, so the author is both the
    /// original's sender and the editor, by phone number or privacy id.
    /// Returns the edited body and the secret that opened it.
    pub(super) fn open_history_edit(
        &self,
        chat: &str,
        target: &str,
        sender: Option<&str>,
        from_me: bool,
        edit: &SealedEdit,
        secrets: &HashMap<String, Vec<u8>>,
    ) -> Option<(wa::Message, Vec<u8>)> {
        let (author, fallback) = if from_me {
            let pn = self.me_pn.as_deref().and_then(Self::jid_of);
            let lid = self.me_lid.as_deref().and_then(Self::jid_of);
            match (pn, lid) {
                (Some(pn), lid) => (pn, lid),
                (None, Some(lid)) => (lid, None),
                (None, None) => return None,
            }
        } else {
            let author = Self::jid_of(sender.unwrap_or(chat))?;
            let fallback = self.alt_jid(&author);
            (author, fallback)
        };
        let archived = self
            .archive
            .raw(chat, target)
            .ok()
            .flatten()
            .as_deref()
            .and_then(message_secret_from_raw);
        let mut tried: Vec<&[u8]> = Vec::new();
        for secret in [
            secrets.get(target).map(Vec::as_slice),
            archived.as_deref(),
            edit.entry_secret.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if secret.len() != 32 || tried.contains(&secret) {
                continue;
            }
            tried.push(secret);
            let Ok(inner) = decrypt_secret_encrypted_with_fallback(
                &edit.payload,
                &edit.iv,
                secret,
                SecretEncKind::MessageEdit,
                target,
                &author,
                &author,
                fallback.as_ref(),
                fallback.as_ref(),
            ) else {
                continue;
            };
            let body = inner
                .protocol_message
                .into_option()?
                .edited_message
                .into_option()?;
            return Some((body, secret.to_vec()));
        }
        None
    }

    pub(super) fn apply_history_reaction(
        &mut self,
        chat: &str,
        reaction: HistoryReaction,
        secrets: &HashMap<String, Vec<u8>>,
    ) {
        let sender = if reaction.from_me {
            self.me()
        } else {
            reaction
                .sender
                .as_deref()
                .map(|sender| self.canonical_str(sender))
                .unwrap_or_else(|| chat.to_owned())
        };
        let reaction = WaitingReaction::new(
            chat,
            &reaction.target,
            &sender,
            reaction.from_me,
            reaction.body,
            reaction.sent_at,
        );
        self.file_reaction(reaction, Some(secrets));
    }

    pub(super) fn decrypt_enc_reaction(
        &self,
        chat: &str,
        target: &str,
        reactor: &str,
        payload: &[u8],
        iv: &[u8],
        secrets: Option<&HashMap<String, Vec<u8>>>,
    ) -> Option<String> {
        let parent = self.archive.message(chat, target).ok().flatten()?;
        let secret = secrets
            .and_then(|secrets| secrets.get(target).cloned())
            .or_else(|| {
                self.archive
                    .poll_key(chat, target)
                    .ok()
                    .flatten()
                    .map(|(_, secret)| secret)
            })
            .or_else(|| {
                self.archive
                    .raw(chat, target)
                    .ok()
                    .flatten()
                    .as_deref()
                    .and_then(message_secret_from_raw)
            })?;
        let parent_jid = Self::jid_of(&parent.sender)?;
        let reactor_jid = Self::jid_of(reactor)?;
        let fallback_parent = self.alt_jid(&parent_jid);
        let fallback_reactor = self.alt_jid(&reactor_jid);
        let inner = decrypt_secret_encrypted_with_fallback(
            payload,
            iv,
            &secret,
            SecretEncKind::EncReaction,
            target,
            &parent_jid,
            &reactor_jid,
            fallback_parent.as_ref(),
            fallback_reactor.as_ref(),
        )
        .ok()?;
        let reaction = inner.reaction_message.as_option()?;
        Some(
            reaction_emoji(reaction.text.as_deref(), reaction.grouping_key.as_deref())
                .unwrap_or_default(),
        )
    }

    pub(super) fn alt_jid(&self, jid: &Jid) -> Option<Jid> {
        if jid.is_lid() {
            let pn = self.lid_to_pn.get(jid.user_base())?;
            format!("{pn}@s.whatsapp.net").parse().ok()
        } else {
            self.lid_to_pn.iter().find_map(|(lid, pn)| {
                (*pn == jid.user_base())
                    .then(|| format!("{lid}@lid").parse().ok())
                    .flatten()
            })
        }
    }

    /// Stores a placeholder for a message this device could not open, so
    /// it never vanishes without a trace. That includes our own messages
    /// sent from the phone: WhatsApp keeps some of them, such as live
    /// locations, off linked devices, and they belong in the chat all the same.
    pub(super) fn ingest_undecryptable(
        &mut self,
        info: &MessageInfo,
        unavailable: wa_events::UnavailableType,
        mode: wa_events::DecryptFailMode,
    ) {
        self.learn_source(&info.source);
        // The sender marks internal traffic, such as reactions and protocol
        // messages, as not worth a placeholder.
        if info.source.chat.is_status_broadcast()
            || info.is_status_stanza
            || mode == wa_events::DecryptFailMode::Hide
        {
            return;
        }
        let from_me = info.source.is_from_me;
        let Some(chat) = self.message_chat(info) else {
            log::debug!("an unreadable broadcast-list message without its sender was not filed");
            return;
        };
        if self
            .archive
            .message(&chat, &info.id)
            .ok()
            .flatten()
            .is_some()
        {
            return;
        }
        let push_name = (!info.push_name.is_empty()).then(|| info.push_name.clone());
        let list = received_through_list(&info.source);
        let sender = if from_me {
            self.me()
        } else if list.is_some() {
            // The person whose chat it is, as in `ingest`.
            chat.clone()
        } else {
            self.canonical(&info.source.sender)
        };
        let live_location = info.media_type == Some(EncMediaType::LiveLocation);
        if live_location && self.absorb_masked_live_location(&chat, &sender, &info.id, info) {
            return;
        }
        let row = Message {
            id: info.id.to_string(),
            chat,
            sender,
            sender_name: if from_me {
                None
            } else {
                push_name.as_ref().map(ToString::to_string)
            },
            from_me,
            timestamp: info.timestamp.as_secs(),
            content: match unavailable {
                // A live location keeps moving on the phone only, so say
                // where to follow it rather than that it is on its way.
                _ if live_location => Content::PhoneOnly {
                    view_once: false,
                    live_location: true,
                    once: None,
                },
                // The phone never shares these with linked devices, so do not
                // suggest that the message is still on its way.
                wa_events::UnavailableType::ViewOnce => Content::PhoneOnly {
                    view_once: true,
                    live_location: false,
                    once: None,
                },
                wa_events::UnavailableType::Hosted | wa_events::UnavailableType::Bot => {
                    Content::PhoneOnly {
                        view_once: false,
                        live_location: false,
                        once: None,
                    }
                }
                _ => Content::Unsupported {
                    what: "Waiting for this message. Open WhatsApp on your phone".to_owned(),
                },
            },
            status: if from_me {
                Delivery::Sent
            } else {
                Delivery::None
            },
            delivered_at: None,
            read_at: None,
            quoted: None,
            reactions: Vec::new(),
            history_order: None,
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        };
        let id = row.id.clone();
        let chat = row.chat.clone();
        self.archive_list_message(list, row, None, push_name.as_deref(), false);
        if from_me {
            self.settle_early_receipts(&chat, &id);
        }
    }

    /// Archives a message and emits chat and row updates.
    pub(super) fn store_message(&mut self, message: Message, raw: Option<Vec<u8>>, push_name: Option<&str>) {
        self.archive_message(message, raw, push_name, false);
    }

    /// The phone's "Keep chats archived" once it has said, else Settings'.
    /// A stored setting that could not be read is read again here, and
    /// keeps chats archived while it stays unreadable.
    pub(super) fn keeps_chats_archived(&mut self) -> bool {
        if self.phone_unarchive_unread {
            match self.archive.unarchive_chats() {
                Ok(setting) => {
                    self.phone_unarchive_chats = setting;
                    self.phone_unarchive_unread = false;
                }
                Err(_) => return true,
            }
        }
        self.phone_unarchive_chats
            .map_or(self.keep_chats_archived, |unarchive| !unarchive)
    }

    /// Stores `message`; `poll_baseline` records a live poll creation's
    /// zero-vote baseline once the row is archived, before the interface
    /// hears of it. A skipped or failed insert leaves no baseline behind.
    pub(super) fn archive_message(
        &mut self,
        message: Message,
        raw: Option<Vec<u8>>,
        push_name: Option<&str>,
        poll_baseline: bool,
    ) {
        if self.predates_removal(&message.chat, message.timestamp)
            || self.message_was_removed(&message.chat, &message.id)
        {
            return;
        }
        let chat = message.chat.clone();
        self.ensure_chat(&chat, if message.from_me { None } else { push_name });
        if let Some(push_name) = push_name
            && !message.from_me
        {
            let sender = message.sender.clone();
            self.remember_push_name(&sender, push_name);
        }
        let existing = self.archive.message(&chat, &message.id).ok().flatten();
        let is_new = existing.is_none();
        let mut message = message;
        // A duplicate delivery or a history replay reclassifies the same
        // message. Carry what the row already knew about its files over, or
        // the insert below replaces the content with a fresh classification
        // that has no downloaded path.
        if let Some(existing) = &existing {
            message.content.keep_local_paths(&existing.content);
            keep_live_location_notice(&mut message.content, existing);
        }
        if let Err(error) = self.archive.insert_message(&message, raw.as_deref()) {
            log::warn!("could not store a message: {error}");
            return;
        }
        // Only a stored message can be moved to the server's time.
        if message.from_me && message.status == Delivery::Pending {
            self.awaiting_ack.insert(
                message.id.clone(),
                AwaitingAck::Message(message.chat.clone()),
            );
        }
        self.retire_local_call_twins(&message);
        if existing
            .as_ref()
            .is_none_or(|existing| existing.content != message.content)
        {
            self.media_changed(
                &chat,
                existing.as_ref().map(|existing| &existing.content),
                Some(&message.content),
            );
        }
        if poll_baseline && let Err(error) = self.archive.mark_poll_history(&chat, &message.id) {
            log::warn!("could not store a live poll baseline: {error}");
        }
        // History is filed elsewhere, so this is a live message, ours or
        // theirs. A duplicate delivery or one older than the archiving does
        // not bring the chat back.
        if is_new
            && !self.keeps_chats_archived()
            && let Err(error) = self
                .archive
                .unarchive_for_message(&chat, message.timestamp.saturating_mul(1000))
        {
            log::warn!("could not unarchive a chat: {error}");
        }
        // The phone may have read it, and reacted, before it reached us.
        let read_on_phone = self.settle_early_events(&chat, &message.id);
        let unread = is_new
            && !message.from_me
            && !read_on_phone
            && self
                .archive
                .read_through(&chat)
                .ok()
                .flatten()
                // A new live message may share the read message's second. Its
                // distinct id already passed the duplicate check above.
                .is_none_or(|through| message.timestamp >= through);
        if unread {
            let _ = self.archive.bump_unread(&chat);
        } else if message.from_me
            && matches!(
                message.status,
                Delivery::Sent | Delivery::Delivered | Delivery::Read | Delivery::Played
            )
        {
            // A reply sent from the phone/another companion reads the preceding
            // conversation there. Replayed replies cannot clear newer arrivals.
            let _ = self.archive.mark_read_to(&chat, &message.id);
        }
        let mut stored = self
            .archive
            .message(&chat, &message.id)
            .ok()
            .flatten()
            .unwrap_or(message);
        self.polish(&mut stored);
        // Notify only for live incoming messages, not history replay.
        let incoming = (unread && !self.syncing).then(|| stored.clone());
        self.emit(Event::Messages {
            chat: chat.clone(),
            messages: vec![stored],
            older: false,
            complete: false,
        });
        // The queue is a snapshot of the chat list. A chat outside it that has
        // just become active has to be able to join, or the ten most recently
        // active chats stay the ones that were active when it was read.
        if !self.prefetch.holds(&chat) {
            self.prefetch.touch();
        }
        self.emit_chat(&chat);
        if let Some(message) = incoming {
            self.emit(Event::Incoming {
                chat,
                message: Box::new(message),
            });
        }
    }

    /// Parses a protocol quote, preserving its source chat separately from the containing conversation.
    pub(super) fn quoted_of(&self, base: &wa::Message) -> Option<Quoted> {
        let context = context_of(base)?;
        let id = context.stanza_id.clone().filter(|id| !id.is_empty())?;
        let sender = context
            .participant
            .as_deref()
            .map(|participant| self.canonical_str(participant))
            .unwrap_or_default();
        let (summary, labelled, listed) = context
            .quoted_message
            .as_option()
            .map(|quoted| {
                let base = quoted.get_base_message();
                let content = classify(quoted);
                (
                    content.as_ref().map(Content::summary).unwrap_or_default(),
                    content.as_ref().map(Content::labelled),
                    self.mentions_of(&recorded_mention_ids(base)),
                )
            })
            .unwrap_or_default();
        let summary = self.pn_tokens(&summary);
        let mentions = self.quote_mentions(&summary, listed);
        Some(Quoted {
            labelled,
            chat: context
                .remote_jid
                .as_deref()
                .map(|chat| self.canonical_str(chat)),
            sender_name: self.name_for(&sender),
            id,
            sender,
            summary,
            mentions,
        })
    }

    /// Matches a quote's mentions to its summary, whose privacy-id tokens
    /// `pn_tokens` turned into phone numbers: a mention listed under its
    /// privacy id would otherwise no longer find its token, and the quote
    /// would show the bare number. Without metadata (WhatsApp often strips
    /// the quoted message's context), mentions come from the `@user` tokens.
    pub(super) fn quote_mentions(&self, summary: &str, listed: Vec<MentionRef>) -> Vec<MentionRef> {
        if listed.is_empty() {
            return self.mention_tokens(summary);
        }
        listed
            .into_iter()
            .map(|mention| MentionRef {
                user: self
                    .lid_to_pn
                    .get(&mention.user)
                    .cloned()
                    .unwrap_or(mention.user),
                id: self.canonical_str(&mention.id),
            })
            .collect()
    }

    /// Replaces known privacy ids in `@user` tokens with phone-number ids.
    pub(super) fn pn_tokens(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('@') {
            out.push_str(&rest[..at]);
            out.push('@');
            let after = &rest[at + 1..];
            let digits = after
                .char_indices()
                .find(|(_, c)| !c.is_ascii_digit())
                .map_or(after.len(), |(index, _)| index);
            match self.lid_to_pn.get(&after[..digits]) {
                Some(pn) if digits > 0 => {
                    out.push_str(pn);
                    rest = &after[digits..];
                }
                _ => rest = after,
            }
        }
        out.push_str(rest);
        out
    }

    /// Infers canonical mention ids from `@user` tokens.
    pub(super) fn mention_tokens(&self, text: &str) -> Vec<MentionRef> {
        let mut found = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find('@') {
            let after = &rest[at + 1..];
            let digits = after
                .char_indices()
                .find(|(_, c)| !c.is_ascii_digit())
                .map_or(after.len(), |(index, _)| index);
            let user = &after[..digits];
            if digits >= 5 {
                let id = match self.lid_to_pn.get(user) {
                    Some(pn) => format!("{pn}@s.whatsapp.net"),
                    None => format!("{user}@s.whatsapp.net"),
                };
                let id = self.canonical_str(&id);
                if !found.iter().any(|known: &MentionRef| known.user == user) {
                    found.push(MentionRef {
                        user: user.to_owned(),
                        id,
                    });
                }
            }
            rest = after;
        }
        found
    }

    // --- history ---------------------------------------------------------

}
