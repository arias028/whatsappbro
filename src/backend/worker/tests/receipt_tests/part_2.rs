use super::*;


#[test]
fn a_reaction_to_our_message_raises_the_chat() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.archive.ensure_chat(PEER, "Ada").unwrap();
    worker
        .archive
        .insert_message(&own_message("ours", 10), None)
        .unwrap();
    worker
        .archive
        .insert_message(&incoming("theirs", 11), None)
        .unwrap();
    let activity = |worker: &Worker| worker.archive.chat(PEER).unwrap().unwrap().last_activity;
    let before = activity(&worker);
    let react = |worker: &mut Worker, target: &str, emoji: &str, at: i64| {
        let reaction = {
            let mut proto = wa::message::ReactionMessage::default();
            proto.key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.remote_jid = Some(PEER.into());
                proto.id = Some(target.into());
                proto
            });
            proto.text = Some(emoji.into());
            proto.sender_timestamp_ms = Some(at * 1000);
            proto
        };
        worker.store_plain_reaction(PEER, PEER, false, &reaction, at * 1000);
    };

    react(&mut worker, "theirs", "👍", 500);
    assert_eq!(activity(&worker), before, "only reactions to our messages");
    react(&mut worker, "ours", "", 600);
    assert_eq!(activity(&worker), before, "a removal raises nothing");
    react(&mut worker, "ours", "❤️", 700);
    assert_eq!(activity(&worker), 700);
    assert_eq!(
        worker
            .archive
            .message(PEER, "ours")
            .unwrap()
            .unwrap()
            .reactions[0]
            .emoji,
        "❤️"
    );
}

#[test]
fn live_encrypted_custom_reaction_from_another_sender_is_stored() {
    let secret = [0x42u8; 32];
    let reactor = "12025550999@s.whatsapp.net";
    let (payload, iv) = whatsapp_rust::wacore::reaction::encrypt_reaction_with_secret(
        "🏆",
        1_700_000_000_123,
        &secret,
        "photo",
        PEER,
        reactor,
    )
    .expect("encrypt");
    let parent_raw = {
        let mut proto = wa::Message::default();
        proto.conversation = Some("caption".into());
        proto.message_context_info = MessageField::some({
            let mut proto = wa::MessageContextInfo::default();
            proto.message_secret = Some(secret.to_vec());
            proto
        });
        proto
    };
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.archive.ensure_chat(PEER, "Ada").unwrap();
    worker
        .archive
        .insert_message(&incoming("photo", 10), Some(&parent_raw.encode_to_vec()))
        .unwrap();
    let raw = {
        let mut proto = wa::Message::default();
        proto.enc_reaction_message = MessageField::some({
            let mut proto = wa::message::EncReactionMessage::default();
            proto.target_message_key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.remote_jid = Some(PEER.into());
                proto.from_me = Some(false);
                proto.id = Some("photo".into());
                proto.participant = Some(PEER.into());
                proto
            });
            proto.enc_payload = Some(payload);
            proto.enc_iv = Some(iv.to_vec());
            proto
        });
        proto
    };
    let info = MessageInfo {
        source: MessageSource {
            chat: PEER.parse().unwrap(),
            sender: reactor.parse().unwrap(),
            ..Default::default()
        },
        timestamp: whatsapp_rust::wacore::time::from_secs(20).unwrap(),
        ..Default::default()
    };
    worker.ingest(&Arc::new(raw), &info);
    let stored = worker
        .archive
        .message(PEER, "photo")
        .unwrap()
        .expect("parent");
    assert_eq!(stored.reactions.len(), 1);
    assert_eq!(stored.reactions[0].emoji, "🏆");
    assert_eq!(stored.reactions[0].sender, reactor);
    assert!(!stored.reactions[0].from_me);
}

#[test]
fn protocol_timer_badge_follows_enable_disable_and_ignores_stale_updates() {
    let (mut worker, events, _inbox, _wa) = worker();
    // What the archive holds, and what the badge shows: a timer the phone
    // turned off is stored as a zero and read as no timer at all.
    for (expiration, setting_time, envelope_time, stored, badge) in [
        (86_400, None, 200, Some(86_400), Some(86_400)),
        (0, None, 300, Some(0), None),
        (604_800, Some(250), 400, Some(0), None),
    ] {
        let raw = {
            let mut proto = wa::Message::default();
            proto.protocol_message = MessageField::some({
                let mut proto = wa::message::ProtocolMessage::default();
                proto.r#type = Some(wa::message::protocol_message::Type::EPHEMERAL_SETTING);
                proto.ephemeral_expiration = Some(expiration);
                proto.ephemeral_setting_timestamp = setting_time;
                proto
            });
            proto
        };
        let info = MessageInfo {
            source: MessageSource {
                chat: PEER.parse().unwrap(),
                sender: PEER.parse().unwrap(),
                ..Default::default()
            },
            timestamp: whatsapp_rust::wacore::time::from_secs(envelope_time).unwrap(),
            ..Default::default()
        };
        worker.ingest(&Arc::new(raw), &info);
        let chat = worker.archive.chat(PEER).unwrap().unwrap();
        assert_eq!(chat.ephemeral_expiration, stored);
        assert_eq!(chat.disappearing_timer(), badge);
        // What an outgoing message carries: a zero timer adds nothing.
        assert_eq!(worker.ephemeral_expiration(PEER), badge);
    }
    let badges: Vec<_> = events
        .try_iter()
        .filter_map(|event| match event {
            Event::ChatUpdated(chat) if chat.id == PEER => Some(chat.disappearing_timer()),
            _ => None,
        })
        .collect();
    assert!(badges.contains(&Some(86_400)));
    assert_eq!(badges.last(), Some(&None));
}

#[test]
fn partial_group_history_receipts_do_not_override_the_phone_aggregate() {
    use wa::web_message_info::Status;
    let parsed = |chat: &str, status| {
        parse_conversation({
            let mut proto = wa::Conversation::default();
            proto.id = chat.into();
            proto.messages = vec![{
                let mut proto = wa::HistorySyncMsg::default();
                proto.message = MessageField::some({
                    let mut proto = wa::WebMessageInfo::default();
                    proto.key = MessageField::some({
                        let mut proto = wa::MessageKey::default();
                        proto.id = Some("history".into());
                        proto.from_me = Some(true);
                        proto
                    });
                    proto.message = MessageField::some({
                        let mut proto = wa::Message::default();
                        proto.conversation = Some("hello".into());
                        proto
                    });
                    proto.status = Some(status);
                    proto.user_receipt = vec![{
                        let mut proto = wa::UserReceipt::default();
                        proto.user_jid = PEER.into();
                        proto.read_timestamp = Some(123);
                        proto
                    }];
                    proto
                });
                proto
            }];
            proto
        })
    };
    assert_eq!(
        parsed("123-456@g.us", Status::SERVER_ACK).messages[0].status,
        Delivery::Sent
    );
    assert_eq!(
        parsed("123-456@g.us", Status::DELIVERY_ACK).messages[0].status,
        Delivery::Delivered
    );
    assert_eq!(
        parsed("123-456@g.us", Status::READ).messages[0].status,
        Delivery::Read
    );
    assert_eq!(
        parsed(PEER, Status::SERVER_ACK).messages[0].status,
        Delivery::Read
    );
}

#[test]
fn history_keeps_their_voice_message_played_on_the_phone() {
    use wa::web_message_info::Status;
    let parsed = |status| {
        parse_conversation({
            let mut proto = wa::Conversation::default();
            proto.id = PEER.into();
            proto.messages = vec![{
                let mut proto = wa::HistorySyncMsg::default();
                proto.message = MessageField::some({
                    let mut proto = wa::WebMessageInfo::default();
                    proto.key = MessageField::some({
                        let mut proto = wa::MessageKey::default();
                        proto.id = Some("voice".into());
                        proto.from_me = Some(false);
                        proto
                    });
                    proto.message = MessageField::some({
                        let mut proto = wa::Message::default();
                        proto.audio_message = MessageField::some({
                            let mut proto = wa::message::AudioMessage::default();
                            proto.ptt = Some(true);
                            proto
                        });
                        proto
                    });
                    proto.status = Some(status);
                    proto
                });
                proto
            }];
            proto
        })
        .messages[0]
            .status
    };
    assert_eq!(parsed(Status::PLAYED), Delivery::Played);
    assert_eq!(parsed(Status::READ), Delivery::None);
    assert_eq!(parsed(Status::DELIVERY_ACK), Delivery::None);
}

#[test]
fn history_tells_the_transcript_of_a_voice_message_played_since() {
    use wa::web_message_info::Status;
    let (mut worker, events, _inbox, _wa) = worker();
    let entry = |status| {
        let mut entry = history_entry(
            PEER,
            "voice",
            false,
            None,
            {
                let mut proto = wa::Message::default();
                proto.audio_message = MessageField::some({
                    let mut proto = wa::message::AudioMessage::default();
                    proto.ptt = Some(true);
                    proto
                });
                proto
            },
            Vec::new(),
            None,
        );
        entry.message.as_option_mut().unwrap().status = Some(status);
        entry
    };
    file_history_entries(&mut worker, vec![entry(Status::DELIVERY_ACK)]);
    while events.try_recv().is_ok() {}
    // A replay that says the phone played it updates the row on screen.
    file_history_entries(&mut worker, vec![entry(Status::PLAYED)]);
    let told = std::iter::from_fn(|| events.try_recv().ok()).any(|event| {
        matches!(event, Event::MessageUpdated(message)
            if message.id == "voice" && message.status == Delivery::Played)
    });
    assert!(
        told,
        "the played voice message was not sent to the transcript"
    );
}

#[test]
fn history_receipts_date_direct_ticks_and_fill_group_message_info() {
    use wa::web_message_info::Status;
    let conversation = |chat: &str, status| {
        parse_conversation({
            let mut proto = wa::Conversation::default();
            proto.id = chat.into();
            proto.messages = vec![{
                let mut proto = wa::HistorySyncMsg::default();
                proto.message = MessageField::some({
                    let mut proto = wa::WebMessageInfo::default();
                    proto.key = MessageField::some({
                        let mut proto = wa::MessageKey::default();
                        proto.id = Some("history".into());
                        proto.from_me = Some(true);
                        proto
                    });
                    proto.message = MessageField::some({
                        let mut proto = wa::Message::default();
                        proto.conversation = Some("hello".into());
                        proto
                    });
                    proto.message_timestamp = Some(90);
                    proto.status = Some(status);
                    proto.user_receipt = vec![{
                        let mut proto = wa::UserReceipt::default();
                        proto.user_jid = PEER.into();
                        proto.receipt_timestamp = Some(100);
                        proto.read_timestamp = Some(123);
                        proto
                    }];
                    proto
                });
                proto
            }];
            proto
        })
    };
    let group = "123-456@g.us";
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.apply_history(
        ParsedHistory {
            chats: vec![
                conversation(PEER, Status::DELIVERY_ACK),
                conversation(group, Status::DELIVERY_ACK),
            ],
            push_names: Vec::new(),
            lids: Vec::new(),
            stickers: Vec::new(),
        },
        true,
    );
    let direct = worker.archive.message(PEER, "history").unwrap().unwrap();
    assert_eq!(direct.delivered_at, Some(100));
    let grouped = worker.archive.message(group, "history").unwrap().unwrap();
    assert_eq!(grouped.status, Delivery::Delivered, "the phone's aggregate");
    assert_eq!(grouped.read_at, None);
    let receipts = worker.archive.receipts(group, "history").unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].id, PEER);
    assert!(!receipts[0].expected, "a partial list is not the audience");
    assert_eq!(receipts[0].read_at, Some(123));
}

#[test]
fn a_zero_history_receipt_time_neither_reads_nor_dates_a_message() {
    use wa::web_message_info::Status;
    let conversation = |id: &str, status| {
        parse_conversation({
            let mut proto = wa::Conversation::default();
            proto.id = PEER.into();
            proto.messages = vec![{
                let mut proto = wa::HistorySyncMsg::default();
                proto.message = MessageField::some({
                    let mut proto = wa::WebMessageInfo::default();
                    proto.key = MessageField::some({
                        let mut proto = wa::MessageKey::default();
                        proto.id = Some(id.into());
                        proto.from_me = Some(true);
                        proto
                    });
                    proto.message = MessageField::some({
                        let mut proto = wa::Message::default();
                        proto.conversation = Some("hello".into());
                        proto
                    });
                    proto.message_timestamp = Some(90);
                    proto.status = Some(status);
                    proto.user_receipt = vec![{
                        let mut proto = wa::UserReceipt::default();
                        proto.user_jid = PEER.into();
                        proto.receipt_timestamp = Some(100);
                        proto.read_timestamp = Some(0);
                        proto
                    }];
                    proto
                });
                proto
            }];
            proto
        })
    };
    // A contact who hides read receipts: the phone says delivered.
    let hidden = conversation("hidden", Status::DELIVERY_ACK);
    assert_eq!(hidden.messages[0].status, Delivery::Delivered);
    let (mut worker, _events, _inbox, _wa) = worker();
    let mut chats = vec![hidden];
    // The phone says read, but the receipt carries no read time.
    chats[0]
        .messages
        .extend(conversation("read", Status::READ).messages);
    worker.apply_history(
        ParsedHistory {
            chats,
            push_names: Vec::new(),
            lids: Vec::new(),
            stickers: Vec::new(),
        },
        true,
    );
    let hidden = worker.archive.message(PEER, "hidden").unwrap().unwrap();
    assert_eq!(hidden.status, Delivery::Delivered);
    assert_eq!(hidden.read_at, None);
    assert_eq!(hidden.delivered_at, Some(100));
    let read = worker.archive.message(PEER, "read").unwrap().unwrap();
    assert_eq!(read.status, Delivery::Read);
    assert_eq!(
        read.read_at, None,
        "\"Message info\" says the time was not recorded"
    );
}

/// The cache is measured by kind and emptied without touching a download
/// still being written.
#[test]
fn the_media_cache_is_measured_and_emptied_but_not_mid_download() {
    let root = tempfile::tempdir().expect("temp");
    let dir = root.path().join("media");
    assert_eq!(
        measure_media(&dir).expect("an absent cache is empty"),
        crate::model::StorageStats::default()
    );
    std::fs::create_dir_all(dir.join("cards")).expect("dirs");
    for (name, bytes) in [
        ("a.jpg", 10),
        ("b.mp4", 20),
        ("c.webp", 3),
        ("cards/d.pdf", 4),
        (".e.part", 99),
    ] {
        std::fs::write(dir.join(name), vec![0u8; bytes]).expect("write");
    }
    let stats = measure_media(&dir).expect("measured");
    assert_eq!(
        stats.files_total(),
        4,
        "the download in progress is left out"
    );
    assert_eq!(stats.bytes_total(), 37);
    assert_eq!((stats.other, stats.other_bytes), (1, 4));
    clear_media(&dir).expect("cleared");
    assert_eq!(measure_media(&dir).expect("measured").files_total(), 0);
    assert!(
        dir.join(".e.part").exists(),
        "a download still being written stays"
    );
    assert!(dir.join("cards").is_dir(), "the folders stay");
}

#[test]
fn unknown_or_disabled_account_privacy_never_permits_receipts() {
    use whatsapp_rust::wacore::iq::privacy::{
        PrivacyCategory, PrivacySetting, PrivacySettingsResponse, PrivacyValue,
    };
    let mut settings = PrivacySettingsResponse {
        settings: Vec::new(),
    };
    assert!(!account_allows_receipts(&settings));
    settings.settings.push(PrivacySetting {
        category: PrivacyCategory::ReadReceipts,
        value: PrivacyValue::None,
    });
    assert!(!account_allows_receipts(&settings));
    settings.settings[0].value = PrivacyValue::All;
    assert!(account_allows_receipts(&settings));
    settings.settings[0].value = PrivacyValue::None;
    assert!(
        !account_allows_receipts(&settings),
        "a phone privacy change takes effect without reconnecting"
    );
}

#[test]
fn history_preserves_pin_time_and_distinguishes_missing_mute_metadata() {
    let chat = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = PEER.into();
        proto.pinned = Some(1_700_000_000);
        proto.mute_end_time = Some(1_800_000_000);
        proto
    });
    assert_eq!(chat.pinned_at, Some(1_700_000_000_000));
    assert_eq!(chat.muted_until, Some(Some(1_800_000_000)));
    assert_eq!(chat.locked, None, "absence must preserve existing state");
    let chat = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = PEER.into();
        proto.locked = Some(true);
        proto
    });
    assert_eq!(chat.locked, Some(true));
    for (end, expected) in [
        (None, None),
        (Some(0), Some(None)),
        (Some(u64::MAX), Some(Some(0))),
    ] {
        let chat = parse_conversation({
            let mut proto = wa::Conversation::default();
            proto.id = PEER.into();
            proto.mute_end_time = end;
            proto
        });
        assert_eq!(chat.muted_until, expected);
    }
}

#[test]
fn archive_range_names_the_newest_message() {
    let jid: Jid = PEER.parse().unwrap();
    let last = incoming("newest", 300);
    let range = archive_range(&jid, Some(&last));
    assert_eq!(range.last_message_timestamp, Some(300));
    assert_eq!(range.messages.len(), 1);
    assert_eq!(range.messages[0].timestamp, Some(300));
    assert_eq!(range.messages[0].key.id.as_deref(), Some("newest"));
}

#[test]
fn archive_range_leaves_local_call_entries_out() {
    let jid: Jid = PEER.parse().unwrap();
    let last = incoming(&format!("{}1", crate::model::CALL_ENTRY_PREFIX), 400);
    let range = archive_range(&jid, Some(&last));
    assert_eq!(range.last_message_timestamp, Some(400));
    assert!(range.messages.is_empty());
    let empty = archive_range(&jid, None);
    assert!(empty.messages.is_empty());
    assert!(empty.last_message_timestamp.is_some());
}

#[test]
fn the_archive_range_skips_sends_the_phone_never_got() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("theirs", 100), None, None);
    worker.store_message(
        Message {
            status: Delivery::Failed,
            ..own_message("failed", 200)
        },
        None,
        None,
    );
    worker.store_message(
        Message {
            status: Delivery::Pending,
            ..own_message("pending", 300)
        },
        None,
        None,
    );
    let newest = worker.newest_on_phone(PEER).unwrap().expect("a message");
    assert_eq!(newest.id, "theirs");
}

/// The archive range names no id WhatsappBro invented: a timer notice gives
/// its time, like a local call entry, but no message key.
#[test]
fn archive_range_leaves_timer_notices_out() {
    let jid: Jid = PEER.parse().unwrap();
    let mut notice = incoming(&format!("{}1", crate::model::TIMER_NOTICE_PREFIX), 400);
    notice.content = Content::DisappearingTimer { seconds: 86_400 };
    let range = archive_range(&jid, Some(&notice));
    assert_eq!(range.last_message_timestamp, Some(400));
    assert!(
        range.messages.is_empty(),
        "the phone never had a message with this id"
    );
}

/// The timer notice is in the transcript but never answers what the phone's
/// newest message is, so archiving a chat names the real message before it.
#[test]
fn the_archive_range_skips_a_timer_notice_at_the_end() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("theirs", 100), None, None);
    let mut notice = incoming("whatsappbro-timer-setting", 400);
    notice.content = Content::DisappearingTimer { seconds: 86_400 };
    worker
        .archive
        .insert_message(&notice, None)
        .expect("timer notice");
    assert!(
        worker
            .archive
            .message(PEER, "whatsappbro-timer-setting")
            .expect("reads")
            .is_some(),
        "the notice stays in the transcript"
    );
    let newest = worker.newest_on_phone(PEER).unwrap().expect("a message");
    assert_eq!(newest.id, "theirs");
}

#[test]
fn the_archive_range_names_the_sender_in_a_group() {
    let group: Jid = "123-456@g.us".parse().unwrap();
    let last = Message {
        chat: "123-456@g.us".into(),
        sender: PEER.into(),
        ..incoming("theirs", 100)
    };
    let range = archive_range(&group, Some(&last));
    assert_eq!(range.messages.len(), 1);
    assert_eq!(range.messages[0].key.participant.as_deref(), Some(PEER));
    let untimed = archive_range(
        &group,
        Some(&Message {
            timestamp: 0,
            ..last
        }),
    );
    assert!(untimed.messages.is_empty());
    assert!(untimed.last_message_timestamp.is_some_and(|at| at > 0));
}

#[test]
fn history_archive_state_applies_until_the_phone_sends_its_own() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let mut archived = history(0);
    archived.chats[0].archived = Some(true);
    worker.apply_history(archived, true);
    assert!(worker.archive.chat(PEER).unwrap().unwrap().archived);
    worker.apply_history(history(0), true);
    assert!(
        worker.archive.chat(PEER).unwrap().unwrap().archived,
        "a chunk without archive metadata keeps the state"
    );
    let mut unarchived = history(0);
    unarchived.chats[0].archived = Some(false);
    worker.apply_history(unarchived, true);
    assert!(!worker.archive.chat(PEER).unwrap().unwrap().archived);
}

#[test]
fn an_unread_phone_setting_is_read_again_before_settings_decide() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.keep_chats_archived = true;
    // Stored by an earlier session, but unreadable at this one's start.
    worker.archive.set_unarchive_chats_at(true, 100).unwrap();
    worker.phone_unarchive_unread = true;
    assert!(
        !worker.keeps_chats_archived(),
        "the phone's stored setting decides"
    );
    assert!(!worker.phone_unarchive_unread);
}

#[test]
fn early_privacy_id_mute_reaches_the_canonical_chat_without_a_duplicate() {
    let (mut worker, events, _inbox, _wa) = worker();
    worker.ensure_chat(PEER_LID, None);
    worker.archive.set_muted_at(PEER_LID, Some(0), 200).unwrap();
    worker.learn_lid("167650256810092", "4917663430455");
    let mut snapshot = history(0);
    snapshot.chats[0].pinned_at = Some(123_000);
    worker.apply_history(snapshot, true);
    let chat = worker.archive.chat(PEER).unwrap().unwrap();
    assert_eq!(chat.muted_until, Some(0));
    assert!(chat.pinned, "missing pin sync must not block history's pin");
    worker.emit_chats();
    let chats = events
        .try_iter()
        .filter_map(|event| match event {
            Event::Chats(chats) => Some(chats),
            _ => None,
        })
        .last()
        .unwrap();
    assert!(chats.iter().any(|chat| chat.id == PEER));
    assert!(!chats.iter().any(|chat| chat.id == PEER_LID));
    worker.archive.set_muted_at(PEER, None, 300).unwrap();
    worker
        .archive
        .put_lid("167650256810092", "4917663430455")
        .unwrap();
    assert_eq!(
        worker.archive.chat(PEER).unwrap().unwrap().muted_until,
        None
    );
}

#[test]
fn history_without_mute_metadata_preserves_the_existing_history_value() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let mut first = history(0);
    first.chats[0].muted_until = Some(Some(0));
    worker.apply_history(first, true);
    worker.apply_history(history(0), true);
    assert_eq!(
        worker.archive.chat(PEER).unwrap().unwrap().muted_until,
        Some(0)
    );
    let mut unmuted = history(0);
    unmuted.chats[0].muted_until = Some(None);
    worker.apply_history(unmuted, true);
    assert_eq!(
        worker.archive.chat(PEER).unwrap().unwrap().muted_until,
        None
    );
}

#[test]
fn reading_without_blue_ticks_still_queues_private_sync_and_survives_history() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("a", 100), None, None);
    worker.store_message(incoming("b", 200), None, None);
    assert_eq!(unread(&worker), 2);
    worker.mark_read(PEER.into(), false);
    assert_eq!(unread(&worker), 0);
    assert_eq!(
        worker.archive.pending_reads().unwrap(),
        vec![(PEER.into(), 200)]
    );
    worker.apply_history(history(2), true);
    assert_eq!(
        unread(&worker),
        0,
        "stale history must not resurrect badges"
    );
    worker.store_message(incoming("late", 150), None, None);
    assert_eq!(unread(&worker), 0, "a delayed read message stays read");
    worker.store_message(incoming("new", 300), None, None);
    worker.apply_history(history(2), false);
    assert_eq!(
        unread(&worker),
        1,
        "paging old history preserves a new unread message"
    );
}

#[test]
fn a_history_snapshot_carries_the_phones_unread_mark() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let mut chunk = history(0);
    chunk.chats[0].marked_unread = Some(true);
    worker.apply_history(chunk, true);
    assert!(marked(&worker));
    assert_eq!(unread(&worker), 0);
}

#[test]
fn the_first_server_ack_restamps_our_message() {
    let (mut worker, _events, _inbox, _wa) = worker();
    // Our clock is ahead: the message was stamped 200 before the server answered.
    worker.store_message(
        Message {
            status: Delivery::Pending,
            ..own_message("mine", 200)
        },
        None,
        None,
    );
    let ack = |id: &str, class: &str, at: i64| {
        wa_events::ServerAck::builder()
            .id(id.to_owned())
            .class(class.to_owned())
            .timestamp(whatsapp_rust::wacore::time::from_secs(at).unwrap())
            .build()
    };
    let stamp = |worker: &Worker, id: &str| {
        worker.archive.message(PEER, id).unwrap().unwrap().timestamp
    };
    worker.server_ack(&ack("mine", "message", 140));
    assert_eq!(stamp(&worker, "mine"), 140);
    // A resend is acked again, later; the first ack already placed it.
    worker.server_ack(&ack("mine", "message", 500));
    assert_eq!(stamp(&worker, "mine"), 140);
    // An ack for another kind of stanza never moves a message.
    worker.store_message(
        Message {
            status: Delivery::Pending,
            ..own_message("other", 300)
        },
        None,
        None,
    );
    worker.server_ack(&ack("other", "receipt", 90));
    assert_eq!(stamp(&worker, "other"), 300);
}

#[test]
fn an_ack_without_a_time_leaves_our_message_waiting_for_one() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(
        Message {
            status: Delivery::Pending,
            ..own_message("mine", 200)
        },
        None,
        None,
    );
    let untimed = wa_events::ServerAck::builder()
        .id("mine".to_owned())
        .class("message".to_owned())
        .build();
    worker.server_ack(&untimed);
    let timed = wa_events::ServerAck::builder()
        .id("mine".to_owned())
        .class("message".to_owned())
        .timestamp(whatsapp_rust::wacore::time::from_secs(140).unwrap())
        .build();
    worker.server_ack(&timed);
    assert_eq!(
        worker
            .archive
            .message(PEER, "mine")
            .unwrap()
            .unwrap()
            .timestamp,
        140
    );
}

#[test]
fn an_error_ack_leaves_our_message_at_its_time() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(
        Message {
            status: Delivery::Pending,
            ..own_message("mine", 200)
        },
        None,
        None,
    );
    let refused = wa_events::ServerAck::builder()
        .id("mine".to_owned())
        .class("message".to_owned())
        .timestamp(whatsapp_rust::wacore::time::from_secs(140).unwrap())
        .error("479".to_owned())
        .build();
    worker.server_ack(&refused);
    assert_eq!(
        worker
            .archive
            .message(PEER, "mine")
            .unwrap()
            .unwrap()
            .timestamp,
        200
    );
    // The refused ack did not drop the entry: a plain ack still places it.
    let timed = wa_events::ServerAck::builder()
        .id("mine".to_owned())
        .class("message".to_owned())
        .timestamp(whatsapp_rust::wacore::time::from_secs(140).unwrap())
        .build();
    worker.server_ack(&timed);
    assert_eq!(
        worker
            .archive
            .message(PEER, "mine")
            .unwrap()
            .unwrap()
            .timestamp,
        140
    );
}

#[test]
fn replying_on_the_phone_reads_only_preceding_messages() {
    let (mut worker, events, _inbox, _wa) = worker();
    worker.store_message(incoming("old", 100), None, None);
    worker.store_message(incoming("new", 300), None, None);
    worker.store_message(
        Message {
            status: Delivery::Failed,
            ..own_message("failed", 400)
        },
        None,
        None,
    );
    assert_eq!(unread(&worker), 2, "a failed send does not read the chat");
    worker.store_message(own_message("reply", 200), None, None);
    assert_eq!(unread(&worker), 1);
    worker.store_message(own_message("reply2", 400), None, None);
    assert_eq!(unread(&worker), 0);
    worker.store_message(own_message("reply", 200), None, None);
    assert_eq!(worker.archive.read_through(PEER).unwrap(), Some(400));
    while events.try_recv().is_ok() {}
    worker.store_message(incoming("late", 150), None, None);
    assert_eq!(unread(&worker), 0);
    assert!(
        !events
            .try_iter()
            .any(|event| matches!(event, Event::Incoming { .. }))
    );
}

#[test]
fn delayed_phone_receipts_preserve_newer_unread_messages() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.learn_lid("167650256810092", "4917663430455");
    worker.store_message(incoming("old", 100), None, None);
    worker.store_message(incoming("new", 300), None, None);
    worker.on_receipt(&receipt(PEER_LID, &["old"], ReceiptType::ReadSelf));
    assert_eq!(unread(&worker), 1);
    worker.on_receipt(&receipt(PEER_LID, &["unknown"], ReceiptType::ReadSelf));
    assert_eq!(
        unread(&worker),
        1,
        "an unknown receipt has no known read position"
    );
    worker.on_receipt(&receipt(PEER_LID, &["new"], ReceiptType::ReadSelf));
    assert_eq!(unread(&worker), 0);
}

#[test]
fn rapid_messages_keep_distinct_read_positions_within_the_same_second() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("first", 100), None, None);
    worker.mark_read(PEER.into(), false);
    worker.store_message(incoming("second", 100), None, None);
    worker.store_message(incoming("third", 100), None, None);
    assert_eq!(unread(&worker), 2);
    worker.on_receipt(&receipt(PEER, &["first"], ReceiptType::ReadSelf));
    assert_eq!(unread(&worker), 2);
    worker.on_receipt(&receipt(PEER, &["second"], ReceiptType::ReadSelf));
    assert_eq!(unread(&worker), 1);
    assert_eq!(
        worker.archive.unread_incoming(PEER, 1).unwrap(),
        vec![("third".into(), PEER.into())]
    );
    worker.on_receipt(&receipt(PEER, &["third"], ReceiptType::ReadSelf));
    assert_eq!(unread(&worker), 0);
}

#[test]
fn a_timer_protocol_timestamp_does_not_hide_a_later_delivered_message() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("before-timer", 100), None, None);
    let mut notice = incoming("whatsappbro-timer-setting", 400);
    notice.content = Content::DisappearingTimer { seconds: 86_400 };
    worker
        .archive
        .insert_message(&notice, None)
        .expect("timer notice");

    // A phone snapshot can carry the timestamp of a protocol-only timer
    // setting even though it reports no unread real messages.
    let mut snapshot = history(0);
    snapshot.chats[0].last_activity = 400;
    worker.apply_history(snapshot, true);
    assert_eq!(worker.archive.read_through(PEER).unwrap(), Some(100));

    worker.store_message(incoming("late-delivery", 300), None, None);
    assert_eq!(
        unread(&worker),
        1,
        "the real message is newer than the read position"
    );
}

#[test]
fn a_chat_read_does_not_use_a_timer_notice_as_its_read_position() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("before-timer", 100), None, None);
    let mut notice = incoming("whatsappbro-timer-setting", 400);
    notice.content = Content::DisappearingTimer { seconds: 86_400 };
    worker
        .archive
        .insert_message(&notice, None)
        .expect("timer notice");

    worker.mark_read(PEER.into(), false);
    assert_eq!(worker.archive.read_through(PEER).unwrap(), Some(100));

    worker.store_message(incoming("late-delivery", 300), None, None);
    assert_eq!(
        unread(&worker),
        1,
        "the real message is newer than the read position"
    );
}

#[test]
fn a_phone_history_snapshot_can_clear_stale_unread_counts() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("a", 100), None, None);
    worker.store_message(incoming("b", 200), None, None);
    worker.store_message(incoming("new", 300), None, None);
    worker.apply_history(history(0), true);
    assert_eq!(
        unread(&worker),
        1,
        "a read snapshot preserves later arrivals"
    );
    worker.apply_history(history(2), true);
    assert_eq!(
        unread(&worker),
        1,
        "older unread history cannot undo a read snapshot"
    );
}

#[test]
fn a_read_receipt_from_the_peers_privacy_id_moves_our_messages() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.archive.ensure_chat(PEER, "R").expect("chat");
    for (id, when) in [("A1", 100), ("A2", 200), ("A3", 300)] {
        worker
            .archive
            .insert_message(&own_message(id, when), None)
            .expect("stored");
    }
    worker.learn_lid("167650256810092", "4917663430455");
    worker.on_receipt(&receipt(PEER_LID, &["A2"], ReceiptType::Read));
    let status = |id: &str| {
        worker
            .archive
            .message(PEER, id)
            .expect("read")
            .expect("row")
            .status
    };
    assert_eq!(status("A2"), Delivery::Read, "the named message");
    assert_eq!(status("A1"), Delivery::Read, "and everything before it");
    assert_eq!(status("A3"), Delivery::Sent, "not what came after");
}

#[test]
fn inactive_counts_as_delivered_and_sender_only_in_the_chat_with_ourselves() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.archive.ensure_chat(PEER, "R").expect("chat");
    worker.archive.ensure_chat(ME, "Me").expect("chat");
    worker
        .archive
        .insert_message(&own_message("C1", 100), None)
        .expect("stored");
    let mut to_self = own_message("S1", 100);
    to_self.chat = ME.into();
    worker
        .archive
        .insert_message(&to_self, None)
        .expect("stored");
    worker.on_receipt(&receipt(PEER, &["C1"], ReceiptType::Inactive));
    assert_eq!(
        worker
            .archive
            .message(PEER, "C1")
            .expect("read")
            .expect("row")
            .status,
        Delivery::Delivered,
        "an inactive device still received it"
    );
    worker.on_receipt(&receipt(PEER, &["C1"], ReceiptType::Sender));
    assert_eq!(
        worker
            .archive
            .message(PEER, "C1")
            .expect("read")
            .expect("row")
            .status,
        Delivery::Delivered,
        "our own other device says nothing about the peer"
    );
    worker.on_receipt(&receipt(ME, &["S1"], ReceiptType::Sender));
    assert_eq!(
        worker
            .archive
            .message(ME, "S1")
            .expect("read")
            .expect("row")
            .status,
        Delivery::Read,
        "a message to ourselves is read once the phone has it"
    );
}

#[test]
fn a_delivery_receipt_from_the_phone_number_moves_only_the_named_message() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.archive.ensure_chat(PEER, "R").expect("chat");
    for (id, when) in [("B1", 100), ("B2", 200)] {
        worker
            .archive
            .insert_message(&own_message(id, when), None)
            .expect("stored");
    }
    worker.on_receipt(&receipt(PEER, &["B2"], ReceiptType::Delivered));
    let status = |id: &str| {
        worker
            .archive
            .message(PEER, id)
            .expect("read")
            .expect("row")
            .status
    };
    assert_eq!(status("B2"), Delivery::Delivered);
    assert_eq!(status("B1"), Delivery::Sent);
}
#[test]
fn replies_keep_the_original_reference_on_the_wire_and_in_the_archive() {
    for chat in [PEER, "123-456@g.us"] {
        for sender in [ME, PEER, "987654321@lid"] {
            let (worker, _, _, _) = worker();
            worker.archive.ensure_chat(chat, "Fixture").unwrap();
            let source = Message {
                chat: chat.into(),
                sender: sender.into(),
                from_me: sender == ME,
                content: Content::text("Original fixture"),
                ..own_message("original", 100)
            };
            let original = wa::Message::text("Original fixture");
            worker
                .archive
                .insert_message(&source, Some(&original.encode_to_vec()))
                .unwrap();
            let (context, shown) = worker.quote(chat, Some("original")).unwrap().unwrap();
            let mut reply = outgoing_text("Reply fixture".into(), Some(context), &[]);
            apply_ephemeral_expiration(&mut reply, Some(86400));
            let raw = reply.encode_to_vec();
            let decoded = wa::Message::decode_from_slice(&raw).unwrap();
            let context = context_of(&decoded).unwrap();
            assert_eq!(context.stanza_id.as_deref(), Some("original"));
            assert_eq!(context.participant.as_deref(), Some(sender));
            assert_eq!(context.remote_jid, None);
            assert_eq!(
                context.quoted_message.as_option().unwrap().text_content(),
                Some("Original fixture")
            );
            assert_eq!(decoded.text_content(), Some("Reply fixture"));
            assert_eq!(worker.quoted_of(&decoded).unwrap().id, "original");
            let row = Message {
                chat: chat.into(),
                quoted: Some(shown),
                content: Content::text("Reply fixture"),
                ..own_message("reply", 101)
            };
            worker.archive.insert_message(&row, Some(&raw)).unwrap();
            let stored = worker.archive.message(chat, "reply").unwrap().unwrap();
            assert_eq!(stored.quoted.unwrap().id, "original");
            let restored = wa::Message::decode_from_slice(
                &worker.archive.raw(chat, "reply").unwrap().unwrap(),
            )
            .unwrap();
            assert_eq!(
                context_of(&restored).unwrap().stanza_id.as_deref(),
                Some("original")
            );
        }
    }
}

#[test]
fn explicit_replies_require_a_valid_original() {
    let (worker, _, _, _) = worker();
    worker.archive.ensure_chat(PEER, "Fixture").unwrap();
    let unavailable = Err(Refusal::QuoteUnavailable);
    assert!(worker.quote(PEER, None).unwrap().is_none());
    assert_eq!(worker.quote(PEER, Some("")).map(|_| ()), unavailable);
    assert_eq!(worker.quote(PEER, Some("missing")).map(|_| ()), unavailable);
    // A row without its raw protobuf cannot be quoted, unless it is a
    // view-once message (`a_view_once_message_is_quoted_from_its_row`).
    let mut row = own_message("original", 100);
    worker.archive.insert_message(&row, None).unwrap();
    assert_eq!(
        worker.quote(PEER, Some("original")).map(|_| ()),
        unavailable
    );
    // Nor can an unreadable protobuf.
    worker.archive.insert_message(&row, Some(&[0xff])).unwrap();
    assert_eq!(
        worker.quote(PEER, Some("original")).map(|_| ()),
        unavailable
    );
    // A readable original is quoted.
    let original = wa::Message::text("old").encode_to_vec();
    worker
        .archive
        .insert_message(&row, Some(&original))
        .unwrap();
    assert!(worker.quote(PEER, Some("original")).unwrap().is_some());
    // A deleted original is not.
    row.content = Content::Revoked;
    worker
        .archive
        .insert_message(&row, Some(&original))
        .unwrap();
    assert_eq!(
        worker.quote(PEER, Some("original")).map(|_| ()),
        unavailable
    );
}

/// Every command that can send a reply, quoting `quoting` in `PEER`.
#[test]
fn private_reply_quotes_the_group_even_with_a_matching_dm_message_id() {
    let (worker, _, _, _) = worker();
    let group = "12345@g.us";
    worker.archive.ensure_chat(group, "Group fixture").unwrap();
    worker.archive.ensure_chat(PEER, "Sender fixture").unwrap();
    let mut original = own_message("original", 100);
    original.chat = group.into();
    original.sender = PEER.into();
    original.from_me = false;
    original.content = Content::text("Group original");
    worker
        .archive
        .insert_message(
            &original,
            Some(&wa::Message::text("Group original").encode_to_vec()),
        )
        .unwrap();
    worker
        .archive
        .insert_message(
            &own_message("original", 100),
            Some(&wa::Message::text("Unrelated DM").encode_to_vec()),
        )
        .unwrap();
    let target = crate::model::ReplyTarget {
        id: "original".into(),
        chat: Some(group.into()),
    };
    let (context, shown) = worker.quote_target(PEER, Some(&target)).unwrap().unwrap();
    assert_eq!(context.remote_jid.as_deref(), Some(group));
    assert_eq!(context.participant.as_deref(), Some(PEER));
    assert_eq!(context.stanza_id.as_deref(), Some("original"));
    assert_eq!(
        context.quoted_message.as_option().unwrap().text_content(),
        Some("Group original")
    );
    assert_eq!(shown.chat.as_deref(), Some(group));
    let mut reply = wa::Message::text("Private reply");
    attach_quote(&mut reply, Some((context, shown.clone()))).unwrap();
    assert_eq!(
        worker.quoted_of(&reply).unwrap().chat.as_deref(),
        Some(group)
    );
    let mut sent = own_message("private-reply", 101);
    sent.quoted = Some(shown.clone());
    worker
        .archive
        .insert_message(&sent, Some(&reply.encode_to_vec()))
        .unwrap();
    assert_eq!(
        worker
            .archive
            .message(PEER, "private-reply")
            .unwrap()
            .unwrap()
            .quoted,
        Some(shown)
    );
    assert_eq!(
        worker
            .quote_target("someone-else@s.whatsapp.net", Some(&target))
            .map(|_| ()),
        Err(Refusal::QuoteUnavailable)
    );
    original.content = Content::Revoked;
    worker.archive.insert_message(&original, None).unwrap();
    assert_eq!(
        worker.quote_target(PEER, Some(&target)).map(|_| ()),
        Err(Refusal::QuoteUnavailable)
    );
}

/// A picture past its freshness shows while it is looked up again, and
/// stays for a lookup that cannot run.
#[test]
fn an_old_avatar_shows_before_its_lookup() {
    let (mut worker, events, _, _) = worker();
    let path = worker.avatar_file(PEER, false);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"picture").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - AVATAR_FRESH * 2)
        .unwrap();
    worker.fetch_avatar(PEER.to_owned(), false);
    let shown: Vec<_> = events
        .try_iter()
        .filter_map(|event| match event {
            Event::Avatar { path, .. } => Some(path),
            _ => None,
        })
        .collect();
    assert_eq!(shown, [Some(path.clone())]);
    // Offline: the lookup waits, and the picture is not taken back.
    assert!(
        worker
            .pending_avatars
            .contains_key(&(PEER.to_owned(), false))
    );
    // An empty file says there is no picture, old or not.
    std::fs::write(&path, b"").unwrap();
    assert_eq!(last_avatar(&path), None);
}

/// View-once messages are archived without their raw protobuf (#563).
#[test]
fn a_view_once_message_is_quoted_from_its_row() {
    use crate::model::OnceMedia;
    let (worker, _, _, _) = worker();
    worker.archive.ensure_chat(PEER, "Fixture").unwrap();
    for (id, once, summary) in [
        ("photo", Some(OnceMedia::Photo), "View once photo"),
        ("video", Some(OnceMedia::Video), "View once video"),
        ("voice", Some(OnceMedia::Voice), "View once voice message"),
        ("bare", None, "View once message"),
    ] {
        let mut row = own_message(id, 100);
        row.content = Content::PhoneOnly {
            view_once: true,
            live_location: false,
            once,
        };
        worker.archive.insert_message(&row, None).unwrap();
        let (context, shown) = worker.quote(PEER, Some(id)).unwrap().unwrap();
        assert_eq!(context.stanza_id.as_deref(), Some(id));
        assert_eq!(shown.id, id);
        assert_eq!(shown.summary, summary);
        let quoted = context.quoted_message.as_option().expect("a quoted body");
        assert!(quoted.is_view_once(), "{id}");
        let inner = quoted
            .view_once_message_v2
            .as_option()
            .and_then(|wrapper| wrapper.message.as_option())
            .expect("the wrapped kind");
        assert_eq!(
            inner.video_message.is_set(),
            once == Some(OnceMedia::Video),
            "{id}"
        );
        assert_eq!(
            inner.audio_message.is_set(),
            once == Some(OnceMedia::Voice),
            "{id}"
        );
    }
    // Another placeholder without a protobuf stays refused.
    let mut row = own_message("phone-only", 100);
    row.content = Content::PhoneOnly {
        view_once: false,
        live_location: false,
        once: None,
    };
    worker.archive.insert_message(&row, None).unwrap();
    assert_eq!(
        worker.quote(PEER, Some("phone-only")).map(|_| ()),
        Err(Refusal::QuoteUnavailable)
    );
}

#[test]
fn attachments_carry_the_quote_alongside_their_mentions() {
    let (worker, _, _, _) = worker();
    worker.archive.ensure_chat(PEER, "Fixture").unwrap();
    let original = wa::Message::text("Original fixture").encode_to_vec();
    worker
        .archive
        .insert_message(&own_message("original", 100), Some(&original))
        .unwrap();
    let attachments = [
        {
            let mut proto = wa::Message::default();
            proto.image_message = MessageField::some(Default::default());
            proto
        },
        {
            let mut proto = wa::Message::default();
            proto.video_message = MessageField::some(Default::default());
            proto
        },
        {
            let mut proto = wa::Message::default();
            proto.document_message = MessageField::some(Default::default());
            proto
        },
        {
            let mut proto = wa::Message::default();
            proto.audio_message = MessageField::some(Default::default());
            proto
        },
        {
            let mut proto = wa::Message::default();
            proto.sticker_message = MessageField::some(Default::default());
            proto
        },
    ];
    for mut message in attachments {
        let quote = worker.quote(PEER, Some("original")).unwrap();
        let shown = attach_quote(&mut message, quote).unwrap().unwrap();
        assert_eq!(shown.id, "original");
        add_mentions(&mut message, &[PEER.to_owned()]);
        let decoded = wa::Message::decode_from_slice(&message.encode_to_vec()).unwrap();
        let context = context_of(&decoded).unwrap();
        assert_eq!(
            context.stanza_id.as_deref(),
            Some("original"),
            "{decoded:?}"
        );
        assert_eq!(context.mentioned_jid, vec![PEER.to_owned()]);
        assert_eq!(worker.quoted_of(&decoded).unwrap().id, "original");
    }
    // Without a reply, mentions alone still attach, and nothing is quoted.
    let mut plain = {
        let mut proto = wa::Message::default();
        proto.image_message = MessageField::some(Default::default());
        proto
    };
    assert!(attach_quote(&mut plain, None).unwrap().is_none());
    add_mentions(&mut plain, &[PEER.to_owned()]);
    let context = context_of(&plain).unwrap();
    assert_eq!(context.stanza_id, None);
    assert_eq!(context.mentioned_jid, vec![PEER.to_owned()]);
}

#[test]
fn the_phones_read_waits_for_a_message_filed_after_it() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.on_receipt(&receipt(PEER, &["early"], ReceiptType::ReadSelf));
    worker.store_message(incoming("early", 100), None, None);
    assert_eq!(unread(&worker), 0, "the phone had read it");
    worker.store_message(incoming("later", 200), None, None);
    assert_eq!(unread(&worker), 1, "the read covers only its message");
    // The ordinary order still works.
    worker.on_receipt(&receipt(PEER, &["later"], ReceiptType::ReadSelf));
    assert_eq!(unread(&worker), 0);
}

#[test]
fn the_phones_read_waits_for_a_message_from_history() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("new", 300), None, None);
    worker.on_receipt(&receipt(PEER, &["old"], ReceiptType::ReadSelf));
    let parsed = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = PEER.into();
        proto.messages = vec![history_entry(
            PEER,
            "old",
            false,
            None,
            {
                let mut proto = wa::Message::default();
                proto.conversation = Some("hi".into());
                proto
            },
            Vec::new(),
            None,
        )];
        proto
    });
    worker.apply_history(
        ParsedHistory {
            chats: vec![parsed],
            push_names: Vec::new(),
            lids: Vec::new(),
            stickers: Vec::new(),
        },
        true,
    );
    assert_eq!(worker.archive.read_through(PEER).unwrap(), Some(100));
    assert_eq!(unread(&worker), 1, "the newer message stays unread");
}

#[test]
fn an_early_read_under_a_privacy_id_follows_its_phone_number() {
    let (mut worker, _events, _inbox, _wa) = worker();
    // Filed under the phone number, read under the unmapped privacy id.
    worker.store_message(incoming("filed", 100), None, None);
    worker.on_receipt(&receipt(
        PEER_LID,
        &["filed", "later"],
        ReceiptType::ReadSelf,
    ));
    assert_eq!(unread(&worker), 1);
    worker.learn_lid("167650256810092", "4917663430455");
    assert_eq!(unread(&worker), 0, "the mapping applies the waiting read");
    worker.store_message(incoming("later", 200), None, None);
    assert_eq!(unread(&worker), 0, "and keeps the other one waiting");
}

#[test]
fn reactions_wait_for_their_message_and_the_newest_wins() {
    let (mut worker, events, _inbox, _wa) = worker();
    let other = "12025550999@s.whatsapp.net";
    react_to(&mut worker, "photo", PEER, "👍", 2_000);
    react_to(&mut worker, "photo", PEER, "", 3_000);
    react_to(&mut worker, "photo", PEER, "❤️", 1_000);
    react_to(&mut worker, "photo", ME, "😂", 2_000);
    react_to(&mut worker, "photo", other, "🔥", 2_000);
    react_to(&mut worker, "photo", other, "🎉", 4_000);
    while events.try_recv().is_ok() {}
    worker.store_message(incoming("photo", 1), None, None);
    let mut got = reactions(&worker, "photo");
    got.sort();
    let mut want = vec![
        (ME.to_owned(), "😂".to_owned()),
        (other.into(), "🎉".into()),
    ];
    want.sort();
    assert_eq!(got, want, "the removal was newer than both of the peer's");
    let shown = events.try_iter().any(|event| {
        matches!(event, Event::Messages { messages, .. }
            if messages.iter().any(|message| message.reactions.len() == 2))
    });
    assert!(shown, "the filed message carries its reactions");
    // After the message, a reaction applies at once, and so does removal.
    react_to(&mut worker, "photo", PEER, "🙏", 5_000);
    react_to(&mut worker, "photo", ME, "", 5_000);
    let mut got = reactions(&worker, "photo");
    got.sort();
    let mut want = vec![
        (PEER.to_owned(), "🙏".to_owned()),
        (other.into(), "🎉".into()),
    ];
    want.sort();
    assert_eq!(got, want);
}

#[test]
fn an_early_reaction_under_a_privacy_id_reaches_the_phone_number_chat() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let raw = {
        let mut proto = wa::Message::default();
        proto.reaction_message = MessageField::some({
            let mut proto = wa::message::ReactionMessage::default();
            proto.key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.remote_jid = Some(PEER_LID.into());
                proto.from_me = Some(false);
                proto.id = Some("m".into());
                proto
            });
            proto.text = Some("👍".into());
            proto.sender_timestamp_ms = Some(1_000);
            proto
        });
        proto
    };
    let info = MessageInfo {
        source: MessageSource {
            chat: PEER_LID.parse().unwrap(),
            sender: PEER_LID.parse().unwrap(),
            ..Default::default()
        },
        timestamp: whatsapp_rust::wacore::time::from_secs(1).unwrap(),
        ..Default::default()
    };
    worker.ingest(&Arc::new(raw), &info);
    worker.learn_lid("167650256810092", "4917663430455");
    worker.store_message(incoming("m", 1), None, None);
    assert_eq!(reactions(&worker, "m"), [(PEER.into(), "👍".into())]);
}

#[test]
fn an_encrypted_reaction_waits_for_the_secret_of_its_message() {
    let secret = [0x42u8; 32];
    let reactor = "12025550999@s.whatsapp.net";
    let (payload, iv) = whatsapp_rust::wacore::reaction::encrypt_reaction_with_secret(
        "🏆",
        1_700_000_000_123,
        &secret,
        "photo",
        PEER,
        reactor,
    )
    .expect("encrypt");
    let (mut worker, _events, _inbox, _wa) = worker();
    let raw = {
        let mut proto = wa::Message::default();
        proto.enc_reaction_message = MessageField::some({
            let mut proto = wa::message::EncReactionMessage::default();
            proto.target_message_key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.remote_jid = Some(PEER.into());
                proto.from_me = Some(false);
                proto.id = Some("photo".into());
                proto.participant = Some(PEER.into());
                proto
            });
            proto.enc_payload = Some(payload);
            proto.enc_iv = Some(iv.to_vec());
            proto
        });
        proto
    };
    let info = MessageInfo {
        source: MessageSource {
            chat: PEER.parse().unwrap(),
            sender: reactor.parse().unwrap(),
            ..Default::default()
        },
        timestamp: whatsapp_rust::wacore::time::from_secs(20).unwrap(),
        ..Default::default()
    };
    worker.ingest(&Arc::new(raw), &info);
    let parent = {
        let mut proto = wa::Message::default();
        proto.conversation = Some("caption".into());
        proto.message_context_info = MessageField::some({
            let mut proto = wa::MessageContextInfo::default();
            proto.message_secret = Some(secret.to_vec());
            proto
        });
        proto
    };
    worker.store_message(incoming("photo", 10), Some(parent.encode_to_vec()), None);
    assert_eq!(reactions(&worker, "photo"), [(reactor.into(), "🏆".into())]);
}

#[test]
fn a_broadcast_list_message_lands_in_the_senders_chat() {
    let (mut worker, _events, _inbox, _wa) = worker();
    // The list's disappearing timer is not the chat's.
    let mut message = wa::Message::text("Hello fixture");
    assert!(message.set_ephemeral_expiration(86_400));
    worker.ingest(&Arc::new(message), &list_info("m", 100));
    let row = worker.archive.message(PEER, "m").unwrap().expect("filed");
    assert_eq!(row.sender, PEER);
    assert!(!row.from_me);
    assert!(worker.archive.message(LIST, "m").unwrap().is_none());
    assert!(broadcast_chats(&worker).is_empty(), "no list chat is made");
    let chat = worker.archive.chat(PEER).unwrap().expect("the 1:1 chat");
    assert_eq!(chat.kind, ChatKind::Direct);
    assert!(chat.can_send(), "the chat with the sender is not read-only");
    assert_eq!(chat.unread, 1);
    assert_eq!(chat.ephemeral_expiration, None);
    assert_eq!(
        worker.archive.broadcast_list(PEER, "m").unwrap().as_deref(),
        Some(LIST)
    );
}

#[test]
fn edits_and_revokes_of_a_broadcast_list_message_reach_its_row() {
    use wa::message::protocol_message::Type;
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.ingest(
        &Arc::new(wa::Message::text("Hello fixture")),
        &list_info("m", 100),
    );
    worker.ingest(
        &Arc::new(list_protocol(Type::MESSAGE_EDIT, "m")),
        &list_info("edit", 110),
    );
    let row = worker.archive.message(PEER, "m").unwrap().unwrap();
    assert!(row.edited);
    assert_eq!(row.content, Content::text("Edited fixture"));
    worker.ingest(
        &Arc::new(list_protocol(Type::REVOKE, "m")),
        &list_info("revoke", 120),
    );
    let row = worker.archive.message(PEER, "m").unwrap().unwrap();
    assert_eq!(row.content, Content::Revoked);
    assert!(broadcast_chats(&worker).is_empty());
}

#[test]
fn an_unreadable_broadcast_list_message_waits_in_the_senders_chat() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.ingest_undecryptable(
        &list_info("m", 100),
        wa_events::UnavailableType::Unknown,
        wa_events::DecryptFailMode::Show,
    );
    assert!(
        worker
            .archive
            .message(PEER, "m")
            .unwrap()
            .unwrap()
            .content
            .is_placeholder()
    );
    assert!(broadcast_chats(&worker).is_empty());
    worker.ingest(
        &Arc::new(wa::Message::text("Hello fixture")),
        &list_info("m", 100),
    );
    assert_eq!(
        worker.archive.message(PEER, "m").unwrap().unwrap().content,
        Content::text("Hello fixture")
    );
}

#[test]
fn our_phones_read_of_a_broadcast_list_message_reads_the_senders_chat() {
    for read_first in [false, true] {
        let (mut worker, _events, _inbox, _wa) = worker();
        let read = receipt(LIST, &["m"], ReceiptType::ReadSelf);
        if read_first {
            // Offline, the read can come before its message.
            worker.on_receipt(&read);
        }
        worker.ingest(
            &Arc::new(wa::Message::text("Hello fixture")),
            &list_info("m", 100),
        );
        if !read_first {
            assert_eq!(worker.archive.chat(PEER).unwrap().unwrap().unread, 1);
            worker.on_receipt(&read);
        }
        assert_eq!(
            worker.archive.chat(PEER).unwrap().unwrap().unread,
            0,
            "read first: {read_first}"
        );
        assert_eq!(worker.archive.read_through(PEER).unwrap(), Some(100));
        assert!(broadcast_chats(&worker).is_empty());
    }
}
