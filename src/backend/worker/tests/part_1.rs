use super::*;


/// A shutdown queued behind a search keeps the commands before it, which
/// is how an unsent draft survives quitting while the search was scanning.
#[test]
fn a_shutdown_behind_a_search_keeps_the_commands_queued_before_it() {
    let behind = behind_a_search(vec![
        Command::SearchMessages { query: "a".into() },
        Command::SearchMessages { query: "ab".into() },
        Command::SaveDraft {
            chat: "1@s.whatsapp.net".into(),
            text: "unsent".into(),
        },
        Command::Shutdown,
    ]);
    assert!(behind.shutdown, "the shutdown is reported after the rest");
    assert!(behind.pending.is_none(), "a shutdown drops the scan");
    assert!(
        matches!(
            behind.run.as_slice(),
            [Command::SaveDraft { text, .. }] if text == "unsent"
        ),
        "the draft queued before the shutdown still runs: {:?}",
        behind.run
    );
}

/// Removing the account ends the worker and the window joins it, so a
/// scan queued behind the removal is dropped rather than freezing it.
#[test]
fn a_search_behind_an_account_removal_is_dropped() {
    let behind = behind_a_search(vec![
        Command::SearchMessages { query: "a".into() },
        Command::RemoveAccount,
    ]);
    assert!(behind.removed, "the removal is reported");
    assert!(behind.pending.is_none(), "the removal drops the scan");
    assert!(
        matches!(behind.run.as_slice(), [Command::RemoveAccount]),
        "the removal itself still runs: {:?}",
        behind.run
    );
}

/// Nothing in the queue ends the worker: the newest search runs.
#[test]
fn a_queue_that_does_not_end_the_worker_keeps_the_newest_search() {
    let behind = behind_a_search(vec![
        Command::SearchMessages { query: "a".into() },
        Command::SearchMessages { query: "ab".into() },
    ]);
    assert_eq!(behind.pending.as_deref(), Some("ab"));
    assert!(behind.run.is_empty(), "{:?}", behind.run);
}

/// Tiles keep a small animated WebP, falling back to the MP4 rendition.
#[test]
fn gif_thumbnails_prefer_webp_then_mp4() {
    let webp = serde_json::json!({
        "fixed_width_small": {"webp": "small.webp", "mp4": "small.mp4"}
    });
    assert_eq!(gif_rendition(&webp), Some(("small.webp".into(), "webp")));
    let wide = serde_json::json!({"fixed_width": {"webp": "wide.webp"}});
    assert_eq!(gif_rendition(&wide), Some(("wide.webp".into(), "webp")));
    let mp4 = serde_json::json!({
        "fixed_width_small": {"webp": null, "mp4": "small.mp4"}
    });
    assert_eq!(gif_rendition(&mp4), Some(("small.mp4".into(), "mp4")));
}

/// A GIF thumbnail reaches its cache path only once it is fully written.
#[test]
fn gif_cache_writes_are_published_after_the_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("thumb.webp");
    assert_eq!(store_gif(&path, b"complete"), Some(path.clone()));
    assert_eq!(std::fs::read(&path).unwrap(), b"complete");
    assert!(
        std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .all(|entry| !entry.file_name().to_string_lossy().ends_with(".part"))
    );
}

/// A failed GIF thumbnail publish leaves no staging file behind.
#[test]
fn failed_gif_cache_publish_leaves_no_partial_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("thumb.webp");
    std::fs::create_dir(&path).unwrap();
    assert_eq!(store_gif(&path, b"partial"), None);
    assert!(path.is_dir());
    assert!(
        std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .all(|entry| !entry.file_name().to_string_lossy().ends_with(".part"))
    );
}

#[test]
fn the_registered_number_comes_from_whatsapps_answer() {
    let pn = |user: &str| Jid::pn(user);
    // The answer names the account by its registered number, without the ninth digit.
    assert_eq!(
        registered_number("5571988887777", &pn("557188887777"), None),
        "557188887777"
    );
    // A privacy id answer carries the number beside it.
    let lid: Jid = "200000000000001@lid".parse().unwrap();
    assert_eq!(
        registered_number("5571988887777", &lid, Some(&pn("557188887777"))),
        "557188887777"
    );
    // An answer that names no phone number leaves the typed one.
    assert_eq!(
        registered_number("5571988887777", &lid, None),
        "5571988887777"
    );
    assert_eq!(
        registered_number("15550000001", &pn("15550000001"), None),
        "15550000001"
    );
}

/// Checks that album export never overwrites existing files or colliding attachment names.
#[test]
fn saving_an_album_preserves_existing_files_and_repeated_names() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.png");
    let folder = root.path().join("saved");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(&source, b"synthetic picture").unwrap();
    std::fs::write(folder.join("photo.png"), b"keep this file").unwrap();
    let first = save_album_copy(&source, &folder, "photo.png").unwrap();
    let second = save_album_copy(&source, &folder, "photo.png").unwrap();
    assert_eq!(first.file_name().unwrap(), "photo (2).png");
    assert_eq!(second.file_name().unwrap(), "photo (3).png");
    assert_eq!(
        std::fs::read(folder.join("photo.png")).unwrap(),
        b"keep this file"
    );
    assert_eq!(std::fs::read(first).unwrap(), b"synthetic picture");
    assert_eq!(std::fs::read(second).unwrap(), b"synthetic picture");
}

/// A failed derived-row write keeps the album backfill retryable and preserves local paths.
#[test]
fn failed_album_backfill_retries_without_losing_downloaded_media() {
    let (mut worker, _events, _inbox, _wa) = super::receipt_tests::worker();
    let chat = "album-fixture@g.us";
    worker.archive.ensure_chat(chat, "Fixture").unwrap();
    let mut row = crate::archive::tests::message(chat, "photo", 100, false);
    let path = PathBuf::from("synthetic-photo.png");
    let mut attachment = media(None, None, None, None);
    attachment.path = Some(path.clone());
    row.content = Content::Image {
        motion: None,
        caption: Some("Synthetic caption".into()),
        media: attachment,
    };
    let raw = album_member("album-parent");
    worker
        .archive
        .insert_message(&row, Some(&raw.encode_to_vec()))
        .unwrap();
    crate::archive::tests::set_derived_update_failure(&worker.archive, true);
    worker.backfill_media_albums();
    assert!(worker.archive.meta("media_albums").unwrap().is_none());
    crate::archive::tests::set_derived_update_failure(&worker.archive, false);
    worker.backfill_media_albums();
    assert_eq!(
        worker.archive.meta("media_albums").unwrap().as_deref(),
        Some("1")
    );
    let stored = worker.archive.message(chat, "photo").unwrap().unwrap();
    assert_eq!(
        stored.content.media().unwrap().album.as_deref(),
        Some("album-parent")
    );
    assert_eq!(stored.content.media().unwrap().path.as_ref(), Some(&path));
}

/// Checks that derived media retains the protocol album parent used for grouping.
#[test]
fn album_parent_is_kept_on_derived_media() {
    let parent = "album-parent";
    let base = album_member(parent);
    assert_eq!(
        album_media(&base, media(None, None, None, None))
            .album
            .as_deref(),
        Some(parent)
    );
    assert_eq!(
        album_media(&wa::Message::default(), media(None, None, None, None)).album,
        None
    );
}

/// A motion photo sent inside an album is one album member with its clip,
/// and the clip, which reads the same association field, never becomes a
/// member or a message of its own.
#[test]
fn a_motion_photo_in_an_album_is_one_member_and_its_clip_is_not() {
    use wa::message_association::AssociationType;
    let mut photo = album_member("album-parent");
    photo.image_message = MessageField::some({
        let mut image = wa::message::ImageMessage::default();
        image.mimetype = Some("image/jpeg".into());
        image.context_info = MessageField::some({
            let mut context = wa::ContextInfo::default();
            context.paired_media_type =
                Some(wa::context_info::PairedMediaType::MOTION_PHOTO_PARENT);
            context
        });
        image
    });
    let Some(Content::Image { media, motion, .. }) = classify(&photo) else {
        panic!("the photo is a picture");
    };
    assert_eq!(media.album.as_deref(), Some("album-parent"));
    assert!(motion.is_some(), "the photo keeps its motion clip");

    // The clip names the photo, not the album, as its parent.
    let mut clip = album_member("photo");
    clip.message_context_info
        .as_option_mut()
        .and_then(|context| context.message_association.as_option_mut())
        .unwrap()
        .association_type = Some(AssociationType::MOTION_PHOTO);
    clip.associated_child_message = MessageField::some({
        let mut wrapper = wa::message::FutureProofMessage::default();
        wrapper.message = MessageField::some({
            let mut child = wa::Message::default();
            child.video_message = MessageField::some({
                let mut video = wa::message::VideoMessage::default();
                video.mimetype = Some("video/mp4".into());
                video
            });
            child
        });
        wrapper
    });
    assert_eq!(classify(&clip), None, "the clip is not a message");
    assert_eq!(
        motion_clip(&clip).map(|(parent, _)| parent).as_deref(),
        Some("photo")
    );
    // Even with the album's association on its wrapper, the paired clip
    // stays the photo's clip.
    let mut wrapped = clip.clone();
    wrapped
        .message_context_info
        .as_option_mut()
        .and_then(|context| context.message_association.as_option_mut())
        .unwrap()
        .association_type = Some(AssociationType::MEDIA_ALBUM);
    wrapped
        .associated_child_message
        .as_option_mut()
        .and_then(|wrapper| wrapper.message.as_option_mut())
        .and_then(|child| child.video_message.as_option_mut())
        .unwrap()
        .context_info = MessageField::some({
        let mut context = wa::ContextInfo::default();
        context.paired_media_type = Some(wa::context_info::PairedMediaType::MOTION_PHOTO_CHILD);
        context
    });
    assert_eq!(classify(&wrapped), None);
}

#[test]
fn only_phone_playable_audio_is_sent_as_an_audio_message() {
    let sent_as = |name: &str| {
        let mime = mime_guess2::from_path(name)
            .first_or_octet_stream()
            .to_string();
        whatsapp_audio_mime(&mime)
    };
    assert_eq!(sent_as("song.mp3"), Some("audio/mpeg"));
    assert_eq!(sent_as("memo.m4a"), Some("audio/mp4"));
    assert_eq!(sent_as("clip.aac"), Some("audio/aac"));
    assert_eq!(sent_as("note.ogg"), Some("audio/ogg"));
    assert_eq!(sent_as("note.opus"), Some("audio/ogg"));
    // These would arrive as an unplayable audio message converted on the
    // phone, not as the file that was attached (#162).
    for document in ["take.wav", "album.flac", "loop.aiff", "old.wma", "x.weba"] {
        assert_eq!(sent_as(document), None, "{document}");
    }
}

#[test]
fn a_played_receipt_reaches_our_own_devices_with_read_receipts_off() {
    // Read receipts on: the sender is told.
    assert!(played_receipt_goes(true, false));
    // Off, and whatsapp-rust knows: it sends played-self, to our own
    // devices only, so the phone marks the message heard (#501).
    assert!(played_receipt_goes(false, true));
    // Off, but the library does not know yet: it would tell the sender.
    assert!(!played_receipt_goes(false, false));
}

#[test]
fn only_mp4_video_is_sent_as_a_video_message() {
    let video = |name: &str| {
        let mime = mime_guess2::from_path(name)
            .first_or_octet_stream()
            .to_string();
        whatsapp_video_mime(&mime)
    };
    assert!(video("clip.mp4"));
    // WhatsApp drops these as video messages, so the recipient got
    // nothing (#553); they go as documents instead.
    for document in ["clip.mov", "clip.webm", "clip.mkv", "clip.avi", "clip.wmv"] {
        assert!(!video(document), "{document}");
    }
}

#[test]
fn a_staging_file_is_removed_when_its_download_ends_unpublished() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.jpg");
    let (staging, mut file) = temporary_attachment_file(&path).unwrap();
    // A download dropped between writing and publishing leaves nothing,
    // however it ends; the guard removes the file even then.
    file.write_all(b"half").unwrap();
    drop(file);
    assert!(staging.is_file());
    drop(Staged(staging.clone()));
    assert!(!staging.exists());
}

#[test]
fn a_contact_update_keeps_its_whole_first_name() {
    const ID: &str = "15551234568@s.whatsapp.net";
    let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
    let update = |full: &str, first: &str| {
        wa_events::ContactUpdate::builder()
            .jid(Jid::pn("15551234568"))
            .timestamp(whatsapp_rust::wacore::time::from_millis_or_now(1))
            .action(Box::new({
                let mut proto = wa::sync_action_value::ContactAction::default();
                proto.full_name = Some(full.into());
                proto.first_name = Some(first.into());
                proto
            }))
            .from_full_sync(false)
            .build()
    };
    worker.on_contact_update(&update("My Dih", "My Dih"));
    let stored = worker.archive.contact(ID).expect("reads").expect("stored");
    assert_eq!(stored.first_name.as_deref(), Some("My Dih"));
    assert_eq!(worker.contacts[ID].first_name.as_deref(), Some("My Dih"));

    worker.on_contact_update(&update("My Dih", ""));
    assert_eq!(
        worker.contacts[ID].first_name, None,
        "an empty first name is none"
    );
    let stored = worker.archive.contact(ID).expect("reads").expect("stored");
    assert_eq!(stored.first_name, None);
}

#[test]
fn the_contact_replay_brings_first_names_saved_before_they_were_kept() {
    const ID: &str = "15551234568@s.whatsapp.net";
    let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
    worker.first_names_recovered = false;
    // Synced before first names were kept: the full name alone.
    let contact = Contact {
        id: ID.into(),
        full_name: Some("Mary Ann Evans".into()),
        first_name: None,
        push_name: None,
    };
    worker.archive.upsert_contact(&contact).expect("stores");
    worker.contacts.insert(ID.into(), contact);
    // The snapshot replays the contact with its first name.
    worker.on_contact_update(
        &wa_events::ContactUpdate::builder()
            .jid(Jid::pn("15551234568"))
            .timestamp(whatsapp_rust::wacore::time::from_millis_or_now(1))
            .action(Box::new({
                let mut proto = wa::sync_action_value::ContactAction::default();
                proto.full_name = Some("Mary Ann Evans".into());
                proto.first_name = Some("Mary Ann".into());
                proto
            }))
            .from_full_sync(true)
            .build(),
    );
    let stored = worker.archive.contact(ID).expect("reads").expect("stored");
    assert_eq!(stored.first_name.as_deref(), Some("Mary Ann"));

    // An unfinished replay is asked again on the next connection.
    worker.first_names_recovering = true;
    worker.first_names_recovered(false);
    assert!(!worker.first_names_recovered && !worker.first_names_recovering);
    assert_eq!(
        worker
            .archive
            .meta(contact_names::FIRST_NAMES_RECOVERED)
            .unwrap(),
        None
    );
    // A finished one is never asked again.
    worker.first_names_recovered(true);
    assert!(worker.first_names_recovered);
    assert_eq!(
        worker
            .archive
            .meta(contact_names::FIRST_NAMES_RECOVERED)
            .unwrap()
            .as_deref(),
        Some("complete")
    );
}

#[test]
fn polish_refreshes_a_stale_quote_label_when_the_sender_id_is_unchanged() {
    const SENDER: &str = "15551234567@s.whatsapp.net";
    let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
    worker.contacts.insert(
        SENDER.into(),
        Contact {
            id: SENDER.into(),
            full_name: Some("Current Contact".into()),
            first_name: None,
            push_name: None,
        },
    );
    let mut message = message_quoting(SENDER, Some("+1 555 123 456 7"));

    worker.polish(&mut message);

    let quoted = message.quoted.expect("quote");
    assert_eq!(quoted.sender, SENDER);
    assert_eq!(quoted.sender_name.as_deref(), Some("Current Contact"));
}

#[test]
fn polish_preserves_an_archived_quote_label_for_an_unmapped_lid() {
    const SENDER: &str = "424242@lid";
    let (worker, _events, _inbox, _wa) = receipt_tests::worker();
    let mut message = message_quoting(SENDER, Some("~Archived Sender"));

    worker.polish(&mut message);

    let quoted = message.quoted.expect("quote");
    assert_eq!(quoted.sender, SENDER);
    assert_eq!(quoted.sender_name.as_deref(), Some("~Archived Sender"));
}

#[test]
fn quoted_privacy_id_mentions_follow_the_summary_to_the_phone_number() {
    const LID: &str = "987654321012345";
    const PN: &str = "15550003333";
    for listed in [true, false] {
        let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
        worker.lid_to_pn.insert(LID.into(), PN.into());
        let quoted = worker
            .quoted_of(&reply_quoting_a_lid_mention(listed))
            .expect("quote");
        assert_eq!(quoted.summary, format!("Photo: @{PN} looks sharp"));
        assert_eq!(
            quoted.mentions,
            vec![MentionRef {
                user: PN.into(),
                id: format!("{PN}@s.whatsapp.net"),
            }],
            "listed: {listed}"
        );
        let named = crate::markup::plain(
            &quoted.summary,
            &[crate::markup::Mention {
                user: quoted.mentions[0].user.clone(),
                name: "Mira".into(),
            }],
        );
        assert_eq!(named, "Photo: @Mira looks sharp");
    }
}

#[test]
fn polish_matches_archived_privacy_id_quote_mentions_to_the_summary() {
    const LID: &str = "987654321012345";
    const PN: &str = "15550003333";
    let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
    let mut message = message_quoting("15550002222@s.whatsapp.net", None);
    if let Some(quoted) = message.quoted.as_mut() {
        quoted.summary = format!("Photo: @{LID} looks sharp");
        quoted.mentions = vec![MentionRef {
            user: LID.into(),
            id: format!("{LID}@lid"),
        }];
    }

    // Before the mapping is known the privacy id still matches itself.
    worker.polish(&mut message);
    let quoted = message.quoted.as_ref().expect("quote");
    assert_eq!(quoted.mentions[0].user, LID);
    assert!(quoted.summary.contains(&format!("@{LID}")));

    worker.lid_to_pn.insert(LID.into(), PN.into());
    worker.polish(&mut message);
    let quoted = message.quoted.expect("quote");
    assert_eq!(quoted.summary, format!("Photo: @{PN} looks sharp"));
    assert_eq!(
        quoted.mentions,
        vec![MentionRef {
            user: PN.into(),
            id: format!("{PN}@s.whatsapp.net"),
        }]
    );
}

#[test]
fn fallback_names_read_as_phones_or_ids() {
    assert_eq!(
        fallback_name("393331234567@s.whatsapp.net"),
        "+39 333 123 4567"
    );
    assert_eq!(fallback_name("1-2@g.us"), "");
    assert_eq!(fallback_name("42@lid"), "42");
}

#[test]
fn limited_writer_never_grows_past_its_cap() {
    let mut writer = LimitedWriter::new(Cursor::new(Vec::new()), 3, None);
    writer.write_all(b"abc").expect("writes through the cap");
    let error = writer
        .write_all(b"d")
        .expect_err("rejects bytes past the cap");
    assert_eq!(error.to_string(), ATTACHMENT_LIMIT_ERROR);
    writer.truncate(0).expect("clears a failed attempt");
    writer
        .seek(SeekFrom::Start(0))
        .expect("rewinds after clearing");
    writer.write_all(b"xyz").expect("can retry after clearing");
}

/// A file read a byte at a time tells the window each percent once, and a
/// download of unknown length tells it nothing rather than a guess.
#[test]
fn progress_reports_each_percent_once() {
    let (sender, events) = std::sync::mpsc::channel();
    let mut tracked = progress(sender);
    for done in 0..=1000 {
        tracked.report(done, 1000);
    }
    assert_eq!(heard(&events), (0..=100).collect::<Vec<_>>());
    tracked.report(2000, 1000);
    assert!(heard(&events).is_empty(), "past the end stays at 100");
    tracked.report(5, 0);
    assert!(heard(&events).is_empty(), "an unknown size reports nothing");
}

/// A download sink reports how much of the declared length it holds, and
/// a retry that clears it starts again from nothing.
#[test]
fn limited_writer_reports_what_it_holds() {
    let (sender, events) = std::sync::mpsc::channel();
    let mut writer =
        LimitedWriter::new(Cursor::new(Vec::new()), 100, Some((progress(sender), 4)));
    writer.write_all(b"ab").expect("writes");
    writer.write_all(b"cd").expect("writes");
    assert_eq!(heard(&events), [50, 100]);
    writer.truncate(0).expect("clears a failed attempt");
    writer.seek(SeekFrom::Start(0)).expect("rewinds");
    writer.write_all(b"a").expect("writes again");
    assert_eq!(heard(&events), [25]);
}

/// An upload attempt that resumes at an offset sends the rest of the
/// ciphertext and counts what went before it.
#[test]
fn counted_upload_resumes_at_its_offset() {
    use std::io::Read;
    use whatsapp_rust::wacore::upload::UploadSource;
    let (sender, events) = std::sync::mpsc::channel();
    let source = Counted {
        data: Arc::new(b"abcd".to_vec()),
        progress: Arc::new(std::sync::Mutex::new(progress(sender))),
        gate: UploadGate::default(),
    };
    let mut rest = Vec::new();
    source
        .reader_from(2)
        .expect("reader")
        .read_to_end(&mut rest)
        .expect("reads");
    assert_eq!(rest, b"cd");
    assert_eq!(heard(&events), [100]);
    let mut none = Vec::new();
    source
        .reader_from(9)
        .expect("reader past the end")
        .read_to_end(&mut none)
        .expect("reads nothing");
    assert!(none.is_empty());
}

/// The time left follows the pace so far, and is not guessed in the
/// first second.
#[test]
fn seconds_left_follow_the_pace() {
    let second = Duration::from_secs(1);
    assert_eq!(seconds_left(second / 2, 10, 90), None, "too early");
    assert_eq!(seconds_left(second * 2, 0, 90), None, "nothing moved yet");
    assert_eq!(seconds_left(second * 2, 10, 90), Some(18));
    assert_eq!(seconds_left(second * 2, 30, 1), Some(1), "rounds up");
}

/// Cancelling an upload stops its next read, and an upload that has
/// ended can no longer be found to cancel.
#[test]
fn a_cancelled_upload_stops_reading() {
    use std::io::Read;
    use whatsapp_rust::wacore::upload::UploadSource;
    let (sender, _events) = std::sync::mpsc::channel();
    let gate = UploadGate::default();
    let uploading = Uploading::new(
        sender,
        Waker::default(),
        gate.clone(),
        "1@s.whatsapp.net".into(),
        "a.pdf".into(),
        None,
    );
    let source = Counted {
        data: Arc::new(b"abcd".to_vec()),
        progress: Arc::clone(&uploading.progress),
        gate: uploading.gate.clone(),
    };
    let mut reader = source.reader_from(0).expect("reader");
    let mut byte = [0];
    reader
        .read_exact(&mut byte)
        .expect("reads before cancelling");
    assert!(gate.cancel());
    assert!(uploading.cancelled());
    let error = reader.read(&mut byte).expect_err("stops after cancelling");
    assert_eq!(error.to_string(), UPLOAD_CANCELLED);
}

#[test]
fn the_download_deadline_grows_with_the_file() {
    assert_eq!(attachment_deadline(None), ATTACHMENT_TIMEOUT);
    assert_eq!(attachment_deadline(Some(1024)), ATTACHMENT_TIMEOUT);
    // 64 MiB at the slowest allowed rate takes 512 s more.
    assert_eq!(
        attachment_deadline(Some(ATTACHMENT_DOWNLOAD_LIMIT)),
        ATTACHMENT_TIMEOUT + Duration::from_secs(512)
    );
    let video = attachment_deadline(Some(2 * 1024 * 1024 * 1024));
    assert!(video > Duration::from_secs(4 * 60 * 60), "{video:?}");
}

#[test]
fn attachment_limit_rejects_only_oversized_metadata() {
    assert!(!attachment_is_too_large(None));
    assert!(!attachment_is_too_large(Some(ATTACHMENT_DOWNLOAD_LIMIT)));
    assert!(attachment_is_too_large(Some(ATTACHMENT_DOWNLOAD_LIMIT + 1)));
}

#[test]
fn attachment_staging_files_are_hidden_and_exclusive() {
    let directory = std::env::temp_dir().join(format!(
        "whatsappbro-attachment-staging-{}",
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&directory).expect("creates staging directory");
    let destination = directory.join("photo.jpg");
    let (first_path, first) = temporary_attachment_file(&destination).expect("first file");
    let (second_path, second) = temporary_attachment_file(&destination).expect("second file");
    assert_ne!(first_path, second_path);
    assert!(
        first_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with('.')
    );
    assert!(!destination.exists());
    drop((first, second));
    std::fs::write(&destination, b"complete attachment").expect("writes completed file");
    discard_attachment_staging(&directory);
    assert!(!first_path.exists());
    assert!(!second_path.exists());
    assert_eq!(
        std::fs::read(&destination).expect("reads completed file"),
        b"complete attachment"
    );
    std::fs::remove_dir_all(&directory).expect("removes staging directory");
}

#[test]
fn media_paths_keep_document_names_and_map_mimes() {
    let dir = Path::new("/cache");
    assert_eq!(
        media_path(dir, "1@s.whatsapp.net", "ABC", "image/jpeg", None),
        PathBuf::from("/cache/1_s_whatsapp_net-ABC.jpg")
    );
    assert_eq!(
        media_path(
            dir,
            "1@s.whatsapp.net",
            "ABC",
            "application/pdf",
            Some("tax return.pdf")
        ),
        PathBuf::from("/cache/ABC-tax_return.pdf")
    );
    assert_eq!(extension_for("audio/ogg; codecs=opus", None), "ogg");
    assert_eq!(extension_for("application/x-unknown", None), "x-unknown");
}

#[test]
fn documents_keep_their_names_in_the_download_folder() {
    let dir = Path::new("/downloads");
    let named = |name| named_media_path(dir, "application/pdf", name);
    assert_eq!(
        named("Tax return 2026.pdf"),
        Some(PathBuf::from("/downloads/Tax return 2026.pdf"))
    );
    assert_eq!(
        named("Résumé – Ada.PDF"),
        Some(PathBuf::from("/downloads/Résumé – Ada.pdf"))
    );
    assert_eq!(named("notes"), Some(PathBuf::from("/downloads/notes.pdf")));
    assert_eq!(
        named(r"..\..\evil:name?.pdf"),
        Some(PathBuf::from("/downloads/evil_name_.pdf"))
    );
    assert_eq!(
        named("../../.bashrc.pdf"),
        Some(PathBuf::from("/downloads/bashrc.pdf"))
    );
    assert_eq!(named("con.pdf"), Some(PathBuf::from("/downloads/_con.pdf")));
    assert_eq!(
        named("COM1.txt.pdf"),
        Some(PathBuf::from("/downloads/_COM1.txt.pdf"))
    );
    assert_eq!(named("..."), None);
    assert_eq!(named(" .pdf"), None);
    let long = "a".repeat(300) + ".pdf";
    let path = named(&long).unwrap();
    assert_eq!(path.file_name().unwrap().len(), 124);
    for hostile in [
        "../x.pdf",
        r"..\x.pdf",
        "/etc/x.pdf",
        r"C:\x.pdf",
        "a/b/c.pdf",
    ] {
        let path = named(hostile).unwrap();
        assert_eq!(path.parent(), Some(dir), "{hostile}");
    }
}

#[test]
fn numbered_copies_follow_the_file_managers() {
    let path = Path::new("/d/report.pdf");
    assert_eq!(numbered_path(path, 0), PathBuf::from("/d/report.pdf"));
    assert_eq!(numbered_path(path, 2), PathBuf::from("/d/report (2).pdf"));
    assert_eq!(
        numbered_path(Path::new("/d/notes"), 1),
        PathBuf::from("/d/notes (1)")
    );
}

#[test]
fn media_extensions_reject_path_syntax_and_invalid_values() {
    for extension in [
        "",
        "../",
        "../outside",
        r"..\",
        r"..\outside",
        "/tmp/outside",
        r"\outside",
        "C:outside",
        "C:/outside",
        r"C:\outside",
        r"\\server\share\outside",
        "//server/share/outside",
        "jpg:stream",
        "tar.gz",
        "..jpg",
        ".",
        "..",
        " jpg",
        "jpg ",
        "j pg",
        "jpg\t",
        "jpg\n",
        "jp\0g",
        "pñg",
        "ｐｎｇ",
        "jpg_",
        "12345678901234567",
    ] {
        assert_eq!(safe_extension(extension), "bin", "{extension:?}");
        let mime = format!("application/{extension}");
        assert_eq!(extension_for(&mime, None), "bin", "{mime:?}");
    }
    for mime in ["", "png", "application", "application/"] {
        assert_eq!(extension_for(mime, None), "bin", "{mime:?}");
    }
    for name in [
        "file.",
        "file./outside",
        r"file.\outside",
        r"file.\..\outside",
        "file.C:outside",
        "file.C:/outside",
        r"file.C:\outside",
        r"file.\\host\share",
        "file.jpg:stream",
        "file.jpg ",
        "file.jp g",
        "file.jp\tg",
        "file.jp\ng",
        "file.jp\0g",
        "file.pñg",
        "file.jpg_",
        "file.12345678901234567",
        "file..",
    ] {
        // Invalid filename suffixes must not fall through to a valid MIME.
        assert_eq!(extension_for("image/jpeg", Some(name)), "bin", "{name:?}");
    }
}

#[test]
fn media_extensions_preserve_common_formats_and_length_boundary() {
    for extension in [
        "jpg",
        "jpeg",
        "png",
        "webp",
        "gif",
        "mp4",
        "3gp",
        "ogg",
        "opus",
        "mp3",
        "m4a",
        "aac",
        "wav",
        "pdf",
        "txt",
        "docx",
        "xlsx",
        "zip",
        "x-unknown",
        "1234567890123456",
    ] {
        let uppercase = extension.to_ascii_uppercase();
        assert_eq!(safe_extension(&uppercase), extension);
        assert_eq!(
            extension_for(&format!("application/{uppercase}"), None),
            extension
        );
        assert_eq!(
            extension_for(
                "application/octet-stream",
                Some(&format!("file.{uppercase}"))
            ),
            extension
        );
    }
    // Multiple dots in a document's name are fine; only its last suffix is used.
    assert_eq!(
        extension_for("application/gzip", Some("archive.tar.gz")),
        "gz"
    );
    assert_eq!(extension_for("image/jpeg", Some("no-extension")), "jpg");
}

#[test]
fn media_paths_and_staging_stay_direct_children_for_hostile_metadata() {
    let dir = Path::new("cache").join("media");
    for input in [
        "../",
        "../outside",
        r"..\",
        r"..\outside",
        "/tmp/outside",
        r"C:\outside",
        "C:outside",
        r"\\server\share\outside",
        "jpg:stream",
        "tar.gz",
        "",
        "12345678901234567",
        "pñg",
        "jpg ",
        r"photo.x\..\..\outside",
        "../photo.jpg",
        r"..\photo.jpg",
    ] {
        for name in [None, Some(input)] {
            let path = media_path(&dir, input, input, &format!("image/{input}"), name);
            for candidate in [path.clone(), temporary_attachment_path(&path)] {
                assert_eq!(candidate.parent(), Some(dir.as_path()), "{candidate:?}");
                let relative = candidate.strip_prefix(&dir).unwrap();
                assert_eq!(relative.components().count(), 1);
                // Enforce Windows safety even when these tests run on Unix.
                let filename = relative.to_str().unwrap();
                assert!(
                    filename.bytes().all(|byte| byte.is_ascii_alphanumeric()
                        || matches!(byte, b'_' | b'-' | b'.')),
                    "{filename:?}"
                );
                assert!(!filename.contains(".."));
                assert!(!filename.ends_with('.'));
            }
            assert_eq!(
                path.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .matches('.')
                    .count(),
                1
            );
        }
    }
}

#[test]
fn classification_covers_text_and_media() {
    let text = wa::Message::text("hello");
    assert_eq!(classify(&text), Some(Content::text("hello")));
    let image = {
        let mut proto = wa::Message::default();
        proto.image_message = whatsapp_rust::prelude::MessageField::some({
            let mut proto = wa::message::ImageMessage::default();
            proto.caption = Some("look".into());
            proto.mimetype = Some("image/jpeg".into());
            proto.file_length = Some(10);
            proto.width = Some(4);
            proto.height = Some(3);
            proto.jpeg_thumbnail = Some(vec![0xff, 0xd8]);
            proto
        });
        proto
    };
    match classify(&image) {
        Some(Content::Image { caption, media, .. }) => {
            assert_eq!(caption.as_deref(), Some("look"));
            assert_eq!(media.mime, "image/jpeg");
            assert_eq!((media.width, media.height), (Some(4), Some(3)));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(thumbnail_of(&image), Some(vec![0xff, 0xd8]));
    assert_eq!(classify(&wa::Message::default()), None);
}

#[test]
fn live_location_is_classified_separately_from_static_location() {
    let live = {
        let mut proto = wa::Message::default();
        proto.live_location_message = MessageField::some({
            let mut proto = wa::message::LiveLocationMessage::default();
            proto.degrees_latitude = Some(51.5074);
            proto.degrees_longitude = Some(-0.1278);
            proto.accuracy_in_meters = Some(24);
            proto.speed_in_mps = Some(1.4);
            proto.degrees_clockwise_from_magnetic_north = Some(90);
            proto.sequence_number = Some(7);
            proto.jpeg_thumbnail = Some(vec![0xff, 0xd8, 0xff]);
            proto
        });
        proto
    };
    match classify(&live) {
        Some(Content::LiveLocation {
            latitude,
            longitude,
            accuracy_m,
            speed_mps,
            heading_deg,
            sequence,
            ended,
            ..
        }) => {
            assert_eq!(latitude, 51.5074);
            assert_eq!(longitude, -0.1278);
            assert_eq!(accuracy_m, Some(24));
            assert_eq!(speed_mps, Some(1.4));
            assert_eq!(heading_deg, Some(90));
            assert_eq!(sequence, 7);
            assert!(!ended);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(thumbnail_of(&live), Some(vec![0xff, 0xd8, 0xff]));

    let start = {
        let mut proto = wa::Message::default();
        proto.location_message = MessageField::some({
            let mut proto = wa::message::LocationMessage::default();
            proto.degrees_latitude = Some(51.5);
            proto.degrees_longitude = Some(-0.12);
            proto.is_live = Some(true);
            proto
        });
        proto
    };
    assert!(matches!(
        classify(&start),
        Some(Content::LiveLocation {
            sequence: 0,
            ended: false,
            ..
        })
    ));

    let pinned = {
        let mut proto = wa::Message::default();
        proto.location_message = MessageField::some({
            let mut proto = wa::message::LocationMessage::default();
            proto.degrees_latitude = Some(51.5);
            proto.degrees_longitude = Some(-0.12);
            proto.name = Some("Ada's place".into());
            proto
        });
        proto
    };
    assert!(matches!(classify(&pinned), Some(Content::Location { .. })));
}

#[test]
fn live_location_positions_move_one_row_per_share() {
    const PEER: &str = super::receipt_tests::PEER;
    let (mut worker, _events, _inbox, _wa) = super::receipt_tests::worker();
    let start = crate::util::now() - 3_600;
    let ingest = |worker: &mut Worker, position: (Arc<wa::Message>, MessageInfo)| {
        worker.ingest(&position.0, &position.1);
    };
    let rows = |worker: &Worker| worker.archive.messages(PEER, None, 100).unwrap();
    let share = |worker: &Worker| worker.archive.message(PEER, "start").unwrap().unwrap();

    ingest(&mut worker, live_position("start", start, 1, 51.0, None));
    // Positions with ids of their own, named or not, move the share.
    ingest(&mut worker, live_position("p2", start + 60, 2, 51.1, None));
    ingest(
        &mut worker,
        live_position("p3", start + 120, 3, 51.2, Some("start")),
    );
    // A late, older position changes nothing.
    ingest(
        &mut worker,
        live_position("p2-late", start + 130, 2, 51.1, Some("start")),
    );
    assert_eq!(rows(&worker).len(), 1);
    let moved = share(&worker);
    assert_eq!(moved.timestamp, start, "the share keeps its place");
    assert_eq!(moved.thumbnail, Some(vec![3]));
    assert!(matches!(
        moved.content,
        Content::LiveLocation {
            latitude: 51.2,
            sequence: 3,
            updated,
            ..
        } if updated == start + 120
    ));

    // After a long silence, an unnamed position starts a new share.
    ingest(
        &mut worker,
        live_position("again", start + 120 + LIVE_LOCATION_GAP + 1, 1, 52.0, None),
    );
    assert_eq!(rows(&worker).len(), 2);
    assert!(matches!(
        share(&worker).content,
        Content::LiveLocation { latitude: 51.2, .. }
    ));
}

#[test]
fn a_live_location_that_quotes_a_message_does_not_replace_it() {
    const PEER: &str = super::receipt_tests::PEER;
    let (mut worker, _events, _inbox, _wa) = super::receipt_tests::worker();
    let now = crate::util::now();
    let text = {
        let mut proto = wa::Message::default();
        proto.conversation = Some("where are you?".into());
        proto
    };
    let (_, mut info) = live_position("question", now - 60, 0, 0.0, None);
    info.timestamp = whatsapp_rust::wacore::time::from_secs(now - 60).unwrap();
    worker.ingest(&Arc::new(text), &info);
    let (message, info) = live_position("answer", now, 1, 51.0, Some("question"));
    worker.ingest(&message, &info);
    assert!(matches!(
        worker
            .archive
            .message(PEER, "question")
            .unwrap()
            .unwrap()
            .content,
        Content::Text { .. }
    ));
    assert!(matches!(
        worker
            .archive
            .message(PEER, "answer")
            .unwrap()
            .unwrap()
            .content,
        Content::LiveLocation { .. }
    ));
}

#[test]
fn a_masked_live_location_shows_a_bubble_that_points_to_the_phone() {
    let (mut worker, _events, _inbox, _wa) = super::receipt_tests::worker();
    let now = crate::util::now();
    for (id, source, chat) in live_location_sources(&worker) {
        let from_me = source.is_from_me;
        worker.ingest(
            &masked_live_location(),
            &live_location_info(id, now - 600, source),
        );
        let stored = worker
            .archive
            .message(&chat, id)
            .unwrap()
            .unwrap_or_else(|| panic!("{id}: no bubble"));
        assert_eq!(
            stored.content,
            Content::PhoneOnly {
                view_once: false,
                live_location: true,
                once: None,
            },
            "{id}"
        );
        assert_eq!(stored.from_me, from_me, "{id}");
        assert!(
            worker
                .archive
                .chats()
                .unwrap()
                .iter()
                .any(|listed| listed.id == chat),
            "{id}: the chat is listed"
        );
    }
}

#[test]
fn a_masked_live_location_keeps_one_bubble_per_share() {
    const PEER: &str = super::receipt_tests::PEER;
    let (mut worker, _events, _inbox, _wa) = super::receipt_tests::worker();
    let now = crate::util::now();
    let source = || MessageSource {
        chat: PEER.parse().unwrap(),
        sender: PEER.parse().unwrap(),
        ..Default::default()
    };
    worker.ingest(
        &masked_live_location(),
        &live_location_info("start", now - 600, source()),
    );
    worker.ingest(
        &masked_live_location(),
        &live_location_info("next", now - 540, source()),
    );
    assert_eq!(worker.archive.messages(PEER, None, 10).unwrap().len(), 1);
    // Something said in between ends the share's run of bubbles.
    let mut info = live_location_info("chat", now - 300, source());
    info.media_type = None;
    worker.ingest(
        &Arc::new({
            let mut proto = wa::Message::default();
            proto.conversation = Some("on my way".into());
            proto
        }),
        &info,
    );
    worker.ingest(
        &masked_live_location(),
        &live_location_info("again", now, source()),
    );
    assert_eq!(worker.archive.messages(PEER, None, 10).unwrap().len(), 3);
}

#[test]
fn a_masked_position_marks_the_share_it_cannot_move() {
    const PEER: &str = super::receipt_tests::PEER;
    let (mut worker, _events, _inbox, _wa) = super::receipt_tests::worker();
    let start = crate::util::now() - 600;
    let source = || MessageSource {
        chat: PEER.parse().unwrap(),
        sender: PEER.parse().unwrap(),
        ..Default::default()
    };
    let ingest = |worker: &mut Worker, position: (Arc<wa::Message>, MessageInfo)| {
        worker.ingest(&position.0, &position.1);
    };
    // Whether the share's card says the phone holds the newer positions.
    let marked = |worker: &Worker| {
        let share = worker.archive.message(PEER, "start").unwrap().unwrap();
        match share.content {
            Content::LiveLocation { newer_on_phone, .. } => newer_on_phone,
            other => panic!("unexpected {other:?}"),
        }
    };
    // Ada shares where she is, and this device reads the position.
    ingest(&mut worker, live_position("start", start, 1, 51.0, None));
    assert!(!marked(&worker));
    // She moves, and the phone keeps the positions to itself.
    worker.ingest(
        &masked_live_location(),
        &live_location_info("masked", start + 60, source()),
    );
    assert_eq!(worker.archive.messages(PEER, None, 10).unwrap().len(), 1);
    assert!(
        marked(&worker),
        "the card says where the newer positions are"
    );
    // A position this device can read takes the notice back.
    ingest(
        &mut worker,
        live_position("p2", start + 120, 2, 51.1, Some("start")),
    );
    let rows = worker.archive.messages(PEER, None, 10).unwrap();
    assert_eq!(rows.len(), 1, "the share keeps its one row");
    assert!(!marked(&worker));
}

/// A history replay of the position a share started with reclassifies
/// the row the archive already holds, and that fresh classification
/// carries no newer readable position. It must not take back the notice
/// that the phone keeps the newer ones; a share the phone reports as
/// finished does.
#[test]
fn a_history_replay_keeps_the_live_location_notice() {
    const PEER: &str = super::receipt_tests::PEER;
    let (mut worker, _events, _inbox, _wa) = super::receipt_tests::worker();
    let start = 1_700_000_000;
    let source = || MessageSource {
        chat: PEER.parse().unwrap(),
        sender: PEER.parse().unwrap(),
        ..Default::default()
    };
    let (message, info) = live_position("start", start, 1, 51.0, None);
    worker.ingest(&message, &info);
    // The phone keeps the positions that follow to itself.
    worker.ingest(
        &masked_live_location(),
        &live_location_info("masked", start + 60, source()),
    );
    let marked = |worker: &Worker| {
        let share = worker.archive.message(PEER, "start").unwrap().unwrap();
        match share.content {
            Content::LiveLocation { newer_on_phone, .. } => newer_on_phone,
            other => panic!("unexpected {other:?}"),
        }
    };
    assert!(
        marked(&worker),
        "the card says where the newer positions are"
    );
    let replay = |worker: &mut Worker, finished: bool| {
        worker.apply_history(
            ParsedHistory {
                chats: vec![parse_conversation({
                    let mut proto = wa::Conversation::default();
                    proto.id = PEER.into();
                    proto.messages = vec![{
                        let mut proto = wa::HistorySyncMsg::default();
                        proto.message = MessageField::some({
                            let mut proto = wa::WebMessageInfo::default();
                            proto.key = MessageField::some({
                                let mut proto = wa::MessageKey::default();
                                proto.id = Some("start".into());
                                proto.from_me = Some(false);
                                proto.remote_jid = Some(PEER.into());
                                proto
                            });
                            proto.message = MessageField::some({
                                let mut proto = wa::Message::default();
                                proto.live_location_message = MessageField::some({
                                    let mut proto = wa::message::LiveLocationMessage::default();
                                    proto.degrees_latitude = Some(51.0);
                                    proto.degrees_longitude = Some(-0.12);
                                    proto.sequence_number = Some(1);
                                    proto.time_offset = finished.then_some(600);
                                    proto
                                });
                                proto
                            });
                            proto.message_timestamp = Some(start as u64);
                            proto.final_live_location = if finished {
                                MessageField::some({
                                    let mut proto = wa::message::LiveLocationMessage::default();
                                    proto.degrees_latitude = Some(51.0);
                                    proto.degrees_longitude = Some(-0.12);
                                    proto.sequence_number = Some(1);
                                    proto.time_offset = Some(600);
                                    proto
                                })
                            } else {
                                MessageField::default()
                            };
                            proto
                        });
                        proto
                    }];
                    proto
                })],
                push_names: Vec::new(),
                lids: Vec::new(),
                stickers: Vec::new(),
            },
            true,
        );
    };
    // The same unfinished position, replayed.
    replay(&mut worker, false);
    assert!(
        marked(&worker),
        "a replay with no newer readable position keeps the notice"
    );
    // The same position, this time as the share's last one.
    replay(&mut worker, true);
    assert!(
        !marked(&worker),
        "a share the phone reports as finished takes the notice back"
    );
}

/// A masked event that arrives out of order, older than the position the
/// card already shows, says nothing about the positions the phone keeps.
#[test]
fn an_out_of_order_masked_event_does_not_mark_the_card() {
    const PEER: &str = super::receipt_tests::PEER;
    let (mut worker, _events, _inbox, _wa) = super::receipt_tests::worker();
    let start = crate::util::now() - 600;
    let source = || MessageSource {
        chat: PEER.parse().unwrap(),
        sender: PEER.parse().unwrap(),
        ..Default::default()
    };
    let ingest = |worker: &mut Worker, position: (Arc<wa::Message>, MessageInfo)| {
        worker.ingest(&position.0, &position.1);
    };
    // Ada shares where she is, and this device reads both positions.
    ingest(&mut worker, live_position("start", start, 1, 51.0, None));
    ingest(
        &mut worker,
        live_position("p2", start + 300, 2, 51.1, Some("start")),
    );
    // A masked event from before that position arrives late.
    worker.ingest(
        &masked_live_location(),
        &live_location_info("masked", start + 60, source()),
    );
    let share = worker.archive.message(PEER, "start").unwrap().unwrap();
    assert!(
        matches!(
            share.content,
            Content::LiveLocation {
                newer_on_phone: false,
                updated,
                ..
            } if updated == start + 300
        ),
        "the card keeps the newer readable position: {:?}",
        share.content
    );
}

#[test]
fn other_masked_messages_say_they_are_on_the_phone() {
    const PEER: &str = super::receipt_tests::PEER;
    let (mut worker, _events, _inbox, _wa) = super::receipt_tests::worker();
    let mut info = live_location_info(
        "masked",
        crate::util::now(),
        MessageSource {
            chat: PEER.parse().unwrap(),
            sender: PEER.parse().unwrap(),
            ..Default::default()
        },
    );
    info.media_type = None;
    worker.ingest(&masked_live_location(), &info);
    assert_eq!(
        worker
            .archive
            .message(PEER, "masked")
            .unwrap()
            .unwrap()
            .content,
        Content::PhoneOnly {
            view_once: false,
            live_location: false,
            once: None,
        }
    );
}

#[test]
fn a_live_location_from_our_phone_shows_its_card() {
    let (mut worker, _events, _inbox, _wa) = super::receipt_tests::worker();
    let now = crate::util::now();
    let live = {
        let mut proto = wa::Message::default();
        proto.live_location_message = MessageField::some({
            let mut proto = wa::message::LiveLocationMessage::default();
            proto.degrees_latitude = Some(41.9028);
            proto.degrees_longitude = Some(12.4964);
            proto.accuracy_in_meters = Some(12);
            proto.sequence_number = Some(1);
            proto.jpeg_thumbnail = Some(vec![0xff, 0xd8]);
            proto
        });
        proto
    };
    for (id, source, chat) in live_location_sources(&worker) {
        // Our phone wraps what it sent for its linked devices.
        let message = if source.is_from_me {
            {
                let mut proto = wa::Message::default();
                proto.device_sent_message = MessageField::some({
                    let mut proto = wa::message::DeviceSentMessage::default();
                    proto.destination_jid = Some(chat.clone());
                    proto.message = MessageField::some({
                        let mut proto = wa::Message::default();
                        proto.ephemeral_message = MessageField::some({
                            let mut proto = wa::message::FutureProofMessage::default();
                            proto.message = MessageField::some(live.clone());
                            proto
                        });
                        proto
                    });
                    proto
                });
                proto
            }
        } else {
            live.clone()
        };
        let mut info = live_location_info(id, now - 60, source);
        info.media_type = None;
        worker.ingest(&Arc::new(message), &info);
        let stored = worker.archive.message(&chat, id).unwrap().unwrap();
        assert!(
            matches!(
                stored.content,
                Content::LiveLocation {
                    latitude: 41.9028,
                    ..
                }
            ),
            "{id}: {:?}",
            stored.content
        );
    }
}

#[test]
fn our_phones_unreadable_messages_leave_a_placeholder() {
    let (mut worker, _events, _inbox, _wa) = super::receipt_tests::worker();
    let now = crate::util::now();
    for (id, source, chat) in live_location_sources(&worker) {
        let from_me = source.is_from_me;
        let mut info = live_location_info(id, now - 60, source);
        info.media_type = None;
        worker.ingest_undecryptable(
            &info,
            wa_events::UnavailableType::Unknown,
            wa_events::DecryptFailMode::Show,
        );
        let stored = worker.archive.message(&chat, id).unwrap().unwrap();
        assert!(
            matches!(stored.content, Content::Unsupported { .. }),
            "{id}"
        );
        assert_eq!(stored.from_me, from_me, "{id}");
    }
    // A copy that names its live location says so, and the real content
    // replaces the placeholder once the phone resends it.
    let me = worker.me();
    let (_, self_chat, _) = live_location_sources(&worker).swap_remove(1);
    worker.ingest_undecryptable(
        &live_location_info("unreadable", now, self_chat.clone()),
        wa_events::UnavailableType::Unknown,
        wa_events::DecryptFailMode::Show,
    );
    assert_eq!(
        worker
            .archive
            .message(&me, "unreadable")
            .unwrap()
            .unwrap()
            .content,
        Content::PhoneOnly {
            view_once: false,
            live_location: true,
            once: None,
        }
    );
    let (message, _) = live_position("unreadable", now, 1, 45.0, None);
    let mut info = live_location_info("unreadable", now, self_chat.clone());
    info.unavailable_request_id = Some("pdo".into());
    worker.ingest(&message, &info);
    assert!(matches!(
        worker
            .archive
            .message(&me, "unreadable")
            .unwrap()
            .unwrap()
            .content,
        Content::LiveLocation { latitude: 45.0, .. }
    ));
    // Internal traffic the sender asked not to show stays hidden.
    worker.ingest_undecryptable(
        &live_location_info("hidden", now, self_chat),
        wa_events::UnavailableType::Unknown,
        wa_events::DecryptFailMode::Hide,
    );
    assert!(worker.archive.message(&me, "hidden").unwrap().is_none());
}

#[test]
fn history_reports_a_finished_live_location_as_ended() {
    let last = {
        let mut proto = wa::message::LiveLocationMessage::default();
        proto.degrees_latitude = Some(48.1);
        proto.degrees_longitude = Some(11.6);
        proto.sequence_number = Some(9);
        proto.time_offset = Some(600);
        proto
    };
    let content = finished_live_location(&last, 1_000);
    assert!(matches!(
        content,
        Content::LiveLocation {
            latitude: 48.1,
            sequence: 9,
            ended: true,
            updated: 1_600,
            ..
        }
    ));
}

#[test]
fn round_video_messages_are_marked_as_notes() {
    let clip = {
        let mut proto = wa::message::VideoMessage::default();
        proto.mimetype = Some("video/mp4".into());
        proto.seconds = Some(12);
        proto
    };
    let note = |content: Option<Content>| match content {
        Some(Content::Video { note, seconds, .. }) => {
            assert_eq!(seconds, Some(12));
            note
        }
        other => panic!("unexpected {other:?}"),
    };
    let round = {
        let mut proto = wa::Message::default();
        proto.ptv_message = MessageField::some(clip.clone());
        proto
    };
    assert!(note(classify(&round)));
    let plain = {
        let mut proto = wa::Message::default();
        proto.video_message = MessageField::some(clip);
        proto
    };
    assert!(!note(classify(&plain)));
}

#[test]
fn unsafe_preview_metadata_cannot_launch_a_desktop_handler() {
    let message = {
        let mut proto = wa::Message::default();
        proto.extended_text_message = MessageField::some({
            let mut proto = wa::message::ExtendedTextMessage::default();
            proto.text = Some("Read this".into());
            proto.matched_text = Some("file:///fixture.exe".into());
            proto.title = Some("An ordinary title".into());
            proto
        });
        proto
    };
    assert!(matches!(
        classify(&message),
        Some(Content::Text { preview: None, .. })
    ));
}

#[test]
fn the_video_half_of_a_motion_photo_is_not_a_message() {
    let child = |association_type| {
        let mut proto = wa::Message::default();
        proto.associated_child_message = MessageField::some({
            let mut proto = wa::message::FutureProofMessage::default();
            proto.message = MessageField::some({
                let mut proto = wa::Message::default();
                proto.video_message = MessageField::some({
                    let mut proto = wa::message::VideoMessage::default();
                    proto.mimetype = Some("video/mp4".into());
                    proto
                });
                proto
            });
            proto
        });
        proto.message_context_info = MessageField::some({
            let mut proto = wa::MessageContextInfo::default();
            proto.message_association = MessageField::some({
                let mut proto = wa::MessageAssociation::default();
                proto.association_type = Some(association_type);
                proto
            });
            proto
        });
        proto
    };
    use wa::message_association::AssociationType;
    assert_eq!(classify(&child(AssociationType::MOTION_PHOTO)), None);
    // Without the photo's id there is nothing to attach the clip to.
    assert_eq!(motion_clip(&child(AssociationType::MOTION_PHOTO)), None);
    let mut clip = child(AssociationType::MOTION_PHOTO);
    clip.message_context_info
        .as_option_mut()
        .and_then(|context| context.message_association.as_option_mut())
        .unwrap()
        .parent_message_key = MessageField::some({
        let mut proto = wa::MessageKey::default();
        proto.id = Some("photo".into());
        proto
    });
    assert_eq!(
        motion_clip(&clip).map(|(parent, _)| parent).as_deref(),
        Some("photo")
    );
    assert!(matches!(
        classify(&child(AssociationType::MEDIA_ALBUM)),
        Some(Content::Unsupported { .. })
    ));
}

/// Someone mentioning the group in their status sends the group a notice
/// the phone shows no message for, so it is not one here either (#595).
#[test]
fn a_group_status_mention_is_not_a_message() {
    let mut proto = wa::Message::default();
    proto.group_status_mention_message = MessageField::some({
        let mut proto = wa::message::FutureProofMessage::default();
        proto.message = MessageField::some(wa::Message::default());
        proto
    });
    assert_eq!(classify(&proto), None);
}
