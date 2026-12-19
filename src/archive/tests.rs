use super::*;

/// Makes filing the message `id` fail, as a full disk would.
pub(crate) fn reject_message(archive: &super::Archive, id: &str) {
    archive
        .connection
        .execute_batch(&format!(
            "CREATE TRIGGER reject_message BEFORE INSERT ON messages WHEN NEW.id = '{id}'
             BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;"
        ))
        .unwrap();
}

/// Every row of the tables history fills, in insertion order, to tell
/// two archives apart.
pub(crate) fn dump(archive: &super::Archive) -> Vec<String> {
    let mut rows = Vec::new();
    for table in [
        "chats",
        "messages",
        "contacts",
        "group_receipts",
        "lids",
        "message_removals",
        "pending_message_removals",
        "chat_removals",
        "meta",
    ] {
        let mut statement = archive
            .connection
            .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
            .unwrap();
        let columns = statement.column_count();
        let table_rows = statement
            .query_map([], |row| {
                let values: Vec<rusqlite::types::Value> = (0..columns)
                    .map(|column| row.get(column))
                    .collect::<rusqlite::Result<_>>()?;
                Ok(format!("{table}: {values:?}"))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        rows.extend(table_rows);
    }
    rows
}

pub(crate) fn reject_archive_updates(archive: &super::Archive) {
    archive.connection.execute_batch(
        "CREATE TRIGGER reject_archive_update BEFORE UPDATE OF archived ON chats BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;"
    ).unwrap();
}

pub(crate) fn set_derived_update_failure(archive: &super::Archive, fail: bool) {
    archive.connection.execute_batch(if fail {
        "CREATE TRIGGER reject_derived_update BEFORE UPDATE OF content ON messages BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;"
    } else {
        "DROP TRIGGER reject_derived_update"
    }).unwrap();
}

pub(crate) fn set_message_deletion_failure(archive: &super::Archive, fail: bool) {
    archive.connection.execute_batch(if fail {
        "CREATE TRIGGER reject_message_deletion BEFORE DELETE ON messages BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;"
    } else {
        "DROP TRIGGER reject_message_deletion"
    }).unwrap();
}
pub(super) use super::*;
pub(super) use crate::model::Content;

pub(crate) fn message(chat: &str, id: &str, timestamp: i64, from_me: bool) -> Message {
    Message {
        id: id.into(),
        chat: chat.into(),
        sender: if from_me { "me@s.whatsapp.net" } else { chat }.into(),
        sender_name: None,
        from_me,
        timestamp,
        content: Content::text(format!("message {id}")),
        status: if from_me {
            Delivery::Pending
        } else {
            Delivery::None
        },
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

/// A disappearing-timer notice as the worker files it, under the prefix
/// the archive's queries filter on, so a change to either fails a test.
pub(crate) fn timer_notice(chat: &str, suffix: &str, timestamp: i64) -> Message {
    let mut notice = message(
        chat,
        &format!("{}{suffix}", crate::model::TIMER_NOTICE_PREFIX),
        timestamp,
        false,
    );
    notice.content = Content::DisappearingTimer { seconds: 86_400 };
    notice
}

pub(super) fn furnished_chat(archive: &Archive, chat: &str, media: &Path) -> String {
    archive.ensure_chat(chat, "Somebody").expect("chat");
    archive
        .insert_message(&message(chat, "m1", 100, false), None)
        .expect("insert");
    let mut image = message(chat, "m2", 200, false);
    image.content = Content::Image {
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
    archive.insert_message(&image, None).expect("insert");
    archive
        .set_media_path(chat, "m2", media)
        .expect("media path");
    // No photo: the trigger on messages cannot remove this clip.
    archive
        .put_motion_clip(chat, "absent", chat, b"clip")
        .expect("motion clip");
    archive.set_unread(chat, 3).expect("unread");
    archive
        .connection
        .execute_batch(&format!(
            "INSERT INTO polls (chat, id, creator, secret) VALUES ('{chat}', 'p1', '{chat}', x'00');
             INSERT INTO poll_history (chat, id) VALUES ('{chat}', 'p1');
             INSERT INTO poll_votes (chat, poll, voter, sender, update_id, at, from_me)
                 VALUES ('{chat}', 'p1', '{chat}', '{chat}', 'u1', 150, 0);
             INSERT INTO group_receipts (chat, id, recipient) VALUES ('{chat}', 'm1', '{chat}');
             INSERT INTO local_chat_labels (chat, label) VALUES ('{chat}', 'label-1');
             INSERT INTO drafts (chat, text, updated_at) VALUES ('{chat}', 'unsent', 150);"
        ))
        .expect("poll and receipt rows");
    for table in CHAT_TABLES {
        assert!(
            rows(archive, table, chat) > 0,
            "{table} needs a row to remove"
        );
    }
    chat.to_owned()
}

/// Every table keyed by chat besides `chats` itself.
pub(super) const CHAT_TABLES: [&str; 8] = [
    "messages",
    "motion_clips",
    "group_receipts",
    "polls",
    "poll_history",
    "poll_votes",
    "local_chat_labels",
    "drafts",
];

pub(super) fn rows(archive: &Archive, table: &str, chat: &str) -> i64 {
    archive
        .connection
        .query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE chat = ?1"),
            params![chat],
            |row| row.get(0),
        )
        .expect("count")
}
/// A privacy-id chat and its phone-number chat, each holding message
/// `m` from that person, with `edit` applied to each copy.
pub(super) fn both_copies(edit: impl Fn(&mut Message, &str)) -> Archive {
    let archive = Archive::in_memory().unwrap();
    for chat in ["1@s.whatsapp.net", "9@lid"] {
        archive.ensure_chat(chat, "Fixture").unwrap();
        let mut row = message(chat, "m", 100, false);
        edit(&mut row, chat);
        archive.insert_message(&row, None).unwrap();
    }
    archive
}

pub(super) fn reacted(sender: &str, emoji: &str) -> crate::model::Reaction {
    crate::model::Reaction {
        sender: sender.into(),
        from_me: false,
        emoji: emoji.into(),
    }
}

mod part_1;
mod part_2;
mod part_3;
