use super::*;


#[test]
fn the_hd_copy_of_a_photo_or_video_is_not_a_message() {
    use wa::context_info::PairedMediaType;
    use wa::message_association::AssociationType;
    let copy = |association_type: Option<AssociationType>, video: bool| {
        let mut proto = wa::Message::default();
        proto.associated_child_message = MessageField::some({
            let mut proto = wa::message::FutureProofMessage::default();
            proto.message = MessageField::some({
                let mut proto = wa::Message::default();
                if video {
                    proto.video_message = MessageField::some({
                        let mut proto = wa::message::VideoMessage::default();
                        proto.mimetype = Some("video/mp4".into());
                        proto
                    });
                } else {
                    proto.image_message = MessageField::some({
                        let mut proto = wa::message::ImageMessage::default();
                        proto.mimetype = Some("image/jpeg".into());
                        proto
                    });
                }
                proto
            });
            proto
        });
        proto.message_context_info = MessageField::some({
            let mut proto = wa::MessageContextInfo::default();
            proto.message_association = MessageField::some({
                let mut proto = wa::MessageAssociation::default();
                proto.association_type = association_type;
                proto
            });
            proto
        });
        proto
    };
    assert_eq!(
        classify(&copy(Some(AssociationType::HD_IMAGE_DUAL_UPLOAD), false)),
        None
    );
    assert_eq!(
        classify(&copy(Some(AssociationType::HD_VIDEO_DUAL_UPLOAD), true)),
        None
    );
    assert_eq!(
        classify(&copy(Some(AssociationType::HEVC_VIDEO_DUAL_UPLOAD), true)),
        None
    );
    // A copy that names no association is still known by its media.
    let mut paired = copy(None, false);
    paired
        .associated_child_message
        .as_option_mut()
        .and_then(|wrapper| wrapper.message.as_option_mut())
        .and_then(|child| child.image_message.as_option_mut())
        .unwrap()
        .context_info = MessageField::some({
        let mut context = wa::ContextInfo::default();
        context.paired_media_type = Some(PairedMediaType::HD_IMAGE_CHILD);
        context
    });
    assert_eq!(classify(&paired), None);
    assert!(matches!(
        classify(&copy(None, false)),
        Some(Content::Image { .. })
    ));

    let direct_image = |association_type: Option<AssociationType>, paired: Option<PairedMediaType>| {
        let mut proto = wa::Message::default();
        proto.image_message = MessageField::some({
            let mut image = wa::message::ImageMessage::default();
            image.mimetype = Some("image/jpeg".into());
            if let Some(paired) = paired {
                image.context_info = MessageField::some({
                    let mut context = wa::ContextInfo::default();
                    context.paired_media_type = Some(paired);
                    context
                });
            }
            image
        });
        if association_type.is_some() {
            proto.message_context_info = MessageField::some({
                let mut context = wa::MessageContextInfo::default();
                context.message_association = MessageField::some({
                    let mut association = wa::MessageAssociation::default();
                    association.association_type = association_type;
                    association
                });
                context
            });
        }
        proto
    };
    assert_eq!(
        classify(&direct_image(Some(AssociationType::HD_IMAGE_DUAL_UPLOAD), None)),
        None
    );
    assert_eq!(
        classify(&direct_image(None, Some(PairedMediaType::HD_IMAGE_CHILD))),
        None
    );
    assert!(matches!(
        classify(&direct_image(None, None)),
        Some(Content::Image { .. })
    ));
}

#[test]
fn privacy_recovery_hides_content_until_a_successful_replay() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    const PEER: &str = "fixture@s.whatsapp.net";
    unconfirmed(&mut worker);
    worker.archive.ensure_chat(PEER, "Fixture").unwrap();
    worker.emit_chats();
    assert!(events.try_recv().is_err());
    worker.archive.set_locked_at(PEER, true, 100).unwrap();
    worker.preferences_recovered(0, true, true);
    assert!(worker.privacy_ready);
    assert!(worker.privacy_confirmed);
    assert_eq!(
        worker
            .archive
            .meta("chat_privacy_ready_v1")
            .unwrap()
            .as_deref(),
        Some("complete")
    );
    let chats = events
        .try_iter()
        .find_map(|event| match event {
            Event::Chats(chats) => Some(chats),
            _ => None,
        })
        .unwrap();
    assert!(chats[0].locked);
}

/// A call that arrives while the lock state is unknown waits, then rings once it is known.
///
/// Emitting it during recovery would take the window with a chat the interface cannot yet
/// judge private, naming a hidden caller. It is withheld instead and re-sent by
/// `reveal_private_content`, so the call still rings rather than being dropped for the whole
/// recovery.
#[test]
fn a_call_withheld_during_privacy_recovery_rings_once_the_locks_are_known() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    const PEER: &str = "fixture@s.whatsapp.net";
    worker.archive.ensure_chat(PEER, "Fixture").unwrap();
    let call = crate::calls::Call::test_snapshot(PEER);
    let update = call.update();
    worker.call = Some(calls::CallRuntime::new(call, None));
    unconfirmed(&mut worker);
    // The update is withheld: the chat's lock state is not known yet.
    worker.emit(Event::Call(Box::new(update)));
    assert!(events.try_recv().is_err(), "the call waits for the locks");
    // Recovery completes and re-sends it, so a call that arrived mid-recovery still rings.
    worker.preferences_recovered(0, true, true);
    assert!(worker.privacy_ready);
    assert!(
        events
            .try_iter()
            .any(|event| matches!(event, Event::Call(_))),
        "the withheld call is re-sent once the locks are known"
    );
}

/// An album carries private thumbnails and paths, so it waits for the
/// same authorized replay the rest of the archive content waits for.
#[test]
fn an_album_is_withheld_until_lock_state_is_confirmed() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    const PEER: &str = "fixture@s.whatsapp.net";
    worker.archive.ensure_chat(PEER, "Fixture").unwrap();
    let row = Message {
        chat: PEER.into(),
        ..receipt_tests::own_message("photo", 100)
    };
    worker.archive.insert_message(&row, None).unwrap();
    unconfirmed(&mut worker);
    worker.emit_chat_media(PEER.into(), None);
    assert!(
        !events
            .try_iter()
            .any(|event| matches!(event, Event::ChatMedia { .. })),
        "no album is sent while lock state is unknown"
    );
    worker.preferences_recovered(0, false, false);
    worker.emit_chat_media(PEER.into(), None);
    assert!(
        events
            .try_iter()
            .any(|event| matches!(event, Event::ChatMedia { .. })),
        "the album arrives once lock state is confirmed"
    );
}
/// A chat opened while lock state was still being recovered asked for its
/// messages once; the answer was withheld, and the interface never asked
/// again, so the chat stayed empty until a new message came in (#180).
#[test]
fn transcript_reads_withheld_during_privacy_recovery_are_answered_once_shown() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    const GROUP: &str = "120363000000000001@g.us";
    worker.archive.ensure_chat(GROUP, "Fixture group").unwrap();
    for (id, timestamp) in [("first", 100), ("second", 200), ("third", 300)] {
        let row = Message {
            chat: GROUP.into(),
            ..receipt_tests::own_message(id, timestamp)
        };
        worker.archive.insert_message(&row, None).unwrap();
    }
    unconfirmed(&mut worker);
    worker.load_chat(GROUP.into(), None);
    worker.load_chat(GROUP.into(), Some((300, "third".into())));
    worker.load_until(GROUP.into(), "first".into(), (200, "second".into()));
    // Asking twice keeps one read.
    worker.load_chat(GROUP.into(), None);
    assert!(
        !events
            .try_iter()
            .any(|event| matches!(event, Event::Messages { .. })),
        "nothing private is sent while lock state is unknown"
    );
    worker.preferences_recovered(0, false, false);
    let pages: Vec<(Vec<String>, bool)> = events
        .try_iter()
        .filter_map(|event| match event {
            Event::Messages {
                chat,
                messages,
                older,
                ..
            } if chat == GROUP => Some((
                messages.into_iter().map(|message| message.id).collect(),
                older,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        pages,
        vec![
            (vec!["first".into(), "second".into(), "third".into()], false),
            (vec!["first".into(), "second".into()], true),
            (vec!["first".into()], true),
        ]
    );
    assert!(worker.withheld_pages.is_empty());
}

/// The info panel's listing is private content too: asked for while
/// lock state is unknown, it is answered once content is shown, so the
/// panel does not wait forever (as the transcript did in #180).
#[test]
fn media_listings_withheld_during_privacy_recovery_are_answered_once_shown() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    const PEER: &str = "fixture@s.whatsapp.net";
    worker.archive.ensure_chat(PEER, "Fixture").unwrap();
    unconfirmed(&mut worker);
    worker.load_chat_media(PEER.into(), 7);
    worker.load_chat_media(PEER.into(), 7);
    assert!(
        !events
            .try_iter()
            .any(|event| matches!(event, Event::ChatShared { .. })),
        "nothing private is sent while lock state is unknown"
    );
    worker.preferences_recovered(0, false, false);
    let answered: Vec<u64> = events
        .try_iter()
        .filter_map(|event| match event {
            Event::ChatShared { request, result } => {
                assert_eq!(result.expect("listed").chat, PEER);
                Some(request)
            }
            _ => None,
        })
        .collect();
    assert_eq!(answered, [7], "asked twice, answered once");
    assert!(worker.withheld_pages.is_empty());
}

/// History toward a replied message that cannot be read answers with
/// one event that carries the error: the chat stops waiting for older
/// history, and the jump that asked hears that error and nothing else,
/// however the window's frames split the events.
#[test]
fn a_failed_read_toward_a_message_answers_with_its_error_in_one_event() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    const GROUP: &str = "120363000000000001@g.us";
    worker.archive.ensure_chat(GROUP, "Fixture group").unwrap();
    for (id, timestamp) in [("first", 100), ("second", 200), ("third", 300)] {
        let row = Message {
            chat: GROUP.into(),
            ..receipt_tests::own_message(id, timestamp)
        };
        worker.archive.insert_message(&row, None).unwrap();
    }
    // The target reads; a message between it and the page does not.
    worker
        .archive
        .execute_for_tests("UPDATE messages SET content = x'00' WHERE id = 'second'");
    let _: Vec<_> = events.try_iter().collect();
    for (id, unread) in [
        ("first", "Could not read the chat"),
        ("gone", "This message is not stored on this computer"),
    ] {
        worker.load_until(GROUP.into(), id.into(), (300, "third".into()));
        let answer: Vec<String> = events
            .try_iter()
            .filter_map(|event| match event {
                Event::Messages { chat, .. } if chat == GROUP => Some("page".to_owned()),
                Event::HistoryUnavailable { chat, error } if chat == GROUP => Some(error),
                Event::Error(error) => Some(format!("separate error: {error}")),
                _ => None,
            })
            .collect();
        assert_eq!(answer.len(), 1, "{id}: {answer:?}");
        assert!(answer[0].starts_with(unread), "{id}: {answer:?}");
    }
}

#[test]
fn failed_privacy_recovery_shows_known_state_and_keeps_retrying() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    const PEER: &str = "fixture@s.whatsapp.net";
    unconfirmed(&mut worker);
    worker.archive.ensure_chat(PEER, "Fixture").unwrap();
    worker.archive.set_locked_at(PEER, true, 100).unwrap();
    worker.preferences_recovered(0, false, false);
    assert!(worker.privacy_ready);
    assert!(!worker.privacy_confirmed);
    assert!(worker.privacy_retry > Instant::now());
    assert!(
        worker
            .archive
            .meta("chat_privacy_ready_v1")
            .unwrap()
            .is_none()
    );
    let events: Vec<_> = events.try_iter().collect();
    let chats = events
        .iter()
        .find_map(|event| match event {
            Event::Chats(chats) => Some(chats),
            _ => None,
        })
        .unwrap();
    assert!(chats[0].locked);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::Info(_)))
            .count(),
        1
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::Syncing(true)))
    );
    // A second failure warns no further.
    worker.preferences_recovered(0, false, false);
    assert_eq!(worker.privacy_attempts, 2);
}

#[test]
fn partial_settings_recovery_confirms_locks_but_retries_next_start() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    unconfirmed(&mut worker);
    worker.preferences_recovered(0, true, false);
    assert!(worker.privacy_ready);
    assert!(worker.privacy_confirmed);
    assert!(
        worker
            .archive
            .meta("chat_privacy_ready_v1")
            .unwrap()
            .is_none()
    );
}

#[test]
fn unconfirmed_privacy_shows_content_after_the_grace_period() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    unconfirmed(&mut worker);
    worker.reveal_unconfirmed_after_grace();
    assert!(!worker.privacy_ready);
    assert!(events.try_recv().is_err());
    worker.privacy_reveal_at = Some(Instant::now());
    worker.reveal_unconfirmed_after_grace();
    assert!(worker.privacy_ready);
    assert!(worker.privacy_reveal_at.is_none());
    assert!(
        events
            .try_iter()
            .any(|event| matches!(event, Event::Info(_)))
    );
}

#[test]
fn leaving_the_window_waits_before_going_unavailable() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    worker.set_online(true);
    worker.set_online(false);
    assert!(!worker.unavailable_due());
    worker.online_changed = Instant::now() - PRESENCE_LINGER;
    worker.set_online(false);
    assert!(
        worker.unavailable_due(),
        "repeating the same state does not restart the wait"
    );
    worker.online_sent = Some(false);
    assert!(!worker.unavailable_due(), "announced once per connection");
    worker.set_online(true);
    assert!(!worker.unavailable_due());
}

#[test]
fn an_account_without_about_text_loads_none() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    worker.archive.set_meta("me_about", "").unwrap();
    worker.load_state();
    assert_eq!(worker.me_about, None);
    worker.archive.set_meta("me_about", "Busy").unwrap();
    worker.load_state();
    assert_eq!(worker.me_about.as_deref(), Some("Busy"));
}

/// Canonical phone and privacy ids name the same destination, including groups.
#[test]
fn download_folders_use_canonical_chat_names() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    let root = tempfile::tempdir().unwrap();
    worker.download_folder = Some(root.path().to_owned());
    let chat = "200@s.whatsapp.net";
    worker.archive.ensure_chat(chat, "Alice").unwrap();
    worker.learn_lid("9", "200");
    let path = worker.download_dir(chat);
    assert_eq!(path, worker.download_dir("9@lid"));
    assert_eq!(path.file_name().unwrap(), "Alice");

    let group = "100-200@g.us";
    worker.archive.ensure_chat(group, "Family").unwrap();
    assert_eq!(worker.download_dir(group).file_name().unwrap(), "Family");

    // Another chat with the same name gets its own folder beside it.
    let namesake = "300@s.whatsapp.net";
    worker.archive.ensure_chat(namesake, "Alice").unwrap();
    assert_eq!(
        worker.download_dir(namesake).file_name().unwrap(),
        "Alice (2)"
    );
    assert_eq!(worker.download_dir(chat), path);

    // An inaccessible nested chat folder also uses the ordinary cache.
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, b"blocked").unwrap();
    assert_eq!(worker.download_dir(chat), worker.dirs.media_cache_dir());
}

/// The account's folder is its phone number, whichever form of our own
/// identity WhatsApp reports, and the privacy id alone never moves it.
#[test]
fn the_account_download_folder_stays_put_across_identity_forms() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    let root = tempfile::tempdir().unwrap();
    worker.download_folder = Some(root.path().to_owned());
    let chat = "200@s.whatsapp.net";
    worker.archive.ensure_chat(chat, "Alice").unwrap();
    worker.me_pn = Some("15550001111@s.whatsapp.net".into());
    worker.me_lid = None;
    let first = worker.download_dir(chat);
    assert_eq!(first, root.path().join("+15550001111").join("Alice"));
    worker.me_lid = Some("1001@lid".into());
    assert_eq!(worker.download_dir(chat), first);
    worker.me_pn = Some("15550001111:3@s.whatsapp.net".into());
    assert_eq!(worker.download_dir(chat), first);
}

/// Existing account/chat links must fall back without creating anything outside the root.
#[cfg(unix)]
#[test]
fn linked_download_directories_use_the_cache() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    worker.download_folder = Some(root.path().to_owned());
    let chat = "200@s.whatsapp.net";
    worker.archive.ensure_chat(chat, "Alice").unwrap();
    let folder =
        download_folders::account_folder(root.path(), &worker.dirs.id, worker.me_pn.as_deref())
            .join("Alice");
    let account = folder.parent().unwrap();
    std::os::unix::fs::symlink(outside.path(), account).unwrap();
    assert_eq!(worker.download_dir(chat), worker.dirs.media_cache_dir());
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    std::fs::remove_file(account).unwrap();
    std::fs::create_dir(account).unwrap();
    std::os::unix::fs::symlink(outside.path(), &folder).unwrap();
    assert_eq!(worker.download_dir(chat), worker.dirs.media_cache_dir());
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn view_once_placeholders_say_they_open_only_on_the_phone() {
    let (mut worker, _events, _, _) = receipt_tests::worker();
    for (id, unavailable, expected) in [
        (
            "once",
            wa_events::UnavailableType::ViewOnce,
            Some(Content::PhoneOnly {
                view_once: true,
                live_location: false,
                once: None,
            }),
        ),
        (
            "bot",
            wa_events::UnavailableType::Bot,
            Some(Content::PhoneOnly {
                view_once: false,
                live_location: false,
                once: None,
            }),
        ),
        ("later", wa_events::UnavailableType::Unknown, None),
    ] {
        let info = MessageInfo {
            id: id.into(),
            source: MessageSource {
                chat: "200@s.whatsapp.net".parse().unwrap(),
                sender: "200@s.whatsapp.net".parse().unwrap(),
                ..Default::default()
            },
            timestamp: whatsapp_rust::wacore::time::from_secs(100).unwrap(),
            ..Default::default()
        };
        worker.ingest_undecryptable(&info, unavailable, wa_events::DecryptFailMode::Show);
        let stored = worker
            .archive
            .message("200@s.whatsapp.net", id)
            .unwrap()
            .unwrap()
            .content;
        match expected {
            Some(content) => assert_eq!(stored, content),
            None => assert!(matches!(stored, Content::Unsupported { .. })),
        }
    }
}

/// View-once media that arrives whole, in any of its wrappers or with
/// only the inline flag, is filed as the view-once placeholder for its
/// kind, never as an attachment to download. The same wrapper around an
/// interactive message, or around plain media, changes nothing else.
#[test]
fn view_once_media_becomes_a_placeholder_for_its_kind() {
    use crate::model::OnceMedia;
    let photo = || {
        let mut proto = wa::message::ImageMessage::default();
        proto.mimetype = Some("image/jpeg".into());
        proto
    };
    let wrap = |inner: wa::Message| {
        let mut proto = wa::message::FutureProofMessage::default();
        proto.message = MessageField::some(inner);
        proto
    };
    let image = |view_once| {
        let mut proto = wa::Message::default();
        proto.image_message = MessageField::some({
            let mut proto = photo();
            proto.view_once = view_once;
            proto
        });
        proto
    };
    let placeholder = |kind| {
        Some(Content::PhoneOnly {
            view_once: true,
            live_location: false,
            once: Some(kind),
        })
    };
    let wrapped = [
        {
            let mut proto = wa::Message::default();
            proto.view_once_message = MessageField::some(wrap(image(None)));
            proto
        },
        {
            let mut proto = wa::Message::default();
            proto.view_once_message_v2 = MessageField::some(wrap(image(Some(true))));
            proto
        },
        {
            let mut proto = wa::Message::default();
            proto.view_once_message_v2_extension = MessageField::some(wrap(image(None)));
            proto
        },
        image(Some(true)),
    ];
    for message in &wrapped {
        assert_eq!(classify(message), placeholder(OnceMedia::Photo));
    }
    let video = {
        let mut proto = wa::Message::default();
        proto.view_once_message_v2 = MessageField::some(wrap({
            let mut proto = wa::Message::default();
            proto.video_message = MessageField::some({
                let mut proto = wa::message::VideoMessage::default();
                proto.view_once = Some(true);
                proto
            });
            proto
        }));
        proto
    };
    assert_eq!(classify(&video), placeholder(OnceMedia::Video));
    let audio = |ptt| {
        let mut proto = wa::Message::default();
        proto.view_once_message_v2 = MessageField::some(wrap({
            let mut proto = wa::Message::default();
            proto.audio_message = MessageField::some({
                let mut proto = wa::message::AudioMessage::default();
                proto.ptt = Some(ptt);
                proto.view_once = Some(true);
                proto
            });
            proto
        }));
        proto
    };
    assert_eq!(classify(&audio(true)), placeholder(OnceMedia::Voice));
    assert_eq!(classify(&audio(false)), placeholder(OnceMedia::Audio));

    assert!(matches!(
        classify(&image(None)),
        Some(Content::Image { .. })
    ));
    assert!(matches!(
        classify(&image(Some(false))),
        Some(Content::Image { .. })
    ));
    let buttons = {
        let mut proto = wa::Message::default();
        proto.view_once_message = MessageField::some(wrap({
            let mut proto = wa::Message::default();
            proto.interactive_message = MessageField::some({
                let mut proto = wa::message::InteractiveMessage::default();
                proto.body = MessageField::some({
                    let mut proto = wa::message::interactive_message::Body::default();
                    proto.text = Some("Pick one".into());
                    proto
                });
                proto
            });
            proto
        }));
        proto
    };
    assert!(
        !matches!(classify(&buttons), Some(Content::PhoneOnly { .. })),
        "interactive messages share the wrapper and stay interactive"
    );
}

#[test]
fn starting_over_keeps_the_old_archive_and_forgets_the_link() {
    let root = std::env::temp_dir().join(format!("whatsappbro-start-over-{}", std::process::id()));
    let dirs = crate::paths::AppDirs::under(&root);
    dirs.ensure().unwrap();
    std::fs::write(dirs.archive_db(), b"encrypted").unwrap();
    let mut wal = dirs.archive_db().into_os_string();
    wal.push("-wal");
    std::fs::write(&wal, b"log").unwrap();
    std::fs::write(dirs.session_db(), b"keys").unwrap();
    let kept = set_aside_unreadable_archive(&dirs.as_account()).unwrap();
    assert_eq!(std::fs::read(&kept).unwrap(), b"encrypted");
    let mut kept_wal = kept.clone().into_os_string();
    kept_wal.push("-wal");
    assert_eq!(std::fs::read(kept_wal).unwrap(), b"log");
    assert!(!dirs.archive_db().exists());
    assert!(!dirs.session_db().exists());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn privacy_recovery_backs_off() {
    assert_eq!(privacy_backoff(1), Duration::from_secs(30));
    assert_eq!(privacy_backoff(2), Duration::from_secs(60));
    assert_eq!(privacy_backoff(4), Duration::from_secs(240));
    assert_eq!(privacy_backoff(40), Duration::from_secs(15 * 60));
}

#[test]
fn stale_privacy_recovery_cannot_expose_a_different_linked_account() {
    let (mut worker, events, _, _) = receipt_tests::worker();
    unconfirmed(&mut worker);
    worker.privacy_recovering = true;
    worker.privacy_generation = 1;
    worker.preferences_recovered(0, true, true);
    assert!(!worker.privacy_ready);
    assert!(worker.privacy_recovering);
    assert!(events.try_recv().is_err());
    assert!(
        worker
            .archive
            .meta("chat_privacy_ready_v1")
            .unwrap()
            .is_none()
    );
}

#[test]
fn link_previews_and_mentions_come_from_extended_text() {
    let message = {
        let mut proto = wa::Message::default();
        proto.extended_text_message = whatsapp_rust::prelude::MessageField::some({
            let mut proto = wa::message::ExtendedTextMessage::default();
            proto.text = Some("see spotifast.rocks @123456@lid".into());
            proto.matched_text = Some("https://spotifast.rocks/".into());
            proto.title = Some("spotifast.rocks".into());
            proto.description = Some("Spotify, native and fast".into());
            proto.context_info = whatsapp_rust::prelude::MessageField::some({
                let mut proto = wa::ContextInfo::default();
                proto.mentioned_jid = vec!["123456@lid".into()];
                proto
            });
            proto
        });
        proto
    };
    match classify(&message) {
        Some(Content::Text { preview, .. }) => {
            let preview = preview.expect("preview");
            assert_eq!(preview.url, "https://spotifast.rocks/");
            assert_eq!(preview.title.as_deref(), Some("spotifast.rocks"));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(mentioned_of(&message), vec!["123456@lid".to_owned()]);
}

#[test]
fn outgoing_preview_round_trips() {
    let p = composed_preview();
    let mut message = outgoing_text("look https://ex.com/a, ok".into(), None, &[]);
    attach_preview(&mut message, "https://ex.com/a", &p);
    assert_eq!(message.conversation, None);
    let extended = message.extended_text_message.as_option().expect("extended");
    assert_eq!(extended.text.as_deref(), Some("look https://ex.com/a, ok"));
    assert_eq!(extended.matched_text.as_deref(), Some("https://ex.com/a"));
    assert_eq!(extended.thumbnail_width, Some(6));
    assert_eq!(extended.thumbnail_height, Some(4));
    assert_eq!(
        classify(&message),
        Some(Content::Text {
            text: "look https://ex.com/a, ok".into(),
            preview: Some(p.preview.clone()),
        })
    );
    assert_eq!(thumbnail_of(&message), p.thumbnail);
}

#[test]
fn outgoing_preview_keeps_quote_and_mentions() {
    let mentions = vec![
        "491702222222@s.whatsapp.net".to_owned(),
        "491703333333@s.whatsapp.net".to_owned(),
    ];
    let mut quote = wa::ContextInfo::default();
    quote.stanza_id = Some("quoted".to_owned());
    let mut message = outgoing_text("hi https://ex.com/a".into(), Some(quote), &mentions);
    attach_preview(&mut message, "https://ex.com/a", &composed_preview());
    let context = context_of(&message).expect("context");
    assert_eq!(context.stanza_id.as_deref(), Some("quoted"));
    assert_eq!(context.mentioned_jid, mentions);
}

#[test]
fn outgoing_mentions_share_context_with_a_quote() {
    let mentions = vec!["491702222222@s.whatsapp.net".to_owned()];
    let message = outgoing_text(
        "hello @491702222222".to_owned(),
        Some({
            let mut proto = wa::ContextInfo::default();
            proto.stanza_id = Some("quoted".to_owned());
            proto
        }),
        &mentions,
    );

    assert_eq!(message.text_content(), Some("hello @491702222222"));
    let context = context_of(&message).expect("text context");
    assert_eq!(context.stanza_id.as_deref(), Some("quoted"));
    assert_eq!(context.mentioned_jid, mentions);
}

#[test]
fn a_spot_goes_out_as_a_location_and_comes_back_as_one() {
    let message = outgoing_location(-23.5505, -46.6333, None);
    let location = message.location_message.as_option().expect("a location");
    assert_eq!(location.degrees_latitude, Some(-23.5505));
    assert_eq!(location.degrees_longitude, Some(-46.6333));
    assert_eq!(location.is_live, None, "a spot is not a share that moves");
    assert_eq!(location.name, None);
    assert_eq!(location.address, None);

    // The reader on the other side reads the fields we wrote, so the spot
    // arrives as the spot.
    assert_eq!(
        classify(&message),
        Some(Content::Location {
            latitude: -23.5505,
            longitude: -46.6333,
            name: None,
            address: None,
        })
    );
}

#[test]
fn a_quoted_location_carries_the_quote_inside_it() {
    let message = outgoing_location(
        -23.5505,
        -46.6333,
        Some({
            let mut context = wa::ContextInfo::default();
            context.stanza_id = Some("quoted".to_owned());
            context
        }),
    );
    let context = context_of(&message).expect("location context");
    assert_eq!(context.stanza_id.as_deref(), Some("quoted"));
}

#[test]
fn mentioning_everyone_sets_its_bit_and_keeps_other_mentions() {
    let member = "491702222222@s.whatsapp.net".to_owned();
    let mentions = vec![crate::mentions::ALL_ID.to_owned(), member.clone()];
    let message = outgoing_text(
        "hello @all @491702222222".to_owned(),
        Some({
            let mut proto = wa::ContextInfo::default();
            proto.stanza_id = Some("quoted".to_owned());
            proto.non_jid_mentions = Some(2);
            proto
        }),
        &mentions,
    );
    let context = context_of(&message).expect("text context");
    assert_eq!(context.non_jid_mentions, Some(3));
    assert_eq!(context.mentioned_jid, vec![member.clone()]);
    assert_eq!(context.stanza_id.as_deref(), Some("quoted"));

    let plain = outgoing_text(
        "hello @all".to_owned(),
        Some({
            let mut proto = wa::ContextInfo::default();
            proto.non_jid_mentions = Some(2);
            proto
        }),
        &[],
    );
    assert_eq!(
        context_of(&plain).and_then(|context| context.non_jid_mentions),
        Some(2),
        "the word alone does not notify"
    );

    let (worker, _, _, _) = receipt_tests::worker();
    let recorded = worker.mentions_of(&recorded_mention_ids(&message));
    assert_eq!(
        recorded,
        vec![
            MentionRef {
                user: "491702222222".into(),
                id: member,
            },
            crate::mentions::everyone_ref(),
        ]
    );
}

#[test]
fn text_edits_notify_everyone_only_when_adding_the_mention() {
    let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
    let chat = "123@g.us".to_owned();
    let member = "12025550123@s.whatsapp.net".to_owned();
    worker.archive.ensure_chat(&chat, "Group").unwrap();
    worker
        .archive
        .set_group_info(&chat, None, std::slice::from_ref(&member), false)
        .unwrap();
    for previously_mentioned in [false, true] {
        let mut original = receipt_tests::own_message("edit-target", 1);
        original.chat = chat.clone();
        // The visible word alone must not suppress a newly added mention.
        original.content = Content::text("Original @all");
        if previously_mentioned {
            original.mentions.push(crate::mentions::everyone_ref());
        }
        worker.archive.insert_message(&original, None).unwrap();
        let (message, content, mentions) = worker
            .prepare_text_edit(
                &chat,
                &original.id,
                "Edited @all @12025550123".into(),
                vec![member.clone()],
            )
            .unwrap();
        assert_eq!(message.text_content(), Some("Edited @all @12025550123"));
        let context = context_of(&message).unwrap();
        assert_eq!(
            crate::mentions::flagged(context.non_jid_mentions),
            !previously_mentioned,
            "only a newly added everyone mention should notify"
        );
        assert_eq!(context.mentioned_jid, vec![member.clone()]);
        let unsent = worker
            .archive
            .message(&chat, &original.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            unsent.content, original.content,
            "nothing is stored before WhatsApp accepts the edit"
        );
        let generation = worker.begin_edit(&chat, &original.id);
        worker.edit_settled(
            chat.clone(),
            original.id.clone(),
            generation,
            Ok((content, mentions)),
        );
        let stored = worker
            .archive
            .message(&chat, &original.id)
            .unwrap()
            .unwrap();
        assert!(stored.edited);
        assert_eq!(stored.content, Content::text("Edited @all @12025550123"));
        assert_eq!(
            stored.mentions,
            worker.mentions_of(&[member.clone(), crate::mentions::ALL_ID.into()])
        );

        let (removed, content, mentions) = worker
            .prepare_text_edit(&chat, &original.id, "No mentions".into(), vec![])
            .unwrap();
        assert!(recorded_mention_ids(&removed).is_empty());
        let generation = worker.begin_edit(&chat, &original.id);
        worker.edit_settled(
            chat.clone(),
            original.id.clone(),
            generation,
            Ok((content, mentions)),
        );
        let stored = worker
            .archive
            .message(&chat, &original.id)
            .unwrap()
            .unwrap();
        assert!(stored.mentions.is_empty());
    }
}

/// A refused edit leaves the archive alone and puts the original back in
/// the bubble; a late answer to an older edit cannot replace a newer one,
/// and an edit from the phone wins over one still on its way from here.
#[test]
fn edits_reach_the_archive_only_once_whatsapp_accepts_them() {
    let (mut worker, events, _inbox, _wa) = receipt_tests::worker();
    let original = receipt_tests::own_message("edit-target", 1);
    let chat = original.chat.clone();
    let id = original.id.clone();
    worker.archive.insert_message(&original, None).unwrap();
    let stored = |worker: &Worker| worker.archive.message(&chat, &id).unwrap().unwrap();
    let text = |body: &str| (Content::text(body), Vec::new());
    let updates = |events: &std::sync::mpsc::Receiver<Event>| {
        std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                Event::MessageUpdated(message) => Some(message.content),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let refused = worker.begin_edit(&chat, &id);
    worker.edit_settled(chat.clone(), id.clone(), refused, Err("refused".into()));
    assert_eq!(stored(&worker).content, original.content);
    assert!(!stored(&worker).edited);
    assert_eq!(
        updates(&events),
        vec![original.content.clone()],
        "the bubble gets the original back"
    );

    let older = worker.begin_edit(&chat, &id);
    let newer = worker.begin_edit(&chat, &id);
    worker.edit_settled(chat.clone(), id.clone(), older, Err("refused".into()));
    assert!(
        updates(&events).is_empty(),
        "a newer edit is still on its way"
    );
    worker.edit_settled(chat.clone(), id.clone(), newer, Ok(text("Newer")));
    let older = worker.begin_edit(&chat, &id);
    let newest = worker.begin_edit(&chat, &id);
    worker.edit_settled(chat.clone(), id.clone(), newest, Ok(text("Newest")));
    worker.edit_settled(chat.clone(), id.clone(), older, Ok(text("Late")));
    assert_eq!(stored(&worker).content, Content::text("Newest"));
    assert!(stored(&worker).edited);

    let pending = worker.begin_edit(&chat, &id);
    worker.edits.remove(&(chat.clone(), id.clone()));
    worker.edit_settled(chat.clone(), id.clone(), pending, Ok(text("Stale")));
    assert_eq!(
        stored(&worker).content,
        Content::text("Newest"),
        "the phone's edit since stays"
    );
}

#[test]
fn mention_everyone_follows_the_group_gate() {
    let (worker, _, _, _) = receipt_tests::worker();
    let chat = "123@g.us";
    worker.archive.ensure_chat(chat, "Group").unwrap();
    assert!(!worker.wants_mention_all(chat, "hi @all"));
    worker
        .archive
        .set_group_info(chat, None, &["1@s.whatsapp.net".into()], false)
        .unwrap();
    assert!(worker.wants_mention_all(chat, "hi @all"));
    assert!(!worker.wants_mention_all(chat, "hi @alligator"));
    let many: Vec<String> = (0..33)
        .map(|index| format!("{index}@s.whatsapp.net"))
        .collect();
    worker
        .archive
        .set_group_info(chat, None, &many, false)
        .unwrap();
    assert!(!worker.wants_mention_all(chat, "hi @all"));
    worker.archive.set_group_rights(chat, true, true).unwrap();
    assert!(worker.wants_mention_all(chat, "hi @all"));
}

#[test]
fn forwarding_our_own_message_carries_no_forwarded_mark() {
    let original = wa::Message::text_with_context("good morning", wa::ContextInfo::default());
    let (forward, _) = outgoing_forward(&original, None, true);
    assert!(!forward.is_forwarded());
    assert_eq!(context_of(&forward).unwrap().forwarding_score, None);
    let (forward, _) = outgoing_forward(&original, None, false);
    assert!(forward.is_forwarded());
}

#[test]
fn forwarding_clears_only_the_everyone_bit() {
    let original = wa::Message::text_with_context("hello @all", {
        let mut proto = wa::ContextInfo::default();
        proto.non_jid_mentions = Some(3);
        proto
    });
    let (forward, _) = outgoing_forward(&original, None, false);
    let context = context_of(&forward).expect("forward context");
    assert_eq!(context.non_jid_mentions, Some(2));
    assert_eq!(context.is_forwarded, Some(true));
    assert!(recorded_mention_ids(&forward).is_empty());
}

/// A forward goes without the people its `@` tokens name, so nobody is
/// tagged again, and spells each token out as the name it goes by here,
/// so neither the destination nor our copy shows a bare number or
/// privacy id (#1048). The `@all` notification goes as before.
#[test]
fn forwarding_spells_out_mentions_instead_of_tagging_again() {
    let lid = "100000000001@lid".to_owned();
    let profile = "4915700000002@s.whatsapp.net".to_owned();
    let stranger = "4915700000003@s.whatsapp.net".to_owned();
    let unknown = "100000000009@lid".to_owned();
    let (mut worker, _, _, _) = receipt_tests::worker();
    let me = worker.me();
    let me_user = me.split('@').next().unwrap().to_owned();
    worker.me_name = Some("Carmine".into());
    worker
        .lid_to_pn
        .insert("100000000001".into(), "4915700000001".into());
    let contact = |id: &str, full: Option<&str>, push: Option<&str>| Contact {
        id: id.into(),
        full_name: full.map(Into::into),
        first_name: None,
        push_name: push.map(Into::into),
    };
    // The contact name wins over the profile name.
    worker.contacts.insert(
        "4915700000001@s.whatsapp.net".into(),
        contact(
            "4915700000001@s.whatsapp.net",
            Some("Ada Lovelace"),
            Some("Ada"),
        ),
    );
    worker
        .contacts
        .insert(profile.clone(), contact(&profile, None, Some("Grace")));

    let text = format!(
        "@100000000001 @4915700000002 @4915700000003 @100000000009 @{me_user}, see @all"
    );
    let mut source = wa::ContextInfo::default();
    source.mentioned_jid = vec![
        lid.clone(),
        profile.clone(),
        stranger.clone(),
        unknown.clone(),
        me.clone(),
    ];
    source.non_jid_mentions = Some(1);
    let original = wa::Message::text_with_context(text.clone(), source);

    let names = worker.forward_mention_names(original.get_base_message());
    let spelled = format!(
        "@Ada Lovelace @Grace @{} @100000000009 @Carmine, see @all",
        crate::util::phone("4915700000003")
    );
    let (mut forward, _) = outgoing_forward(&original, None, false);
    spell_out_body(&mut forward, &names);
    assert_eq!(forward.text_content(), Some(spelled.as_str()));
    let context = context_of(&forward).expect("forward context");
    assert!(context.mentioned_jid.is_empty(), "nobody is tagged again");
    assert_eq!(context.non_jid_mentions, None, "@all does not notify");
    assert!(recorded_mention_ids(&forward).is_empty());

    let mut content = Content::text(&text);
    spell_out_content(&mut content, &names);
    assert_eq!(content, Content::text(&spelled));

    // A caption is spelled out the same way, in the message and our copy.
    let mut picture = wa::Message::default();
    picture.image_message = MessageField::some({
        let mut proto = wa::message::ImageMessage::default();
        proto.caption = Some("look @100000000001".into());
        proto
    });
    spell_out_body(&mut picture, &names);
    assert_eq!(
        picture
            .image_message
            .as_option()
            .unwrap()
            .caption
            .as_deref(),
        Some("look @Ada Lovelace")
    );
}

#[test]
fn a_reply_does_not_keep_the_quoted_everyone_bit() {
    let quoted = wa::Message::text_with_context("hello @all", {
        let mut proto = wa::ContextInfo::default();
        proto.non_jid_mentions = Some(1);
        proto
    });
    let mut context = {
        let mut proto = wa::ContextInfo::default();
        proto.non_jid_mentions = Some(3);
        proto.quoted_message = MessageField::some(quoted);
        proto
    };
    silence_everyone(&mut context);
    assert_eq!(context.non_jid_mentions, Some(2));
    let quoted = context.quoted_message.as_option().expect("quoted");
    assert_eq!(
        context_of(quoted).and_then(|inner| inner.non_jid_mentions),
        None
    );

    let wrapped = {
        let mut proto = wa::Message::default();
        proto.ephemeral_message = MessageField::some({
            let mut proto = wa::message::FutureProofMessage::default();
            proto.message =
                MessageField::some(wa::Message::text_with_context("wrapped @all", {
                    let mut proto = wa::ContextInfo::default();
                    proto.non_jid_mentions = Some(3);
                    proto
                }));
            proto
        });
        proto
    };
    let mut context = {
        let mut proto = wa::ContextInfo::default();
        proto.quoted_message = MessageField::some(wrapped);
        proto
    };
    silence_everyone(&mut context);
    let quoted = context.quoted_message.as_option().unwrap();
    assert_eq!(quoted.text_content(), Some("wrapped @all"));
    assert_eq!(
        context_of(quoted.get_base_message()).and_then(|inner| inner.non_jid_mentions),
        Some(2)
    );
}

#[test]
fn sticker_messages_accept_quote_context() {
    let mut message = {
        let mut proto = wa::Message::default();
        proto.sticker_message = MessageField::some(wa::message::StickerMessage::default());
        proto
    };
    assert!(message.set_context_info({
        let mut proto = wa::ContextInfo::default();
        proto.stanza_id = Some("quoted".to_owned());
        proto
    }));

    let context = message
        .sticker_message
        .as_option()
        .and_then(|sticker| sticker.context_info.as_option())
        .expect("sticker context");
    assert_eq!(context.stanza_id.as_deref(), Some("quoted"));
}

#[test]
fn missing_or_disabled_expiration_leaves_message_normal() {
    for expiration in [None, Some(0)] {
        let mut message = wa::Message::text("hello");
        assert_eq!(apply_ephemeral_expiration(&mut message, expiration), None);
        assert_eq!(message.get_ephemeral_expiration(), None);
    }
}

#[test]
fn configured_expiration_is_added_to_text() {
    for expiration in [86_400, 604_800, 7_776_000] {
        let mut message = wa::Message::text("hello");
        assert_eq!(
            apply_ephemeral_expiration(&mut message, Some(expiration)),
            Some(expiration)
        );
        assert_eq!(message.get_ephemeral_expiration(), Some(expiration));
    }
}

#[test]
fn ephemeral_reply_preserves_quote_context() {
    let mut message = outgoing_text(
        "reply".to_owned(),
        Some({
            let mut proto = wa::ContextInfo::default();
            proto.stanza_id = Some("quoted".to_owned());
            proto
        }),
        &[],
    );

    apply_ephemeral_expiration(&mut message, Some(604_800));

    let context = context_of(&message).expect("context");
    assert_eq!(context.stanza_id.as_deref(), Some("quoted"));
    assert_eq!(context.expiration, Some(604_800));
}

#[test]
fn ephemeral_media_preserves_caption() {
    let mut message = {
        let mut proto = wa::Message::default();
        proto.image_message = MessageField::some({
            let mut proto = wa::message::ImageMessage::default();
            proto.caption = Some("look".to_owned());
            proto
        });
        proto
    };

    apply_ephemeral_expiration(&mut message, Some(7_776_000));

    let image = message.image_message.as_option().expect("image");
    assert_eq!(image.caption.as_deref(), Some("look"));
    assert_eq!(
        image
            .context_info
            .as_option()
            .and_then(|info| info.expiration),
        Some(7_776_000)
    );
}

/// Audio attachments must not acquire a forwarding label from their type,
/// and forwarding metadata must not change whether a clip is a voice note.
#[test]
fn audio_type_and_forwarding_metadata_are_independent() {
    for ptt in [None, Some(false), Some(true)] {
        let voice_note = ptt.unwrap_or(false);
        let forwarded_flag = {
            let mut proto = wa::ContextInfo::default();
            proto.is_forwarded = Some(true);
            proto
        };
        let forwarding_score = {
            let mut proto = wa::ContextInfo::default();
            proto.forwarding_score = Some(1);
            proto
        };
        for (context, forwarded) in [
            (None, false),
            (Some(wa::ContextInfo::default()), false),
            (Some(forwarded_flag), true),
            (Some(forwarding_score), true),
        ] {
            let mut audio = wa::message::AudioMessage::default();
            audio.ptt = ptt;
            audio.seconds = Some(52);
            audio.context_info = context.map(MessageField::some).unwrap_or_default();
            let mut message = wa::Message::default();
            message.audio_message = MessageField::some(audio);
            assert!(
                matches!(classify(&message), Some(Content::Audio { voice_note: note, .. }) if note == voice_note)
            );
            assert_eq!(forwarded_of(message.get_base_message()), forwarded);
        }
    }
}

#[test]
fn forwards_use_only_the_destination_timer() {
    let context = {
        let mut proto = wa::ContextInfo::default();
        proto.expiration = Some(7_776_000);
        proto.ephemeral_setting_timestamp = Some(123);
        proto.ephemeral_shared_secret = Some(vec![1, 2, 3]);
        proto.is_forwarded = Some(true);
        proto.forwarding_score = Some(2);
        proto
    };
    let text = wa::Message::text_with_context("forward me", context.clone());
    let image = {
        let mut proto = wa::Message::default();
        proto.image_message = MessageField::some({
            let mut proto = wa::message::ImageMessage::default();
            proto.caption = Some("caption".into());
            proto.direct_path = Some("/media/path".into());
            proto.context_info = MessageField::some(context.clone());
            proto
        });
        proto
    };
    let contacts = {
        let mut proto = wa::Message::default();
        proto.contacts_array_message = MessageField::some({
            let mut proto = wa::message::ContactsArrayMessage::default();
            proto.context_info = MessageField::some(context);
            proto
        });
        proto
    };
    for original in [text, image, contacts] {
        for timer in [None, Some(0), Some(86_400)] {
            let expected = timer.filter(|value| *value > 0);
            let (forward, expiration) = outgoing_forward(&original, timer, false);
            assert_eq!(expiration, expected);
            assert_eq!(forward.get_ephemeral_expiration(), expected);
            let context = context_of(&forward).unwrap();
            assert_eq!(context.expiration, expected);
            assert_eq!(context.ephemeral_setting_timestamp, None);
            assert_eq!(context.ephemeral_shared_secret, None);
            assert_eq!(context.is_forwarded, Some(true));
            assert_eq!(context.forwarding_score, Some(3));
            if let Some(image) = forward.image_message.as_option() {
                assert_eq!(image.caption.as_deref(), Some("caption"));
                assert_eq!(image.direct_path.as_deref(), Some("/media/path"));
            }
            assert_eq!(original.get_ephemeral_expiration(), Some(7_776_000));
        }
    }
}

/// Checks that forwarding retains content while removing source conversation delivery and quote state.
#[test]
fn forwarded_rows_keep_content_but_reset_conversation_state() {
    let source = Message {
        id: "source".into(),
        chat: "one@s.whatsapp.net".into(),
        sender: "one@s.whatsapp.net".into(),
        sender_name: Some("Ada".into()),
        from_me: false,
        timestamp: 10,
        content: Content::text("hello"),
        status: Delivery::Read,
        delivered_at: Some(11),
        read_at: Some(12),
        quoted: Some(Quoted {
            labelled: None,
            chat: None,
            id: "quoted".into(),
            sender: "two@s.whatsapp.net".into(),
            sender_name: Some("Bob".into()),
            summary: "earlier".into(),
            mentions: Vec::new(),
        }),
        reactions: vec![Reaction {
            sender: "two@s.whatsapp.net".into(),
            from_me: false,
            emoji: "👍".into(),
        }],
        history_order: None,
        edited: true,
        mentions: Vec::new(),
        forwarded: false,
        thumbnail: Some(vec![1]),
    };
    let mention = MentionRef {
        user: "3".into(),
        id: "3@s.whatsapp.net".into(),
    };

    let forwarded = forwarded_row(
        source,
        "target@g.us".into(),
        "me@s.whatsapp.net".into(),
        "new".into(),
        20,
        vec![mention.clone()],
        Some(vec![2]),
    );

    assert_eq!(forwarded.id, "new");
    assert_eq!(forwarded.chat, "target@g.us");
    assert_eq!(forwarded.sender, "me@s.whatsapp.net");
    assert!(forwarded.from_me && forwarded.forwarded);
    assert_eq!(forwarded.timestamp, 20);
    assert_eq!(forwarded.status, Delivery::Pending);
    assert!(forwarded.delivered_at.is_none() && forwarded.read_at.is_none());
    assert!(forwarded.quoted.is_none() && forwarded.reactions.is_empty());
    assert!(!forwarded.edited);
    assert_eq!(forwarded.mentions, vec![mention]);
    assert_eq!(forwarded.thumbnail, Some(vec![2]));
    assert_eq!(forwarded.content, Content::text("hello"));
}

#[test]
fn pictures_get_a_thumbnail_and_a_jpeg_body() {
    let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        300,
        200,
        image::Rgba([200, 30, 30, 255]),
    ));
    let jpeg = encode_jpeg(&image, 80).expect("encodes");
    assert_eq!(&jpeg[..2], &[0xff, 0xd8]);
    let thumbnail = thumbnail_jpeg(&image).expect("thumbnail");
    let small = image::load_from_memory(&thumbnail).expect("decodes");
    assert!(small.width() <= THUMBNAIL_SIDE && small.height() <= THUMBNAIL_SIDE);
}

#[test]
fn millisecond_timestamps_are_normalised() {
    assert_eq!(seconds(1_700_000_000), 1_700_000_000);
    assert_eq!(seconds(1_700_000_000_000), 1_700_000_000);
    assert_eq!(seconds(-1), 0);
}
