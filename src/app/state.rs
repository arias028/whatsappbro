use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::*;
use crate::account::Account;
use crate::audio::{Player, Recorder};
use crate::backend::{Backend, Command, Event, LinkStatus, Refusal, Unsent, Waker};
use crate::i18n::Locale;
use crate::image_preview::PreviewState;
use crate::model::{
    AccountId, Action, Chat, ChatFilter, ChatId, ChatMedia, Contact, Content, Delivery, Dialog,
    Gif, GifError, GifPage, InfoPanel, InfoView, Label, Media, MediaState, Message, Page, PickerTab,
    Scroll, SidebarDisplayMode, StickerPack, StickerShelf, Toast, ToastKind,
};
use crate::nav::{History, Location};
use crate::paths::AppDirs;
use crate::settings::{AccountRoster, NotificationSound, Settings, ThemeChoice};
use crate::single_instance::{ControlCommand, Guard};
use crate::theme::{self, Palette};

impl App {
    pub(super) fn prune_selection(&mut self) {
        let Some((chat, ids)) = self.selection.clone() else {
            return;
        };
        let conversation = self.conversations.get(chat.as_str());
        let selectable = |id: &str| {
            conversation
                .and_then(|conversation| conversation.message(id))
                .is_some_and(|message| can_select(&message.content))
        };
        let ids: Vec<String> = ids.into_iter().filter(|id| selectable(id)).collect();
        let anchor_gone = self
            .selection_anchor
            .as_deref()
            .is_some_and(|id| !selectable(id));
        let base = self
            .sweep
            .as_ref()
            .filter(|sweep| sweep.chat == chat)
            .map(|sweep| {
                sweep
                    .base
                    .iter()
                    .filter(|id| selectable(id))
                    .cloned()
                    .collect::<Vec<_>>()
            });
        if anchor_gone {
            self.selection_anchor = ids.last().cloned();
        }
        if let (Some(base), Some(sweep)) = (base, self.sweep.as_mut()) {
            sweep.base = base;
        }
        self.selection = Some((chat, ids));
    }

    /// Puts the selected messages of `chat` back in chat order after one of
    /// them moved, so selection actions keep following the chat.
    pub(super) fn order_selection(&mut self, chat: &str) {
        let Some((selected, mut ids)) = self.selection.clone() else {
            return;
        };
        let Some(conversation) = self.conversations.get(chat).filter(|_| selected == chat) else {
            return;
        };
        ids.sort_by_key(|id| {
            conversation
                .messages
                .iter()
                .position(|message| message.id == *id)
        });
        self.selection = Some((selected, ids));
    }

    /// Updates one account's link state, discarding its drafts when it is unlinked.
    pub(super) fn handle_link(&mut self, status: LinkStatus, live: bool) {
        // Only a drop after being connected is news; the startup sequence
        // (Starting, Connecting, Connected) stays silent. An account that is
        // not on screen is never announced.
        if live
            && matches!(status, LinkStatus::Disconnected { .. })
            && matches!(self.link, LinkStatus::Connected)
        {
            self.announced_offline = true;
            self.announcer.say(
                crate::announcer::Category::Status,
                crate::i18n::gettext(self.locale, "Connection lost"),
            );
        } else if live
            && matches!(status, LinkStatus::Connecting | LinkStatus::Starting)
            && self.announced_offline
            && !self.announced_connecting
        {
            self.announced_connecting = true;
            self.announcer.say(
                crate::announcer::Category::Status,
                crate::i18n::gettext(self.locale, "Connecting"),
            );
        }
        match &status {
            LinkStatus::Connected => {
                for conversation in self.conversations.values_mut() {
                    for message in &mut conversation.messages {
                        if let Content::Poll { state, .. } = &mut message.content {
                            state.refresh_needed = true;
                            state.refreshing = false;
                        }
                    }
                }
                // The toast announces itself, which covers "Connected".
                // A retry passes through Connecting, so the episode flag counts too.
                if (live && self.announced_offline)
                    || matches!(self.link, LinkStatus::Disconnected { .. })
                {
                    self.toast("Back online");
                }
                if live {
                    self.announced_offline = false;
                    self.announced_connecting = false;
                    self.dialog = match self.dialog.take() {
                        Some(Dialog::PairWithPhone) => None,
                        other => other,
                    };
                }
                if let Some(open) = self.open_chat.clone() {
                    self.ensure_loaded(&open);
                }
            }
            LinkStatus::LoggedOut => {
                if live {
                    self.invalidate_composer_undo();
                }
                // Account-scoped lookup results are discarded by the worker.
                // End their UI requests too, so a later account can retry.
                self.new_contact_request = None;
                self.new_contact_dialog_request = None;
                self.new_contact_pending = false;
                let account = self.account().id.clone();
                self.poll_voting.clear();
                self.interactive_sending.clear();
                self.poll_creating = false;
                self.poll_draft = Default::default();
                self.notifications.clear_account(&account);
                self.chats.clear();
                self.conversations.clear();
                self.contacts.clear();
                self.avatars.clear();
                self.starred.clear();
                self.show_starred = false;
                self.stars.clear();
                self.pins.clear();
                self.chat_pins.clear();
                self.account_privacy = crate::privacy::Snapshot::default();
                self.blocklist = Default::default();
                self.account_receipts_off = false;
                // A change in flight belonged to that account. Its completion
                // is discarded, so nothing else would clear this.
                self.group_saving.clear();
                self.timer_saving.clear();
                self.open_chat = None;
                // Every recorded place named a chat of the account that just
                // went away, but only when that account is the one on screen.
                if !self.events_hidden {
                    self.nav_history.clear();
                    // So did the info panel's chat and its listing.
                    self.close_info();
                }
                // Unsent text belongs to the account that was unlinked.
                self.drafts.clear();
                self.draft_mentions.clear();
                self.attachment_drafts.clear();
                if live {
                    self.pending.clear();
                    self.pending_view_once = false;
                    self.reply_to = None;
                    self.composer.clear();
                    self.composer_mentions.clear();
                    // The viewer, its album and the thumbnails it cached belong
                    // to the account that left: close it and release the clip.
                    self.video.stop();
                    self.image_preview = None;
                    self.viewer_media.clear();
                    self.viewer_media_chat = None;
                    self.viewer_media_state.clear();
                }
                self.link = status;
                // The password guarded chats that are gone now; a forgotten
                // one is recovered exactly this way, once no number remains.
                if !self.any_linked() {
                    self.forget_app_lock();
                }
                self.toast_error("This device was unlinked from your phone");
                return;
            }
            LinkStatus::Failed(message) => self.toast_error(message.clone()),
            _ => {}
        }
        self.link = status;
    }

    pub(super) fn handle_chat_updated(&mut self, chat: Chat, live: bool) {
        // A hidden account's remembered chat is not being read: marking it
        // read would send receipts for messages nobody has seen.
        let remembered = self.open_chat.as_deref() == Some(chat.id.as_str());
        let is_open = live && remembered && self.chat_view();
        let mut chat = chat;
        if chat.unread == 0 {
            self.clear_chat_notifications(&chat.id);
            // Read on another device: the chat's next message may notify at once.
            if self.chat(&chat.id).is_some_and(|known| known.unread > 0) {
                self.reset_notification_throttle(&chat.id);
            }
        }
        if is_open
            && (!chat.locked || self.locked_folder_open())
            && chat.unread > 0
            && self.window_focused
            && !self.window_hidden
        {
            chat.unread = 0;
            chat.unread_mention = None;
            self.mark_read(&chat.id);
        }
        // Inside the authenticated folder the chat stays open; otherwise a
        // lock closes and clears everything it left behind.
        if chat.locked && !self.locked_folder_open() {
            self.hide_locked_chat(&chat.id);
        }
        // Leaving with "and archive" archives the chat once the phone agreed,
        // so this is where the open conversation closes, not before. Only a
        // chat that just became archived: a message arriving in one that was
        // already archived does not close it.
        if (is_open || (!live && remembered))
            && chat.archived
            && self.chat(&chat.id).is_none_or(|known| !known.archived)
        {
            if live {
                self.actions.push(Action::CloseChat);
            } else {
                self.open_chat = None;
            }
        }
        let newly_locked = chat.locked && self.chat(&chat.id).is_none_or(|known| !known.locked);
        let locked_id = chat.id.clone();
        match self.chats.iter_mut().find(|known| known.id == chat.id) {
            Some(existing) => *existing = chat,
            None => self.chats.push(chat),
        }
        self.chats
            .sort_by_key(|chat| std::cmp::Reverse(chat.last_activity));
        // The starred query hides locked chats. Drop the row now, before the
        // reload comes back, so the open panel does not keep painting it.
        if newly_locked {
            self.starred.retain(|entry| entry.message.chat != locked_id);
            self.reload_lists();
        }
    }

    /// Rechecks source-chat authorization for every retained private quote.
    pub(super) fn reply_source_visible(&self, target: &crate::model::ReplyTarget, destination: &str) -> bool {
        target.chat.is_none()
            || self
                .chat(target.source_chat(destination))
                .is_some_and(|chat| !chat.locked || self.locked_folder_open())
    }

    /// Resolves a quote preview only while its source chat is visible to the user.
    pub(crate) fn reply_preview(
        &self,
        target: &crate::model::ReplyTarget,
        destination: &str,
    ) -> Option<&Message> {
        let source = target.source_chat(destination);
        if !self.reply_source_visible(target, destination) {
            return None;
        }
        self.conversations.get(source)?.message(target)
    }

    pub(super) fn close_locked_folder(&mut self) {
        self.locked_folder = false;
        self.chat_lock_session = None;
        self.clear_chat_lock_entry();
        self.chat_lock_check.borrow_mut().take();
        if let Some(id) = self.open_chat.clone()
            && self.chat(&id).is_some_and(|chat| chat.locked)
        {
            self.hide_locked_chat(&id);
        }
        // A live call in a locked chat goes back behind the bar.
        self.hide_private_call();
        self.drop_locked_panel();
    }

    /// Takes a locked chat's info panel away once it may no longer be shown:
    /// lock authentication ended, or the chat was locked under its panel.
    /// The listing, the pictures' textures and the answer being waited for
    /// go with it.
    pub(super) fn drop_locked_panel(&mut self) {
        if self.info.is_some() && !self.info_media_allowed() {
            self.close_info();
        }
    }

    pub(super) fn clear_chat_lock_entry(&mut self) {
        self.chat_lock_entry.clear();
        self.chat_lock_confirm.clear();
        self.chat_lock_error = false;
    }

    pub(super) fn enter_locked_folder(&mut self) {
        self.chat_lock_session = self.settings.chat_lock_code_hash.clone();
        self.locked_folder = true;
        self.search.clear();
        self.search_hits.clear();
        self.chat_lock_check.borrow_mut().take();
        self.clear_chat_lock_entry();
        self.dialog = None;
        self.chat_filter = ChatFilter::All;
        self.show_archived = false;
        self.page = Page::Chats;
        self.sidebar_visible = true;
        // A locked chat's panel opened before this can be listed now.
        self.request_info_media_if_unloaded();
    }

    /// Empties a chat that stays listed. Search hits and anything pointing at
    /// one of its messages would otherwise refer to rows that are gone, and a
    /// pending edit would send `EditText` for a message that no longer exists.
    pub(super) fn handle_chat_cleared(&mut self, id: &str, through: i64, live: bool) {
        // A confirmation that is open for this chat is about messages that are
        // already gone: clearing again would take what arrived since.
        if matches!(&self.dialog, Some(Dialog::ConfirmClearChat(chat)) if chat == id) {
            self.dialog = None;
        }
        self.clear_chat_notifications(id);
        // Clearing a chat also removes its stored draft.
        self.drafts.remove(id);
        self.draft_mentions.remove(id);
        self.attachment_drafts.remove(id);
        self.search_hits
            .retain(|message| message.chat != id || message.timestamp > through);
        // Nothing earlier is left here, and the phone no longer has it either.
        let open = self.open_chat.as_deref() == Some(id);
        let editing = self.editing.clone();
        let reply = self.reply_to.clone();
        let reaction = self.reaction_target.clone();
        let (editing_gone, reply_gone, reaction_gone) = {
            let conversation = self.conversations.entry(id.to_owned()).or_default();
            conversation
                .messages
                .retain(|message| message.timestamp > through);
            conversation.requested = true;
            conversation.complete = true;
            conversation.phone_exhausted = true;
            conversation.loading_older = false;
            (
                editing
                    .as_ref()
                    .is_some_and(|edit| conversation.message(edit).is_none()),
                reply.as_ref().is_some_and(|reply| {
                    reply.source_chat(id) == id && conversation.message(&reply.id).is_none()
                }),
                reaction
                    .as_ref()
                    .is_some_and(|(_, target)| conversation.message(target).is_none()),
            )
        };
        if open && live {
            if editing_gone {
                self.editing = None;
                self.composer.clear();
                self.composer_mentions.clear();
            }
            if reply_gone {
                self.reply_to = None;
            }
            if reaction_gone {
                self.reaction_target = None;
                self.reaction_anchor = None;
                self.picker = None;
            }
        }
        // The album the viewer is browsing was built from the rows that just
        // went: ask for it again, so it offers what the chat still has.
        self.refresh_viewer_album(id);
    }

    /// The pack the sticker tab shows, when it still exists.
    pub fn selected_pack(&self) -> Option<&StickerPack> {
        let StickerShelf::Pack(dir) = &self.sticker_shelf else {
            return None;
        };
        self.sticker_packs.iter().find(|pack| pack.dir == *dir)
    }

    /// Whether the search pane is on screen: it belongs to the open chat and
    /// only the chat view shows it.
    pub fn chat_search_visible(&self) -> bool {
        self.chat_search_open && self.chat_view() && self.open_chat.is_some()
    }

    /// Opens the search pane beside the open chat, or focuses its field when
    /// it is already open.
    pub(super) fn open_chat_search(&mut self) {
        if self.open_chat.is_none() || !self.chat_view() {
            return;
        }
        // The pane takes the info panel's place beside the chat.
        self.close_info();
        if !self.chat_search_open {
            self.chat_search_open = true;
            self.chat_search_month = crate::util::today();
        }
        self.focus_chat_search = true;
        self.focus_search = false;
        self.focus_composer = false;
    }

    /// Whether the info panel is on screen: it sits beside the open chat and
    /// only the chat view shows it.
    pub fn info_visible(&self) -> bool {
        self.info.is_some() && self.chat_view() && self.open_chat.is_some()
    }

    /// Opens the info panel on a chat's overview, in the search pane's
    /// place. The listing is asked for once per chat shown; opening the
    /// same chat again only returns to the overview.
    pub(super) fn open_info(&mut self, chat: ChatId) {
        if self.open_chat.is_none() || !self.chat_view() {
            return;
        }
        self.close_chat_search();
        self.contact_edit = None;
        self.group_name_edit = None;
        self.group_description_edit = None;
        self.emoji_start = None;
        self.mention_start = None;
        if self.info.as_ref().is_none_or(|info| info.chat != chat) {
            // The listing asked for the chat shown before is not this
            // chat's: its answer is refused and nothing stays due, even
            // when this chat cannot be asked for yet.
            self.reset_info_media();
            self.info_members = None;
            self.info_invite = None;
            self.info = Some(InfoPanel {
                chat,
                view: InfoView::Overview,
            });
            self.request_info_media();
        } else if let Some(info) = self.info.as_mut() {
            info.view = InfoView::Overview;
            self.request_info_media_if_unloaded();
        }
    }

    /// Asks for the panel's listing when it may be listed and nothing is
    /// loaded, on its way or failed: the same panel opened again, or lock
    /// authentication opening the way for a locked chat's panel.
    pub(super) fn request_info_media_if_unloaded(&mut self) {
        if self.info.is_some()
            && self.info_media_allowed()
            && self.info_media.is_none()
            && !self.info_media_pending
            && !self.info_media_failed
        {
            self.request_info_media();
        }
    }

    pub(super) fn close_info(&mut self) {
        self.info = None;
        self.reset_info_media();
        self.info_members = None;
        self.info_invite = None;
        self.info_focus = None;
        self.contact_edit = None;
        self.group_name_edit = None;
        self.group_description_edit = None;
    }

    /// Drops the listing and invalidates the request still out for it: an
    /// answer on its way is for a chat the panel no longer shows.
    pub(super) fn reset_info_media(&mut self) {
        self.info_media = None;
        self.info_released.append(&mut self.info_uris);
        self.info_media_request += 1;
        self.info_media_pending = false;
        self.info_media_stale = false;
        self.info_media_failed = false;
    }

    /// The one place the open chat changes: the info panel belongs beside
    /// the chat it was opened over, and goes with it.
    pub(super) fn set_open_chat(&mut self, id: Option<ChatId>) {
        if self.open_chat != id {
            self.close_info();
        }
        self.open_chat = id;
    }

    /// Whether the panel may list its chat's media: a locked chat's stays
    /// in the locked folder, so a member's panel opened from an unlocked
    /// group shows who they are and nothing shared with them.
    pub fn info_media_allowed(&self) -> bool {
        self.info.as_ref().is_some_and(|info| {
            !self.chat(&info.chat).is_some_and(|chat| chat.locked) || self.locked_folder_open()
        })
    }

    pub(super) fn request_info_media(&mut self) {
        if !self.info_media_allowed() {
            return;
        }
        if let Some(info) = &self.info {
            self.info_media_request += 1;
            self.info_media_pending = true;
            self.info_media_failed = false;
            self.backend.send(Command::ListChatShared {
                chat: info.chat.clone(),
                request: self.info_media_request,
            });
        }
    }

    /// Keeps the panel's listing current after `chat` gained, changed or
    /// lost a message: one request at a time, and one more once it is in.
    pub(super) fn refresh_info_media(&mut self, chat: &str) {
        if self.info.as_ref().is_none_or(|info| info.chat != chat) || !self.info_media_allowed() {
            return;
        }
        if self.info_media_pending {
            self.info_media_stale = true;
        } else {
            self.request_info_media();
        }
    }

    /// Keeps a listing, with the texture name of each of its pictures, so
    /// the panel draws them under fixed names and frees them together when
    /// it closes. The pictures the last listing had and this one has not
    /// are freed on the panel's next frame.
    pub(crate) fn set_info_media(&mut self, media: ChatMedia) {
        let uris: Vec<String> = media
            .media
            .iter()
            .map(|row| crate::ui::info::thumbnail_uri(&row.chat, &row.id))
            .collect();
        let listed: HashSet<&str> = uris.iter().map(String::as_str).collect();
        // One dropped earlier and listed again before a frame stays.
        self.info_released
            .retain(|uri| !listed.contains(uri.as_str()));
        let dropped = self
            .info_uris
            .drain(..)
            .filter(|uri| !listed.contains(uri.as_str()));
        self.info_released.extend(dropped);
        self.info_textures.extend(uris.iter().cloned());
        self.info_uris = uris;
        self.info_media = Some(media);
    }

    pub(super) fn close_chat_search(&mut self) {
        self.chat_search_open = false;
        self.chat_search.clear();
        self.chat_search_hits.clear();
        self.chat_search_truncated = false;
        self.chat_search_pending = false;
        self.chat_search_selected = None;
        self.chat_search_day = None;
        self.chat_search_calendar = false;
        self.focus_chat_search = false;
    }

    /// The Unix-second range the day filter stands for, if a day is picked.
    pub(super) fn chat_search_range(&self) -> (Option<i64>, Option<i64>) {
        match self.chat_search_day.and_then(crate::util::day_bounds) {
            Some((from, until)) => (Some(from), Some(until)),
            None => (None, None),
        }
    }

    /// Whether `text` holds `needle` once both are normalized, remembering
    /// the normalized form so the next frame does not pay for it again.
    pub(super) fn text_matches(&self, text: &str, needle: &str) -> bool {
        self.cached_key(text, |key| key.contains(needle))
    }

    /// Whether a name finds `needle` as the whole text or word by word (see
    /// `util::search_matches`), sharing `text_matches`' cache.
    pub(super) fn name_matches(&self, name: &str, needle: &str) -> bool {
        self.cached_key(name, |key| crate::util::search_matches(key, needle))
    }

    pub(super) fn cached_key(&self, text: &str, hit: impl Fn(&str) -> bool) -> bool {
        if let Some(key) = self.search_keys.borrow().get(text) {
            return hit(key.as_str());
        }
        let key = crate::util::search_key(text);
        let found = hit(key.as_str());
        self.search_keys.borrow_mut().insert(text.to_owned(), key);
        found
    }

    /// Asks the archive to be scanned for the chat list's search text.
    pub(super) fn request_search(&mut self) {
        self.search_due = None;
        let query = self.search.trim().to_owned();
        if query.is_empty() || self.locked_folder_open() || self.secret_code_matched() {
            return;
        }
        self.backend.send(Command::SearchMessages { query });
    }

    /// Asks for the open chat's matches, for the query and day in force.
    pub(super) fn request_chat_search(&mut self) {
        self.chat_search_selected = None;
        let query = self.chat_search.trim().to_owned();
        let (from, until) = self.chat_search_range();
        let Some(chat) = self
            .open_chat
            .clone()
            .filter(|_| !query.is_empty() || from.is_some())
        else {
            self.chat_search_hits.clear();
            self.chat_search_truncated = false;
            self.chat_search_pending = false;
            return;
        };
        // The earlier matches stay listed until the answer replaces them, so
        // the list does not blink empty on every keystroke.
        self.chat_search_pending = true;
        self.backend.send(Command::SearchChatMessages {
            chat,
            query,
            from,
            until,
        });
    }

    /// Parks the open locked chat's draft before hiding its conversation and controls.
    pub(super) fn hide_locked_chat(&mut self, id: &str) {
        // A locked chat still exists, so its unsent text waits as a draft.
        // Text emptied in the composer clears the stored copy too. A hidden
        // account's composer text is already parked among its drafts.
        if self.events_hidden {
            self.leave_chat(id);
            return;
        }
        if self.open_chat.as_deref() == Some(id) {
            self.save_attachment_draft(id);
        }
        if self.open_chat.as_deref() == Some(id)
            && self.editing.is_none()
            && self.composer.is_empty()
        {
            self.store_draft(id, "");
        }
        if self.open_chat.as_deref() == Some(id)
            && self.editing.is_none()
            && !self.composer.is_empty()
            && !self.is_untouched_prefill(id, &self.composer)
        {
            let draft = std::mem::take(&mut self.composer);
            let mentions = std::mem::take(&mut self.composer_mentions);
            self.drafts.insert(id.to_owned(), draft);
            self.draft_mentions.insert(id.to_owned(), mentions);
            self.store_draft(
                id,
                self.drafts.get(id).map(String::as_str).unwrap_or_default(),
            );
        }
        self.prefilled = None;
        self.leave_chat(id);
    }

    /// Takes back a send the worker refused. Nothing typed or recorded is
    /// lost, and a refused reply is never sent again without its quote unless
    /// the user cancels the reply first.
    pub(super) fn send_refused(
        &mut self,
        chat: ChatId,
        quoting: Option<crate::model::ReplyTarget>,
        unsent: Unsent,
        reason: Refusal,
    ) {
        // A private reply quotes another chat, so its recovery needs the
        // destination chat to still exist.
        if quoting.as_ref().is_some_and(|target| target.chat.is_some())
            && self.chat(&chat).is_none()
        {
            return;
        }
        let open = !self.events_hidden && self.open_chat.as_deref() == Some(chat.as_str());
        // Re-arm the reply banner, unless the user has moved on to another
        // reply or an edit since.
        if let Some(target) = quoting.clone() {
            if open && self.reply_to.is_none() && self.editing.is_none() {
                self.reply_to = Some(target);
                self.focus_composer = true;
            } else if !open && target.chat.is_some() {
                // The private quote waits in the chat's draft, like a
                // refused attachment's reply.
                self.attachment_drafts
                    .entry(chat.clone())
                    .or_default()
                    .quoting
                    .get_or_insert(target);
            }
        }
        match unsent {
            Unsent::Text(text) => self.restore_text(&chat, text),
            // The dialog takes the spot back while its chat is on screen and
            // nothing has opened since. Otherwise the coordinates go to that
            // chat's composer or draft as text, like a refused message, so a
            // late refusal never replaces a newer dialog and is never lost.
            Unsent::Location {
                latitude,
                longitude,
            } => {
                let spot = crate::geo::Spot {
                    latitude,
                    longitude,
                }
                .text();
                if open && self.dialog.is_none() {
                    self.location_draft = spot;
                    self.dialog = Some(Dialog::SendLocation(chat));
                } else {
                    self.restore_text(&chat, spot);
                }
            }
            Unsent::Voice(samples) => {
                self.unsent_voice = Some((chat, samples));
                self.focus_composer = open;
            }
            Unsent::Files {
                paths,
                documents,
                view_once,
                caption,
            } => {
                let pending = if documents {
                    Pending::Document
                } else {
                    Pending::File
                };
                self.restore_attachments(&chat, paths.into_iter().map(pending), quoting, view_once);
                self.restore_text(&chat, caption.unwrap_or_default());
            }
            Unsent::Image {
                width,
                height,
                rgba,
                view_once,
                caption,
            } => {
                self.restore_attachments(
                    &chat,
                    [Pending::Picture {
                        width: width as usize,
                        height: height as usize,
                        rgba: std::sync::Arc::new(rgba),
                        texture: None,
                    }],
                    quoting,
                    view_once,
                );
                self.restore_text(&chat, caption.unwrap_or_default());
            }
            Unsent::Sticker | Unsent::Gif => {}
        }
        let message = match reason {
            Refusal::Blocked => {
                crate::i18n::gettext(self.locale, "Unblock this contact to send messages.")
            }
            Refusal::Offline => crate::i18n::gettext(
                self.locale,
                "Not sent: WhatsappBro is not connected to WhatsApp.",
            ),
            Refusal::QuoteUnavailable => crate::i18n::gettext(
                self.locale,
                "Not sent: the message you’re replying to isn’t available on this computer. Cancel the reply to send without a quote.",
            ),
            Refusal::UnsupportedViewOnce => crate::i18n::gettext(
                self.locale,
                "Not sent: view-once mode is available for one photo at a time.",
            ),
        };
        self.toast_error(message.into_owned());
    }

    /// Returns refused attachments to the live composer or their owning account's chat draft.
    pub(super) fn restore_attachments(
        &mut self,
        chat: &str,
        pending: impl IntoIterator<Item = Pending>,
        quoting: Option<crate::model::ReplyTarget>,
        view_once: bool,
    ) {
        if !self.events_hidden && self.open_chat.as_deref() == Some(chat) {
            let preserve_view_once = self.pending_view_once || view_once;
            for item in pending {
                self.stage(item);
            }
            // Recovery can merge with a newer draft. Keep the privacy choice;
            // send_pending refuses an unsupported combination until the user
            // removes the extra attachments or explicitly turns the option off.
            self.pending_view_once = preserve_view_once;
        } else if self.chat(chat).is_some() {
            // Named here as well, so the draft carries an identity back with
            // the attachment rather than handing out a new one later.
            let staged: Vec<Staged> = pending
                .into_iter()
                .map(|item| self.prepare_staged(item))
                .collect();
            let draft = self.attachment_drafts.entry(chat.to_owned()).or_default();
            draft.pending.extend(staged);
            draft.view_once |= view_once;
            if draft.quoting.is_none() {
                draft.quoting = quoting;
            }
        }
    }

    /// Returns refused text to its chat's composer, or to its stored draft
    /// when another chat is open. Text typed since the send is kept.
    pub(super) fn restore_text(&mut self, chat: &str, text: String) {
        if text.trim().is_empty() {
            return;
        }
        if !self.events_hidden && self.open_chat.as_deref() == Some(chat) {
            if self.composer.trim().is_empty() && self.editing.is_none() {
                self.composer = text;
                self.composer_mentions.clear();
                self.emoji_start = None;
                self.mention_start = None;
                self.focus_composer = true;
                self.store_draft(chat, &self.composer);
            }
        } else if self
            .drafts
            .get(chat)
            .is_none_or(|draft| draft.trim().is_empty())
        {
            self.store_draft(chat, &text);
            self.drafts.insert(chat.to_owned(), text);
        }
    }

    /// Mirrors a chat's draft into the encrypted archive, so unsent text
    /// survives a restart. An empty text clears the stored row.
    pub(super) fn store_draft(&self, chat: &str, text: &str) {
        self.backend.send(Command::SaveDraft {
            chat: chat.to_owned(),
            text: text.to_owned(),
        });
    }

    pub(super) fn motion_mut(&mut self, chat: &str, id: &str) -> Option<&mut crate::model::Motion> {
        match &mut self.conversations.get_mut(chat)?.message_mut(id)?.content {
            Content::Image { motion, .. } => motion.as_mut(),
            _ => None,
        }
    }

    pub(super) fn sticker_audio_mut(
        &mut self,
        chat: &str,
        id: &str,
    ) -> Option<&mut crate::model::StickerAudio> {
        match &mut self.conversations.get_mut(chat)?.message_mut(id)?.content {
            Content::Sticker { audio, .. } => audio.as_mut(),
            _ => None,
        }
    }

    pub(super) fn play_sticker_audio_file(&mut self, message: &str, path: &std::path::Path) {
        let key = crate::ui::conversation::sticker_audio_key(message);
        self.video.stop();
        self.voice_wanted = None;
        self.voice_chat = None;
        self.voice_clip_chat = None;
        self.player.set_speed(1.0);
        if let Err(error) = self.player.toggle(&key, path) {
            self.toast_error(error);
        }
    }

    /// Asks for the viewer's album again, anchored on what is on screen, so
    /// a message that arrives or is deleted while the viewer is open shows
    /// up there instead of waiting for the next open. Only for the account on
    /// screen: the viewer belongs to the window.
    pub(super) fn refresh_viewer_album(&mut self, chat: &str) {
        if self.events_hidden || self.viewer_media_chat.as_deref() != Some(chat) {
            return;
        }
        let around = self
            .image_preview
            .as_ref()
            .map(|preview| preview.message().to_owned());
        self.backend.send(Command::LoadChatMedia {
            chat: chat.to_owned(),
            around,
        });
    }

    /// Drops a message from the viewer's album and from its download
    /// state, for a message deleted while the viewer is open.
    pub(super) fn forget_viewer_item(&mut self, chat: &str, id: &str) {
        if self.events_hidden || self.viewer_media_chat.as_deref() != Some(chat) {
            return;
        }
        self.viewer_media.retain(|item| item.id != id);
        self.viewer_media_state.remove(id);
    }

    pub(super) fn handle_media(
        &mut self,
        chat: &str,
        id: &str,
        card: Option<usize>,
        result: Result<PathBuf, String>,
    ) {
        if card.is_none()
            && let Some(progress) = self.download_progress.get_mut(chat)
        {
            progress.remove(id);
            if progress.is_empty() {
                self.download_progress.remove(chat);
            }
        }
        // The info panel's listing keeps its own copy of the message, so a
        // picture without a preview stops being blank once its file is there.
        if let Ok(path) = &result
            && let Some(listing) = self
                .info_media
                .as_mut()
                .filter(|listing| listing.chat == chat)
            && let Some(row) = listing
                .media
                .iter_mut()
                .chain(listing.docs.iter_mut())
                .find(|row| row.id == id)
            && let Some(media) = row.content.media_at_mut(card)
        {
            media.path = Some(path.clone());
            media.state = MediaState::Idle;
        }
        // The album can hold a message the transcript has not paged in, so its
        // item, and the viewer's own download state, are updated from here,
        // before the transcript lookup below, which only the chat's own bubble
        // needs: a failure of an archived item has nowhere else to show. The
        // viewer belongs to the window, so only the account on screen reaches it.
        if card.is_none() && !self.events_hidden && self.viewer_media_chat.as_deref() == Some(chat)
        {
            match &result {
                Ok(path) => {
                    if let Some(item) = self
                        .viewer_media
                        .iter_mut()
                        .find(|item| item.id == id && item.card.is_none())
                    {
                        item.path = Some(path.clone());
                    }
                    // The viewer may be showing that item, waiting for its
                    // file: give it the file too, or it keeps offering the
                    // download it just did.
                    if let Some(preview) = &mut self.image_preview
                        && preview.message() == id
                        && preview.card().is_none()
                    {
                        preview.show_item(Some(path.clone()), id.to_owned());
                    }
                    self.viewer_media_state.remove(id);
                }
                Err(error) => {
                    self.viewer_media_state.insert(
                        id.to_owned(),
                        MediaState::Failed(download_notice(error.clone())),
                    );
                }
            }
        }
        // A carousel card's picture joins the album once it is downloaded.
        if card.is_some()
            && result.is_ok()
            && !self.events_hidden
            && self.viewer_media_chat.as_deref() == Some(chat)
            && self.image_preview.is_some()
        {
            self.refresh_viewer_album(chat);
        }
        let want_video = self
            .video_wanted
            .as_ref()
            .is_some_and(|(wanted_chat, wanted)| wanted_chat == chat && wanted == id);
        let want_voice = self
            .voice_wanted
            .as_ref()
            .is_some_and(|(wanted_chat, wanted, _)| wanted_chat == chat && wanted == id);
        let open = self.open_chat.as_deref() == Some(chat);
        // Playback waits belong to the account on screen.
        let want_video = want_video && !self.events_hidden;
        let want_voice = want_voice && !self.events_hidden;
        let applied = {
            let Some(message) = self
                .conversations
                .get_mut(chat)
                .and_then(|conversation| conversation.message_mut(id))
            else {
                return;
            };
            let Some(media) = message.content.media_at_mut(card) else {
                return;
            };
            match result {
                Ok(path) => {
                    media.path = Some(path.clone());
                    media.state = MediaState::Idle;
                    Ok(path)
                }
                Err(error) => {
                    log::warn!("attachment download failed; details are shown in the bubble");
                    media.state = MediaState::Failed(download_notice(error));
                    Err(())
                }
            }
        };
        match applied {
            Ok(path) => {
                if want_video {
                    self.video_wanted = None;
                    self.actions.push(Action::PlayVideo {
                        message: id.to_owned(),
                        path,
                    });
                } else if want_voice {
                    self.voice_wanted = None;
                    if open {
                        self.actions.push(Action::PlayVoice {
                            message: id.to_owned(),
                            path,
                        });
                    }
                }
            }
            Err(()) => {
                if want_voice {
                    self.voice_wanted = None;
                }
            }
        }
    }

    pub(super) fn ensure_loaded(&mut self, chat: &str) {
        let request = {
            let conversation = self.conversations.entry(chat.to_owned()).or_default();
            if conversation.requested {
                false
            } else {
                conversation.requested = true;
                true
            }
        };
        if request {
            self.backend.send(Command::LoadChat {
                chat: chat.to_owned(),
                before: None,
            });
            self.backend.send(Command::LoadPins(chat.to_owned()));
        }
    }

    pub fn load_older(&mut self, chat: &str, explicit: bool) {
        // The account's fields directly, so the window's scroll anchor can
        // change while its conversation is borrowed.
        let account = &mut self.accounts[self.active];
        let Some(conversation) = account.conversations.get_mut(chat) else {
            return;
        };
        if conversation.loading_older {
            return;
        }
        let Some(oldest) = conversation.messages.first() else {
            return;
        };
        if conversation.complete {
            self.fetch_older(chat, explicit);
            return;
        }
        conversation.loading_older = true;
        let before = (oldest.timestamp, oldest.id.clone());
        self.scroll_anchor = Some(oldest.id.clone());
        account.backend.send(Command::LoadChat {
            chat: chat.to_owned(),
            before: Some(before),
        });
    }

    /// Requests older phone history when available and outside the cooldown.
    /// `explicit` when the reader asked by scrolling to the top; automatic
    /// requests never report a silent phone.
    pub fn fetch_older(&mut self, chat: &str, explicit: bool) {
        let account = &mut self.accounts[self.active];
        let Some(conversation) = account.conversations.get_mut(chat) else {
            return;
        };
        if conversation.phone_exhausted {
            return;
        }
        if conversation.fetching_phone {
            if explicit && !conversation.phone_explicit {
                // The reader scrolled up while an automatic request waits:
                // the worker makes that request theirs instead of asking twice.
                conversation.phone_explicit = true;
                account.backend.send(Command::FetchOlder {
                    chat: chat.to_owned(),
                    explicit,
                });
            }
            return;
        }
        // Back off after empty responses. Only a connected phone can answer.
        if !matches!(account.link, LinkStatus::Connected) {
            return;
        }
        let cooldown =
            (PHONE_COOLDOWN * 2u32.pow(conversation.phone_misses)).min(Duration::from_secs(600));
        if conversation
            .phone_answered
            .is_some_and(|answered| answered.elapsed() < cooldown)
        {
            return;
        }
        conversation.fetching_phone = true;
        conversation.phone_explicit = explicit;
        self.scroll_anchor = conversation
            .messages
            .first()
            .map(|oldest| oldest.id.clone());
        account.backend.send(Command::FetchOlder {
            chat: chat.to_owned(),
            explicit,
        });
    }

    pub(super) fn mark_read(&mut self, chat: &str) {
        self.clear_chat_notifications(chat);
        self.reset_notification_throttle(chat);
        if let Some(known) = self.chat_mut(chat) {
            known.unread = 0;
            known.marked_unread = false;
            known.unread_mention = None;
        }
        // Clear local unread state regardless of receipt settings.
        self.backend.send(Command::MarkRead {
            chat: chat.to_owned(),
            receipts: self.account().settings.send_read_receipts,
        });
    }

    /// Reminds the reader about a chat with nothing pending. A chat that
    /// already counts unread messages keeps its number instead.
    pub(super) fn mark_unread(&mut self, chat: &str) {
        let Some(known) = self.chat_mut(chat) else {
            return;
        };
        if known.unread > 0 {
            return;
        }
        known.marked_unread = true;
        self.backend.send(Command::MarkUnread(chat.to_owned()));
    }

    /// Records where the window now is, for the back and forward buttons. The
    /// place is built only when it changed, so an idle frame allocates
    /// nothing.
    pub(super) fn record_location(&mut self) {
        if self
            .nav_history
            .is_current(&self.page, self.open_chat.as_deref())
        {
            return;
        }
        self.nav_history.visit(Location {
            page: self.page.clone(),
            chat: self.open_chat.clone(),
        });
    }

    /// Steps to the place visited before this one, as the mouse's back button
    /// does.
    pub(super) fn navigate_back(&mut self, ctx: &egui::Context) {
        // A place the window cannot show is forgotten by `show_location`, and
        // the step moves on to the one before it, so one press never lands on
        // a place that shows nothing. Each call takes a place off the stack,
        // so this ends at the oldest.
        while let Some(location) = self.nav_history.back() {
            if self.show_location(location, ctx) {
                break;
            }
        }
    }

    /// Steps forward again after a back step, as the mouse's forward button
    /// does.
    pub(super) fn navigate_forward(&mut self, ctx: &egui::Context) {
        while let Some(location) = self.nav_history.forward() {
            if self.show_location(location, ctx) {
                break;
            }
        }
    }

    /// Restores a place through the same actions the interface uses, so a
    /// draft is saved and a locked chat stays shut. Reports whether the window
    /// could show it; a place naming a chat it cannot open is forgotten.
    pub(super) fn show_location(&mut self, location: Location, ctx: &egui::Context) -> bool {
        let wanted = location.chat.clone();
        // The chat first: opening one lands on the chat list, and the page
        // below puts the reader back on the page the place recorded.
        if self.open_chat != location.chat {
            // A place whose chat is gone closes the current chat instead.
            match location.chat {
                Some(chat) if self.chat(&chat).is_some() => self.apply(Action::OpenChat(chat), ctx),
                _ => self.apply(Action::CloseChat, ctx),
            }
        }
        if self.page != location.page {
            self.apply(Action::Open(location.page), ctx);
        }
        // A chat that is gone, or locked outside its folder, cannot be opened.
        // Keeping its place would make every back step land on it again and
        // replace the forward history.
        if let Some(chat) = wanted
            && self.open_chat.as_deref() != Some(chat.as_str())
        {
            self.nav_history.forget(&chat);
            return false;
        }
        true
    }

    /// Cancels dialog-owned lookups while preserving shared-contact requests.
    pub(super) fn cancel_contact_dialog_request(&mut self) {
        if self.new_contact_dialog_request.take().is_some() {
            self.new_contact_request = None;
            self.new_contact_pending = false;
        }
    }

    /// Opens an eligible chat, parking the previous draft and restoring this chat's composer.
    pub(super) fn open_chat(&mut self, id: ChatId) {
        // Notifications and stale actions must not open a locked chat from
        // outside the authenticated folder.
        if self.chat(&id).is_some_and(|chat| chat.locked) && !self.locked_folder_open() {
            return;
        }
        if self.locked_folder && self.chat(&id).is_some_and(|chat| !chat.locked) {
            self.close_locked_folder();
            self.search.clear();
            self.search_hits.clear();
        }
        self.reset_notification_throttle(&id);
        if self.open_chat.as_deref() != Some(id.as_str()) {
            self.invalidate_composer_undo();
            self.reaction_target = None;
            self.reaction_anchor = None;
            self.reaction_from_list = false;
            // A menu asked for in the chat being left is not opened later.
            self.open_message_menu = None;
            self.composer_tools_open = false;
            self.emoji_jump = None;
            self.jump_highlight = None;
            if let Some(previous) = self.open_chat.take() {
                self.save_attachment_draft(&previous);
                let draft = std::mem::take(&mut self.composer);
                // Text a link brought, and the reader never changed, is not
                // their draft: the one they wrote stays theirs. An edit of it
                // is theirs, and is kept as any other text is.
                let untouched_prefill = self.is_untouched_prefill(&previous, &draft);
                self.prefilled = None;
                // Discard an unfinished edit instead of keeping it as a draft.
                if self.editing.take().is_some() || draft.trim().is_empty() {
                    self.drafts.remove(&previous);
                    self.draft_mentions.remove(&previous);
                    self.composer_mentions.clear();
                } else if !untouched_prefill {
                    self.drafts.insert(previous.clone(), draft);
                    let mentions = std::mem::take(&mut self.composer_mentions);
                    self.draft_mentions.insert(previous.clone(), mentions);
                }
                self.stop_composing(&previous);
                let draft = self.drafts.get(&previous).cloned().unwrap_or_default();
                self.store_draft(&previous, &draft);
            }
            self.selection = None;
            self.unread_divider =
                self.chat(&id)
                    .filter(|chat| chat.unread > 0)
                    .map(|chat| UnreadDivider {
                        chat: id.clone(),
                        count: chat.unread,
                        placed: false,
                    });
            self.open_draft_priority = self.parked_draft(&id);
            self.composer = self.drafts.remove(&id).unwrap_or_default();
            self.prefilled = None;
            self.composer_mentions = self.draft_mentions.remove(&id).unwrap_or_default();
            let attachments = self.attachment_drafts.remove(&id).unwrap_or_default();
            self.pending = attachments.pending;
            self.pending_view_once = attachments.view_once;
            // A search belongs to the chat it was typed in.
            self.close_chat_search();
            self.close_info();
            self.reply_to = attachments.quoting;
            self.editing = None;
            // A starred row's pending quote belongs to its own chat too.
            if self
                .reply_when_loaded
                .as_ref()
                .is_some_and(|(chat, _)| chat != &id)
            {
                self.reply_when_loaded = None;
            }
            // A run of voice messages belongs to the chat it started in.
            self.voice_chat = None;
            self.voice_wanted = None;
            // So does a replied message still loading.
            self.pending_follow = None;
            // A page request belongs to the chat it was pressed in.
            self.scroll_page = None;
            if let Some(conversation) = self.conversations.get_mut(&id) {
                conversation.key_scroll = None;
            }
        }
        self.emoji_start = None;
        self.mention_start = None;
        self.set_open_chat(Some(id.clone()));
        // The Calls and Muse AI tabs keep their list beside the chat; every
        // other page gives way to the chat list.
        if !matches!(self.page, Page::Calls | Page::Ai) {
            self.page = Page::Chats;
        }
        self.scroll_to_bottom = true;
        self.at_bottom = true;
        self.focus_composer = true;
        self.ensure_loaded(&id);
        // Read again on every open: a pin that expired while the chat was
        // closed leaves the line under the header.
        self.backend.send(Command::LoadPins(id.clone()));
        if self
            .conversations
            .get(&id)
            .is_some_and(|conversation| conversation.complete && conversation.messages.is_empty())
        {
            self.fetch_older(&id, false);
        }
        if self
            .chat(&id)
            .is_some_and(|chat| chat.unread > 0 || chat.marked_unread)
        {
            self.mark_read(&id);
        }
        if self.settings.last_chat.as_deref() != Some(id.as_str()) {
            self.settings.last_chat = Some(id.clone());
            self.mark_settings_dirty();
        }
        if self.account().settings.last_chat.as_deref() != Some(id.as_str()) {
            self.account_mut().settings.last_chat = Some(id);
            self.account_mut().mark_settings_dirty();
        }
    }

    /// Returns keyboard focus to the open conversation when no search or
    /// overlay is active.
    pub(super) fn refocus_composer(&mut self, ctx: &egui::Context) {
        let search_focused = ctx.memory(|memory| memory.has_focus(egui::Id::new("chat-search")));
        if self.chat_view()
            && self.dialog.is_none()
            && self.picker.is_none()
            && self.reaction_target.is_none()
            && self.recording.is_none()
            && self.open_chat.is_some()
            && self.search.trim().is_empty()
            && !self.focus_search
            && !search_focused
            // A reader in the message list stays there: coming back to the
            // window (Alt+Tab, a screen reader dialog) must not lose their
            // place. Still last frame's value here.
            && !self.messages_focused
        {
            self.focus_composer = true;
        }
    }

    /// The most recent own text message in the open chat, for Arrow-Up
    /// editing. Non-text and revoked messages cannot be edited and are
    /// skipped.
    pub(crate) fn previous_own_editable(&self) -> Option<String> {
        let conversation = self.conversations.get(self.open_chat.as_deref()?)?;
        conversation
            .messages
            .iter()
            .rev()
            .find(|message| self.can_edit(message))
            .map(|message| message.id.clone())
    }

    /// Asks for a preview of the composer's link once its text has rested
    /// for [`PREVIEW_PAUSE`] at egui time `now`, and drops the card when the
    /// link is gone. Returns how long until the pause ends, for a repaint
    /// then, while one is running.
    pub(crate) fn watch_link_preview(&mut self, now: f64) -> Option<Duration> {
        let unchanged = self
            .preview_seen
            .as_ref()
            .is_some_and(|(account, chat, text)| {
                *account == self.account().id && *chat == self.open_chat && *text == self.composer
            })
            && self.preview_staged == !self.pending.is_empty();
        if !unchanged {
            self.preview_staged = !self.pending.is_empty();
            self.preview_seen = Some((
                self.account().id.clone(),
                self.open_chat.clone(),
                self.composer.clone(),
            ));
            self.preview_typed_at = Some(now);
        }
        let waited = now - self.preview_typed_at?;
        if waited < PREVIEW_PAUSE {
            return Some(Duration::from_secs_f64(PREVIEW_PAUSE - waited));
        }
        self.preview_typed_at = None;
        let link = self
            .open_chat
            .clone()
            .filter(|chat| {
                self.editing.is_none()
                    && !self.link_previews_disabled
                    && self.chat(chat).is_some_and(Chat::can_send)
            })
            .zip(composer_link(&self.composer));
        let Some((chat, url)) = link else {
            // No link, or none to preview: no card, and a dismissed one is
            // forgotten with its text.
            self.composer_preview = None;
            return None;
        };
        if !self.pending.is_empty() {
            // A caption never gets a card, but a dismissed or finished one
            // is kept for its link; only a fetch still running is dropped,
            // to be asked for again once the attachments are gone.
            if self
                .composer_preview
                .as_ref()
                .is_some_and(|preview| preview.state == LinkPreviewState::Loading)
            {
                self.composer_preview = None;
            }
            return None;
        }
        let account = self.account().id.clone();
        if self.composer_preview.as_ref().is_some_and(|preview| {
            preview.account == account && preview.chat == chat && preview.url == url
        }) {
            return None;
        }
        self.composer_preview = Some(ComposerPreview {
            account,
            chat,
            url: url.clone(),
            state: LinkPreviewState::Loading,
        });
        self.backend.send(Command::FetchLinkPreview { url });
        None
    }

    /// The composer's preview while it belongs to `text` in `chat` of the
    /// account on screen, and previews may be shown.
    pub(super) fn preview_for(&self, chat: &str, text: &str) -> Option<&ComposerPreview> {
        if self.link_previews_disabled || self.editing.is_some() || !self.pending.is_empty() {
            return None;
        }
        let url = composer_link(text)?;
        self.composer_preview.as_ref().filter(|preview| {
            preview.account == self.account().id && preview.chat == chat && preview.url == url
        })
    }

    /// The card above the open chat's composer, whatever its state.
    pub(crate) fn shown_preview(&self) -> Option<&ComposerPreview> {
        self.preview_for(self.open_chat.as_deref()?, &self.composer)
    }

    /// The preview a message sent from the composer now would carry.
    pub fn current_preview(&self) -> Option<&crate::model::ComposedPreview> {
        self.shown_preview()?.ready()
    }

    /// Files a fetched preview with the request it answers. A hidden
    /// account's answer is not for the window's composer, and a phone that
    /// turned previews off since gets none.
    pub(crate) fn link_preview_arrived(
        &mut self,
        url: String,
        preview: Option<crate::model::ComposedPreview>,
    ) {
        if self.events_hidden || self.link_previews_disabled {
            // An answer dropped for being hidden must not leave its card
            // loading: forget it and the text seen, so the pause runs and
            // asks again on return.
            if self.events_hidden {
                // `account()` is the answer's own account while hidden; the
                // composer state may be another account's.
                let origin = self.account().id.clone();
                if self.composer_preview.as_ref().is_some_and(|asked| {
                    asked.account == origin
                        && asked.url == url
                        && asked.state == LinkPreviewState::Loading
                }) {
                    self.composer_preview = None;
                }
                if self
                    .preview_seen
                    .as_ref()
                    .is_some_and(|seen| seen.0 == origin)
                {
                    self.preview_seen = None;
                }
            }
            return;
        }
        let account = self.account().id.clone();
        if let Some(asked) = self.composer_preview.as_mut().filter(|asked| {
            asked.account == account && asked.url == url && asked.state == LinkPreviewState::Loading
        }) {
            asked.state = match preview {
                Some(preview) => LinkPreviewState::Ready(preview),
                // Nothing usable: no card, and no asking again.
                None => LinkPreviewState::Dismissed,
            };
        }
    }

    /// Updates typing state after composer changes.
    pub fn note_keystroke(&mut self) {
        self.last_keystroke = Some(Instant::now());
        if !self.composing
            && self.account().settings.send_typing
            && let Some(chat) = self.open_chat.clone()
        {
            self.composing = true;
            self.backend.send(Command::Composing {
                chat,
                composing: true,
            });
        }
    }

    pub(super) fn stop_composing(&mut self, chat: &str) {
        if self.composing {
            self.composing = false;
            self.backend.send(Command::Composing {
                chat: chat.to_owned(),
                composing: false,
            });
        }
        self.last_keystroke = None;
    }

    /// Scrolls the open chat to its true bottom, below the newest message
    /// and anything drawn under it, such as the typing bubble, exactly as
    /// the return-to-bottom button's click does (`Action::ScrollToBottom`):
    /// the button is out of reach of the keys and of a screen reader, so the
    /// list's cursor landing on the newest message does it instead. Short of
    /// it, the button would stay drawn over that message, and new messages
    /// would not be followed.
    pub(super) fn scroll_to_newest(&mut self) {
        self.scroll_to_bottom = true;
        self.scroll_to_bottom_forced = true;
        self.cursor_followed = self
            .open_chat
            .clone()
            .and_then(|chat| Some((chat.clone(), self.message_cursor.get(&chat)?.clone())));
    }

    /// Whether the open chat's message list stands on its newest message,
    /// as the list resolves its cursor: one naming no loaded message stands
    /// there too.
    pub(super) fn cursor_on_newest(&self) -> bool {
        let Some(chat) = self.open_chat.as_ref() else {
            return false;
        };
        let Some(conversation) = self.conversations.get(chat) else {
            return false;
        };
        let messages = &conversation.messages;
        // The newest row, which may be an album of several messages.
        let starts = crate::ui::conversation::row_starts(messages, self.selecting_in(chat));
        let Some(&newest) = starts.last() else {
            return false;
        };
        self.message_cursor.get(chat).is_none_or(|id| {
            messages
                .iter()
                .position(|message| &message.id == id)
                .is_none_or(|index| index >= newest)
        })
    }

    /// Whether messages are being selected in `chat`, which draws an album's
    /// items each in a row of its own.
    pub fn selecting_in(&self, chat: &str) -> bool {
        self.selection
            .as_ref()
            .is_some_and(|(selected, _)| selected == chat)
    }

    /// Keeps following outgoing messages only when the reader was already at
    /// the newest edge. Sending from older history must not lose their place.
    pub(super) fn follow_outgoing(&mut self) {
        self.follow_sent_chat();
        if self.at_bottom {
            self.scroll_to_bottom = true;
        }
    }

    /// Asks the chat list to follow a sent message's chat to the top. The list
    /// goes only if it was near the top already: a reader working down through
    /// older chats keeps their place.
    pub(super) fn follow_sent_chat(&mut self) {
        if !self.favorites_order() {
            self.scroll_chats_to_top = true;
        }
    }

    /// Sends the spot the dialog read. A refusal brings the dialog back with
    /// the spot in it, since the composer cannot hold one.
    pub(super) fn send_location(
        &mut self,
        chat: ChatId,
        latitude: f64,
        longitude: f64,
        quoting: Option<crate::model::ReplyTarget>,
    ) {
        self.backend.send(Command::SendLocation {
            chat,
            latitude,
            longitude,
            quoting,
        });
        self.follow_outgoing();
    }

    /// Dispatches composed text with its explicit quote target and restores it on refusal.
    pub(super) fn send_text(
        &mut self,
        chat: ChatId,
        text: String,
        quoting: Option<crate::model::ReplyTarget>,
    ) {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        if self.picker == Some(PickerTab::Emoji) {
            self.picker = None;
        }
        // Only a preview ready for this very text goes with it; one still
        // loading is not waited for.
        let preview = self
            .preview_for(&chat, &text)
            .and_then(ComposerPreview::ready)
            .cloned();
        // Whatever is typed next is watched afresh, the same link included.
        self.composer_preview = None;
        self.preview_seen = None;
        let (text, mentions) = self.encode_composer_mentions(&chat, text);
        let mention_everyone = self.chat(&chat).is_some_and(Chat::can_mention_everyone)
            && crate::mentions::has_everyone_token(&text);
        self.emoji_start = None;
        self.mention_start = None;
        self.stop_composing(&chat);
        if let Some(id) = self.editing.take() {
            if let Some(message) = self
                .conversations
                .get_mut(&chat)
                .and_then(|conversation| conversation.message_mut(&id))
            {
                message.content = Content::text(text.clone());
                message.edited = true;
                message.mentions = mention_refs(&mentions);
                if mention_everyone {
                    crate::mentions::push_everyone(&mut message.mentions);
                }
            }
            self.backend.send(Command::EditText {
                chat,
                id,
                text,
                mentions,
            });
            return;
        }
        // The text is on its way, so there is nothing left to restore.
        self.store_draft(&chat, "");
        self.backend.send(Command::SendText {
            chat,
            text,
            quoting,
            mentions,
            preview,
        });
        self.follow_outgoing();
    }

    /// Snapshots selected mentions before the view queues an attachment send.
    pub(crate) fn composer_mentions(&self) -> Vec<ComposerMention> {
        self.composer_mentions.clone()
    }

    /// Replaces selected display-name mentions with WhatsApp's `@user`
    /// tokens and returns the JIDs for message context.
    pub(super) fn encode_composer_mentions(&mut self, chat: &str, mut text: String) -> (String, Vec<String>) {
        let participants = self
            .chat(chat)
            .map(|chat| chat.participants.clone())
            .unwrap_or_default();
        let selected = std::mem::take(&mut self.composer_mentions);
        let mut mentions = Vec::new();
        for mention in selected {
            if !participants.iter().any(|id| id == &mention.id) {
                continue;
            }
            let Some(user) = mention.id.split('@').next().filter(|user| !user.is_empty()) else {
                continue;
            };
            let shown = format!("@{}", mention.name);
            if let Some(at) = find_named_mention(&text, &shown) {
                text.replace_range(at..at + shown.len(), &format!("@{user}"));
                if !mentions.iter().any(|id| id == &mention.id) {
                    mentions.push(mention.id);
                }
            }
        }
        // Preserve mentions in an edited draft that already contains wire
        // tokens, even when it did not originate in this composer session.
        for id in participants {
            let Some(user) = id.split('@').next().filter(|user| !user.is_empty()) else {
                continue;
            };
            if contains_mention_token(&text, user) && !mentions.iter().any(|known| known == &id) {
                mentions.push(id);
            }
        }
        // A localized word is only a way to type the mention. The body that
        // goes out, and the bubble, keep the visible `@all` token. When this
        // chat cannot mention everyone, the typed word stays ordinary text.
        if self.chat(chat).is_some_and(Chat::can_mention_everyone) {
            let alias = crate::mentions::everyone_alias(self.locale);
            crate::mentions::rewrite_alias(&mut text, &alias);
        }
        (text, mentions)
    }

    /// Parks staged attachments, and the reply they carry, before leaving a
    /// chat or account. A reply without attachments is not kept, as before,
    /// except a private reply: its quote comes from a group and cannot be
    /// picked again in this chat.
    pub(super) fn save_attachment_draft(&mut self, chat: &str) {
        let private = self
            .reply_to
            .as_ref()
            .is_some_and(|target| target.chat.is_some());
        if self.pending.is_empty() && !private {
            self.attachment_drafts.remove(chat);
        } else {
            let draft = AttachmentDraft {
                pending: std::mem::take(&mut self.pending),
                view_once: self.pending_view_once,
                quoting: self.reply_to.take(),
            };
            self.attachment_drafts.insert(chat.to_owned(), draft);
        }
        self.pending_view_once = false;
    }

    /// Adds files to the open chat's composer.
    pub(super) fn stage_files(&mut self, paths: Vec<PathBuf>) {
        self.stage_all(paths.into_iter().map(Pending::File));
    }

    /// Adds files to the open chat's composer to go as documents.
    pub(super) fn stage_documents(&mut self, paths: Vec<PathBuf>) {
        self.stage_all(paths.into_iter().map(Pending::Document));
    }

    pub(super) fn stage_all(&mut self, items: impl IntoIterator<Item = Pending>) {
        if self.open_chat.is_none() {
            self.toast_error("Open a chat first");
            return;
        }
        for item in items {
            self.stage(item);
        }
        self.focus_composer = true;
    }

    /// Sends pending files, attaching the caption to the first.
    pub(super) fn send_pending(
        &mut self,
        account: AccountId,
        chat: ChatId,
        caption: String,
        selected: Vec<ComposerMention>,
    ) {
        // A queued action cannot consume another chat's or account's draft.
        let active = self.account().id.clone();
        let Some(target) = self.accounts.iter_mut().find(|known| known.id == account) else {
            return;
        };
        if account != active || target.open_chat.as_deref() != Some(chat.as_str()) {
            if target
                .attachment_drafts
                .get(&chat)
                .is_some_and(|draft| !draft.pending.is_empty())
                && !caption.trim().is_empty()
                && target
                    .drafts
                    .get(&chat)
                    .is_none_or(|text| text.trim().is_empty())
            {
                target.backend.send(Command::SaveDraft {
                    chat: chat.clone(),
                    text: caption.clone(),
                });
                target.drafts.insert(chat.clone(), caption);
                target.draft_mentions.insert(chat, selected);
            }
            return;
        }
        if self.pending.is_empty() {
            return;
        }
        if self.pending_view_once && !self.pending_supports_view_once() {
            let restore_mentions = self.composer.trim().is_empty() && self.editing.is_none();
            self.restore_text(&chat, caption);
            if restore_mentions {
                self.composer_mentions = selected;
            }
            self.toast_error(
                crate::i18n::gettext(
                    self.locale,
                    "Not sent: view-once mode is available for one photo at a time.",
                )
                .into_owned(),
            );
            return;
        }
        let view_once = self.pending_view_once;
        self.pending_view_once = false;
        self.drafts.remove(&chat);
        self.draft_mentions.remove(&chat);
        self.store_draft(&chat, "");
        self.composer_mentions = selected;
        // The reply travels with the first attachment, like the caption.
        let mut quoting = self.reply_to.take();
        let caption = caption.trim().to_owned();
        let (caption, mentions) = self.encode_composer_mentions(&chat, caption);
        let caption = Some(caption).filter(|text| !text.is_empty());
        let mut caption = caption;
        let mut mentions = mentions;
        self.emoji_start = None;
        self.mention_start = None;
        // Everything goes in the order it was staged, files in runs of one
        // kind; a picture between files splits the run around it.
        enum Send {
            Picture {
                width: u32,
                height: u32,
                rgba: Vec<u8>,
            },
            Files {
                documents: bool,
                paths: Vec<PathBuf>,
            },
        }
        let mut sends: Vec<Send> = Vec::new();
        for staged in std::mem::take(&mut self.pending) {
            let (documents, path) = match staged.item {
                Pending::Picture {
                    width,
                    height,
                    rgba,
                    ..
                } => {
                    sends.push(Send::Picture {
                        width: width as u32,
                        height: height as u32,
                        rgba: std::sync::Arc::try_unwrap(rgba).unwrap_or_else(|arc| (*arc).clone()),
                    });
                    continue;
                }
                Pending::File(path) => (false, path),
                Pending::Document(path) => (true, path),
            };
            match sends.last_mut() {
                Some(Send::Files {
                    documents: kind,
                    paths,
                }) if *kind == documents => paths.push(path),
                _ => sends.push(Send::Files {
                    documents,
                    paths: vec![path],
                }),
            }
        }
        for send in sends {
            let chat = chat.clone();
            let caption = caption.take();
            let mentions = std::mem::take(&mut mentions);
            let quoting = quoting.take();
            self.backend.send(match send {
                Send::Picture {
                    width,
                    height,
                    rgba,
                } => Command::SendImage {
                    chat,
                    width,
                    height,
                    rgba,
                    view_once,
                    caption,
                    mentions,
                    quoting,
                },
                Send::Files { documents, paths } => Command::SendFiles {
                    chat,
                    paths,
                    documents,
                    view_once,
                    caption,
                    mentions,
                    quoting,
                },
            });
        }
        // Everything staged has gone, so nothing is remembered about it.
        self.forget_unstaged_pictures();
        self.follow_outgoing();
    }

    #[allow(dead_code)]
    pub(super) fn send_files(&mut self, paths: Vec<PathBuf>) {
        let Some(chat) = self.open_chat.clone() else {
            self.toast_error("Open a chat first");
            return;
        };
        if paths.is_empty() {
            return;
        }
        self.toast(format!(
            "Sending {} file{}…",
            paths.len(),
            if paths.len() == 1 { "" } else { "s" }
        ));
        self.backend.send(Command::SendFiles {
            chat,
            paths,
            documents: false,
            view_once: false,
            caption: None,
            mentions: Vec::new(),
            quoting: None,
        });
        self.follow_outgoing();
    }

}
