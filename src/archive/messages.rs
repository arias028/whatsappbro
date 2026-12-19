use super::*;

impl Archive {
    /// Upserts a message, preserves the furthest delivery state, and updates
    /// chat activity. `raw` contains attachment metadata.
    ///
    /// Both preservation rules run inside the UPSERT: the stored delivery state
    /// only moves forward, and a history row that arrives without reactions
    /// keeps the reactions already stored. Inserting a message is therefore one
    /// write instead of a read followed by a write.
    pub fn insert_message(&self, message: &Message, raw: Option<&[u8]>) -> Result<()> {
        if self.message_removed(&message.chat, &message.id)? {
            return Ok(());
        }
        self.connection.execute(
            "INSERT INTO messages (chat, id, sender, sender_name, from_me, timestamp, content, status, quoted, reactions, edited, raw, thumbnail, mentions, forwarded, delivered_at, read_at, history_order)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?19)
             ON CONFLICT(chat, id) DO UPDATE SET
                history_order = COALESCE(excluded.history_order, messages.history_order),
                sender_name = COALESCE(excluded.sender_name, sender_name),
                content = excluded.content,
                status = CASE
                    WHEN messages.status > excluded.status AND excluded.status <> ?18
                    THEN messages.status
                    ELSE excluded.status
                END,
                quoted = COALESCE(excluded.quoted, quoted),
                reactions = CASE
                    WHEN excluded.reactions = '[]' THEN messages.reactions
                    ELSE excluded.reactions
                END,
                edited = excluded.edited,
                raw = COALESCE(excluded.raw, raw),
                thumbnail = COALESCE(excluded.thumbnail, thumbnail),
                mentions = excluded.mentions,
                forwarded = excluded.forwarded,
                delivered_at = COALESCE(delivered_at, excluded.delivered_at),
                read_at = COALESCE(read_at, excluded.read_at)",
            params![
                message.chat,
                message.id,
                message.sender,
                message.sender_name,
                message.from_me,
                message.timestamp,
                serde_json::to_string(&message.content).unwrap_or_default(),
                status_rank(message.status),
                message
                    .quoted
                    .as_ref()
                    .map(|quoted| serde_json::to_string(quoted).unwrap_or_default()),
                serde_json::to_string(&message.reactions).unwrap_or_default(),
                message.edited,
                raw,
                message.thumbnail.as_deref(),
                serde_json::to_string(&message.mentions).unwrap_or_default(),
                message.forwarded,
                message.delivered_at,
                message.read_at,
                // An explicit failure still writes over a further state.
                status_rank(Delivery::Failed),
                message.history_order,
            ],
        )?;
        if matches!(message.content, Content::Image { motion: None, .. }) {
            self.connection
                .execute(MARK_MOTION, params![message.chat, message.id])?;
        }
        self.connection.execute(
            "UPDATE chats SET last_activity = MAX(last_activity, ?2) WHERE id = ?1",
            params![message.chat, message.timestamp],
        )?;
        Ok(())
    }

    /// Returns up to `limit` messages before an optional timestamp/id boundary,
    /// in ascending order.
    pub fn messages(
        &self,
        chat: &str,
        before: Option<(i64, &str)>,
        limit: usize,
    ) -> Result<Vec<Message>> {
        let mut statement = self.connection.prepare(
            "SELECT id, sender, sender_name, from_me, timestamp, content, status, quoted, reactions, edited, thumbnail, mentions, forwarded, delivered_at, read_at, history_order
             FROM messages
             WHERE chat = ?1 AND (timestamp < ?2 OR (timestamp = ?2 AND (COALESCE(history_order, 9223372036854775807), rowid) <
                 (SELECT COALESCE(history_order, 9223372036854775807), rowid
                  FROM messages WHERE chat = ?1 AND id = ?3)))
             ORDER BY timestamp DESC, COALESCE(history_order, 9223372036854775807) DESC, rowid DESC
             LIMIT ?4",
        )?;
        let (before_time, before_id) = before.unwrap_or((i64::MAX, ""));
        let rows =
            statement.query_map(params![chat, before_time, before_id, limit as i64], |row| {
                let content: String = row.get(5)?;
                let quoted: Option<String> = row.get(7)?;
                let reactions: String = row.get(8)?;
                let mentions: String = row.get(11)?;
                Ok(Message {
                    id: row.get(0)?,
                    chat: chat.to_owned(),
                    sender: row.get(1)?,
                    sender_name: row.get(2)?,
                    from_me: row.get(3)?,
                    timestamp: row.get(4)?,
                    content: serde_json::from_str(&content).unwrap_or(Content::Unsupported {
                        what: "unreadable".into(),
                    }),
                    status: status_from_rank(row.get(6)?),
                    delivered_at: row.get(13)?,
                    read_at: row.get(14)?,
                    quoted: quoted.and_then(|quoted| serde_json::from_str(&quoted).ok()),
                    reactions: serde_json::from_str(&reactions).unwrap_or_default(),
                    history_order: row.get(15)?,
                    edited: row.get(9)?,
                    mentions: serde_json::from_str(&mentions).unwrap_or_default(),
                    forwarded: row.get(12)?,
                    thumbnail: row.get(10)?,
                })
            })?;
        let mut messages: Vec<Message> = rows.collect::<Result<_>>()?;
        messages.reverse();
        Ok(messages)
    }

    /// Searches one chat, optionally inside a Unix-second range (`from`
    /// inclusive, `until` exclusive). Same fields as the global search.
    ///
    /// An empty needle matches everything in the range, so the day filter
    /// works on its own. Newest first, the order the pane lists them in.
    pub fn search_chat_messages(
        &self,
        chat: &str,
        needle: &str,
        from: Option<i64>,
        until: Option<i64>,
        limit: usize,
    ) -> Result<Vec<Message>> {
        // Concrete bounds rather than `?2 IS NULL OR ...`, so SQLite walks the
        // `(chat, timestamp)` index over just the range.
        let sql = format!(
            "SELECT {SEARCH_COLUMNS}
             FROM messages
             WHERE chat = ?1 AND timestamp >= ?2 AND timestamp < ?3
             AND json_valid(content)
             AND json_extract(content, '$.kind') != 'disappearing_timer'
             AND (?4 IS NULL OR {SEARCHED_TEXT} LIKE ?4 ESCAPE '\\')
             ORDER BY timestamp DESC, COALESCE(history_order, 9223372036854775807) DESC, rowid DESC
             LIMIT ?5"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(
            params![
                chat,
                from.unwrap_or(i64::MIN),
                until.unwrap_or(i64::MAX),
                search_pattern(needle),
                limit as i64
            ],
            searched_message,
        )?;
        rows.collect()
    }

    /// The rows the info panel files as media, documents and links: this
    /// chat's pictures and videos, its documents, and its text messages that
    /// hold a web link, each kind newest first and cut at `limit`.
    pub fn media_docs_links(&self, chat: &str, limit: usize) -> Result<Vec<Message>> {
        let mut rows = self.rows_of_kind(chat, "IN ('image', 'video')", limit)?;
        rows.extend(self.rows_of_kind(chat, "= 'document'", limit)?);
        // Only text rows with a preview or an address that names its scheme
        // or starts with `www.` are read: finding a bare domain the way the
        // bubble underlines it would parse every text row of a long chat on
        // the worker thread, so a bare domain without a preview is not
        // listed. The bubble's parser then keeps the rows that do hold an
        // address, and the reading stops at the newest `limit` of those, so
        // text such as "http://x" never takes the place of an older link.
        let sql = format!(
            "SELECT {BARE_COLUMNS}
             FROM messages
             WHERE chat = ?1 AND json_valid(content)
               AND json_extract(content, '$.kind') = 'text'
               AND (json_extract(content, '$.preview') IS NOT NULL
                    OR json_extract(content, '$.text') LIKE '%http://%'
                    OR json_extract(content, '$.text') LIKE '%https://%'
                    OR json_extract(content, '$.text') LIKE '%www.%')
             ORDER BY timestamp DESC, rowid DESC"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let mut links = 0;
        for row in statement.query_map(params![chat], searched_message)? {
            let row = row?;
            if !row.content.web_links().is_empty() {
                rows.push(row);
                links += 1;
                if links == limit {
                    break;
                }
            }
        }
        rows.sort_by_key(|row| std::cmp::Reverse(row.timestamp));
        Ok(rows)
    }

    /// One chat's newest messages whose content kind matches the SQL
    /// comparison `kinds`, such as `= 'document'`.
    fn rows_of_kind(&self, chat: &str, kinds: &str, limit: usize) -> Result<Vec<Message>> {
        let sql = format!(
            "SELECT {SEARCH_COLUMNS}
             FROM messages
             WHERE chat = ?1 AND json_valid(content)
               AND json_extract(content, '$.kind') {kinds}
             ORDER BY timestamp DESC, rowid DESC
             LIMIT ?2"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(params![chat, limit as i64], searched_message)?;
        rows.collect()
    }

    /// Searches visible message text, filenames, polls, contacts, and places.
    /// ASCII matching is case-insensitive; other text follows SQLite behavior.
    pub fn search_messages(&self, needle: &str, limit: usize) -> Result<Vec<Message>> {
        let sql = format!(
            "SELECT {SEARCH_COLUMNS}
             FROM messages
             WHERE json_valid(content) AND {SEARCHED_TEXT} LIKE ?1 ESCAPE '\\'
             ORDER BY timestamp DESC, COALESCE(history_order, 9223372036854775807) DESC, rowid DESC
             LIMIT ?2"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(
            params![search_pattern(needle), limit as i64],
            searched_message,
        )?;
        rows.collect()
    }

    /// Runs `sql` on the archive, for tests that need a row it cannot read.
    #[cfg(test)]
    pub(crate) fn execute_for_tests(&self, sql: &str) {
        self.connection.execute_batch(sql).unwrap();
    }

    /// Returns messages from `from` through `before`, ascending and limited.
    pub fn messages_range(
        &self,
        chat: &str,
        from: i64,
        before: (i64, &str),
        limit: usize,
    ) -> Result<Vec<Message>> {
        let mut statement = self.connection.prepare(
            "SELECT id, sender, sender_name, from_me, timestamp, content, status, quoted, reactions, edited, thumbnail, mentions, forwarded, delivered_at, read_at, history_order
             FROM messages
             WHERE chat = ?1 AND timestamp >= ?2 AND (timestamp < ?3 OR (timestamp = ?3 AND (COALESCE(history_order, 9223372036854775807), rowid) <
                 (SELECT COALESCE(history_order, 9223372036854775807), rowid
                  FROM messages WHERE chat = ?1 AND id = ?4)))
             ORDER BY timestamp ASC, COALESCE(history_order, 9223372036854775807) ASC, rowid ASC
             LIMIT ?5",
        )?;
        let rows = statement.query_map(
            params![chat, from, before.0, before.1, limit as i64],
            |row| {
                let content: String = row.get(5)?;
                let quoted: Option<String> = row.get(7)?;
                let reactions: String = row.get(8)?;
                let mentions: String = row.get(11)?;
                Ok(Message {
                    id: row.get(0)?,
                    chat: chat.to_owned(),
                    sender: row.get(1)?,
                    sender_name: row.get(2)?,
                    from_me: row.get(3)?,
                    timestamp: row.get(4)?,
                    content: serde_json::from_str(&content).unwrap_or(Content::Unsupported {
                        what: "unreadable".into(),
                    }),
                    status: status_from_rank(row.get(6)?),
                    delivered_at: row.get(13)?,
                    read_at: row.get(14)?,
                    quoted: quoted.and_then(|quoted| serde_json::from_str(&quoted).ok()),
                    reactions: serde_json::from_str(&reactions).unwrap_or_default(),
                    history_order: row.get(15)?,
                    edited: row.get(9)?,
                    mentions: serde_json::from_str(&mentions).unwrap_or_default(),
                    forwarded: row.get(12)?,
                    thumbnail: row.get(10)?,
                })
            },
        )?;
        rows.collect()
    }

    /// Returns downloaded stickers we sent (`from_me`) or received, newest
    /// first. Received stickers stay out of Recent, as in WhatsApp's own apps,
    /// and get their own shelf, which leaves out locked chats so a sticker
    /// cannot hint at who is behind the lock.
    pub fn recent_stickers(&self, limit: usize, from_me: bool) -> Result<Vec<ArchivedSticker>> {
        let mut statement = self.connection.prepare(
            "SELECT json_extract(content, '$.media.path') AS path, MAX(timestamp), raw
             FROM messages
             WHERE json_extract(content, '$.kind') = 'sticker' AND path IS NOT NULL
               AND from_me = ?2
               AND (from_me OR NOT EXISTS (
                   SELECT 1 FROM chats WHERE chats.id = messages.chat AND chats.locked))
             GROUP BY path
             ORDER BY 2 DESC
             LIMIT ?1",
        )?;
        let rows = statement.query_map(params![limit as i64, from_me], |row| {
            Ok(ArchivedSticker {
                last_used: row.get(1)?,
                path: std::path::PathBuf::from(row.get::<_, String>(0)?),
                raw: row.get(2)?,
            })
        })?;
        Ok(rows
            .flatten()
            .filter(|sticker| sticker.path.exists())
            .collect())
    }

    /// Returns undownloaded stickers we sent, newest first, for Recent.
    pub fn stickers_without_file(&self, limit: usize) -> Result<Vec<(String, String)>> {
        let mut statement = self.connection.prepare(
            "SELECT chat, id FROM messages
             WHERE json_extract(content, '$.kind') = 'sticker'
               AND json_extract(content, '$.media.path') IS NULL
               AND raw IS NOT NULL
               AND from_me = 1
             ORDER BY timestamp DESC
             LIMIT ?1",
        )?;
        let rows = statement.query_map(params![limit as i64], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect()
    }

    /// Upserts a recent phone sticker, preserving the latest use time.
    pub fn upsert_phone_sticker(
        &self,
        hash: &str,
        raw: &[u8],
        last_used: i64,
        weight: f32,
    ) -> Result<()> {
        self.connection.execute(
            "INSERT INTO stickers (hash, raw, last_used, weight) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(hash) DO UPDATE SET
                 raw = excluded.raw,
                 last_used = MAX(stickers.last_used, excluded.last_used),
                 weight = excluded.weight",
            params![hash, raw, last_used, weight as f64],
        )?;
        Ok(())
    }

    /// Returns recent phone stickers by latest use.
    pub fn phone_stickers(&self) -> Result<Vec<PhoneSticker>> {
        let mut statement = self.connection.prepare(
            "SELECT hash, raw, last_used, path FROM stickers
             ORDER BY last_used DESC, weight DESC
             LIMIT 120",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(PhoneSticker {
                hash: row.get(0)?,
                raw: row.get(1)?,
                last_used: row.get(2)?,
                path: row
                    .get::<_, Option<String>>(3)?
                    .map(std::path::PathBuf::from),
            })
        })?;
        rows.collect()
    }

    pub fn set_sticker_path(&self, hash: &str, path: &Path) -> Result<()> {
        self.connection.execute(
            "UPDATE stickers SET path = ?2 WHERE hash = ?1",
            params![hash, path.to_string_lossy()],
        )?;
        Ok(())
    }

    /// Returns raw messages for re-deriving fields in newer versions.
    pub fn rows_with_raw(&self) -> Result<Vec<(String, String, Vec<u8>)>> {
        let mut statement = self
            .connection
            .prepare("SELECT chat, id, raw FROM messages WHERE raw IS NOT NULL")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect()
    }

    /// Bot chat rows and unsupported placeholders with their raw protobuf,
    /// used to re-derive Meta AI / Muse AI rich responses even when earlier
    /// versions tagged streamed edits as edited.
    pub fn bot_reply_rows_with_raw(&self) -> Result<Vec<(String, String, Vec<u8>)>> {
        let mut statement = self.connection.prepare(
            "SELECT chat, id, raw FROM messages
             WHERE raw IS NOT NULL
               AND (chat LIKE '%@bot'
                 OR chat IN ('13135550002@s.whatsapp.net', '13135550202@s.whatsapp.net')
                 OR (json_valid(content) AND json_extract(content, '$.kind') = 'unsupported'))",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect()
    }

    /// Video messages with their raw protobuf.
    pub fn videos_with_raw(&self) -> Result<Vec<(String, String, Vec<u8>)>> {
        let mut statement = self.connection.prepare(
            "SELECT chat, id, raw FROM messages WHERE raw IS NOT NULL AND json_valid(content)
             AND json_extract(content, '$.kind') = 'video'",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect()
    }

    /// Photo, video, and audio messages with their raw protobuf.
    pub fn media_with_raw(&self) -> Result<Vec<(String, String, Vec<u8>)>> {
        let mut statement = self.connection.prepare(
            "SELECT chat, id, raw FROM messages WHERE raw IS NOT NULL AND json_valid(content)
             AND json_extract(content, '$.kind') IN ('image', 'video', 'audio')",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect()
    }

    /// Messages filed as unsupported without a named kind, with their raw protobuf.
    pub fn unsupported_with_raw(&self) -> Result<Vec<(String, String, Vec<u8>)>> {
        let mut statement = self.connection.prepare(
            "SELECT chat, id, raw FROM messages WHERE raw IS NOT NULL AND json_valid(content)
             AND json_extract(content, '$.kind') = 'unsupported'
             AND json_extract(content, '$.what') = 'message'",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect()
    }

    /// Interactive messages eligible for a derived presentation upgrade.
    /// Deleted and edited rows are left intact; callers preserve local media paths.
    pub fn interactive_placeholders(&self) -> Result<Vec<(String, String, Vec<u8>)>> {
        let mut statement = self.connection.prepare(
            "SELECT chat, id, raw FROM messages WHERE raw IS NOT NULL AND edited = 0 AND json_valid(content)
             AND ((json_extract(content, '$.kind') = 'unsupported'
                   AND json_extract(content, '$.what') = 'interactive message')
                  OR json_extract(content, '$.kind') = 'interactive')",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect()
    }

    /// Replaces protobuf-derived fields. Callers must retain local media paths.
    pub fn set_derived(
        &self,
        chat: &str,
        id: &str,
        content: &Content,
        mentions: &[crate::model::MentionRef],
        thumbnail: Option<&[u8]>,
        forwarded: bool,
    ) -> Result<()> {
        self.connection.execute(
            "UPDATE messages SET content = ?3, mentions = ?4, thumbnail = COALESCE(?5, thumbnail), forwarded = ?6
             WHERE chat = ?1 AND id = ?2",
            params![
                chat,
                id,
                serde_json::to_string(content).unwrap_or_default(),
                serde_json::to_string(mentions).unwrap_or_default(),
                thumbnail,
                forwarded
            ],
        )?;
        Ok(())
    }

    /// Atomically deletes a message and records a durable barrier against replay.
    pub fn delete_message(&self, chat: &str, id: &str) -> Result<bool> {
        self.delete_message_aliases(&[chat.to_owned()], id)
    }

    /// Commits removal, barriers, and pending cleanup for every known identity.
    pub fn delete_message_aliases(&self, chats: &[String], id: &str) -> Result<bool> {
        let transaction = Batch::begin(&self.connection)?;
        let mut deleted = 0;
        for chat in chats {
            transaction.execute(
                "INSERT INTO message_removals (account, chat, id)
                 VALUES (COALESCE((SELECT value FROM meta WHERE key = 'me_pn'), ''), ?1, ?2)
                 ON CONFLICT(chat, id) DO UPDATE SET account = excluded.account",
                params![chat, id],
            )?;
            deleted += transaction.execute(
                "DELETE FROM messages WHERE chat = ?1 AND id = ?2",
                params![chat, id],
            )?;
            transaction.execute(
                "DELETE FROM pending_message_removals WHERE chat = ?1 AND id = ?2",
                params![chat, id],
            )?;
            transaction.execute(
                "DELETE FROM stars WHERE chat = ?1 AND id = ?2",
                params![chat, id],
            )?;
            // A pin outlives its message in the table only until the message
            // goes. Left behind, it would hold one of the chat's three slots
            // while the line under the header had nothing to show for it.
            transaction.execute(
                "DELETE FROM message_pins WHERE chat = ?1 AND id = ?2",
                params![chat, id],
            )?;
        }
        transaction.commit()?;
        Ok(deleted > 0)
    }

    /// Records intent before sending so interruption cannot lose the deletion.
    pub fn queue_message_removal(&self, account: &str, chat: &str, id: &str) -> Result<()> {
        self.connection.execute(
            "INSERT INTO pending_message_removals (account, chat, id) VALUES (?1, ?2, ?3)
             ON CONFLICT(chat, id) DO UPDATE SET
                confirmed = CASE WHEN account = excluded.account THEN confirmed ELSE 0 END,
                account = excluded.account",
            params![account, chat, id],
        )?;
        Ok(())
    }

    /// Saves authoritative acceptance separately from fallible physical cleanup.
    pub fn confirm_message_removal(&self, account: &str, chats: &[String], id: &str) -> Result<()> {
        let transaction = Batch::begin(&self.connection)?;
        // The caller supplies the current protocol account, including before its
        // Connected event. Bind replay checks to that same persisted identity.
        transaction.execute(
            "INSERT INTO meta (key, value) VALUES ('me_pn', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [account],
        )?;
        for chat in chats {
            transaction.execute(
                "INSERT INTO pending_message_removals (account, chat, id, confirmed) VALUES (?1, ?2, ?3, 1)
                 ON CONFLICT(chat, id) DO UPDATE SET account = excluded.account, confirmed = 1",
                params![account, chat, id],
            )?;
        }
        transaction.commit()
    }

    /// Accepted account deletions that need only local cleanup, never another send.
    pub fn confirmed_message_removals(&self, account: &str) -> Result<Vec<(String, String)>> {
        let mut statement = self.connection.prepare(
            "SELECT chat, id FROM pending_message_removals WHERE account = ?1 AND confirmed = 1",
        )?;
        statement
            .query_map([account], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    }

    /// Removes a refused request, or an intent completed with a durable barrier.
    pub fn cancel_message_removal(&self, chat: &str, id: &str) -> Result<()> {
        self.connection.execute(
            "DELETE FROM pending_message_removals WHERE chat = ?1 AND id = ?2",
            params![chat, id],
        )?;
        Ok(())
    }

    /// Incomplete account deletions to retry through the protocol client.
    pub fn pending_message_removals(&self, account: &str) -> Result<Vec<(String, String)>> {
        let mut statement = self.connection.prepare(
            "SELECT chat, id FROM pending_message_removals WHERE account = ?1 AND confirmed = 0",
        )?;
        statement
            .query_map([account], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    }

    /// Whether an account deletion prevents this message from being imported again.
    pub fn message_removed(&self, chat: &str, id: &str) -> Result<bool> {
        self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_removals WHERE chat = ?1 AND id = ?2
                AND account = COALESCE((SELECT value FROM meta WHERE key = 'me_pn'), ''))
                OR EXISTS(SELECT 1 FROM pending_message_removals WHERE chat = ?1 AND id = ?2 AND confirmed = 1
                    AND account = (SELECT value FROM meta WHERE key = 'me_pn'))",
            params![chat, id],
            |row| row.get(0),
        )
    }

    /// Deletion barriers to reconcile when a privacy id gains its canonical chat.
    pub fn removed_message_ids(&self, chat: &str) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare(
            "SELECT id FROM message_removals WHERE chat = ?1
                AND account = COALESCE((SELECT value FROM meta WHERE key = 'me_pn'), '')",
        )?;
        statement.query_map([chat], |row| row.get(0))?.collect()
    }

    /// Removes a chat with everything stored for it.
    pub fn removal_point(&self, chat: &str) -> Result<Option<i64>> {
        self.connection
            .query_row(
                "SELECT through FROM chat_removals WHERE chat = ?1",
                params![chat],
                |row| row.get(0),
            )
            .optional()
    }

    /// Atomically removes only the range the linked device knew about, keeping
    /// newer messages and a durable barrier against replay after restart.
    pub fn remove_chat_through(&self, chat: &str, through: i64, delete: bool) -> Result<Removed> {
        let transaction = Batch::begin(&self.connection)?;
        let through = self
            .removal_point(chat)?
            .map_or(through, |old| old.max(through));
        self.connection.execute(
            "INSERT INTO chat_removals (chat, through) VALUES (?1, ?2)
             ON CONFLICT(chat) DO UPDATE SET through = MAX(through, excluded.through)",
            params![chat, through],
        )?;
        let newer: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE chat = ?1 AND timestamp > ?2)",
            params![chat, through],
            |row| row.get(0),
        )?;
        let removed = if newer {
            let media =
                self.cached_media("m.chat = ?1 AND m.timestamp <= ?2", params![chat, through])?;
            self.connection.execute(
                "DELETE FROM messages WHERE chat = ?1 AND timestamp <= ?2",
                params![chat, through],
            )?;
            self.connection.execute(
                "UPDATE chats SET unread = MIN(unread, (SELECT COUNT(*) FROM messages
                    WHERE chat = ?1 AND from_me = 0 AND id NOT LIKE 'whatsappbro-timer-%'
                    AND timestamp > COALESCE(read_through, 0))),
                    pending_read = CASE WHEN pending_read <= ?2 THEN NULL ELSE pending_read END
                 WHERE id = ?1",
                params![chat, through],
            )?;
            Removed {
                existed: true,
                media,
            }
        } else if delete {
            self.delete_chat(chat)?
        } else {
            self.clear_chat(chat)?
        };
        transaction.commit()?;
        Ok(removed)
    }

    /// Removes a chat with everything stored for it.
    ///
    /// `existed` reports whether a chat row was actually there, so a replayed
    /// sync action does not announce a removal twice.
    pub fn delete_chat(&self, chat: &str) -> Result<Removed> {
        let media = self.chat_media(chat)?;
        let existed = self
            .connection
            .execute("DELETE FROM chats WHERE id = ?1", params![chat])?
            > 0;
        self.purge_chat_rows(chat)?;
        Ok(Removed { existed, media })
    }

    /// Removes a chat's messages while keeping the chat itself, matching
    /// WhatsApp's "clear chat". The chat list preview empties through the
    /// message join; unread counters reset because clearing implies read.
    pub fn clear_chat(&self, chat: &str) -> Result<Removed> {
        let media = self.chat_media(chat)?;
        let existed = self.connection.execute(
            "UPDATE chats SET unread = 0, read_through = NULL, pending_read = NULL,
                 marked_unread = 0, pending_unread = NULL
                 WHERE id = ?1",
            params![chat],
        )? > 0;
        self.purge_chat_rows(chat)?;
        Ok(Removed { existed, media })
    }

    /// Drops every chat-scoped row outside the `chats` table itself.
    pub(super) fn purge_chat_rows(&self, chat: &str) -> Result<()> {
        for table in [
            "messages",
            "motion_clips",
            "group_receipts",
            "polls",
            "poll_history",
            "local_chat_labels",
            "drafts",
            "stars",
        ] {
            self.connection.execute(
                &format!("DELETE FROM {table} WHERE chat = ?1"),
                params![chat],
            )?;
        }
        self.connection
            .execute("DELETE FROM poll_votes WHERE chat = ?1", params![chat])?;
        Ok(())
    }

    /// The chat's photos and playable clips for the viewer album, oldest
    /// first: the newest page of at most `limit` items.
    ///
    /// The path each row records is checked here, once: an attachment that was
    /// deleted or moved is reported as missing, so the item offers Download
    /// again instead of drawing a dead frame, and the strip never has to ask
    /// the filesystem again for a thumbnail it is drawing.
    pub fn gallery_media(&self, chat: &str, limit: usize) -> Result<Vec<MediaItem>> {
        // The query walks the newest first, so the page is turned back round:
        // the strip and the stepping both read oldest to newest.
        let mut list = self.gallery_query(
            "SELECT id, timestamp, content, thumbnail FROM messages
             WHERE chat = ?1 AND json_valid(content)
             AND json_extract(content, '$.kind') IN ('image', 'video', 'interactive')
             ORDER BY timestamp DESC, rowid DESC",
            params![chat],
            limit,
            true,
        )?;
        list.reverse();
        Ok(list)
    }

    /// The album around one message, oldest first: the newest items at or
    /// before it, and the ones after it, up to `limit` in all. A viewer opened
    /// on a photo older than the newest page still has an album to step
    /// through, instead of a position of `None` and arrows that do nothing.
    ///
    /// A message the album does not hold, or that this archive does not have,
    /// falls back to the newest page.
    pub fn gallery_around(
        &self,
        chat: &str,
        message: &str,
        limit: usize,
    ) -> Result<Vec<MediaItem>> {
        let anchor = self
            .connection
            .query_row(
                "SELECT timestamp, rowid FROM messages WHERE chat = ?1 AND id = ?2",
                params![chat, message],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?;
        let Some((timestamp, rowid)) = anchor else {
            return self.gallery_media(chat, limit);
        };
        // Half the page looks forward, so stepping works both ways from the
        // item the viewer opened on.
        let ahead = limit / 2;
        let behind = limit - ahead;
        let mut list = self.gallery_query(
            "SELECT id, timestamp, content, thumbnail FROM messages
             WHERE chat = ?1 AND json_valid(content)
             AND json_extract(content, '$.kind') IN ('image', 'video', 'interactive')
             AND (timestamp < ?2 OR (timestamp = ?2 AND rowid <= ?3))
             ORDER BY timestamp DESC, rowid DESC",
            params![chat, timestamp, rowid],
            behind,
            true,
        )?;
        list.reverse();
        let mut newer = self.gallery_query(
            "SELECT id, timestamp, content, thumbnail FROM messages
             WHERE chat = ?1 AND json_valid(content)
             AND json_extract(content, '$.kind') IN ('image', 'video', 'interactive')
             AND (timestamp > ?2 OR (timestamp = ?2 AND rowid > ?3))
             ORDER BY timestamp ASC, rowid ASC",
            params![chat, timestamp, rowid],
            ahead,
            false,
        )?;
        list.append(&mut newer);
        Ok(list)
    }

    /// Runs one album query and maps its rows, in the order the query asks for.
    ///
    /// The path each row records is checked here, once: an attachment that was
    /// deleted or moved is reported as missing, so the item offers Download
    /// again instead of drawing a dead frame, and the strip never has to ask
    /// the filesystem again for a thumbnail it is drawing.
    ///
    /// The SQL carries no `LIMIT`: a row the filtering drops (a GIF, which is
    /// an inline animation, or a file the viewer cannot draw) would otherwise
    /// take a place in the page and push older items out of it.
    fn gallery_query(
        &self,
        sql: &str,
        parameters: impl rusqlite::Params,
        limit: usize,
        newest_first: bool,
    ) -> Result<Vec<MediaItem>> {
        let mut statement = self.connection.prepare(sql)?;
        let rows = statement.query_map(parameters, |row| {
            let id: String = row.get(0)?;
            let timestamp: i64 = row.get(1)?;
            let raw: String = row.get(2)?;
            let thumbnail: Option<Vec<u8>> = row.get(3)?;
            Ok((id, timestamp, raw, thumbnail))
        })?;
        let mut list = Vec::new();
        for row in rows {
            if list.len() >= limit {
                break;
            }
            let (id, timestamp, raw, thumbnail) = row?;
            let content: Content = serde_json::from_str(&raw).unwrap_or(Content::Unsupported {
                what: "unreadable".into(),
            });
            let mut items = MediaItem::of_content(
                &id,
                timestamp,
                &content,
                thumbnail.as_deref(),
                Path::is_file,
            );
            // A carousel's cards stay in their own order once the page is
            // turned back round.
            if newest_first {
                items.reverse();
            }
            // A message's pictures are kept together, so a page may run a
            // few items over: cutting a carousel would leave the viewer
            // opened on one of its cards without that card in the album.
            list.extend(items);
        }
        Ok(list)
    }

    /// Attachment paths of one chat.
    fn chat_media(&self, chat: &str) -> Result<Vec<PathBuf>> {
        self.cached_media("m.chat = ?1", params![chat])
    }

    /// Attachment paths of the messages matching `filter` (over `messages m`),
    /// including an interactive card's image and each carousel card's image.
    fn cached_media(&self, filter: &str, params: impl rusqlite::Params) -> Result<Vec<PathBuf>> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT file FROM (
                 SELECT json_extract(m.content, '$.media.path') AS file FROM messages m WHERE {filter}
                 UNION ALL
                 SELECT json_extract(m.content, '$.card.image.path') FROM messages m WHERE {filter}
                 UNION ALL
                 SELECT json_extract(m.content, '$.motion.path') FROM messages m WHERE {filter}
                 UNION ALL
                 SELECT json_extract(c.value, '$.image.path')
                 FROM messages m, json_each(m.content, '$.card.carousel') c WHERE {filter}
             ) WHERE file IS NOT NULL"
        ))?;
        let rows =
            statement.query_map(params, |row| Ok(PathBuf::from(row.get::<_, String>(0)?)))?;
        rows.collect()
    }

    /// The id of `sender`'s newest live location in `chat` sent at or after
    /// `since`.
    pub fn latest_live_location(
        &self,
        chat: &str,
        sender: &str,
        since: i64,
    ) -> Result<Option<String>> {
        self.connection
            .query_row(
                "SELECT id FROM messages
                 WHERE chat = ?1 AND timestamp >= ?3 AND sender = ?2
                   AND json_extract(content, '$.kind') = 'livelocation'
                 ORDER BY timestamp DESC LIMIT 1",
                params![chat, sender, since],
                |row| row.get(0),
            )
            .optional()
    }

    /// The id of `sender`'s only live location in `chat` since `since`.
    /// Returns `None` when more than one share could match an unreferenced update.
    pub fn unique_live_location(
        &self,
        chat: &str,
        sender: &str,
        since: i64,
    ) -> Result<Option<String>> {
        let mut statement = self.connection.prepare(
            "SELECT id FROM messages
             WHERE chat = ?1 AND timestamp >= ?3 AND sender = ?2
               AND json_extract(content, '$.kind') = 'livelocation'
             ORDER BY timestamp DESC LIMIT 2",
        )?;
        let mut ids = statement
            .query_map(params![chat, sender, since], |row| row.get(0))?
            .collect::<Result<Vec<String>>>()?;
        Ok((ids.len() == 1).then(|| ids.remove(0)))
    }

    /// The id of `sender`'s newest message in `chat`.
    pub fn latest_id_from(&self, chat: &str, sender: &str) -> Result<Option<String>> {
        self.connection
            .query_row(
                "SELECT id FROM messages WHERE chat = ?1 AND sender = ?2
                 ORDER BY timestamp DESC, COALESCE(history_order, 9223372036854775807) DESC, rowid DESC LIMIT 1",
                params![chat, sender],
                |row| row.get(0),
            )
            .optional()
    }

    /// The oldest of a chat's `unread` newest incoming messages that mentions
    /// us (under any id in `ours`) or everyone.
    pub fn unread_mention(&self, chat: &str, unread: u32, ours: &[&str]) -> Result<Option<String>> {
        if unread == 0 {
            return Ok(None);
        }
        let mut statement = self.connection.prepare(
            "SELECT id, mentions FROM messages WHERE chat = ?1 AND from_me = 0
             AND id NOT LIKE 'whatsappbro-timer-%'
             ORDER BY timestamp DESC, COALESCE(history_order, 9223372036854775807) DESC,
                      rowid DESC
             LIMIT ?2",
        )?;
        let rows = statement.query_map(params![chat, unread], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut oldest = None;
        for row in rows {
            let (id, mentions) = row?;
            let mentions: Vec<crate::model::MentionRef> =
                serde_json::from_str(&mentions).unwrap_or_default();
            if mentions
                .iter()
                .any(|mention| crate::mentions::names_us(mention, ours))
            {
                oldest = Some(id);
            }
        }
        Ok(oldest)
    }

    pub fn message(&self, chat: &str, id: &str) -> Result<Option<Message>> {
        let mut statement = self.connection.prepare(
            "SELECT sender, sender_name, from_me, timestamp, content, status, quoted, reactions, edited, thumbnail, mentions, forwarded, delivered_at, read_at, history_order
             FROM messages WHERE chat = ?1 AND id = ?2",
        )?;
        statement
            .query_row(params![chat, id], |row| {
                let content: String = row.get(4)?;
                let quoted: Option<String> = row.get(6)?;
                let reactions: String = row.get(7)?;
                let mentions: String = row.get(10)?;
                Ok(Message {
                    id: id.to_owned(),
                    chat: chat.to_owned(),
                    sender: row.get(0)?,
                    sender_name: row.get(1)?,
                    from_me: row.get(2)?,
                    timestamp: row.get(3)?,
                    content: serde_json::from_str(&content).unwrap_or(Content::Unsupported {
                        what: "unreadable".into(),
                    }),
                    status: status_from_rank(row.get(5)?),
                    delivered_at: row.get(12)?,
                    read_at: row.get(13)?,
                    quoted: quoted.and_then(|quoted| serde_json::from_str(&quoted).ok()),
                    reactions: serde_json::from_str(&reactions).unwrap_or_default(),
                    history_order: row.get(14)?,
                    edited: row.get(8)?,
                    mentions: serde_json::from_str(&mentions).unwrap_or_default(),
                    forwarded: row.get(11)?,
                    thumbnail: row.get(9)?,
                })
            })
            .optional()
    }

    /// Returns the earliest message for phone-history requests.
    pub fn oldest(&self, chat: &str) -> Result<Option<Message>> {
        let id: Option<String> = self
            .connection
            .query_row(
                "SELECT id FROM messages WHERE chat = ?1
                 AND id NOT LIKE 'whatsappbro-call-%' AND id NOT LIKE 'whatsappbro-timer-%'
                 ORDER BY timestamp ASC, COALESCE(history_order, 9223372036854775807) ASC, rowid ASC LIMIT 1",
                params![chat],
                |row| row.get(0),
            )
            .optional()?;
        match id {
            Some(id) => self.message(chat, &id),
            None => Ok(None),
        }
    }

    /// Returns a message's raw protobuf for attachment downloads.
    pub fn raw(&self, chat: &str, id: &str) -> Result<Option<Vec<u8>>> {
        self.connection
            .query_row(
                "SELECT raw FROM messages WHERE chat = ?1 AND id = ?2",
                params![chat, id],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
    }

    /// Advances delivery state, except that `Failed` may replace it. Stores the
    /// first timestamp for each delivery stage.
    pub fn set_status(&self, chat: &str, id: &str, status: Delivery, at: i64) -> Result<bool> {
        let rank = status_rank(status);
        let changed = if status == Delivery::Failed {
            self.connection.execute(
                "UPDATE messages SET status = ?3 WHERE chat = ?1 AND id = ?2",
                params![chat, id, rank],
            )?
        } else if let Some(column) = stamp_column(status) {
            self.connection.execute(
                &format!(
                    "UPDATE messages SET status = ?3, {column} = COALESCE({column}, ?4)
                     WHERE chat = ?1 AND id = ?2 AND status < ?3"
                ),
                params![chat, id, rank, at],
            )?
        } else {
            self.connection.execute(
                "UPDATE messages SET status = ?3 WHERE chat = ?1 AND id = ?2 AND status < ?3",
                params![chat, id, rank],
            )?
        };
        Ok(changed > 0)
    }

    /// Replaces the local clock's stamp on a message we sent with the time
    /// WhatsApp's server acknowledged it, which incoming messages are stamped
    /// with too, so a reply never sorts above it when this computer's clock is
    /// ahead. Returns whether the stamp changed.
    /// The chat's activity follows: an activity time this message set moves
    /// to the chat's newest message, and later activity stays.
    pub fn restamp_sent(&self, chat: &str, id: &str, timestamp: i64) -> Result<bool> {
        let transaction = Batch::begin(&self.connection)?;
        let Some(old) = transaction
            .query_row(
                "SELECT timestamp FROM messages
                 WHERE chat = ?1 AND id = ?2 AND from_me = 1 AND timestamp != ?3",
                params![chat, id, timestamp],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
        else {
            return Ok(false);
        };
        transaction.execute(
            "UPDATE messages SET timestamp = ?3 WHERE chat = ?1 AND id = ?2",
            params![chat, id, timestamp],
        )?;
        transaction.execute(
            "UPDATE chats SET last_activity = MAX(?3, CASE WHEN last_activity = ?2
                 THEN COALESCE((SELECT MAX(timestamp) FROM messages WHERE chat = ?1), ?3)
                 ELSE last_activity END)
             WHERE id = ?1",
            params![chat, old, timestamp],
        )?;
        transaction.commit()?;
        Ok(true)
    }

    /// Marks an incoming message as played and returns whether it was not yet.
    pub fn mark_played(&self, chat: &str, id: &str) -> Result<bool> {
        let changed = self.connection.execute(
            "UPDATE messages SET status = ?3 WHERE chat = ?1 AND id = ?2 AND from_me = 0 AND status < ?3",
            params![chat, id, status_rank(Delivery::Played)],
        )?;
        Ok(changed > 0)
    }

    /// Advances acknowledged outgoing messages through `timestamp` to `status` and returns changed ids.
    pub fn advance_statuses(
        &self,
        chat: &str,
        up_to: i64,
        status: Delivery,
        at: i64,
    ) -> Result<Vec<String>> {
        let rank = status_rank(status);
        let sent = status_rank(Delivery::Sent);
        let mut statement = self.connection.prepare(
            "SELECT id FROM messages WHERE chat = ?1 AND from_me = 1 AND timestamp <= ?2 AND status >= ?4 AND status < ?3",
        )?;
        let ids: Vec<String> = statement
            .query_map(params![chat, up_to, rank, sent], |row| row.get(0))?
            .collect::<Result<_>>()?;
        if let Some(column) = stamp_column(status) {
            self.connection.execute(
                &format!(
                    "UPDATE messages SET status = ?3, {column} = COALESCE({column}, ?4)
                     WHERE chat = ?1 AND from_me = 1 AND timestamp <= ?2 AND status >= ?5 AND status < ?3"
                ),
                params![chat, up_to, rank, at, sent],
            )?;
        } else {
            self.connection.execute(
                "UPDATE messages SET status = ?3 WHERE chat = ?1 AND from_me = 1 AND timestamp <= ?2 AND status >= ?4 AND status < ?3",
                params![chat, up_to, rank, sent],
            )?;
        }
        Ok(ids)
    }

    pub fn set_content(
        &self,
        chat: &str,
        id: &str,
        content: &Content,
        edited: bool,
    ) -> Result<bool> {
        self.set_content_and_raw(chat, id, content, edited, None)
    }

    /// Updates a message's content, edit flag, and optionally its raw protobuf
    /// (used when streaming AI replies replace earlier chunks).
    pub fn set_content_and_raw(
        &self,
        chat: &str,
        id: &str,
        content: &Content,
        edited: bool,
        raw: Option<&[u8]>,
    ) -> Result<bool> {
        let changed = self.connection.execute(
            "UPDATE messages
             SET content = ?3, edited = ?4, raw = COALESCE(?5, raw)
             WHERE chat = ?1 AND id = ?2",
            params![
                chat,
                id,
                serde_json::to_string(content).unwrap_or_default(),
                edited,
                raw,
            ],
        )?;
        if matches!(content, Content::Revoked) {
            // Deleted for everyone: the message is gone, so its pin is too.
            self.delete_pin(chat, id)?;
        }
        Ok(changed > 0)
    }

    /// Replaces an edited body and its mention metadata in one write.
    pub fn set_edited_content(
        &self,
        chat: &str,
        id: &str,
        content: &Content,
        mentions: &[crate::model::MentionRef],
    ) -> Result<bool> {
        let changed = self.connection.execute(
            "UPDATE messages SET content = ?3, mentions = ?4, edited = 1 WHERE chat = ?1 AND id = ?2",
            params![
                chat,
                id,
                serde_json::to_string(content).unwrap_or_default(),
                serde_json::to_string(mentions).unwrap_or_default(),
            ],
        )?;
        Ok(changed > 0)
    }

    /// Upserts a reaction, or removes it when the emoji is empty.
    pub fn set_reaction(
        &self,
        chat: &str,
        id: &str,
        sender: &str,
        from_me: bool,
        emoji: &str,
    ) -> Result<Option<Message>> {
        let Some(mut message) = self.message(chat, id)? else {
            return Ok(None);
        };
        message
            .reactions
            .retain(|reaction| reaction.sender != sender);
        if !emoji.is_empty() {
            message.reactions.push(crate::model::Reaction {
                sender: sender.to_owned(),
                from_me,
                emoji: emoji.to_owned(),
            });
        }
        self.connection.execute(
            "UPDATE messages SET reactions = ?3 WHERE chat = ?1 AND id = ?2",
            params![
                chat,
                id,
                serde_json::to_string(&message.reactions).unwrap_or_default()
            ],
        )?;
        Ok(Some(message))
    }

    pub fn upsert_contact(&self, contact: &Contact) -> Result<()> {
        self.connection.execute(
            "INSERT INTO contacts (id, full_name, first_name, push_name) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                first_name = CASE WHEN excluded.full_name IS NULL THEN first_name
                    ELSE excluded.first_name END,
                full_name = COALESCE(excluded.full_name, full_name),
                push_name = COALESCE(excluded.push_name, push_name)",
            params![
                contact.id,
                contact.full_name,
                contact.first_name,
                contact.push_name
            ],
        )?;
        Ok(())
    }

    /// Returns a contact by id.
    pub fn contact(&self, id: &str) -> Result<Option<Contact>> {
        self.connection
            .query_row(
                "SELECT id, full_name, first_name, push_name FROM contacts WHERE id = ?1",
                params![id],
                |row| {
                    Ok(Contact {
                        id: row.get(0)?,
                        full_name: row.get(1)?,
                        first_name: row.get(2)?,
                        push_name: row.get(3)?,
                    })
                },
            )
            .optional()
    }

    pub fn contacts(&self) -> Result<Vec<Contact>> {
        let mut statement = self
            .connection
            .prepare("SELECT id, full_name, first_name, push_name FROM contacts")?;
        let rows = statement.query_map([], |row| {
            Ok(Contact {
                id: row.get(0)?,
                full_name: row.get(1)?,
                first_name: row.get(2)?,
                push_name: row.get(3)?,
            })
        })?;
        rows.collect()
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        self.connection
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
    }

    /// Older archives discarded pin times and could lose mute sync. Request
    /// one library-managed snapshot for an existing archive. Fresh links
    /// already receive snapshots; reconnecting must not add another request.
    pub fn take_preferences_refresh(&self) -> Result<bool> {
        const KEY: &str = "chat_preferences_refresh_v1";
        if self.meta(KEY)?.is_some() {
            return Ok(false);
        }
        let existing: bool =
            self.connection
                .query_row("SELECT EXISTS(SELECT 1 FROM chats)", [], |row| row.get(0))?;
        self.set_meta(KEY, "requested")?;
        Ok(existing)
    }

    /// The phone's "Keep chats archived", inverted as WhatsApp sends it:
    /// `Some(true)` when a new message brings an archived chat back. `None`
    /// until the phone has said.
    pub fn unarchive_chats(&self) -> Result<Option<bool>> {
        Ok(self.meta(UNARCHIVE_CHATS)?.map(|value| value == "1"))
    }

    /// Records the phone's "Keep chats archived" (inverted, as
    /// [`Archive::unarchive_chats`]) changed at `timestamp` milliseconds,
    /// unless a newer change is stored, so a replayed snapshot cannot undo
    /// it. Returns the setting in force.
    pub fn set_unarchive_chats_at(&self, unarchive: bool, timestamp: i64) -> Result<bool> {
        let stored = self
            .meta(UNARCHIVE_CHATS_AT)?
            .and_then(|value| value.parse::<i64>().ok());
        if stored.is_some_and(|stored| stored > timestamp) {
            return Ok(self.unarchive_chats()?.unwrap_or(unarchive));
        }
        // One statement, so a failed write leaves the previous pair intact.
        self.connection.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2), (?3, ?4)
                ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![
                UNARCHIVE_CHATS,
                if unarchive { "1" } else { "0" },
                UNARCHIVE_CHATS_AT,
                timestamp.to_string()
            ],
        )?;
        Ok(unarchive)
    }

    /// The phone's "Disable link previews": `Some(true)` when it is on.
    /// `None` until the phone has said.
    pub fn link_previews_disabled(&self) -> Result<Option<bool>> {
        Ok(self.meta(LINK_PREVIEWS_DISABLED)?.map(|value| value == "1"))
    }

    /// Records the phone's "Disable link previews" changed at `timestamp`
    /// milliseconds, unless a newer change is stored, so a replayed snapshot
    /// cannot undo it. Returns the setting in force.
    pub fn set_link_previews_disabled_at(&self, disabled: bool, timestamp: i64) -> Result<bool> {
        let stored = self
            .meta(LINK_PREVIEWS_DISABLED_AT)?
            .and_then(|value| value.parse::<i64>().ok());
        if stored.is_some_and(|stored| stored > timestamp) {
            return Ok(self.link_previews_disabled()?.unwrap_or(disabled));
        }
        // One statement, so a failed write leaves the previous pair intact.
        self.connection.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2), (?3, ?4)
                ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![
                LINK_PREVIEWS_DISABLED,
                if disabled { "1" } else { "0" },
                LINK_PREVIEWS_DISABLED_AT,
                timestamp.to_string()
            ],
        )?;
        Ok(disabled)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.connection.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Inserts or updates a WhatsApp Status row while preserving `viewed = 1`.
    pub fn insert_status(&self, item: &crate::model::StatusItem, raw: Option<&[u8]>) -> Result<()> {
        self.connection.execute(
            "INSERT INTO statuses (id, author, author_name, from_me, timestamp, content, background_argb, font, thumbnail, viewed, raw)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET
                 author = excluded.author,
                 author_name = COALESCE(excluded.author_name, statuses.author_name),
                 content = excluded.content,
                 background_argb = COALESCE(excluded.background_argb, statuses.background_argb),
                 font = COALESCE(excluded.font, statuses.font),
                 thumbnail = COALESCE(excluded.thumbnail, statuses.thumbnail),
                 viewed = MAX(statuses.viewed, excluded.viewed),
                 raw = COALESCE(excluded.raw, statuses.raw)",
            params![
                item.id,
                item.author,
                item.author_name,
                item.from_me,
                item.timestamp,
                serde_json::to_string(&item.content).unwrap_or_default(),
                item.background_argb.map(i64::from),
                item.font,
                item.thumbnail,
                item.viewed,
                raw,
            ],
        )?;
        Ok(())
    }

    /// Returns all active (non-expired) status updates ordered oldest to newest.
    pub fn active_statuses(&self, cutoff: i64) -> Result<Vec<crate::model::StatusItem>> {
        let mut stmt = self.connection.prepare(
            "SELECT id, author, author_name, from_me, timestamp, content, background_argb, font, thumbnail, viewed
             FROM statuses
             WHERE timestamp >= ?1
             ORDER BY timestamp ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![cutoff], |row| {
            let content_json: String = row.get(5)?;
            let content: Content = serde_json::from_str(&content_json).unwrap_or_else(|_| {
                Content::Unsupported {
                    what: "status".to_owned(),
                }
            });
            let bg: Option<i64> = row.get(6)?;
            Ok(crate::model::StatusItem {
                id: row.get(0)?,
                author: row.get(1)?,
                author_name: row.get(2)?,
                from_me: row.get(3)?,
                timestamp: row.get(4)?,
                content,
                background_argb: bg.and_then(|v| u32::try_from(v).ok()),
                font: row.get(7)?,
                thumbnail: row.get(8)?,
                viewed: row.get(9)?,
            })
        })?;
        rows.collect()
    }

    /// Returns one status by id.
    pub fn status_by_id(&self, id: &str) -> Result<Option<crate::model::StatusItem>> {
        self.connection
            .query_row(
                "SELECT id, author, author_name, from_me, timestamp, content, background_argb, font, thumbnail, viewed
                 FROM statuses WHERE id = ?1",
                params![id],
                |row| {
                    let content_json: String = row.get(5)?;
                    let content: Content = serde_json::from_str(&content_json).unwrap_or_else(|_| {
                        Content::Unsupported {
                            what: "status".to_owned(),
                        }
                    });
                    let bg: Option<i64> = row.get(6)?;
                    Ok(crate::model::StatusItem {
                        id: row.get(0)?,
                        author: row.get(1)?,
                        author_name: row.get(2)?,
                        from_me: row.get(3)?,
                        timestamp: row.get(4)?,
                        content,
                        background_argb: bg.and_then(|v| u32::try_from(v).ok()),
                        font: row.get(7)?,
                        thumbnail: row.get(8)?,
                        viewed: row.get(9)?,
                    })
                },
            )
            .optional()
    }

    /// Returns the raw protobuf bytes stored for a status.
    pub fn status_raw(&self, id: &str) -> Result<Option<Vec<u8>>> {
        self.connection
            .query_row(
                "SELECT raw FROM statuses WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
    }

    /// Marks one status as viewed.
    pub fn mark_status_viewed(&self, id: &str) -> Result<bool> {
        let changed = self.connection.execute(
            "UPDATE statuses SET viewed = 1 WHERE id = ?1 AND viewed = 0",
            params![id],
        )?;
        Ok(changed > 0)
    }

    /// Updates a status's content JSON (e.g. once its photo/video finishes downloading).
    pub fn set_status_content(&self, id: &str, content: &Content) -> Result<bool> {
        let changed = self.connection.execute(
            "UPDATE statuses SET content = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(content).unwrap_or_default()],
        )?;
        Ok(changed > 0)
    }

    /// Returns active/archived status ids with their raw protobuf.
    pub fn statuses_with_raw(&self) -> Result<Vec<(String, Vec<u8>)>> {
        let mut statement = self
            .connection
            .prepare("SELECT id, raw FROM statuses WHERE raw IS NOT NULL")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect()
    }

    /// Removes one status (e.g. after revoke).
    pub fn delete_status(&self, id: &str) -> Result<bool> {
        let changed = self
            .connection
            .execute("DELETE FROM statuses WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    /// Removes statuses older than `cutoff` (24 hours).
    pub fn prune_expired_statuses(&self, cutoff: i64) -> Result<usize> {
        self.connection
            .execute("DELETE FROM statuses WHERE timestamp < ?1", params![cutoff])
    }

    /// Clears all archived data during unlinking.
    pub fn clear(&self) -> Result<()> {
        self.connection.execute_batch(
            "DELETE FROM poll_history; DELETE FROM poll_votes; DELETE FROM polls; DELETE FROM group_receipts; DELETE FROM statuses; DELETE FROM messages; DELETE FROM stars; DELETE FROM motion_clips; DELETE FROM chats; DELETE FROM chat_removals; DELETE FROM message_removals; DELETE FROM pending_message_removals; DELETE FROM contacts; DELETE FROM meta; DELETE FROM lids; DELETE FROM drafts; DELETE FROM local_chat_labels; DELETE FROM local_labels; DELETE FROM removed_recent_stickers; DELETE FROM favorite_stickers; DELETE FROM favorites; DELETE FROM favorite_changes;",
        )
    }
}
