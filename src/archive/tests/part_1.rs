use super::*;


#[test]
fn a_batch_commits_its_writes_together() {
    let archive = super::Archive::in_memory().unwrap();
    archive.begin_batch().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "One").unwrap();
    archive.ensure_chat("2@s.whatsapp.net", "Two").unwrap();
    assert!(archive.in_batch_for_test());
    archive.end_batch().unwrap();
    assert!(!archive.in_batch_for_test(), "nothing is left open");
    assert!(archive.chat("1@s.whatsapp.net").unwrap().is_some());
    assert!(archive.chat("2@s.whatsapp.net").unwrap().is_some());
}

/// A step that fails inside a batch rolls back alone, as it did when
/// it committed by itself, and the steps around it still land.
#[test]
fn a_failed_step_inside_a_batch_rolls_back_alone() {
    let archive = super::Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "One").unwrap();
    archive
        .insert_message(&message("1@s.whatsapp.net", "gone", 100, false), None)
        .unwrap();
    archive.begin_batch().unwrap();
    archive.ensure_chat("2@s.whatsapp.net", "Two").unwrap();
    // A nested batch of its own that fails half way.
    set_message_deletion_failure(&archive, true);
    assert!(
        archive
            .delete_message_aliases(&["1@s.whatsapp.net".into()], "gone")
            .is_err()
    );
    set_message_deletion_failure(&archive, false);
    archive.ensure_chat("3@s.whatsapp.net", "Three").unwrap();
    archive.end_batch().unwrap();
    assert!(!archive.in_batch_for_test());
    assert!(archive.chat("2@s.whatsapp.net").unwrap().is_some());
    assert!(archive.chat("3@s.whatsapp.net").unwrap().is_some());
    assert!(
        !archive.message_removed("1@s.whatsapp.net", "gone").unwrap(),
        "the failed step's barrier rolled back with it"
    );
    assert!(
        archive
            .message("1@s.whatsapp.net", "gone")
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_batch_that_cannot_commit_leaves_no_transaction_open() {
    let archive = super::Archive::in_memory().unwrap();
    archive.begin_batch().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "One").unwrap();
    // Something ended the transaction under the batch.
    archive.connection.execute_batch("ROLLBACK").unwrap();
    assert!(archive.end_batch().is_err());
    assert!(!archive.in_batch_for_test());
    archive.ensure_chat("2@s.whatsapp.net", "Two").unwrap();
    assert!(archive.chat("2@s.whatsapp.net").unwrap().is_some());
}

/// Failed unlink cannot apply the previous account's terminal barriers.
#[test]
fn completed_deletion_barriers_remain_owned_after_failed_unlink() {
    let archive = Archive::in_memory().unwrap();
    let chat = "1-1@g.us";
    archive.set_meta("me_pn", "old-account").unwrap();
    archive.ensure_chat(chat, "Fixture").unwrap();
    archive
        .insert_message(&message(chat, "removed", 100, true), None)
        .unwrap();
    archive.delete_message(chat, "removed").unwrap();
    archive
        .insert_message(&message(chat, "kept", 200, true), None)
        .unwrap();
    set_message_deletion_failure(&archive, true);
    assert!(archive.clear().is_err());
    set_message_deletion_failure(&archive, false);
    archive.set_meta("me_pn", "new-account").unwrap();
    assert!(!archive.message_removed(chat, "removed").unwrap());
    assert!(archive.removed_message_ids(chat).unwrap().is_empty());
    archive
        .insert_message(&message(chat, "removed", 100, true), None)
        .unwrap();
    assert!(archive.message(chat, "removed").unwrap().is_some());
    archive.set_meta("me_pn", "old-account").unwrap();
    assert!(archive.message_removed(chat, "removed").unwrap());
    archive.set_meta("me_pn", "new-account").unwrap();
    archive.delete_message(chat, "removed").unwrap();
    assert!(archive.message_removed(chat, "removed").unwrap());
    archive.set_meta("me_pn", "old-account").unwrap();
    assert!(!archive.message_removed(chat, "removed").unwrap());
}

/// Confirmed work survives encrypted restart and blocks replay before cleanup.
#[test]
fn confirmed_deletion_survives_restart_without_an_outgoing_request() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("fixture.db");
    let key = [73; 32];
    let chat = "1@s.whatsapp.net";
    let aliases = [chat.to_owned()];
    {
        let archive = Archive::open_with_key(&path, &key).unwrap();
        archive.ensure_chat(chat, "Fixture").unwrap();
        archive
            .insert_message(&message(chat, "removed", 100, true), None)
            .unwrap();
        archive
            .confirm_message_removal("fixture-account", &aliases, "removed")
            .unwrap();
        set_message_deletion_failure(&archive, true);
        assert!(archive.delete_message_aliases(&aliases, "removed").is_err());
        // A confirmation for an unseen message also survives without message metadata.
        archive
            .confirm_message_removal("fixture-account", &aliases, "unseen")
            .unwrap();
    }
    let archive = Archive::open_with_key(&path, &key).unwrap();
    assert!(
        archive
            .confirmed_message_removals("another-account")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        archive
            .confirmed_message_removals("fixture-account")
            .unwrap()
            .len(),
        2
    );
    assert!(
        archive
            .pending_message_removals("fixture-account")
            .unwrap()
            .is_empty()
    );
    assert!(archive.message_removed(chat, "removed").unwrap());
    archive.set_meta("me_pn", "another-account").unwrap();
    assert!(!archive.message_removed(chat, "removed").unwrap());
    archive.set_meta("me_pn", "fixture-account").unwrap();
    assert!(archive.message_removed(chat, "removed").unwrap());
    archive
        .insert_message(&message(chat, "unseen", 200, true), None)
        .unwrap();
    assert!(archive.message(chat, "unseen").unwrap().is_none());
    set_message_deletion_failure(&archive, false);
    for (chat, id) in archive
        .confirmed_message_removals("fixture-account")
        .unwrap()
    {
        archive.delete_message_aliases(&[chat], &id).unwrap();
    }
    assert!(archive.message(chat, "removed").unwrap().is_none());
    assert!(
        archive
            .confirmed_message_removals("fixture-account")
            .unwrap()
            .is_empty()
    );
    archive
        .confirm_message_removal("fixture-account", &aliases, "unlinked")
        .unwrap();
    archive.clear().unwrap();
    assert!(
        archive
            .confirmed_message_removals("fixture-account")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn group_description_migrates_existing_chats() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(SCHEMA).unwrap();
    connection
        .execute_batch(
            "INSERT INTO chats (id, name, kind) VALUES ('fixture@g.us', 'Fixture', 'group');",
        )
        .unwrap();
    let archive = Archive::prepare(connection).unwrap();
    let columns: Vec<String> = archive
        .connection
        .prepare("PRAGMA table_info(chats)")
        .unwrap()
        .query_map([], |row| row.get(1))
        .unwrap()
        .collect::<Result<_>>()
        .unwrap();
    assert!(columns.iter().any(|name| name == "group_description"));
    let description: Option<String> = archive
        .connection
        .query_row(
            "SELECT group_description FROM chats WHERE id = 'fixture@g.us'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(description, None);
}

#[test]
fn group_description_states_survive_partial_updates_and_reopening() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("fixture.db");
    let key = [32; 32];
    let group = "fixture@g.us";
    {
        let archive = Archive::open_with_key(&path, &key).unwrap();
        archive.ensure_chat(group, "Fixture").unwrap();
        assert_eq!(
            archive.chat(group).unwrap().unwrap().group_description,
            None
        );
        archive.set_group_description(group, " \n\t").unwrap();
        assert_eq!(
            archive
                .chat(group)
                .unwrap()
                .unwrap()
                .group_description
                .as_deref(),
            Some("")
        );
        archive
            .set_group_description(group, " First line 🦀\nSecond line ")
            .unwrap();
        archive
            .upsert_chat(&Chat::new(group.into(), "From history".into()))
            .unwrap();
        archive
            .set_group_info(group, None, &["peer@s.whatsapp.net".into()], false)
            .unwrap();
        assert_eq!(
            archive.chats().unwrap()[0].group_description.as_deref(),
            Some(" First line 🦀\nSecond line ")
        );
    }
    let archive = Archive::open_with_key(&path, &key).unwrap();
    assert_eq!(
        archive
            .chat(group)
            .unwrap()
            .unwrap()
            .group_description
            .as_deref(),
        Some(" First line 🦀\nSecond line ")
    );
    archive.set_group_description(group, "").unwrap();
    drop(archive);
    let archive = Archive::open_with_key(&path, &key).unwrap();
    assert_eq!(
        archive
            .chat(group)
            .unwrap()
            .unwrap()
            .group_description
            .as_deref(),
        Some("")
    );
}

#[test]
fn group_descriptions_stay_in_their_account_archives() {
    let root = tempfile::tempdir().unwrap();
    let dirs = crate::paths::AppDirs::under(root.path());
    let first = dirs.account(&crate::model::AccountId("1".into()));
    let second = dirs.account(&crate::model::AccountId("2".into()));
    first.ensure().unwrap();
    second.ensure().unwrap();
    let first_archive = Archive::open_with_key(&first.archive_db(), &[11; 32]).unwrap();
    let second_archive = Archive::open_with_key(&second.archive_db(), &[12; 32]).unwrap();
    let group = "fixture@g.us";
    first_archive.ensure_chat(group, "Fixture").unwrap();
    second_archive.ensure_chat(group, "Fixture").unwrap();
    first_archive
        .set_group_description(group, "First account")
        .unwrap();
    assert_eq!(
        second_archive
            .chat(group)
            .unwrap()
            .unwrap()
            .group_description,
        None
    );
    second_archive
        .set_group_description(group, "Second account")
        .unwrap();
    assert_eq!(
        first_archive
            .chat(group)
            .unwrap()
            .unwrap()
            .group_description
            .as_deref(),
        Some("First account")
    );
    drop(first_archive);
    drop(second_archive);
    for (account, key, expected) in [
        (first, [11; 32], "First account"),
        (second, [12; 32], "Second account"),
    ] {
        let archive = Archive::open_with_key(&account.archive_db(), &key).unwrap();
        assert_eq!(
            archive
                .chat(group)
                .unwrap()
                .unwrap()
                .group_description
                .as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn starring_a_message_survives_a_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("fixture.db");
    let key = [7; 32];
    {
        let archive = Archive::open_with_key(&path, &key).unwrap();
        archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
        archive
            .insert_message(&message("1@s.whatsapp.net", "m1", 100, false), None)
            .unwrap();
        archive.star("1@s.whatsapp.net", "m1", 500).unwrap();
    }
    let archive = Archive::open_with_key(&path, &key).unwrap();
    assert!(
        archive
            .starred_ids("1@s.whatsapp.net")
            .unwrap()
            .contains("m1")
    );
    let list = archive.starred(50).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].starred_at, 500);
    assert_eq!(list[0].message.content.full_summary(), "message m1");
    archive.unstar("1@s.whatsapp.net", "m1", 600).unwrap();
    assert!(archive.starred(50).unwrap().is_empty());
}

#[test]
fn an_older_unstar_does_not_clear_a_newer_star() {
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
    archive
        .insert_message(&message("1@s.whatsapp.net", "m1", 100, false), None)
        .unwrap();
    archive.star("1@s.whatsapp.net", "m1", 500).unwrap();
    assert!(
        !archive
            .set_star("1@s.whatsapp.net", "m1", false, 400, false)
            .unwrap()
    );
    assert_eq!(archive.starred(50).unwrap().len(), 1);
    assert!(
        archive
            .set_star("1@s.whatsapp.net", "m1", false, 700, false)
            .unwrap()
    );
    assert!(archive.starred(50).unwrap().is_empty());
}

/// A star and the unstar that follows it can share a second, and the
/// phone may replay the star later with that same second. The replay must
/// not put back a star the reader has already removed.
#[test]
fn a_replayed_star_in_the_same_second_does_not_come_back() {
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
    archive
        .insert_message(&message("1@s.whatsapp.net", "m1", 100, false), None)
        .unwrap();
    archive.star("1@s.whatsapp.net", "m1", 500).unwrap();
    assert!(
        archive
            .set_star("1@s.whatsapp.net", "m1", false, 500, false)
            .unwrap(),
        "the unstar of the same second is the newer one"
    );
    assert!(
        !archive
            .set_star("1@s.whatsapp.net", "m1", true, 500, true)
            .unwrap(),
        "the replay does not put the star back"
    );
    assert!(archive.starred(50).unwrap().is_empty());
    // A live event of that same second still wins over the stored row.
    assert!(
        archive
            .set_star("1@s.whatsapp.net", "m1", true, 500, false)
            .unwrap()
    );
    assert_eq!(archive.starred(50).unwrap().len(), 1);
}

#[test]
fn a_locked_chat_stays_out_of_the_starred_list() {
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
    archive
        .insert_message(&message("1@s.whatsapp.net", "m1", 100, false), None)
        .unwrap();
    archive.star("1@s.whatsapp.net", "m1", 500).unwrap();
    archive.set_locked("1@s.whatsapp.net", true).unwrap();
    assert!(archive.starred(50).unwrap().is_empty());
    archive.set_locked("1@s.whatsapp.net", false).unwrap();
    assert_eq!(archive.starred(50).unwrap().len(), 1);
}

#[test]
fn a_deleted_message_leaves_the_starred_list() {
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
    archive
        .insert_message(&message("1@s.whatsapp.net", "m1", 100, false), None)
        .unwrap();
    archive.star("1@s.whatsapp.net", "m1", 500).unwrap();
    assert_eq!(archive.starred(50).unwrap().len(), 1);
    assert!(archive.delete_message("1@s.whatsapp.net", "m1").unwrap());
    assert!(
        archive.starred(50).unwrap().is_empty(),
        "the list hides a message deleted here"
    );
}

#[test]
fn starred_messages_come_back_newest_star_first() {
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
    for (id, at) in [("old", 100), ("new", 900)] {
        archive
            .insert_message(&message("1@s.whatsapp.net", id, 50, false), None)
            .unwrap();
        archive.star("1@s.whatsapp.net", id, at).unwrap();
    }
    let list = archive.starred(50).unwrap();
    let ids: Vec<&str> = list.iter().map(|entry| entry.message.id.as_str()).collect();
    assert_eq!(ids, vec!["new", "old"]);
}

#[test]
fn a_starred_message_keeps_its_whole_text() {
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
    let mut written = message("1@s.whatsapp.net", "m1", 100, false);
    written.content = Content::text("first line\nsecond line");
    archive.insert_message(&written, None).unwrap();
    archive.star("1@s.whatsapp.net", "m1", 500).unwrap();
    let list = archive.starred(50).unwrap();
    assert_eq!(
        list[0].message.content.full_summary(),
        "first line\nsecond line",
        "the list draws the message as written, not only its first line"
    );
    assert_eq!(
        list[0].message.timestamp, 100,
        "the bubble can show the message's time"
    );
}

/// `left` reads like a SQL keyword, so this pins down that it is usable as
/// a column name on the engine the app ships: the migration adds it to an
/// archive that predates it and already holds rows, and the reads and the
/// write the leave goes through name it bare and qualified.
#[test]
fn the_leave_column_lands_on_an_archive_that_predates_it() {
    fn has_left(connection: &Connection) -> bool {
        connection
            .prepare("PRAGMA table_info(chats)")
            .expect("table info")
            .query_map([], |row| row.get::<_, String>(1))
            .expect("column names")
            .any(|name| name.as_deref() == Ok("left"))
    }

    let connection = Connection::open_in_memory().expect("opens");
    // An archive made before the leave feature: the chats table without
    // `left`, and rows already in it. `left` is not in `SCHEMA`, it only
    // ever arrives through `MIGRATIONS`.
    connection.execute_batch(SCHEMA).expect("the older schema");
    connection
        .execute_batch(
            "INSERT INTO chats (id, name, kind) VALUES ('1-2@g.us', 'Rust', 'group');
             INSERT INTO chats (id, name, kind) VALUES ('3@s.whatsapp.net', 'Ana', 'direct');",
        )
        .expect("rows");
    assert!(!has_left(&connection), "the table predates the column");

    // The archive the migration leaves behind, not a fresh one: every
    // assertion below has to run against the table `left` was just added
    // to, which is the one the review asked about.
    let archive = Archive::prepare(connection).expect("the migration adds the column");
    assert!(has_left(&archive.connection), "the column arrived");

    // The row that was there when the column arrived takes the default.
    let id = "1-2@g.us";
    assert!(
        !archive.chat(id).expect("row").expect("chat").left,
        "an existing row takes the default"
    );
    assert!(
        !archive
            .chat("3@s.whatsapp.net")
            .expect("row")
            .expect("chat")
            .left,
        "and so does the other one"
    );
    // The write, then the read that goes through `CHAT_COLUMNS`, which
    // names `c.left` in the same statement as its `LEFT JOIN`.
    archive.set_left(id, true).expect("the update");
    assert!(archive.chat(id).expect("row").expect("chat").left);
    archive.set_left(id, false).expect("the update back");
    assert!(!archive.chat(id).expect("row").expect("chat").left);
    // And the name on its own, bare and unqualified, in a select, in an
    // update and in a where.
    let mut statement = archive
        .connection
        .prepare("SELECT left FROM chats")
        .expect("a bare left in a select");
    assert_eq!(
        statement
            .query_row([], |row| row.get::<_, i64>(0))
            .expect("the value"),
        0
    );
    archive
        .connection
        .execute("UPDATE chats SET left = 1", [])
        .expect("a bare left in an update");
    let marked: i64 = archive
        .connection
        .query_row("SELECT COUNT(*) FROM chats WHERE left = 1", [], |row| {
            row.get(0)
        })
        .expect("a bare left in a where");
    assert_eq!(marked, 2, "both rows took the update");
}

#[test]
fn a_leave_outlives_a_group_info_refresh() {
    let archive = Archive::in_memory().expect("opens");
    let id = "1-2@g.us";
    archive.ensure_chat(id, "Rust").expect("chat");
    archive.set_left(id, true).expect("left");
    assert!(archive.chat(id).expect("row").expect("chat").left);
    // The phone's metadata rewrites `read_only` on every refresh, which is
    // why the leave needs a field of its own.
    archive
        .set_group_info(id, Some("Rust"), &["other@s.whatsapp.net".into()], false)
        .expect("info");
    let row = archive.chat(id).expect("row").expect("chat");
    assert!(row.left, "the leave is remembered");
    assert!(!row.read_only, "the metadata is applied as it came");
    archive.set_left(id, false).expect("rejoined");
    assert!(!archive.chat(id).expect("row").expect("chat").left);
}

#[test]
fn pinning_caps_at_three_active_and_drops_expired() {
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
    for id in ["a", "b", "c", "d"] {
        archive
            .insert_message(&message("1@s.whatsapp.net", id, 100, false), None)
            .unwrap();
    }
    archive.pin("1@s.whatsapp.net", "a", 10, 1_000).unwrap();
    archive.pin("1@s.whatsapp.net", "b", 20, 1_000).unwrap();
    archive.pin("1@s.whatsapp.net", "c", 30, 1_000).unwrap();
    assert!(archive.pin_full("1@s.whatsapp.net", "d", 50).unwrap());
    assert!(!archive.pin_full("1@s.whatsapp.net", "a", 50).unwrap());
    archive.unpin("1@s.whatsapp.net", "b", 35).unwrap();
    assert!(!archive.pin_full("1@s.whatsapp.net", "d", 50).unwrap());
    archive.pin("1@s.whatsapp.net", "d", 40, 1_000).unwrap();
    let ids = archive.pinned_ids("1@s.whatsapp.net", 50).unwrap();
    assert!(ids.contains("a") && ids.contains("c") && ids.contains("d"));
    assert!(!ids.contains("b"));
    archive.pin("1@s.whatsapp.net", "a", 10, 40).unwrap();
    let ids = archive.pinned_ids("1@s.whatsapp.net", 50).unwrap();
    assert!(!ids.contains("a"), "expired pins leave the active set");
}

#[test]
fn chat_pins_list_newest_first_with_message_body() {
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
    archive
        .insert_message(&message("1@s.whatsapp.net", "old", 10, false), None)
        .unwrap();
    archive
        .insert_message(&message("1@s.whatsapp.net", "new", 20, true), None)
        .unwrap();
    archive.pin("1@s.whatsapp.net", "old", 1, 1_000).unwrap();
    archive.pin("1@s.whatsapp.net", "new", 2, 1_000).unwrap();
    archive.pin("1@s.whatsapp.net", "ghost", 3, 1_000).unwrap();
    let rows = archive.chat_pins("1@s.whatsapp.net", 50).unwrap();
    let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, vec!["new", "old"]);
    assert_eq!(rows[0].text, "message new");
    assert!(rows[0].from_me);
    assert!(rows[0].pinner.by_me, "a pin made here says so");
    assert!(rows[0].pinner.sender.is_empty());
}

#[test]
fn a_pin_made_elsewhere_remembers_who_made_it() {
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
    archive
        .insert_message(&message("1@s.whatsapp.net", "m1", 10, false), None)
        .unwrap();
    let bob = Pinner {
        by_me: false,
        sender: "bob@s.whatsapp.net".to_owned(),
    };
    archive
        .pin_from("1@s.whatsapp.net", "m1", 500, 9_000, &bob)
        .unwrap();
    let rows = archive.chat_pins("1@s.whatsapp.net", 600).unwrap();
    assert_eq!(rows[0].pinner, bob, "the notice can name who pinned it");
    // An older pin from anyone loses to the state already stored.
    assert!(
        !archive
            .pin_from("1@s.whatsapp.net", "m1", 400, 9_000, &bob)
            .unwrap()
    );
    let rows = archive.chat_pins("1@s.whatsapp.net", 600).unwrap();
    assert_eq!(rows.len(), 1, "the newer pin stands");
    assert_eq!(rows[0].pinned_at, 500);
    // And an unpin from someone else takes it away.
    archive
        .set_pin("1@s.whatsapp.net", "m1", false, 700, 0, &bob)
        .unwrap();
    assert!(
        archive
            .chat_pins("1@s.whatsapp.net", 800)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_message_deleted_here_or_for_everyone_stops_being_a_pin() {
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
    for id in ["a", "b", "c", "d"] {
        archive
            .insert_message(&message("1@s.whatsapp.net", id, 100, false), None)
            .unwrap();
    }
    for id in ["a", "b", "c"] {
        archive.pin("1@s.whatsapp.net", id, 10, 9_000).unwrap();
    }
    assert!(archive.pin_full("1@s.whatsapp.net", "d", 50).unwrap());

    // Deleted here: the pin goes with the message, so the slot is free
    // rather than held for the rest of the pin's seven days.
    archive.delete_message("1@s.whatsapp.net", "c").unwrap();
    assert!(!archive.pin_full("1@s.whatsapp.net", "d", 50).unwrap());
    assert_eq!(
        archive.chat_pins("1@s.whatsapp.net", 50).unwrap().len(),
        2,
        "the line shows the pins left"
    );

    // Deleted for everyone: the same, for the stub that stays behind.
    archive
        .set_content("1@s.whatsapp.net", "b", &Content::Revoked, false)
        .unwrap();
    assert!(!archive.pin_full("1@s.whatsapp.net", "d", 50).unwrap());
    assert_eq!(archive.chat_pins("1@s.whatsapp.net", 50).unwrap().len(), 1);
}

/// History and reconnects replay old pins. A message deleted here keeps a
/// deletion barrier, so its replayed pin must not come back and take one
/// of the chat's three slots again; nor may one revoked for everyone.
#[test]
fn a_replayed_pin_of_a_deleted_message_stays_gone() {
    let chat = "1@s.whatsapp.net";
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat(chat, "Fixture").unwrap();
    for id in ["a", "b", "c", "d"] {
        archive
            .insert_message(&message(chat, id, 100, false), None)
            .unwrap();
    }
    for id in ["a", "b", "c"] {
        archive.pin(chat, id, 10, 9_000).unwrap();
    }
    archive.delete_message(chat, "c").unwrap();
    archive
        .set_content(chat, "b", &Content::Revoked, false)
        .unwrap();

    // The same pins arrive again, as a history replay sends them.
    for id in ["b", "c"] {
        let by = Pinner {
            by_me: false,
            sender: "2@s.whatsapp.net".into(),
        };
        assert!(
            !archive.pin_from(chat, id, 10, 9_000, &by).unwrap(),
            "{id} takes no pin back"
        );
    }
    assert_eq!(
        archive.pinned_ids(chat, 50).unwrap(),
        std::collections::HashSet::from(["a".to_owned()]),
        "only the message still here counts"
    );
    assert!(!archive.pin_full(chat, "d", 50).unwrap());
    // A barrier from before the pin row existed counts the same.
    archive.delete_message(chat, "a").unwrap();
    archive
        .connection
        .execute(
            "INSERT INTO message_pins (chat, id, pinned, pinned_at, expires_at)
             VALUES (?1, 'a', 1, 10, 9000)",
            [chat],
        )
        .unwrap();
    assert!(archive.pinned_ids(chat, 50).unwrap().is_empty());
}

#[test]
fn an_older_pin_does_not_undo_a_newer_unpin() {
    let archive = Archive::in_memory().unwrap();
    archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
    archive
        .insert_message(&message("1@s.whatsapp.net", "m1", 100, false), None)
        .unwrap();
    assert!(archive.pin("1@s.whatsapp.net", "m1", 500, 9_000).unwrap());
    assert!(!archive.unpin("1@s.whatsapp.net", "m1", 400).unwrap());
    assert!(
        archive
            .pinned_ids("1@s.whatsapp.net", 600)
            .unwrap()
            .contains("m1")
    );
    assert!(archive.unpin("1@s.whatsapp.net", "m1", 700).unwrap());
    assert!(
        archive
            .pinned_ids("1@s.whatsapp.net", 800)
            .unwrap()
            .is_empty()
    );
    assert!(!archive.pin("1@s.whatsapp.net", "m1", 650, 9_000).unwrap());
    assert!(
        archive
            .pinned_ids("1@s.whatsapp.net", 800)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_chat_search_is_scoped_ordered_and_escaped() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    let other = "2@s.whatsapp.net";
    archive.ensure_chat(chat, "Ada").expect("chat");
    archive.ensure_chat(other, "Grace").expect("chat");
    let text = |id: &str, at: i64, body: &str| {
        let mut message = message(chat, id, at, false);
        message.content = Content::text(body);
        message
    };
    let mut elsewhere = message(other, "x1", 15, false);
    elsewhere.content = Content::text("engine notes");
    for message in [
        text("m1", 10, "The Difference Engine"),
        text("m2", 20, "Nothing here"),
        text("m3", 30, "the engine again"),
        elsewhere,
    ] {
        archive.insert_message(&message, None).expect("insert");
    }
    fn ids(hits: Vec<Message>) -> Vec<String> {
        hits.into_iter().map(|hit| hit.id).collect()
    }
    // Only this chat, newest first, the order the pane lists them in.
    assert_eq!(
        ids(archive
            .search_chat_messages(chat, "engine", None, None, 50)
            .expect("search")),
        vec!["m3".to_owned(), "m1".to_owned()]
    );
    // The limit keeps the newest matches.
    assert_eq!(
        ids(archive
            .search_chat_messages(chat, "engine", None, None, 1)
            .expect("search")),
        vec!["m3".to_owned()]
    );
    // A chat whose messages do not match has no hits.
    assert!(
        archive
            .search_chat_messages(other, "nothing", None, None, 50)
            .expect("search")
            .is_empty()
    );
    // Wildcards are text, like the cross-chat search.
    assert!(
        archive
            .search_chat_messages(chat, "%", None, None, 50)
            .expect("search")
            .is_empty()
    );
    // A day range narrows it, and an empty query matches the whole day.
    assert_eq!(
        ids(archive
            .search_chat_messages(chat, "engine", Some(25), Some(100), 50)
            .expect("day")),
        vec!["m3".to_owned()]
    );
    assert_eq!(
        ids(archive
            .search_chat_messages(chat, "", Some(25), Some(100), 50)
            .expect("day only")),
        vec!["m3".to_owned()]
    );
}

/// Checks that archive search indexes fixture text, attachment captions and file names.
#[test]
fn search_finds_text_captions_and_file_names() {
    let archive = Archive::in_memory().expect("opens");
    archive
        .ensure_chat("1@s.whatsapp.net", "Ada")
        .expect("chat");
    let media = || crate::model::Media {
        mime: "application/pdf".into(),
        size: 1,
        width: None,
        height: None,
        album: None,
        path: None,
        state: crate::model::MediaState::Idle,
    };
    let mut plain = message("1@s.whatsapp.net", "m1", 10, false);
    plain.content = Content::text("The Difference Engine assembles");
    let mut caption = message("1@s.whatsapp.net", "m2", 20, true);
    caption.content = Content::Document {
        media: media(),
        file_name: "Notes on the Engine.pdf".into(),
        caption: Some("progress at 100% now".into()),
        pages: None,
    };
    let mut other = message("1@s.whatsapp.net", "m3", 30, false);
    other.content = Content::text("Nothing of note");
    for row in [&plain, &caption, &other] {
        archive.insert_message(row, None).expect("insert");
    }
    // Match body and filename case-insensitively, newest first.
    let hits = archive.search_messages("ENGINE", 10).expect("search");
    let ids: Vec<&str> = hits.iter().map(|hit| hit.id.as_str()).collect();
    assert_eq!(ids, vec!["m2", "m1"]);
    // Escape LIKE wildcards from the search query.
    let hits = archive.search_messages("100%", 10).expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "m2");
    assert!(
        archive
            .search_messages("100&", 10)
            .expect("search")
            .is_empty(),
        "the percent sign was matched literally"
    );
    assert!(
        archive
            .search_messages("zebra", 10)
            .expect("search")
            .is_empty()
    );
    // Apply the result limit.
    let hits = archive.search_messages("e", 1).expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "m3", "newest first");
}

#[test]
fn migrations_add_columns_to_an_older_archive() {
    let connection = Connection::open_in_memory().expect("opens");
    connection
        .execute_batch(
            "CREATE TABLE chats (id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL,
                last_activity INTEGER NOT NULL DEFAULT 0, unread INTEGER NOT NULL DEFAULT 0,
                archived INTEGER NOT NULL DEFAULT 0, pinned INTEGER NOT NULL DEFAULT 0, muted_until INTEGER);
             INSERT INTO chats (id, name, kind) VALUES ('1@s.whatsapp.net', 'A', 'direct');",
        )
        .expect("old schema");
    let archive = Archive::prepare(connection).expect("migrates");
    let chats = archive.chats().expect("chats");
    assert_eq!(chats.len(), 1);
    assert!(chats[0].participants.is_empty());
    assert!(!chats[0].read_only);
    assert!(!chats[0].marked_unread);
    assert!(!chats[0].locked, "the lock column migrates in unset");
    assert!(
        !chats[0].group_subject_known,
        "legacy group placeholders remain identifiable"
    );
    let mut with_thumbnail = message("1@s.whatsapp.net", "m1", 1, false);
    with_thumbnail.thumbnail = Some(vec![1, 2, 3]);
    archive
        .insert_message(&with_thumbnail, None)
        .expect("insert");
    assert_eq!(
        archive
            .message("1@s.whatsapp.net", "m1")
            .expect("read")
            .expect("exists")
            .thumbnail,
        Some(vec![1, 2, 3])
    );
    assert_eq!(
        archive
            .oldest("1@s.whatsapp.net")
            .expect("oldest")
            .map(|m| m.id),
        Some("m1".into())
    );
}

#[test]
fn a_favorite_mark_survives_a_chat_update() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Ada").expect("chat");
    archive.ensure_chat("2@s.whatsapp.net", "Bo").expect("chat");
    assert!(!archive.chat(chat).expect("read").expect("exists").favorite);
    archive
        .set_favorite("2@s.whatsapp.net", true)
        .expect("mark");
    archive.set_favorite(chat, true).expect("mark");
    assert_eq!(
        archive
            .chat(chat)
            .expect("read")
            .expect("exists")
            .favorite_position,
        1,
        "a new favorite goes to the end"
    );
    // Pinning and renaming leave the mark alone.
    archive.set_pinned(chat, true).expect("pin");
    archive.ensure_chat(chat, "Ada L.").expect("rename");
    let row = archive.chat(chat).expect("read").expect("exists");
    assert!(row.favorite);
    assert!(row.pinned);
    archive.set_favorite(chat, false).expect("unmark");
    assert!(!archive.chat(chat).expect("read").expect("exists").favorite);
}

#[test]
fn ephemeral_setting_keeps_the_newest_timestamp() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Ada").expect("chat");

    assert!(archive.set_ephemeral(chat, 604_800, 20).expect("setting"));
    assert!(!archive.set_ephemeral(chat, 86_400, 10).expect("stale"));

    assert_eq!(
        archive.ephemeral_expiration(chat).expect("expiration"),
        Some(604_800)
    );
}

#[test]
fn live_location_round_trips_and_upserts_in_place() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Ada").expect("chat");
    let live = |sequence: i64, ended: bool, thumbnail: Option<Vec<u8>>| {
        let mut row = message(chat, "live", 100, false);
        row.content = Content::LiveLocation {
            latitude: 51.5,
            longitude: -0.12,
            accuracy_m: Some(10),
            speed_mps: Some(1.1),
            heading_deg: Some(45),
            sequence,
            ended,
            updated: 0,
            newer_on_phone: false,
        };
        row.thumbnail = thumbnail;
        row
    };
    archive
        .insert_message(&live(1, false, None), None)
        .expect("insert");
    let read = archive
        .message(chat, "live")
        .expect("read")
        .expect("exists");
    assert_eq!(read.content, live(1, false, None).content);
    assert_eq!(read.thumbnail, None);

    // A newer update replaces the row in place rather than appending one.
    archive
        .insert_message(&live(2, false, Some(vec![1, 2, 3])), None)
        .expect("update");
    let updated = archive
        .message(chat, "live")
        .expect("read")
        .expect("exists");
    assert_eq!(
        updated.content,
        Content::LiveLocation {
            latitude: 51.5,
            longitude: -0.12,
            accuracy_m: Some(10),
            speed_mps: Some(1.1),
            heading_deg: Some(45),
            sequence: 2,
            ended: false,
            updated: 0,
            newer_on_phone: false,
        }
    );
    assert_eq!(updated.thumbnail, Some(vec![1, 2, 3]));
    assert_eq!(
        archive
            .latest_live_location(chat, &updated.sender, 100)
            .expect("query"),
        Some("live".to_owned())
    );
    assert_eq!(
        archive
            .latest_live_location(chat, &updated.sender, 101)
            .expect("query"),
        None
    );

    let rows: i64 = archive
        .connection
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE chat = ?1 AND id = ?2",
            rusqlite::params![chat, "live"],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(rows, 1);
}

#[test]
fn ephemeral_setting_preserves_explicitly_disabled_timer() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Ada").expect("chat");

    archive.set_ephemeral(chat, 0, 20).expect("setting");

    assert_eq!(
        archive.ephemeral_expiration(chat).expect("expiration"),
        Some(0)
    );
}

/// A timer WhatsApp turned off reaches the model as a zero rather than as
/// nothing, so the chat details can say "Off" instead of staying silent
/// about a timer the phone told us about.
#[test]
fn a_disabled_timer_reaches_the_chat() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Ada").expect("chat");

    archive.set_ephemeral(chat, 0, 20).expect("setting");

    let loaded = archive.chat(chat).expect("chat row").expect("a chat");
    assert_eq!(loaded.ephemeral_expiration, Some(0));
    assert_eq!(loaded.disappearing_timer(), None);

    archive.set_ephemeral(chat, 86_400, 30).expect("setting");

    let loaded = archive.chat(chat).expect("chat row").expect("a chat");
    assert_eq!(loaded.disappearing_timer(), Some(86_400));
}

/// The system row a timer change leaves is stored as structured content
/// and reloads as the same variant, not as prose; search never matches it.
#[test]
fn a_timer_notice_round_trips_and_stays_out_of_search() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Ada").expect("chat");
    let mut notice = message(chat, "timer", 100, false);
    notice.content = Content::DisappearingTimer { seconds: 604_800 };
    archive.insert_message(&notice, None).expect("insert");

    let loaded = archive
        .message(chat, "timer")
        .expect("reads")
        .expect("exists");
    assert_eq!(
        loaded.content,
        Content::DisappearingTimer { seconds: 604_800 }
    );
    assert_eq!(loaded.summary(), "Disappearing messages: 7 days");
    assert!(
        archive
            .search_messages("Disappearing", 10)
            .expect("search")
            .is_empty(),
        "a timer notice is not searchable"
    );
    // A date-only search in the chat (an empty needle) is not a text
    // search: the notice must be kept out of it as well, or it shows as a
    // result nothing can scroll to.
    archive
        .insert_message(&message(chat, "hello", 150, false), None)
        .expect("insert");
    let found: Vec<String> = archive
        .search_chat_messages(chat, "", Some(0), Some(200), 10)
        .expect("search")
        .into_iter()
        .map(|message| message.id)
        .collect();
    assert_eq!(found, vec!["hello"], "only real messages are listed");
}

#[test]
fn reading_a_chat_uses_the_latest_real_message_not_a_timer_notice() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Ada").expect("chat");
    archive
        .insert_message(&message(chat, "real", 100, false), None)
        .expect("real message");
    let notice = timer_notice(chat, "change", 300);
    archive.insert_message(&notice, None).expect("timer notice");

    archive.mark_read(chat).expect("read");

    assert_eq!(
        archive.read_through(chat).expect("read position"),
        Some(100)
    );
}

#[test]
fn a_zero_unread_snapshot_does_not_read_through_a_timer_notice() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Ada").expect("chat");
    archive
        .insert_message(&message(chat, "real", 100, false), None)
        .expect("real message");
    let notice = timer_notice(chat, "change", 300);
    archive.insert_message(&notice, None).expect("timer notice");
    archive.bump_unread(chat).expect("unread");

    archive
        .mark_history_read_through(chat, 300)
        .expect("history snapshot");

    assert_eq!(
        archive.read_through(chat).expect("read position"),
        Some(100)
    );
    assert_eq!(archive.chat(chat).expect("chat").unwrap().unread, 0);
}

/// A timer notice is not a message the reader owes a receipt for, and it
/// must not keep a chat looking unread after the real message was read.
#[test]
fn a_timer_notice_does_not_keep_a_chat_unread() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Ada").expect("chat");
    archive
        .insert_message(&message(chat, "real", 100, false), None)
        .expect("insert");
    let notice = timer_notice(chat, "x", 200);
    archive.insert_message(&notice, None).expect("insert");

    // The id path counts only the real incoming messages after the read.
    archive.bump_unread(chat).expect("bump");
    archive.mark_read_to(chat, "real").expect("read");
    assert_eq!(archive.chat(chat).expect("chat").expect("exists").unread, 0);

    // The timestamp path counts the same way.
    archive.bump_unread(chat).expect("bump");
    archive.mark_read_through(chat, 100).expect("read through");
    assert_eq!(archive.chat(chat).expect("chat").expect("exists").unread, 0);
}

/// An archive from before group editing learns who may edit a group's
/// info: its rows start as unknown, not as open to everyone, and the
/// metadata's answer and later lock notices are kept.
#[test]
fn group_edit_rights_migrate_as_unknown_and_persist() {
    let connection = Connection::open_in_memory().expect("opens");
    connection.execute_batch(SCHEMA).expect("the older schema");
    connection
        .execute_batch(
            "INSERT INTO chats (id, name, kind) VALUES ('1-2@g.us', 'Rust', 'group');",
        )
        .expect("row");
    let archive = Archive::prepare(connection).expect("the migration adds the columns");
    let id = "1-2@g.us";
    let row = archive.chat(id).unwrap().unwrap();
    assert_eq!(row.info_locked, None, "unknown until the metadata says");
    assert!(!row.admin);
    assert!(!row.can_edit_info());

    archive.set_group_rights(id, true, true).unwrap();
    let row = archive.chat(id).unwrap().unwrap();
    assert_eq!(row.info_locked, Some(true));
    assert!(row.admin);
    assert!(row.can_edit_info());

    // A lock notice leaves our role alone; a metadata refresh replaces both.
    archive.set_info_locked(id, false).unwrap();
    let row = archive.chat(id).unwrap().unwrap();
    assert_eq!(row.info_locked, Some(false));
    assert!(row.admin);
    archive.set_group_rights(id, true, false).unwrap();
    let row = archive.chat(id).unwrap().unwrap();
    assert!(!row.can_edit_info(), "demoted in a locked group");
    // A metadata refresh of members and subject does not touch them.
    archive
        .set_group_info(id, Some("Rust"), &["1@s.whatsapp.net".into()], false)
        .unwrap();
    assert_eq!(archive.chat(id).unwrap().unwrap().info_locked, Some(true));
}

/// An archive from before the history-start mark migrates every chat as
/// worth asking, and the mark persists once the phone sets it.
#[test]
fn history_start_migrates_unset_and_persists() {
    let connection = Connection::open_in_memory().expect("opens");
    connection.execute_batch(SCHEMA).expect("the older schema");
    connection
        .execute_batch(
            "INSERT INTO chats (id, name, kind) VALUES ('1@s.whatsapp.net', 'A', 'direct');",
        )
        .expect("row");
    let archive = Archive::prepare(connection).expect("the migration adds the column");
    let id = "1@s.whatsapp.net";
    assert!(!archive.history_start(id).unwrap());
    archive.set_history_start(id).unwrap();
    assert!(archive.history_start(id).unwrap());
    assert!(
        !archive.history_start("2@s.whatsapp.net").unwrap(),
        "an unknown chat has not reached its start"
    );
}

#[test]
fn group_info_is_kept() {
    let archive = Archive::in_memory().expect("opens");
    let chat = "1-2@g.us";
    archive.ensure_chat(chat, "Group").expect("chat");
    archive
        .set_group_info(
            chat,
            Some("Rust Berlin"),
            &["a@s.whatsapp.net".into()],
            true,
        )
        .expect("info");
    let row = archive.chat(chat).expect("chat").expect("exists");
    assert_eq!(row.name, "Rust Berlin");
    assert_eq!(row.participants, vec!["a@s.whatsapp.net"]);
    assert!(row.read_only);
    archive
        .set_group_info(chat, None, &[], false)
        .expect("info");
    assert_eq!(
        archive.chat(chat).expect("chat").expect("exists").name,
        "Rust Berlin"
    );
}

#[test]
fn empty_metadata_preserves_group_titles_and_keeps_placeholders_unresolved() {
    let archive = Archive::in_memory().unwrap();
    let id = "fixture@g.us";
    archive.ensure_chat(id, "Group").unwrap();
    assert!(!archive.chat(id).unwrap().unwrap().group_subject_known);
    archive
        .set_group_info(id, Some(""), &["1@s.whatsapp.net".into()], false)
        .unwrap();
    let row = archive.chat(id).unwrap().unwrap();
    assert_eq!(row.name, "Group");
    assert!(!row.group_subject_known);
    archive.rename_chat(id, "Weekend plans").unwrap();
    archive.set_group_info(id, Some("  "), &[], false).unwrap();
    assert_eq!(archive.chat(id).unwrap().unwrap().name, "Weekend plans");
    archive.rename_chat(id, "Group").unwrap();
    let row = archive.chat(id).unwrap().unwrap();
    assert_eq!(row.name, "Group");
    assert!(row.group_subject_known);
    archive.set_group_info(id, None, &[], false).unwrap();
    assert!(archive.chat(id).unwrap().unwrap().group_subject_known);
}

#[test]
fn existing_archives_request_preference_recovery_once_across_restarts() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("fixture.db");
    let key = [31; 32];
    {
        let archive = Archive::open_with_key(&path, &key).unwrap();
        archive.ensure_chat("1@s.whatsapp.net", "Fixture").unwrap();
        assert!(archive.take_preferences_refresh().unwrap());
        assert!(!archive.take_preferences_refresh().unwrap());
    }
    let archive = Archive::open_with_key(&path, &key).unwrap();
    assert!(!archive.take_preferences_refresh().unwrap());
    let fresh = Archive::in_memory().unwrap();
    assert!(!fresh.take_preferences_refresh().unwrap());
    fresh
        .ensure_chat("1@s.whatsapp.net", "Initial history")
        .unwrap();
    assert!(!fresh.take_preferences_refresh().unwrap());
}

#[test]
fn link_preview_setting_newest_wins() {
    let archive = Archive::in_memory().unwrap();
    assert_eq!(archive.link_previews_disabled().unwrap(), None);
    assert!(archive.set_link_previews_disabled_at(true, 200).unwrap());
    assert_eq!(archive.link_previews_disabled().unwrap(), Some(true));
    // A replayed older change does not undo it; a newer one does.
    assert!(archive.set_link_previews_disabled_at(false, 100).unwrap());
    assert_eq!(archive.link_previews_disabled().unwrap(), Some(true));
    assert!(!archive.set_link_previews_disabled_at(false, 300).unwrap());
    assert_eq!(archive.link_previews_disabled().unwrap(), Some(false));
}

#[test]
fn the_phones_keep_chats_archived_applies_in_timestamp_order() {
    let archive = Archive::in_memory().unwrap();
    assert_eq!(archive.unarchive_chats().unwrap(), None);
    assert!(archive.set_unarchive_chats_at(true, 200).unwrap());
    assert_eq!(archive.unarchive_chats().unwrap(), Some(true));
    // A replayed older change does not undo it; a newer one does.
    assert!(archive.set_unarchive_chats_at(false, 100).unwrap());
    assert_eq!(archive.unarchive_chats().unwrap(), Some(true));
    assert!(!archive.set_unarchive_chats_at(false, 300).unwrap());
    assert_eq!(archive.unarchive_chats().unwrap(), Some(false));
}

#[test]
fn mute_and_pin_versions_survive_restart_and_ignore_older_updates() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("fixture.db");
    let key = [29; 32];
    let id = "1@s.whatsapp.net";
    {
        let archive = Archive::open_with_key(&path, &key).unwrap();
        archive.ensure_chat(id, "Fixture").unwrap();
        archive.set_muted_at(id, Some(0), 200).unwrap();
        archive.set_pinned_at(id, true, 200).unwrap();
    }
    let archive = Archive::open_with_key(&path, &key).unwrap();
    archive.set_muted_at(id, None, 100).unwrap();
    archive.set_pinned_at(id, false, 100).unwrap();
    archive
        .upsert_chat(&Chat::new(id.into(), "History name".into()))
        .unwrap();
    let chat = archive.chat(id).unwrap().unwrap();
    assert_eq!(chat.name, "History name");
    assert_eq!(chat.muted_until, Some(0));
    assert!(chat.pinned);
    assert_eq!(chat.pinned_at, 200);
    archive.set_muted_at(id, None, 300).unwrap();
    archive.set_pinned_at(id, false, 300).unwrap();
    let chat = archive.chat(id).unwrap().unwrap();
    assert_eq!(chat.muted_until, None);
    assert!(!chat.pinned);
    assert_eq!(chat.pinned_at, 0);
}

/// Builds a chat with rows in every chat-scoped table: a text message, a
/// downloaded image, a poll with its history and a vote, and a group
/// receipt. The builder checks each table, so a missing row cannot let a
/// broken purge pass.
#[test]
fn only_the_sender_of_a_photo_gives_it_a_motion_clip() {
    let archive = Archive::in_memory().expect("archive");
    let chat = "group@g.us";
    archive.ensure_chat(chat, "Group").expect("chat");
    let mut photo = message(chat, "photo", 100, false);
    photo.sender = "alice@s.whatsapp.net".into();
    photo.content = Content::Image {
        motion: None,
        caption: None,
        media: crate::model::Media {
            mime: "image/jpeg".into(),
            size: 1,
            width: None,
            height: None,
            album: None,
            path: None,
            state: crate::model::MediaState::Idle,
        },
    };
    archive.insert_message(&photo, None).expect("insert");
    let marked = |archive: &Archive| {
        matches!(
            archive.message(chat, "photo").unwrap().unwrap().content,
            Content::Image {
                motion: Some(_),
                ..
            }
        )
    };
    assert!(
        !archive
            .put_motion_clip(chat, "photo", "mallory@s.whatsapp.net", b"theirs")
            .unwrap()
    );
    assert!(!marked(&archive));
    assert_eq!(archive.motion_clip(chat, "photo").unwrap(), None);
    assert!(
        archive
            .put_motion_clip(chat, "photo", "alice@s.whatsapp.net", b"hers")
            .unwrap()
    );
    assert!(marked(&archive));
    assert_eq!(
        archive.motion_clip(chat, "photo").unwrap().as_deref(),
        Some(&b"hers"[..])
    );
    // A clip that came first marks its photo when the photo is filed, and
    // leaves with it.
    archive
        .put_motion_clip(chat, "later", "alice@s.whatsapp.net", b"early")
        .unwrap();
    photo.id = "later".into();
    archive.insert_message(&photo, None).expect("insert");
    assert!(matches!(
        archive.message(chat, "later").unwrap().unwrap().content,
        Content::Image {
            motion: Some(_),
            ..
        }
    ));
    archive.delete_message(chat, "later").expect("delete");
    let left: i64 = archive
        .connection
        .query_row("SELECT COUNT(*) FROM motion_clips", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 2);
}

#[test]
fn deleting_a_chat_removes_it_with_its_messages_and_reports_its_media() {
    let archive = Archive::in_memory().expect("opens");
    let media = PathBuf::from("/cache/whatsappbro/media/m2.jpg");
    let gone = furnished_chat(&archive, "1@s.whatsapp.net", &media);
    let kept = furnished_chat(&archive, "2@s.whatsapp.net", &media);

    let removed = archive.delete_chat(&gone).expect("delete");

    assert!(removed.existed);
    assert_eq!(removed.media, vec![media]);
    assert!(archive.chat(&gone).expect("chat").is_none());
    assert!(
        archive
            .messages(&gone, None, 50)
            .expect("messages")
            .is_empty()
    );
    for table in CHAT_TABLES {
        assert_eq!(
            rows(&archive, table, &gone),
            0,
            "{table} still holds the chat"
        );
    }
    // Only the named chat goes; its neighbour is untouched.
    assert!(archive.chat(&kept).expect("chat").is_some());
    assert_eq!(
        archive.messages(&kept, None, 50).expect("messages").len(),
        2
    );
    for table in CHAT_TABLES {
        assert!(
            rows(&archive, table, &kept) > 0,
            "{table} lost the other chat"
        );
    }
}

#[test]
fn deleting_an_unknown_chat_reports_that_nothing_was_there() {
    let archive = Archive::in_memory().expect("opens");
    let removed = archive
        .delete_chat("nobody@s.whatsapp.net")
        .expect("delete");
    assert!(!removed.existed);
    assert!(removed.media.is_empty());
}

#[test]
fn delayed_chat_removal_preserves_newer_messages_and_survives_restart() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("fixture.db");
    let key = [42; 32];
    let chat = "1@s.whatsapp.net";
    {
        let archive = Archive::open_with_key(&path, &key).unwrap();
        archive.ensure_chat(chat, "Fixture").unwrap();
        for at in [100, 200, 300] {
            archive
                .insert_message(&message(chat, &format!("m{at}"), at, false), None)
                .unwrap();
        }
        archive.remove_chat_through(chat, 200, true).unwrap();
        assert!(archive.chat(chat).unwrap().is_some());
        assert_eq!(
            archive
                .messages(chat, None, 50)
                .unwrap()
                .iter()
                .map(|m| m.timestamp)
                .collect::<Vec<_>>(),
            [300]
        );
        archive.remove_chat_through(chat, 100, false).unwrap();
        assert_eq!(archive.removal_point(chat).unwrap(), Some(200));
    }
    let archive = Archive::open_with_key(&path, &key).unwrap();
    assert_eq!(archive.removal_point(chat).unwrap(), Some(200));
    assert!(archive.message(chat, "m300").unwrap().is_some());
    archive.remove_chat_through("42@lid", 150, true).unwrap();
    archive.put_lid("42", "15550000000").unwrap();
    assert_eq!(
        archive.removal_point("15550000000@s.whatsapp.net").unwrap(),
        Some(150)
    );
    archive.clear().unwrap();
    assert_eq!(archive.removal_point(chat).unwrap(), None);
}

#[test]
fn chat_removal_rolls_back_the_cutoff_and_rows_on_failure() {
    let archive = Archive::in_memory().unwrap();
    let chat = "1@s.whatsapp.net";
    archive.ensure_chat(chat, "Fixture").unwrap();
    archive
        .insert_message(&message(chat, "m1", 100, false), None)
        .unwrap();
    archive.connection.execute_batch("CREATE TRIGGER refuse_delete BEFORE DELETE ON messages BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;").unwrap();
    assert!(archive.remove_chat_through(chat, 100, true).is_err());
    assert!(archive.chat(chat).unwrap().is_some());
    assert!(archive.message(chat, "m1").unwrap().is_some());
    assert_eq!(archive.removal_point(chat).unwrap(), None);
}

/// Checks that chat removal includes downloaded interactive-card paths in its media cleanup list.
#[test]
fn removing_a_chat_reports_interactive_card_images() {
    let image = |name: &str| crate::model::Media {
        mime: "image/jpeg".into(),
        size: 1,
        width: None,
        height: None,
        album: None,
        path: Some(PathBuf::from(format!("/cache/whatsappbro/media/{name}.jpg"))),
        state: Default::default(),
    };
    let card = |image: crate::model::Media| crate::model::InteractiveCard {
        image: Some(image),
        ..Default::default()
    };
    let insert = |archive: &Archive, chat: &str| {
        archive.ensure_chat(chat, "Shop").unwrap();
        let mut single = message(chat, "card", 100, false);
        single.content = Content::Interactive {
            text: String::new(),
            card: Some(Box::new(card(image("card")))),
        };
        let mut carousel = message(chat, "carousel", 100, false);
        carousel.content = Content::Interactive {
            text: String::new(),
            card: Some(Box::new(crate::model::InteractiveCard {
                carousel: vec![card(image("first")), card(image("second"))],
                ..Default::default()
            })),
        };
        archive.insert_message(&single, None).unwrap();
        archive.insert_message(&carousel, None).unwrap();
    };
    let mut expected: Vec<_> = ["card", "first", "second"]
        .map(|name| image(name).path.unwrap())
        .into();
    expected.sort();
    let chat = "1@s.whatsapp.net";
    for removal in ["clear", "delete", "through"] {
        let archive = Archive::in_memory().expect("opens");
        insert(&archive, chat);
        let mut removed = match removal {
            "clear" => archive.clear_chat(chat),
            "delete" => archive.delete_chat(chat),
            _ => {
                // A newer message makes the removal keep the chat's tail.
                archive
                    .insert_message(&message(chat, "newer", 200, false), None)
                    .unwrap();
                archive.remove_chat_through(chat, 100, false)
            }
        }
        .expect("removes")
        .media;
        removed.sort();
        assert_eq!(removed, expected, "{removal}");
    }
}

#[test]
fn clearing_a_chat_keeps_it_but_empties_its_messages_and_unread_count() {
    let archive = Archive::in_memory().expect("opens");
    let media = PathBuf::from("/cache/whatsappbro/media/m2.jpg");
    let chat = furnished_chat(&archive, "1@s.whatsapp.net", &media);

    let removed = archive.clear_chat(&chat).expect("clear");

    assert!(removed.existed);
    assert_eq!(removed.media, vec![media]);
    let row = archive.chat(&chat).expect("chat").expect("still listed");
    assert_eq!(row.unread, 0);
    // The chat-list preview comes from the message join, so it empties too.
    assert!(row.last.is_none());
    for table in CHAT_TABLES {
        assert_eq!(
            rows(&archive, table, &chat),
            0,
            "{table} still holds the chat"
        );
    }
    assert!(
        archive
            .messages(&chat, None, 50)
            .expect("messages")
            .is_empty()
    );
}

#[test]
fn late_privacy_mapping_moves_history_into_the_phone_chat() {
    let archive = Archive::in_memory().unwrap();
    let lid = "9@lid";
    let phone = "1@s.whatsapp.net";
    archive.ensure_chat(lid, "Ada").unwrap();
    archive.ensure_chat(phone, "1").unwrap();
    archive
        .insert_message(&message(lid, "from-lid", 100, false), None)
        .unwrap();
    archive
        .insert_message(&message(phone, "from-phone", 200, false), None)
        .unwrap();
    let mut original = message(phone, "edited-on-lid", 150, false);
    original.mentions = vec![crate::model::MentionRef {
        user: "@phone".into(),
        id: phone.into(),
    }];
    archive.insert_message(&original, None).unwrap();
    let mut edited = message(lid, "edited-on-lid", 150, false);
    edited.content = Content::text("edited under privacy id");
    edited.edited = true;
    edited.mentions = vec![crate::model::MentionRef {
        user: "@lid".into(),
        id: lid.into(),
    }];
    archive.insert_message(&edited, None).unwrap();
    let label = archive
        .create_label("Follow up", "#123456", 1)
        .unwrap()
        .unwrap();
    archive
        .set_chat_labels(lid, std::slice::from_ref(&label.id))
        .unwrap();
    archive.set_draft(lid, "unsent", 100).unwrap();

    assert!(archive.put_lid("9", "1").unwrap());

    let messages = archive.messages(phone, None, 50).unwrap();
    assert_eq!(messages.len(), 3);
    assert!(messages.iter().any(|row| row.id == "from-lid"));
    assert!(messages.iter().any(|row| row.id == "from-phone"));
    let edited = archive.message(phone, "edited-on-lid").unwrap().unwrap();
    assert_eq!(edited.content, Content::text("edited under privacy id"));
    assert_eq!(
        edited.mentions,
        vec![crate::model::MentionRef {
            user: "@lid".into(),
            id: lid.into(),
        }]
    );
    assert!(archive.chat(lid).unwrap().is_none());
    assert!(archive.messages(lid, None, 50).unwrap().is_empty());
    assert_eq!(archive.chat_labels(phone).unwrap(), [label.id]);
    assert_eq!(archive.drafts().unwrap(), [(phone.into(), "unsent".into())]);
    assert_eq!(archive.read_through(phone).unwrap(), None);
    let ephemeral_timestamp: Option<i64> = archive
        .connection
        .query_row(
            "SELECT ephemeral_setting_timestamp FROM chats WHERE id = ?1",
            params![phone],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(ephemeral_timestamp, None);
}
