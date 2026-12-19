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
    pub fn is_connected(&self) -> bool {
        self.link.is_connected()
    }

    /// How the chat list is drawn right now. Hiding it leaves a column of
    /// avatars with unread badges.
    pub fn sidebar_mode(&self) -> SidebarDisplayMode {
        if self.sidebar_visible {
            SidebarDisplayMode::Expanded
        } else {
            SidebarDisplayMode::CollapsedIconsOnly
        }
    }

    /// Whether the device has linked data, including while offline.
    pub fn is_linked(&self) -> bool {
        matches!(
            self.link,
            LinkStatus::Connected | LinkStatus::Connecting | LinkStatus::Disconnected { .. }
        ) || (!self.chats.is_empty() && !matches!(self.link, LinkStatus::LoggedOut))
    }

    pub fn chat(&self, id: &str) -> Option<&Chat> {
        self.chats.iter().find(|chat| chat.id == id)
    }

    /// The speed voice messages play at in `chat`: its own, else the one in
    /// Settings.
    pub fn voice_speed_in(&self, chat: Option<&str>) -> f32 {
        chat.and_then(|chat| self.chat(chat))
            .and_then(|chat| chat.voice_speed)
            .unwrap_or(self.settings.voice_speed)
    }

    pub fn chat_mut(&mut self, id: &str) -> Option<&mut Chat> {
        self.chats.iter_mut().find(|chat| chat.id == id)
    }

    /// Drops every trace of a chat that no longer exists. Unlike hiding a
    /// locked chat this discards the draft, because there is nothing left to
    /// send it to, and it clears `last_chat` so a restart does not reopen it.
    pub(super) fn forget_chat(&mut self, id: &str) {
        self.leave_chat(id);
        self.chats.retain(|chat| chat.id != id);
        self.conversations.remove(id);
        // The recorded places belong to the account on screen, and chat ids
        // repeat across accounts.
        if !self.events_hidden {
            self.nav_history.forget(id);
        }
        self.drafts.remove(id);
        self.draft_mentions.remove(id);
        self.attachment_drafts.remove(id);
        self.typing.remove(id);
        self.unread_kept.remove(id);
        if self.scroll_chat_into_view.as_deref() == Some(id) {
            self.scroll_chat_into_view = None;
        }
        if self.settings.last_chat.as_deref() == Some(id) {
            self.settings.last_chat = None;
        }
        if self.account().settings.last_chat.as_deref() == Some(id) {
            self.account_mut().settings.last_chat = None;
            self.account_mut().mark_settings_dirty();
        }
    }

    /// Takes everything on screen away from a chat the user can no longer
    /// reach, whether it was locked or deleted: its notifications, search
    /// hits and dialogs, and, when it is open, the conversation with its
    /// composer, recording and playback. Keeping a draft is up to the caller.
    pub(super) fn leave_chat(&mut self, id: &str) {
        if !self.events_hidden && self.open_chat.as_deref() == Some(id) {
            self.invalidate_composer_undo();
        }
        self.clear_chat_notifications(id);
        self.search_hits.retain(|message| message.chat != id);
        // A locked or deleted chat keeps none of its pinned words on screen.
        self.pins.remove(id);
        self.chat_pins.remove(id);
        if self.events_hidden {
            if self.open_chat.as_deref() == Some(id) {
                self.open_chat = None;
            }
            return;
        }
        if self.info.as_ref().is_some_and(|info| info.chat == id) {
            self.close_info();
        }
        if self.image_preview.as_ref().map(PreviewState::chat) == Some(id) {
            self.image_preview = None;
        }
        if matches!(
            &self.dialog,
            Some(
                Dialog::CreatePoll(chat)
                    | Dialog::SendLocation(chat)
                    | Dialog::ConfirmDeleteChat(chat)
                    | Dialog::ConfirmClearChat(chat)
            ) if chat == id
        ) || matches!(
            &self.dialog,
            Some(Dialog::Forward { chat, .. } | Dialog::ConfirmDeleteMessage { chat, .. } | Dialog::ConfirmDeleteSelection { chat, .. })
                if chat == id
        ) {
            self.dialog = None;
            self.poll_creating = false;
        }
        if self.open_chat.as_deref() == Some(id) {
            self.stop_composing(id);
            self.set_open_chat(None);
            self.composer.clear();
            self.composer_mentions.clear();
            self.pending.clear();
            self.pending_view_once = false;
            self.forget_unstaged_pictures();
            self.reply_to = None;
            self.editing = None;
            self.picker = None;
            self.reaction_target = None;
            self.reaction_anchor = None;
            self.emoji_start = None;
            self.mention_start = None;
            self.emoji_jump = None;
            self.dialog = None;
            self.recording = None;
            self.player.stop();
        }
    }

    /// Whether the main pane can show the open chat: on the chat list's
    /// page, and on the Calls or Muse AI tabs beside their lists.
    pub fn chat_view(&self) -> bool {
        matches!(self.page, Page::Chats | Page::Calls | Page::Ai)
    }

    /// Whether the open chat is the one picked from the Calls tab's history.
    pub fn call_picked(&self) -> bool {
        self.picked_call
            .as_ref()
            .is_some_and(|(chat, _)| self.open_chat.as_deref() == Some(chat.as_str()))
    }

    /// Number of contacts with at least one unviewed 24-hour status.
    pub fn unviewed_status_authors(&self) -> usize {
        let cutoff = crate::util::now().saturating_sub(crate::model::STATUS_LIFETIME_SECS);
        let mut authors = std::collections::HashSet::new();
        for status in &self.statuses {
            if !status.from_me && !status.viewed && status.timestamp >= cutoff {
                authors.insert(status.author.as_str());
            }
        }
        authors.len()
    }

    /// Whether the open chat is the assistant picked from the Muse AI tab.
    pub fn ai_bot_picked(&self) -> bool {
        self.picked_ai_bot
            .as_deref()
            .is_some_and(|chat| self.open_chat.as_deref() == Some(chat))
    }

    pub fn current_chat(&self) -> Option<&Chat> {
        self.open_chat
            .as_deref()
            .and_then(|id| self.chat(id))
            .filter(|chat| !chat.locked || self.locked_folder_open())
    }

    /// The label with this id, when it still exists.
    pub fn label(&self, id: &str) -> Option<&Label> {
        self.labels.iter().find(|label| label.id == id)
    }

    /// Whether a chat wears a label id.
    pub fn chat_wears(&self, chat: &Chat, label: &str) -> bool {
        chat.labels.iter().any(|worn| worn == label)
    }

    /// Unread chats wearing a label, counted the way the other chips count.
    ///
    /// Archived and locked chats are left out, because the label's chip does
    /// not list them.
    pub fn label_unread(&self, id: &str) -> usize {
        self.chats
            .iter()
            .filter(|chat| {
                !chat.archived && !chat.locked && chat.unread > 0 && self.chat_wears(chat, id)
            })
            .count()
    }

    /// Drops filters, edits and chat labels that point at labels which are
    /// gone, so a deleted label leaves the list before the chats reload.
    pub(super) fn prune_labels(&mut self) {
        let known: Vec<String> = self.labels.iter().map(|label| label.id.clone()).collect();
        for chat in &mut self.chats {
            chat.labels.retain(|id| known.contains(id));
        }
        if self
            .label_filter
            .as_ref()
            .is_some_and(|id| !known.contains(id))
        {
            self.label_filter = None;
            // A deleted label is not shown at the next start either.
            self.remember_list_filter();
        }
        if self
            .label_editing
            .as_ref()
            .is_some_and(|(id, _)| !known.contains(id))
        {
            self.label_editing = None;
        }
    }

    /// Picks the label the chat list shows. A label is one more chip in the
    /// filter row, so it replaces the chip filter, and leaves the archive and
    /// the locked folder the way the other chips do.
    pub(super) fn select_label(&mut self, label: Option<String>) {
        if self.locked_folder {
            self.close_locked_folder();
            self.search.clear();
            self.search_hits.clear();
        }
        self.label_filter = label;
        self.chat_filter = ChatFilter::All;
        self.show_archived = false;
        self.unread_kept.clear();
        self.remember_list_filter();
    }

    /// Keeps the chip or label the chat list shows for the next start.
    pub(super) fn remember_list_filter(&mut self) {
        let key = crate::model::ListFilter::key(self.chat_filter, self.label_filter.as_deref());
        if self.account().settings.list_filter != key {
            self.account_mut().settings.list_filter = key;
            self.account_mut().mark_settings_dirty();
        }
    }

    /// The label the active account's chat list showed when it was last
    /// used, which waits for the account's labels to arrive.
    pub(super) fn remembered_label(&self) -> Option<String> {
        match self
            .account()
            .settings
            .list_filter
            .as_deref()
            .and_then(crate::model::ListFilter::parse)
        {
            Some(crate::model::ListFilter::Label(label)) => Some(label),
            _ => None,
        }
    }

    /// Why a label name cannot be used, if it cannot. `except` is the label
    /// being renamed, which may keep its own name.
    pub(super) fn label_name_refusal(&self, name: &str, except: Option<&str>) -> Option<String> {
        let taken = self.labels.iter().any(|label| {
            Some(label.id.as_str()) != except && label.name.to_lowercase() == name.to_lowercase()
        });
        taken.then(|| {
            crate::i18n::gettext(self.locale, "A label named “{name}” already exists.")
                .replace("{name}", name)
        })
    }

    /// Resolves an address-book, push, phone-number, or fallback name.
    pub fn display_name(&self, id: &str) -> String {
        self.display_name_or(id, None)
    }

    /// Resolves a consistent display name using settings and an optional
    /// message-provided fallback. Our own id becomes "You".
    /// The short name WhatsApp shows where space is short (a group's member
    /// line, the sender before a group's last message) for `id`, whose full
    /// display name is `name`: the first name saved with the contact, whole,
    /// as it can hold several words. Without one (a profile name, or a
    /// contact the phone has not sent since first names were kept) the first
    /// word of the name; a phone number and our own "You" stay whole.
    pub fn short_name<'a>(&'a self, id: &str, name: &'a str) -> &'a str {
        if self.me.as_deref() == Some(id) || name.starts_with('+') {
            return name;
        }
        if let Some(first) = self.contacts.get(id).and_then(Contact::first_name) {
            return first;
        }
        name.split_whitespace().next().unwrap_or(name)
    }

    pub fn display_name_or(&self, id: &str, hint: Option<&str>) -> String {
        if self.me.as_deref() == Some(id) {
            return "You".to_owned();
        }
        self.person_name(id, hint)
    }

    /// Resolves a mention name without replacing our own name with "You".
    pub fn mention_name(&self, id: &str) -> String {
        if id == crate::mentions::ALL_ID {
            return crate::mentions::ALL_USER.to_owned();
        }
        if self.me.as_deref() == Some(id) {
            return self
                .me_name
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "You".to_owned());
        }
        self.person_name(id, None)
    }

    /// Resolves the chat-list title.
    pub fn chat_title(&self, chat: &Chat) -> String {
        if chat.is_group()
            && (chat.name.trim().is_empty() || (chat.name == "Group" && !chat.group_subject_known))
        {
            let participants = self.participant_names(chat);
            return if participants.is_empty() {
                "Group".to_owned()
            } else {
                participants
            };
        }
        if self.me.as_deref() == Some(chat.id.as_str()) {
            return self.self_title();
        }
        if chat.is_group() {
            return chat.name.clone();
        }
        self.person_name_of(&chat.id, None, Some(chat))
    }

    /// The title of the chat `id`, as the chat list writes it, for places that
    /// hold only the id (a starred message). A chat not loaded falls back to
    /// the person's name.
    pub fn chat_title_of(&self, id: &str) -> String {
        match self.chat(id) {
            Some(chat) => self.chat_title(chat),
            None => self.display_name(id),
        }
    }

    /// Our own chat's title, "Name (You)" as on the phone, so searching for
    /// our own name finds it.
    pub fn self_title(&self) -> String {
        match self
            .me_name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
        {
            Some(name) => crate::i18n::gettext(self.locale, "{name} (You)").replace("{name}", name),
            None => crate::i18n::gettext(self.locale, "You").into_owned(),
        }
    }

    /// Whether a contact search for `needle`, already a search key, should
    /// offer the chat with ourselves: by our name, our number, "You" or
    /// "Message yourself", in English or the interface language.
    pub fn offers_self(&self, needle: &str) -> bool {
        let Some(me) = self.me.as_deref() else {
            return false;
        };
        // A locked chat stays out of every list but the locked one.
        if self.chat(me).is_some_and(|chat| chat.locked) {
            return false;
        }
        if needle.is_empty() {
            return true;
        }
        let yourself = crate::i18n::gettext(self.locale, "Message yourself");
        let you = crate::i18n::gettext(self.locale, "You");
        [
            self.self_title().as_str(),
            yourself.as_ref(),
            you.as_ref(),
            "Message yourself",
        ]
        .iter()
        .any(|text| crate::util::search_matches(&crate::util::search_key(text), needle))
            || crate::model::phone_of(me).is_some_and(|phone| phone.contains(needle))
    }

    pub(super) fn person_name(&self, id: &str, hint: Option<&str>) -> String {
        self.person_name_of(id, hint, None)
    }

    /// [`Self::person_name`] for a chat already at hand, which spares the
    /// lookup by id: the chat list asks for every chat's title on every frame
    /// while it searches, and that lookup walks the whole list.
    pub(super) fn person_name_of(&self, id: &str, hint: Option<&str>, chat: Option<&Chat>) -> String {
        // AI assistants (e.g. Hatch / Muse AI) carry a generic pushname like
        // "Meta AI" in contacts while their real display name ("alpha") comes
        // from bot profiles / hatch identity and is persisted on the chat row.
        if crate::model::is_bot_jid(id) {
            if let Some(bot) = self
                .ai_bots
                .iter()
                .find(|bot| bot.jid == id && !bot.name.is_empty())
            {
                return bot.name.clone();
            }
            if let Some(chat) = chat.or_else(|| self.chat(id))
                && !chat.name.is_empty()
                && !chat.name.starts_with('~')
                && !chat.name.chars().all(|c| c.is_ascii_digit())
            {
                return chat.name.clone();
            }
        }
        let contact = self.contacts.get(id);
        let present = |name: Option<&str>| name.filter(|name| !name.is_empty()).map(str::to_owned);
        let saved = present(contact.and_then(|contact| contact.full_name.as_deref()));
        let called = present(contact.and_then(|contact| contact.push_name.as_deref()))
            .or_else(|| present(hint));
        // Saved names first, as WhatsApp does; a profile name wears a tilde.
        if let Some(name) = saved.or_else(|| called.map(|name| format!("~{name}"))) {
            return name;
        }
        // A name of digits alone is no name. When the id carries the number,
        // neither is one as `util::phone` grouped it when the chat was filed,
        // nor as WhatsApp masks it (`+233∙∙∙∙∙∙42`) for someone not in the
        // contacts: that is formatted afresh from the id.
        let phone = crate::model::phone_of(id);
        let number = |c: char| {
            c.is_ascii_digit()
                || (phone.is_some() && matches!(c, '+' | ' ' | '(' | ')' | '-' | '\u{2219}'))
        };
        if let Some(chat) = chat.or_else(|| self.chat(id))
            && !chat.name.is_empty()
            && !chat.name.chars().all(number)
        {
            return chat.name.clone();
        }
        match phone {
            Some(digits) => crate::util::phone(digits),
            None => "Unknown".to_owned(),
        }
    }

    /// Resolves message mentions for markup.
    pub fn mention_list(&self, message: &Message) -> Vec<crate::markup::Mention> {
        message
            .mentions
            .iter()
            .map(|mention| crate::markup::Mention {
                user: mention.user.clone(),
                name: self.mention_name(&mention.id),
            })
            .collect()
    }

    /// Resolves `@user` tokens in previews without mention metadata.
    pub fn resolve_mention_tokens(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('@') {
            out.push_str(&rest[..at]);
            out.push('@');
            let after = &rest[at + 1..];
            let digits = after
                .char_indices()
                .find(|(_, c)| !c.is_ascii_digit())
                .map_or(after.len(), |(index, _)| index);
            let id = format!("{}@s.whatsapp.net", &after[..digits]);
            let known = digits >= 5
                && (self.me.as_deref() == Some(id.as_str())
                    || self.contacts.contains_key(&id)
                    || self.chat(&id).is_some());
            if known {
                out.push_str(&self.mention_name(&id));
                rest = &after[digits..];
            } else {
                rest = after;
            }
        }
        out.push_str(rest);
        out
    }

    /// One-line plain-text message summary with resolved mentions.
    pub fn message_text(&self, message: &Message) -> String {
        match &message.content {
            Content::Text { text, .. } | Content::Interactive { text, .. } => {
                crate::markup::plain(text, &self.mention_list(message))
            }
            _ => self.preview_line(&message.summary_in(self.locale), message),
        }
    }

    /// Plain text taken from `message` (a caption summary, a matched line)
    /// with its mentions named as its body names them, including privacy-id
    /// mentions the contact list cannot resolve on its own; any other
    /// `@number` token of a known person is named too.
    pub fn preview_line(&self, text: &str, message: &Message) -> String {
        self.resolve_mention_tokens(&crate::markup::plain(text, &self.mention_list(message)))
    }

    /// Whether a direct chat uses a saved address-book name.
    pub fn is_saved_contact(&self, id: &str) -> bool {
        self.contacts.get(id).is_some_and(|contact| {
            contact
                .full_name
                .as_deref()
                .is_some_and(|name| !name.is_empty())
        })
    }

    /// Group members sorted by name, then phone number, with our id last.
    pub fn participant_list(&self, chat: &Chat) -> Vec<(String, String)> {
        let me = self.me.as_deref();
        let mut named = Vec::new();
        let mut numbers = Vec::new();
        for id in chat
            .participants
            .iter()
            .filter(|id| Some(id.as_str()) != me)
        {
            let name = self.display_name(id);
            if name.starts_with('+') || name == "Unknown" {
                numbers.push((id.clone(), name));
            } else {
                named.push((id.clone(), name));
            }
        }
        named.sort_by_key(|(_, name)| name.trim_start_matches('~').to_lowercase());
        numbers.sort_by(|a, b| a.1.cmp(&b.1));
        named.extend(numbers);
        if let Some(me) = me
            && chat.participants.iter().any(|id| id == me)
        {
            named.push((me.to_owned(), "You".to_owned()));
        }
        named
    }

    /// Group members matching the active composer mention query.
    ///
    /// Everyone is offered first when this group allows it and the query is a
    /// prefix of `@all` or of the language's own word.
    pub fn mention_candidates(&self, chat: &Chat, query: &str) -> Vec<(String, String)> {
        if !chat.is_group() {
            return Vec::new();
        }
        let needle = query.trim().to_lowercase();
        let digits: String = query.chars().filter(char::is_ascii_digit).collect();
        let mut found: Vec<(String, String)> = self
            .participant_list(chat)
            .into_iter()
            .filter(|(id, name)| {
                if self.me.as_deref() == Some(id) {
                    return false;
                }
                if needle.is_empty() {
                    return true;
                }
                name.trim_start_matches('~')
                    .to_lowercase()
                    .contains(&needle)
                    || (!digits.is_empty()
                        && id
                            .split('@')
                            .next()
                            .is_some_and(|user| user.contains(&digits)))
            })
            .collect();
        let alias = crate::mentions::everyone_alias(self.locale);
        if chat.can_mention_everyone() && crate::mentions::everyone_query_matches(query, &alias) {
            found.insert(
                0,
                (
                    crate::mentions::ALL_ID.to_owned(),
                    crate::mentions::ALL_USER.to_owned(),
                ),
            );
        }
        found
    }

    pub fn participant_names(&self, chat: &Chat) -> String {
        let me = self.me.as_deref();
        let mut names = Vec::new();
        let mut numbers = Vec::new();
        let mut seen = HashSet::new();
        for id in chat
            .participants
            .iter()
            .filter(|id| Some(id.as_str()) != me && seen.insert(id.as_str()))
        {
            let name = self.display_name(id);
            if name.starts_with('+') || name == "Unknown" {
                numbers.push(name);
            } else {
                names.push(self.short_name(id, name.trim_start_matches('~')).to_owned());
            }
        }
        names.sort_by_key(|name| name.to_lowercase());
        let mut counted = Vec::new();
        let mut iter = names.into_iter().peekable();
        while let Some(name) = iter.next() {
            let mut count = 1;
            while iter
                .peek()
                .is_some_and(|next| next.to_lowercase() == name.to_lowercase())
            {
                iter.next();
                count += 1;
            }
            counted.push(if count == 1 {
                name
            } else {
                format!("{name} x{count}")
            });
        }
        numbers.sort();
        counted.extend(numbers);
        if chat.participants.iter().any(|id| Some(id.as_str()) == me) {
            counted.push("You".to_owned());
        }
        counted.join(", ")
    }

    /// Whether the typed search text is the secret code that reveals the
    /// locked-chats folder.
    pub fn secret_code_matched(&self) -> bool {
        // Verifying runs a slow KDF, and this is read every frame, so the
        // answer is kept until the typed text or the stored verifier changes.
        let code = self.search.trim();
        let stored = &self.settings.chat_lock_code_hash;
        let mut cached = self.chat_lock_check.borrow_mut();
        if let Some((checked, against, matched)) = cached.as_ref()
            && checked == code
            && against == stored
        {
            return *matched;
        }
        let matched = self.settings.verifies_chat_lock_code(code);
        *cached = Some((code.to_owned(), stored.clone(), matched));
        matched
    }

    pub(super) fn chat_lock_authenticated(&self) -> bool {
        self.chat_lock_session.is_some()
            && self.chat_lock_session == self.settings.chat_lock_code_hash
    }

    /// Search-code entry is retained for compatibility; the Locked tab uses
    /// a window-scoped session so the search field remains useful.
    pub fn locked_folder_open(&self) -> bool {
        self.locked_folder && (self.chat_lock_authenticated() || self.secret_code_matched())
    }

    pub fn locked_count(&self) -> usize {
        self.chats.iter().filter(|chat| chat.locked).count()
    }

    pub fn should_show_chat_lock_hint(&self) -> bool {
        self.locked_count() > 0
            && self.settings.chat_lock_code_hash.is_none()
            && !self.settings.chat_lock_hint_dismissed
    }

    /// A person never written to, left out of the list as on the phone. One
    /// the reader kept (pinned, a favorite, labeled, unread, locked, or with
    /// an unsent draft) stays listed.
    pub(super) fn unlisted_stranger(&self, chat: &Chat) -> bool {
        chat.kind == crate::model::ChatKind::Direct
            && chat.never_messaged()
            && !chat.pinned
            && !chat.favorite
            && !chat.looks_unread()
            && chat.labels.is_empty()
            && !chat.locked
            && !self.has_draft(&chat.id)
    }

    /// Visible chats filtered by search, archive state, and the chat filter,
    /// with pins first, then parked drafts. The Favorites chip retains the
    /// phone's order below pins instead of promoting drafts.
    /// Locked chats only appear inside the locked folder.
    pub fn visible_chats(&self) -> Vec<&Chat> {
        let needle = crate::util::search_key(self.search.trim());
        let locked = self.locked_folder_open();
        let filtering = !locked && needle.is_empty() && !self.show_archived;
        let mut chats: Vec<&Chat> = self
            .chats
            .iter()
            .filter(|chat| chat.locked == locked)
            .filter(|chat| locked || chat.archived == self.show_archived || !needle.is_empty())
            // Searching still finds people never written to, and one being
            // opened stays.
            .filter(|chat| {
                !needle.is_empty()
                    || self.open_chat.as_deref() == Some(chat.id.as_str())
                    || !self.unlisted_stranger(chat)
            })
            .filter(|chat| match &self.label_filter {
                // A label lists every chat wearing it, channels included,
                // because someone put each of them there.
                _ if !filtering => true,
                Some(label) => self.chat_wears(chat, label),
                None => {
                    self.chat_filter.matches(chat)
                        || (self.chat_filter == ChatFilter::Unread
                            && self.unread_kept.contains(&chat.id))
                }
            })
            .filter(|chat| {
                // Inside the locked folder the typed text is the secret code,
                // not a query to match.
                (self.locked_folder && !self.chat_lock_authenticated())
                    || needle.is_empty()
                    || self.name_matches(&self.chat_title(chat), &needle)
                    || chat.phone().is_some_and(|phone| phone.contains(&needle))
                    || chat
                        .last
                        .as_ref()
                        .is_some_and(|last| self.text_matches(&last.summary, &needle))
            })
            .collect();
        // The Favorites chip keeps the phone's order below the pinned chats.
        let favorites_order = self.favorites_order();
        chats.sort_by(|a, b| {
            b.pinned.cmp(&a.pinned).then_with(|| {
                if a.pinned && b.pinned {
                    b.pinned_at.cmp(&a.pinned_at).then(a.id.cmp(&b.id))
                } else if favorites_order {
                    a.favorite_position
                        .cmp(&b.favorite_position)
                        .then(a.id.cmp(&b.id))
                } else {
                    self.draft_priority(&b.id)
                        .cmp(&self.draft_priority(&a.id))
                        .then_with(|| b.last_activity.cmp(&a.last_activity))
                        .then(a.id.cmp(&b.id))
                }
            })
        });
        chats
    }

    /// Whether the chat list keeps the phone's favorites order instead of the
    /// latest activity, so a sent message does not move its chat up.
    pub(super) fn favorites_order(&self) -> bool {
        self.label_filter.is_none()
            && self.chat_filter == ChatFilter::Favorites
            && !self.show_archived
            && crate::util::search_key(self.search.trim()).is_empty()
            && !self.locked_folder_open()
    }

    /// Matching individual contacts without an existing chat, sorted by name.
    pub fn matching_contacts(&self) -> Vec<&Contact> {
        let needle = crate::util::search_key(self.search.trim());
        if needle.is_empty() {
            return Vec::new();
        }
        let talked_to: std::collections::HashSet<&str> =
            self.chats.iter().map(|chat| chat.id.as_str()).collect();
        let mut contacts: Vec<&Contact> = self
            .contacts
            .values()
            .filter(|contact| crate::model::phone_of(&contact.id).is_some())
            .filter(|contact| self.me.as_deref() != Some(contact.id.as_str()))
            // Looking each contact up among the chats one by one made every
            // keystroke cost contacts × chats.
            .filter(|contact| !talked_to.contains(contact.id.as_str()))
            .filter(|contact| {
                contact
                    .display_name()
                    .is_some_and(|name| self.name_matches(name, &needle))
                    || contact
                        .id
                        .split('@')
                        .next()
                        .is_some_and(|phone| phone.contains(&needle))
            })
            .collect();
        contacts
            .sort_by_key(|contact| contact.display_name().unwrap_or(&contact.id).to_lowercase());
        contacts.truncate(15);
        contacts
    }

    /// Archived chats with unread messages, for the Archived chip.
    pub fn archived_unread(&self) -> usize {
        self.chats
            .iter()
            .filter(|chat| chat.archived && !chat.locked && chat.unread > 0)
            .count()
    }

    pub fn archived_count(&self) -> usize {
        self.chats
            .iter()
            .filter(|chat| chat.archived && !chat.locked && !self.unlisted_stranger(chat))
            .count()
    }

    /// Unarchived chats with unread messages that a filter would list.
    pub fn unread_chats(&self, filter: ChatFilter) -> usize {
        self.chats
            .iter()
            .filter(|chat| {
                !chat.archived && !chat.locked && chat.looks_unread() && filter.matches(chat)
            })
            .count()
    }

    /// The taskbar count: unarchived, unmuted, unlocked chats that look
    /// unread. WhatsApp counts chats here, not the messages inside them.
    pub fn unread_chat_count(&self) -> u32 {
        self.account().unread_chat_count()
    }

    /// Returns or requests a cached profile picture.
    pub(super) fn cached_avatar(&self, id: &str) -> Option<PathBuf> {
        let path = self.account().dirs.avatar_file(id, false);
        path.metadata()
            .ok()
            .filter(|metadata| metadata.len() > 0)
            .map(|_| path)
    }

    /// Registers an existing profile picture, used by demo data.
    pub fn adopt_avatar(&mut self, id: &str, path: PathBuf) {
        self.avatars.insert(id.to_owned(), Some(path));
    }

    pub fn avatar(&mut self, id: &str) -> Option<PathBuf> {
        self.account_mut().avatar(id)
    }

    /// Returns or requests a full-size profile picture.
    pub fn avatar_full(&mut self, id: &str) -> Option<PathBuf> {
        if let Some(known) = self.avatars_full.get(id) {
            return known.clone();
        }
        if self.avatar_full_requests.insert(id.to_owned()) {
            self.backend.send(Command::FetchAvatar {
                id: id.to_owned(),
                full: true,
            });
        }
        None
    }

    /// Whether an outgoing message is still editable.
    pub fn can_edit(&self, message: &Message) -> bool {
        message.from_me
            && matches!(message.content, Content::Text { .. })
            && crate::util::now() - message.timestamp <= EDIT_WINDOW.as_secs() as i64
    }

    /// Whether an outgoing message can still be revoked for everyone.
    pub fn can_revoke(&self, message: &Message) -> bool {
        message.from_me
            && !matches!(message.content, Content::Revoked)
            && crate::util::now() - message.timestamp <= REVOKE_WINDOW.as_secs() as i64
    }

    /// Whether a closed chat has unsent text or attachments.
    pub(super) fn parked_draft(&self, chat: &str) -> bool {
        self.drafts
            .get(chat)
            .is_some_and(|text| !text.trim().is_empty())
            || self
                .attachment_drafts
                .get(chat)
                .is_some_and(|draft| !draft.pending.is_empty())
    }

    /// Opening a draft keeps its priority until the reader leaves. New
    /// typing is promoted only after leaving, so editing cannot move a row.
    pub(super) fn draft_priority(&self, chat: &str) -> bool {
        if self.open_chat.as_deref() == Some(chat) {
            self.open_draft_priority
        } else {
            self.parked_draft(chat)
        }
    }

    /// Whether a chat holds unsent text or attachments. Editing a sent
    /// message is not a draft.
    pub(super) fn has_draft(&self, chat: &str) -> bool {
        if self.open_chat.as_deref() == Some(chat) {
            (self.editing.is_none() && !self.composer.trim().is_empty()) || !self.pending.is_empty()
        } else {
            self.parked_draft(chat)
        }
    }

    /// A chat's unsent text on one line, or its first staged attachment, for
    /// its row in the chat list. The open chat's draft is in the composer,
    /// where the reader sees it.
    pub fn draft_preview(&self, chat: &str) -> Option<String> {
        if self.open_chat.as_deref() == Some(chat) {
            return None;
        }
        let line = self
            .drafts
            .get(chat)
            .map(|draft| draft.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        if !line.is_empty() {
            return Some(line);
        }
        let attachment = &self.attachment_drafts.get(chat)?.pending.first()?.item;
        Some(match attachment {
            Pending::File(path) | Pending::Document(path) => path.file_name().map_or_else(
                || "📎".to_owned(),
                |name| {
                    name.to_string_lossy()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                },
            ),
            Pending::Picture { .. } => crate::i18n::gettext(self.locale, "Image").into_owned(),
        })
    }

    /// Active typers and voice recorders in a chat, with their display names.
    pub fn typing_in(&self, chat: &str) -> Vec<(String, String, crate::model::ChatActivity)> {
        self.typing
            .get(chat)
            .map(|typers| {
                typers
                    .iter()
                    .map(|(sender, activity, _)| {
                        (sender.clone(), self.display_name(sender), *activity)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

}
