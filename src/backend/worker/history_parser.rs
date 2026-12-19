use super::*;

/// Converts supported protocol message content into local display types, retaining quoted source metadata.
pub(super) fn parse_conversation(conversation: wa::Conversation) -> ParsedChat {
    let mut diagnostics = HistoryDiagnostics {
        entries: conversation.messages.len(),
        ..Default::default()
    };
    let mut messages = Vec::new();
    let mut revoked = Vec::new();
    let mut poll_updates = Vec::new();
    let mut reactions = Vec::new();
    let mut clips = Vec::new();
    let mut pins = Vec::new();
    let mut newest = 0;
    for entry in &conversation.messages {
        let Some(info) = entry.message.as_option() else {
            diagnostics.missing_envelope += 1;
            continue;
        };
        let Some(key) = info.key.as_option() else {
            diagnostics.missing_key += 1;
            continue;
        };
        let Some(id) = key.id.clone().filter(|id| !id.is_empty()) else {
            diagnostics.missing_key += 1;
            continue;
        };
        let Some(original) = info.message.as_option() else {
            // A missed call the phone filed as a bare notice.
            if let Some(content) = info.message_stub_type.and_then(calls::missed_call_stub) {
                let from_me = key.from_me.unwrap_or(false);
                let timestamp = info.message_timestamp.unwrap_or(0) as i64;
                newest = newest.max(timestamp);
                messages.push(ParsedMessage {
                    id,
                    sender: key.participant.clone().or_else(|| key.remote_jid.clone()),
                    from_me,
                    push_name: None,
                    timestamp,
                    history_order: entry
                        .msg_order_id
                        .and_then(|order| i64::try_from(order).ok()),
                    edited: false,
                    content,
                    status: Delivery::None,
                    quoted: None,
                    reactions: Vec::new(),
                    mentions: Vec::new(),
                    forwarded: false,
                    thumbnail: None,
                    raw: Vec::new(),
                    poll_secret: None,
                    poll_votes: Vec::new(),
                    receipts: Vec::new(),
                    sealed_edit: None,
                });
                continue;
            }
            diagnostics.missing_body += 1;
            diagnostics.ciphertext_stubs += usize::from(
                info.message_stub_type == Some(wa::web_message_info::StubType::CIPHERTEXT),
            );
            diagnostics.futureproof_body += usize::from(info.futureproof_data.is_some());
            continue;
        };
        let from_me = key.from_me.unwrap_or(false);
        let timestamp = info.message_timestamp.unwrap_or(0) as i64;
        newest = newest.max(timestamp);
        let base = original.get_base_message();
        if let Some(protocol) = base.protocol_message.as_option()
            && protocol.r#type == Some(wa::message::protocol_message::Type::MESSAGE_EDIT)
        {
            diagnostics.edit_without_key += usize::from(
                protocol
                    .key
                    .as_option()
                    .and_then(|key| key.id.as_ref())
                    .is_none_or(String::is_empty),
            );
            diagnostics.edit_without_body += usize::from(protocol.edited_message.is_unset());
        }
        diagnostics.edited_wrappers += usize::from(original.edited_message.is_set());
        diagnostics.encrypted_edits += usize::from(
            base.secret_encrypted_message
                .as_option()
                .is_some_and(|envelope| {
                    envelope.secret_enc_type
                        == Some(wa::message::secret_encrypted_message::SecretEncType::MESSAGE_EDIT)
                }),
        );
        // In history MESSAGE_EDIT is a complete snapshot: the outer key is
        // the latest edit's key, while protocol.key names the original bubble.
        // Keep the history envelope's timestamp/order and use the target id.
        // WA Web does this in WAWebParseHistorySyncProtocolMessageEditProto.
        let snapshot = base.protocol_message.as_option().and_then(|protocol| {
            (protocol.r#type == Some(wa::message::protocol_message::Type::MESSAGE_EDIT))
                .then_some(protocol)
                .and_then(|protocol| {
                    let target = protocol
                        .key
                        .as_option()?
                        .id
                        .as_deref()
                        .filter(|id| !id.is_empty())?;
                    Some((target, protocol.edited_message.as_option()?))
                })
        });
        diagnostics.rekeyed_edit_snapshots +=
            usize::from(snapshot.is_some_and(|(target, _)| target != id));
        let (id, message) = snapshot.map_or((id, original), |(target, edited)| {
            (target.to_owned(), edited)
        });
        let is_bot_rich = message.get_base_message().rich_response_message.is_set();
        let edited = !is_bot_rich && (snapshot.is_some() || original.edited_message.is_set());
        diagnostics.edit_snapshots += usize::from(snapshot.is_some());
        let base = message.get_base_message();
        if let Some(protocol) = base.protocol_message.as_option() {
            if protocol.r#type == Some(wa::message::protocol_message::Type::MESSAGE_EDIT) {
                diagnostics.invalid_edits += 1;
            } else {
                diagnostics.other_protocol += 1;
            }
            if protocol.r#type == Some(wa::message::protocol_message::Type::REVOKE)
                && let Some(target) = protocol.key.as_option().and_then(|key| key.id.clone())
            {
                revoked.push(target);
            }
            continue;
        }
        let sender = info
            .participant
            .clone()
            .or_else(|| key.participant.clone())
            .filter(|sender| !sender.is_empty())
            .or_else(|| key.remote_jid.clone());
        if let Some(reaction) = base.reaction_message.as_option() {
            if let Some(target) = reaction
                .key
                .as_option()
                .and_then(|key| key.id.clone())
                .filter(|id| !id.is_empty())
            {
                reactions.push(HistoryReaction {
                    target,
                    sender,
                    from_me,
                    body: HistoryReactionBody::Plain(
                        reaction_emoji(reaction.text.as_deref(), reaction.grouping_key.as_deref())
                            .unwrap_or_default(),
                    ),
                    sent_at: reaction
                        .sender_timestamp_ms
                        .unwrap_or(timestamp.saturating_mul(1000)),
                });
            }
            continue;
        }
        if base.enc_reaction_message.is_set() {
            if let Some(enc) = base.enc_reaction_message.as_option()
                && let Some(target) = enc
                    .target_message_key
                    .as_option()
                    .and_then(|key| key.id.clone())
                    .filter(|id| !id.is_empty())
                && let (Some(payload), Some(iv)) = (enc.enc_payload.clone(), enc.enc_iv.clone())
            {
                reactions.push(HistoryReaction {
                    target,
                    sender,
                    from_me,
                    body: HistoryReactionBody::Encrypted { payload, iv },
                    sent_at: timestamp.saturating_mul(1000),
                });
            }
            continue;
        }
        if let Some(pin) = base.pin_in_chat_message.as_option() {
            let duration = base
                .message_context_info
                .as_option()
                .and_then(|context| context.message_add_on_duration_in_secs)
                .unwrap_or(0);
            if let Some((target, pinned, duration_secs)) = pin_action(pin, duration) {
                pins.push(HistoryPin {
                    target,
                    pinned,
                    duration_secs,
                    at: timestamp,
                    pinner: crate::archive::Pinner {
                        by_me: from_me,
                        sender: sender.clone().unwrap_or_default(),
                    },
                });
            }
            continue;
        }
        if let Some(update) = base.poll_update_message.as_option() {
            poll_updates.push(HistoryPollUpdate {
                id,
                sender,
                from_me,
                timestamp,
                update: update.clone(),
            });
            continue;
        }
        if let Some((parent, raw)) = motion_clip(base) {
            clips.push(HistoryClip {
                parent,
                sender,
                from_me,
                raw,
            });
            continue;
        }
        // An edit WhatsApp encrypted with the original's secret: the worker
        // opens it, and it is filed under the original's id like the plain
        // snapshots above (#582).
        let sealed = snapshot
            .is_none()
            .then(|| extract_envelope(original.get_base_message()))
            .flatten()
            .and_then(|envelope| {
                let target = envelope.target_id().filter(|id| !id.is_empty())?;
                Some((
                    target.to_owned(),
                    SealedEdit {
                        payload: envelope.enc_payload.to_vec(),
                        iv: envelope.enc_iv.to_vec(),
                        entry_secret: info.message_secret.clone(),
                    },
                ))
            });
        let (id, edited, sealed) = match sealed {
            Some((target, sealed)) => (target, true, Some(sealed)),
            None => (id, edited, None),
        };
        let content = match classify(message) {
            Some(content) => Some(content),
            // A placeholder the opened edit replaces.
            None if sealed.is_some() => Some(Content::Unsupported {
                what: "edited message".into(),
            }),
            None => None,
        };
        let Some(mut content) = content else {
            diagnostics.unclassified += 1;
            continue;
        };
        // Normalizing an edit must not remove an outer view-once restriction.
        if original.is_view_once()
            && let Some(kind) = crate::model::OnceMedia::of(&content)
        {
            content = Content::PhoneOnly {
                view_once: true,
                live_location: false,
                once: Some(kind),
            };
        }
        if matches!(content, Content::LiveLocation { .. })
            && let Some(last) = info.final_live_location.as_option()
        {
            content = finished_live_location(last, timestamp);
        }
        use wa::web_message_info::Status;
        let mut status = if from_me {
            match info.status {
                Some(Status::READ) => Delivery::Read,
                Some(Status::PLAYED) => Delivery::Played,
                Some(Status::DELIVERY_ACK) => Delivery::Delivered,
                Some(Status::SERVER_ACK) => Delivery::Sent,
                Some(Status::PENDING) => Delivery::Pending,
                Some(Status::ERROR) => Delivery::Failed,
                _ => Delivery::Sent,
            }
        } else if info.status == Some(Status::PLAYED) {
            // We played their voice message on another device.
            Delivery::Played
        } else {
            Delivery::None
        };
        // A group's individual receipts may be only a partial list. Only the
        // phone's aggregate status proves delivery/read for historical groups.
        // A zero receipt time proves nothing: WhatsApp sends one when a
        // contact does not share read receipts.
        if from_me
            && ChatKind::from_id(&conversation.id) != ChatKind::Group
            && status < Delivery::Read
        {
            if info
                .user_receipt
                .iter()
                .any(|receipt| receipt.read_timestamp.is_some_and(|at| at > 0))
            {
                status = Delivery::Read;
            } else if status < Delivery::Delivered
                && info
                    .user_receipt
                    .iter()
                    .any(|receipt| receipt.receipt_timestamp.is_some_and(|at| at > 0))
            {
                status = Delivery::Delivered;
            }
        }
        let quoted = history_quote(base);
        let reactions = info
            .reactions
            .iter()
            .filter_map(|reaction| {
                let text =
                    reaction_emoji(reaction.text.as_deref(), reaction.grouping_key.as_deref())?;
                let key = reaction.key.as_option();
                let from_me = key.and_then(|key| key.from_me).unwrap_or(false);
                let who = key.and_then(|key| key.participant.clone());
                Some((who, from_me, text))
            })
            .collect();
        messages.push(ParsedMessage {
            id,
            sender,
            from_me,
            push_name: non_empty(&info.push_name),
            timestamp,
            history_order: entry
                .msg_order_id
                .and_then(|order| i64::try_from(order).ok()),
            edited,
            content,
            status,
            quoted,
            reactions,
            mentions: recorded_mention_ids(base),
            forwarded: forwarded_of(base),
            thumbnail: thumbnail_of(base),
            raw: if original.is_view_once() {
                original
            } else {
                message
            }
            .encode_to_vec(),
            // An opened edit's secret is the one that opened it.
            poll_secret: if sealed.is_some() {
                None
            } else {
                info.message_secret.clone().or_else(|| {
                    original
                        .message_context_info
                        .as_option()
                        .and_then(|context| context.message_secret.clone())
                        .or_else(|| {
                            original
                                .get_base_message()
                                .message_context_info
                                .as_option()
                                .and_then(|context| context.message_secret.clone())
                        })
                })
            },
            poll_votes: info.poll_updates.clone(),
            receipts: if from_me {
                info.user_receipt.clone()
            } else {
                Vec::new()
            },
            sealed_edit: sealed,
        });
    }
    let last_activity = conversation
        .conversation_timestamp
        .or(conversation.last_msg_timestamp)
        .map(|timestamp| timestamp as i64)
        .unwrap_or(0)
        .max(newest);
    use wa::conversation::EndOfHistoryTransferType as End;
    let more_on_phone = conversation
        .end_of_history_transfer_type
        .and_then(|end| match end {
            End::COMPLETE_BUT_MORE_MESSAGES_REMAIN_ON_PRIMARY
            | End::COMPLETE_ON_DEMAND_SYNC_BUT_MORE_MSG_REMAIN_ON_PRIMARY => Some(true),
            End::COMPLETE_AND_NO_MORE_MESSAGE_REMAIN_ON_PRIMARY
            | End::COMPLETE_ON_DEMAND_SYNC_WITH_MORE_MSG_ON_PRIMARY_BUT_NO_ACCESS => Some(false),
            // A transfer type added after this was written says nothing either way.
            _ => None,
        });
    ParsedChat {
        diagnostics,
        id: conversation.id.clone(),
        name: non_empty(&conversation.display_name).or_else(|| non_empty(&conversation.name)),
        unread: conversation.unread_count,
        marked_unread: conversation.marked_as_unread,
        archived: conversation.archived,
        pinned_at: conversation.pinned.map(|when| i64::from(when) * 1000),
        muted_until: conversation.mute_end_time.map(|end| {
            // Zero explicitly clears a history mute; a wrapped -1 means
            // indefinite. Absence of the field must preserve existing state.
            (end != 0).then(|| seconds(end as i64))
        }),
        ephemeral_expiration: conversation.ephemeral_expiration,
        ephemeral_setting_timestamp: conversation.ephemeral_setting_timestamp,
        locked: conversation.locked,
        last_activity,
        pn_jid: conversation.pn_jid.clone(),
        lid_jid: conversation.lid_jid.clone(),
        more_on_phone,
        messages,
        revoked,
        clips,
        poll_updates,
        reactions,
        pins,
    }
}

/// The message a pin names, whether it pins or unpins it, and for how long.
pub(super) fn pin_action(pin: &wa::message::PinInChatMessage, duration: u32) -> Option<(String, bool, u32)> {
    let id = pin
        .key
        .as_option()
        .and_then(|key| key.id.clone())
        .filter(|id| !id.is_empty())?;
    let pinned = !matches!(
        pin.r#type,
        Some(wa::message::pin_in_chat_message::Type::UnpinForAll)
    );
    Some((id, pinned, duration))
}

/// Displayed emoji for a reaction: `text`, else `groupingKey` when text is empty.
pub(super) fn reaction_emoji(text: Option<&str>, grouping_key: Option<&str>) -> Option<String> {
    [text, grouping_key]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|emoji| !emoji.is_empty())
        .map(str::to_owned)
}

pub(super) fn message_secret_from_raw(raw: &[u8]) -> Option<Vec<u8>> {
    let message = wa::Message::decode_from_slice(raw).ok()?;
    let base = message.get_base_message();
    message
        .message_context_info
        .as_option()
        .or(base.message_context_info.as_option())
        .and_then(|context| context.message_secret.clone())
        .filter(|secret| secret.len() == 32)
}

pub(super) fn ensure_message_secret(raw: Vec<u8>, secret: Option<&[u8]>) -> Vec<u8> {
    let Some(secret) = secret.filter(|secret| secret.len() == 32) else {
        return raw;
    };
    if message_secret_from_raw(&raw).is_some() {
        return raw;
    }
    let Ok(mut message) = wa::Message::decode_from_slice(&raw) else {
        return raw;
    };
    let mut context = message
        .message_context_info
        .into_option()
        .unwrap_or_default();
    context.message_secret = Some(secret.to_vec());
    message.message_context_info = MessageField::some(context);
    message.encode_to_vec()
}

/// The newest row the archive holds for a chat: the point the phone is asked to
/// clear or delete through. Its range carries that time and no message id, so a
/// timer notice's own time is as good as a message's, and running to it keeps
/// nothing WhatsappBro filed for itself behind. An archive that cannot be read
/// yields no boundary at all, because a guessed one would clear the phone past
/// messages this device never saw, and the dialog would say both sides matched.
pub(super) fn clear_boundary(read: crate::archive::Result<Vec<Message>>) -> Option<i64> {
    read.ok().map(|page| {
        page.last()
            .map_or_else(crate::util::now, |message| message.timestamp)
    })
}

/// API offsets count raw entries, including any without a playable rendition.
pub(super) fn gif_next_offset(query: &str, offset: usize, count: usize, total: Option<u64>) -> Option<usize> {
    let next = offset.checked_add(count)?;
    let max = if query.trim().is_empty() { 499 } else { 4999 };
    (count > 0 && next <= max && total.map_or(count >= 24, |total| (next as u64) < total))
        .then_some(next)
}

