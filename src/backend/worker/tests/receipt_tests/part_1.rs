use super::*;


#[test]
fn cached_empty_subjects_are_recovered_and_permanent_failures_stop() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let chat = "fixture@g.us";
    worker.archive.ensure_chat(chat, "Group").unwrap();
    worker
        .archive
        .set_group_info(chat, Some("old"), &[PEER.into()], false)
        .unwrap();
    worker.archive.rename_chat(chat, "").unwrap();
    worker.request_group_info(chat, false);
    assert_eq!(worker.group_info_queue.pop_front().as_deref(), Some(chat));
    worker.handle_failed_group(chat.into(), true);
    worker.request_group_info(chat, false);
    assert!(worker.group_info_queue.is_empty());
}

#[test]
fn old_groups_without_a_description_refresh_metadata() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let group = "fixture@g.us";
    worker.archive.ensure_chat(group, "Fixture").unwrap();
    worker
        .archive
        .set_group_info(group, Some("Fixture"), &[PEER.into()], false)
        .unwrap();
    worker
        .archive
        .set_group_rights(group, false, false)
        .unwrap();
    worker.request_group_info(group, false);
    assert_eq!(
        worker.group_info_queue.front().map(String::as_str),
        Some(group)
    );
}

#[test]
fn refused_group_edits_are_told_from_failures() {
    assert!(group_edit_refused(
        "received a server error response: code=403, text='forbidden'"
    ));
    assert!(group_edit_refused(
        "received a server error response: code=401, text='not-authorized'"
    ));
    assert!(!group_edit_refused("IQ request timed out"));
    assert!(!group_edit_refused(
        "received a server error response: code=500, text='internal-server-error'"
    ));
}

/// Pictures are cropped to their centred square and scaled down to the
/// size WhatsApp uses; smaller ones keep their size.
#[test]
fn group_photos_are_centre_cropped_squares_of_at_most_640_pixels() {
    let wide = image::RgbImage::from_fn(1600, 1000, |x, _| {
        // The centre is green, the sides that the crop drops are red.
        if (300..1300).contains(&x) {
            image::Rgb([0, 200, 0])
        } else {
            image::Rgb([200, 0, 0])
        }
    });
    let jpeg = square_picture_jpeg(&image::DynamicImage::ImageRgb8(wide)).unwrap();
    let decoded = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg)
        .unwrap()
        .to_rgb8();
    assert_eq!(decoded.dimensions(), (640, 640));
    for x in [2, 320, 637] {
        let pixel = decoded.get_pixel(x, 320);
        assert!(
            pixel[1] > 150 && pixel[0] < 60,
            "only the centre is kept: {pixel:?}"
        );
    }
    let small = image::DynamicImage::ImageRgb8(image::RgbImage::new(300, 200));
    let jpeg = square_picture_jpeg(&small).unwrap();
    let decoded = image::load_from_memory(&jpeg).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (200, 200));
}

/// Creates a test worker with an in-memory archive and open channels.
#[test]
fn group_questions_wait_in_line() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker
        .archive
        .ensure_chat("1-1@g.us", "Group")
        .expect("chat");
    worker
        .archive
        .ensure_chat("2-2@g.us", "Group")
        .expect("chat");
    worker.request_group_info("1-1@g.us", false);
    worker.request_group_info("2-2@g.us", false);
    worker.request_group_info("1-1@g.us", false);
    assert_eq!(worker.group_info_queue.len(), 2, "asked once each");
    // Forced requests go to the front.
    worker.request_group_info("1-1@g.us", true);
    assert_eq!(
        worker.group_info_queue.front().map(String::as_str),
        Some("1-1@g.us")
    );
    // Without a client, processing schedules a retry.
    worker.pump_group_info();
    assert!(worker.group_info_queue.is_empty() || worker.group_info_retry.len() >= 2);
    // Permanent failures are not requeued.
    worker.group_info_retry.clear();
    worker.handle_failed_group("gone@g.us".to_owned(), true);
    assert!(worker.group_info_retry.is_empty());
    // Retry transient failures after their delay.
    worker.handle_failed_group("busy@g.us".to_owned(), false);
    assert_eq!(worker.group_info_retry.len(), 1);
    assert_eq!(worker.group_info_tries.get("busy@g.us"), Some(&1));
}

#[test]
fn a_serial_forward_starts_the_next_job_on_the_running_one_ack() {
    let mut queue = ForwardQueue::new();
    assert!(queue.push(Vec::new()).is_none());

    let first = queue.push(vec![("only".into(), 7)]).expect("first job");
    assert_eq!(first, ("only".to_owned(), 7));
    assert!(matches!(queue.ack("only"), ForwardStep::Finished));
    assert!(queue.current.is_none());

    let first = queue
        .push(vec![("a".into(), 1), ("b".into(), 2), ("c".into(), 3)])
        .expect("first job");
    assert_eq!(first, ("a".to_owned(), 1));
    // A second batch waits behind the running one, in order.
    assert!(queue.push(vec![("d".into(), 4)]).is_none());
    assert!(matches!(queue.ack("other"), ForwardStep::Ignore));
    assert_eq!(queue.current.as_deref(), Some("a"));

    let ForwardStep::Next { id, payload } = queue.ack("a") else {
        panic!("the running job's ack starts the next one");
    };
    assert_eq!((id.as_str(), payload), ("b", 2));
    // A failed send reports the same ack; a stall would leave current as b.
    let ForwardStep::Next { id, payload } = queue.ack("b") else {
        panic!("a failed send still starts the next job");
    };
    assert_eq!((id.as_str(), payload), ("c", 3));
    let ForwardStep::Next { id, payload } = queue.ack("c") else {
        panic!("the batch queued behind it follows");
    };
    assert_eq!((id.as_str(), payload), ("d", 4));
    assert!(matches!(queue.ack("d"), ForwardStep::Finished));
    assert!(queue.current.is_none());
    assert!(queue.remaining.is_empty());
}

/// A locked chat takes what is written in it, but never a forward.
#[test]
fn locked_chats_accept_sends_but_not_forwards() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.privacy_ready = true;
    worker
        .archive
        .upsert_chat(&Chat::new(PEER.to_owned(), "Fixture".to_owned()))
        .unwrap();
    worker.archive.set_locked(PEER, true).unwrap();
    assert!(worker.destination_writable(PEER));
    assert!(!worker.forward_writable(PEER));
}

/// A later lock, departure, or privacy reset prevents a queued send and
/// leaves an explicit failure, without blocking other authorized recipients.
#[test]
fn queued_forwards_recheck_destination_authority_before_starting() {
    for unavailable in ["locked", "left", "read-only", "privacy"] {
        let (mut worker, _events, _inbox, _wa) = worker();
        worker.privacy_ready = true;
        let chat = Chat::new(PEER.to_owned(), "Fixture".to_owned());
        worker.archive.upsert_chat(&chat).unwrap();
        let mut queue = ForwardQueue::new();
        let payload = || (PEER.to_owned(), Jid::pn(PEER), wa::Message::default(), None);
        queue
            .push(vec![
                ("running".to_owned(), payload()),
                ("queued".to_owned(), payload()),
            ])
            .unwrap();
        worker.forward_queue = Some(queue);
        worker.store_message(
            Message {
                status: Delivery::Pending,
                ..own_message("queued", 1)
            },
            None,
            None,
        );
        match unavailable {
            "locked" => worker.archive.set_locked(PEER, true).unwrap(),
            "left" => worker.archive.set_left(PEER, true).unwrap(),
            "read-only" => worker
                .archive
                .set_group_info(PEER, None, &[], true)
                .unwrap(),
            _ => worker.privacy_ready = false,
        }
        assert!(
            worker.next_writable_forward("running").is_none(),
            "{unavailable}"
        );
        assert!(worker.forward_queue.is_none());
        assert_eq!(
            worker
                .archive
                .message(PEER, "queued")
                .unwrap()
                .unwrap()
                .status,
            Delivery::Failed
        );
    }
    let (mut worker, events, _inbox, _wa) = worker();
    worker.privacy_ready = true;
    let mut queue = ForwardQueue::new();
    let blocked = "blocked@s.whatsapp.net".to_owned();
    let chat = Chat::new(blocked.clone(), "Fixture".to_owned());
    worker.archive.upsert_chat(&chat).unwrap();
    worker.archive.set_locked(&blocked, true).unwrap();
    queue
        .push(vec![
            (
                "running".to_owned(),
                (PEER.to_owned(), Jid::pn(PEER), wa::Message::default(), None),
            ),
            (
                "blocked".to_owned(),
                (
                    blocked.clone(),
                    Jid::pn(&blocked),
                    wa::Message::default(),
                    None,
                ),
            ),
            (
                "blocked-second".to_owned(),
                (
                    blocked.clone(),
                    Jid::pn(&blocked),
                    wa::Message::default(),
                    None,
                ),
            ),
            (
                "allowed".to_owned(),
                (PEER.to_owned(), Jid::pn(PEER), wa::Message::default(), None),
            ),
        ])
        .unwrap();
    worker.forward_queue = Some(queue);
    let (id, job) = worker
        .next_writable_forward("running")
        .expect("the next authorized recipient");
    assert_eq!(id, "allowed");
    assert_eq!(job.0, PEER);
    let errors = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| matches!(event, Event::Error(reason) if reason == "This conversation is read-only in WhatsappBro"))
        .count();
    assert_eq!(errors, 1, "skipped jobs report one error per advance");
    assert_eq!(
        worker.forward_queue.as_ref().unwrap().current.as_deref(),
        Some("allowed")
    );
}

/// WhatsApp lets a message forwarded many times go to one chat at a time,
/// judged from the score in the archived protobuf.
#[test]
fn the_forwarding_limit_follows_the_forwarding_score() {
    let (worker, _events, _inbox, _wa) = worker();
    store_forwarded(&worker, "plain", None);
    store_forwarded(&worker, "twice", Some(4));
    store_forwarded(&worker, "many", Some(5));
    store_forwarded(&worker, "sentinel", Some(127));
    let limit = |ids: &[&str]| {
        worker.forward_limit(
            PEER,
            &ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>(),
        )
    };
    assert_eq!(limit(&["plain"]), 5);
    assert_eq!(limit(&["twice"]), 5);
    assert_eq!(limit(&["missing"]), 5);
    assert_eq!(limit(&["many"]), 1);
    assert_eq!(limit(&["sentinel"]), 1);
    assert_eq!(
        limit(&["plain", "sentinel"]),
        1,
        "one such message is enough"
    );
}

/// View-once photos filed as attachments before they were recognised
/// become the placeholder; ordinary photos and any file already on disk
/// stay as they are.
#[test]
fn archived_view_once_media_becomes_the_placeholder() {
    let (mut worker, _events, _commands, _wa) = worker();
    worker.archive.ensure_chat(PEER, "Demo").unwrap();
    let image = |view_once| {
        let mut proto = wa::Message::default();
        proto.image_message = MessageField::some({
            let mut proto = wa::message::ImageMessage::default();
            proto.mimetype = Some("image/jpeg".into());
            proto.view_once = view_once;
            proto
        });
        proto
    };
    let once = image(Some(true));
    let plain = image(None);
    for (id, raw, path) in [
        ("once", &once, None),
        ("once-on-disk", &once, Some("/fixture/once.jpg")),
        ("plain", &plain, None),
    ] {
        let mut message = own_message(id, 1);
        let Some(Content::Image {
            mut media, caption, ..
        }) = classify_base(raw.get_base_message())
        else {
            panic!("not an image");
        };
        media.path = path.map(std::path::PathBuf::from);
        // Filed as an ordinary photo, before view once was recognised.
        message.content = Content::Image {
            caption,
            media,
            motion: None,
        };
        worker
            .archive
            .insert_message(&message, Some(&raw.encode_to_vec()))
            .unwrap();
    }
    worker.backfill_view_once();
    let stored = |id: &str| worker.archive.message(PEER, id).unwrap().unwrap().content;
    assert_eq!(
        stored("once"),
        Content::PhoneOnly {
            view_once: true,
            live_location: false,
            once: Some(crate::model::OnceMedia::Photo),
        }
    );
    assert!(matches!(stored("once-on-disk"), Content::Image { .. }));
    assert!(matches!(stored("plain"), Content::Image { .. }));
    assert_eq!(
        worker.archive.meta("view_once_media").unwrap().as_deref(),
        Some("1")
    );
}

#[test]
fn archived_round_videos_become_notes_and_keep_their_rows() {
    let (mut worker, _events, _commands, _wa) = worker();
    worker.archive.ensure_chat(PEER, "Demo").unwrap();
    let clip = {
        let mut proto = wa::message::VideoMessage::default();
        proto.mimetype = Some("video/mp4".into());
        proto
    };
    let round = {
        let mut proto = wa::Message::default();
        proto.ptv_message = MessageField::some(clip.clone());
        proto
    };
    let plain = {
        let mut proto = wa::Message::default();
        proto.video_message = MessageField::some(clip);
        proto
    };
    for (id, raw) in [("round", &round), ("plain", &plain)] {
        let mut message = own_message(id, 1);
        let Some(Content::Video {
            mut media,
            seconds,
            gif,
            ..
        }) = classify(raw)
        else {
            panic!("not a video");
        };
        media.path = Some(std::path::PathBuf::from("/fixture/clip.mp4"));
        // Filed before round videos were told apart.
        message.content = Content::Video {
            caption: None,
            media,
            seconds,
            gif,
            note: false,
        };
        worker
            .archive
            .insert_message(&message, Some(&raw.encode_to_vec()))
            .unwrap();
    }
    worker.backfill_video_notes();
    let stored = |id: &str| worker.archive.message(PEER, id).unwrap().unwrap().content;
    match stored("round") {
        Content::Video { note, media, .. } => {
            assert!(note);
            assert_eq!(
                media.path,
                Some(std::path::PathBuf::from("/fixture/clip.mp4"))
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(
        stored("plain"),
        Content::Video { note: false, .. }
    ));
    assert_eq!(
        worker.archive.meta("video_notes").unwrap().as_deref(),
        Some("1")
    );
}

#[test]
fn group_checks_wait_for_every_recipient_and_do_not_read_earlier_messages() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let group = "123-456@g.us";
    let other = "12025550123@s.whatsapp.net";
    worker.archive.ensure_chat(group, "Group").unwrap();
    worker
        .archive
        .set_group_info(
            group,
            None,
            &[ME.into(), PEER_LID.into(), other.into()],
            false,
        )
        .unwrap();
    for (id, timestamp) in [("old", 100), ("new", 200)] {
        worker.store_message(
            Message {
                chat: group.into(),
                ..own_message(id, timestamp)
            },
            None,
            None,
        );
        assert!(worker.save_group_recipients(
            group,
            id,
            &[ME.into(), PEER_LID.into(), other.into()]
        ));
    }
    let send = |worker: &mut Worker, sender: &str, kind| {
        let mut receipt = receipt(group, &["new"], kind);
        receipt.source.sender = sender.parse().unwrap();
        receipt.source.is_group = true;
        worker.on_receipt(&receipt);
    };
    let status =
        |worker: &Worker, id| worker.archive.message(group, id).unwrap().unwrap().status;
    send(&mut worker, PEER_LID, ReceiptType::Read);
    send(&mut worker, ME, ReceiptType::Read);
    send(&mut worker, "12025550999@s.whatsapp.net", ReceiptType::Read);
    assert_eq!(status(&worker, "new"), Delivery::Sent);
    // A new alias or device is not another reader. Learning a mapping after
    // the first receipt must also merge its saved audience entry.
    worker.learn_lid("167650256810092", "4917663430455");
    send(&mut worker, PEER, ReceiptType::Read);
    send(
        &mut worker,
        "4917663430455:2@s.whatsapp.net",
        ReceiptType::Read,
    );
    assert_eq!(status(&worker, "new"), Delivery::Sent);
    send(&mut worker, other, ReceiptType::Delivered);
    assert_eq!(status(&worker, "new"), Delivery::Delivered);
    // Departures and joins do not rewrite the message's original audience.
    worker
        .archive
        .set_group_info(group, None, &[ME.into(), PEER.into()], false)
        .unwrap();
    send(&mut worker, PEER, ReceiptType::Read);
    assert_eq!(status(&worker, "new"), Delivery::Delivered);
    send(&mut worker, other, ReceiptType::Read);
    assert_eq!(status(&worker, "new"), Delivery::Read);
    assert_eq!(status(&worker, "old"), Delivery::Sent);
    send(&mut worker, PEER, ReceiptType::Delivered);
    assert_eq!(status(&worker, "new"), Delivery::Read);
}

#[test]
fn receipts_that_outrun_a_message_sent_elsewhere_still_move_its_ticks() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let now = crate::util::now();
    worker.store_message(own_message("before", now - 60), None, None);
    worker
        .archive
        .set_status(PEER, "before", Delivery::Delivered, now - 50)
        .unwrap();
    worker.on_receipt(&receipt(PEER, &["phone"], ReceiptType::Delivered));
    worker.on_receipt(&receipt(PEER, &["phone"], ReceiptType::Read));
    let (message, info) = sent_elsewhere(PEER, "phone", now);
    worker.ingest(&message, &info);
    let stored = worker.archive.message(PEER, "phone").unwrap().unwrap();
    assert_eq!(stored.status, Delivery::Read);
    assert!(stored.read_at.is_some() && stored.delivered_at.is_some());
    // As with a live read receipt, the earlier message was read too.
    assert_eq!(
        worker
            .archive
            .message(PEER, "before")
            .unwrap()
            .unwrap()
            .status,
        Delivery::Read
    );
}

#[test]
fn history_keeps_ephemeral_metadata() {
    let parsed = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = PEER.into();
        proto.ephemeral_expiration = Some(7_776_000);
        proto.ephemeral_setting_timestamp = Some(1_700_000_000);
        proto
    });

    assert_eq!(parsed.ephemeral_expiration, Some(7_776_000));
    assert_eq!(parsed.ephemeral_setting_timestamp, Some(1_700_000_000));
}

#[test]
fn pin_action_reads_the_target_and_unpin_type() {
    let pin = target_pin();
    assert_eq!(
        pin_action(&pin, 604_800),
        Some(("target".into(), true, 604_800))
    );
    let mut unpin = pin;
    unpin.r#type = Some(wa::message::pin_in_chat_message::Type::UnpinForAll);
    assert_eq!(pin_action(&unpin, 0), Some(("target".into(), false, 0)));
}

#[test]
fn history_reads_a_pin_without_showing_it_as_a_message() {
    let message = {
        let mut proto = wa::Message::default();
        proto.pin_in_chat_message = MessageField::some(target_pin());
        proto.message_context_info = MessageField::some({
            let mut proto = wa::MessageContextInfo::default();
            proto.message_add_on_duration_in_secs = Some(604_800);
            proto
        });
        proto
    };
    let parsed = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = PEER.into();
        proto.messages = vec![history_entry(
            PEER,
            "pin",
            true,
            None,
            message,
            Vec::new(),
            None,
        )];
        proto
    });
    assert!(
        parsed.messages.is_empty(),
        "a pin is not a message of its own"
    );
    assert_eq!(parsed.pins.len(), 1);
    assert_eq!(parsed.pins[0].target, "target");
    assert!(parsed.pins[0].pinned);
    assert_eq!(parsed.pins[0].duration_secs, 604_800);
    assert!(
        parsed.pins[0].pinner.by_me,
        "the notice says who pinned it, and this one is ours"
    );
}

#[test]
fn reaction_emoji_prefers_text_then_grouping_key() {
    assert_eq!(
        reaction_emoji(Some("🏆"), Some("👍")).as_deref(),
        Some("🏆")
    );
    assert_eq!(reaction_emoji(Some(""), Some("🏆")).as_deref(), Some("🏆"));
    assert_eq!(reaction_emoji(None, Some("🏆")).as_deref(), Some("🏆"));
    assert_eq!(reaction_emoji(Some("  "), None), None);
}

#[test]
fn history_applies_a_standalone_custom_reaction_from_another_sender() {
    let group = "123-456@g.us";
    let reactor = "12025550999@s.whatsapp.net";
    let parsed = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = group.into();
        proto.messages = vec![
            history_entry(
                group,
                "photo",
                false,
                Some(PEER),
                {
                    let mut proto = wa::Message::default();
                    proto.conversation = Some("caption".into());
                    proto
                },
                Vec::new(),
                None,
            ),
            history_entry(
                group,
                "react",
                false,
                Some(reactor),
                {
                    let mut proto = wa::Message::default();
                    proto.reaction_message = MessageField::some({
                        let mut proto = wa::message::ReactionMessage::default();
                        proto.key = MessageField::some({
                            let mut proto = wa::MessageKey::default();
                            proto.remote_jid = Some(group.into());
                            proto.from_me = Some(false);
                            proto.id = Some("photo".into());
                            proto.participant = Some(PEER.into());
                            proto
                        });
                        proto.text = Some("🏆".into());
                        proto
                    });
                    proto
                },
                Vec::new(),
                None,
            ),
        ];
        proto
    });
    assert!(parsed.messages.iter().all(|message| message.id != "react"));
    assert_eq!(parsed.reactions.len(), 1);
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.apply_history(
        ParsedHistory {
            chats: vec![parsed],
            push_names: Vec::new(),
            lids: Vec::new(),
            stickers: Vec::new(),
        },
        true,
    );
    let stored = worker
        .archive
        .message(group, "photo")
        .unwrap()
        .expect("parent");
    assert_eq!(stored.reactions.len(), 1);
    assert_eq!(stored.reactions[0].emoji, "🏆");
    assert!(!stored.reactions[0].from_me);
    assert_eq!(stored.reactions[0].sender, reactor);
}

#[test]
fn history_diagnostics_describe_edit_snapshots_without_personal_data() {
    let edit = {
        let mut proto = wa::Message::default();
        proto.protocol_message = MessageField::some({
            let mut proto = wa::message::ProtocolMessage::default();
            proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
            proto.key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.id = Some("private-parent-id".into());
                proto
            });
            proto.edited_message =
                MessageField::some(wa::Message::text("Private fixture body"));
            proto
        });
        proto
    };
    let mut absent = history_entry(
        PEER,
        "private-missing-id",
        false,
        None,
        wa::Message::default(),
        Vec::new(),
        None,
    );
    let absent_info = absent.message.as_option_mut().unwrap();
    absent_info.message = MessageField::none();
    absent_info.message_stub_type = Some(wa::web_message_info::StubType::CIPHERTEXT);
    let parsed = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = PEER.into();
        proto.messages = vec![
            history_entry(PEER, "private-edit-id", false, None, edit, Vec::new(), None),
            history_entry(
                PEER,
                "private-visible-id",
                false,
                None,
                wa::Message::text("Private fixture body"),
                Vec::new(),
                None,
            ),
            absent,
        ];
        proto
    });
    assert_eq!(parsed.diagnostics.entries, 3);
    assert_eq!(parsed.diagnostics.rekeyed_edit_snapshots, 1);
    assert_eq!(parsed.diagnostics.edit_snapshots, 1);
    assert_eq!(parsed.diagnostics.missing_body, 1);
    assert_eq!(parsed.diagnostics.ciphertext_stubs, 1);
    assert_eq!(parsed.messages.len(), 2);
    let report = format!("{:?}", parsed.diagnostics);
    assert!(!report.contains("private-"));
    assert!(!report.contains("Private fixture body"));
    assert!(!report.contains(PEER));
}

#[test]
fn history_fidelity_keeps_the_phones_order_within_one_second() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let entries = [("third", 3), ("first", 1), ("second", 2)]
        .into_iter()
        .map(|(id, order)| {
            let mut entry = history_entry(
                PEER,
                id,
                false,
                None,
                wa::Message::text(id),
                Vec::new(),
                None,
            );
            entry.msg_order_id = Some(order);
            entry
        })
        .collect();
    file_history_entries(&mut worker, entries);
    let messages = worker.archive.messages(PEER, None, 10).unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|message| message.id.as_str())
            .collect::<Vec<_>>(),
        ["first", "second", "third"],
    );
}

#[test]
fn history_fidelity_keeps_an_edited_reply_snapshot() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let edited = wa::Message::text_with_context("Updated fixture reply", {
        let mut proto = wa::ContextInfo::default();
        proto.stanza_id = Some("quoted-fixture".into());
        proto.participant = Some(PEER.into());
        proto.quoted_message = MessageField::some(wa::Message::text("Original fixture"));
        proto
    });
    let raw = {
        let mut proto = wa::Message::default();
        proto.message_context_info = MessageField::some({
            let mut proto = wa::MessageContextInfo::default();
            proto.message_secret = Some(vec![7; 32]);
            proto
        });
        proto.protocol_message = MessageField::some({
            let mut proto = wa::message::ProtocolMessage::default();
            proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
            proto.key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.id = Some("edited-reply".into());
                proto.remote_jid = Some(PEER.into());
                proto.from_me = Some(false);
                proto
            });
            proto.edited_message = MessageField::some(edited);
            proto.timestamp_ms = Some(110_000);
            proto
        });
        proto
    };
    file_history_entries(
        &mut worker,
        vec![history_entry(
            PEER,
            "edited-reply",
            false,
            None,
            raw,
            Vec::new(),
            None,
        )],
    );
    let message = worker
        .archive
        .message(PEER, "edited-reply")
        .unwrap()
        .expect("an edited history row is a message, not disposable protocol traffic");
    assert_eq!(message.content, Content::text("Updated fixture reply"));
    assert_eq!(message.timestamp, 100, "keep the original send time");
    assert!(message.edited);
    let raw = worker.archive.raw(PEER, "edited-reply").unwrap().unwrap();
    let raw = wa::Message::decode_from_slice(&raw).unwrap();
    assert_eq!(classify(&raw), Some(Content::text("Updated fixture reply")));
    assert_eq!(
        raw.message_context_info.as_option().unwrap().message_secret,
        Some(vec![7; 32])
    );
    assert_eq!(message.quoted.unwrap().id, "quoted-fixture");
}

#[test]
fn history_fidelity_keeps_edit_wrappers_and_view_once_restrictions() {
    let edited = {
        let mut proto = wa::Message::default();
        proto.edited_message = MessageField::some({
            let mut proto = wa::message::FutureProofMessage::default();
            proto.message = MessageField::some(wa::Message::text("Updated fixture"));
            proto
        });
        proto
    };
    let protected = {
        let mut proto = wa::Message::default();
        proto.view_once_message_v2 = MessageField::some({
            let mut proto = wa::message::FutureProofMessage::default();
            proto.message = MessageField::some({
                let mut proto = wa::Message::default();
                proto.protocol_message = MessageField::some({
                    let mut proto = wa::message::ProtocolMessage::default();
                    proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
                    proto.key = MessageField::some({
                        let mut proto = wa::MessageKey::default();
                        proto.id = Some("protected".into());
                        proto
                    });
                    proto.edited_message = MessageField::some({
                        let mut proto = wa::Message::default();
                        proto.image_message = MessageField::some({
                            let mut proto = wa::message::ImageMessage::default();
                            proto.caption = Some("Updated fixture caption".into());
                            proto
                        });
                        proto
                    });
                    proto
                });
                proto
            });
            proto
        });
        proto
    };
    let (mut worker, _events, _inbox, _wa) = worker();
    file_history_entries(
        &mut worker,
        vec![
            history_entry(PEER, "wrapped", false, None, edited, Vec::new(), None),
            history_entry(PEER, "protected", false, None, protected, Vec::new(), None),
        ],
    );
    let wrapped = worker.archive.message(PEER, "wrapped").unwrap().unwrap();
    assert!(wrapped.edited);
    assert_eq!(wrapped.content, Content::text("Updated fixture"));
    let protected = worker.archive.message(PEER, "protected").unwrap().unwrap();
    assert!(matches!(
        protected.content,
        Content::PhoneOnly {
            view_once: true,
            ..
        }
    ));
    let raw = worker.archive.raw(PEER, "protected").unwrap().unwrap();
    assert!(wa::Message::decode_from_slice(&raw).unwrap().is_view_once());
}

#[test]
fn history_fidelity_replay_keeps_existing_edits_and_revokes() {
    let (mut worker, _events, _inbox, _wa) = worker();
    for (id, content, edited) in [
        ("edited", Content::text("Updated fixture"), true),
        ("revoked", Content::Revoked, false),
    ] {
        let entry = || {
            history_entry(
                PEER,
                id,
                false,
                None,
                wa::Message::text("Original fixture"),
                Vec::new(),
                None,
            )
        };
        file_history_entries(&mut worker, vec![entry()]);
        worker
            .archive
            .set_content(PEER, id, &content, edited)
            .unwrap();
        let raw = worker.archive.raw(PEER, id).unwrap();
        let mut replay = entry();
        replay.msg_order_id = Some(42);
        file_history_entries(&mut worker, vec![replay]);
        let stored = worker.archive.message(PEER, id).unwrap().unwrap();
        assert_eq!(stored.content, content);
        assert_eq!(stored.edited, edited);
        assert_eq!(stored.history_order, Some(42));
        assert_eq!(worker.archive.raw(PEER, id).unwrap(), raw);
    }
}

#[test]
fn mention_backfill_keeps_edited_bodies_mentions_and_media_paths() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let group = "123-456@g.us";
    let member = "12025550123@s.whatsapp.net";
    let original = || {
        wa::Message::text_with_context("Original @all", {
            let mut proto = wa::ContextInfo::default();
            proto.non_jid_mentions = Some(1);
            proto
        })
    };
    let image = {
        let mut proto = wa::Message::default();
        proto.image_message = MessageField::some({
            let mut proto = wa::message::ImageMessage::default();
            proto.caption = Some("Original @all".into());
            proto.mimetype = Some("image/jpeg".into());
            proto.context_info = MessageField::some({
                let mut proto = wa::ContextInfo::default();
                proto.non_jid_mentions = Some(1);
                proto
            });
            proto
        });
        proto
    };
    file_history_entries_for(
        &mut worker,
        group,
        vec![
            history_entry(
                group,
                "plain",
                false,
                Some(member),
                original(),
                vec![],
                None,
            ),
            history_entry(
                group,
                "edited-text",
                false,
                Some(member),
                original(),
                vec![],
                None,
            ),
            history_entry(
                group,
                "edited-image",
                false,
                Some(member),
                image,
                vec![],
                None,
            ),
        ],
    );
    let plain = worker.archive.message(group, "plain").unwrap().unwrap();
    worker
        .archive
        .set_derived(group, "plain", &plain.content, &[], None, false)
        .unwrap();
    let current_mentions = [MentionRef {
        user: "12025550123".into(),
        id: member.into(),
    }];
    worker
        .archive
        .set_edited_content(
            group,
            "edited-text",
            &Content::text("Corrected @12025550123"),
            &current_mentions,
        )
        .unwrap();
    let path = std::path::Path::new("/synthetic/edited-image.jpg");
    worker
        .archive
        .set_media_path(group, "edited-image", path)
        .unwrap();
    let mut edited_image = worker
        .archive
        .message(group, "edited-image")
        .unwrap()
        .unwrap()
        .content;
    if let Content::Image { caption, .. } = &mut edited_image {
        *caption = Some("Corrected caption".into());
    } else {
        panic!("image fixture was not classified");
    }
    worker
        .archive
        .set_edited_content(group, "edited-image", &edited_image, &current_mentions)
        .unwrap();
    worker.archive.set_meta("derived", "3").unwrap();

    worker.backfill();

    let plain = worker.archive.message(group, "plain").unwrap().unwrap();
    assert_eq!(plain.mentions, vec![crate::mentions::everyone_ref()]);
    let text = worker
        .archive
        .message(group, "edited-text")
        .unwrap()
        .unwrap();
    assert_eq!(text.content, Content::text("Corrected @12025550123"));
    assert_eq!(text.mentions, current_mentions);
    assert!(text.edited);
    let image = worker
        .archive
        .message(group, "edited-image")
        .unwrap()
        .unwrap();
    assert_eq!(image.content, edited_image);
    assert_eq!(image.mentions, current_mentions);
    assert!(image.edited);
    assert_eq!(
        worker.archive.meta("derived").unwrap().as_deref(),
        Some("4")
    );
}

#[test]
fn live_edits_replace_everyone_and_participant_mentions() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let group = "123-456@g.us";
    let sender = "12025550123@s.whatsapp.net";
    let member = "12025550999@s.whatsapp.net";
    file_history_entries_for(
        &mut worker,
        group,
        vec![history_entry(
            group,
            "target",
            false,
            Some(sender),
            wa::Message::text("Original"),
            vec![],
            None,
        )],
    );
    let ingest_edit = |worker: &mut Worker, body: wa::Message| {
        let edit = Arc::new({
            let mut proto = wa::Message::default();
            proto.protocol_message = MessageField::some({
                let mut proto = wa::message::ProtocolMessage::default();
                proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
                proto.key = MessageField::some({
                    let mut proto = wa::MessageKey::default();
                    proto.id = Some("target".into());
                    proto
                });
                proto.edited_message = MessageField::some(body);
                proto
            });
            proto
        });
        let info = MessageInfo {
            id: "edit-event".into(),
            source: MessageSource {
                chat: group.parse().unwrap(),
                sender: sender.parse().unwrap(),
                is_group: true,
                ..Default::default()
            },
            timestamp: whatsapp_rust::wacore::time::from_secs(120).unwrap(),
            ..Default::default()
        };
        worker.ingest(&edit, &info);
    };
    ingest_edit(&mut worker, {
        let mut proto = wa::Message::default();
        proto.ephemeral_message = MessageField::some({
            let mut proto = wa::message::FutureProofMessage::default();
            proto.message = MessageField::some(wa::Message::text_with_context(
                "Edited @all @12025550999",
                {
                    let mut proto = wa::ContextInfo::default();
                    proto.non_jid_mentions = Some(1);
                    proto.mentioned_jid = vec![member.into()];
                    proto
                },
            ));
            proto
        });
        proto
    });
    let updated = worker.archive.message(group, "target").unwrap().unwrap();
    assert_eq!(updated.content, Content::text("Edited @all @12025550999"));
    assert_eq!(
        updated.mentions,
        vec![
            MentionRef {
                user: "12025550999".into(),
                id: member.into(),
            },
            crate::mentions::everyone_ref(),
        ]
    );
    ingest_edit(&mut worker, wa::Message::text("No mentions now"));
    let updated = worker.archive.message(group, "target").unwrap().unwrap();
    assert_eq!(updated.content, Content::text("No mentions now"));
    assert!(updated.mentions.is_empty());
    assert!(updated.edited);

    let original_image = {
        let mut proto = wa::Message::default();
        proto.image_message = MessageField::some({
            let mut proto = wa::message::ImageMessage::default();
            proto.caption = Some("Original caption".into());
            proto.mimetype = Some("image/jpeg".into());
            proto
        });
        proto
    };
    file_history_entries_for(
        &mut worker,
        group,
        vec![history_entry(
            group,
            "image-target",
            false,
            Some(sender),
            original_image,
            vec![],
            None,
        )],
    );
    let path = std::path::Path::new("/synthetic/live-edit.jpg");
    worker
        .archive
        .set_media_path(group, "image-target", path)
        .unwrap();
    let edited_image = Arc::new({
        let mut proto = wa::Message::default();
        proto.protocol_message = MessageField::some({
            let mut proto = wa::message::ProtocolMessage::default();
            proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
            proto.key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.id = Some("image-target".into());
                proto
            });
            proto.edited_message = MessageField::some({
                let mut proto = wa::Message::default();
                proto.image_message = MessageField::some({
                    let mut proto = wa::message::ImageMessage::default();
                    proto.caption = Some("Caption @all".into());
                    proto.mimetype = Some("image/jpeg".into());
                    proto.context_info = MessageField::some({
                        let mut proto = wa::ContextInfo::default();
                        proto.non_jid_mentions = Some(1);
                        proto
                    });
                    proto
                });
                proto
            });
            proto
        });
        proto
    });
    let info = MessageInfo {
        id: "image-edit-event".into(),
        source: MessageSource {
            chat: group.parse().unwrap(),
            sender: sender.parse().unwrap(),
            is_group: true,
            ..Default::default()
        },
        timestamp: whatsapp_rust::wacore::time::from_secs(121).unwrap(),
        ..Default::default()
    };
    worker.ingest(&edited_image, &info);
    let updated = worker
        .archive
        .message(group, "image-target")
        .unwrap()
        .unwrap();
    assert_eq!(updated.mentions, vec![crate::mentions::everyone_ref()]);
    match updated.content {
        Content::Image { caption, media, .. } => {
            assert_eq!(caption.as_deref(), Some("Caption @all"));
            assert_eq!(media.path.as_deref(), Some(path));
        }
        other => panic!("unexpected edited image: {other:?}"),
    }
}

#[test]
fn history_fidelity_rekeys_an_edited_history_snapshot_to_its_original() {
    let raw = {
        let mut proto = wa::Message::default();
        proto.protocol_message = MessageField::some({
            let mut proto = wa::message::ProtocolMessage::default();
            proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
            proto.key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.id = Some("original-id".into());
                proto
            });
            proto.edited_message = MessageField::some(wa::Message::text("Updated fixture"));
            proto
        });
        proto
    };
    let parsed = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = PEER.into();
        proto.messages = vec![history_entry(
            PEER,
            "separate-edit-id",
            false,
            None,
            raw,
            Vec::new(),
            None,
        )];
        proto
    });
    assert_eq!(parsed.messages.len(), 1);
    assert_eq!(parsed.messages[0].id, "original-id");
    assert_eq!(parsed.messages[0].content, Content::text("Updated fixture"));
    assert!(parsed.messages[0].edited);
    assert_eq!(parsed.messages[0].timestamp, 100);
}

#[test]
fn history_parses_a_sealed_edit_under_its_original() {
    let secret = [7u8; 32];
    let parsed = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = PEER.into();
        proto.messages = vec![history_entry(
            PEER,
            "edit-envelope",
            false,
            None,
            sealed_edit("original-id", PEER, &secret, "Edited fixture"),
            Vec::new(),
            None,
        )];
        proto
    });
    assert_eq!(parsed.diagnostics.unclassified, 0);
    assert_eq!(parsed.diagnostics.encrypted_edits, 1);
    assert_eq!(parsed.messages.len(), 1);
    assert_eq!(parsed.messages[0].id, "original-id");
    assert!(parsed.messages[0].edited);
    assert!(parsed.messages[0].sealed_edit.is_some());
    assert!(parsed.messages[0].poll_secret.is_none());
}

#[test]
fn history_files_a_sealed_edit_without_its_original() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let secret = vec![9u8; 32];
    // The phone's entry for the edited message names its secret.
    file_history_entries(
        &mut worker,
        vec![history_entry(
            PEER,
            "edit-envelope",
            false,
            None,
            sealed_edit("original-id", PEER, &secret, "Edited fixture"),
            Vec::new(),
            Some(secret.clone()),
        )],
    );
    let row = worker
        .archive
        .message(PEER, "original-id")
        .unwrap()
        .expect("the edited message is filed under its own id");
    assert_eq!(row.content, Content::text("Edited fixture"));
    assert!(row.edited);
    assert_eq!(row.timestamp, 100);
    assert!(
        worker
            .archive
            .message(PEER, "edit-envelope")
            .unwrap()
            .is_none()
    );
    // Its secret stays with it, so later reactions to it can be opened.
    let raw = worker.archive.raw(PEER, "original-id").unwrap().unwrap();
    assert_eq!(message_secret_from_raw(&raw), Some(secret));
}

#[test]
fn history_applies_a_sealed_edit_with_the_archived_originals_secret() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let secret = vec![5u8; 32];
    file_history_entries(
        &mut worker,
        vec![history_entry(
            PEER,
            "original-id",
            false,
            None,
            wa::Message::text("Before editing"),
            Vec::new(),
            Some(secret.clone()),
        )],
    );
    // A later chunk carries the edit alone, without a secret of its own.
    file_history_entries(
        &mut worker,
        vec![history_entry(
            PEER,
            "edit-envelope",
            false,
            None,
            sealed_edit("original-id", PEER, &secret, "Edited fixture"),
            Vec::new(),
            None,
        )],
    );
    let row = worker
        .archive
        .message(PEER, "original-id")
        .unwrap()
        .unwrap();
    assert_eq!(row.content, Content::text("Edited fixture"));
    assert!(row.edited);
    // A replay of the original does not undo it.
    file_history_entries(
        &mut worker,
        vec![history_entry(
            PEER,
            "original-id",
            false,
            None,
            wa::Message::text("Before editing"),
            Vec::new(),
            Some(secret),
        )],
    );
    let row = worker
        .archive
        .message(PEER, "original-id")
        .unwrap()
        .unwrap();
    assert_eq!(row.content, Content::text("Edited fixture"));
}

#[test]
fn history_leaves_a_sealed_edit_it_cannot_open() {
    let (mut worker, _events, _inbox, _wa) = worker();
    file_history_entries(
        &mut worker,
        vec![history_entry(
            PEER,
            "original-id",
            false,
            None,
            wa::Message::text("Before editing"),
            Vec::new(),
            None,
        )],
    );
    // Sealed with a secret nobody here knows.
    file_history_entries(
        &mut worker,
        vec![history_entry(
            PEER,
            "edit-envelope",
            false,
            None,
            sealed_edit("original-id", PEER, &[3u8; 32], "Edited fixture"),
            Vec::new(),
            Some(vec![4u8; 32]),
        )],
    );
    let row = worker
        .archive
        .message(PEER, "original-id")
        .unwrap()
        .unwrap();
    assert_eq!(row.content, Content::text("Before editing"));
    assert!(!row.edited);
}

// WA Web 2.3000.1045368834, whatspec 1a441f0329c941fcdb238490a6c604550d8a9939:
// WAWebParseHistorySyncProtocolMessageEditProto keeps base metadata, parses
// editedMessage, then replaces id with protocol.key. The outer key identifies
// the latest edit; it need not identify a separate event or an archived row.
#[test]
fn history_fidelity_restores_rekeyed_reply_without_an_original() {
    for original_present in [false, true] {
        let (mut worker, _events, _inbox, _wa) = worker();
        if original_present {
            file_history_entries(
                &mut worker,
                vec![history_entry(
                    PEER,
                    "original-reply",
                    false,
                    None,
                    wa::Message::text("Before editing"),
                    Vec::new(),
                    None,
                )],
            );
        }
        let snapshot = || {
            let body = wa::Message::text_with_context("Updated fixture reply", {
                let mut proto = wa::ContextInfo::default();
                proto.stanza_id = Some("quoted-fixture".into());
                proto.participant = Some(ME.into());
                proto.quoted_message = MessageField::some(wa::Message::text("Earlier fixture"));
                proto
            });
            let mut entry = history_entry(
                PEER,
                "latest-edit-id",
                false,
                None,
                {
                    let mut proto = wa::Message::default();
                    proto.protocol_message = MessageField::some({
                        let mut proto = wa::message::ProtocolMessage::default();
                        proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
                        proto.key = MessageField::some({
                            let mut proto = wa::MessageKey::default();
                            proto.id = Some("original-reply".into());
                            // Inner keys may use the sender's perspective.
                            proto.from_me = Some(true);
                            proto
                        });
                        proto.edited_message = MessageField::some(body);
                        proto.timestamp_ms = Some(115_000);
                        proto
                    });
                    proto
                },
                Vec::new(),
                Some(vec![7; 32]),
            );
            entry.msg_order_id = Some(5);
            entry
        };
        // Replaying the same snapshot must also keep a single original row.
        for _ in 0..2 {
            file_history_entries(&mut worker, vec![snapshot()]);
            let messages = worker.archive.messages(PEER, None, 10).unwrap();
            assert_eq!(messages.len(), 1);
            let row = &messages[0];
            assert_eq!(row.id, "original-reply");
            assert_eq!(
                row.timestamp, 100,
                "history envelope supplies the send time"
            );
            assert_eq!(row.history_order, Some(5));
            assert_eq!(row.sender, PEER);
            assert!(!row.from_me);
            assert!(row.edited);
            assert_eq!(row.content, Content::text("Updated fixture reply"));
            assert_eq!(row.quoted.as_ref().unwrap().id, "quoted-fixture");
            let raw = worker.archive.raw(PEER, &row.id).unwrap().unwrap();
            assert_eq!(
                classify(&wa::Message::decode_from_slice(&raw).unwrap()),
                Some(row.content.clone())
            );
            assert_eq!(message_secret_from_raw(&raw), Some(vec![7; 32]));
            assert!(
                worker
                    .archive
                    .message(PEER, "latest-edit-id")
                    .unwrap()
                    .is_none()
            );
        }
        worker
            .archive
            .delete_message(PEER, "original-reply")
            .unwrap();
        file_history_entries(&mut worker, vec![snapshot()]);
        assert!(
            worker.archive.messages(PEER, None, 10).unwrap().is_empty(),
            "a rekeyed snapshot must respect the original message's deletion"
        );
    }
}

#[test]
fn history_fidelity_rejects_edit_snapshots_without_a_target_or_body() {
    for (target, body) in [
        (None, Some(wa::Message::text("Fixture"))),
        (Some(""), Some(wa::Message::text("Fixture"))),
        (Some("original"), None),
    ] {
        let parsed = parse_conversation({
            let mut proto = wa::Conversation::default();
            proto.id = PEER.into();
            proto.messages = vec![history_entry(
                PEER,
                "edit-id",
                false,
                None,
                {
                    let mut proto = wa::Message::default();
                    proto.protocol_message = MessageField::some({
                        let mut proto = wa::message::ProtocolMessage::default();
                        proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
                        proto.key = MessageField::some({
                            let mut proto = wa::MessageKey::default();
                            proto.id = target.map(str::to_owned);
                            proto
                        });
                        proto.edited_message = body.into();
                        proto
                    });
                    proto
                },
                Vec::new(),
                None,
            )];
            proto
        });
        assert!(parsed.messages.is_empty());
        assert_eq!(parsed.diagnostics.invalid_edits, 1);
    }
}

/// The info panel's listing follows the archive: a picture, a document
/// or a linked text filed, imported, deleted or cleared says so, once per
/// change; a page, a receipt, a reaction, plain text and a duplicate
/// delivery do not.
#[test]
fn listable_archive_changes_are_reported_once_and_others_are_not() {
    use crate::model::{Content, Media, Message};
    let (mut worker, events, _, _) = worker();
    worker.archive.ensure_chat(PEER, "Fixture").unwrap();
    let changes = |events: &std::sync::mpsc::Receiver<Event>| -> Vec<String> {
        events
            .try_iter()
            .filter_map(|event| match event {
                Event::ChatSharedChanged(chat) => Some(chat),
                _ => None,
            })
            .collect()
    };
    let photo = Message {
        content: Content::Image {
            motion: None,
            caption: None,
            media: Media {
                album: None,
                mime: "image/jpeg".into(),
                size: 1,
                width: None,
                height: None,
                path: None,
                state: Default::default(),
            },
        },
        ..own_message("photo", 100)
    };
    worker.store_message(photo.clone(), None, None);
    assert_eq!(
        changes(&events),
        [PEER],
        "the first picture in an empty chat"
    );
    worker.store_message(photo, None, None);
    assert!(
        changes(&events).is_empty(),
        "the same picture delivered again"
    );
    worker.store_message(own_message("plain", 101), None, None);
    assert!(changes(&events).is_empty(), "text without a link");
    worker.send_page(&PEER.to_owned(), None);
    worker.emit_message(PEER, "photo");
    worker.store_plain_reaction(
        PEER,
        PEER,
        false,
        &{
            let mut proto = wa::message::ReactionMessage::default();
            proto.key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.id = Some("photo".into());
                proto
            });
            proto.text = Some("❤️".into());
            proto
        },
        102,
    );
    assert!(changes(&events).is_empty(), "a page, a receipt, a reaction");
    // A document imported from the phone's history.
    let history = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = PEER.into();
        proto.messages = vec![history_entry(
            PEER,
            "notes",
            false,
            None,
            {
                let mut proto = wa::Message::default();
                proto.document_message = MessageField::some({
                    let mut proto = wa::message::DocumentMessage::default();
                    proto.mimetype = Some("application/pdf".into());
                    proto.file_name = Some("Notes.pdf".into());
                    proto.file_length = Some(10);
                    proto
                });
                proto
            },
            Vec::new(),
            None,
        )];
        proto
    });
    worker.apply_history(
        ParsedHistory {
            chats: vec![history],
            push_names: Vec::new(),
            lids: Vec::new(),
            stickers: Vec::new(),
        },
        false,
    );
    assert_eq!(changes(&events), [PEER], "an imported document");
    // A deletion WhatsApp accepted, for this account.
    worker.me_pn = Some("15550001111".into());
    worker.delete_message_here(PEER, "notes");
    assert_eq!(changes(&events), [PEER], "a deleted document");
    worker.delete_message_here(PEER, "plain");
    assert!(changes(&events).is_empty(), "a deleted plain text");
    assert!(worker.empty_chat(PEER, i64::MAX, false));
    assert_eq!(changes(&events), [PEER], "a cleared chat");
}

#[test]
fn history_reads_aggregated_reactions_from_grouping_key() {
    let parsed = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = PEER.into();
        proto.messages = vec![history_entry(
            PEER,
            "photo",
            false,
            None,
            {
                let mut proto = wa::Message::default();
                proto.conversation = Some("caption".into());
                proto
            },
            vec![{
                let mut proto = wa::Reaction::default();
                proto.key = MessageField::some({
                    let mut proto = wa::MessageKey::default();
                    proto.from_me = Some(false);
                    proto.participant = Some(PEER.into());
                    proto
                });
                proto.grouping_key = Some("🏆".into());
                proto
            }],
            None,
        )];
        proto
    });
    assert_eq!(parsed.messages[0].reactions.len(), 1);
    assert_eq!(parsed.messages[0].reactions[0].2, "🏆");
    assert!(!parsed.messages[0].reactions[0].1);
}

#[test]
fn live_grouping_key_reaction_from_another_sender_is_stored() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.archive.ensure_chat(PEER, "Ada").unwrap();
    worker
        .archive
        .insert_message(&incoming("photo", 10), None)
        .unwrap();
    let raw = {
        let mut proto = wa::Message::default();
        proto.reaction_message = MessageField::some({
            let mut proto = wa::message::ReactionMessage::default();
            proto.key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.remote_jid = Some(PEER.into());
                proto.from_me = Some(false);
                proto.id = Some("photo".into());
                proto
            });
            proto.grouping_key = Some("🏆".into());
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
    assert!(!stored.reactions[0].from_me);
    assert_eq!(stored.reactions[0].sender, PEER);
}
