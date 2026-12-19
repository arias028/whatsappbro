
pub(super) use super::*;
pub(super) use std::io::Cursor;

use super::*;

#[tokio::test]
async fn a_lost_socket_without_a_disconnect_event_starts_reconnecting() {
    let (mut worker, events, _commands, _wa) = super::receipt_tests::worker();
    let directory = tempfile::tempdir().unwrap();
    let store = whatsapp_rust::store::SqliteStore::open(
        directory.path().join("session.db").to_str().unwrap(),
    )
    .await
    .unwrap();
    let bot = Bot::builder().with_backend(store).build().await.unwrap();
    let client = bot.client();
    assert!(!client.is_socket_connected());
    worker.client = Some(client);
    worker.status = LinkStatus::Connected;

    worker.watch_link();
    assert!(matches!(worker.status, LinkStatus::Connecting));
    assert!(matches!(
        events.try_recv().unwrap(),
        Event::Link(LinkStatus::Connecting)
    ));
    worker.watch_link();
    assert!(events.try_recv().is_err(), "only one recovery is requested");
}

/// A cached GIF animation is returned without a network fetch.
#[tokio::test]
async fn cached_gif_animation_is_returned_without_fetching() {
    let (mut worker, events, mut commands, _) = super::receipt_tests::worker();
    let dir = worker.dirs.cache.join("gifs");
    std::fs::create_dir_all(&dir).unwrap();
    let expected = dir.join("fixture.webp");
    std::fs::write(&expected, b"animation").unwrap();
    worker
        .handle_command(Command::FetchGifAnimation {
            id: "fixture".into(),
            url: "https://example.invalid/missing.webp".into(),
            extension: "webp".into(),
        })
        .await;
    let command = tokio::time::timeout(std::time::Duration::from_secs(2), commands.recv())
        .await
        .expect("animation command")
        .expect("animation command");
    worker.handle_command(command).await;
    assert!(events.try_iter().any(|event| matches!(
        event,
        Event::GifAnimated { id, path: Some(path) }
            if id == "fixture" && path == expected
    )));
}

/// A failed number check leaves contacts and conversation state unchanged.
#[tokio::test]
async fn failed_number_check_never_saves_a_contact_or_opens_a_chat() {
    let (mut worker, events, mut commands, _) = super::receipt_tests::worker();
    worker
        .handle_command(Command::ContactChecked {
            generation: 0,
            request: 42,
            phone: "15550000001".into(),
            full_name: Some("Fixture".into()),
            first_name: None,
            to_phone: true,
            registered: Err("Synthetic network failure".into()),
        })
        .await;
    assert!(commands.try_recv().is_err());
    let failures: Vec<_> = events.try_iter().collect();
    assert!(matches!(
        failures.as_slice(),
        [Event::ContactFailed { request: 42, .. }]
    ));
    assert!(
        worker
            .archive
            .contact("15550000001@s.whatsapp.net")
            .unwrap()
            .is_none()
    );
}

/// A Brazilian mobile typed with its ninth digit, registered on WhatsApp without it, opens
/// the chat under the registered number, where messages are delivered (#1030).
#[tokio::test]
async fn a_contact_opens_under_the_number_whatsapp_has_it_under() {
    let (mut worker, events, _, _) = super::receipt_tests::worker();
    worker
        .handle_command(Command::ContactChecked {
            generation: worker.contact_generation,
            request: 42,
            phone: "5571988887777".into(),
            full_name: None,
            first_name: None,
            to_phone: false,
            registered: Ok(Some("557188887777".into())),
        })
        .await;
    let events: Vec<_> = events.try_iter().collect();
    assert!(
        events.iter().any(|event| matches!(
            event,
            Event::ContactReady { request: 42, id, .. } if id == "557188887777@s.whatsapp.net"
        )),
        "{events:?}"
    );
}

/// Malformed recipients are rejected before any number lookup is dispatched.
#[tokio::test]
async fn malformed_numbers_are_refused_before_contact_lookup() {
    let (mut worker, events, _, _) = super::receipt_tests::worker();
    worker
        .handle_command(Command::NewContact {
            request: 42,
            phone: "+1 (555) 123-4567 ext. 89".into(),
            full_name: None,
            first_name: None,
            to_phone: false,
        })
        .await;
    assert!(events.try_iter().any(|event| matches!(event, Event::ContactFailed { request: 42, error } if error == "Enter a valid international phone number")));
}

/// A lookup completion from an earlier account session is discarded.
#[tokio::test]
async fn contact_completions_cannot_cross_account_sessions() {
    for full_name in [None, Some("Fixture".to_owned())] {
        let (mut worker, events, _, _) = super::receipt_tests::worker();
        let generation = worker.contact_generation;
        worker.on_logged_out().await;
        events.try_iter().for_each(drop);
        worker
            .handle_command(Command::ContactChecked {
                generation,
                request: 42,
                phone: "15550000001".into(),
                full_name,
                first_name: None,
                to_phone: true,
                registered: Ok(Some("15550000001".into())),
            })
            .await;
        worker
            .handle_command(Command::ContactSaved {
                generation,
                id: "15550000001@s.whatsapp.net".into(),
                name: "Fixture".into(),
                first_name: None,
                error: None,
            })
            .await;
        assert!(events.try_iter().next().is_none());
        assert!(
            worker
                .archive
                .contact("15550000001@s.whatsapp.net")
                .unwrap()
                .is_none()
        );
    }
}

/// A reconnect preserves valid lookups belonging to the same account.
#[tokio::test]
async fn reconnecting_the_same_account_keeps_contact_checks_current() {
    let (mut worker, _, _, _) = super::receipt_tests::worker();
    let generation = worker.contact_generation;
    worker.stop_bot().await;
    assert_eq!(worker.contact_generation, generation);
}

/// An album member's bare protobuf: only the association naming its parent.
pub(super) fn album_member(parent: &str) -> wa::Message {
    let mut message = wa::Message::default();
    message.message_context_info = MessageField::some({
        let mut context = wa::MessageContextInfo::default();
        context.message_association = MessageField::some({
            let mut association = wa::MessageAssociation::default();
            association.association_type =
                Some(wa::message_association::AssociationType::MEDIA_ALBUM);
            association.parent_message_key = MessageField::some({
                let mut key = wa::MessageKey::default();
                key.id = Some(parent.into());
                key
            });
            association
        });
        context
    });
    message
}

#[tokio::test]
async fn stalled_attachments_finish_with_a_retryable_error() {
    let result = with_attachment_deadline(
        Duration::from_millis(1),
        std::future::pending::<Result<(), String>>(),
    )
    .await;
    assert_eq!(result.unwrap_err(), "Download timed out");
    assert_eq!(
        with_attachment_deadline(Duration::from_secs(1), async { Ok(42) }).await,
        Ok(42)
    );
}

#[tokio::test]
async fn a_deadline_that_cancels_a_download_removes_its_staging_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.jpg");
    let (staging, file) = temporary_attachment_file(&path).unwrap();
    drop(file);
    let held = staging.clone();
    let result: Result<(), String> =
        with_attachment_deadline(Duration::from_millis(1), async move {
            // As in `fetch_attachment`: the guard outlives the writer, and
            // the deadline cancels the future while it is in flight.
            let _staged = Staged(held);
            std::future::pending::<()>().await;
            unreachable!()
        })
        .await;
    assert_eq!(result.unwrap_err(), "Download timed out");
    assert!(!staging.exists());
}

#[tokio::test]
async fn a_published_file_survives_its_staging_removal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.jpg");
    let (staging, file) = temporary_attachment_file(&path).unwrap();
    drop(file);
    publish_attachment(&staging, &path).await.unwrap();
    drop(Staged(staging));
    assert!(path.is_file());
}

/// Builds a synthetic message carrying protocol quote context for parser regression tests.
pub(super) fn message_quoting(sender: &str, sender_name: Option<&str>) -> Message {
    Message {
        id: "message".into(),
        chat: "15550001111@s.whatsapp.net".into(),
        sender: "15550001111@s.whatsapp.net".into(),
        sender_name: None,
        from_me: true,
        timestamp: 1,
        content: Content::text("reply"),
        status: Delivery::Sent,
        delivered_at: None,
        read_at: None,
        quoted: Some(Quoted {
            labelled: None,
            chat: None,
            id: "quoted".into(),
            sender: sender.into(),
            sender_name: sender_name.map(str::to_owned),
            summary: "quoted message".into(),
            mentions: Vec::new(),
        }),
        reactions: Vec::new(),
        history_order: None,
        edited: false,
        mentions: Vec::new(),
        forwarded: false,
        thumbnail: None,
    }
}

/// A group reply quoting a photo whose caption mentions a member by
/// privacy id, as WhatsApp sends it in a group that uses them.
pub(super) fn reply_quoting_a_lid_mention(listed: bool) -> wa::Message {
    use whatsapp_rust::prelude::MessageField;
    let quoted = {
        let mut proto = wa::Message::default();
        proto.image_message = MessageField::some({
            let mut proto = wa::message::ImageMessage::default();
            proto.caption = Some("@987654321012345 looks sharp".into());
            proto.context_info = if listed {
                MessageField::some({
                    let mut proto = wa::ContextInfo::default();
                    proto.mentioned_jid = vec!["987654321012345@lid".into()];
                    proto
                })
            } else {
                MessageField::none()
            };
            proto
        });
        proto
    };
    outgoing_text(
        "agreed".into(),
        Some({
            let mut proto = wa::ContextInfo::default();
            proto.stanza_id = Some("photo".into());
            proto.participant = Some("15550002222@s.whatsapp.net".into());
            proto.quoted_message = MessageField::some(quoted);
            proto
        }),
        &[],
    )
}

/// Percents the window hears about, in order.
pub(super) fn heard(events: &std::sync::mpsc::Receiver<Event>) -> Vec<u64> {
    events
        .try_iter()
        .map(|event| match event {
            Event::UploadEnded { id } => id,
            other => panic!("unexpected {other:?}"),
        })
        .collect()
}

pub(super) fn progress(events: std::sync::mpsc::Sender<Event>) -> Progress {
    Progress::new(events, Waker::default(), |percent, _| Event::UploadEnded {
        id: u64::from(percent),
    })
}

#[tokio::test]
async fn a_download_never_replaces_a_file_in_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("report.pdf");
    std::fs::write(&path, b"mine").unwrap();
    let mut landed = Vec::new();
    for body in [b"first".as_slice(), b"second"] {
        let (temporary, _) = temporary_attachment_file(&path).unwrap();
        std::fs::write(&temporary, body).unwrap();
        landed.push(publish_beside(&temporary, &path).await.unwrap());
        assert!(!temporary.exists());
    }
    assert_eq!(std::fs::read(&path).unwrap(), b"mine");
    assert_eq!(landed[0], dir.path().join("report (1).pdf"));
    assert_eq!(landed[1], dir.path().join("report (2).pdf"));
    assert_eq!(std::fs::read(&landed[1]).unwrap(), b"second");
}

pub(super) fn live_position(
    id: &str,
    at: i64,
    sequence: i64,
    latitude: f64,
    quoting: Option<&str>,
) -> (Arc<wa::Message>, MessageInfo) {
    const PEER: &str = super::receipt_tests::PEER;
    let message = {
        let mut proto = wa::Message::default();
        proto.live_location_message = MessageField::some({
            let mut proto = wa::message::LiveLocationMessage::default();
            proto.degrees_latitude = Some(latitude);
            proto.degrees_longitude = Some(-0.12);
            proto.sequence_number = Some(sequence);
            proto.jpeg_thumbnail = Some(vec![sequence as u8]);
            proto.context_info = quoting
                .map(|id| {
                    MessageField::some({
                        let mut proto = wa::ContextInfo::default();
                        proto.stanza_id = Some(id.into());
                        proto
                    })
                })
                .unwrap_or_default();
            proto
        });
        proto
    };
    let info = MessageInfo {
        id: id.into(),
        source: MessageSource {
            chat: PEER.parse().unwrap(),
            sender: PEER.parse().unwrap(),
            ..Default::default()
        },
        timestamp: whatsapp_rust::wacore::time::from_secs(at).unwrap(),
        ..Default::default()
    };
    (Arc::new(message), info)
}

/// What the phone sends linked devices in place of a live location: the
/// content is masked, and only the stanza's `mediatype` says what it is.
pub(super) fn masked_live_location() -> Arc<wa::Message> {
    Arc::new({
        let mut proto = wa::Message::default();
        proto.placeholder_message = MessageField::some({
            let mut proto = wa::message::PlaceholderMessage::default();
            proto.r#type =
                Some(wa::message::placeholder_message::PlaceholderType::MASK_LINKED_DEVICES);
            proto
        });
        proto.message_context_info = MessageField::some({
            let mut proto = wa::MessageContextInfo::default();
            proto.message_secret = Some(vec![7; 32]);
            proto
        });
        proto
    })
}

pub(super) fn live_location_info(id: &str, at: i64, source: MessageSource) -> MessageInfo {
    MessageInfo {
        id: id.into(),
        source,
        timestamp: whatsapp_rust::wacore::time::from_secs(at).unwrap(),
        media_type: Some(EncMediaType::LiveLocation),
        ..Default::default()
    }
}

pub(super) const GROUP: &str = "120363025246125888@g.us";

/// A contact in a chat, our phone in our own chat, and our phone and a
/// member in a group.
pub(super) fn live_location_sources(worker: &Worker) -> Vec<(&'static str, MessageSource, String)> {
    const PEER: &str = super::receipt_tests::PEER;
    let me = worker.me();
    let phone: Jid = me.parse().unwrap();
    vec![
        (
            "contact",
            MessageSource {
                chat: PEER.parse().unwrap(),
                sender: PEER.parse().unwrap(),
                ..Default::default()
            },
            PEER.to_owned(),
        ),
        (
            "self",
            MessageSource {
                chat: phone.clone(),
                sender: phone.clone(),
                is_from_me: true,
                recipient: Some(phone.clone()),
                ..Default::default()
            },
            me.clone(),
        ),
        (
            "group-mine",
            MessageSource {
                chat: GROUP.parse().unwrap(),
                sender: phone.clone(),
                is_from_me: true,
                is_group: true,
                ..Default::default()
            },
            GROUP.to_owned(),
        ),
        (
            "group-member",
            MessageSource {
                chat: GROUP.parse().unwrap(),
                sender: PEER.parse().unwrap(),
                is_group: true,
                ..Default::default()
            },
            GROUP.to_owned(),
        ),
    ]
}

#[tokio::test]
async fn newsletter_sends_are_rejected_before_reaching_the_client() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    worker
        .handle_command(Command::SendText {
            chat: "fixture@newsletter".into(),
            text: "Fixture".into(),
            quoting: None,
            mentions: Vec::new(),
            preview: None,
        })
        .await;
    assert!(matches!(events.try_recv().unwrap(), Event::Error(_)));
}

#[tokio::test]
async fn channel_mutes_from_the_server_mirror_into_the_archive() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    const MUTED: &str = "1@newsletter";
    const UNMUTED: &str = "2@newsletter";
    worker.archive.ensure_chat(MUTED, "Muted").unwrap();
    worker.archive.ensure_chat(UNMUTED, "Unmuted").unwrap();
    worker.archive.set_muted(UNMUTED, Some(0)).unwrap();
    worker
        .handle_command(Command::ChannelMutes(vec![
            (MUTED.into(), true),
            (UNMUTED.into(), false),
            ("unknown@newsletter".into(), true),
        ]))
        .await;
    let now = crate::util::now();
    assert!(worker.archive.chat(MUTED).unwrap().unwrap().muted(now));
    assert!(!worker.archive.chat(UNMUTED).unwrap().unwrap().muted(now));
    assert!(worker.archive.chat("unknown@newsletter").unwrap().is_none());
}

#[tokio::test]
async fn channel_names_from_the_server_replace_the_bare_id_and_stay() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    const CHANNEL: &str = "120363000000000001@newsletter";
    worker
        .archive
        .ensure_chat(CHANNEL, &fallback_name(CHANNEL))
        .unwrap();
    worker
        .handle_command(Command::ChannelNames {
            generation: worker.channel_list_generation,
            names: vec![
                (CHANNEL.into(), "Fixture news".into()),
                ("unknown@newsletter".into(), "Elsewhere".into()),
            ],
        })
        .await;
    let name = |worker: &Worker| worker.archive.chat(CHANNEL).unwrap().unwrap().name;
    assert_eq!(name(&worker), "Fixture news");
    assert!(worker.archive.chat("unknown@newsletter").unwrap().is_none());
    // A later message or contact update must not put the id back.
    worker.ensure_chat(CHANNEL, None);
    worker.refresh_chat_name(CHANNEL);
    assert_eq!(name(&worker), "Fixture news");
}

#[tokio::test]
async fn empty_channels_we_do_not_follow_are_dropped() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    const FOLLOWED: &str = "1@newsletter";
    const EMPTY: &str = "2@newsletter";
    const ACTIVE: &str = "3@newsletter";
    const GROUP: &str = "1-2@g.us";
    for id in [FOLLOWED, EMPTY, ACTIVE, GROUP] {
        worker.archive.ensure_chat(id, &fallback_name(id)).unwrap();
    }
    worker
        .archive
        .touch_activity(ACTIVE, 1_700_000_000)
        .unwrap();
    const UNNAMED: &str = "4@newsletter";
    worker
        .archive
        .ensure_chat(UNNAMED, &fallback_name(UNNAMED))
        .unwrap();
    worker
        .handle_command(Command::ChannelNames {
            generation: worker.channel_list_generation,
            names: vec![
                (FOLLOWED.into(), "Fixture news".into()),
                (UNNAMED.into(), " ".into()),
            ],
        })
        .await;
    let kept = |id| worker.archive.chat(id).unwrap().is_some();
    assert!(kept(FOLLOWED));
    assert!(kept(UNNAMED), "a followed channel without a name stays");
    assert_eq!(
        worker.archive.chat(UNNAMED).unwrap().unwrap().name,
        fallback_name(UNNAMED),
        "a blank name renames nothing"
    );
    assert!(!kept(EMPTY), "an empty channel we do not follow goes");
    assert!(kept(ACTIVE), "a channel that held messages stays");
    assert!(kept(GROUP), "only channels are affected");
}

#[tokio::test]
async fn an_earlier_connection_channel_list_changes_nothing() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    const CHANNEL: &str = "1@newsletter";
    const EMPTY: &str = "2@newsletter";
    worker
        .archive
        .ensure_chat(CHANNEL, &fallback_name(CHANNEL))
        .unwrap();
    worker
        .archive
        .ensure_chat(EMPTY, &fallback_name(EMPTY))
        .unwrap();
    let stale = worker.channel_list_generation;
    worker.channel_list_generation = stale.wrapping_add(1);
    worker
        .handle_command(Command::ChannelNames {
            generation: stale,
            names: vec![(CHANNEL.into(), "Old name".into())],
        })
        .await;
    assert_eq!(
        worker.archive.chat(CHANNEL).unwrap().unwrap().name,
        fallback_name(CHANNEL)
    );
    assert!(worker.archive.chat(EMPTY).unwrap().is_some());
}

pub(super) fn unconfirmed(worker: &mut Worker) {
    worker.privacy_ready = false;
    worker.privacy_confirmed = false;
    worker.privacy_reveal_at = Some(Instant::now() + PRIVACY_GRACE);
}

#[tokio::test]
async fn failed_presence_send_retries_when_the_window_state_repeats() {
    let (mut worker, _events, _, mut wa_events) = receipt_tests::worker();
    let directory = tempfile::tempdir().unwrap();
    let store = whatsapp_rust::store::SqliteStore::open(
        directory.path().join("session.db").to_str().unwrap(),
    )
    .await
    .unwrap();
    let bot = host_owned_presence(Bot::builder().with_backend(store))
        .build()
        .await
        .unwrap();
    let client = bot.client();
    client
        .persistence_manager()
        .process_command(whatsapp_rust::store::commands::DeviceCommand::SetPushName(
            "WhatsappBro".to_owned(),
        ))
        .await;
    worker.client = Some(client);
    worker.online_wanted = true;
    worker.online_sent = Some(true);
    worker.push_name_synced();
    assert!(
        worker.presence_in_flight,
        "push-name sync reannounces even an already confirmed state"
    );

    let RuntimeEvent::PresenceSent {
        generation,
        online,
        succeeded,
    } = tokio::time::timeout(Duration::from_secs(1), wa_events.recv())
        .await
        .unwrap()
        .unwrap()
    else {
        panic!("presence attempt should report its result");
    };
    assert!(online);
    assert!(!succeeded, "an unconnected client cannot send presence");
    worker.presence_sent(generation, online, succeeded);
    assert_eq!(worker.online_sent, None, "failed sends are not recorded");

    worker.set_online(true);
    assert!(
        worker.presence_in_flight,
        "repeating the wanted state retries an unsuccessful announcement"
    );

    worker.push_name_synced();
    assert!(worker.presence_refresh_pending);
    let RuntimeEvent::PresenceSent {
        generation,
        online,
        succeeded,
    } = tokio::time::timeout(Duration::from_secs(1), wa_events.recv())
        .await
        .unwrap()
        .unwrap()
    else {
        panic!("presence retry should report its result");
    };
    worker.presence_sent(generation, online, succeeded);
    assert!(
        worker.presence_in_flight,
        "push-name sync reannounces after an overlapping presence request"
    );
    assert!(!worker.presence_refresh_pending);
}

#[tokio::test]
async fn a_saved_profile_updates_our_name_and_about() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    worker
        .handle_command(Command::ProfileSaved {
            name: Some("Carmine".into()),
            about: Some("Busy".into()),
            picture: false,
        })
        .await;
    assert_eq!(worker.me_name.as_deref(), Some("Carmine"));
    assert_eq!(worker.me_about.as_deref(), Some("Busy"));
    assert!(events.try_iter().any(|event| matches!(
        event,
        Event::Me { name: Some(name), about: Some(about), .. }
            if name == "Carmine" && about == "Busy"
    )));
    // Clearing the About keeps the name.
    worker
        .handle_command(Command::ProfileSaved {
            name: None,
            about: Some(String::new()),
            picture: false,
        })
        .await;
    assert_eq!(worker.me_name.as_deref(), Some("Carmine"));
    assert_eq!(worker.me_about, None);
    assert_eq!(
        worker.archive.meta("me_about").unwrap().as_deref(),
        Some("")
    );
}

#[tokio::test]
async fn downloads_use_the_chosen_folder_and_fall_back_to_the_cache() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    let root = std::env::temp_dir().join(format!("whatsappbro-downloads-{}", std::process::id()));
    let chosen = root.join("Downloads/WhatsApp");
    worker
        .handle_command(Command::SetDownloadFolder(Some(chosen.clone())))
        .await;
    let chat = "200@s.whatsapp.net";
    worker.archive.ensure_chat(chat, "Alice").unwrap();
    let expected =
        download_folders::account_folder(&chosen, &worker.dirs.id, worker.me_pn.as_deref())
            .join("Alice");
    assert_eq!(worker.download_dir(chat), expected);
    assert!(
        expected.is_dir(),
        "account and chat folders are created when needed"
    );
    assert!(chosen.is_dir(), "the folder is created when needed");
    // A folder that cannot exist, such as one below a file, falls back.
    std::fs::write(root.join("file"), b"").unwrap();
    worker.download_folder = Some(root.join("file/inside"));
    assert_eq!(worker.download_dir(chat), worker.dirs.media_cache_dir());
    worker.download_folder = None;
    assert_eq!(worker.download_dir(chat), worker.dirs.media_cache_dir());
    let _ = std::fs::remove_dir_all(root);
}

/// Publication stays beside the destination, preserving names without a cache export.
#[tokio::test]
async fn organized_downloads_publish_once_without_overwriting() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    let root = tempfile::tempdir().unwrap();
    worker.download_folder = Some(root.path().to_owned());
    let chat = "200@s.whatsapp.net";
    worker.archive.ensure_chat(chat, "Alice").unwrap();
    let dir = worker.download_dir(chat);
    let path = named_media_path(&dir, "application/pdf", "report.pdf").unwrap();
    std::fs::write(&path, b"existing").unwrap();
    let (temporary, file) = temporary_attachment_file(&path).unwrap();
    drop(file);
    std::fs::write(&temporary, b"download").unwrap();
    let published = publish_beside(&temporary, &path).await.unwrap();
    assert_eq!(published, dir.join("report (1).pdf"));
    assert_eq!(std::fs::read(&path).unwrap(), b"existing");
    assert_eq!(std::fs::read(&published).unwrap(), b"download");
    assert!(!temporary.exists());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    assert!(!worker.dirs.media_cache_dir().join("report.pdf").exists());
    assert!(
        !worker
            .dirs
            .media_cache_dir()
            .join("report (1).pdf")
            .exists()
    );
}

/// Selecting an already-used root must not sweep a download started in this session.
#[tokio::test]
async fn chosen_folder_cleanup_runs_once_per_account_and_root() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    let root = tempfile::tempdir().unwrap();
    let dir =
        download_folders::account_folder(root.path(), &worker.dirs.id, worker.me_pn.as_deref())
            .join("Alice");
    std::fs::create_dir_all(&dir).unwrap();
    let partial = dir.join(".photo.0123456789abcdef.part");
    std::fs::write(&partial, b"old").unwrap();
    worker
        .handle_command(Command::SetDownloadFolder(Some(root.path().to_owned())))
        .await;
    assert!(
        !partial.exists(),
        "a restarted worker clears crash leftovers"
    );
    std::fs::write(&partial, b"active").unwrap();
    worker
        .handle_command(Command::SetDownloadFolder(None))
        .await;
    worker
        .handle_command(Command::SetDownloadFolder(Some(root.path().to_owned())))
        .await;
    assert_eq!(std::fs::read(&partial).unwrap(), b"active");
}

/// A local staging failure switches to a writable cache before any network transfer.
#[tokio::test]
async fn unavailable_staging_uses_the_cache() {
    let root = tempfile::tempdir().unwrap();
    let blocked = root.path().join("blocked");
    std::fs::write(&blocked, b"not a directory").unwrap();
    let path = blocked.join("report.pdf");
    let cache = root.path().join("cache/message.pdf");
    assert!(stage_attachment(&path, None).await.is_err());
    let (actual, temporary, file) = stage_attachment(&path, Some(&cache)).await.unwrap();
    let staged = Staged(temporary.clone());
    assert_eq!(actual, cache);
    assert_eq!(temporary.parent(), cache.parent());
    drop(file);
    drop(staged);
    assert!(!temporary.exists());
    std::fs::write(root.path().join("cache-blocked"), b"blocked").unwrap();
    assert!(
        stage_attachment(&path, Some(&root.path().join("cache-blocked/file")))
            .await
            .is_err()
    );
}

/// A late publication failure preserves the verified bytes in one finished cache file.
#[tokio::test]
async fn failed_publication_uses_verified_bytes_in_the_cache() {
    let root = tempfile::tempdir().unwrap();
    let temporary = root.path().join(".verified.0123456789abcdef.part");
    let staged = Staged(temporary.clone());
    std::fs::write(&temporary, b"verified fixture").unwrap();
    let blocked = root.path().join("blocked");
    std::fs::write(&blocked, b"keep").unwrap();
    let path = blocked.join("report.pdf");
    let cache = root.path().join("cache/message.pdf");
    assert!(
        publish_download(&temporary, &path, true, None)
            .await
            .is_err()
    );
    let saved = publish_download(&temporary, &path, true, Some(&cache))
        .await
        .unwrap();
    assert_eq!(saved, cache);
    assert_eq!(std::fs::read(&saved).unwrap(), b"verified fixture");
    assert_eq!(std::fs::read(&blocked).unwrap(), b"keep");
    drop(staged);
    assert!(!temporary.exists());
    assert_eq!(
        std::fs::read_dir(cache.parent().unwrap()).unwrap().count(),
        1
    );
}

#[tokio::test]
async fn outgoing_view_once_photos_preserve_wire_metadata_without_caching_the_photo() {
    let directory = tempfile::tempdir().unwrap();
    let store = whatsapp_rust::store::SqliteStore::open(
        directory.path().join("session.db").to_str().unwrap(),
    )
    .await
    .unwrap();
    let bot = Bot::builder().with_backend(store).build().await.unwrap();
    let client = bot.client();
    let (mut worker, _events, _commands, _wa) = super::receipt_tests::worker();
    worker.client = Some(client.clone());
    let quote = Quoted {
        chat: None,
        id: "original".into(),
        sender: "15551234567@s.whatsapp.net".into(),
        sender_name: Some("Fixture".into()),
        summary: "Original".into(),
        labelled: Some(false),
        mentions: vec![],
    };
    let mut context = wa::ContextInfo::default();
    context.stanza_id = Some(quote.id.clone());
    context.participant = Some(quote.sender.clone());
    context.quoted_message = MessageField::some(wa::Message::text("Original"));
    for view_once in [false, true] {
        let cache = directory
            .path()
            .join(if view_once { "once" } else { "ordinary" });
        let mut prepared = Prepared {
            message: {
                let mut message = wa::Message::default();
                message.image_message = MessageField::some({
                    let mut image = wa::message::ImageMessage::default();
                    image.jpeg_thumbnail = Some(vec![1, 2, 3]);
                    image
                });
                message
            },
            content: Content::Image {
                motion: None,
                caption: None,
                media: media(Some(&"image/jpeg".to_owned()), Some(4), Some(1), Some(1)),
            },
            thumbnail: Some(vec![1, 2, 3]),
            bytes: vec![1, 2, 3, 4],
            mime: "image/jpeg".into(),
            file_name: None,
        };
        if view_once {
            mark_view_once_photo(&mut prepared).unwrap();
        }
        let (row, raw) = quoted_outbound(
            &client,
            "15551234567@s.whatsapp.net",
            "15550001111@s.whatsapp.net",
            &cache,
            prepared,
            Some("Caption".into()),
            vec!["15559876543@s.whatsapp.net".into()],
            Some((context.clone(), quote.clone())),
        )
        .await
        .unwrap();
        assert_eq!(row.quoted, Some(quote.clone()));
        if view_once {
            assert_eq!(
                row.content,
                Content::PhoneOnly {
                    view_once: true,
                    live_location: false,
                    once: Some(crate::model::OnceMedia::Photo),
                }
            );
            assert!(row.thumbnail.is_none());
            assert!(
                !cache.exists(),
                "view-once bytes must not be cached locally"
            );
        } else {
            let path = row.content.media().unwrap().path.as_ref().unwrap();
            assert_eq!(std::fs::read(path).unwrap(), [1, 2, 3, 4]);
            assert_eq!(row.thumbnail, Some(vec![1, 2, 3]));
        }
        let raw = wa::Message::decode_from_slice(&raw).unwrap();
        assert_eq!(raw.is_view_once(), view_once);
        let image = raw.image_message.as_option().unwrap();
        assert_eq!(image.view_once, view_once.then_some(true));
        assert_eq!(image.caption.as_deref(), Some("Caption"));
        let context = image.context_info.as_option().unwrap();
        assert_eq!(
            context.mentioned_jid,
            ["15559876543@s.whatsapp.net".to_owned()]
        );
        assert_eq!(context.stanza_id.as_deref(), Some("original"));
        assert_eq!(
            context.quoted_message.as_option().unwrap().text_content(),
            Some("Original")
        );
        let id = row.id.clone();
        worker.outbound(row.chat.clone(), row, raw.encode_to_vec(), None);
        let archived = wa::Message::decode_from_slice(
            &worker
                .archive
                .raw("15551234567@s.whatsapp.net", &id)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        let mut expected = raw.clone();
        if view_once {
            expected
                .image_message
                .as_option_mut()
                .unwrap()
                .jpeg_thumbnail = None;
        }
        assert_eq!(archived, expected);
        assert_eq!(
            raw.image_message.as_option().unwrap().jpeg_thumbnail,
            Some(vec![1, 2, 3]),
            "the message sent to WhatsApp must keep its thumbnail"
        );
    }
}

pub(super) fn composed_preview() -> crate::model::ComposedPreview {
    let mut jpeg = Vec::new();
    image::RgbImage::new(6, 4)
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .expect("jpeg");
    crate::model::ComposedPreview {
        preview: LinkPreview {
            url: "https://ex.com/a".into(),
            title: Some("Example".into()),
            description: Some("An example page".into()),
        },
        thumbnail: Some(jpeg),
    }
}

#[tokio::test]
async fn outgoing_preview_is_attached_and_stored_only_for_the_first_link() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    let text = "see https://ex.com/a, ok".to_owned();
    let (message, content, thumbnail) =
        worker.compose_text(text.clone(), None, &[], Some(composed_preview()));
    assert!(message.extended_text_message.is_set());
    assert!(matches!(
        content,
        Content::Text {
            preview: Some(_),
            ..
        }
    ));
    assert_eq!(thumbnail, composed_preview().thumbnail);
    // A text whose first link changed carries no stale card.
    let (message, content, thumbnail) = worker.compose_text(
        "see https://other.com/".into(),
        None,
        &[],
        Some(composed_preview()),
    );
    assert!(!message.extended_text_message.is_set());
    assert!(matches!(content, Content::Text { preview: None, .. }));
    assert_eq!(thumbnail, None);
    worker.link_previews_disabled = true;
    let (message, _, thumbnail) =
        worker.compose_text(text, None, &[], Some(composed_preview()));
    assert!(!message.extended_text_message.is_set());
    assert_eq!(thumbnail, None);
}

#[tokio::test]
async fn fetch_refused_while_disabled() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    worker.link_previews_disabled = true;
    worker
        .handle_command(Command::FetchLinkPreview {
            url: "https://ex.com/a".into(),
        })
        .await;
    assert!(matches!(
        events.try_recv().unwrap(),
        Event::LinkPreview { preview: None, .. }
    ));
    assert!(worker.preview_fetch.is_none());
}

#[tokio::test]
async fn a_spot_sent_while_offline_goes_back_to_the_dialog() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    worker
        .handle_command(Command::SendLocation {
            chat: receipt_tests::PEER.into(),
            latitude: -23.5505,
            longitude: -46.6333,
            quoting: None,
        })
        .await;
    if let Event::SendRefused {
        unsent:
            Unsent::Location {
                latitude,
                longitude,
            },
        reason,
        ..
    } = events.try_recv().unwrap()
    {
        assert_eq!(latitude, -23.5505);
        assert_eq!(longitude, -46.6333);
        assert_eq!(reason, Refusal::Offline);
    } else {
        panic!("a refusal carries the spot back to the dialog");
    }
}

mod part_1;
mod part_2;
mod part_3;
mod part_4;
pub(in crate::backend::worker) mod receipt_tests;

use part_3::chat_removal_tests;
