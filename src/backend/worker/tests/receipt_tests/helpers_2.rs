use super::*;


#[tokio::test]
async fn history_keeps_a_channel_name_from_the_server() {
    let (mut worker, _events, _inbox, _wa) = worker();
    const CHANNEL: &str = "1@newsletter";
    worker
        .archive
        .ensure_chat(CHANNEL, &fallback_name(CHANNEL))
        .unwrap();
    worker
        .handle_command(Command::ChannelNames {
            generation: worker.channel_list_generation,
            names: vec![(CHANNEL.into(), "Fixture news".into())],
        })
        .await;
    let replay = ParsedHistory {
        chats: vec![parse_conversation({
            let mut proto = wa::Conversation::default();
            proto.id = CHANNEL.into();
            proto.name = Some("Older name".into());
            proto.conversation_timestamp = Some(200);
            proto
        })],
        push_names: Vec::new(),
        lids: Vec::new(),
        stickers: Vec::new(),
    };
    worker.apply_history(replay, true);
    let chat = worker.archive.chat(CHANNEL).unwrap().unwrap();
    assert_eq!(chat.name, "Fixture news");
}

#[tokio::test]
async fn a_synced_mute_does_not_file_a_channel_we_do_not_have() {
    let (mut worker, _events, _inbox, _wa) = worker();
    const GONE: &str = "1@newsletter";
    const KEPT: &str = "2@newsletter";
    worker.archive.ensure_chat(KEPT, "Fixture news").unwrap();
    for channel in [GONE, KEPT] {
        let mute = wa_events::MuteUpdate::builder()
            .jid(channel.parse().unwrap())
            .timestamp(whatsapp_rust::wacore::time::now_utc())
            .from_full_sync(true)
            .action(Box::new({
                let mut proto = wa::sync_action_value::MuteAction::default();
                proto.muted = Some(true);
                proto.mute_end_timestamp = Some(-1);
                proto
            }))
            .build();
        worker
            .handle_wa_event(Arc::new(wa_events::Event::MuteUpdate(mute)))
            .await;
    }
    assert!(worker.archive.chat(GONE).unwrap().is_none());
    let kept = worker.archive.chat(KEPT).unwrap().unwrap();
    assert_eq!(kept.muted_until, Some(0), "a channel we have still mutes");
}

#[tokio::test]
async fn mute_and_pin_sync_before_history_survive_replays_and_unsetting() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let time = whatsapp_rust::wacore::time::now_utc();
    for enabled in [true, false] {
        let mute = wa_events::MuteUpdate::builder()
            .jid(PEER.parse().unwrap())
            .timestamp(time)
            .from_full_sync(true)
            .action(Box::new({
                let mut proto = wa::sync_action_value::MuteAction::default();
                proto.muted = Some(enabled);
                proto.mute_end_timestamp = Some(-1);
                proto
            }))
            .build();
        let pin = wa_events::PinUpdate::builder()
            .jid(PEER.parse().unwrap())
            .timestamp(time)
            .from_full_sync(true)
            .action(Box::new({
                let mut proto = wa::sync_action_value::PinAction::default();
                proto.pinned = Some(enabled);
                proto
            }))
            .build();
        worker
            .handle_wa_event(Arc::new(wa_events::Event::MuteUpdate(mute)))
            .await;
        worker
            .handle_wa_event(Arc::new(wa_events::Event::PinUpdate(pin)))
            .await;
        let before = worker
            .archive
            .chat(PEER)
            .unwrap()
            .expect("sync creates the chat");
        assert_eq!(before.muted_until, enabled.then_some(0));
        assert_eq!(before.pinned, enabled);
        assert_eq!(
            before.pinned_at,
            if enabled { time.as_millis() } else { 0 }
        );

        let mut stale = history(0);
        stale.chats[0].pinned_at = Some(if enabled { 0 } else { 123_000 });
        stale.chats[0].muted_until = Some(if enabled { None } else { Some(0) });
        worker.apply_history(stale, true);
        let after = worker.archive.chat(PEER).unwrap().unwrap();
        assert_eq!(after.muted_until, before.muted_until);
        assert_eq!(after.pinned, before.pinned);
        assert_eq!(after.pinned_at, before.pinned_at);
    }
}

#[tokio::test]
async fn lock_sync_survives_stale_history_replay() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let time = whatsapp_rust::wacore::time::now_utc();
    let lock = wa_events::LockChatUpdate::builder()
        .jid(PEER.parse().unwrap())
        .timestamp(time)
        .from_full_sync(true)
        .action(Box::new({
            let mut proto = wa::sync_action_value::LockChatAction::default();
            proto.locked = Some(true);
            proto
        }))
        .build();
    worker
        .handle_wa_event(Arc::new(wa_events::Event::LockChatUpdate(lock)))
        .await;
    let before = worker
        .archive
        .chat(PEER)
        .unwrap()
        .expect("sync creates the chat");
    assert!(before.locked);

    // A history chunk cannot supersede a timestamped app-state update.
    worker.apply_history(history(0), true);
    assert!(worker.archive.chat(PEER).unwrap().unwrap().locked);
    let mut locked_history = history(0);
    locked_history.chats[0].locked = Some(false);
    worker.apply_history(locked_history, true);
    assert!(worker.archive.chat(PEER).unwrap().unwrap().locked);
}

#[tokio::test]
async fn archive_sync_before_history_survives_replays() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let time = whatsapp_rust::wacore::time::now_utc();
    let archive = wa_events::ArchiveUpdate::builder()
        .jid(PEER.parse().unwrap())
        .timestamp(time)
        .from_full_sync(true)
        .action(Box::new({
            let mut proto = wa::sync_action_value::ArchiveChatAction::default();
            proto.archived = Some(true);
            proto
        }))
        .build();
    worker
        .handle_wa_event(Arc::new(wa_events::Event::ArchiveUpdate(archive)))
        .await;
    assert!(
        worker
            .archive
            .chat(PEER)
            .unwrap()
            .expect("sync creates the chat")
            .archived
    );
    // Neither missing nor stale history metadata unarchives the chat.
    worker.apply_history(history(0), true);
    assert!(worker.archive.chat(PEER).unwrap().unwrap().archived);
    let mut stale = history(0);
    stale.chats[0].archived = Some(false);
    worker.apply_history(stale, true);
    assert!(worker.archive.chat(PEER).unwrap().unwrap().archived);
    // Without an app-state version, history still decides.
    let other = history(0);
    let id = other.chats[0].id.clone();
    worker
        .archive
        .set_archived_at(&id, false, time.as_millis() + 1)
        .unwrap();
    assert!(!worker.archive.chat(PEER).unwrap().unwrap().archived);
}

#[tokio::test]
async fn pairing_qr_opens_linked_devices_from_a_phone_camera() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let qr = wa_events::PairingQrCode::builder()
        .code("ref,noise,identity,adv,0".into())
        .timeout(std::time::Duration::from_secs(20))
        .build();
    worker
        .handle_wa_event(Arc::new(wa_events::Event::PairingQrCode(qr)))
        .await;
    assert_eq!(
        worker.qr.as_deref(),
        Some("https://wa.me/settings/linked_devices#ref,noise,identity,adv,0")
    );
}

/// A spent QR-only link ends in a client the library shut down for good,
/// so the worker must ask for a fresh one: reconnecting the old client
/// left the linking screen on "Waiting for a code from WhatsApp…" forever.
#[tokio::test]
async fn spent_pairing_refs_start_a_fresh_client() {
    let (mut worker, _events, mut commands, _wa) = worker();
    worker.qr = Some("https://wa.me/settings/linked_devices#ref".into());
    worker
        .handle_wa_event(Arc::new(wa_events::Event::PairingQrCodesExhausted(
            wa_events::PairingQrCodesExhausted::builder()
                .disconnected(true)
                .build(),
        )))
        .await;
    assert!(worker.qr.is_none(), "the spent code stops being shown");
    assert!(
        matches!(commands.try_recv(), Ok(Command::Relink)),
        "a shut-down client needs a new one, not a reconnect"
    );
}

/// A live phone-number flow keeps the connection it shares with the QR
/// rotation: its code stays valid past the refs, so nothing restarts.
#[tokio::test]
async fn a_pair_code_outliving_the_refs_keeps_its_client() {
    let (mut worker, _events, mut commands, _wa) = worker();
    worker.pair_code = Some("FWAP1234".into());
    worker.pairing_phone = Some("15550001111".into());
    worker
        .handle_wa_event(Arc::new(wa_events::Event::PairingQrCodesExhausted(
            wa_events::PairingQrCodesExhausted::builder()
                .disconnected(false)
                .build(),
        )))
        .await;
    assert!(commands.try_recv().is_err(), "the pairing client stays");
    assert_eq!(worker.pair_code.as_deref(), Some("FWAP1234"));
}

/// A failed phone-number request after the QR refs were spent leaves
/// nothing on screen; the worker asks for a client that can show a code.
#[tokio::test]
async fn a_failed_pair_code_request_brings_the_qr_back() {
    let (mut worker, _events, mut commands, _wa) = worker();
    worker.pairing_phone = Some("15550001111".into());
    worker
        .handle_wa_event(Arc::new(wa_events::Event::PairingCodeError(
            wa_events::PairingCodeError::builder()
                .error("Synthetic refusal".into())
                .build(),
        )))
        .await;
    assert_eq!(worker.pairing_phone.as_deref(), None);
    assert!(matches!(commands.try_recv(), Ok(Command::Relink)));
}

#[tokio::test]
async fn new_messages_unarchive_only_when_chats_are_not_kept_archived() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let archived = |worker: &Worker| worker.archive.chat(PEER).unwrap().unwrap().archived;
    worker.store_message(incoming("before", 100), None, None);
    worker.archive.set_archived_at(PEER, true, 200_000).unwrap();
    // Kept archived, the default, as WhatsappBro always behaved.
    worker.store_message(incoming("kept", 300), None, None);
    assert!(archived(&worker));

    worker
        .handle_command(Command::SetKeepChatsArchived(false))
        .await;
    // A late delivery from before the archiving leaves it there, and so
    // does a duplicate of a message filed while it was kept.
    worker.store_message(incoming("late", 150), None, None);
    worker.store_message(incoming("kept", 300), None, None);
    assert!(archived(&worker));
    worker.store_message(incoming("new", 400), None, None);
    assert!(!archived(&worker));

    // An app-state archive after that message still applies, and our own
    // message sent later brings the chat back again.
    worker.archive.set_archived_at(PEER, true, 500_000).unwrap();
    assert!(archived(&worker));
    worker.store_message(own_message("reply", 600), None, None);
    assert!(!archived(&worker));
    let mut stale = history(0);
    stale.chats[0].archived = Some(true);
    worker.apply_history(stale, true);
    assert!(!archived(&worker), "history cannot undo it");
}

#[tokio::test]
async fn the_phones_keep_chats_archived_wins_over_settings() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let archived = |worker: &Worker| worker.archive.chat(PEER).unwrap().unwrap().archived;
    let setting = |unarchive: bool| {
        let mut action = wa::sync_action_value::UnarchiveChatsSetting::default();
        action.unarchive_chats = Some(unarchive);
        Arc::new(wa_events::Event::UnarchiveChatsSettingUpdate(
            wa_events::UnarchiveChatsSettingUpdate::builder()
                .unarchive_chats(unarchive)
                .timestamp(whatsapp_rust::wacore::time::now_utc())
                .action(Box::new(action))
                .from_full_sync(true)
                .build(),
        ))
    };
    worker.store_message(incoming("before", 100), None, None);
    worker.archive.set_archived_at(PEER, true, 200_000).unwrap();
    // Settings keep chats archived, but the phone does not.
    worker.handle_wa_event(setting(true)).await;
    worker.store_message(incoming("new", 300), None, None);
    assert!(!archived(&worker));

    // Now the phone keeps them, though Settings would not.
    worker.archive.set_archived_at(PEER, true, 400_000).unwrap();
    worker
        .handle_command(Command::SetKeepChatsArchived(false))
        .await;
    worker.handle_wa_event(setting(false)).await;
    worker.store_message(incoming("kept", 500), None, None);
    assert!(archived(&worker));
}

#[tokio::test]
async fn link_preview_setting_follows_the_phone() {
    let (mut worker, events, _inbox, _wa) = worker();
    let mut action = wa::sync_action_value::PrivacySettingDisableLinkPreviewsAction::default();
    action.is_previews_disabled = Some(true);
    worker
        .handle_wa_event(Arc::new(wa_events::Event::DisableLinkPreviewsUpdate(
            wa_events::DisableLinkPreviewsUpdate::builder()
                .previews_disabled(true)
                .timestamp(whatsapp_rust::wacore::time::now_utc())
                .action(Box::new(action))
                .from_full_sync(false)
                .build(),
        )))
        .await;
    assert!(worker.link_previews_disabled);
    assert!(
        events
            .try_iter()
            .any(|event| matches!(event, Event::LinkPreviewsDisabled(true)))
    );
}

#[tokio::test]
async fn a_failed_read_sync_stays_queued_until_it_succeeds() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("a", 100), None, None);
    worker.mark_read(PEER.into(), false);
    let now = Instant::now();
    assert!(worker.read_sync.start(PEER, 100, now));
    worker
        .handle_command(Command::ReadSyncFinished {
            chat: PEER.into(),
            through: 100,
            success: false,
        })
        .await;
    assert_eq!(
        worker.archive.pending_reads().unwrap(),
        vec![(PEER.into(), 100)]
    );
    assert!(!worker.read_sync.ready(Instant::now()));
    assert!(!worker.read_sync.start("another-chat", 200, Instant::now()));
    // A new local read stays queued while the shared collection backs off.
    worker.store_message(incoming("b", 200), None, None);
    worker.mark_read(PEER.into(), false);
    assert!(
        worker
            .read_sync
            .start(PEER, 100, now + Duration::from_secs(31))
    );
    worker
        .handle_command(Command::ReadSyncFinished {
            chat: PEER.into(),
            through: 100,
            success: true,
        })
        .await;
    assert_eq!(
        worker.archive.pending_reads().unwrap(),
        vec![(PEER.into(), 200)]
    );
    assert!(worker.read_sync.start(PEER, 200, Instant::now()));
    worker
        .handle_command(Command::ReadSyncFinished {
            chat: PEER.into(),
            through: 200,
            success: true,
        })
        .await;
    assert!(worker.archive.pending_reads().unwrap().is_empty());
    assert!(worker.read_sync.ready(Instant::now()));
}

pub(in crate::backend::worker) fn marked(worker: &Worker) -> bool {
    worker.archive.chat(PEER).unwrap().unwrap().marked_unread
}

async fn phone_marks(worker: &mut Worker, read: bool) {
    let event = wa_events::MarkChatAsReadUpdate::builder()
        .jid(PEER.parse().unwrap())
        .timestamp(whatsapp_rust::wacore::time::now_utc())
        .from_full_sync(false)
        .action(Box::new({
            let mut proto = wa::sync_action_value::MarkChatAsReadAction::default();
            proto.read = Some(read);
            proto.message_range = MessageField::none();
            proto
        }))
        .build();
    worker
        .handle_wa_event(Arc::new(wa_events::Event::MarkChatAsReadUpdate(event)))
        .await;
}

#[tokio::test]
async fn a_chat_marked_unread_on_the_phone_shows_the_empty_dot() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("a", 100), None, None);
    worker.mark_read(PEER.into(), false);
    phone_marks(&mut worker, false).await;
    assert!(marked(&worker));
    assert_eq!(unread(&worker), 0, "the phone's mark invents no count");
    assert!(
        worker.archive.pending_reads().unwrap().is_empty(),
        "the phone's newer mark replaces a read still waiting to go out"
    );
    phone_marks(&mut worker, true).await;
    assert!(!marked(&worker), "a read on the phone takes the mark off");
}

#[tokio::test]
async fn a_chat_marked_unread_here_reaches_the_phone_and_opening_it_reads_it() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("a", 100), None, None);
    worker.mark_read(PEER.into(), false);
    worker.archive.finish_read_sync(PEER, i64::MAX).unwrap();
    worker
        .handle_command(Command::MarkUnread(PEER.into()))
        .await;
    assert!(marked(&worker));
    let pending = worker.archive.pending_unreads().unwrap();
    assert_eq!(pending.len(), 1, "the mark waits for the phone");
    let (_, marked_at, through) = pending[0].clone();
    assert_eq!(through, 100, "the mark covers the latest message");
    assert!(
        worker
            .read_sync
            .start_unread(PEER, marked_at, Instant::now())
    );
    worker
        .handle_command(Command::UnreadSyncFinished {
            chat: PEER.into(),
            marked_at,
            success: true,
        })
        .await;
    assert!(worker.archive.pending_unreads().unwrap().is_empty());
    // Opening the chat reads it, and the read goes to the phone even
    // though no message was pending, since that clears the phone's mark.
    worker.mark_read(PEER.into(), false);
    assert!(!marked(&worker));
    assert_eq!(worker.archive.pending_reads().unwrap().len(), 1);
}

#[tokio::test]
async fn a_chat_with_unread_messages_is_not_marked_again() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.store_message(incoming("a", 100), None, None);
    assert_eq!(unread(&worker), 1);
    worker
        .handle_command(Command::MarkUnread(PEER.into()))
        .await;
    assert!(!marked(&worker), "a counted chat already reads as unread");
    assert!(worker.archive.pending_unreads().unwrap().is_empty());
}

#[tokio::test]
async fn a_voice_message_played_here_or_on_the_phone_is_kept_as_heard() {
    let (mut worker, events, _inbox, _wa) = worker();
    let status =
        |worker: &Worker, id: &str| worker.archive.message(PEER, id).unwrap().unwrap().status;
    worker.store_message(incoming("phone", 100), None, None);
    worker.store_message(incoming("here", 200), None, None);
    worker.store_message(own_message("ours", 300), None, None);
    while events.try_recv().is_ok() {}

    worker.on_receipt(&receipt(PEER, &["phone"], ReceiptType::PlayedSelf));
    assert_eq!(status(&worker, "phone"), Delivery::Played);
    assert!(events.try_iter().any(|event| matches!(
        event,
        Event::MessageUpdated(message) if message.id == "phone"
    )));

    worker
        .handle_command(Command::MarkPlayed {
            chat: PEER.into(),
            message: "here".into(),
            sender: PEER.into(),
            receipts: false,
        })
        .await;
    assert_eq!(
        status(&worker, "here"),
        Delivery::Played,
        "heard here even without sending receipts"
    );

    worker.on_receipt(&receipt(PEER, &["ours"], ReceiptType::PlayedSelf));
    assert_eq!(
        status(&worker, "ours"),
        Delivery::Sent,
        "our own keeps its ticks"
    );

    // Offline, the phone's play can come before its message.
    worker.on_receipt(&receipt(PEER, &["early"], ReceiptType::PlayedSelf));
    worker.store_message(incoming("early", 400), None, None);
    assert_eq!(status(&worker, "early"), Delivery::Played);

    // A replay of the message does not undo it.
    worker.store_message(incoming("phone", 100), None, None);
    assert_eq!(status(&worker, "phone"), Delivery::Played);
}

#[tokio::test]
async fn phone_read_updates_cover_their_range_even_before_history_arrives() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let event = wa_events::MarkChatAsReadUpdate::builder()
        .jid(PEER.parse().unwrap())
        .timestamp(whatsapp_rust::wacore::time::now_utc())
        .from_full_sync(false)
        .action(Box::new({
            let mut proto = wa::sync_action_value::MarkChatAsReadAction::default();
            proto.read = Some(true);
            proto.message_range =
                MessageField::some(whatsapp_rust::message_range(200, None, Vec::new()));
            proto
        }))
        .build();
    worker
        .handle_wa_event(Arc::new(wa_events::Event::MarkChatAsReadUpdate(event)))
        .await;
    worker.apply_history(history(2), true);
    worker.store_message(incoming("late", 100), None, None);
    worker.store_message(incoming("new", 300), None, None);
    assert_eq!(unread(&worker), 1);
}

/// Checks that each send command returns the original group source with its refused private reply.
#[tokio::test]
async fn every_send_path_preserves_the_private_reply_source_when_refused() {
    let (mut worker, events, _commands, _wa) = worker();
    let group = "12345@g.us";
    worker.archive.ensure_chat(group, "Group fixture").unwrap();
    let mut original = own_message("original", 100);
    original.chat = group.into();
    original.sender = PEER.into();
    original.from_me = false;
    worker
        .archive
        .insert_message(
            &original,
            Some(&wa::Message::text("Original").encode_to_vec()),
        )
        .unwrap();
    for (id, reason) in [
        ("original", Refusal::Offline),
        ("missing", Refusal::QuoteUnavailable),
    ] {
        let target = crate::model::ReplyTarget {
            id: id.into(),
            chat: Some(group.into()),
        };
        for (command, unsent) in reply_sends(Some(target.clone())) {
            worker.handle_command(command).await;
            let refused: Vec<_> = events
                .try_iter()
                .filter(|event| matches!(event, Event::SendRefused { .. }))
                .collect();
            assert!(
                matches!(refused.as_slice(), [Event::SendRefused { chat, quoting: Some(quote), unsent: returned, reason: refusal }] if chat == PEER && quote == &target && returned == &unsent && refusal == &reason)
            );
        }
    }
}

#[tokio::test]
async fn view_once_file_refusals_preserve_the_choice_without_falling_back_to_normal_media() {
    let (mut worker, events, _commands, _wa) = worker();
    for (paths, documents, reason) in [
        (vec![PathBuf::from("photo.png")], false, Refusal::Offline),
        (
            vec![PathBuf::from("photo.png")],
            true,
            Refusal::UnsupportedViewOnce,
        ),
        (
            vec![PathBuf::from("photo.png"), PathBuf::from("second.jpg")],
            false,
            Refusal::UnsupportedViewOnce,
        ),
        (
            vec![PathBuf::from("clip.mp4")],
            false,
            Refusal::UnsupportedViewOnce,
        ),
        (
            vec![PathBuf::from("photo.bmp")],
            false,
            Refusal::UnsupportedViewOnce,
        ),
        (
            vec![PathBuf::from("photo.tiff")],
            false,
            Refusal::UnsupportedViewOnce,
        ),
        (Vec::new(), false, Refusal::UnsupportedViewOnce),
    ] {
        let caption = Some("Caption fixture".to_owned());
        worker
            .handle_command(Command::SendFiles {
                chat: PEER.into(),
                paths: paths.clone(),
                documents,
                view_once: true,
                caption: caption.clone(),
                mentions: vec![],
                quoting: None,
            })
            .await;
        let refused: Vec<_> = events
            .try_iter()
            .filter(|event| matches!(event, Event::SendRefused { .. }))
            .collect();
        let expected = Unsent::Files {
            paths,
            documents,
            view_once: true,
            caption,
        };
        assert!(matches!(refused.as_slice(),
            [Event::SendRefused { unsent, reason: actual, .. }]
                if unsent == &expected && actual == &reason));
    }
    worker
        .handle_command(Command::SendImage {
            chat: PEER.into(),
            width: 1,
            height: 1,
            rgba: vec![255; 4],
            view_once: true,
            caption: Some("Pasted fixture".into()),
            mentions: vec![],
            quoting: None,
        })
        .await;
    assert!(events.try_iter().any(|event| matches!(event,
        Event::SendRefused { unsent: Unsent::Image { view_once: true, caption: Some(caption), .. }, reason: Refusal::Offline, .. }
            if caption == "Pasted fixture")));
}

/// Enumerates synthetic send commands and matching unsent payloads with a shared quote target.
pub(in crate::backend::worker) fn reply_sends(
    quoting: Option<crate::model::ReplyTarget>,
) -> Vec<(Command, Unsent)> {
    let gif = Gif {
        id: "fixture-gif".into(),
        still: None,
        animated: None,
        animated_source: None,
        mp4: "https://example.invalid/fixture.mp4".into(),
        width: 2,
        height: 2,
    };
    vec![
        (
            Command::SendText {
                chat: PEER.into(),
                text: "Reply fixture".into(),
                quoting: quoting.clone(),
                mentions: Vec::new(),
                preview: None,
            },
            Unsent::Text("Reply fixture".into()),
        ),
        (
            Command::SendVoice {
                chat: PEER.into(),
                samples: vec![0.25; 8],
                quoting: quoting.clone(),
            },
            Unsent::Voice(vec![0.25; 8]),
        ),
        (
            Command::SendFiles {
                chat: PEER.into(),
                paths: vec!["/fixture/a.pdf".into(), "/fixture/b.png".into()],
                documents: false,
                view_once: false,
                caption: Some("Caption fixture".into()),
                mentions: Vec::new(),
                quoting: quoting.clone(),
            },
            Unsent::Files {
                paths: vec!["/fixture/a.pdf".into(), "/fixture/b.png".into()],
                documents: false,
                view_once: false,
                caption: Some("Caption fixture".into()),
            },
        ),
        (
            Command::SendFiles {
                chat: PEER.into(),
                paths: vec!["/fixture/c.png".into()],
                documents: true,
                view_once: false,
                caption: None,
                mentions: Vec::new(),
                quoting: quoting.clone(),
            },
            Unsent::Files {
                paths: vec!["/fixture/c.png".into()],
                documents: true,
                view_once: false,
                caption: None,
            },
        ),
        (
            Command::SendImage {
                chat: PEER.into(),
                width: 1,
                height: 1,
                rgba: vec![1, 2, 3, 4],
                view_once: false,
                caption: Some("Picture fixture".into()),
                mentions: Vec::new(),
                quoting: quoting.clone(),
            },
            Unsent::Image {
                width: 1,
                height: 1,
                rgba: vec![1, 2, 3, 4],
                view_once: false,
                caption: Some("Picture fixture".into()),
            },
        ),
        (
            Command::SendSticker {
                chat: PEER.into(),
                path: "/fixture/sticker.webp".into(),
                quoting: quoting.clone(),
            },
            Unsent::Sticker,
        ),
        (
            Command::StickerMade {
                result: Ok("/fixture/made-sticker.webp".into()),
                chat: Some(PEER.into()),
                quoting: quoting.clone(),
            },
            Unsent::Sticker,
        ),
        (
            Command::SendGif {
                chat: PEER.into(),
                gif,
                quoting,
            },
            Unsent::Gif,
        ),
    ]
}

/// Checks that every send path refuses missing originals instead of sending an unquoted reply.
#[tokio::test]
async fn every_send_path_refuses_a_reply_it_cannot_quote() {
    let (mut worker, events, _commands, _wa) = worker();
    worker.archive.ensure_chat(PEER, "Fixture").unwrap();
    // Stored without its raw protobuf, so it cannot be quoted.
    worker
        .archive
        .insert_message(&own_message("bare", 100), None)
        .unwrap();
    let original = wa::Message::text("hi").encode_to_vec();
    worker
        .archive
        .insert_message(&own_message("original", 101), Some(&original))
        .unwrap();
    let before = worker.archive.messages(PEER, None, 100).unwrap().len();
    for (quoting, reason) in [
        (Some("missing"), Refusal::QuoteUnavailable),
        (Some("bare"), Refusal::QuoteUnavailable),
        // A quotable reply gets past the check and then meets the missing
        // connection: the worker has no client.
        (Some("original"), Refusal::Offline),
        (None, Refusal::Offline),
    ] {
        for (command, unsent) in reply_sends(quoting.map(crate::model::ReplyTarget::from)) {
            let label = format!("{command:?}");
            worker.handle_command(command).await;
            let refused: Vec<_> = events
                .try_iter()
                .filter(|event| matches!(event, Event::SendRefused { .. }))
                .collect();
            assert!(
                matches!(
                    refused.as_slice(),
                    [Event::SendRefused { chat, quoting: q, unsent: u, reason: r }]
                        if chat == PEER && q.as_deref() == quoting && *u == unsent && *r == reason
                ),
                "{label} with {quoting:?}: {refused:?}"
            );
        }
    }
    // Nothing reached the archive, so nothing went out unquoted.
    assert_eq!(
        worker.archive.messages(PEER, None, 100).unwrap().len(),
        before
    );
}

#[tokio::test]
async fn every_send_path_refuses_while_the_client_is_not_connected() {
    let (mut worker, events, _commands, _wa) = worker();
    let directory = tempfile::tempdir().unwrap();
    let store = whatsapp_rust::store::SqliteStore::open(
        directory.path().join("session.db").to_str().unwrap(),
    )
    .await
    .unwrap();
    // Build only, never run: the handle exists, as it does between a
    // dropped connection and the reconnect, but nothing is connected.
    let bot = Bot::builder().with_backend(store).build().await.unwrap();
    worker.client = Some(bot.client());
    assert!(!worker.client.as_ref().unwrap().is_socket_connected());
    worker.archive.ensure_chat(PEER, "Fixture").unwrap();
    let original = wa::Message::text("hi").encode_to_vec();
    worker
        .archive
        .insert_message(&own_message("original", 100), Some(&original))
        .unwrap();
    let before = worker.archive.messages(PEER, None, 100).unwrap().len();
    for quoting in [None, Some("original")] {
        for (command, unsent) in reply_sends(quoting.map(Into::into)) {
            let label = format!("{command:?}");
            worker.handle_command(command).await;
            let refused: Vec<_> = events
                .try_iter()
                .filter(|event| matches!(event, Event::SendRefused { .. }))
                .collect();
            assert!(
                matches!(
                    refused.as_slice(),
                    [Event::SendRefused { chat, quoting: q, unsent: u, reason: Refusal::Offline }]
                        if chat == PEER && q.as_deref() == quoting && *u == unsent
                ),
                "{label} with {quoting:?}: {refused:?}"
            );
        }
    }
    worker
        .handle_command(Command::Forward {
            from_chat: PEER.into(),
            messages: vec!["original".into()],
            to_chats: vec![PEER.into()],
        })
        .await;
    assert!(
        events
            .try_iter()
            .any(|event| matches!(event, Event::Error(_)))
    );
    // Nothing was filed, so no bubble turned into a failed send.
    assert_eq!(
        worker.archive.messages(PEER, None, 100).unwrap().len(),
        before
    );
}

/// A reaction from `sender` in the direct chat with [`PEER`], sent at
/// `sent_at` milliseconds; an empty emoji removes it.
pub(in crate::backend::worker) fn react_to(worker: &mut Worker, target: &str, sender: &str, emoji: &str, sent_at: i64) {
    let raw = {
        let mut proto = wa::Message::default();
        proto.reaction_message = MessageField::some({
            let mut proto = wa::message::ReactionMessage::default();
            proto.key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.remote_jid = Some(PEER.into());
                proto.from_me = Some(false);
                proto.id = Some(target.into());
                proto
            });
            proto.text = Some(emoji.into());
            proto.sender_timestamp_ms = Some(sent_at);
            proto
        });
        proto
    };
    let info = MessageInfo {
        source: MessageSource {
            chat: PEER.parse().unwrap(),
            sender: sender.parse().unwrap(),
            is_from_me: sender == ME,
            ..Default::default()
        },
        timestamp: whatsapp_rust::wacore::time::from_secs(sent_at / 1000).unwrap(),
        ..Default::default()
    };
    worker.ingest(&Arc::new(raw), &info);
}

pub(in crate::backend::worker) fn reactions(worker: &Worker, id: &str) -> Vec<(String, String)> {
    worker
        .archive
        .message(PEER, id)
        .unwrap()
        .expect("message")
        .reactions
        .into_iter()
        .map(|reaction| (reaction.sender, reaction.emoji))
        .collect()
}

/// #276: offline, the phone read a message, reacted to it and marked the
/// chat unread. The read and the mark reach us before the message.
#[tokio::test]
async fn an_early_read_does_not_undo_the_phones_later_unread_mark() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.on_receipt(&receipt(PEER, &["m"], ReceiptType::ReadSelf));
    react_to(&mut worker, "m", ME, "👍", 150_000);
    phone_marks(&mut worker, false).await;
    worker.store_message(incoming("m", 100), None, None);
    assert_eq!(unread(&worker), 0);
    assert!(marked(&worker), "the phone's mark stays, as on the phone");
    assert_eq!(reactions(&worker, "m"), [(ME.into(), "👍".into())]);

    // Filed first, with the read arriving after the mark.
    let (mut worker, _events, _inbox, _wa) = self::worker();
    worker.store_message(incoming("m", 100), None, None);
    phone_marks(&mut worker, false).await;
    worker.on_receipt(&receipt(PEER, &["m"], ReceiptType::ReadSelf));
    assert_eq!(unread(&worker), 0);
    assert!(marked(&worker), "a late read leaves the mark");
    // And a read on the phone after the mark takes it off.
    phone_marks(&mut worker, true).await;
    assert!(!marked(&worker));
}

/// A contact's broadcast list; the contact is `PEER`, known by `PEER_LID`.
pub(in crate::backend::worker) const LIST: &str = "1234567890@broadcast";

/// A message addressed to `LIST`, the way whatsapp-rust reports one: the
/// list as the chat and its owner as the participant.
pub(in crate::backend::worker) fn list_info(id: &str, timestamp: i64) -> MessageInfo {
    MessageInfo {
        id: id.into(),
        source: MessageSource {
            chat: LIST.parse().unwrap(),
            sender: PEER_LID.parse().unwrap(),
            is_group: true,
            sender_alt: Some(PEER.parse().unwrap()),
            broadcast_list_owner: Some(PEER_LID.parse().unwrap()),
            ..Default::default()
        },
        timestamp: whatsapp_rust::wacore::time::from_secs(timestamp).unwrap(),
        ..Default::default()
    }
}

pub(in crate::backend::worker) fn list_protocol(kind: wa::message::protocol_message::Type, target: &str) -> wa::Message {
    let mut proto = wa::Message::default();
    proto.protocol_message = MessageField::some({
        let mut proto = wa::message::ProtocolMessage::default();
        proto.r#type = Some(kind);
        proto.key = MessageField::some({
            let mut proto = wa::MessageKey::default();
            proto.remote_jid = Some(LIST.into());
            proto.from_me = Some(false);
            proto.id = Some(target.into());
            proto.participant = Some(PEER_LID.into());
            proto
        });
        if kind == wa::message::protocol_message::Type::MESSAGE_EDIT {
            proto.edited_message = MessageField::some(wa::Message::text("Edited fixture"));
        }
        proto
    });
    proto
}

pub(in crate::backend::worker) fn broadcast_chats(worker: &Worker) -> Vec<String> {
    let mut chats: Vec<String> = worker
        .archive
        .chats()
        .unwrap()
        .into_iter()
        .map(|chat| chat.id)
        .filter(|id| id.ends_with("@broadcast"))
        .collect();
    chats.sort();
    chats
}

/// A received message from `sender`, filed under `chat`.
pub(in crate::backend::worker) fn received_from(chat: &str, id: &str, timestamp: i64, sender: &str) -> Message {
    Message {
        sender: sender.into(),
        ..crate::archive::tests::message(chat, id, timestamp, false)
    }
}

/// A recovered message (a placeholder resend) can come back from the
/// list without its sender: whatsapp-rust then reports the list as the
/// sender too.
pub(in crate::backend::worker) fn senderless_list_info(id: &str, timestamp: i64) -> MessageInfo {
    MessageInfo {
        id: id.into(),
        source: MessageSource {
            chat: LIST.parse().unwrap(),
            sender: LIST.parse().unwrap(),
            ..Default::default()
        },
        timestamp: whatsapp_rust::wacore::time::from_secs(timestamp).unwrap(),
        ..Default::default()
    }
}
