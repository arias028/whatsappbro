//! SQLite archive of chats, messages, contacts, and stickers.
//!
//! Each message keeps its raw protobuf because attachment download keys may be
//! needed long after history sync.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use crate::model::{
    Chat, ChatKind, Contact, Content, Delivery, GroupSettings, LastMessage, MediaItem, Message,
};

mod broadcast_lists;
pub use broadcast_lists::Adopted;
mod calls;
pub mod chat_export;
pub use calls::CALL_LOG_LIMIT;
mod drafts;
mod encryption;
pub use encryption::{archive_key_identity, copy_archive_key, forget_archive_key};
mod favorites;
pub use favorites::Favorite;
mod labels;
pub use labels::{DEFAULT_COLOR, LABEL_LIMIT, NAME_LIMIT};
mod pins;
pub use pins::{Pinned, Pinner};
mod polls;
mod receipts;
mod reconcile;
#[cfg(test)]
mod reconcile_tests;
mod stars;
mod stickers;
pub use polls::PollVote;
pub use stars::Starred;
pub use stickers::FavoriteSticker;

/// Outcome of deleting or clearing a chat.
#[derive(Clone, Debug, Default)]
pub struct Removed {
    /// Whether a chat row was present before the change.
    pub existed: bool,
    /// Attachment paths the removed messages pointed at.
    pub media: Vec<PathBuf>,
}

/// Recent phone sticker metadata, last-used time, and optional local file.
#[derive(Clone, Debug)]
pub struct PhoneSticker {
    pub hash: String,
    pub raw: Vec<u8>,
    pub last_used: i64,
    pub path: Option<std::path::PathBuf>,
}

/// Downloaded chat sticker with its last-seen time and source message.
#[derive(Clone, Debug)]
pub struct ArchivedSticker {
    pub last_used: i64,
    pub path: std::path::PathBuf,
    pub raw: Option<Vec<u8>>,
}

pub struct Archive {
    connection: Connection,
}

pub type Result<T> = std::result::Result<T, rusqlite::Error>;

/// Writes that commit together, or not at all.
///
/// Batches nest. The outermost one is the transaction; inside another it is
/// a savepoint, so a step that fails rolls back alone and the writes around
/// it still commit, as when each step committed on its own. Dropped without
/// `commit`, it rolls back its own writes.
pub(crate) struct Batch<'a> {
    connection: &'a Connection,
    open: bool,
}

impl<'a> Batch<'a> {
    pub(crate) fn begin(connection: &'a Connection) -> Result<Self> {
        connection.execute_batch("SAVEPOINT batch")?;
        Ok(Self {
            connection,
            open: true,
        })
    }

    /// A failed commit rolls back, as rusqlite's own transaction does.
    pub(crate) fn commit(mut self) -> Result<()> {
        self.connection.execute_batch("RELEASE batch")?;
        self.open = false;
        Ok(())
    }
}

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self
                .connection
                .execute_batch("ROLLBACK TO batch; RELEASE batch");
        }
    }
}

impl std::ops::Deref for Batch<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.connection
    }
}

/// Marks an archived photo whose clip is known as a motion photo. Only the
/// photo's own sender can give it a clip.
pub(super) const MARK_MOTION: &str = "UPDATE messages SET content = json_set(content, '$.motion', json('{}'))
    WHERE chat = ?1 AND id = ?2 AND json_valid(content)
      AND json_extract(content, '$.kind') = 'image'
      AND json_extract(content, '$.motion') IS NULL
      AND EXISTS (SELECT 1 FROM motion_clips c
                  WHERE c.chat = ?1 AND c.parent = ?2 AND c.sender = messages.sender)";

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS chats (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    last_activity INTEGER NOT NULL DEFAULT 0,
    unread INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    pinned INTEGER NOT NULL DEFAULT 0,
    muted_until INTEGER,
    locked INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS messages (
    chat TEXT NOT NULL,
    id TEXT NOT NULL,
    sender TEXT NOT NULL,
    sender_name TEXT,
    from_me INTEGER NOT NULL,
    timestamp INTEGER NOT NULL,
    content TEXT NOT NULL,
    status INTEGER NOT NULL DEFAULT 0,
    quoted TEXT,
    reactions TEXT NOT NULL DEFAULT '[]',
    edited INTEGER NOT NULL DEFAULT 0,
    raw BLOB,
    PRIMARY KEY (chat, id)
);
CREATE INDEX IF NOT EXISTS messages_by_time ON messages (chat, timestamp);
CREATE TABLE IF NOT EXISTS motion_clips (
    chat TEXT NOT NULL,
    parent TEXT NOT NULL,
    sender TEXT NOT NULL,
    raw BLOB NOT NULL,
    PRIMARY KEY (chat, parent, sender)
);
CREATE TRIGGER IF NOT EXISTS delete_motion_clips AFTER DELETE ON messages BEGIN
    DELETE FROM motion_clips WHERE chat = OLD.chat AND parent = OLD.id;
END;
CREATE INDEX IF NOT EXISTS messages_stickers ON messages (from_me, timestamp)
    WHERE json_extract(content, '$.kind') = 'sticker';
CREATE INDEX IF NOT EXISTS messages_calls ON messages (timestamp)
    WHERE json_extract(content, '$.kind') = 'call';
CREATE TABLE IF NOT EXISTS contacts (
    id TEXT PRIMARY KEY,
    full_name TEXT,
    push_name TEXT
);
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_removals (
    chat TEXT PRIMARY KEY,
    through INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS message_removals (
    account TEXT NOT NULL DEFAULT '',
    chat TEXT NOT NULL,
    id TEXT NOT NULL,
    PRIMARY KEY (chat, id)
);
CREATE TABLE IF NOT EXISTS pending_message_removals (
    account TEXT NOT NULL,
    chat TEXT NOT NULL,
    id TEXT NOT NULL,
    confirmed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (chat, id)
);
CREATE TABLE IF NOT EXISTS lids (
    lid TEXT PRIMARY KEY,
    pn TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS stickers (
    hash TEXT PRIMARY KEY,
    raw BLOB NOT NULL,
    last_used INTEGER NOT NULL DEFAULT 0,
    weight REAL NOT NULL DEFAULT 0,
    path TEXT
);
CREATE TABLE IF NOT EXISTS group_receipts (
    chat TEXT NOT NULL,
    id TEXT NOT NULL,
    recipient TEXT NOT NULL,
    expected INTEGER NOT NULL DEFAULT 0,
    status INTEGER NOT NULL DEFAULT 0,
    delivered_at INTEGER,
    read_at INTEGER,
    played_at INTEGER,
    PRIMARY KEY (chat, id, recipient)
);
CREATE TABLE IF NOT EXISTS statuses (
    id TEXT PRIMARY KEY,
    author TEXT NOT NULL,
    author_name TEXT,
    from_me INTEGER NOT NULL,
    timestamp INTEGER NOT NULL,
    content TEXT NOT NULL,
    background_argb INTEGER,
    font INTEGER,
    thumbnail BLOB,
    viewed INTEGER NOT NULL DEFAULT 0,
    raw BLOB
);
CREATE INDEX IF NOT EXISTS statuses_author_ts ON statuses(author, timestamp);
CREATE TRIGGER IF NOT EXISTS delete_group_receipts AFTER DELETE ON messages BEGIN
    DELETE FROM group_receipts WHERE chat = OLD.chat AND id = OLD.id;
END;
-- One person can be both a privacy id and a phone number; merging the two
-- looks receipts up by recipient, and the primary key cannot serve that.
CREATE INDEX IF NOT EXISTS group_receipts_by_recipient ON group_receipts (recipient);
";

pub(super) const CHAT_COLUMNS: &str =
    "c.id, c.name, c.kind, c.last_activity, c.unread, c.archived, c.pinned, c.muted_until,
                    m.from_me, m.sender_name, m.content, m.status, m.sender, c.participants, c.read_only,
                    c.pinned_at, c.ephemeral_expiration, c.locked, c.group_subject_known,
                    c.notification_sound, c.marked_unread,
                    (SELECT f.position FROM favorites f WHERE f.chat = c.id), c.left,
                    c.info_locked, c.group_admin, c.group_description, c.voice_speed,
                    c.group_settings";

/// Adds columns introduced after the initial schema when missing.
pub(super) const MIGRATIONS: &[(&str, &str, &str)] = &[
    ("message_removals", "account", "TEXT NOT NULL DEFAULT ''"),
    (
        "pending_message_removals",
        "confirmed",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "pending_message_removals",
        "account",
        "TEXT NOT NULL DEFAULT ''",
    ),
    ("messages", "history_order", "INTEGER"),
    ("messages", "thumbnail", "BLOB"),
    ("messages", "mentions", "TEXT NOT NULL DEFAULT '[]'"),
    ("chats", "participants", "TEXT NOT NULL DEFAULT '[]'"),
    ("chats", "read_only", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "forwarded", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "delivered_at", "INTEGER"),
    ("messages", "read_at", "INTEGER"),
    ("chats", "read_through", "INTEGER"),
    ("chats", "pending_read", "INTEGER"),
    ("chats", "ephemeral_expiration", "INTEGER"),
    ("chats", "ephemeral_setting_timestamp", "INTEGER"),
    ("chats", "pinned_at", "INTEGER NOT NULL DEFAULT 0"),
    ("chats", "pin_updated_at", "INTEGER"),
    ("chats", "mute_updated_at", "INTEGER"),
    ("chats", "locked", "INTEGER NOT NULL DEFAULT 0"),
    ("chats", "lock_updated_at", "INTEGER"),
    ("chats", "archive_updated_at", "INTEGER"),
    ("chats", "notification_sound", "TEXT"),
    ("chats", "left", "INTEGER NOT NULL DEFAULT 0"),
    ("chats", "group_subject_known", "INTEGER NOT NULL DEFAULT 0"),
    ("chats", "marked_unread", "INTEGER NOT NULL DEFAULT 0"),
    ("chats", "pending_unread", "INTEGER"),
    // NULL until the group's metadata says whether only admins edit its info.
    ("chats", "info_locked", "INTEGER"),
    ("chats", "group_admin", "INTEGER NOT NULL DEFAULT 0"),
    ("chats", "group_description", "TEXT"),
    // Set once the phone says it holds nothing older than what it sent.
    ("chats", "history_start", "INTEGER NOT NULL DEFAULT 0"),
    // NULL plays voice messages at the speed in Settings.
    ("chats", "voice_speed", "REAL"),
    // A group's permissions and admins as JSON; NULL until its metadata says.
    ("chats", "group_settings", "TEXT"),
    ("contacts", "first_name", "TEXT"),
    // The broadcast list a received message came through, for its receipts.
    ("messages", "broadcast_list", "TEXT"),
];

/// One copy of a message that a merge meets twice, as stored.
pub(super) struct MessageCopy {
    chat: String,
    json: String,
    /// What this build reads `json` as; `None` for content a newer build
    /// wrote that it cannot read.
    content: Option<Content>,
    edited: bool,
    reactions: Vec<crate::model::Reaction>,
}

impl MessageCopy {
    pub(super) fn new(chat: &str, json: String, edited: bool, reactions: &str) -> Self {
        Self {
            chat: chat.to_owned(),
            content: serde_json::from_str(&json).ok(),
            json,
            edited,
            reactions: serde_json::from_str(reactions).unwrap_or_default(),
        }
    }
}

/// How a merge settles the reactions of a message it meets twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reactions {
    /// As the upsert left them: the kept row's, or the other copy's when
    /// the kept row has none. A privacy-id merge keeps this rule.
    Kept,
    /// Both copies', one per person.
    Both,
}

/// Whether a merge may replace this content with another copy's: an
/// unsupported or unreadable placeholder, or a phone-only one other than
/// view-once, which is the message's final state on a linked device.
pub(super) fn replaceable(content: &Content) -> bool {
    matches!(
        content,
        Content::Unsupported { .. }
            | Content::PhoneOnly {
                view_once: false,
                ..
            }
    )
}

pub(super) const CHAT_JOIN: &str = "FROM chats c
             LEFT JOIN messages m ON m.chat = c.id AND m.rowid = (
                 SELECT rowid FROM messages WHERE chat = c.id ORDER BY timestamp DESC, COALESCE(history_order, 9223372036854775807) DESC, rowid DESC LIMIT 1
             )";

pub(super) fn chat_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Chat> {
    let content: Option<String> = row.get(10)?;
    let last = match content {
        Some(content) => {
            let content: Content = serde_json::from_str(&content).unwrap_or(Content::Unsupported {
                what: "unreadable".into(),
            });
            Some(LastMessage {
                labelled: content.labelled(),
                from_me: row.get(8)?,
                sender: row.get::<_, Option<String>>(12)?.unwrap_or_default(),
                sender_name: row.get(9)?,
                summary: content.summary(),
                full: content.full_summary(),
                status: status_from_rank(row.get(11)?),
            })
        }
        None => None,
    };
    let kind: String = row.get(2)?;
    let participants: String = row.get(13)?;
    Ok(Chat {
        id: row.get(0)?,
        name: row.get(1)?,
        group_subject_known: row.get(18)?,
        kind: kind_from_name(&kind),
        last_activity: row.get(3)?,
        unread: row.get(4)?,
        marked_unread: row.get(20)?,
        archived: row.get(5)?,
        pinned: row.get(6)?,
        pinned_at: row.get(15)?,
        muted_until: row.get(7)?,
        locked: row.get(17)?,
        last,
        participants: serde_json::from_str(&participants).unwrap_or_default(),
        read_only: row.get(14)?,
        labels: Vec::new(),
        ephemeral_expiration: row.get::<_, Option<u32>>(16)?,
        unread_mention: None,
        notification_sound: row
            .get::<_, Option<String>>(19)?
            .and_then(|sound| serde_json::from_str(&sound).ok()),
        favorite: row.get::<_, Option<i64>>(21)?.is_some(),
        favorite_position: row
            .get::<_, Option<i64>>(21)?
            .map_or(0, |position| u32::try_from(position).unwrap_or(u32::MAX)),
        left: row.get(22)?,
        info_locked: row.get(23)?,
        admin: row.get(24)?,
        group_description: row.get(25)?,
        voice_speed: row.get(26)?,
        group_settings: row
            .get::<_, Option<String>>(27)?
            .and_then(|settings| serde_json::from_str(&settings).ok()),
    })
}

/// The columns [`searched_message`] reads, in its order.
pub(super) const SEARCH_COLUMNS: &str = "chat, id, sender, sender_name, from_me, timestamp, content, status, quoted, reactions, edited, thumbnail, mentions, forwarded, delivered_at, read_at, history_order";

/// The same columns without the preview blob, for rows whose preview is
/// never drawn.
pub(super) const BARE_COLUMNS: &str = "chat, id, sender, sender_name, from_me, timestamp, content, status, quoted, reactions, edited, NULL AS thumbnail, mentions, forwarded, delivered_at, read_at, history_order";

/// The lowercased text a search matches: text, captions, file names, poll
/// questions, contact names and places, one per line.
/// `Content::text_matching` previews from the same fields.
pub(super) const SEARCHED_TEXT: &str = "lower(
    coalesce(json_extract(content, '$.text'), '') || char(10) ||
    coalesce(json_extract(content, '$.caption'), '') || char(10) ||
    coalesce(json_extract(content, '$.file_name'), '') || char(10) ||
    coalesce(json_extract(content, '$.question'), '') || char(10) ||
    coalesce(json_extract(content, '$.display_name'), '') || char(10) ||
    coalesce(json_extract(content, '$.name'), '')
)";

/// A `LIKE` pattern that finds `needle` anywhere, with its wildcards taken
/// as text, or `None` for a blank needle.
pub(super) fn search_pattern(needle: &str) -> Option<String> {
    let needle = needle.trim();
    (!needle.is_empty()).then(|| {
        format!(
            "%{}%",
            needle
                .to_lowercase()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        )
    })
}

/// A message from a row of [`SEARCH_COLUMNS`].
pub(super) fn searched_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<Message> {
    let content: String = row.get(6)?;
    let quoted: Option<String> = row.get(8)?;
    let reactions: String = row.get(9)?;
    let mentions: String = row.get(12)?;
    Ok(Message {
        chat: row.get(0)?,
        id: row.get(1)?,
        sender: row.get(2)?,
        sender_name: row.get(3)?,
        from_me: row.get(4)?,
        timestamp: row.get(5)?,
        content: serde_json::from_str(&content).unwrap_or(Content::Unsupported {
            what: "unreadable".into(),
        }),
        status: status_from_rank(row.get(7)?),
        delivered_at: row.get(14)?,
        read_at: row.get(15)?,
        quoted: quoted.and_then(|quoted| serde_json::from_str(&quoted).ok()),
        reactions: serde_json::from_str(&reactions).unwrap_or_default(),
        history_order: row.get(16)?,
        edited: row.get(10)?,
        mentions: serde_json::from_str(&mentions).unwrap_or_default(),
        forwarded: row.get(13)?,
        thumbnail: row.get(11)?,
    })
}

pub(super) fn status_rank(status: Delivery) -> i64 {
    match status {
        Delivery::None => 0,
        Delivery::Pending => 1,
        Delivery::Sent => 2,
        Delivery::Delivered => 3,
        Delivery::Read => 4,
        Delivery::Played => 5,
        Delivery::Failed => 6,
    }
}

/// Timestamp column for a remembered delivery stage.
pub(super) fn stamp_column(status: Delivery) -> Option<&'static str> {
    match status {
        Delivery::Delivered => Some("delivered_at"),
        Delivery::Read | Delivery::Played => Some("read_at"),
        _ => None,
    }
}

pub(super) fn status_from_rank(rank: i64) -> Delivery {
    match rank {
        1 => Delivery::Pending,
        2 => Delivery::Sent,
        3 => Delivery::Delivered,
        4 => Delivery::Read,
        5 => Delivery::Played,
        6 => Delivery::Failed,
        _ => Delivery::None,
    }
}

pub(super) fn kind_name(kind: ChatKind) -> &'static str {
    match kind {
        ChatKind::Direct => "direct",
        ChatKind::Group => "group",
        ChatKind::Broadcast => "broadcast",
    }
}

pub(super) fn kind_from_name(name: &str) -> ChatKind {
    match name {
        "group" => ChatKind::Group,
        "broadcast" => ChatKind::Broadcast,
        _ => ChatKind::Direct,
    }
}

/// The most album items one answer carries. The strip cannot show more, and
/// every item brings its thumbnail with it, so the album is a page of the chat
/// rather than every photo it ever held.
pub const GALLERY_PAGE: usize = 200;

/// `meta` keys for the phone's "Keep chats archived" and when it changed.
pub(super) const UNARCHIVE_CHATS: &str = "unarchive_chats";
pub(super) const UNARCHIVE_CHATS_AT: &str = "unarchive_chats_at";
/// `meta` keys for the phone's "Disable link previews" and when it changed.
pub(super) const LINK_PREVIEWS_DISABLED: &str = "link_previews_disabled";
pub(super) const LINK_PREVIEWS_DISABLED_AT: &str = "link_previews_disabled_at";

impl Archive {
    /// Unlocks the on-disk archive with its OS keyring key, migrating plaintext
    /// archives before their first encrypted use. Never falls back to plaintext.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let key = encryption::key_for(path)?;
        Self::open_with_key(path, &key)
    }

    pub(super) fn open_with_key(path: &Path, key: &[u8; 32]) -> anyhow::Result<Self> {
        Ok(Self::prepare(encryption::open(path, key)?)?)
    }

    /// An encrypted archive with a fixture key, for tests and benchmarks that
    /// must write what a real one writes.
    #[cfg(test)]
    pub(crate) fn open_encrypted_for_test(path: &Path, key: &[u8; 32]) -> anyhow::Result<Self> {
        Self::open_with_key(path, key)
    }

    /// Starts writes that commit together at `end_batch`, for a caller that
    /// cannot hold a `Batch` across its work. Each call must be paired with
    /// one `end_batch`. Batches opened meanwhile nest inside it.
    pub fn begin_batch(&self) -> Result<()> {
        self.connection.execute_batch("SAVEPOINT outer_batch")
    }

    /// Commits the writes since `begin_batch`. When the commit fails, they
    /// roll back, so no transaction is left open.
    pub fn end_batch(&self) -> Result<()> {
        if let Err(error) = self.connection.execute_batch("RELEASE outer_batch") {
            let _ = self
                .connection
                .execute_batch("ROLLBACK TO outer_batch; RELEASE outer_batch");
            return Err(error);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn in_batch_for_test(&self) -> bool {
        !self.connection.is_autocommit()
    }

    #[cfg(test)]
    pub(crate) fn count_messages_for_test(&self) -> Result<i64> {
        self.connection
            .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
    }

    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    pub(super) fn prepare(connection: Connection) -> Result<Self> {
        connection.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        connection.execute_batch(SCHEMA)?;
        connection.execute_batch(labels::SCHEMA)?;
        connection.execute_batch(polls::SCHEMA)?;
        connection.execute_batch(drafts::SCHEMA)?;
        connection.execute_batch(stickers::SCHEMA)?;
        connection.execute_batch(favorites::SCHEMA)?;
        connection.execute_batch(stars::SCHEMA)?;
        connection.execute_batch(pins::SCHEMA)?;
        for (table, column, definition) in MIGRATIONS {
            let exists = connection
                .prepare(&format!("PRAGMA table_info({table})"))?
                .query_map([], |row| row.get::<_, String>(1))?
                .any(|name| name.as_deref() == Ok(*column));
            if !exists {
                connection.execute_batch(&format!(
                    "ALTER TABLE {table} ADD COLUMN {column} {definition}"
                ))?;
            }
        }
        connection.execute_batch(broadcast_lists::INDEX)?;
        favorites::adopt_local_marks(&connection)?;
        Self::prune_receipts(&connection)?;
        Ok(Self { connection })
    }

    /// Creates a chat or replaces a phone-number title with a better name.
    pub fn upsert_chat(&self, chat: &Chat) -> Result<()> {
        self.connection.execute(
            "INSERT INTO chats (id, name, kind, last_activity, unread, archived, pinned, muted_until, pinned_at, group_subject_known)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                group_subject_known = excluded.group_subject_known,
                last_activity = MAX(last_activity, excluded.last_activity),
                archived = CASE WHEN archive_updated_at IS NULL THEN excluded.archived ELSE archived END,
                pinned = CASE WHEN pin_updated_at IS NULL THEN excluded.pinned ELSE pinned END,
                pinned_at = CASE WHEN pin_updated_at IS NULL THEN excluded.pinned_at ELSE pinned_at END,
                muted_until = CASE WHEN mute_updated_at IS NULL THEN excluded.muted_until ELSE muted_until END",
            params![
                chat.id,
                chat.name,
                kind_name(chat.kind),
                chat.last_activity,
                chat.unread,
                chat.archived,
                chat.pinned,
                chat.muted_until,
                chat.pinned_at,
                chat.group_subject_known,
            ],
        )?;
        Ok(())
    }

    /// Inserts a chat row only when missing.
    pub fn ensure_chat(&self, id: &str, name: &str) -> Result<()> {
        self.connection.execute(
            "INSERT OR IGNORE INTO chats (id, name, kind) VALUES (?1, ?2, ?3)",
            params![id, name, kind_name(ChatKind::from_id(id))],
        )?;
        Ok(())
    }

    /// Moves a chat's activity forward to `timestamp` (Unix seconds), never back.
    pub fn touch_activity(&self, id: &str, timestamp: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET last_activity = MAX(last_activity, ?2) WHERE id = ?1",
            params![id, timestamp],
        )?;
        Ok(())
    }

    /// Updates group subject, members, and posting permission.
    pub fn set_group_info(
        &self,
        id: &str,
        name: Option<&str>,
        participants: &[String],
        read_only: bool,
    ) -> Result<()> {
        // Incomplete metadata must not erase a subject learned from history.
        // Keep unresolved subjects eligible for another metadata request.
        let name = name.filter(|name| !name.trim().is_empty());
        self.connection.execute(
            "UPDATE chats SET name = COALESCE(?2, name), participants = ?3, read_only = ?4,
                group_subject_known = CASE WHEN ?2 IS NOT NULL THEN 1 ELSE group_subject_known END
             WHERE id = ?1",
            params![
                id,
                name,
                serde_json::to_string(participants).unwrap_or_else(|_| "[]".into()),
                read_only
            ],
        )?;
        Ok(())
    }

    /// Stores a fetched description, keeping an empty value distinct from
    /// metadata that has not been fetched. Preserve nonblank text verbatim.
    pub fn set_group_description(&self, id: &str, description: &str) -> Result<()> {
        let description = if description.trim().is_empty() {
            ""
        } else {
            description
        };
        self.connection.execute(
            "UPDATE chats SET group_description = ?2 WHERE id = ?1",
            params![id, description],
        )?;
        Ok(())
    }

    /// Records a group's permissions and admins, from its metadata or a
    /// change WhatsApp accepted.
    pub fn set_group_settings(&self, id: &str, settings: &GroupSettings) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET group_settings = ?2 WHERE id = ?1",
            params![
                id,
                serde_json::to_string(settings).unwrap_or_else(|_| "{}".into())
            ],
        )?;
        Ok(())
    }

    /// Records the group's members alone, as a member change WhatsApp
    /// accepted leaves them.
    pub fn set_participants(&self, id: &str, participants: &[String]) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET participants = ?2 WHERE id = ?1",
            params![
                id,
                serde_json::to_string(participants).unwrap_or_else(|_| "[]".into())
            ],
        )?;
        Ok(())
    }

    /// Records who may edit the group's name and photo, from its metadata:
    /// whether only admins may, and whether we are one.
    pub fn set_group_rights(&self, id: &str, info_locked: bool, admin: bool) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET info_locked = ?2, group_admin = ?3 WHERE id = ?1",
            params![id, info_locked, admin],
        )?;
        Ok(())
    }

    /// Records a lock or unlock of the group's info announced by WhatsApp,
    /// which leaves our own role as it was.
    pub fn set_info_locked(&self, id: &str, info_locked: bool) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET info_locked = ?2 WHERE id = ?1",
            params![id, info_locked],
        )?;
        Ok(())
    }

    /// Records that we left a group or channel, or that we are back in it.
    /// A durable mark of its own, because `read_only` also covers an
    /// announcement group we are still a member of, and a later metadata
    /// refresh rewrites it.
    pub fn set_left(&self, id: &str, left: bool) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET left = ?2 WHERE id = ?1",
            params![id, left],
        )?;
        Ok(())
    }

    /// Records that the phone holds nothing older for this chat, so asking
    /// it for earlier history again is pointless.
    pub fn set_history_start(&self, id: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET history_start = 1 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    /// Whether the phone said this chat's history starts at what we hold.
    pub fn history_start(&self, id: &str) -> Result<bool> {
        Ok(self
            .connection
            .query_row(
                "SELECT history_start FROM chats WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub fn rename_chat(&self, id: &str, name: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET name = ?2, group_subject_known = 1 WHERE id = ?1",
            params![id, name],
        )?;
        Ok(())
    }

    /// Apply archive state in timestamp order, like pin and mute, so history
    /// arriving later cannot undo an archive change received from the phone.
    pub fn set_archived_at(&self, id: &str, archived: bool, timestamp: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET archived = ?2, archive_updated_at = ?3 WHERE id = ?1
                AND (archive_updated_at IS NULL OR archive_updated_at <= ?3)",
            params![id, archived, timestamp],
        )?;
        Ok(())
    }

    /// Brings an archived chat back for a message sent at `timestamp`
    /// (milliseconds), as the phone does with "Keep chats archived" off. A
    /// message from before the chat was archived leaves it there.
    pub fn unarchive_for_message(&self, id: &str, timestamp: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET archived = 0, archive_updated_at = ?2 WHERE id = ?1
                AND archived AND (archive_updated_at IS NULL OR archive_updated_at < ?2)",
            params![id, timestamp],
        )?;
        Ok(())
    }

    /// A chat's own notification sound; `None` follows Settings.
    pub fn set_notification_sound(
        &self,
        id: &str,
        sound: Option<&crate::settings::NotificationSound>,
    ) -> Result<()> {
        let sound = sound.map(|sound| serde_json::to_string(sound).unwrap_or_default());
        self.connection.execute(
            "UPDATE chats SET notification_sound = ?2 WHERE id = ?1",
            params![id, sound],
        )?;
        Ok(())
    }

    /// A chat's own voice message speed; `None` follows Settings. Any other
    /// speed is stored as the nearest supported one.
    pub fn set_voice_speed(&self, id: &str, speed: Option<f32>) -> Result<()> {
        let speed = speed.map(crate::audio::supported_speed);
        self.connection.execute(
            "UPDATE chats SET voice_speed = ?2 WHERE id = ?1",
            params![id, speed],
        )?;
        Ok(())
    }

    pub fn set_pinned(&self, id: &str, pinned: bool) -> Result<()> {
        self.set_pinned_at(id, pinned, jiff::Timestamp::now().as_millisecond())
    }

    /// Apply app-state in timestamp order. A later history chunk has no state
    /// version and must not overwrite a pin/unpin already received from sync.
    pub fn set_pinned_at(&self, id: &str, pinned: bool, timestamp: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET pinned = ?2, pinned_at = CASE WHEN ?2 THEN ?3 ELSE 0 END,
                pin_updated_at = ?3 WHERE id = ?1
                AND (pin_updated_at IS NULL OR pin_updated_at <= ?3)",
            params![id, pinned, timestamp],
        )?;
        Ok(())
    }

    pub fn set_muted(&self, id: &str, until: Option<i64>) -> Result<()> {
        self.set_muted_at(id, until, jiff::Timestamp::now().as_millisecond())
    }
    /// Keep mute/unmute actions across history replay, including actions that
    /// precede the initial chat snapshot and older app-state replay.
    pub fn set_muted_at(&self, id: &str, until: Option<i64>, timestamp: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET muted_until = ?2, mute_updated_at = ?3 WHERE id = ?1
                AND (mute_updated_at IS NULL OR mute_updated_at <= ?3)",
            params![id, until, timestamp],
        )?;
        Ok(())
    }

    pub fn set_locked(&self, id: &str, locked: bool) -> Result<()> {
        self.set_locked_at(id, locked, jiff::Timestamp::now().as_millisecond())
    }

    /// Records history metadata only until app-state provides its version.
    pub fn set_locked_snapshot(&self, id: &str, locked: bool) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET locked = ?2 WHERE id = ?1 AND lock_updated_at IS NULL",
            params![id, locked],
        )?;
        Ok(())
    }

    /// Apply lock state in timestamp order, like pin and mute, so an old
    /// replay cannot undo a lock change just received from the phone.
    pub fn set_locked_at(&self, id: &str, locked: bool, timestamp: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET locked = ?2, lock_updated_at = ?3 WHERE id = ?1
                AND (lock_updated_at IS NULL OR lock_updated_at <= ?3)",
            params![id, locked, timestamp],
        )?;
        Ok(())
    }

    /// Applies disappearing-message metadata unless a newer setting is stored.
    pub fn set_ephemeral(&self, id: &str, expiration: u32, setting_timestamp: i64) -> Result<bool> {
        Ok(self.connection.execute(
            "UPDATE chats SET ephemeral_expiration = ?2, ephemeral_setting_timestamp = ?3
             WHERE id = ?1 AND (ephemeral_setting_timestamp IS NULL OR ephemeral_setting_timestamp <= ?3)",
            params![id, expiration, setting_timestamp],
        )? > 0)
    }

    /// Returns the chat timer, including zero for an explicitly disabled timer.
    pub fn ephemeral_expiration(&self, id: &str) -> Result<Option<u32>> {
        self.connection
            .query_row(
                "SELECT ephemeral_expiration FROM chats WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
    }

    pub fn mark_read(&self, id: &str) -> Result<()> {
        let through = self
            .latest_real_message_timestamp(id, i64::MAX)?
            .unwrap_or(0);
        self.connection.execute(
            "UPDATE chats SET unread = 0, marked_unread = 0, pending_unread = NULL,
             read_through = MAX(COALESCE(read_through, 0), ?2) WHERE id = ?1",
            params![id, through],
        )?;
        Ok(())
    }

    /// A zero-unread history snapshot reads real messages through its activity
    /// timestamp, but a protocol-only timer change is not a message position.
    pub fn mark_history_read_through(&self, id: &str, activity: i64) -> Result<()> {
        let through = self
            .latest_real_message_timestamp(id, activity)?
            .unwrap_or(0);
        self.mark_read_through(id, through)
    }

    pub(super) fn latest_real_message_timestamp(&self, id: &str, through: i64) -> Result<Option<i64>> {
        self.connection.query_row(
            "SELECT MAX(timestamp) FROM messages
                 WHERE chat = ?1 AND id NOT LIKE 'whatsappbro-timer-%' AND timestamp <= ?2",
            params![id, through],
            |row| row.get(0),
        )
    }

    /// A read on another device covers messages up to its position, not newer
    /// arrivals. Keep the position across restarts and history replays.
    pub fn mark_read_through(&self, id: &str, timestamp: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET read_through = MAX(COALESCE(read_through, 0), ?2),
             unread = MIN(unread, (SELECT COUNT(*) FROM messages
                 WHERE chat = ?1 AND from_me = 0 AND id NOT LIKE 'whatsappbro-timer-%'
                 AND timestamp > MAX(COALESCE(read_through, 0), ?2))) WHERE id = ?1",
            params![id, timestamp],
        )?;
        Ok(())
    }

    /// A message id disambiguates rapid messages with the same second-level
    /// timestamp. A receipt for the first must leave the later messages unread.
    pub fn mark_read_to(&self, chat: &str, message: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET
             read_through = MAX(COALESCE(read_through, 0),
                 (SELECT timestamp FROM messages WHERE chat = ?1 AND id = ?2)),
             unread = MIN(unread, (SELECT COUNT(*) FROM messages m
                 JOIN messages boundary ON boundary.chat = m.chat AND boundary.id = ?2
                 WHERE m.chat = ?1 AND m.from_me = 0 AND m.id NOT LIKE 'whatsappbro-timer-%'
                 AND (m.timestamp > boundary.timestamp
                      OR (m.timestamp = boundary.timestamp AND
                          (COALESCE(m.history_order, 9223372036854775807), m.rowid) >
                          (COALESCE(boundary.history_order, 9223372036854775807), boundary.rowid)))))
             WHERE id = ?1 AND EXISTS(SELECT 1 FROM messages WHERE chat = ?1 AND id = ?2)",
            params![chat, message],
        )?;
        Ok(())
    }

    pub fn read_through(&self, id: &str) -> Result<Option<i64>> {
        self.connection
            .query_row(
                "SELECT read_through FROM chats WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
    }

    pub fn queue_read_sync(&self, id: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET pending_read = read_through WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn pending_reads(&self) -> Result<Vec<(String, i64)>> {
        self.connection
            .prepare("SELECT id, pending_read FROM chats WHERE pending_read IS NOT NULL")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    }

    pub fn finish_read_sync(&self, id: &str, through: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET pending_read = NULL WHERE id = ?1 AND pending_read <= ?2",
            params![id, through],
        )?;
        Ok(())
    }

    /// Limit a phone snapshot to messages after any more recent read here.
    pub fn history_unread(&self, id: &str, unread: u32) -> Result<u32> {
        let Some(through) = self.read_through(id)? else {
            return Ok(unread);
        };
        let remaining: u32 = self.connection.query_row(
            "SELECT COUNT(*) FROM messages WHERE chat = ?1 AND from_me = 0
             AND id NOT LIKE 'whatsappbro-timer-%' AND timestamp > ?2",
            params![id, through],
            |row| row.get(0),
        )?;
        Ok(unread.min(remaining))
    }

    /// A count above zero replaces the empty unread mark. A zero count leaves
    /// it alone: the mark is its own sync action.
    pub fn set_unread(&self, id: &str, unread: u32) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET unread = ?2,
             marked_unread = CASE WHEN ?2 > 0 THEN 0 ELSE marked_unread END
             WHERE id = ?1",
            params![id, unread],
        )?;
        Ok(())
    }

    /// Marks a chat with nothing pending as unread, and queues the mark for
    /// the phone and the other linked devices. A chat that counts unread
    /// messages already reads as unread and is left alone. Returns whether the
    /// mark was set.
    pub fn mark_unread(&self, id: &str) -> Result<bool> {
        // The queue holds when the mark was made, so a completion for an
        // earlier mark cannot drop a newer one.
        let at = jiff::Timestamp::now().as_millisecond();
        Ok(self.connection.execute(
            "UPDATE chats SET marked_unread = 1,
             pending_unread = MAX(COALESCE(pending_unread, 0) + 1, ?2)
             WHERE id = ?1 AND unread = 0",
            params![id, at],
        )? > 0)
    }

    /// The phone's own unread mark, from a sync action or a history snapshot.
    /// It replaces a mark still waiting to reach the phone.
    pub fn set_marked_unread(&self, id: &str, marked: bool) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET marked_unread = ?2, pending_unread = NULL WHERE id = ?1",
            params![id, marked],
        )?;
        Ok(())
    }

    /// The unread mark in a history snapshot from the phone. A mark made here
    /// and not sent yet is newer, so it stays.
    pub fn history_marked_unread(&self, id: &str, marked: bool) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET marked_unread = ?2 WHERE id = ?1 AND pending_unread IS NULL",
            params![id, marked],
        )?;
        Ok(())
    }

    /// Chats whose unread mark has not reached the phone yet: the chat, when
    /// the mark was made, and the latest activity the mark covers.
    pub fn pending_unreads(&self) -> Result<Vec<(String, i64, i64)>> {
        self.connection
            .prepare(
                "SELECT id, pending_unread, last_activity FROM chats
                 WHERE pending_unread IS NOT NULL",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect()
    }

    /// The phone has the unread mark. A mark made again since then stays
    /// queued.
    pub fn finish_unread_sync(&self, id: &str, through: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET pending_unread = NULL WHERE id = ?1 AND pending_unread <= ?2",
            params![id, through],
        )?;
        Ok(())
    }

    /// Returns all chats with their latest message, newest first.
    pub fn chats(&self) -> Result<Vec<Chat>> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT {CHAT_COLUMNS} {CHAT_JOIN} ORDER BY c.last_activity DESC"
        ))?;
        let rows = statement.query_map([], chat_from_row)?;
        rows.collect()
    }

    pub fn chat(&self, id: &str) -> Result<Option<Chat>> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT {CHAT_COLUMNS} {CHAT_JOIN} WHERE c.id = ?1"
        ))?;
        statement.query_row(params![id], chat_from_row).optional()
    }

    pub fn bump_unread(&self, id: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE chats SET unread = unread + 1, marked_unread = 0 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    /// Returns recent incoming message ids and senders for read receipts.
    pub fn unread_incoming(&self, chat: &str, limit: u32) -> Result<Vec<(String, String)>> {
        let mut statement = self.connection.prepare(
            "SELECT id, sender FROM messages WHERE chat = ?1 AND from_me = 0
             AND id NOT LIKE 'whatsappbro-call-%' AND id NOT LIKE 'whatsappbro-timer-%'
             AND timestamp >= COALESCE((SELECT read_through FROM chats WHERE id = ?1), -1)
             ORDER BY timestamp DESC, COALESCE(history_order, 9223372036854775807) DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![chat, i64::from(limit)], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        rows.collect()
    }

    /// Records an attachment's local path.
    pub fn set_media_path(&self, chat: &str, id: &str, path: &Path) -> Result<Option<Message>> {
        self.put_media_path(chat, id, Some(path))
    }

    /// Clears an attachment path so it can be downloaded again.
    pub fn clear_media_path(&self, chat: &str, id: &str) -> Result<Option<Message>> {
        self.put_media_path(chat, id, None)
    }

    pub(super) fn put_media_path(&self, chat: &str, id: &str, path: Option<&Path>) -> Result<Option<Message>> {
        self.put_media_path_at(chat, id, None, path)
    }

    pub fn put_media_path_at(
        &self,
        chat: &str,
        id: &str,
        card: Option<usize>,
        path: Option<&Path>,
    ) -> Result<Option<Message>> {
        let Some(mut message) = self.message(chat, id)? else {
            return Ok(None);
        };
        let Some(media) = message.content.media_at_mut(card) else {
            return Ok(None);
        };
        media.path = path.map(Path::to_path_buf);
        if self.set_content(chat, id, &message.content, message.edited)? {
            Ok(Some(message))
        } else {
            Ok(None)
        }
    }

    /// Keeps the download keys of a motion photo's clip and marks its photo.
    /// Returns whether an archived photo changed.
    pub fn put_motion_clip(
        &self,
        chat: &str,
        parent: &str,
        sender: &str,
        raw: &[u8],
    ) -> Result<bool> {
        if self.message_removed(chat, parent)? {
            return Ok(false);
        }
        self.connection.execute(
            "INSERT OR REPLACE INTO motion_clips (chat, parent, sender, raw) VALUES (?1, ?2, ?3, ?4)",
            params![chat, parent, sender, raw],
        )?;
        Ok(self
            .connection
            .execute(MARK_MOTION, params![chat, parent])?
            > 0)
    }

    /// The raw video message of a motion photo's clip, from the photo's sender.
    pub fn motion_clip(&self, chat: &str, parent: &str) -> Result<Option<Vec<u8>>> {
        self.connection
            .query_row(
                "SELECT c.raw FROM motion_clips c
                 JOIN messages m ON m.chat = c.chat AND m.id = c.parent AND m.sender = c.sender
                 WHERE c.chat = ?1 AND c.parent = ?2",
                params![chat, parent],
                |row| row.get(0),
            )
            .optional()
    }

    /// Returns whether the photo's updated path was actually written.
    pub fn put_motion_path(&self, chat: &str, id: &str, path: Option<&Path>) -> Result<bool> {
        let Some(mut message) = self.message(chat, id)? else {
            return Ok(false);
        };
        if let Content::Image { motion, .. } = &mut message.content {
            motion.get_or_insert_default().path = path.map(Path::to_path_buf);
            return self.set_content(chat, id, &message.content, message.edited);
        }
        Ok(false)
    }

    /// Returns all recorded motion clip paths.
    pub fn motion_paths(&self) -> Result<Vec<(String, String, PathBuf)>> {
        let mut statement = self.connection.prepare(
            "SELECT chat, id, json_extract(content, '$.motion.path') AS path
             FROM messages WHERE path IS NOT NULL",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                PathBuf::from(row.get::<_, String>(2)?),
            ))
        })?;
        rows.collect()
    }

    /// Returns all recorded attachment paths.
    pub fn media_paths(&self) -> Result<Vec<(String, String, std::path::PathBuf)>> {
        let mut statement = self.connection.prepare(
            "SELECT chat, id, coalesce(json_extract(content, '$.media.path'),
                 json_extract(content, '$.card.image.path')) AS path
             FROM messages WHERE path IS NOT NULL",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                std::path::PathBuf::from(row.get::<_, String>(2)?),
            ))
        })?;
        rows.collect()
    }

    /// Includes each carousel attachment separately so moves and cache cleanup
    /// never reuse one card's image for another.
    pub fn carousel_media_paths(&self) -> Result<Vec<(String, String, usize, std::path::PathBuf)>> {
        let mut statement = self.connection.prepare(
            "SELECT m.chat, m.id, c.key, json_extract(c.value, '$.image.path') AS image_path
             FROM messages m, json_each(m.content, '$.card.carousel') c WHERE image_path IS NOT NULL",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get::<_, u32>(2)? as usize,
                std::path::PathBuf::from(row.get::<_, String>(3)?),
            ))
        })?;
        rows.collect()
    }

    /// Stores a privacy id mapping and reconciles history already filed under
    /// the privacy id with the canonical phone-number chat.
    pub fn put_lid(&self, lid: &str, pn: &str) -> Result<bool> {
        let transaction = Batch::begin(&self.connection)?;
        let lid_chat = format!("{lid}@lid");
        let phone_chat = format!("{pn}@s.whatsapp.net");
        Self::merge_group_recipient(&transaction, &lid_chat, &phone_chat)?;
        let favorite = Self::move_favorite(&transaction, &lid_chat, &phone_chat)?;
        self.connection.execute(
            "INSERT INTO lids (lid, pn) VALUES (?1, ?2) ON CONFLICT(lid) DO UPDATE SET pn = excluded.pn",
            params![lid, pn],
        )?;
        self.connection.execute(
            "INSERT INTO chat_removals (chat, through) SELECT ?2, through FROM chat_removals WHERE chat = ?1
             ON CONFLICT(chat) DO UPDATE SET through = MAX(through, excluded.through)",
            params![lid_chat, phone_chat])?;
        self.connection.execute(
            "INSERT INTO message_removals (account, chat, id)
             SELECT account, chat, id FROM pending_message_removals WHERE confirmed = 1 AND chat IN (?1, ?2)
             AND account = (SELECT value FROM meta WHERE key = 'me_pn')
             ON CONFLICT(chat, id) DO UPDATE SET account = excluded.account",
            params![lid_chat, phone_chat],
        )?;
        self.connection.execute(
            "INSERT INTO message_removals (account, chat, id)
             SELECT account, ?2, id FROM message_removals WHERE chat = ?1
             AND account = COALESCE((SELECT value FROM meta WHERE key = 'me_pn'), '')
             ON CONFLICT(chat, id) DO UPDATE SET account = excluded.account",
            params![lid_chat, phone_chat],
        )?;
        self.connection.execute(
            "INSERT INTO message_removals (account, chat, id)
             SELECT account, ?1, id FROM message_removals WHERE chat = ?2
             AND account = COALESCE((SELECT value FROM meta WHERE key = 'me_pn'), '')
             ON CONFLICT(chat, id) DO UPDATE SET account = excluded.account",
            params![lid_chat, phone_chat],
        )?;
        self.connection.execute(
            "INSERT INTO pending_message_removals (account, chat, id, confirmed)
             SELECT account, ?2, id, confirmed FROM pending_message_removals WHERE chat = ?1
             ON CONFLICT(chat, id) DO UPDATE SET
                confirmed = CASE WHEN pending_message_removals.account = excluded.account
                    THEN MAX(pending_message_removals.confirmed, excluded.confirmed) ELSE 0 END,
                account = excluded.account",
            params![lid_chat, phone_chat],
        )?;
        self.connection.execute(
            "DELETE FROM pending_message_removals WHERE chat = ?1",
            params![lid_chat],
        )?;
        let removed = self.connection.execute(
            "DELETE FROM messages WHERE chat IN (?1, ?2) AND id IN
             (SELECT id FROM message_removals WHERE chat = ?1
                AND account = COALESCE((SELECT value FROM meta WHERE key = 'me_pn'), ''))",
            params![phone_chat, lid_chat],
        )?;
        self.connection.execute(
            "DELETE FROM pending_message_removals WHERE chat IN (?1, ?2) AND id IN
             (SELECT id FROM message_removals WHERE chat = ?1
                AND account = COALESCE((SELECT value FROM meta WHERE key = 'me_pn'), ''))",
            params![phone_chat, lid_chat],
        )?;
        // Mapping can arrive after messages were synced under the LID. Keep
        // those messages and chat-scoped state reachable through the PN chat.
        let had_lid_chat: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM chats WHERE id = ?1)",
            params![lid_chat],
            |row| row.get(0),
        )?;
        transaction.execute(
            "INSERT OR IGNORE INTO chats (id, name, kind, last_activity, unread, archived, pinned, muted_until, pinned_at, group_subject_known)
             SELECT ?2, name, kind, last_activity, unread, archived, pinned, muted_until, pinned_at, group_subject_known
             FROM chats WHERE id = ?1",
            params![lid_chat, phone_chat],
        )?;
        let copies = self.duplicate_copies(&lid_chat, &phone_chat)?;
        transaction.execute(
            "INSERT INTO messages (chat, id, sender, sender_name, from_me, timestamp, content, status, quoted, reactions, edited, raw, thumbnail, mentions, forwarded, delivered_at, read_at, history_order, broadcast_list)
             SELECT ?2, id, sender, sender_name, from_me, timestamp, content, status, quoted, reactions, edited, raw, thumbnail, mentions, forwarded, delivered_at, read_at, history_order, broadcast_list
             FROM messages WHERE chat = ?1 AND timestamp > COALESCE(
                (SELECT through FROM chat_removals WHERE chat = ?2), -1)
             ON CONFLICT(chat, id) DO UPDATE SET
                content = CASE WHEN excluded.edited > messages.edited THEN excluded.content ELSE messages.content END,
                sender_name = COALESCE(messages.sender_name, excluded.sender_name),
                status = MAX(messages.status, excluded.status),
                quoted = COALESCE(messages.quoted, excluded.quoted),
                reactions = CASE WHEN messages.reactions = '[]' THEN excluded.reactions ELSE messages.reactions END,
                edited = MAX(messages.edited, excluded.edited),
                raw = COALESCE(messages.raw, excluded.raw),
                thumbnail = COALESCE(messages.thumbnail, excluded.thumbnail),
                mentions = CASE WHEN excluded.edited > messages.edited OR messages.mentions = '[]'
                    THEN excluded.mentions ELSE messages.mentions END,
                forwarded = MAX(messages.forwarded, excluded.forwarded),
                delivered_at = COALESCE(messages.delivered_at, excluded.delivered_at),
                read_at = COALESCE(messages.read_at, excluded.read_at),
                history_order = COALESCE(messages.history_order, excluded.history_order),
                broadcast_list = COALESCE(messages.broadcast_list, excluded.broadcast_list)",
            params![lid_chat, phone_chat],
        )?;
        Self::move_message_metadata(&transaction, &lid_chat, &phone_chat)?;
        self.settle_duplicates(&phone_chat, copies, Reactions::Kept)?;
        transaction.execute(
            "INSERT OR IGNORE INTO polls (chat, id, creator, secret) SELECT ?2, id, creator, secret FROM polls WHERE chat = ?1",
            params![lid_chat, phone_chat],
        )?;
        transaction.execute(
            "INSERT OR IGNORE INTO poll_history (chat, id) SELECT ?2, id FROM poll_history WHERE chat = ?1",
            params![lid_chat, phone_chat],
        )?;
        transaction.execute(
            "INSERT INTO poll_votes (chat, poll, voter, sender, update_id, at, from_me, choices, encrypted, attempted)
             SELECT ?2, poll, voter, sender, update_id, at, from_me, choices, encrypted, attempted FROM poll_votes WHERE chat = ?1
             ON CONFLICT(chat, poll, voter) DO UPDATE SET
                sender = excluded.sender, update_id = excluded.update_id, at = excluded.at,
                from_me = excluded.from_me, choices = excluded.choices,
                encrypted = excluded.encrypted, attempted = excluded.attempted
             WHERE (excluded.at, excluded.update_id) > (poll_votes.at, poll_votes.update_id)
                OR ((excluded.at, excluded.update_id) = (poll_votes.at, poll_votes.update_id)
                    AND poll_votes.choices IS NULL AND excluded.choices IS NOT NULL)",
            params![lid_chat, phone_chat],
        )?;
        transaction.execute(
            "INSERT OR IGNORE INTO local_chat_labels (chat, label) SELECT ?2, label FROM local_chat_labels WHERE chat = ?1",
            params![lid_chat, phone_chat],
        )?;
        transaction.execute(
            "INSERT INTO drafts (chat, text, updated_at) SELECT ?2, text, updated_at FROM drafts WHERE chat = ?1
             ON CONFLICT(chat) DO UPDATE SET text = excluded.text, updated_at = excluded.updated_at
             WHERE excluded.updated_at > drafts.updated_at",
            params![lid_chat, phone_chat],
        )?;
        let changed = self.connection.execute(
            "INSERT INTO chats (id, name, kind, pinned, pinned_at, pin_updated_at,
                muted_until, mute_updated_at, locked, lock_updated_at, archived, archive_updated_at)
             SELECT ?2, ?3, 'direct', pinned, pinned_at, pin_updated_at,
                muted_until, mute_updated_at, locked, lock_updated_at, archived, archive_updated_at
                FROM chats WHERE id = ?1
                AND (pin_updated_at IS NOT NULL OR mute_updated_at IS NOT NULL
                    OR lock_updated_at IS NOT NULL OR locked OR archive_updated_at IS NOT NULL)
             ON CONFLICT(id) DO UPDATE SET
                pinned = CASE WHEN excluded.pin_updated_at >= COALESCE(pin_updated_at, -1)
                    THEN excluded.pinned ELSE pinned END,
                pinned_at = CASE WHEN excluded.pin_updated_at >= COALESCE(pin_updated_at, -1)
                    THEN excluded.pinned_at ELSE pinned_at END,
                pin_updated_at = NULLIF(MAX(COALESCE(pin_updated_at, -1), COALESCE(excluded.pin_updated_at, -1)), -1),
                muted_until = CASE WHEN excluded.mute_updated_at >= COALESCE(mute_updated_at, -1)
                    THEN excluded.muted_until ELSE muted_until END,
                mute_updated_at = NULLIF(MAX(COALESCE(mute_updated_at, -1), COALESCE(excluded.mute_updated_at, -1)), -1),
                locked = CASE WHEN excluded.lock_updated_at >= COALESCE(lock_updated_at, -1)
                    THEN excluded.locked
                    WHEN lock_updated_at IS NULL AND excluded.lock_updated_at IS NULL
                    THEN MAX(locked, excluded.locked) ELSE locked END,
                lock_updated_at = NULLIF(MAX(COALESCE(lock_updated_at, -1), COALESCE(excluded.lock_updated_at, -1)), -1),
                archived = CASE WHEN excluded.archive_updated_at >= COALESCE(archive_updated_at, -1)
                    THEN excluded.archived ELSE archived END,
                archive_updated_at = NULLIF(MAX(COALESCE(archive_updated_at, -1), COALESCE(excluded.archive_updated_at, -1)), -1)",
            params![lid_chat, phone_chat, pn],
        )?;
        transaction.execute(
            "UPDATE chats SET
                name = CASE WHEN name = '' OR name = ?2 THEN (SELECT name FROM chats WHERE id = ?1) ELSE name END,
                last_activity = MAX(last_activity, (SELECT last_activity FROM chats WHERE id = ?1)),
                unread = MAX(unread, (SELECT unread FROM chats WHERE id = ?1)),
                read_through = CASE WHEN read_through IS NULL THEN (SELECT read_through FROM chats WHERE id = ?1)
                    WHEN (SELECT read_through FROM chats WHERE id = ?1) IS NULL THEN read_through
                    ELSE MAX(read_through, (SELECT read_through FROM chats WHERE id = ?1)) END,
                pending_read = CASE WHEN pending_read IS NULL THEN (SELECT pending_read FROM chats WHERE id = ?1)
                    WHEN (SELECT pending_read FROM chats WHERE id = ?1) IS NULL THEN pending_read
                    ELSE MAX(pending_read, (SELECT pending_read FROM chats WHERE id = ?1)) END,
                marked_unread = MAX(marked_unread, COALESCE((SELECT marked_unread FROM chats WHERE id = ?1), 0)),
                pending_unread = CASE WHEN pending_unread IS NULL THEN (SELECT pending_unread FROM chats WHERE id = ?1)
                    WHEN (SELECT pending_unread FROM chats WHERE id = ?1) IS NULL THEN pending_unread
                    ELSE MAX(pending_unread, (SELECT pending_unread FROM chats WHERE id = ?1)) END,
                ephemeral_expiration = CASE
                    WHEN (SELECT ephemeral_setting_timestamp FROM chats WHERE id = ?1) IS NOT NULL
                        AND (ephemeral_setting_timestamp IS NULL OR (SELECT ephemeral_setting_timestamp FROM chats WHERE id = ?1) >= ephemeral_setting_timestamp)
                    THEN (SELECT ephemeral_expiration FROM chats WHERE id = ?1)
                    ELSE ephemeral_expiration END,
                ephemeral_setting_timestamp = CASE WHEN ephemeral_setting_timestamp IS NULL THEN (SELECT ephemeral_setting_timestamp FROM chats WHERE id = ?1)
                    WHEN (SELECT ephemeral_setting_timestamp FROM chats WHERE id = ?1) IS NULL THEN ephemeral_setting_timestamp
                    ELSE MAX(ephemeral_setting_timestamp, (SELECT ephemeral_setting_timestamp FROM chats WHERE id = ?1)) END,
                notification_sound = COALESCE(notification_sound, (SELECT notification_sound FROM chats WHERE id = ?1)),
                voice_speed = COALESCE(voice_speed, (SELECT voice_speed FROM chats WHERE id = ?1)),
                history_start = MAX(history_start, COALESCE((SELECT history_start FROM chats WHERE id = ?1), 0))
             WHERE id = ?4 AND EXISTS(SELECT 1 FROM chats WHERE id = ?1)",
            params![lid_chat, pn, phone_chat, phone_chat],
        )?;
        self.purge_chat_rows(&lid_chat)?;
        transaction.execute("DELETE FROM chats WHERE id = ?1", params![lid_chat])?;
        transaction.commit()?;
        Ok(changed > 0 || favorite || removed > 0 || had_lid_chat)
    }

    /// Both copies of each message that merging `from` into `to` meets and
    /// on which they differ: the rows of `from` past `to`'s removal point
    /// that `to` holds as well. Raw messages are not read here: a merge
    /// fetches one only for the copy whose content it takes.
    pub(super) fn duplicate_copies(&self, from: &str, to: &str) -> Result<Vec<(String, [MessageCopy; 2])>> {
        let mut statement = self.connection.prepare(
            "SELECT f.id, f.content, f.edited, f.reactions, t.content, t.edited, t.reactions
             FROM messages f JOIN messages t ON t.chat = ?2 AND t.id = f.id
             WHERE f.chat = ?1 AND f.timestamp > COALESCE(
                (SELECT through FROM chat_removals WHERE chat = ?2), -1)
             AND (f.content <> t.content OR f.reactions <> t.reactions)
             ORDER BY f.id",
        )?;
        let rows = statement.query_map(params![from, to], |row| {
            Ok((
                row.get::<_, String>(0)?,
                [
                    MessageCopy::new(from, row.get(1)?, row.get(2)?, &row.get::<_, String>(3)?),
                    MessageCopy::new(to, row.get(4)?, row.get(5)?, &row.get::<_, String>(6)?),
                ],
            ))
        })?;
        rows.collect()
    }

    pub(super) fn stored_copy(&self, chat: &str, id: &str) -> Result<Option<MessageCopy>> {
        self.connection
            .query_row(
                "SELECT content, edited, reactions FROM messages WHERE chat = ?1 AND id = ?2",
                params![chat, id],
                |row| {
                    Ok(MessageCopy::new(
                        chat,
                        row.get(0)?,
                        row.get(1)?,
                        &row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()
    }

    /// Settles a merged message that `chat` met twice, after the merge's
    /// upsert kept one copy's content. `copies` are the copy merged in and
    /// the copy that was there, as they were before it.
    ///
    /// Content this build cannot read, which a newer build wrote, is kept as
    /// it is. Otherwise a deletion for everyone on either copy stands; real
    /// content beats a placeholder (unsupported or unreadable, or phone-only
    /// other than view-once, which is final), together with its raw
    /// message; and a file either copy downloaded stays. With
    /// [`Reactions::Both`] the reactions of both copies are kept, one per
    /// person; with [`Reactions::Kept`] they stay as the upsert left them.
    pub(super) fn settle_duplicates(
        &self,
        chat: &str,
        copies: Vec<(String, [MessageCopy; 2])>,
        reactions: Reactions,
    ) -> Result<()> {
        for (id, copies) in copies {
            let Some(row) = self.stored_copy(chat, &id)? else {
                continue;
            };
            let [_, there] = &copies;
            if there.content.is_none() {
                // What was there cannot be read here: it stays as it was.
                if row.json != there.json || row.edited != there.edited {
                    self.connection.execute(
                        "UPDATE messages SET content = ?3, edited = ?4 WHERE chat = ?1 AND id = ?2",
                        params![chat, id, there.json, there.edited],
                    )?;
                }
            } else if let Some(kept) = &row.content {
                self.settle_content(chat, &id, kept, row.edited, &copies)?;
            }
            if reactions == Reactions::Both {
                self.merge_reactions(chat, &id, &row.reactions, &copies)?;
            }
        }
        Ok(())
    }

    pub(super) fn settle_content(
        &self,
        chat: &str,
        id: &str,
        kept: &Content,
        kept_edited: bool,
        copies: &[MessageCopy; 2],
    ) -> Result<()> {
        if copies
            .iter()
            .any(|copy| matches!(copy.content, Some(Content::Revoked)))
        {
            if !matches!(kept, Content::Revoked) {
                self.set_content(chat, id, &Content::Revoked, false)?;
            }
            return Ok(());
        }
        let real = if replaceable(kept) {
            copies.iter().find(|copy| {
                copy.content
                    .as_ref()
                    .is_none_or(|content| !replaceable(content))
            })
        } else {
            None
        };
        if let Some(real) = real {
            self.connection.execute(
                "UPDATE messages SET raw = COALESCE(
                    (SELECT raw FROM messages WHERE chat = ?3 AND id = ?2), raw)
                 WHERE chat = ?1 AND id = ?2",
                params![chat, id, real.chat],
            )?;
        }
        let (mut content, edited) = match real {
            Some(real) => match &real.content {
                Some(content) => (content.clone(), real.edited),
                None => {
                    // Real content from a newer build goes in as it is stored.
                    self.connection.execute(
                        "UPDATE messages SET content = ?3, edited = ?4 WHERE chat = ?1 AND id = ?2",
                        params![chat, id, real.json, real.edited],
                    )?;
                    return Ok(());
                }
            },
            None => (kept.clone(), kept_edited),
        };
        for copy in copies {
            if let Some(other) = &copy.content {
                content.fill_local_paths(other);
            }
        }
        if content != *kept || edited != kept_edited {
            self.set_content(chat, id, &content, edited)?;
        }
        Ok(())
    }

    /// Adds the reactions of both copies to the kept row's, one per person:
    /// a reactor known by a privacy id counts as its phone number. Where
    /// both copies hold one from the same person, the kept row's stays.
    pub(super) fn merge_reactions(
        &self,
        chat: &str,
        id: &str,
        kept: &[crate::model::Reaction],
        copies: &[MessageCopy; 2],
    ) -> Result<()> {
        let mut merged = kept.to_vec();
        let mut people = kept
            .iter()
            .map(|reaction| self.reactor(&reaction.sender))
            .collect::<Result<Vec<_>>>()?;
        for reaction in copies.iter().flat_map(|copy| &copy.reactions) {
            let person = self.reactor(&reaction.sender)?;
            if !people.contains(&person) {
                merged.push(crate::model::Reaction {
                    sender: person.clone(),
                    ..reaction.clone()
                });
                people.push(person);
            }
        }
        if merged != kept {
            self.connection.execute(
                "UPDATE messages SET reactions = ?3 WHERE chat = ?1 AND id = ?2",
                params![chat, id, serde_json::to_string(&merged).unwrap_or_default()],
            )?;
        }
        Ok(())
    }

    /// A reactor's phone-number id, when they reacted under a privacy id
    /// whose number is known.
    pub(super) fn reactor(&self, sender: &str) -> Result<String> {
        let Some(lid) = sender.strip_suffix("@lid") else {
            return Ok(sender.to_owned());
        };
        let pn: Option<String> = self
            .connection
            .query_row("SELECT pn FROM lids WHERE lid = ?1", params![lid], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(pn.map_or_else(|| sender.to_owned(), |pn| format!("{pn}@s.whatsapp.net")))
    }

    pub fn lids(&self) -> Result<Vec<(String, String)>> {
        let mut statement = self.connection.prepare("SELECT lid, pn FROM lids")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect()
    }

}

mod messages;
#[cfg(test)]
pub(crate) mod tests;
