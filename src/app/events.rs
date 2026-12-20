use std::time::Instant;

use super::*;
use crate::backend::{Command, Event};
use crate::image_preview::PreviewState;
use crate::model::{
    Action, Content, Dialog, MediaState, Page, StickerShelf,
};

impl App {
    pub(super) fn handle_events(&mut self) {
        let mut removed = Vec::new();
        let mut deferred = Vec::new();
        let real_active = self.active;
        for index in 0..self.accounts.len() {
            let events = self.accounts[index].backend.poll();
            if events.is_empty() {
                continue;
            }
            let origin = self.accounts[index].id.clone();
            let live = index == real_active;
            let pending_before = self.actions.len();
            self.active = index;
            for event in events {
                if matches!(event, Event::AccountRemoved) {
                    removed.push(index);
                    continue;
                }
                self.events_hidden = !live;
                self.apply_backend_event(event, live);
                self.events_hidden = false;
            }
            let queued: Vec<_> = self.actions.drain(pending_before..).collect();
            deferred.extend(queued.into_iter().map(|action| (origin.clone(), action)));
            self.active = real_active;
        }
        self.deferred_account_actions.extend(deferred);
        for index in removed.into_iter().rev() {
            self.finish_removed(index);
        }
    }

    pub(super) fn apply_backend_event(&mut self, event: Event, live: bool) {
        match event {
            Event::StorageStats {
                stats,
                token,
                cleared,
            } => {
                if cleared {
                    // The files are gone whichever measurement this answers:
                    // what is on screen downloads again rather than drawing
                    // as broken.
                    let dir = self.account().dirs.media_cache_dir();
                    for conversation in self.conversations.values_mut() {
                        for message in &mut conversation.messages {
                            message.content.forget_files_in(&dir);
                        }
                    }
                    if live {
                        let done = crate::i18n::gettext(self.locale, "Media cache cleared");
                        self.toast(done.into_owned());
                    }
                }
                if token == self.storage_token {
                    if cleared {
                        self.storage_clearing = false;
                    }
                    // A failed measurement leaves the last numbers in place.
                    if stats.is_some() {
                        self.storage_stats = stats;
                    }
                }
            }
            Event::Blocklist { state, error } => {
                self.blocklist = state;
                if !self.events_hidden
                    && let Some(error) = error
                {
                    self.toast_error(error.message(self.locale).into_owned());
                }
            }
            Event::BlocklistMapped {
                from,
                to,
                chats,
                state,
            } => {
                if !self.events_hidden
                    && let Some(Dialog::ConfirmBlock { chat, .. }) = &mut self.dialog
                    && chat == &from
                {
                    *chat = to;
                }
                self.blocklist = state;
                self.apply_backend_event(Event::Chats(chats), live);
            }
            Event::Link(status) => self.handle_link(status, live),
            Event::Me {
                id,
                lid,
                name,
                about,
            } => {
                self.me = Some(id);
                self.me_lid = lid;
                self.me_name = name;
                self.me_about = about;
            }
            Event::LinkPreviewsDisabled(disabled) => {
                self.link_previews_disabled = disabled;
                // Only this event's own account is touched: the composer
                // state is the window's, and may belong to another account.
                let origin = self.account().id.clone();
                // Turned back on, the text is asked about afresh.
                if !disabled
                    && self
                        .preview_seen
                        .as_ref()
                        .is_some_and(|seen| seen.0 == origin)
                {
                    self.preview_seen = None;
                }
                // A card already above the composer goes with the setting,
                // and a hidden account's loading one, whose answer is lost.
                if disabled
                    && self.composer_preview.as_ref().is_some_and(|preview| {
                        preview.account == origin
                            && (!self.events_hidden || preview.state == LinkPreviewState::Loading)
                    })
                {
                    self.composer_preview = None;
                }
            }
            Event::LinkPreview { url, preview } => self.link_preview_arrived(url, preview),
            Event::Call(update) => self.handle_call_update(*update),
            Event::PhoneOnlyCall(update) => self.handle_phone_only_call(*update),
            Event::CallDevices(devices) => self.call_devices = *devices,
            Event::CallVideo {
                local,
                remote,
                from,
            } => self.handle_call_video(local, remote, from),
            Event::CallLog(entries) => {
                self.call_log = entries;
                self.call_log_loaded = true;
            }
            Event::AiBots {
                bots,
                loading,
                error,
            } => {
                self.ai_bots_loading = loading;
                self.ai_bots_error = error;
                if !loading {
                    self.ai_bots_loaded = true;
                }
                if !bots.is_empty() || (!loading && self.ai_bots.is_empty()) {
                    self.ai_bots = bots;
                    // Keep existing bot chat titles aligned with freshly loaded profiles.
                    let account = self.account_mut();
                    for bot in &account.ai_bots {
                        if let Some(chat) = account.chats.iter_mut().find(|chat| chat.id == bot.jid)
                            && !bot.name.is_empty()
                        {
                            chat.name = bot.name.clone();
                        }
                    }
                }
            }
            Event::Statuses(mut statuses) => {
                let cutoff = crate::util::now().saturating_sub(crate::model::STATUS_LIFETIME_SECS);
                statuses.retain(|s| s.timestamp >= cutoff);
                statuses.sort_by_key(|s| (s.timestamp, s.id.clone()));
                self.statuses = statuses;
            }
            Event::StatusUpdated(item) => {
                let cutoff = crate::util::now().saturating_sub(crate::model::STATUS_LIFETIME_SECS);
                self.statuses.retain(|s| s.timestamp >= cutoff);
                if item.timestamp >= cutoff {
                    if let Some(existing) = self.statuses.iter_mut().find(|s| s.id == item.id) {
                        *existing = item;
                    } else {
                        self.statuses.push(item);
                        self.statuses.sort_by_key(|s| (s.timestamp, s.id.clone()));
                    }
                }
            }
            Event::StatusRemoved(id) => {
                let removed = self.statuses.iter().find(|s| s.id == id).cloned();
                let removed_idx = removed.as_ref().and_then(|removed| {
                    self.statuses
                        .iter()
                        .filter(|s| s.author == removed.author)
                        .position(|s| s.id == id)
                });
                if let (Some(removed), Some(pos)) = (removed.as_ref(), removed_idx)
                    && let Some(viewer) = self.status_viewer.as_mut()
                    && viewer.author == removed.author
                {
                    if pos < viewer.index {
                        viewer.index -= 1;
                    } else if pos == viewer.index {
                        viewer.video_started_id = None;
                        viewer.video_had_session = false;
                        viewer.elapsed_before_pause = 0.0;
                        self.actions.push(Action::StopStatusVideo);
                    }
                }
                self.statuses.retain(|s| s.id != id);
            }
            Event::StatusPrivacy(privacy) => {
                self.status_privacy = privacy;
            }
            Event::StatusPosting(posting) => {
                let was_posting = self.status_posting;
                self.status_posting = posting;
                if was_posting && !posting {
                    self.status_composer = None;
                }
            }
            Event::Labels(labels) => {
                self.labels = labels;
                self.prune_labels();
            }
            Event::Drafts(drafts) => {
                // Unsent text stored by an earlier session. Text typed in
                // this session wins over the stored copy.
                for (chat, text) in drafts {
                    // The chat reopened at startup shows its draft at once.
                    if live
                        && self.open_chat.as_deref() == Some(chat.as_str())
                        && self.editing.is_none()
                        && self.composer.is_empty()
                    {
                        // Startup restoration may establish priority, but a
                        // late answer must not move a chat where the reader
                        // has already started composing with attachments.
                        if self.pending.is_empty() {
                            self.open_draft_priority = !text.trim().is_empty();
                        }
                        self.composer = text;
                    } else {
                        self.drafts.entry(chat).or_insert(text);
                    }
                }
            }
            Event::Stars { chat, ids } => {
                self.stars.insert(chat, ids.into_iter().collect());
            }
            Event::StarChanged {
                chat,
                message,
                starred,
                local,
            } => {
                let ids = self.stars.entry(chat).or_default();
                if starred {
                    ids.insert(message);
                } else {
                    ids.remove(&message);
                }
                // Only a click here that WhatsApp confirmed says so. Stars
                // synced from the phone arrive in bursts at link time and
                // would stack a toast each.
                if local && live {
                    if starred {
                        self.toast(crate::i18n::gettext(self.locale, "Starred"));
                    } else {
                        self.toast(crate::i18n::gettext(self.locale, "Star removed"));
                    }
                }
                // The open list would otherwise show the old state.
                if self.show_starred {
                    self.backend.send(Command::LoadStarred);
                }
            }
            Event::StarredList(list) => self.starred = list,
            Event::Pins { chat, items } => {
                // A pin carries the message's own words, so a locked chat
                // keeps them off the window until its folder is open, the
                // way its messages do.
                if self.locked_folder_open() || !self.chat(&chat).is_some_and(|known| known.locked)
                {
                    self.pins.insert(
                        chat.clone(),
                        items.iter().map(|item| item.id.clone()).collect(),
                    );
                    self.chat_pins.insert(chat, items);
                }
            }
            Event::PinChanged {
                chat,
                message,
                pinned,
            } => {
                let ids = self.pins.entry(chat.clone()).or_default();
                if pinned {
                    ids.insert(message);
                } else {
                    ids.remove(&message);
                }
                if live {
                    // One literal per branch, so both reach the catalogs.
                    let label = if pinned {
                        crate::i18n::gettext(self.locale, "Pinned for 7 days")
                    } else {
                        crate::i18n::gettext(self.locale, "Pin removed")
                    };
                    self.toast(label);
                }
            }
            Event::Chats(chats) => {
                for chat in &chats {
                    if chat.unread == 0 {
                        self.clear_chat_notifications(&chat.id);
                    }
                }
                self.chats = chats;
                if live {
                    self.info_members = None;
                    self.drop_locked_panel();
                    // A chat the phone unlocked can be listed now.
                    self.request_info_media_if_unloaded();
                }
                if !self.events_hidden
                    && self
                        .image_preview
                        .as_ref()
                        .map(PreviewState::chat)
                        .is_some_and(|id| {
                            self.chat(id)
                                .is_none_or(|chat| chat.locked && !self.locked_folder_open())
                        })
                {
                    self.image_preview = None;
                }
                if let Some(open) = self.open_chat.clone() {
                    if self.chat(&open).is_none_or(|chat| chat.locked) {
                        if live {
                            self.invalidate_composer_undo();
                        }
                        self.open_chat = None;
                    } else {
                        // Show archived messages immediately, including offline.
                        self.ensure_loaded(&open);
                    }
                }
            }
            Event::ChatMedia { chat, items, .. } => {
                // An album for a chat the viewer has already left, or from an
                // account that is not on screen, arrives too late to matter.
                if live && self.viewer_media_chat.as_deref() == Some(chat.as_str()) {
                    self.viewer_media = items;
                }
            }
            Event::ChatUpdated(chat) => {
                self.handle_chat_updated(*chat, live);
                if live {
                    self.info_members = None;
                    // A chat unlocked alone opens the way for its waiting panel.
                    self.request_info_media_if_unloaded();
                }
            }
            Event::Messages {
                chat,
                messages,
                older,
                complete,
            } => {
                // A call filed while the Calls page is open joins its list.
                if live
                    && self.page == Page::Calls
                    && messages
                        .iter()
                        .any(|message| matches!(message.content, Content::Call { .. }))
                {
                    self.backend.send(Command::LoadCallLog);
                }
                let conversation = self.conversations.entry(chat.clone()).or_default();
                let was_empty = conversation.messages.is_empty();
                let messages_empty = messages.is_empty();
                if older && !messages.is_empty() {
                    conversation.phone_delivered = true;
                }
                conversation.merge(messages, older);
                if older {
                    conversation.loading_older = false;
                    conversation.complete = complete;
                } else if was_empty {
                    conversation.complete = complete;
                }
                // Request phone history when sync created a chat without messages.
                let bare = !older && complete && conversation.messages.is_empty();
                // A message that arrives while the viewer is open joins its album.
                if !older {
                    self.refresh_viewer_album(&chat);
                }
                // A replied message the keys wait for is in the chat on
                // screen; another account's chat of the same id is not it.
                if live && older {
                    self.settle_pending_follow(&chat, messages_empty, complete);
                }
                if live && self.open_chat.as_deref() == Some(chat.as_str()) {
                    if !older && (self.at_bottom || was_empty) {
                        self.scroll_to_bottom = true;
                    }
                    if bare {
                        self.fetch_older(&chat, false);
                    }
                    // After the first page, load toward a pending search anchor once.
                    if !older && let Some(anchor) = self.scroll_anchor.clone() {
                        let load = self.conversations.get_mut(&chat).and_then(|conversation| {
                            if conversation.message(&anchor).is_none()
                                && !conversation.loading_older
                            {
                                conversation.messages.first().map(|oldest| {
                                    conversation.loading_older = true;
                                    (oldest.timestamp, oldest.id.clone())
                                })
                            } else {
                                None
                            }
                        });
                        if let Some(before) = load {
                            self.backend.send(Command::LoadUntil {
                                chat,
                                id: anchor,
                                before,
                            });
                        }
                    }
                }
            }
            Event::ChatShared { request, result } => {
                // Only the answer to the request being waited for counts:
                // an earlier request's, or one for a chat the panel no
                // longer shows, arrives too late to matter.
                let current = live
                    && request == self.info_media_request
                    && self.info_media_allowed()
                    && self.info.as_ref().is_some_and(|info| match &result {
                        Ok(media) => media.chat == info.chat,
                        Err(_) => true,
                    });
                if current {
                    self.info_media_pending = false;
                    match result {
                        Ok(media) => {
                            self.info_media_failed = false;
                            self.set_info_media(media);
                            if std::mem::take(&mut self.info_media_stale) {
                                self.request_info_media();
                            }
                        }
                        Err(_) => {
                            self.info_media_failed = true;
                            self.info_media_stale = false;
                        }
                    }
                }
            }
            // The worker's word that what the panel lists changed; the
            // transcript's own events are not read for it.
            Event::ChatSharedChanged(chat) => {
                if live {
                    self.refresh_info_media(&chat);
                }
            }
            Event::ChatHits {
                chat,
                query,
                from,
                until,
                messages,
                truncated,
            } => {
                // Hits for another chat, for a query the user has already
                // replaced, or for a day they have already moved off,
                // arrive too late to matter.
                let (want_from, want_until) = self.chat_search_range();
                if live
                    && self.open_chat.as_deref() == Some(chat.as_str())
                    && query == self.chat_search.trim()
                    && from == want_from
                    && until == want_until
                {
                    self.chat_search_hits = messages;
                    self.chat_search_truncated = truncated;
                    self.chat_search_pending = false;
                    self.chat_search_selected = None;
                }
            }
            Event::SearchHits { query, messages } => {
                if query == self.search.trim() {
                    // Locked chats' messages stay out of plain search.
                    self.search_hits = messages
                        .into_iter()
                        .filter(|message| self.chat(&message.chat).is_none_or(|chat| !chat.locked))
                        .collect();
                }
            }
            Event::Incoming { chat, message } => self.maybe_notify(&chat, &message),
            Event::Picked {
                chat,
                paths,
                documents,
            } => {
                if live && self.open_chat.as_deref() == Some(chat.as_str()) {
                    if documents {
                        self.stage_documents(paths);
                    } else {
                        self.stage_files(paths);
                    }
                }
            }
            Event::InteractiveReplyState {
                chat,
                message,
                pending,
            } => {
                if pending {
                    self.interactive_sending.insert((chat, message));
                } else {
                    self.interactive_sending.remove(&(chat, message));
                }
            }
            Event::ForwardLimit {
                from_chat,
                messages,
                limit,
            } => {
                // The answer for the dialog on screen, not one asked earlier
                // or by an account that is not on screen.
                if live
                    && self.dialog
                        == Some(Dialog::Forward {
                            chat: from_chat,
                            messages,
                        })
                {
                    self.forward_limit = limit;
                    self.forward_recipients.truncate(limit);
                    if self.forward_recipients.len() < 2 {
                        self.forward_reviewing = false;
                    }
                }
            }
            Event::PollCreated { chat, error } => {
                self.poll_creating = false;
                if let Some(error) = error {
                    self.toast_error(crate::blocking::localize_error(self.locale, error));
                } else if live && self.dialog == Some(Dialog::CreatePoll(chat)) {
                    self.dialog = None;
                    self.poll_draft = Default::default();
                }
            }
            Event::PollVoted {
                chat,
                message,
                error,
            } => {
                self.poll_voting.remove(&(chat, message));
                if let Some(error) = error {
                    self.toast_error(crate::blocking::localize_error(self.locale, error));
                }
            }
            Event::ChatExportProgress { request, counts } => {
                if self
                    .chat_export
                    .as_ref()
                    .is_some_and(|(pending, _)| *pending == request)
                {
                    self.chat_export = Some((request, counts));
                }
            }
            Event::ChatExportFinished { request, result } => {
                if self
                    .chat_export
                    .as_ref()
                    .is_some_and(|(pending, _)| *pending == request)
                {
                    self.chat_export = None;
                    if live && matches!(self.dialog, Some(Dialog::ExportChat { .. })) {
                        self.dialog = None;
                    }
                    match result {
                        Ok(Some((path, counts))) => self.toast(
                            crate::i18n::gettext(self.locale, "Saved {path}. Messages: {messages}; attachments: {files}; unavailable: {missing}.")
                                .replace("{path}", &path.display().to_string())
                                .replace("{messages}", &counts.messages.to_string())
                                .replace("{files}", &counts.files.to_string())
                                .replace("{missing}", &counts.missing.to_string()),
                        ),
                        Ok(None) => {}
                        Err(error) => self.toast_error(error),
                    }
                }
            }
            Event::MessageUpdated(message) => {
                let message = *message;
                // The starred panel holds its own copy. An edit has to
                // replace that row, or the open list keeps the old text.
                let in_starred = self.starred.iter().any(|entry| {
                    entry.message.chat == message.chat && entry.message.id == message.id
                });
                if matches!(message.content, Content::Revoked) {
                    // A revoke for everyone arrives as an update, not as a
                    // deletion. The star it still holds would keep the row
                    // in the open list with nothing left to unstar.
                    self.forget_star(&message.chat, &message.id);
                    // Its pin goes with it, from the line and the mark.
                    if let Some(ids) = self.pins.get_mut(&message.chat) {
                        ids.remove(&message.id);
                    }
                    if let Some(rows) = self.chat_pins.get_mut(&message.chat) {
                        rows.retain(|row| row.id != message.id);
                    }
                } else if in_starred {
                    for entry in &mut self.starred {
                        if entry.message.chat == message.chat && entry.message.id == message.id {
                            entry.message = message.clone();
                        }
                    }
                    self.reload_lists();
                }
                let mut restamped = None;
                if let Some(conversation) = self.conversations.get_mut(&message.chat)
                    && let Some(existing) = conversation.message_mut(&message.id)
                {
                    let state = existing.content.media().map(|media| media.state.clone());
                    let motion_state = match &existing.content {
                        Content::Image {
                            motion: Some(motion),
                            ..
                        } => Some(motion.state.clone()),
                        _ => None,
                    };
                    let carousel_states = match &existing.content {
                        Content::Interactive {
                            card: Some(card), ..
                        } => card
                            .carousel
                            .iter()
                            .map(|card| card.image.as_ref().map(|media| media.state.clone()))
                            .collect::<Vec<_>>(),
                        _ => Vec::new(),
                    };
                    let moved = existing.timestamp != message.timestamp;
                    *existing = message;
                    for (index, state) in carousel_states.into_iter().enumerate() {
                        if let (Some(state), Some(media)) =
                            (state, existing.content.media_at_mut(Some(index)))
                        {
                            media.state = state;
                        }
                    }
                    if let (Some(state), Some(media)) = (state, existing.content.media_mut()) {
                        media.state = state;
                    }
                    if let (
                        Some(state),
                        Content::Image {
                            motion: Some(motion),
                            ..
                        },
                    ) = (motion_state, &mut existing.content)
                    {
                        motion.state = state;
                    }
                    if moved {
                        // Our own message, restamped with the server's time.
                        restamped = Some(existing.chat.clone());
                        conversation.sort();
                    }
                }
                // A hidden account's events never touch the window's selection.
                if let Some(chat) = restamped.filter(|_| !self.events_hidden) {
                    self.order_selection(&chat);
                }
            }
            Event::Contacts(contacts) => {
                if live {
                    self.info_members = None;
                }
                for contact in contacts {
                    self.contacts.insert(contact.id.clone(), contact);
                }
            }
            Event::Typing {
                chat,
                sender,
                activity,
            } => {
                let typers = self.typing.entry(chat).or_default();
                typers.retain(|(who, _, _)| *who != sender);
                if let Some(activity) = activity {
                    typers.push((sender, activity, Instant::now()));
                }
            }
            Event::Presence {
                id,
                online,
                last_seen,
            } => {
                self.presence.insert(id, Presence { online, last_seen });
            }
            Event::Avatar { id, full, path } => {
                // A changed picture arrives under the file name of the one it
                // replaces, which egui would otherwise keep showing.
                self.stale_images
                    .extend(path.iter().map(|path| crate::util::image_uri(path)));
                let previous = if full {
                    self.avatar_full_requests.remove(&id);
                    self.avatars_full.insert(id, path)
                } else {
                    self.avatar_requests.remove(&id);
                    self.avatars.insert(id, path)
                };
                self.stale_images.extend(
                    previous
                        .flatten()
                        .map(|previous| crate::util::image_uri(&previous)),
                );
            }
            Event::Gifs {
                query,
                offset,
                request,
                results,
            } => {
                if live
                    && query == self.gif_query
                    && request == self.gif_request
                    && self.gif_pending
                {
                    self.gif_pending = false;
                    match results {
                        Ok(results) => {
                            self.gif_next_offset = results.next_offset;
                            if offset == 0 {
                                self.gif_results = results.gifs;
                                self.gif_requested.clear();
                            } else {
                                let mut ids: std::collections::HashSet<_> =
                                    self.gif_results.iter().map(|gif| gif.id.clone()).collect();
                                self.gif_results.extend(
                                    results
                                        .gifs
                                        .into_iter()
                                        .filter(|gif| ids.insert(gif.id.clone())),
                                );
                            }
                            self.gif_error = None;
                        }
                        Err(error) => {
                            if offset == 0 {
                                self.gif_results.clear();
                                self.gif_requested.clear();
                            }
                            self.gif_error = Some(error);
                        }
                    }
                }
            }
            Event::GifAnimated { id, path } => {
                if live && let Some(gif) = self.gif_results.iter_mut().find(|gif| gif.id == id) {
                    gif.animated = path;
                }
            }
            Event::Stickers {
                favorites,
                packs,
                recent,
                received,
                emojis,
            } => {
                self.stickers_saved = favorites;
                self.sticker_packs = packs;
                self.stickers = recent;
                self.stickers_received = received;
                self.stickers_pending = false;
                self.sticker_import_pending = false;
                // The picker belongs to the account on screen.
                if !live {
                    return;
                }
                self.sticker_emojis = emojis;
                // Show a pack made here as soon as it exists. Packs list
                // newest first, so the first match is the new one.
                if let Some(name) = self.sticker_pack_created.take() {
                    match self
                        .sticker_packs
                        .iter()
                        .find(|pack| pack.local && pack.name == name)
                    {
                        Some(pack) => self.sticker_shelf = StickerShelf::Pack(pack.dir.clone()),
                        None => self.sticker_pack_created = Some(name),
                    }
                }
                // A pack deleted on another surface cannot stay selected.
                if matches!(self.sticker_shelf, StickerShelf::Pack(_))
                    && self.selected_pack().is_none()
                {
                    self.sticker_shelf = StickerShelf::Recent;
                }
            }
            Event::MessageDeleted { chat, id } => {
                // The current message deleted, the list's cursor goes to the
                // one after it, or before it when it was the newest, so the
                // reader stays where they were rather than at the newest.
                let neighbour = self.conversations.get(&chat).and_then(|conversation| {
                    let at = conversation
                        .messages
                        .iter()
                        .position(|message| message.id == id)?;
                    conversation
                        .messages
                        .get(at + 1)
                        .or_else(|| {
                            at.checked_sub(1)
                                .and_then(|at| conversation.messages.get(at))
                        })
                        .map(|message| message.id.clone())
                });
                if live
                    && self.message_cursor.get(&chat) == Some(&id)
                    && let Some(neighbour) = neighbour
                {
                    // The followed message deleted, the cursor's new message
                    // is followed in its place, so new messages still are.
                    if self
                        .cursor_followed
                        .as_ref()
                        .is_some_and(|(followed_chat, followed)| {
                            *followed_chat == chat && *followed == id
                        })
                    {
                        self.cursor_followed = Some((chat.clone(), neighbour.clone()));
                    }
                    self.message_cursor.insert(chat.clone(), neighbour);
                }
                if let Some(conversation) = self.conversations.get_mut(&chat) {
                    conversation.messages.retain(|message| message.id != id);
                }
                if live && self.editing.as_deref() == Some(id.as_str()) {
                    self.editing = None;
                    self.composer.clear();
                }
                self.forget_viewer_item(&chat, &id);
                // A photo that left the chat leaves the album on screen.
                self.refresh_viewer_album(&chat);
                // A deleted message leaves the line under the header and
                // the mark on its bubble behind.
                if let Some(pins) = self.chat_pins.get_mut(&chat) {
                    pins.retain(|pin| pin.id != id);
                }
                if let Some(ids) = self.pins.get_mut(&chat) {
                    ids.remove(&id);
                }
                // A deleted message leaves the starred list.
                self.forget_star(&chat, &id);
            }
            Event::ChatRemoved { chat } => {
                self.forget_chat(&chat);
                self.stars.remove(&chat);
                self.reload_lists();
            }
            Event::ChatCleared { chat, through } => {
                self.handle_chat_cleared(&chat, through, live);
                self.stars.remove(&chat);
                // Clearing the chat clears its pins in the archive too.
                self.pins.remove(&chat);
                self.chat_pins.remove(&chat);
                self.reload_lists();
            }
            Event::Media {
                card,
                chat,
                message,
                result,
            } => self.handle_media(&chat, &message, card, result),
            Event::DownloadProgress {
                chat,
                message,
                percent,
            } => {
                self.download_progress
                    .entry(chat)
                    .or_default()
                    .insert(message, percent);
            }
            Event::UploadProgress {
                id,
                gate,
                chat,
                name,
                percent,
                seconds_left,
                meta,
            } => match self.uploads.iter_mut().find(|upload| upload.id == id) {
                Some(upload) => {
                    upload.percent = percent;
                    upload.seconds_left = seconds_left;
                }
                // Only the first report, at 0, opens a bubble: later ones belong
                // to an upload the reader already cancelled.
                None if percent == 0 => {
                    let (kind, caption, timestamp) = match meta {
                        Some(meta) => (meta.kind, meta.caption, meta.timestamp),
                        None => (None, None, crate::util::now()),
                    };
                    let follow =
                        !self.events_hidden && self.open_chat.as_deref() == Some(chat.as_str());
                    self.uploads.push(crate::model::Upload {
                        id,
                        gate,
                        chat,
                        name,
                        percent,
                        seconds_left,
                        kind,
                        caption,
                        timestamp,
                    });
                    if follow {
                        self.follow_outgoing();
                    }
                }
                None => {}
            },
            Event::UploadEnded { id } => self.uploads.retain(|upload| upload.id != id),
            Event::Motion {
                chat,
                message,
                result,
            } => {
                // The viewer, on this photo, asked for the clip to play it.
                let previewed = !self.events_hidden
                    && self.open_chat.as_deref() == Some(chat.as_str())
                    && self.image_preview.as_ref().is_some_and(|preview| {
                        preview.chat() == chat && preview.message() == message
                    });
                if let Some(motion) = self.motion_mut(&chat, &message) {
                    match result {
                        Ok(path) => {
                            motion.path = Some(path.clone());
                            motion.state = MediaState::Idle;
                            if previewed {
                                self.actions.push(Action::ExpandVideo { message, path });
                            }
                        }
                        Err(error) => {
                            motion.state = MediaState::Failed(error);
                            if self
                                .motion_playing
                                .as_ref()
                                .is_some_and(|(c, m)| *c == chat && *m == message)
                            {
                                self.motion_playing = None;
                            }
                        }
                    }
                }
            }
            Event::StickerAudio {
                chat,
                message,
                result,
            } => {
                let wanted = self
                    .sticker_audio_wanted
                    .as_ref()
                    .is_some_and(|(c, m)| *c == chat && *m == message);
                if wanted {
                    self.sticker_audio_wanted = None;
                }
                let modal_open = self
                    .sticker_view
                    .as_ref()
                    .and_then(|preview| preview.sound())
                    == Some((chat.as_str(), message.as_str()));
                if let Some(audio) = self.sticker_audio_mut(&chat, &message) {
                    match result {
                        Ok(path) => {
                            audio.path = Some(path.clone());
                            audio.state = MediaState::Idle;
                            if wanted && modal_open && !self.events_hidden {
                                self.play_sticker_audio_file(&message, &path);
                            }
                        }
                        Err(error) => {
                            audio.state = MediaState::Failed(error.clone());
                            if wanted && modal_open && !self.events_hidden {
                                self.toast_error(error);
                            }
                        }
                    }
                }
            }
            Event::Syncing(syncing) => {
                if self.syncing && !syncing {
                    self.toast("History loaded");
                }
                if live && !self.syncing && syncing {
                    self.announcer.say(
                        crate::announcer::Category::Status,
                        crate::i18n::gettext(self.locale, "Loading chat history"),
                    );
                }
                self.syncing = syncing;
                if !syncing {
                    self.sync_percent = None;
                }
            }
            Event::SyncProgress(percent) => self.sync_percent = Some(percent),
            Event::OlderFetched { chat, more, silent } => {
                let conversation = self.conversations.entry(chat).or_default();
                if silent {
                    // A background page is not an answer to a request the
                    // reader made: it must not clear the spinner of a
                    // request still in flight, and it must not count
                    // against the phone, or every successful prefetch would
                    // look like a miss and back off the next scroll.
                    //
                    // It does fill the archive with older messages, so a
                    // chat that had reached its start has not any more:
                    // without this, scrolling up asks the phone instead of
                    // reading what the page just filed, and the page stays
                    // out of sight until the chat is opened again.
                    conversation.complete = false;
                    return;
                }
                conversation.fetching_phone = false;
                conversation.phone_explicit = false;
                conversation.phone_exhausted = !more;
                conversation.phone_answered = Some(Instant::now());
                if conversation.phone_delivered {
                    conversation.phone_misses = 0;
                } else {
                    conversation.phone_misses = (conversation.phone_misses + 1).min(7);
                }
                conversation.phone_delivered = false;
                // Page the archive again after phone history arrives.
                conversation.complete = false;
            }
            Event::ReceiptsPrivacy { disabled } => self.account_receipts_off = disabled,
            Event::AccountPrivacy { values, failed } => {
                self.account_privacy.apply_fetch(values, failed);
                // The account value wins over the local switch: it is what
                // the phone and the other linked devices enforce.
                if let Some(choice) = self
                    .account_privacy
                    .get(crate::privacy::PrivacyKind::ReadReceipts)
                {
                    self.account_receipts_off = choice != crate::privacy::PrivacyChoice::Everyone;
                }
            }
            Event::AccountPrivacySaved { kind } => {
                // A confirmation nothing waits for belongs to an account
                // that has since been unlinked.
                if self.account_privacy.finish_set(kind)
                    && kind == crate::privacy::PrivacyKind::ReadReceipts
                {
                    self.account_receipts_off = self.account_privacy.get(kind)
                        != Some(crate::privacy::PrivacyChoice::Everyone);
                }
            }
            Event::AccountPrivacyFailed { kind } => self.account_privacy.fail_set(kind),
            Event::PinLimit(limit) => self.pin_limit = limit,
            Event::Receipts(receipts) => {
                // A late answer for a dialog that has since closed is stale.
                if live
                    && self.receipts_watch.as_ref().is_some_and(|(chat, message)| {
                        *chat == receipts.chat && *message == receipts.message
                    })
                {
                    self.message_receipts = Some(receipts);
                }
            }
            Event::ChatSoundPicked { chat, path } => {
                crate::notify::play_sound(crate::settings::NotificationSound::Custom(path.clone()));
                self.actions.push(Action::SetChatSound {
                    chat,
                    sound: Some(crate::settings::NotificationSound::Custom(path)),
                });
            }
            Event::DownloadFolderPicked(path) => {
                if live {
                    self.actions.push(Action::SetDownloadFolder(Some(path)));
                }
            }
            Event::WallpaperImagePicked(Ok(path)) => {
                // The copy may keep the earlier one's name: decode it anew.
                self.account_mut().settings.wallpaper_image = Some(path);
                self.account_mut().mark_settings_dirty();
                if live {
                    self.wallpaper_image.reload();
                }
            }
            Event::WallpaperImagePicked(Err(error)) => {
                let message = crate::i18n::gettext(self.locale, "Could not use this image");
                self.toast_error(format!("{message}: {error}"));
            }
            Event::NotificationSoundPicked { mention, path } => {
                if live {
                    crate::notify::play_sound(crate::settings::NotificationSound::Custom(
                        path.clone(),
                    ));
                    self.actions.push(Action::SetNotificationSound {
                        mention,
                        sound: crate::settings::NotificationSound::Custom(path),
                    });
                }
            }
            Event::InvitePreview { code, result } => {
                use crate::model::InviteState;
                if let Some(invite) = self.invite.as_mut().filter(|invite| invite.code == code) {
                    invite.state = match result {
                        Ok(info) => InviteState::Ready(info),
                        Err(error) => InviteState::Failed(error),
                    };
                }
            }
            Event::InviteJoined { code, result } => {
                if self
                    .invite
                    .as_ref()
                    .is_some_and(|invite| invite.code == code)
                {
                    match result {
                        Ok((id, pending)) => {
                            self.invite = None;
                            if live && self.dialog == Some(Dialog::JoinGroup) {
                                self.dialog = None;
                            }
                            if pending {
                                self.toast(
                                    "Request sent. An admin must approve it before you join.",
                                );
                            } else if live {
                                self.actions.push(Action::OpenChat(id));
                            }
                        }
                        Err(error) => {
                            if let Some(invite) = self.invite.as_mut() {
                                invite.state = crate::model::InviteState::Failed(error);
                            }
                        }
                    }
                }
            }
            Event::NewGroupPicture(result) => match result {
                Ok(path) => {
                    if let Some(draft) = self.new_group.as_mut() {
                        draft.picture = Some(path);
                    }
                }
                Err(_) if live => {
                    let said = crate::i18n::gettext(self.locale, "Could not use this picture.");
                    self.toast_error(said.into_owned());
                }
                Err(_) => {}
            },
            Event::GroupCreated { request, result } => self.group_created(request, result, live),
            Event::GroupInviteLink {
                chat,
                reset,
                result,
            } => self.group_invite_link(chat, reset, result, live),
            Event::GroupMembersAdded { chat, result } => {
                self.group_members_added(chat, result, live)
            }
            Event::GroupPermissionSaved { result, .. } => {
                if let Err(failure) = result
                    && live
                {
                    let said = failure.message(self.locale);
                    self.toast_error(said);
                }
            }
            Event::GroupMemberChanged {
                member,
                change,
                result,
                ..
            } => {
                if live {
                    match result {
                        Ok(()) => {
                            let name = self.display_name(&member);
                            let said =
                                crate::group_admin::changed_message(self.locale, change, &name);
                            self.toast(said);
                        }
                        Err(failure) => {
                            let said = failure.message(self.locale);
                            self.toast_error(said);
                        }
                    }
                }
            }
            Event::ContactFailed { request, error } => {
                if self.new_contact_request == Some(request) {
                    self.new_contact_request = None;
                    self.new_contact_dialog_request = None;
                    self.new_contact_pending = false;
                    if live {
                        self.toast_error(contact_failure_message(self.locale, &error));
                    }
                }
            }
            Event::ContactReady { request, id, name } => {
                if self.new_contact_request != Some(request) {
                    return;
                }
                let owned_by_dialog = self.new_contact_dialog_request.take() == Some(request);
                self.new_contact_request = None;
                self.new_contact_pending = false;
                if live {
                    if owned_by_dialog && matches!(self.dialog, Some(Dialog::NewContact)) {
                        self.dialog = None;
                    }
                    let name = name
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| crate::util::phone(&id));
                    self.actions.push(Action::StartChat {
                        id,
                        name,
                        dismiss_dialog: false,
                    });
                }
            }
            Event::Info(message) => self.toast(message),
            Event::ClipboardImage(result) => {
                self.handle_clipboard_image(result, write_clipboard_image);
            }
            Event::StickerPicture {
                path,
                width,
                height,
                transparent,
            } => {
                self.sticker_draft = Some(crate::model::StickerDraft {
                    source: path,
                    width,
                    height,
                    transparent,
                    crop: crate::model::StickerCrop::centered(width, height),
                    keep_transparent: transparent,
                    emojis: String::new(),
                });
                if live {
                    self.picker = None;
                    self.dialog = Some(Dialog::StickerMaker);
                }
            }
            Event::PicturePreviewReady { target, image } => {
                // A stable attachment id and this account's drafts prevent a late
                // preview from landing on another file or account's composer.
                let staged = if self.events_hidden {
                    None
                } else {
                    self.pending.iter_mut().find(|staged| staged.id == target)
                };
                let staged = staged.or_else(|| {
                    self.accounts[self.active]
                        .attachment_drafts
                        .values_mut()
                        .flat_map(|draft| &mut draft.pending)
                        .find(|staged| staged.id == target)
                });
                if let Some(staged) = staged
                    && matches!(staged.item, Pending::Picture { .. })
                {
                    staged.preview = Some(std::sync::Arc::new(
                        image.unwrap_or_else(egui::ColorImage::example),
                    ));
                }
            }

            Event::PictureInspected { target, result } => {
                // Only the picture still being waited for may open the cropper.
                // Anything else was cancelled or overtaken while its size was
                // being read, and opening on it would take the window off
                // whoever has it now.
                if self.picture_inspecting == Some(target) {
                    self.picture_inspecting = None;
                    match result {
                        Ok((width, height)) => {
                            // The attachment may have been removed while its
                            // size was being read, so it is found by name
                            // rather than by place.
                            let source = self.staged_at(target).and_then(|at| {
                                match &self.pending[at].item {
                                    Pending::File(path) => Some(path.clone()),
                                    Pending::Picture { .. } | Pending::Document(_) => None,
                                }
                            });
                            if let Some(path) = source {
                                self.picture_edit = Some(crate::model::PictureEdit::new(
                                    target,
                                    crate::model::PictureSource::File(path),
                                    width,
                                    height,
                                ));
                            }
                        }
                        Err(error) => self.toast_error(error),
                    }
                }
            }
            Event::PictureEdited { target, result } => {
                // The window is left alone: applying a crop takes the editor
                // with it, so an editor open here belongs to another picture
                // and closing it would throw away a crop nobody finished.
                match result {
                    // Applied only while that attachment is still staged. A
                    // result that arrives after its attachment was removed, or
                    // after another account took over the composer, is dropped
                    // rather than landing on whatever sits in its place now.
                    Ok(path) => match self.staged_at(target) {
                        Some(at) => {
                            self.pending[at].item = Pending::File(path);
                            self.pending[at].preview = None;
                            if let Some(origin) = self.picture_applying.remove(&target) {
                                self.picture_origins.insert(target, origin);
                            }
                        }
                        None => {
                            self.picture_applying.remove(&target);
                        }
                    },
                    Err(error) => {
                        self.picture_applying.remove(&target);
                        self.toast_error(error);
                    }
                }
            }
            Event::StickerPackPreview(result) => {
                self.sticker_preview_pending = false;
                match result {
                    Ok(preview) => self.sticker_preview = Some(preview),
                    Err(error) => {
                        if live && self.dialog == Some(Dialog::StickerPack) {
                            self.dialog = None;
                        }
                        self.toast_error(error);
                    }
                }
            }
            Event::UpdateChecked { result, manual } => {
                self.update_checking = false;
                match result {
                    Ok(Some(notice)) => {
                        let newly_discovered = self.notified_update_version.as_deref()
                            != Some(notice.version.as_str());
                        if self.update.as_ref() != Some(&notice) {
                            let headline = crate::i18n::gettext(
                                self.locale,
                                "WhatsappBro {version} is available",
                            )
                            .replace("{version}", &notice.version);
                            self.toast(headline.clone());
                            if newly_discovered {
                                self.notified_update_version = Some(notice.version.clone());
                                let waker = self.waker.clone();
                                crate::notify::show_update(
                                    headline,
                                    crate::i18n::gettext(self.locale, "Download update")
                                        .into_owned(),
                                    self.settings.message_sound.clone(),
                                    std::sync::Arc::clone(&self.update_notification_clicked),
                                    move || waker.wake(),
                                );
                            }
                        }
                        self.update = Some(notice);
                        if newly_discovered || manual {
                            self.show_update = true;
                            self.inspect_update();
                        }
                    }
                    Ok(None) => {
                        self.update = None;
                        if manual {
                            let message = crate::i18n::gettext(
                                self.locale,
                                "WhatsappBro {version} is up to date",
                            )
                            .replace("{version}", env!("CARGO_PKG_VERSION"));
                            self.toast(message);
                        }
                    }
                    Err(error) => {
                        if manual {
                            self.toast_error(
                                crate::i18n::gettext(
                                    self.locale,
                                    "Could not check for updates: {error}",
                                )
                                .replace("{error}", &error),
                            );
                        }
                    }
                }
            }
            Event::UpdateSupport(result) => {
                self.update_support = Some(result);
                self.update_inspecting = false;
                self.maybe_download_update();
            }
            Event::UpdateProgress { received, total } => {
                self.update_download =
                    crate::updates::DownloadState::Downloading { received, total };
            }
            Event::UpdateDownloaded(result) => {
                self.update_download = match result {
                    Ok(prepared) => crate::updates::DownloadState::Ready(prepared),
                    Err(error) => crate::updates::DownloadState::Failed(error),
                };
            }
            Event::UpdateInstalling(result) => match result {
                Ok(()) => self.actions.push(Action::Quit),
                Err(error) => self.update_download = crate::updates::DownloadState::Failed(error),
            },
            Event::SendRefused {
                chat,
                quoting,
                unsent,
                reason,
            } => self.send_refused(chat, quoting, unsent, reason),
            Event::GroupSaving { chat, saving } => {
                if saving {
                    self.group_saving.insert(chat);
                } else {
                    self.group_saving.remove(&chat);
                }
            }
            Event::TimerSaving { chat, saving } => {
                if saving {
                    self.timer_saving.insert(chat);
                } else {
                    self.timer_saving.remove(&chat);
                }
            }
            Event::Error(message) => {
                self.sticker_import_pending = false;
                // The worker sends the English catalog key. `gettext` only
                // accepts a static key, so unknown errors stay as the worker
                // wrote them.
                let shown = match message.as_str() {
                    "This chat already has three pinned messages" => crate::i18n::gettext(
                        self.locale,
                        "This chat already has three pinned messages",
                    )
                    .into_owned(),
                    crate::calls::GROUP_CALLS_NOT_ENABLED => crate::i18n::gettext(
                        self.locale,
                        "WhatsApp hasn't turned on group calls from a computer for your account yet. Ask someone in the group to call it, and answer here.",
                    )
                    .into_owned(),
                    crate::calls::CALL_LINKS_OFF => crate::i18n::gettext(
                        self.locale,
                        "WhatsappBro can't join group calls yet: open the link on your phone.",
                    )
                    .into_owned(),
                    "Connect to WhatsApp to change disappearing messages." => {
                        crate::i18n::gettext(
                            self.locale,
                            "Connect to WhatsApp to change disappearing messages.",
                        )
                        .into_owned()
                    }
                    "Could not change disappearing messages." => crate::i18n::gettext(
                        self.locale,
                        "Could not change disappearing messages.",
                    )
                    .into_owned(),
                    "Only admins can change disappearing messages." => crate::i18n::gettext(
                        self.locale,
                        "Only admins can change disappearing messages.",
                    )
                    .into_owned(),
                    _ => crate::blocking::localize_error(self.locale, message),
                };
                self.toast_error(shown);
            }
            Event::HistoryUnavailable { chat, error } => {
                // The replied message's own request, asked before this
                // answer came, failed: its wait ends, and the error alone is
                // said. Another request's answer leaves the wait as an empty
                // page does.
                let answer = live
                    && self
                        .pending_follow
                        .as_ref()
                        .is_some_and(|pending| pending.chat == chat && pending.asked);
                self.apply_backend_event(
                    Event::Messages {
                        chat,
                        messages: Vec::new(),
                        older: true,
                        complete: false,
                    },
                    live,
                );
                if answer {
                    self.pending_follow = None;
                }
                self.apply_backend_event(Event::Error(error), live);
            }
            Event::AccountRemoved => {}
            Event::ArchiveFailed { archived, failure } => {
                use crate::backend::ArchiveFailure;
                let message = match failure {
                    ArchiveFailure::Offline if archived => crate::i18n::gettext(
                        self.locale,
                        "Connect to WhatsApp to archive this chat",
                    ),
                    ArchiveFailure::Offline => crate::i18n::gettext(
                        self.locale,
                        "Connect to WhatsApp to unarchive this chat",
                    ),
                    ArchiveFailure::Read => {
                        crate::i18n::gettext(self.locale, "Could not read this chat. Try again")
                    }
                    ArchiveFailure::Sync if archived => crate::i18n::gettext(
                        self.locale,
                        "Could not confirm archiving on WhatsApp. Try again",
                    ),
                    ArchiveFailure::Sync => crate::i18n::gettext(
                        self.locale,
                        "Could not confirm unarchiving on WhatsApp. Try again",
                    ),
                    ArchiveFailure::Write => crate::i18n::gettext(
                        self.locale,
                        "WhatsApp updated this chat, but WhatsappBro could not save the change",
                    ),
                };
                self.toast_error(message);
            }
        }
        // A hidden account's events never touch the window's selection.
        if !self.events_hidden {
            self.prune_selection();
        }
    }

}
