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
    pub(super) fn may_edit_group(&mut self, chat: &str) -> bool {
        let allowed = self
            .archive
            .chat(chat)
            .ok()
            .flatten()
            .is_some_and(|row| row.can_edit_info());
        if !allowed {
            self.emit(Event::Error(GROUP_EDIT_REFUSED.to_owned()));
        }
        allowed
    }

    /// Renames a group on WhatsApp. An empty or unchanged name does nothing.
    ///
    /// The name changes here only once WhatsApp accepts it
    /// (`group_edited`), not optimistically: it shows in the chat list,
    /// notifications and the header, and a refused rename (a locked group, a
    /// revoked admin) would otherwise flash the new name everywhere and then
    /// take it back. The answer comes quickly, and the dialog says it is saving
    /// meanwhile.
    pub(super) fn set_group_name(&mut self, chat: ChatId, name: String) {
        let name = name.trim().to_owned();
        let Ok(Some(row)) = self.archive.chat(&chat) else {
            return;
        };
        if name.is_empty() || name == row.name {
            return;
        }
        if !self.may_edit_group(&chat) {
            return;
        }
        let Ok(subject) = whatsapp_rust::GroupSubject::new(name.clone()) else {
            self.emit(Event::Error(format!(
                "A group name can have at most {} characters.",
                crate::model::GROUP_NAME_LIMIT
            )));
            return;
        };
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            self.emit(Event::Error(
                "Connect to WhatsApp to change the group's name.".to_owned(),
            ));
            return;
        };
        self.emit(Event::GroupSaving {
            chat: chat.clone(),
            saving: true,
        });
        let session = self.account_session;
        let commands = self.commands.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            let result = client
                .groups()
                .set_subject(jid, subject)
                .await
                .map_err(|error| error.to_string());
            let _ = commands.send(Command::GroupEdited {
                chat,
                edit: GroupEdit::Name(name),
                session,
                result,
            });
            waker.wake();
        });
    }

    /// Changes the group's description, or removes it when `description` is
    /// empty, once WhatsApp accepts.
    pub(super) fn set_group_description(&mut self, chat: ChatId, description: String) {
        let description = description.trim().to_owned();
        let Ok(Some(row)) = self.archive.chat(&chat) else {
            return;
        };
        if description == row.group_description.as_deref().unwrap_or_default().trim() {
            return;
        }
        if !self.may_edit_group(&chat) {
            return;
        }
        let text = if description.is_empty() {
            None
        } else if let Ok(text) = whatsapp_rust::GroupDescription::new(description.clone()) {
            Some(text)
        } else {
            self.emit(Event::Error(format!(
                "A group description can have at most {} characters.",
                crate::model::GROUP_DESCRIPTION_LIMIT
            )));
            return;
        };
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            self.emit(Event::Error(
                "Connect to WhatsApp to change the group's description.".to_owned(),
            ));
            return;
        };
        self.emit(Event::GroupSaving {
            chat: chat.clone(),
            saving: true,
        });
        let session = self.account_session;
        let commands = self.commands.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            let result = client
                .groups()
                .set_description(jid, text, whatsapp_rust::PreviousDescription::Resolve)
                .await
                .map_err(|error| error.to_string());
            let _ = commands.send(Command::GroupEdited {
                chat,
                edit: GroupEdit::Description(description),
                session,
                result,
            });
            waker.wake();
        });
    }

    /// Sets the group's photo to a prepared JPEG, or removes it.
    pub(super) fn set_group_picture(&mut self, chat: ChatId, jpeg: Option<Vec<u8>>) {
        if !self.may_edit_group(&chat) {
            return;
        }
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            self.emit(Event::Error(
                "Connect to WhatsApp to change the group's photo.".to_owned(),
            ));
            return;
        };
        self.emit(Event::GroupSaving {
            chat: chat.clone(),
            saving: true,
        });
        match &jpeg {
            Some(jpeg) => self.group_pictures_sent.insert(chat.clone(), jpeg.clone()),
            None => self.group_pictures_sent.remove(&chat),
        };
        let session = self.account_session;
        let commands = self.commands.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            let removed = jpeg.is_none();
            let result = match jpeg {
                Some(jpeg) => client.groups().set_profile_picture(jid, jpeg).await,
                None => client.groups().remove_profile_picture(jid).await,
            }
            .map(|_| ())
            .map_err(|error| error.to_string());
            let _ = commands.send(Command::GroupEdited {
                chat,
                edit: GroupEdit::Picture { removed },
                session,
                result,
            });
            waker.wake();
        });
    }

    /// Applies WhatsApp's answer to a group name, photo or timer change.
    pub(super) fn group_edited(&mut self, chat: ChatId, edit: GroupEdit, result: Result<(), String>) {
        // A timer has its own saving state, so a rename in flight and a timer
        // change no longer clear each other.
        match &edit {
            GroupEdit::Timer(_) => self.timer_saving(&chat, false),
            GroupEdit::Name(_) | GroupEdit::Description(_) | GroupEdit::Picture { .. } => self
                .emit(Event::GroupSaving {
                    chat: chat.clone(),
                    saving: false,
                }),
        }
        let sent_picture = match edit {
            GroupEdit::Picture { .. } => self.group_pictures_sent.remove(&chat),
            GroupEdit::Name(_) | GroupEdit::Description(_) | GroupEdit::Timer(_) => None,
        };
        match (result, edit) {
            (Ok(()), GroupEdit::Name(name)) => {
                // Metadata asked for before now may still name the old subject.
                *self.subject_generation.entry(chat.clone()).or_default() += 1;
                let _ = self.archive.rename_chat(&chat, &name);
                self.emit_chat(&chat);
            }
            (Ok(()), GroupEdit::Description(description)) => {
                // Metadata asked for before now may still hold the old text.
                *self.description_generation.entry(chat.clone()).or_default() += 1;
                let _ = self.archive.set_group_description(&chat, &description);
                self.emit_chat(&chat);
            }
            (Ok(()), GroupEdit::Picture { removed: false }) if sent_picture.is_some() => {
                self.show_sent_picture(chat, sent_picture.unwrap_or_default());
            }
            (Ok(()), GroupEdit::Picture { removed }) => self.refresh_avatar(chat, removed),
            // A group's timer is applied from the server's own group
            // notification, which carries the change's timestamp and actor,
            // and files the notice. The accepted IQ only refreshes the
            // metadata, so a newer change is never overwritten and no notice
            // is invented here.
            (Ok(()), GroupEdit::Timer(_)) => self.request_group_info(&chat, true),
            (Err(error), edit) => {
                let refused = group_edit_refused(&error);
                log::warn!(
                    "could not change group info ({})",
                    if refused { "refused" } else { "failed" }
                );
                let timer = matches!(&edit, GroupEdit::Timer(_));
                self.emit(Event::Error(if refused {
                    // The refusal names what was being changed: a timer has
                    // nothing to do with the group's name and photo.
                    if timer {
                        "Only admins can change disappearing messages."
                    } else {
                        GROUP_EDIT_REFUSED
                    }
                    .to_owned()
                } else {
                    match edit {
                        GroupEdit::Name(_) => "Could not rename the group.",
                        GroupEdit::Description(_) => "Could not change the group's description.",
                        GroupEdit::Picture { removed: false } => {
                            "Could not change the group's photo."
                        }
                        GroupEdit::Picture { removed: true } => {
                            "Could not remove the group's photo."
                        }
                        GroupEdit::Timer(_) => "Could not change disappearing messages.",
                    }
                    .to_owned()
                }));
                if refused {
                    // Our rights changed without our knowing: learn them, so
                    // the dialog stops offering what WhatsApp refuses.
                    self.request_group_info(&chat, true);
                }
            }
        }
    }

    /// Tells the phone we are leaving, then keeps the local history.
    ///
    /// A group goes through the group API and a channel through the newsletter
    /// API. Leaving does not delete anything here: the chat stays with its
    /// messages, and only stops accepting new ones.
    pub(super) async fn leave_group(&mut self, chat: ChatId, archive: bool) {
        let channel = chat.ends_with("@newsletter");
        if !channel && ChatKind::from_id(&chat) != ChatKind::Group {
            return;
        }
        // Leaving is a phone action. Without a connection nothing is changed
        // here, so a later reconnect does not leave a chat that still counts
        // us as a member.
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            self.emit(Event::Error(if channel {
                "Could not leave the channel.".into()
            } else {
                "Could not leave the group.".into()
            }));
            self.emit_chat(&chat);
            return;
        };
        let result = if channel {
            client
                .newsletter()
                .leave(&jid)
                .await
                .map_err(|error| error.to_string())
        } else {
            client
                .groups()
                .leave(jid)
                .await
                .map_err(|error| error.to_string())
        };
        if let Err(error) = result {
            if channel {
                log::warn!("could not leave channel: {error}");
            } else {
                log::warn!("could not leave group: {error}");
            }
            self.emit(Event::Error(if channel {
                "Could not leave the channel.".into()
            } else {
                "Could not leave the group.".into()
            }));
            // The chat goes back to what the archive says, which rolls back
            // the optimistic mark the interface made when the menu was used.
            self.emit_chat(&chat);
            return;
        }
        self.finish_leave(&chat, archive);
    }

    /// Marks the chat as one we can no longer post in, once the phone agreed.
    pub(super) fn finish_leave(&mut self, chat: &str, archive: bool) {
        // Any metadata already in flight belongs to the state before this.
        *self.leave_generation.entry(chat.to_owned()).or_default() += 1;
        let Ok(Some(row)) = self.archive.chat(chat) else {
            return;
        };
        let participants: Vec<_> = row
            .participants
            .into_iter()
            .filter(|id| !self.is_me(id))
            .collect();
        let _ = self.archive.set_group_info(chat, None, &participants, true);
        // A mark of its own, so a later metadata refresh cannot make the chat
        // writable again or bring Leave back.
        let _ = self.archive.set_left(chat, true);
        if archive {
            self.archive_on_phone(chat, true);
        }
        self.emit_chat(chat);
    }

    /// Save the same audience the protocol library uses to encrypt the send.
    pub(super) fn save_group_recipients(&self, chat: &str, id: &str, recipients: &[String]) -> bool {
        let recipients: Vec<_> = recipients
            .iter()
            .map(|id| self.canonical_str(id))
            .filter(|id| !self.is_me(id))
            .collect();
        match self
            .archive
            .snapshot_group_recipients(chat, id, &recipients)
        {
            Ok(()) => true,
            Err(error) => {
                log::warn!("could not save the group message audience: {error}");
                false
            }
        }
    }

    /// Resolves the message a send replies to. A reply whose original cannot
    /// be quoted is refused rather than sent as an unrelated message: the
    /// quote needs the original's archived row and its raw protobuf. A
    /// view-once message has none, so its quote is built from the row.
    pub(super) fn quote_target(
        &self,
        chat: &str,
        target: Option<&crate::model::ReplyTarget>,
    ) -> Result<Option<(wa::ContextInfo, Quoted)>, Refusal> {
        let Some(target) = target else {
            return Ok(None);
        };
        let id = target.id.as_str();
        let source = target.source_chat(chat);
        let unavailable = Refusal::QuoteUnavailable;
        if id.is_empty() {
            return Err(unavailable);
        }
        let row = self
            .archive
            .message(source, id)
            .map_err(|_| unavailable)?
            .ok_or(unavailable)?;
        if matches!(row.content, Content::Revoked) {
            return Err(unavailable);
        }
        let raw = self.archive.raw(source, id).map_err(|_| unavailable)?;
        let original = match (raw, &row.content) {
            (Some(raw), _) => wa::Message::decode_from_slice(&raw).map_err(|_| unavailable)?,
            (
                None,
                Content::PhoneOnly {
                    view_once: true,
                    once,
                    ..
                },
            ) => quoted_view_once(*once),
            (None, _) => return Err(unavailable),
        };
        let jid = Self::jid_of(chat).ok_or(unavailable)?;
        let source_jid = Self::jid_of(source).ok_or(unavailable)?;
        let sender = Self::jid_of(&row.sender).ok_or(unavailable)?;
        if source != chat
            && (row.private_reply_recipient().is_none()
                || self.canonical_str(&row.sender) != self.canonical_str(chat))
        {
            return Err(unavailable);
        }
        let mut context = whatsapp_rust::wacore::proto_helpers::build_quote_context_with_info(
            row.id.clone(),
            &sender,
            &source_jid,
            &jid,
            &original,
        );
        // The quoted copy can still carry the everyone bit. Clear it so a
        // reply does not notify the group again. The quote row keeps the
        // mention for display from the archived message.
        silence_everyone(&mut context);
        let shown = Quoted {
            labelled: Some(row.content.labelled()),
            chat: (source != chat).then(|| source.to_owned()),
            mentions: row.mentions.clone(),
            id: row.id,
            sender_name: if row.from_me {
                Some("You".to_owned())
            } else {
                row.sender_name
                    .clone()
                    .or_else(|| self.name_for(&row.sender))
            },
            sender: row.sender,
            summary: row.content.summary(),
        };
        Ok(Some((context, shown)))
    }

    /// The client, only while its connection is up. The handle outlives a
    /// dropped connection (it stays through every reconnect), so a send that
    /// only checked for it went out on a closed socket and failed with
    /// "client is not connected" instead of going back to the composer.
    pub(super) fn connected_client(&self) -> Option<Arc<Client>> {
        self.client
            .clone()
            .filter(|client| client.is_socket_connected())
    }

    /// Resolves an explicit quote source rather than assuming it belongs to the destination chat.
    #[cfg(test)]
    pub(super) fn quote(
        &self,
        chat: &str,
        id: Option<&str>,
    ) -> Result<Option<(wa::ContextInfo, Quoted)>, Refusal> {
        self.quote_target(chat, id.map(crate::model::ReplyTarget::from).as_ref())
    }

    /// Hands a send that cannot go out back to the app.
    pub(super) fn refuse(
        &self,
        chat: ChatId,
        quoting: Option<crate::model::ReplyTarget>,
        unsent: Unsent,
        reason: Refusal,
    ) {
        self.emit(Event::SendRefused {
            chat,
            quoting,
            unsent,
            reason,
        });
    }

    /// Dispatches composed text with its explicit quote target and restores it on refusal.
    pub(super) fn send_text(
        &mut self,
        chat: ChatId,
        text: String,
        quoting: Option<crate::model::ReplyTarget>,
        mentions: Vec<String>,
        preview: Option<crate::model::ComposedPreview>,
    ) {
        let (context, shown) = match self.quote_target(&chat, quoting.as_ref()) {
            Ok(Some((context, shown))) => (Some(context), Some(shown)),
            Ok(None) => (None, None),
            Err(reason) => {
                self.refuse(chat, quoting, Unsent::Text(text), reason);
                return;
            }
        };
        let (Some(client), Some(jid)) = (self.connected_client(), Self::jid_of(&chat)) else {
            self.refuse(chat, quoting, Unsent::Text(text), Refusal::Offline);
            return;
        };
        let mut mentions = mentions;
        if self.wants_mention_all(&chat, &text) {
            crate::mentions::push_everyone_id(&mut mentions);
        }
        let (mut message, content, thumbnail) =
            self.compose_text(text, context, &mentions, preview);
        let expiration = self.apply_ephemeral(&chat, &mut message);
        let mentions = self.mentions_of(&mentions);
        let id = client.generate_message_id().into_string();
        let row = Message {
            id: id.clone(),
            chat: chat.clone(),
            sender: self.me(),
            sender_name: None,
            from_me: true,
            timestamp: crate::util::now(),
            content,
            status: Delivery::Pending,
            delivered_at: None,
            read_at: None,
            quoted: shown,
            reactions: Vec::new(),
            history_order: None,
            edited: false,
            mentions,
            forwarded: false,
            thumbnail,
        };
        self.store_message(row, Some(message.encode_to_vec()), None);
        let extra = self.outgoing_options_for(&chat);
        tokio::spawn(send_outgoing(
            client,
            self.commands.clone(),
            chat,
            jid,
            id,
            message,
            expiration,
            None,
            extra,
        ));
    }

    /// Builds the outgoing body, its stored content and thumbnail. A preview
    /// goes along only when the phone setting allows it and it describes the
    /// first link of the text, so an edited text never carries a stale card.
    pub(super) fn compose_text(
        &self,
        text: String,
        context: Option<wa::ContextInfo>,
        mentions: &[String],
        preview: Option<crate::model::ComposedPreview>,
    ) -> (wa::Message, Content, Option<Vec<u8>>) {
        let mut message = outgoing_text(text.clone(), context, mentions);
        let matched = preview
            .filter(|_| !self.link_previews_disabled)
            .and_then(|preview| {
                let link = crate::safety::first_link(&text)?;
                (crate::safety::preview_url(&link).as_deref()
                    == crate::safety::preview_url(&preview.preview.url).as_deref())
                .then_some((link, preview))
            });
        let Some((link, preview)) = matched else {
            return (message, Content::text(text), None);
        };
        attach_preview(&mut message, &link, &preview);
        let crate::model::ComposedPreview { preview, thumbnail } = preview;
        (
            message,
            Content::Text {
                text,
                preview: Some(preview),
            },
            thumbnail,
        )
    }

    /// Reads the page behind a link for the composer, replacing a fetch still
    /// running. Nothing is fetched while the phone has previews disabled.
    pub(super) fn fetch_link_preview(&mut self, url: String) {
        if let Some(previous) = self.preview_fetch.take() {
            previous.abort();
        }
        if self.link_previews_disabled {
            self.emit(Event::LinkPreview { url, preview: None });
            return;
        }
        let events = self.events.clone();
        let waker = self.waker.clone();
        self.preview_fetch = Some(tokio::spawn(async move {
            let preview = link_preview::fetch(url.clone()).await;
            let _ = events.send(Event::LinkPreview { url, preview });
            waker.wake();
        }));
    }

    /// Sends a spot as a location, keeping the row locally the way a phone
    /// does, so the bubble shows before the phone acknowledges it.
    pub(super) fn send_location(
        &mut self,
        chat: ChatId,
        latitude: f64,
        longitude: f64,
        quoting: Option<crate::model::ReplyTarget>,
    ) {
        let unsent = || Unsent::Location {
            latitude,
            longitude,
        };
        let (context, shown) = match self.quote_target(&chat, quoting.as_ref()) {
            Ok(Some((context, shown))) => (Some(context), Some(shown)),
            Ok(None) => (None, None),
            Err(reason) => {
                self.refuse(chat, quoting, unsent(), reason);
                return;
            }
        };
        let (Some(client), Some(jid)) = (self.connected_client(), Self::jid_of(&chat)) else {
            self.refuse(chat, quoting, unsent(), Refusal::Offline);
            return;
        };
        let mut message = outgoing_location(latitude, longitude, context);
        let expiration = self.apply_ephemeral(&chat, &mut message);
        let id = client.generate_message_id().into_string();
        let row = Message {
            id: id.clone(),
            chat: chat.clone(),
            sender: self.me(),
            sender_name: None,
            from_me: true,
            timestamp: crate::util::now(),
            content: Content::Location {
                latitude,
                longitude,
                name: None,
                address: None,
            },
            status: Delivery::Pending,
            delivered_at: None,
            read_at: None,
            quoted: shown,
            reactions: Vec::new(),
            history_order: None,
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        };
        self.store_message(row, Some(message.encode_to_vec()), None);
        let extra = self.outgoing_options_for(&chat);
        tokio::spawn(send_outgoing(
            client,
            self.commands.clone(),
            chat,
            jid,
            id,
            message,
            expiration,
            None,
            extra,
        ));
    }

    /// How many chats these archived messages may go to at once. The
    /// forwarding score lives in the raw protobuf, so messages archived before
    /// the limit existed are judged the same way.
    pub(super) fn forward_limit(&self, from_chat: &str, messages: &[String]) -> usize {
        crate::model::forward_limit(messages.iter().any(|id| {
            self.archive
                .raw(from_chat, id)
                .ok()
                .flatten()
                .and_then(|raw| wa::Message::decode_from_slice(&raw).ok())
                .is_some_and(|message| frequently_forwarded(message.get_base_message()))
        }))
    }

    /// Forwards a batch to each recipient in turn, or refuses all of it when
    /// it names more chats than WhatsApp allows for these messages.
    pub(super) fn forward_to_chats(
        &mut self,
        from_chat: ChatId,
        messages: Vec<String>,
        to_chats: Vec<ChatId>,
    ) {
        let limit = self.forward_limit(&from_chat, &messages);
        if to_chats.len() > limit {
            self.emit(Event::Error(if limit == 1 {
                "Messages forwarded many times can be forwarded to only one chat".to_owned()
            } else {
                format!("Messages can be forwarded to up to {limit} chats at once")
            }));
            return;
        }
        for to_chat in to_chats {
            self.forward_messages(from_chat.clone(), messages.clone(), to_chat);
        }
    }

    /// Prepares archived copies and queues each destination behind active sends.
    pub(super) fn forward_messages(&mut self, from_chat: ChatId, messages: Vec<String>, to_chat: ChatId) {
        let Some(client) = self.connected_client() else {
            self.emit(Event::Error("Not connected to WhatsApp".to_owned()));
            return;
        };
        let Some(jid) = Self::jid_of(&to_chat) else {
            self.emit(Event::Error("Not connected to WhatsApp".to_owned()));
            return;
        };
        let jobs: Vec<_> = messages
            .iter()
            .filter_map(|message| {
                self.forward_job(&from_chat, message, &to_chat)
                    .map(|(id, message, expiration)| {
                        (id, (to_chat.clone(), jid.clone(), message, expiration))
                    })
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        let first = match self.forward_queue.as_mut() {
            Some(queue) => queue.push(jobs),
            None => {
                let mut queue = ForwardQueue::new();
                let first = queue.push(jobs);
                self.forward_queue = Some(queue);
                first
            }
        };
        let Some((id, (to_chat, jid, message, expiration))) = first else {
            // A batch is already going: these follow it, in order.
            return;
        };
        let extra = self.outgoing_options_for(&to_chat);
        tokio::spawn(send_outgoing(
            client,
            self.commands.clone(),
            to_chat,
            jid,
            id,
            message,
            expiration,
            None,
            extra,
        ));
    }

    /// Starts the next queued forward once `id` reports its first tick, or its
    /// failure. An ack that is not the running job's is ignored.
    pub(super) fn advance_serial_forward(&mut self, id: &str) {
        let Some((id, job)) = self.next_writable_forward(id) else {
            return;
        };
        let Some(client) = self.client.clone() else {
            // The link went away; the rest of the batch cannot be sent.
            let mut failed = vec![(job.0, id)];
            failed.extend(self.take_queued_forwards());
            self.fail_forwards(failed);
            return;
        };
        let (to_chat, jid, message, expiration) = job;
        let extra = self.outgoing_options_for(&to_chat);
        tokio::spawn(send_outgoing(
            client,
            self.commands.clone(),
            to_chat,
            jid,
            id,
            message,
            expiration,
            None,
            extra,
        ));
    }

    /// Rechecks the current privacy and chat state at the worker's send boundary.
    pub(super) fn destination_writable(&self, chat: &str) -> bool {
        self.privacy_ready
            && !self.blocklist.contains(&self.canonical_str(chat))
            && match self.archive.chat(chat) {
                Ok(Some(chat)) => chat.can_send(),
                Ok(None) => ChatKind::from_id(chat) != ChatKind::Broadcast,
                Err(_) => false,
            }
    }

    /// A locked chat accepts messages written in it, but never a forward:
    /// the picker does not list it, so one aimed there was locked meanwhile.
    pub(super) fn forward_writable(&self, chat: &str) -> bool {
        self.destination_writable(chat)
            && !matches!(self.archive.chat(chat), Ok(Some(chat)) if chat.locked)
    }

    /// Skips destinations that became unwritable while waiting, marking their
    /// pending rows failed and continuing with the next authorized destination.
    pub(super) fn next_writable_forward(&mut self, completed: &str) -> Option<(String, ForwardJob)> {
        let mut completed = completed.to_owned();
        let mut reported_read_only = false;
        loop {
            let next = self.forward_queue.as_mut()?.ack(&completed);
            let (id, job) = match next {
                ForwardStep::Ignore => return None,
                ForwardStep::Next { id, payload } => (id, payload),
                ForwardStep::Finished => {
                    self.forward_queue = None;
                    return None;
                }
            };
            if self.forward_writable(&job.0) {
                return Some((id, job));
            }
            // Never sent, so never acked.
            self.awaiting_ack.remove(&id);
            let _ = self
                .archive
                .set_status(&job.0, &id, Delivery::Failed, crate::util::now());
            self.emit_message(&job.0, &id);
            self.emit_chat(&job.0);
            if !reported_read_only {
                self.emit(Event::Error(
                    "This conversation is read-only in WhatsappBro".to_owned(),
                ));
                reported_read_only = true;
            }
            completed = id;
        }
    }

    /// Drops a batch whose session ended. Its queued messages are already in
    /// the archive as pending, and nothing resends pending messages, so they
    /// are marked failed rather than left waiting forever. The running send
    /// still reports for itself.
    pub(super) fn abandon_forwards(&mut self) {
        let queued = self.take_queued_forwards();
        self.fail_forwards(queued);
    }

    /// Empties the forward queue, returning the chat and id of each job that
    /// had not started.
    pub(super) fn take_queued_forwards(&mut self) -> Vec<(ChatId, String)> {
        self.forward_queue
            .take()
            .map(|queue| {
                queue
                    .remaining
                    .into_iter()
                    .map(|(id, (chat, ..))| (chat, id))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn fail_forwards(&mut self, messages: Vec<(ChatId, String)>) {
        if messages.is_empty() {
            return;
        }
        let at = crate::util::now();
        let mut chats = HashSet::new();
        for (chat, id) in &messages {
            let _ = self.archive.set_status(chat, id, Delivery::Failed, at);
            self.emit_message(chat, id);
            chats.insert(chat.clone());
        }
        for chat in &chats {
            self.emit_chat(chat);
        }
        self.emit(Event::Error(
            "Not connected to WhatsApp: the rest of the forwarded messages were not sent"
                .to_owned(),
        ));
    }

    /// Prepares one forwarded message: its stored row and the outgoing
    /// protobuf. `None` when it cannot be forwarded, reported to the user.
    pub(super) fn forward_job(
        &mut self,
        from_chat: &ChatId,
        message_id: &str,
        to_chat: &ChatId,
    ) -> Option<(String, wa::Message, Option<u32>)> {
        let Ok(Some(source)) = self.archive.message(from_chat, message_id) else {
            self.emit(Event::Error(
                "This message is not stored on this computer".to_owned(),
            ));
            return None;
        };
        if matches!(
            source.content,
            Content::Revoked
                | Content::Unsupported { .. }
                | Content::PhoneOnly { .. }
                | Content::Poll { .. }
                | Content::Interactive { .. }
                | Content::DisappearingTimer { .. }
        ) {
            self.emit(Event::Error("This message cannot be forwarded".to_owned()));
            return None;
        }
        let Ok(Some(raw)) = self.archive.raw(from_chat, message_id) else {
            self.emit(Event::Error(
                "The original message data is not available to forward".to_owned(),
            ));
            return None;
        };
        let Ok(original) = wa::Message::decode_from_slice(&raw) else {
            self.emit(Event::Error(
                "The original message data could not be read".to_owned(),
            ));
            return None;
        };
        // whatsapp-rust owns the forwarding rules: unwrap transient wrappers,
        // strip quote chains and secrets, and retain reusable media metadata.
        // Our own words are not marked forwarded, as on the phone, unless
        // they were a forward to begin with.
        let own = source.from_me && !original.get_base_message().is_forwarded();
        let (mut message, expiration) =
            outgoing_forward(&original, self.ephemeral_expiration(to_chat), own);
        // The forward goes without the people it mentions, so nobody is
        // tagged again; their tokens become names, in it and in our copy, or
        // both would show a bare number or privacy id (#1048).
        let names = self.forward_mention_names(original.get_base_message());
        spell_out_body(&mut message, &names);
        let mut source = source;
        spell_out_content(&mut source.content, &names);
        let client = self.client.clone()?;
        let id = client.generate_message_id().into_string();
        let mentions = self.mentions_of(&recorded_mention_ids(&message));
        let thumbnail = thumbnail_of(&message).or_else(|| source.thumbnail.clone());
        let mut row = forwarded_row(
            source,
            to_chat.clone(),
            self.me(),
            id.clone(),
            crate::util::now(),
            mentions,
            thumbnail,
        );
        row.forwarded = !own;
        self.store_message(row, Some(message.encode_to_vec()), None);
        Some((id, message, expiration))
    }

    pub(super) fn mark_read(&mut self, chat: ChatId, receipts: bool) {
        let Ok(Some(row)) = self.archive.chat(&chat) else {
            return;
        };
        // Collect before advancing the archive's read position.
        let ids = if receipts {
            self.archive
                .unread_incoming(&chat, row.unread)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let _ = self.archive.mark_read(&chat);
        self.emit_chat(&chat);
        // A chat marked unread with nothing pending still tells the phone it
        // was read, which is what takes the phone's mark off.
        if row.unread == 0 && !row.marked_unread {
            return;
        }
        let _ = self.archive.queue_read_sync(&chat);
        self.pump_read_sync();
        self.send_read_receipts(chat, ids);
    }

    pub(super) fn pump_read_sync(&mut self) {
        if !matches!(self.status, LinkStatus::Connected) || !self.read_sync.ready(Instant::now()) {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        for (chat, through) in self.archive.pending_reads().unwrap_or_default() {
            let Some(jid) = Self::jid_of(&chat) else {
                continue;
            };
            if !self.read_sync.start(&chat, through, Instant::now()) {
                break;
            }
            let client = client.clone();
            let commands = self.commands.clone();
            tokio::spawn(async move {
                // This update is private to our devices, even with blue ticks
                // disabled. Keep the original position when retrying offline
                // reads, not the latest message received since the local read.
                let range = whatsapp_rust::message_range(through, None, Vec::new());
                let result = client
                    .chat_actions()
                    .mark_chat_as_read(&jid, true, Some(range))
                    .await;
                if let Err(error) = &result {
                    log::debug!("chat read state not synced: {error}");
                }
                let _ = commands.send(Command::ReadSyncFinished {
                    chat,
                    through,
                    success: result.is_ok(),
                });
            });
            // Every read-state write uses regular_low. A queue of spawned tasks
            // would each retry the same broken collection before we can back off.
            return;
        }
        // Reads go first: a chat read here and then marked unread again ends
        // unread on the phone too.
        for (chat, marked_at, through) in self.archive.pending_unreads().unwrap_or_default() {
            let Some(jid) = Self::jid_of(&chat) else {
                continue;
            };
            if !self
                .read_sync
                .start_unread(&chat, marked_at, Instant::now())
            {
                break;
            }
            let client = client.clone();
            let commands = self.commands.clone();
            tokio::spawn(async move {
                let range = whatsapp_rust::message_range(through, None, Vec::new());
                let result = client
                    .chat_actions()
                    .mark_chat_as_read(&jid, false, Some(range))
                    .await;
                if let Err(error) = &result {
                    log::debug!("chat unread mark not synced: {error}");
                }
                let _ = commands.send(Command::UnreadSyncFinished {
                    chat,
                    marked_at,
                    success: result.is_ok(),
                });
            });
            break;
        }
    }

    pub(super) fn send_read_receipts(&self, chat: ChatId, ids: Vec<(String, String)>) {
        if ids.is_empty() {
            return;
        }
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            return;
        };
        let ids = ids
            .into_iter()
            .map(|(id, sender)| {
                let list = self.archive.broadcast_list(&chat, &id).ok().flatten();
                (id, sender, list)
            })
            .collect();
        let batches = read_receipt_batches(jid.is_group(), ids);
        let commands = self.commands.clone();
        tokio::spawn(async move {
            if !receipts_allowed(&client, &jid, &commands).await {
                return;
            }
            for ((list, sender), ids) in batches {
                let to = match list {
                    Some(list) => match list.parse::<Jid>() {
                        Ok(list) => list,
                        Err(_) => continue,
                    },
                    None => jid.clone(),
                };
                let sender = sender.and_then(|sender| sender.parse::<Jid>().ok());
                let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
                if let Err(error) = client.mark_as_read(&to, sender.as_ref(), &ids).await {
                    log::debug!("read receipt not sent: {error}");
                }
            }
        });
    }

    /// Refreshes stored quote ids and names with current mappings.
    pub(super) fn polish(&self, message: &mut Message) {
        self.polish_poll(message);
        if let Some(quoted) = message.quoted.as_mut() {
            if let Some(chat) = quoted.chat.as_mut() {
                *chat = self.canonical_str(chat);
            }
            let sender = self.canonical_str(&quoted.sender);
            // A currently known name replaces a stale label even when the
            // canonical id did not change; an unresolvable one keeps what
            // the archive already has.
            if let Some(name) = self.name_for(&sender) {
                quoted.sender_name = Some(name);
            }
            quoted.sender = sender;
            quoted.summary = self.pn_tokens(&quoted.summary);
            quoted.mentions =
                self.quote_mentions(&quoted.summary, std::mem::take(&mut quoted.mentions));
        }
        for mention in &mut message.mentions {
            mention.id = self.canonical_str(&mention.id);
        }
    }

    pub(super) fn load_chat(&mut self, chat: ChatId, before: Option<super::super::PageKey>) {
        self.send_page(&chat, before.clone());
        if before.is_none()
            && let Ok(ids) = self.archive.starred_ids(&chat)
        {
            self.emit(Event::Stars {
                chat: chat.clone(),
                ids: ids.into_iter().collect(),
            });
        }
        if before.is_none() {
            self.emit_pins(&chat);
        }
        if before.is_none() && ChatKind::from_id(&chat) == ChatKind::Group {
            // Force group metadata when opening a group.
            self.request_group_info(&chat, false);
        }
        if before.is_none()
            && ChatKind::from_id(&chat) == ChatKind::Direct
            && chat != self.me()
            && self.presence_subscribed.insert(chat.clone())
            && let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat))
        {
            tokio::spawn(async move {
                if let Err(error) = client.presence().subscribe(jid).await {
                    log::debug!("presence not subscribed: {error}");
                }
            });
        }
    }

    /// Answers the in-chat search with its matches.
    pub(super) fn search_chat_messages(
        &mut self,
        chat: ChatId,
        query: String,
        from: Option<i64>,
        until: Option<i64>,
    ) {
        match self.archive.search_chat_messages(
            &chat,
            &query,
            from,
            until,
            Self::CHAT_SEARCH_LIMIT + 1,
        ) {
            Ok(mut messages) => {
                // The extra row is not shown: it is how the pane learns the
                // archive held more, so it can say the list was cut.
                let truncated = messages.len() > Self::CHAT_SEARCH_LIMIT;
                messages.truncate(Self::CHAT_SEARCH_LIMIT);
                for message in &mut messages {
                    self.polish(message);
                }
                self.emit(Event::ChatHits {
                    chat,
                    query,
                    from,
                    until,
                    messages,
                    truncated,
                });
            }
            Err(error) => self.emit(Event::Error(format!("Could not search: {error}"))),
        }
    }

    /// Loads archived messages needed to scroll to a quote.
    pub(super) fn search_messages(&mut self, query: String) {
        match self.archive.search_messages(&query, 50) {
            Ok(mut messages) => {
                for message in &mut messages {
                    self.polish(message);
                }
                self.emit(Event::SearchHits { query, messages });
            }
            Err(error) => self.emit(Event::Error(format!("Could not search: {error}"))),
        }
    }

    /// Sends a page of the archive, the newest one or the one before `before`.
    pub(super) fn send_page(&mut self, chat: &ChatId, before: Option<super::super::PageKey>) {
        if self.withhold(WithheldPage::Page(chat.clone(), before.clone())) {
            return;
        }
        match self.archive.messages(
            chat,
            before.as_ref().map(|(time, id)| (*time, id.as_str())),
            PAGE + 1,
        ) {
            Ok(mut messages) => {
                let complete = messages.len() <= PAGE;
                if !complete {
                    messages.remove(0);
                }
                for message in &mut messages {
                    self.polish(message);
                }
                self.emit(Event::Messages {
                    chat: chat.clone(),
                    messages,
                    older: before.is_some(),
                    complete,
                });
            }
            Err(error) => self.emit(Event::Error(format!("Could not read the chat: {error}"))),
        }
    }

    /// Keeps a transcript read for later while private content is withheld.
    /// Its answer would be dropped, and the interface, having asked once,
    /// would wait for it forever: a chat opened then stayed empty until a new
    /// message arrived (#180).
    pub(super) fn withhold(&mut self, page: WithheldPage) -> bool {
        if self.privacy_ready {
            return false;
        }
        if !self.withheld_pages.contains(&page) {
            self.withheld_pages.push(page);
        }
        true
    }

    pub(super) fn load_until(&mut self, chat: ChatId, id: String, before: super::super::PageKey) {
        if self.withhold(WithheldPage::Until(
            chat.clone(),
            id.clone(),
            before.clone(),
        )) {
            return;
        }
        let Ok(Some(target)) = self.archive.message(&chat, &id) else {
            self.emit(Event::HistoryUnavailable {
                chat: chat.clone(),
                error: "This message is not stored on this computer".to_owned(),
            });
            return;
        };
        match self
            .archive
            .messages_range(&chat, target.timestamp, (before.0, &before.1), 2000)
        {
            Ok(mut messages) => {
                for message in &mut messages {
                    self.polish(message);
                }
                self.emit(Event::Messages {
                    chat,
                    messages,
                    older: true,
                    complete: false,
                });
            }
            // As for a message not stored: the chat stops waiting for older
            // history, and the replied-message jump (G) waiting on this
            // request hears why.
            Err(error) => self.emit(Event::HistoryUnavailable {
                chat,
                error: format!("Could not read the chat: {error}"),
            }),
        }
    }

    /// Sends an edited body without notifying everyone for an existing mention.
    /// The interface already shows the new text; the archive takes it only
    /// once WhatsApp accepts the edit, and a refusal puts the original back.
    pub(super) fn edit_text(&mut self, chat: ChatId, id: String, text: String, mentions: Vec<String>) {
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            self.emit(Event::Error("Not connected to WhatsApp".to_owned()));
            self.emit_message(&chat, &id);
            return;
        };
        let (message, content, mention_rows) =
            match self.prepare_text_edit(&chat, &id, text, mentions) {
                Ok(prepared) => prepared,
                Err(_) => {
                    self.emit(Event::Error("Could not prepare the message edit".into()));
                    self.emit_message(&chat, &id);
                    return;
                }
            };
        let generation = self.begin_edit(&chat, &id);
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let accepted = client
                .edit_message_raw(
                    jid,
                    id.clone(),
                    message,
                    whatsapp_rust::EditOptions::default(),
                )
                .await
                .map(|_| (content, mention_rows))
                .map_err(|error| format!("Could not send the edit: {error}"));
            let _ = commands.send(Command::EditSettled {
                chat,
                id,
                generation,
                accepted,
            });
        });
    }

    /// Numbers an edit about to be sent, the newest for its message.
    pub(super) fn begin_edit(&mut self, chat: &str, id: &str) -> u64 {
        self.edit_sequence += 1;
        self.edits
            .entry((chat.to_owned(), id.to_owned()))
            .or_default()
            .sent = self.edit_sequence;
        self.edit_sequence
    }

    /// Builds the outgoing edit, and the content and mentions the archive
    /// takes once WhatsApp accepts it. A repeated everyone mention is
    /// suppressed only in the outbound payload.
    pub(super) fn prepare_text_edit(
        &mut self,
        chat: &ChatId,
        id: &str,
        text: String,
        mut mentions: Vec<String>,
    ) -> crate::archive::Result<(wa::Message, Content, Vec<MentionRef>)> {
        let already_mentioned_everyone = self
            .archive
            .message(chat, id)?
            .is_some_and(|message| message.mentions.iter().any(crate::mentions::is_everyone));
        if self.wants_mention_all(chat, &text) {
            crate::mentions::push_everyone_id(&mut mentions);
        }
        let content = Content::text(text.clone());
        let mention_rows = self.mentions_of(&mentions);
        if already_mentioned_everyone {
            mentions.retain(|id| id != crate::mentions::ALL_ID);
        }
        let mut message = outgoing_text(text, None, &mentions);
        self.apply_ephemeral(chat, &mut message);
        Ok((message, content, mention_rows))
    }

    /// Applies an accepted edit unless a newer one was applied already or the
    /// phone changed the message since. A refusal of the newest edit puts the
    /// archived text, which is what WhatsApp has, back in the bubble.
    pub(super) fn edit_settled(
        &mut self,
        chat: ChatId,
        id: String,
        generation: u64,
        accepted: Result<(Content, Vec<MentionRef>), String>,
    ) {
        let edits = self.edits.get_mut(&(chat.clone(), id.clone()));
        match (accepted, edits) {
            (Ok((content, mentions)), Some(edits)) if generation > edits.applied => {
                edits.applied = generation;
                let old = self.archive.message(&chat, &id).ok().flatten();
                if let Ok(true) = self
                    .archive
                    .set_edited_content(&chat, &id, &content, &mentions)
                {
                    self.emit_message(&chat, &id);
                    self.emit_chat(&chat);
                    self.media_changed(&chat, old.as_ref().map(|old| &old.content), Some(&content));
                }
            }
            // Superseded, unlinked, or the phone edited or revoked it since.
            (Ok(_), _) => {}
            (Err(error), edits) => {
                // A newer edit still on its way settles the bubble itself.
                let newest = edits.is_some_and(|edits| edits.sent == generation);
                self.emit(Event::Error(error));
                if newest {
                    self.emit_message(&chat, &id);
                }
            }
        }
    }

    /// Sends the account deletion through whatsapp-rust before removing our copy.
    pub(super) fn delete_message_for_me(&mut self, chat: ChatId, id: String) {
        if self.message_removal_in_flight(&chat, &id) {
            return;
        }
        match self.archive.message_removed(&chat, &id) {
            Ok(true) => {
                self.delete_message_here(&chat, &id);
                return;
            }
            Ok(false) => {}
            Err(_) => {
                self.emit(Event::Error(
                    "Could not read the message's deletion state".into(),
                ));
                return;
            }
        }
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            self.emit(Event::Error(
                "Connect to WhatsApp to delete this message".to_owned(),
            ));
            return;
        };
        let message = match self.archive.message(&chat, &id) {
            Ok(Some(message)) => message,
            Ok(None) => {
                if self.archive.cancel_message_removal(&chat, &id).is_err() {
                    self.emit(Event::Error("Could not clear the pending deletion".into()));
                }
                return;
            }
            Err(_) => {
                self.emit(Event::Error(
                    "Could not read the message to delete".to_owned(),
                ));
                return;
            }
        };
        let participant = if jid.is_group() && !message.from_me {
            let Some(sender) = Self::jid_of(&message.sender) else {
                self.emit(Event::Error(
                    "Could not identify the message to delete".to_owned(),
                ));
                return;
            };
            Some(sender)
        } else {
            None
        };
        let Some(account) = self.me_pn.as_deref() else {
            self.emit(Event::Error(
                "Could not identify the account for this deletion".into(),
            ));
            return;
        };
        if self
            .archive
            .queue_message_removal(account, &chat, &id)
            .is_err()
        {
            self.emit(Event::Error("Could not save the pending deletion".into()));
            return;
        }
        let generation = self.privacy_generation;
        self.message_removals_in_flight
            .insert((chat.clone(), id.clone()));
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let target = whatsapp_rust::MessageId::new(&id).and_then(|message_id| {
                whatsapp_rust::MessageRef::new(
                    &jid,
                    message_id,
                    participant.as_ref(),
                    message.from_me,
                )
            });
            let outcome = match target {
                Ok(target) => message_removal_outcome(
                    client
                        .chat_actions()
                        .delete_message_for_me(&target, true, Some(message.timestamp))
                        .await,
                ),
                // Only an empty id or a group message without its author
                // fails here; it stays pending like an unconfirmed request.
                Err(_) => MessageRemovalOutcome::Uncertain,
            };
            let _ = commands.send(Command::MessageDeletedForMe {
                generation,
                chat,
                id,
                outcome,
            });
        });
    }

    /// Retries interrupted deletions after reconnect without relying on redelivery.
    pub(super) fn retry_message_removals(&mut self) {
        self.retry_confirmed_message_removals();
        let Some(account) = self.me_pn.as_deref() else {
            return;
        };
        match self.archive.pending_message_removals(account) {
            Ok(pending) => {
                for (chat, id) in pending {
                    self.delete_message_for_me(chat, id);
                }
            }
            Err(_) => self.emit(Event::Error("Could not recover pending deletions".into())),
        }
    }

    /// Replays accepted work locally even offline, without relying on redelivery.
    pub(super) fn retry_confirmed_message_removals(&mut self) {
        let Some(account) = self.me_pn.as_deref() else {
            return;
        };
        match self.archive.confirmed_message_removals(account) {
            Ok(pending) => {
                for (chat, id) in pending {
                    self.delete_message_here(&chat, &id);
                }
            }
            Err(_) => self.emit(Event::Error("Could not recover confirmed deletions".into())),
        }
    }

    /// Mapping can change while an attempt is running, but it is still one message.
    pub(super) fn message_removal_in_flight(&self, chat: &str, id: &str) -> bool {
        let canonical = self.canonical_str(chat);
        self.message_removals_in_flight
            .iter()
            .any(|(active, message)| message == id && self.canonical_str(active) == canonical)
    }

    /// Persists an accepted deletion and wakes the UI, including for unseen messages.
    pub(super) fn delete_message_here(&mut self, chat: &str, id: &str) -> RemovalHere {
        let canonical = self.canonical_str(chat);
        let mut aliases = vec![chat.to_owned(), canonical.clone()];
        if let Some(pn) = canonical.strip_suffix("@s.whatsapp.net") {
            aliases.extend(
                self.lid_to_pn
                    .iter()
                    .filter(|(_, mapped)| mapped.as_str() == pn)
                    .map(|(lid, _)| format!("{lid}@lid")),
            );
        }
        aliases.sort_unstable();
        aliases.dedup();
        let account = self.me_pn.clone().or_else(|| {
            self.client
                .as_ref()
                .and_then(|client| client.pn())
                .map(|jid| jid.to_non_ad_string())
        });
        let Some(account) = account else {
            self.emit(Event::Error(
                "Could not identify the account for the confirmed deletion".into(),
            ));
            return RemovalHere::Failed;
        };
        if self
            .archive
            .confirm_message_removal(&account, &aliases, id)
            .is_err()
        {
            self.emit(Event::Error(
                "Could not save the confirmed deletion for local recovery".into(),
            ));
            return RemovalHere::Failed;
        }
        // Whether the info panel listed it, and whether it was already deleted
        // for everyone, read before the row goes.
        let mut listed = false;
        let mut revoked = false;
        for alias in &aliases {
            if let Ok(Some(old)) = self.archive.message(alias, id) {
                listed |= old.content.listable();
                revoked |= matches!(old.content, Content::Revoked);
            }
        }
        match self.archive.delete_message_aliases(&aliases, id) {
            Ok(found) => {
                for chat in aliases {
                    self.emit(Event::MessageDeleted {
                        chat: chat.clone(),
                        id: id.to_owned(),
                    });
                    self.emit_chat(&chat);
                    if listed {
                        self.emit(Event::ChatSharedChanged(chat));
                    }
                }
                if found {
                    RemovalHere::Removed { revoked }
                } else {
                    RemovalHere::NotFound
                }
            }
            Err(_) => {
                self.emit(Event::Error(
                    "WhatsApp accepted the deletion, but WhatsappBro could not remove its copy. Local cleanup is saved for restart or reconnect".to_owned(),
                ));
                RemovalHere::Failed
            }
        }
    }

    pub(super) fn revoke(&mut self, chat: ChatId, id: String) {
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            self.emit(Event::Error("Not connected to WhatsApp".to_owned()));
            return;
        };
        let old = self.archive.message(&chat, &id).ok().flatten();
        if let Ok(true) = self
            .archive
            .set_content(&chat, &id, &Content::Revoked, false)
        {
            self.emit_message(&chat, &id);
            self.emit_chat(&chat);
            self.media_changed(&chat, old.as_ref().map(|old| &old.content), None);
        }
        let commands = self.commands.clone();
        tokio::spawn(async move {
            if let Err(error) = client.revoke_message_raw(jid, id, RevokeType::Sender).await {
                let _ = commands.send(Command::Sent {
                    chat,
                    id: String::new(),
                    error: Some(format!(
                        "Could not delete the message for everyone: {error}"
                    )),
                });
            }
        });
    }
}
