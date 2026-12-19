use super::*;


#[test]
fn late_privacy_mapping_respects_phone_chat_removal_and_moves_pending_deletions() {
    let archive = Archive::in_memory().unwrap();
    let lid = "9@lid";
    let phone = "1@s.whatsapp.net";
    archive.ensure_chat(lid, "Ada").unwrap();
    archive.ensure_chat(phone, "1").unwrap();
    archive
        .insert_message(&message(phone, "cleared", 100, false), None)
        .unwrap();
    archive.remove_chat_through(phone, 100, false).unwrap();
    archive
        .insert_message(&message(lid, "old-lid-copy", 100, false), None)
        .unwrap();
    archive
        .insert_message(&message(lid, "new-lid-copy", 200, false), None)
        .unwrap();
    archive
        .queue_message_removal("account", lid, "new-lid-copy")
        .unwrap();

    archive.put_lid("9", "1").unwrap();

    assert_eq!(
        archive
            .messages(phone, None, 50)
            .unwrap()
            .iter()
            .map(|message| message.id.as_str())
            .collect::<Vec<_>>(),
        ["new-lid-copy"]
    );
    assert_eq!(
        archive.pending_message_removals("account").unwrap(),
        [(phone.into(), "new-lid-copy".into())]
    );
}

#[test]
fn lock_versions_survive_restart_and_ignore_older_updates() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("fixture.db");
    let key = [37; 32];
    let id = "491700000001@s.whatsapp.net";
    {
        let archive = Archive::open_with_key(&path, &key).unwrap();
        archive.ensure_chat(id, "Ada").expect("chat");
        archive.set_locked_at(id, true, 200).unwrap();
    }
    let archive = Archive::open_with_key(&path, &key).unwrap();
    // An older replayed patch must not undo the newer lock.
    archive.set_locked_at(id, false, 100).unwrap();
    assert!(archive.chat(id).unwrap().unwrap().locked);
    archive.set_locked_at(id, false, 300).unwrap();
    assert!(!archive.chat(id).unwrap().unwrap().locked);
    // Upserts from history metadata never touch the lock state.
    archive.set_locked(id, true).unwrap();
    archive
        .upsert_chat(&Chat::new(id.into(), "History name".into()))
        .unwrap();
    assert!(archive.chat(id).unwrap().unwrap().locked);
}

#[test]
fn privacy_id_mapping_preserves_history_locks_but_respects_versioned_unlocks() {
    for existing in [false, true] {
        let archive = Archive::in_memory().unwrap();
        let lid = "2@lid";
        let phone = "1@s.whatsapp.net";
        archive.ensure_chat(lid, "Fixture").unwrap();
        archive.set_locked_snapshot(lid, true).unwrap();
        if existing {
            archive.ensure_chat(phone, "Fixture").unwrap();
        }
        archive.put_lid("2", "1").unwrap();
        assert!(archive.chat(phone).unwrap().unwrap().locked);

        // Conflicting unversioned history cannot expose the mapped chat.
        archive.set_locked_snapshot(lid, false).unwrap();
        archive.set_pinned_at(lid, true, 100).unwrap();
        archive.put_lid("2", "1").unwrap();
        assert!(archive.chat(phone).unwrap().unwrap().locked);

        // An authenticated unlock takes precedence over stale history.
        archive.set_locked_at(phone, false, 200).unwrap();
        archive.set_locked_snapshot(lid, true).unwrap();
        archive.put_lid("2", "1").unwrap();
        assert!(!archive.chat(phone).unwrap().unwrap().locked);
    }
}

#[test]
fn a_chat_keeps_its_own_notification_sound() {
    use crate::settings::NotificationSound;
    let archive = Archive::in_memory().unwrap();
    let id = "1@s.whatsapp.net";
    archive.ensure_chat(id, "Ada").unwrap();
    assert_eq!(archive.chat(id).unwrap().unwrap().notification_sound, None);
    let sound = NotificationSound::Custom("/sounds/ada.ogg".into());
    archive.set_notification_sound(id, Some(&sound)).unwrap();
    assert_eq!(
        archive.chat(id).unwrap().unwrap().notification_sound,
        Some(sound)
    );
    archive.set_notification_sound(id, None).unwrap();
    assert_eq!(archive.chat(id).unwrap().unwrap().notification_sound, None);
}

#[test]
fn a_chat_keeps_its_own_voice_speed() {
    let archive = Archive::in_memory().unwrap();
    let id = "1@s.whatsapp.net";
    archive.ensure_chat(id, "Ada").unwrap();
    assert_eq!(archive.chat(id).unwrap().unwrap().voice_speed, None);
    archive.set_voice_speed(id, Some(1.0)).unwrap();
    assert_eq!(archive.chat(id).unwrap().unwrap().voice_speed, Some(1.0));
    archive.set_voice_speed(id, Some(1.3)).unwrap();
    assert_eq!(archive.chat(id).unwrap().unwrap().voice_speed, Some(1.25));
    archive.set_voice_speed(id, None).unwrap();
    assert_eq!(archive.chat(id).unwrap().unwrap().voice_speed, None);
}

#[test]
fn privacy_id_mapping_carries_the_newest_archive_state() {
    for existing in [false, true] {
        let archive = Archive::in_memory().unwrap();
        let lid = "2@lid";
        let phone = "1@s.whatsapp.net";
        archive.ensure_chat(lid, "Fixture").unwrap();
        archive.set_archived_at(lid, true, 100).unwrap();
        if existing {
            archive.ensure_chat(phone, "Fixture").unwrap();
        }
        archive.put_lid("2", "1").unwrap();
        assert!(archive.chat(phone).unwrap().unwrap().archived);

        // An older privacy-id version cannot undo a newer one.
        archive.set_archived_at(phone, false, 200).unwrap();
        archive.put_lid("2", "1").unwrap();
        assert!(!archive.chat(phone).unwrap().unwrap().archived);

        // History cannot supersede a versioned archive state.
        let mut history = Chat::new(phone.into(), "History name".into());
        history.archived = true;
        archive.upsert_chat(&history).unwrap();
        assert!(!archive.chat(phone).unwrap().unwrap().archived);
    }
}

#[test]
fn chats_order_by_activity_and_carry_their_last_message() {
    let archive = Archive::in_memory().expect("opens");
    let a = "1@s.whatsapp.net";
    let b = "2@s.whatsapp.net";
    archive.ensure_chat(a, "A").expect("chat");
    archive.ensure_chat(b, "B").expect("chat");
    archive
        .insert_message(&message(a, "m1", 100, false), None)
        .expect("insert");
    archive
        .insert_message(&message(b, "m2", 200, true), None)
        .expect("insert");
    archive
        .insert_message(&message(a, "m3", 150, false), None)
        .expect("insert");
    let chats = archive.chats().expect("chats");
    assert_eq!(chats[0].id, b);
    assert_eq!(
        chats[0].last.as_ref().map(|last| last.summary.as_str()),
        Some("message m2")
    );
    assert_eq!(
        chats[0].last.as_ref().map(|last| last.status),
        Some(Delivery::Pending)
    );
    assert_eq!(chats[1].id, a);
    assert_eq!(chats[1].last_activity, 150);
    assert_eq!(
        chats[1].last.as_ref().map(|last| last.summary.as_str()),
        Some("message m3")
    );
}

#[test]
fn a_saved_name_keeps_the_push_name_beside_it() {
    let archive = Archive::in_memory().expect("opens");
    let id = "491700000001@s.whatsapp.net";
    archive
        .upsert_contact(&Contact {
            id: id.into(),
            full_name: None,
            first_name: None,
            push_name: Some("~slavic".into()),
        })
        .expect("stores");
    archive
        .upsert_contact(&Contact {
            id: id.into(),
            full_name: Some("Slavic".into()),
            first_name: None,
            push_name: None,
        })
        .expect("renames");
    let stored = archive.contact(id).expect("reads").expect("exists");
    assert_eq!(stored.full_name.as_deref(), Some("Slavic"));
    assert_eq!(stored.push_name.as_deref(), Some("~slavic"));
    assert!(
        archive
            .contact("nobody@s.whatsapp.net")
            .expect("reads")
            .is_none()
    );
}

#[test]
fn a_first_name_travels_with_its_saved_name() {
    let archive = Archive::in_memory().expect("opens");
    let id = "491700000002@s.whatsapp.net";
    let saved = |full: Option<&str>, first: Option<&str>, push: Option<&str>| Contact {
        id: id.into(),
        full_name: full.map(Into::into),
        first_name: first.map(Into::into),
        push_name: push.map(Into::into),
    };
    let first_name = || {
        archive
            .contact(id)
            .expect("reads")
            .expect("exists")
            .first_name
    };
    archive
        .upsert_contact(&saved(Some("My Dih"), Some("My Dih"), None))
        .expect("stores");
    assert_eq!(first_name().as_deref(), Some("My Dih"));
    archive
        .upsert_contact(&saved(None, None, Some("dih")))
        .expect("push name");
    assert_eq!(
        first_name().as_deref(),
        Some("My Dih"),
        "a push name leaves the saved names alone"
    );
    archive
        .upsert_contact(&saved(Some("Dih"), None, None))
        .expect("renames");
    assert_eq!(
        first_name(),
        None,
        "a rename without a first name drops the old one"
    );
}

#[test]
fn statuses_only_move_forward() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    archive
        .insert_message(&message(chat, "m1", 100, true), None)
        .expect("insert");
    assert!(
        archive
            .set_status(chat, "m1", Delivery::Read, 500)
            .expect("status")
    );
    assert!(
        !archive
            .set_status(chat, "m1", Delivery::Delivered, 600)
            .expect("status")
    );
    let stored = archive.message(chat, "m1").expect("read").expect("exists");
    assert_eq!(stored.status, Delivery::Read);
    assert_eq!(stored.read_at, Some(500));
    assert_eq!(stored.delivered_at, None);
    // History replay must not lower an existing Read state.
    archive
        .insert_message(&message(chat, "m1", 100, true), None)
        .expect("insert");
    assert_eq!(
        archive
            .message(chat, "m1")
            .expect("read")
            .expect("exists")
            .status,
        Delivery::Read
    );
    assert!(
        archive
            .set_status(chat, "m1", Delivery::Failed, 700)
            .expect("status")
    );
}

#[test]
fn one_insert_keeps_the_furthest_status_and_the_stored_reactions() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    let reaction = |sender: &str, emoji: &str| crate::model::Reaction {
        sender: sender.into(),
        from_me: false,
        emoji: emoji.into(),
    };

    let mut sent = message(chat, "m1", 100, true);
    sent.status = Delivery::Sent;
    sent.reactions = vec![reaction("2@s.whatsapp.net", "🎉")];
    archive.insert_message(&sent, None).expect("insert");
    let stored = archive.message(chat, "m1").expect("read").expect("exists");
    assert_eq!(stored.status, Delivery::Sent);
    assert_eq!(stored.reactions.len(), 1);

    // A receipt moves the state forward, and the history row that arrives
    // without reactions must not wipe the stored list.
    let mut receipt = message(chat, "m1", 100, true);
    receipt.status = Delivery::Delivered;
    archive.insert_message(&receipt, None).expect("receipt");
    let stored = archive.message(chat, "m1").expect("read").expect("exists");
    assert_eq!(stored.status, Delivery::Delivered);
    assert_eq!(stored.reactions.len(), 1, "an empty list must not wipe");
    assert_eq!(stored.reactions[0].emoji, "🎉");

    // A replay cannot lower the state, but an explicit failure must show.
    let mut replay = message(chat, "m1", 100, true);
    replay.status = Delivery::Pending;
    archive.insert_message(&replay, None).expect("replay");
    assert_eq!(
        archive
            .message(chat, "m1")
            .expect("read")
            .expect("exists")
            .status,
        Delivery::Delivered
    );
    let mut failure = message(chat, "m1", 100, true);
    failure.status = Delivery::Failed;
    archive.insert_message(&failure, None).expect("failure");
    assert_eq!(
        archive
            .message(chat, "m1")
            .expect("read")
            .expect("exists")
            .status,
        Delivery::Failed
    );

    // A history snapshot with reactions replaces the list.
    let mut snapshot = message(chat, "m1", 100, true);
    snapshot.reactions = vec![reaction("3@s.whatsapp.net", "👍")];
    archive.insert_message(&snapshot, None).expect("snapshot");
    let stored = archive.message(chat, "m1").expect("read").expect("exists");
    assert_eq!(stored.reactions.len(), 1);
    assert_eq!(stored.reactions[0].sender, "3@s.whatsapp.net");
}

/// A cumulative receipt advances earlier acknowledged sends, preserving later and incoming rows.
#[test]
fn a_read_receipt_covers_everything_before_it() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    for (id, timestamp) in [("m1", 100), ("m2", 200), ("m3", 300)] {
        let mut sent = message(chat, id, timestamp, true);
        sent.status = Delivery::Sent;
        archive.insert_message(&sent, None).expect("insert");
    }
    archive
        .insert_message(&message(chat, "theirs", 250, false), None)
        .expect("insert");
    let changed = archive
        .advance_statuses(chat, 200, Delivery::Read, 400)
        .expect("advance");
    assert_eq!(changed, vec!["m1", "m2"]);
    let messages = archive.messages(chat, None, 10).expect("messages");
    let statuses: Vec<Delivery> = messages.iter().map(|message| message.status).collect();
    assert_eq!(
        statuses,
        vec![
            Delivery::Read,
            Delivery::Read,
            Delivery::None,
            Delivery::Sent
        ]
    );
    assert_eq!(messages[0].read_at, Some(400));
}

/// A receipt for a later send is no proof that a still-pending send went out.
#[test]
fn later_receipts_leave_unacknowledged_sends_and_other_chats_alone() {
    for receipt in [Delivery::Delivered, Delivery::Read, Delivery::Played] {
        let archive = Archive::in_memory().unwrap();
        let chat = "1@s.whatsapp.net";
        let other = "2@s.whatsapp.net";
        archive.ensure_chat(chat, "Fixture").unwrap();
        archive.ensure_chat(other, "Other fixture").unwrap();
        for (id, status) in [
            ("pending", Delivery::Pending),
            ("failed", Delivery::Failed),
            ("sent", Delivery::Sent),
        ] {
            let mut row = message(chat, id, 100, true);
            row.status = status;
            archive.insert_message(&row, None).unwrap();
        }
        let mut other_row = message(other, "other", 100, true);
        other_row.status = Delivery::Sent;
        archive.insert_message(&other_row, None).unwrap();
        assert_eq!(
            archive.advance_statuses(chat, 200, receipt, 300).unwrap(),
            ["sent"]
        );
        for (id, expected) in [("pending", Delivery::Pending), ("failed", Delivery::Failed)] {
            let row = archive.message(chat, id).unwrap().unwrap();
            assert_eq!(row.status, expected);
            assert_eq!(row.delivered_at, None);
            assert_eq!(row.read_at, None);
        }
        assert_eq!(
            archive.message(chat, "sent").unwrap().unwrap().status,
            receipt
        );
        assert_eq!(
            archive.message(other, "other").unwrap().unwrap().status,
            Delivery::Sent
        );
        assert!(
            archive
                .advance_statuses(chat, 200, Delivery::Delivered, 400)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn paging_walks_backwards_in_time() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    for index in 0..10 {
        archive
            .insert_message(
                &message(chat, &format!("m{index}"), 100 + index, false),
                None,
            )
            .expect("insert");
    }
    let newest = archive.messages(chat, None, 3).expect("messages");
    assert_eq!(
        newest.iter().map(|m| m.timestamp).collect::<Vec<_>>(),
        vec![107, 108, 109]
    );
    let older = archive
        .messages(chat, Some((107, "m7")), 3)
        .expect("messages");
    assert_eq!(
        older.iter().map(|m| m.timestamp).collect::<Vec<_>>(),
        vec![104, 105, 106]
    );
}

#[test]
fn history_fidelity_pages_and_receipts_follow_phone_order() {
    let archive = Archive::in_memory().unwrap();
    let chat = "fixture@s.whatsapp.net";
    archive.ensure_chat(chat, "Fixture").unwrap();
    // Initial insertion order is deliberately different. Replay repairs it
    // in place, without deleting rows or changing their local row ids.
    for (id, order) in [("third", 3), ("first", 1), ("second", 2)] {
        let mut row = message(chat, id, 100, false);
        archive.insert_message(&row, None).unwrap();
        row.history_order = Some(order);
        archive.insert_message(&row, None).unwrap();
        row.history_order = None;
        archive.insert_message(&row, None).unwrap();
        assert_eq!(
            archive.message(chat, id).unwrap().unwrap().history_order,
            Some(order)
        );
    }
    archive
        .insert_message(&message(chat, "live", 100, false), None)
        .unwrap();
    let ids = |rows: Vec<Message>| rows.into_iter().map(|m| m.id).collect::<Vec<_>>();
    assert_eq!(
        ids(archive.messages(chat, None, 2).unwrap()),
        ["third", "live"]
    );
    assert_eq!(
        ids(archive.messages(chat, Some((100, "third")), 2).unwrap()),
        ["first", "second"]
    );
    assert_eq!(
        ids(archive
            .messages_range(chat, 100, (100, "third"), 10)
            .unwrap()),
        ["first", "second"]
    );
    assert_eq!(archive.oldest(chat).unwrap().unwrap().id, "first");
    assert_eq!(
        ids(archive
            .search_chat_messages(chat, "", Some(0), Some(200), 10)
            .unwrap()),
        ["live", "third", "second", "first"]
    );
    archive.set_unread(chat, 4).unwrap();
    archive.mark_read_to(chat, "second").unwrap();
    assert_eq!(archive.chat(chat).unwrap().unwrap().unread, 2);
}

#[test]
fn a_sent_message_restamped_with_the_server_time_sorts_before_a_later_reply() {
    let archive = Archive::in_memory().unwrap();
    let chat = "fixture@s.whatsapp.net";
    archive.ensure_chat(chat, "Fixture").unwrap();
    // Our clock was ahead: the message was stamped 200, the reply came at 150.
    archive
        .insert_message(&message(chat, "mine", 200, true), None)
        .unwrap();
    archive
        .insert_message(&message(chat, "reply", 150, false), None)
        .unwrap();
    let ids = |rows: Vec<Message>| rows.into_iter().map(|m| m.id).collect::<Vec<_>>();
    assert_eq!(
        ids(archive.messages(chat, None, 10).unwrap()),
        ["reply", "mine"]
    );
    assert!(archive.restamp_sent(chat, "mine", 140).unwrap());
    assert!(!archive.restamp_sent(chat, "mine", 140).unwrap());
    // The chat's activity came from our message and now follows the reply.
    assert_eq!(archive.chat(chat).unwrap().unwrap().last_activity, 150);
    // Only our own messages are restamped.
    assert!(!archive.restamp_sent(chat, "reply", 100).unwrap());
    assert_eq!(
        archive.message(chat, "reply").unwrap().unwrap().timestamp,
        150
    );
    assert_eq!(
        ids(archive.messages(chat, None, 10).unwrap()),
        ["mine", "reply"]
    );
}

#[test]
fn paging_keeps_every_message_of_a_second() {
    // Cover messages sharing one timestamp across page boundaries.
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    archive
        .insert_message(&message(chat, "before", 99, false), None)
        .expect("insert");
    for index in 0..5 {
        archive
            .insert_message(&message(chat, &format!("a{index}"), 100, false), None)
            .expect("insert");
    }
    let first = archive.messages(chat, None, 3).expect("messages");
    assert_eq!(
        first.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["a2", "a3", "a4"]
    );
    let oldest = &first[0];
    let second = archive
        .messages(chat, Some((oldest.timestamp, &oldest.id)), 3)
        .expect("messages");
    assert_eq!(
        second.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["before", "a0", "a1"],
        "the rest of the second comes next, not the message before it alone"
    );
    let range = archive
        .messages_range(chat, 100, (100, "a2"), 10)
        .expect("range");
    assert_eq!(
        range.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["a0", "a1"]
    );
}

#[test]
fn ranges_and_deletion() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    for index in 0..6 {
        archive
            .insert_message(
                &message(chat, &format!("m{index}"), 100 + index, false),
                None,
            )
            .expect("insert");
    }
    let range = archive
        .messages_range(chat, 102, (105, "m5"), 10)
        .expect("range");
    assert_eq!(
        range.iter().map(|m| m.timestamp).collect::<Vec<_>>(),
        vec![102, 103, 104]
    );
    assert!(archive.delete_message(chat, "m3").expect("delete"));
    assert!(!archive.delete_message(chat, "m3").expect("delete"));
    assert!(archive.message(chat, "m3").expect("read").is_none());
    archive
        .insert_message(&message(chat, "m3", 103, false), None)
        .unwrap();
    assert!(
        archive.message(chat, "m3").unwrap().is_none(),
        "replay stays deleted"
    );
    archive.delete_message(chat, "not-yet-synced").unwrap();
    archive
        .insert_message(&message(chat, "not-yet-synced", 90, false), None)
        .unwrap();
    assert!(archive.message(chat, "not-yet-synced").unwrap().is_none());
    archive.put_lid("9", "1").unwrap();
    archive.delete_message("9@lid", "lid-deleted").unwrap();
    archive.put_lid("9", "1").unwrap();
    assert!(archive.message_removed(chat, "lid-deleted").unwrap());
    archive.clear().unwrap();
    assert!(!archive.message_removed(chat, "m3").unwrap());
}

#[test]
/// A failed SQL deletion must roll back its replay barrier as well as the row.
fn individual_deletion_rolls_back_on_storage_failure() {
    let archive = Archive::in_memory().unwrap();
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Fixture").unwrap();
    let aliases = [chat.to_owned(), "9@lid".to_owned()];
    for alias in &aliases {
        archive
            .insert_message(&message(alias, "kept", 100, true), None)
            .unwrap();
        archive
            .queue_message_removal("fixture-account", alias, "kept")
            .unwrap();
    }
    archive.connection.execute_batch("CREATE TRIGGER refuse_delete BEFORE DELETE ON messages WHEN OLD.chat = '9@lid' BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;").unwrap();
    assert!(archive.delete_message_aliases(&aliases, "kept").is_err());
    for alias in &aliases {
        assert!(archive.message(alias, "kept").unwrap().is_some());
        assert!(!archive.message_removed(alias, "kept").unwrap());
    }
    assert_eq!(
        archive
            .pending_message_removals("fixture-account")
            .unwrap()
            .len(),
        2
    );
}

/// Mapping removes an existing canonical copy and rolls back on storage failure.
#[test]
fn privacy_mapping_reconciles_deleted_messages_atomically() {
    let archive = Archive::in_memory().unwrap();
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Fixture").unwrap();
    archive
        .insert_message(&message(chat, "removed", 100, false), None)
        .unwrap();
    archive
        .insert_message(&message(chat, "kept", 200, false), None)
        .unwrap();
    archive.delete_message("9@lid", "removed").unwrap();
    archive.connection.execute_batch(
        "INSERT INTO group_receipts (chat, id, recipient, expected) VALUES ('1-1@g.us', 'fixture', '9@lid', 1);
         INSERT INTO favorites (chat, jid, position) VALUES ('9@lid', '9@lid', 0);
         INSERT INTO favorite_changes (chat, favorite) VALUES ('9@lid', 1);"
    ).unwrap();
    let identity = |table: &str, column: &str| {
        archive
            .connection
            .query_row(&format!("SELECT {column} FROM {table}"), [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
    };
    archive.connection.execute_batch("CREATE TRIGGER refuse_delete BEFORE DELETE ON messages BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;").unwrap();
    assert!(archive.put_lid("9", "1").is_err());
    assert!(archive.lids().unwrap().is_empty());
    assert!(!archive.message_removed(chat, "removed").unwrap());
    assert!(archive.message(chat, "removed").unwrap().is_some());
    assert_eq!(identity("group_receipts", "recipient"), "9@lid");
    assert_eq!(identity("favorites", "chat"), "9@lid");
    assert_eq!(identity("favorite_changes", "chat"), "9@lid");
    archive
        .connection
        .execute_batch("DROP TRIGGER refuse_delete")
        .unwrap();
    assert!(archive.put_lid("9", "1").unwrap());
    assert!(archive.message_removed(chat, "removed").unwrap());
    assert!(archive.message(chat, "removed").unwrap().is_none());
    assert!(archive.message(chat, "kept").unwrap().is_some());
    assert_eq!(identity("group_receipts", "recipient"), chat);
    assert_eq!(identity("favorites", "chat"), chat);
    assert_eq!(identity("favorite_changes", "chat"), chat);
}

/// Interrupted requests persist independently of acceptance and clear on unlink.
#[test]
fn pending_message_deletion_survives_restart() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("fixture.db");
    let key = [37; 32];
    let chat = "1-1@g.us";
    {
        let archive = Archive::open_with_key(&path, &key).unwrap();
        archive.ensure_chat(chat, "Fixture").unwrap();
        archive
            .insert_message(&message(chat, "own", 100, true), None)
            .unwrap();
        archive
            .queue_message_removal("fixture-account", chat, "own")
            .unwrap();
    }
    let archive = Archive::open_with_key(&path, &key).unwrap();
    assert!(
        archive
            .pending_message_removals("another-account")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        archive.pending_message_removals("fixture-account").unwrap(),
        [(chat.into(), "own".into())]
    );
    assert!(archive.message(chat, "own").unwrap().is_some());
    archive.delete_message(chat, "own").unwrap();
    assert!(
        archive
            .pending_message_removals("fixture-account")
            .unwrap()
            .is_empty()
    );
    archive
        .queue_message_removal("fixture-account", chat, "kept")
        .unwrap();
    archive.clear().unwrap();
    assert!(
        archive
            .pending_message_removals("fixture-account")
            .unwrap()
            .is_empty()
    );
}

/// Failed unlink cleanup cannot make old requests recoverable by another account.
#[test]
fn pending_deletions_remain_owned_after_cleanup_failure() {
    let archive = Archive::in_memory().unwrap();
    let chat = "1-1@g.us";
    archive.ensure_chat(chat, "Fixture").unwrap();
    archive
        .insert_message(&message(chat, "own", 100, true), None)
        .unwrap();
    archive
        .queue_message_removal("old-account", chat, "own")
        .unwrap();
    archive.connection.execute_batch("CREATE TRIGGER refuse_delete BEFORE DELETE ON messages BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;").unwrap();
    assert!(archive.clear().is_err());
    assert_eq!(
        archive
            .pending_message_removals("old-account")
            .unwrap()
            .len(),
        1
    );
    assert!(
        archive
            .pending_message_removals("new-account")
            .unwrap()
            .is_empty()
    );
}

#[test]
/// The encrypted archive retains only the deleted message's replay barrier.
fn individual_deletion_survives_restart() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("fixture.db");
    let key = [37; 32];
    let chat = "1-1@g.us";
    {
        let archive = Archive::open_with_key(&path, &key).unwrap();
        archive.ensure_chat(chat, "Fixture").unwrap();
        archive
            .insert_message(&message(chat, "own", 100, true), None)
            .unwrap();
        archive.delete_message(chat, "own").unwrap();
    }
    let archive = Archive::open_with_key(&path, &key).unwrap();
    archive
        .insert_message(&message(chat, "own", 100, true), None)
        .unwrap();
    archive
        .insert_message(&message(chat, "kept", 100, true), None)
        .unwrap();
    assert!(archive.message(chat, "own").unwrap().is_none());
    assert!(archive.message(chat, "kept").unwrap().is_some());
}

#[test]
fn reactions_replace_per_sender() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    archive
        .insert_message(&message(chat, "m1", 100, false), None)
        .expect("insert");
    archive
        .set_reaction(chat, "m1", chat, false, "👍")
        .expect("react");
    let updated = archive
        .set_reaction(chat, "m1", chat, false, "❤️")
        .expect("react")
        .expect("exists");
    assert_eq!(updated.reactions.len(), 1);
    assert_eq!(updated.reactions[0].emoji, "❤️");
    let removed = archive
        .set_reaction(chat, "m1", chat, false, "")
        .expect("react")
        .expect("exists");
    assert!(removed.reactions.is_empty());
}

#[test]
fn a_history_replay_keeps_another_senders_custom_reaction() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    archive
        .insert_message(&message(chat, "m1", 100, false), None)
        .expect("insert");
    archive
        .set_reaction(chat, "m1", "2@s.whatsapp.net", false, "🏆")
        .expect("react");
    archive
        .insert_message(&message(chat, "m1", 100, false), None)
        .expect("replay");
    let stored = archive.message(chat, "m1").expect("read").expect("exists");
    assert_eq!(stored.reactions.len(), 1);
    assert_eq!(stored.reactions[0].emoji, "🏆");
    assert!(!stored.reactions[0].from_me);
}

#[test]
fn a_history_snapshot_replaces_the_reaction_list() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    archive
        .insert_message(&message(chat, "m1", 100, false), None)
        .expect("insert");
    archive
        .set_reaction(chat, "m1", "2@s.whatsapp.net", false, "👍")
        .expect("react");
    archive
        .set_reaction(chat, "m1", "3@s.whatsapp.net", false, "❤️")
        .expect("react");
    let mut replay = message(chat, "m1", 100, false);
    replay.reactions = vec![crate::model::Reaction {
        sender: "3@s.whatsapp.net".into(),
        from_me: false,
        emoji: "🎉".into(),
    }];
    archive.insert_message(&replay, None).expect("replay");
    let stored = archive.message(chat, "m1").expect("read").expect("exists");
    assert_eq!(stored.reactions.len(), 1);
    assert_eq!(stored.reactions[0].sender, "3@s.whatsapp.net");
    assert_eq!(stored.reactions[0].emoji, "🎉");
}

#[test]
fn unread_counts_and_incoming_ids_track_the_other_side() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    archive
        .insert_message(&message(chat, "m1", 100, false), None)
        .expect("insert");
    archive.bump_unread(chat).expect("bump");
    archive
        .insert_message(&message(chat, "mine", 150, true), None)
        .expect("insert");
    archive
        .insert_message(&message(chat, "m2", 200, false), None)
        .expect("insert");
    archive.bump_unread(chat).expect("bump");
    assert_eq!(archive.chat(chat).expect("chat").expect("exists").unread, 2);
    let ids: Vec<String> = archive
        .unread_incoming(chat, 2)
        .expect("ids")
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids, vec!["m2", "m1"]);
    archive.mark_read(chat).expect("read");
    assert_eq!(archive.chat(chat).expect("chat").expect("exists").unread, 0);
}

/// The local rows WhatsappBro invents (call entries, disappearing-timer
/// notices) have no counterpart on the phone: a receipt for their id would
/// name a message the phone never sent, and a history anchor for one would
/// ask for something it does not hold.
#[test]
fn synthetic_rows_stay_out_of_receipts_and_history_anchors() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    let call = format!("{}1", crate::model::CALL_ENTRY_PREFIX);
    let notice = format!("{}1", crate::model::TIMER_NOTICE_PREFIX);
    for (id, at) in [(call.as_str(), 40), (notice.as_str(), 50)] {
        archive
            .insert_message(&message(chat, id, at, false), None)
            .expect("insert");
    }
    archive
        .insert_message(&message(chat, "m1", 100, false), None)
        .expect("insert");
    archive
        .insert_message(&message(chat, "m2", 200, false), None)
        .expect("insert");
    assert_eq!(
        archive.oldest(chat).expect("oldest").expect("row").id,
        "m1",
        "the phone-history anchor is a real message"
    );
    let ids: Vec<String> = archive
        .unread_incoming(chat, 10)
        .expect("ids")
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids, vec!["m2", "m1"], "receipts name only real messages");
}

#[test]
fn marked_unread_stays_a_dot_until_read_or_a_real_count() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    archive.set_marked_unread(chat, true).expect("mark");
    let row = archive.chat(chat).expect("chat").expect("exists");
    assert!(row.marked_unread);
    assert_eq!(row.unread, 0);
    assert!(row.looks_unread());
    // A zero snapshot from the phone must not clear the local reminder.
    archive.set_unread(chat, 0).expect("keep");
    assert!(
        archive
            .chat(chat)
            .expect("chat")
            .expect("exists")
            .marked_unread,
        "a zero snapshot must not clear the local reminder"
    );
    // A real count takes over, and the dot goes away.
    archive.bump_unread(chat).expect("bump");
    let row = archive.chat(chat).expect("chat").expect("exists");
    assert_eq!(row.unread, 1);
    assert!(!row.marked_unread);
    archive.set_marked_unread(chat, true).expect("mark again");
    archive.set_unread(chat, 4).expect("count");
    let row = archive.chat(chat).expect("chat").expect("exists");
    assert_eq!(row.unread, 4);
    assert!(!row.marked_unread, "a counted chat drops the empty dot");
    // Reading clears both.
    archive
        .set_marked_unread(chat, true)
        .expect("mark once more");
    archive.mark_read(chat).expect("read");
    let row = archive.chat(chat).expect("chat").expect("exists");
    assert_eq!(row.unread, 0);
    assert!(!row.marked_unread);
    assert!(!row.looks_unread());
    // Clearing a chat reads it, so the mark and its queued sync go too.
    assert!(archive.mark_unread(chat).expect("mark here"));
    assert_eq!(archive.pending_unreads().expect("queue").len(), 1);
    archive.clear_chat(chat).expect("clear");
    let row = archive.chat(chat).expect("chat").expect("exists");
    assert!(!row.marked_unread);
    assert!(archive.pending_unreads().expect("queue").is_empty());
}

#[test]
fn read_positions_and_pending_sync_survive_reopening_the_archive() {
    let dir = std::env::temp_dir().join(format!("whatsappbro-read-test-{}", std::process::id()));
    let path = dir.join("archive.db");
    let _ = std::fs::remove_dir_all(&dir);
    let chat = "1@s.whatsapp.net";
    {
        let archive = Archive::open_with_key(&path, &[7; 32]).unwrap();
        archive.ensure_chat(chat, "A").unwrap();
        archive
            .insert_message(&message(chat, "a", 100, false), None)
            .unwrap();
        archive.bump_unread(chat).unwrap();
        archive.mark_read(chat).unwrap();
        archive.queue_read_sync(chat).unwrap();
    }
    {
        let archive = Archive::open_with_key(&path, &[7; 32]).unwrap();
        assert_eq!(archive.read_through(chat).unwrap(), Some(100));
        assert_eq!(archive.pending_reads().unwrap(), vec![(chat.into(), 100)]);
        archive
            .insert_message(&message(chat, "b", 200, false), None)
            .unwrap();
        archive.bump_unread(chat).unwrap();
        archive.mark_read(chat).unwrap();
        archive.queue_read_sync(chat).unwrap();
        archive.finish_read_sync(chat, 100).unwrap();
        assert_eq!(
            archive.pending_reads().unwrap(),
            vec![(chat.into(), 200)],
            "an old completion must not lose the next read"
        );
        archive.finish_read_sync(chat, 200).unwrap();
        assert!(archive.pending_reads().unwrap().is_empty());
        archive.clear().unwrap();
        assert!(archive.read_through(chat).unwrap().is_none());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A statement that succeeds without changing a row cannot confirm either media path.
#[test]
fn media_path_updates_must_actually_write_the_row() {
    let archive = Archive::in_memory().unwrap();
    let chat = "fixture@s.whatsapp.net";
    archive.ensure_chat(chat, "Fixture").unwrap();
    let mut picture = message(chat, "picture", 100, false);
    picture.content = Content::Image {
        caption: None,
        motion: Some(crate::model::Motion::default()),
        media: crate::model::Media {
            mime: "image/jpeg".into(),
            size: 7,
            width: None,
            height: None,
            album: None,
            path: None,
            state: Default::default(),
        },
    };
    archive.insert_message(&picture, None).unwrap();
    archive.connection.execute_batch("CREATE TRIGGER ignore_media_paths BEFORE UPDATE OF content ON messages BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let path = Path::new("synthetic/download.jpg");
    assert!(
        archive
            .put_media_path_at(chat, "picture", None, Some(path))
            .unwrap()
            .is_none()
    );
    assert!(
        !archive
            .put_motion_path(chat, "picture", Some(path))
            .unwrap()
    );
    assert_eq!(
        archive.message(chat, "picture").unwrap().unwrap().content,
        picture.content
    );
    archive
        .connection
        .execute_batch("DROP TRIGGER ignore_media_paths")
        .unwrap();
    assert!(
        archive
            .put_media_path_at(chat, "picture", None, Some(path))
            .unwrap()
            .is_some()
    );
    assert!(
        archive
            .put_motion_path(chat, "picture", Some(path))
            .unwrap()
    );
}

/// Checks that persisting a downloaded path updates the attachment content stored in the archive.
#[test]
fn media_paths_are_written_into_the_content() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    let mut picture = message(chat, "p1", 100, false);
    picture.content = Content::Image {
        motion: None,
        caption: None,
        media: crate::model::Media {
            mime: "image/jpeg".into(),
            size: 10,
            width: None,
            height: None,
            album: None,
            path: None,
            state: Default::default(),
        },
    };
    archive.insert_message(&picture, None).expect("insert");
    let updated = archive
        .set_media_path(chat, "p1", Path::new("/tmp/p1.jpg"))
        .expect("set")
        .expect("exists");
    assert_eq!(
        updated.content.media().and_then(|media| media.path.clone()),
        Some(std::path::PathBuf::from("/tmp/p1.jpg"))
    );
    let reread = archive.message(chat, "p1").expect("read").expect("exists");
    assert_eq!(reread.content, updated.content);
}

#[test]
fn the_oldest_unread_mention_of_us_is_found() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1-2@g.us";
    archive.ensure_chat(chat, "Club").expect("chat");
    let me = "15550001111@s.whatsapp.net";
    let mention = |user: &str, id: &str| crate::model::MentionRef {
        user: user.into(),
        id: id.into(),
    };
    let rows = [
        ("old", 100, vec![mention("15550001111", me)]),
        ("first", 200, vec![mention("15550001111", me)]),
        (
            "other",
            300,
            vec![mention("15550002222", "x@s.whatsapp.net")],
        ),
        ("lid", 400, vec![mention("98765", "98765@lid")]),
        ("plain", 500, Vec::new()),
    ];
    for (id, timestamp, mentions) in rows {
        let mut row = message(chat, id, timestamp, false);
        row.mentions = mentions;
        archive.insert_message(&row, None).expect("insert");
    }
    let mut own = message(chat, "mine", 600, true);
    own.mentions = vec![mention("15550001111", me)];
    archive.insert_message(&own, None).expect("insert");
    let ours = [me, "98765@lid"];
    assert_eq!(archive.unread_mention(chat, 0, &ours).unwrap(), None);
    assert_eq!(archive.unread_mention(chat, 1, &ours).unwrap(), None);
    assert_eq!(
        archive.unread_mention(chat, 2, &ours).unwrap().as_deref(),
        Some("lid")
    );
    assert_eq!(
        archive.unread_mention(chat, 4, &ours).unwrap().as_deref(),
        Some("first"),
        "the oldest unread one, not one already read"
    );
    assert_eq!(archive.unread_mention(chat, 4, &[]).unwrap(), None);
}

#[test]
fn raw_bytes_survive_a_replay_without_them() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "A").expect("chat");
    archive
        .insert_message(&message(chat, "m1", 100, false), Some(&[1, 2, 3]))
        .expect("insert");
    archive
        .insert_message(&message(chat, "m1", 100, false), None)
        .expect("insert");
    assert_eq!(archive.raw(chat, "m1").expect("raw"), Some(vec![1, 2, 3]));
}

#[test]
fn a_privacy_id_merge_keeps_a_download_and_a_deletion_from_either_copy() {
    let archive = Archive::in_memory().unwrap();
    let (phone, lid) = ("1@s.whatsapp.net", "9@lid");
    let photo = || Content::Image {
        motion: None,
        caption: None,
        media: crate::model::Media {
            mime: "image/jpeg".into(),
            size: 10,
            width: None,
            height: None,
            album: None,
            path: None,
            state: Default::default(),
        },
    };
    archive.ensure_chat(phone, "Fixture").unwrap();
    archive.ensure_chat(lid, "Fixture").unwrap();
    for chat in [phone, lid] {
        for (id, content) in [("photo", photo()), ("gone", Content::text("Hello fixture"))] {
            let row = Message {
                content,
                ..message(chat, id, 100, false)
            };
            archive.insert_message(&row, None).unwrap();
        }
    }
    archive
        .set_media_path(lid, "photo", Path::new("C:/fixture/lid.jpg"))
        .unwrap();
    archive
        .set_content(lid, "gone", &Content::Revoked, false)
        .unwrap();

    archive.put_lid("9", "1").unwrap();

    let photo = archive.message(phone, "photo").unwrap().unwrap();
    assert_eq!(
        photo
            .content
            .media()
            .and_then(|media| media.path.as_deref()),
        Some(Path::new("C:/fixture/lid.jpg"))
    );
    assert_eq!(
        archive.message(phone, "gone").unwrap().unwrap().content,
        Content::Revoked
    );
}

#[test]
fn a_privacy_id_merge_keeps_one_reaction_per_person() {
    let archive = both_copies(|row, chat| {
        row.reactions = vec![reacted(chat, if chat == "9@lid" { "B" } else { "A" })];
    });
    archive.put_lid("9", "1").unwrap();
    assert_eq!(
        archive
            .message("1@s.whatsapp.net", "m")
            .unwrap()
            .unwrap()
            .reactions,
        [reacted("1@s.whatsapp.net", "A")]
    );
}

/// The phone-number copy saw a reaction removed that the privacy-id
/// copy still holds; the merge keeps the copy it keeps.
#[test]
fn a_privacy_id_merge_does_not_bring_back_a_removed_reaction() {
    let archive = both_copies(|row, chat| {
        row.reactions = vec![reacted("5@s.whatsapp.net", "A")];
        if chat == "9@lid" {
            row.reactions.push(reacted("6@s.whatsapp.net", "X"));
        }
    });
    archive.put_lid("9", "1").unwrap();
    assert_eq!(
        archive
            .message("1@s.whatsapp.net", "m")
            .unwrap()
            .unwrap()
            .reactions,
        [reacted("5@s.whatsapp.net", "A")]
    );
}

/// A view-once message is final on a linked device: an older copy filed
/// as a plain attachment does not replace it.
#[test]
fn a_privacy_id_merge_keeps_a_view_once_placeholder() {
    let once = Content::PhoneOnly {
        view_once: true,
        live_location: false,
        once: None,
    };
    let archive = both_copies(|row, chat| {
        row.content = if chat == "9@lid" {
            Content::Image {
                motion: None,
                caption: None,
                media: crate::model::Media {
                    mime: "image/jpeg".into(),
                    size: 10,
                    width: None,
                    height: None,
                    album: None,
                    path: None,
                    state: Default::default(),
                },
            }
        } else {
            once.clone()
        };
    });
    archive.put_lid("9", "1").unwrap();
    assert_eq!(
        archive
            .message("1@s.whatsapp.net", "m")
            .unwrap()
            .unwrap()
            .content,
        once
    );
}

/// A merge reads only the copies it has something to settle on, and
/// never their raw messages.
#[test]
fn a_merge_reads_only_the_copies_that_differ() {
    let archive = both_copies(|row, _| row.id = "same".into());
    for chat in ["1@s.whatsapp.net", "9@lid"] {
        let row = Message {
            content: Content::text(format!("copy in {chat}")),
            ..message(chat, "different", 100, false)
        };
        archive.insert_message(&row, Some(b"raw")).unwrap();
    }
    let copies = archive
        .duplicate_copies("9@lid", "1@s.whatsapp.net")
        .unwrap();
    assert_eq!(
        copies.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        ["different"]
    );
}


#[cfg(test)]
mod sticker_tests {
    use super::*;
    use crate::model::{Content, Delivery, Media, MediaState};

    /// Builds a synthetic archived sticker fixture for local-path preservation tests.
    fn sticker(chat: &str, id: &str, timestamp: i64, path: Option<&str>) -> Message {
        Message {
            id: id.into(),
            chat: chat.into(),
            sender: chat.into(),
            sender_name: None,
            from_me: true,
            timestamp,
            content: Content::Sticker {
                media: Media {
                    mime: "image/webp".into(),
                    size: 10,
                    width: Some(512),
                    height: Some(512),
                    album: None,
                    path: path.map(std::path::PathBuf::from),
                    state: MediaState::Idle,
                },
                animated: false,
                audio: None,
            },
            status: Delivery::None,
            delivered_at: None,
            read_at: None,
            quoted: None,
            reactions: Vec::new(),
            history_order: None,
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        }
    }

    #[test]
    fn phone_stickers_keep_the_latest_use_and_their_file() {
        let archive = Archive::in_memory().expect("opens");
        archive
            .upsert_phone_sticker("aa", b"one", 100, 0.5)
            .expect("stored");
        archive
            .upsert_phone_sticker("bb", b"two", 300, 0.1)
            .expect("stored");
        // Older repeated use does not lower the last-used time.
        archive
            .upsert_phone_sticker("aa", b"one", 50, 0.9)
            .expect("stored");
        let list = archive.phone_stickers().expect("lists");
        assert_eq!(
            list.iter().map(|s| s.hash.as_str()).collect::<Vec<_>>(),
            ["bb", "aa"]
        );
        assert_eq!(list[1].last_used, 100);
        assert!(list.iter().all(|s| s.path.is_none()));
        archive
            .set_sticker_path("aa", Path::new("/tmp/aa.webp"))
            .expect("filed");
        let list = archive.phone_stickers().expect("lists");
        assert_eq!(list[1].path.as_deref(), Some(Path::new("/tmp/aa.webp")));
    }

    #[test]
    fn unfetched_stickers_are_listed_for_the_picker_and_fetched_ones_are_not() {
        let archive = Archive::in_memory().expect("opens");
        archive.ensure_chat("a@s.whatsapp.net", "A").expect("chat");
        archive
            .insert_message(&sticker("a@s.whatsapp.net", "s1", 10, None), Some(b"raw"))
            .expect("inserted");
        archive
            .insert_message(
                &sticker("a@s.whatsapp.net", "s2", 20, Some("/nowhere/s2.webp")),
                Some(b"raw"),
            )
            .expect("inserted");
        let missing = archive.stickers_without_file(10).expect("lists");
        assert_eq!(
            missing,
            vec![("a@s.whatsapp.net".to_owned(), "s1".to_owned())]
        );
        // Exclude missing local files.
        assert!(archive.recent_stickers(10, true).expect("lists").is_empty());
    }

    #[test]
    fn only_stickers_we_sent_are_recent() {
        let dir = tempfile::tempdir().expect("temp");
        let file = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, b"webp").expect("writes");
            path.display().to_string()
        };
        let (sent, received) = (file("sent.webp"), file("received.webp"));
        let archive = Archive::in_memory().expect("opens");
        archive.ensure_chat("a@s.whatsapp.net", "A").expect("chat");
        archive
            .insert_message(&sticker("a@s.whatsapp.net", "s1", 10, Some(&sent)), None)
            .expect("inserted");
        let mut theirs = sticker("a@s.whatsapp.net", "s2", 20, Some(&received));
        theirs.from_me = false;
        archive.insert_message(&theirs, None).expect("inserted");
        let mut unfetched = sticker("a@s.whatsapp.net", "s3", 30, None);
        unfetched.from_me = false;
        archive
            .insert_message(&unfetched, Some(b"raw"))
            .expect("inserted");
        let recent: Vec<_> = archive
            .recent_stickers(10, true)
            .expect("lists")
            .into_iter()
            .map(|sticker| sticker.path.display().to_string())
            .collect();
        assert_eq!(recent, vec![sent], "a received sticker is not recent");
        assert!(
            archive.stickers_without_file(10).expect("lists").is_empty(),
            "a received sticker is not fetched for Recent"
        );
    }

    #[test]
    fn received_stickers_have_their_own_list() {
        let dir = tempfile::tempdir().expect("temp");
        let file = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, b"webp").expect("writes");
            path.display().to_string()
        };
        let (sent, received) = (file("sent.webp"), file("received.webp"));
        let archive = Archive::in_memory().expect("opens");
        archive.ensure_chat("a@s.whatsapp.net", "A").expect("chat");
        archive
            .insert_message(&sticker("a@s.whatsapp.net", "s1", 10, Some(&sent)), None)
            .expect("inserted");
        let mut theirs = sticker("a@s.whatsapp.net", "s2", 20, Some(&received));
        theirs.from_me = false;
        archive.insert_message(&theirs, None).expect("inserted");
        let listed: Vec<_> = archive
            .recent_stickers(10, false)
            .expect("lists")
            .into_iter()
            .map(|sticker| sticker.path.display().to_string())
            .collect();
        assert_eq!(listed, vec![received]);
    }

    #[test]
    fn a_sticker_received_in_a_locked_chat_is_not_listed() {
        let dir = tempfile::tempdir().expect("temp");
        let file = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, b"webp").expect("writes");
            path.display().to_string()
        };
        let (open, hidden) = (file("open.webp"), file("hidden.webp"));
        let archive = Archive::in_memory().expect("opens");
        for (chat, id, path) in [
            ("a@s.whatsapp.net", "s1", &open),
            ("b@s.whatsapp.net", "s2", &hidden),
        ] {
            archive.ensure_chat(chat, "A").expect("chat");
            let mut theirs = sticker(chat, id, 10, Some(path));
            theirs.from_me = false;
            archive.insert_message(&theirs, None).expect("inserted");
        }
        archive.set_locked("b@s.whatsapp.net", true).expect("locks");
        let listed: Vec<_> = archive
            .recent_stickers(10, false)
            .expect("lists")
            .into_iter()
            .map(|sticker| sticker.path.display().to_string())
            .collect();
        assert_eq!(listed, vec![open]);
    }
}
