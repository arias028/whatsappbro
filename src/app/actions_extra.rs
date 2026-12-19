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
    pub(super) fn apply_more_action(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::ToggleVoice => {
                if let Err(error) = self.player.toggle_current() {
                    self.toast_error(error);
                }
            }
            Action::StopVoice => {
                self.player.stop();
                self.voice_chat = None;
                self.voice_wanted = None;
            }
            Action::SetVoiceSpeed(speed) => {
                self.settings.voice_speed = crate::audio::supported_speed(speed);
                self.sync_voice_speed();
                self.mark_settings_dirty();
            }
            Action::StartRecording => {
                if self.open_chat.is_some() && self.recording.is_none() {
                    self.picker = None;
                    self.composer_tools_open = false;
                    // An offline demo never opens the microphone.
                    #[cfg(any(test, feature = "demo"))]
                    let recorder = if self.backend.is_offline() {
                        Recorder::simulated(self.waker.clone())
                    } else {
                        Recorder::start(self.waker.clone())
                    };
                    #[cfg(not(any(test, feature = "demo")))]
                    let recorder = Recorder::start(self.waker.clone());
                    self.recording = Some(recorder);
                }
            }
            Action::CancelRecording => {
                self.recording = None;
                self.refocus_composer(ctx);
            }
            Action::SendRecording => {
                self.send_recording();
                self.refocus_composer(ctx);
            }
            Action::DiscardUnsentVoice => self.unsent_voice = None,
            Action::CancelUpload(id) => {
                // Too late if the worker has committed the send: the strip
                // stays until its message has gone, rather than leaving ahead
                // of a message that still goes out.
                self.uploads
                    .retain(|upload| upload.id != id || !upload.gate.cancel());
            }
            Action::SetMuted(chat, until) => {
                if let Some(known) = self.chat_mut(&chat) {
                    known.muted_until = until;
                }
                self.backend.send(Command::SetMuted(chat, until));
            }
            Action::SetLocked(chat, locked) => {
                if let Some(known) = self.chat_mut(&chat) {
                    known.locked = locked;
                }
                // Locking the open chat closes it, as the phone does.
                if locked && self.open_chat.as_deref() == Some(chat.as_str()) {
                    self.hide_locked_chat(&chat);
                }
                self.backend.send(Command::SetLocked(chat, locked));
            }
            Action::TogglePicker(tab) => {
                self.composer_tools_open = false;
                self.emoji_start = None;
                self.mention_start = None;
                self.reaction_target = None;
                self.reaction_anchor = None;
                if self.picker == Some(tab) {
                    self.picker = None;
                    self.refocus_composer(ctx);
                } else {
                    self.picker = Some(tab);
                    self.picker_search.clear();
                    self.picker_focus = tab == PickerTab::Emoji;
                    if tab == PickerTab::Emoji {
                        crate::emoji::prewarm(
                            ctx,
                            crate::ui::picker::first_page(&self.settings.recent_emoji),
                        );
                    }
                    self.emoji_selected = 0;
                    self.emoji_jump = None;
                    if tab == PickerTab::Stickers {
                        self.stickers_pending = self.stickers.is_empty()
                            && self.stickers_saved.is_empty()
                            && self.sticker_packs.is_empty();
                        self.backend.send(Command::RecentStickers);
                    }
                    if tab == PickerTab::Gifs && self.gif_results.is_empty() {
                        self.actions.push(Action::SearchGifs(String::new()));
                    }
                }
            }
            Action::ClosePicker => {
                let was_reaction = self.reaction_target.is_some();
                if let Some((chat, message)) = &self.reaction_target {
                    egui::Popup::close_id(
                        ctx,
                        crate::ui::conversation::bubble_id(chat, message).with("popup"),
                    );
                }
                self.picker = None;
                self.reaction_target = None;
                self.reaction_anchor = None;
                self.emoji_jump = None;
                self.return_from_reaction_picker(was_reaction);
                if !was_reaction {
                    self.refocus_composer(ctx);
                }
            }
            Action::OpenReactionPicker {
                chat,
                message,
                beside_menu,
                from_list,
            } => {
                self.reaction_from_list = from_list;
                self.focus_composer = false;
                self.emoji_start = None;
                self.mention_start = None;
                self.picker = None;
                let id = crate::ui::conversation::bubble_id(&chat, &message);
                // Anchor to the menu when it stays open, else to the hover
                // button that opened the picker.
                let anchor = if beside_menu {
                    "menu-rect"
                } else {
                    "react-rect"
                };
                self.reaction_anchor =
                    ctx.data(|data| data.get_temp::<egui::Rect>(id.with(anchor)));
                self.reaction_beside_menu = beside_menu;
                self.reaction_target = Some((chat, message));
                let frequent: Vec<String> = self
                    .settings
                    .reaction_emoji
                    .iter()
                    .map(|(emoji, _)| emoji.clone())
                    .collect();
                crate::emoji::prewarm(ctx, crate::ui::picker::first_page(&frequent));
                self.picker_search.clear();
                self.picker_focus = true;
                self.emoji_selected = 0;
                self.emoji_jump = None;
            }
            Action::InsertEmoji(emoji) => {
                self.insert_in_composer(ctx, &emoji);
                self.remember_emoji(&emoji);
                self.focus_composer = true;
            }
            Action::InsertEmojiCompletion { emoji, start, end } => {
                let starts_with_colon = start
                    .checked_add(1)
                    .is_some_and(|after| self.composer.get(start..after) == Some(":"));
                if starts_with_colon
                    && start <= end
                    && self.composer.is_char_boundary(start)
                    && self.composer.is_char_boundary(end)
                {
                    self.composer.replace_range(start..end, &emoji);
                    let cursor = self.composer[..start].chars().count() + emoji.chars().count();
                    self.set_composer_cursor(ctx, cursor);
                    self.remember_emoji(&emoji);
                    self.focus_composer = true;
                }
                self.emoji_start = None;
            }
            Action::CloseEmojiSuggestions => {
                self.emoji_start = None;
                self.focus_composer = true;
            }
            Action::InsertMention {
                id,
                name,
                start,
                end,
            } => {
                let chat = self.current_chat();
                let everyone =
                    id == crate::mentions::ALL_ID && chat.is_some_and(Chat::can_mention_everyone);
                let member = chat.is_some_and(|chat| {
                    chat.is_group() && chat.participants.iter().any(|known| known == &id)
                });
                let mention_at = start
                    .checked_add(1)
                    .is_some_and(|after| self.composer.get(start..after) == Some("@"));
                if (member || everyone)
                    && start <= end
                    && self.composer.is_char_boundary(start)
                    && self.composer.is_char_boundary(end)
                    && mention_at
                {
                    let mention = if everyone {
                        format!("@{}", crate::mentions::ALL_USER)
                    } else {
                        format!("@{name}")
                    };
                    let inserted = format!("{mention} ");
                    self.composer.replace_range(start..end, &inserted);
                    if !everyone {
                        self.composer_mentions.push(ComposerMention { id, name });
                    }
                    let cursor = self.composer[..start + inserted.len()].chars().count();
                    self.set_composer_cursor(ctx, cursor);
                    self.focus_composer = true;
                }
                self.emoji_start = None;
                self.mention_start = None;
            }
            Action::CloseMentions => self.mention_start = None,
            Action::SaveSticker(path) => {
                self.backend.send(Command::SaveSticker { path });
                self.toast(crate::i18n::gettext(self.locale, "Added to favorites"));
            }
            Action::RemoveRecentSticker(path) => {
                self.stickers.retain(|recent| *recent != path);
                self.backend.send(Command::RemoveRecentSticker { path });
            }
            Action::ForgetSticker(path) => {
                self.backend.send(Command::ForgetSticker { path });
            }
            Action::ImportStickerUrl(url) => {
                self.sticker_import_pending = true;
                self.sticker_link.clear();
                self.backend.send(Command::ImportStickerUrl { url });
            }
            Action::PickStickerArchive => {
                self.sticker_import_pending = true;
                self.backend.send(Command::PickStickerArchive);
            }
            Action::DeleteStickerPack(dir) => {
                if self.sticker_shelf == StickerShelf::Pack(dir.clone()) {
                    self.sticker_shelf = StickerShelf::Recent;
                }
                self.backend.send(Command::DeleteStickerPack { dir });
            }
            Action::CreateStickerPack(name) => {
                let name = name.trim().to_owned();
                if !name.is_empty() {
                    // The backend picks the folder; select the pack once the
                    // next Stickers event lists it.
                    self.sticker_pack_created = Some(name.clone());
                    self.backend.send(Command::CreateStickerPack { name });
                }
            }
            Action::SelectStickerShelf(shelf) => {
                self.sticker_shelf = shelf;
            }
            Action::ViewStickerPack(message) => {
                if let Some(chat) = self.open_chat.clone() {
                    self.sticker_preview = None;
                    self.sticker_preview_pending = true;
                    self.dialog = Some(Dialog::StickerPack);
                    self.backend
                        .send(Command::ViewStickerPack { chat, message });
                }
            }
            Action::PickStickerPicture => {
                self.backend.send(Command::PickStickerPicture);
            }
            Action::MakeSticker { send } => {
                if let Some(draft) = self.sticker_draft.take() {
                    let chat = if send { self.open_chat.clone() } else { None };
                    let quoting = chat.as_ref().and(self.reply_to.clone());
                    self.backend.send(Command::MakeSticker {
                        source: draft.source,
                        crop: draft.crop,
                        transparent: draft.transparent && draft.keep_transparent,
                        emojis: crate::sticker_meta::clean_emojis(&draft.emojis),
                        chat,
                        quoting,
                    });
                }
                self.dialog = None;
            }
            Action::AddStickerPack => {
                if let Some((pack, _)) = &self.sticker_preview {
                    self.backend.send(Command::AddStickerPack {
                        dir: pack.dir.clone(),
                        name: pack.name.clone(),
                    });
                }
                self.dialog = None;
            }
            Action::ShareStickerPack(dir) => {
                if let Some(chat) = self.open_chat.clone() {
                    self.picker = None;
                    self.toast(crate::i18n::gettext(
                        self.locale,
                        "Sending the sticker pack…",
                    ));
                    self.backend.send(Command::SendStickerPack { chat, dir });
                    self.follow_sent_chat();
                }
            }
            Action::SetStickerPack {
                pack,
                sticker,
                member,
            } => {
                self.backend.send(Command::SetStickerPack {
                    pack,
                    sticker,
                    member,
                });
            }
            Action::SendSticker(path) => {
                if let Some(chat) = self.open_chat.clone() {
                    let quoting = self.reply_to.take();
                    self.backend.send(Command::SendSticker {
                        chat,
                        path,
                        quoting,
                    });
                    self.follow_outgoing();
                    self.refocus_composer(ctx);
                }
            }
            Action::FormatComposer { format, start, end } => {
                self.format_composer(ctx, format, start, end);
            }
            Action::SearchGifs(query) => {
                self.gif_query = query.trim().to_owned();
                self.gif_results.clear();
                self.gif_next_offset = None;
                self.request_gif_page(0);
            }
            Action::MoreGifs => {
                if !self.gif_pending
                    && let Some(offset) = self.gif_next_offset
                {
                    self.request_gif_page(offset);
                }
            }
            Action::FetchGifAnimation { id, url, extension } => {
                if self.gif_requested.insert(id.clone()) {
                    self.backend
                        .send(Command::FetchGifAnimation { id, url, extension });
                }
            }
            Action::SendGif(gif) => {
                if let Some(chat) = self.open_chat.clone() {
                    self.toast("Sending GIF…");
                    let quoting = self.reply_to.take();
                    self.backend.send(Command::SendGif { chat, gif, quoting });
                    self.picker = None;
                    self.follow_outgoing();
                    self.refocus_composer(ctx);
                }
            }
            Action::PasteImage {
                width,
                height,
                rgba,
            } => {
                // Stage the files so the user can add a caption.
                if self.open_chat.is_some() {
                    self.stage(Pending::Picture {
                        width,
                        height,
                        rgba: std::sync::Arc::new(rgba),
                        texture: None,
                    });
                    self.focus_composer = true;
                    ctx.memory_mut(|memory| {
                        memory.request_focus(egui::Id::new("composer-text"));
                    });
                }
            }
            Action::React {
                chat,
                message,
                emoji,
            } => {
                // Only a reaction chosen in the open picker hands focus back
                // to the list that opened it.
                let picker_open = self.reaction_target.is_some();
                if !emoji.is_empty() {
                    let count = self
                        .settings
                        .reaction_emoji
                        .iter()
                        .find(|(known, _)| known == &emoji)
                        .map_or(1, |(_, count)| count.saturating_add(1));
                    self.settings
                        .reaction_emoji
                        .retain(|(known, _)| known != &emoji);
                    self.settings
                        .reaction_emoji
                        .insert(0, (emoji.clone(), count));
                    self.settings
                        .reaction_emoji
                        .sort_by_key(|(_, count)| std::cmp::Reverse(*count));
                    self.settings.reaction_emoji.truncate(36);
                    self.remember_emoji(&emoji);
                }
                egui::Popup::close_id(
                    ctx,
                    crate::ui::conversation::bubble_id(&chat, &message).with("popup"),
                );
                self.reaction_target = None;
                self.reaction_anchor = None;
                self.return_from_reaction_picker(picker_open);
                self.backend.send(Command::React {
                    chat,
                    message,
                    emoji,
                });
            }
            Action::LeaveGroup { chat, archive } => {
                self.dialog = None;
                let ours: Vec<String> = self.our_ids().into_iter().map(str::to_owned).collect();
                if let Some(known) = self.chat_mut(&chat) {
                    known.read_only = true;
                    known.left = true;
                    known.participants.retain(|id| !ours.contains(id));
                }
                // Archiving and closing the open conversation both wait for the
                // phone: a refused leave rolls the mark back, and a chat that
                // archived and closed itself would not come back. The
                // confirmed update does both.
                self.backend.send(Command::LeaveGroup { chat, archive });
            }
            Action::SetArchived(chat, archived) => {
                self.backend.send(Command::SetArchived(chat, archived));
            }
            // The chat leaves the list once the phone confirmed, through
            // `Event::ChatRemoved`.
            Action::DeleteChat(chat) => self.backend.send(Command::DeleteChat(chat)),
            // The messages go once the phone confirmed, through
            // `Event::ChatCleared`; the chat stays either way.
            Action::ClearChat(chat) => self.backend.send(Command::ClearChat(chat)),
            Action::SetPinned(chat, pinned) => {
                if pinned && self.pinned_count() >= self.pin_limit {
                    self.toast(format!("You can only pin {} chats", self.pin_limit));
                    return;
                }
                if let Some(known) = self.chat_mut(&chat) {
                    known.pinned = pinned;
                    known.pinned_at = if pinned {
                        jiff::Timestamp::now().as_millisecond()
                    } else {
                        0
                    };
                }
                self.backend.send(Command::SetPinned(chat, pinned));
            }
            Action::SetMessagePinned {
                chat,
                message,
                pinned,
            } => {
                // WhatsApp keeps three active pins per chat, and the phone
                // replaces an existing one when a fourth arrives. Refuse the
                // fourth here, where the count is already known.
                let now = crate::util::now();
                let active = self.chat_pins.get(&chat).map_or(0, |rows| {
                    rows.iter()
                        .filter(|row| row.expires_at > now && row.id != message)
                        .count()
                });
                if pinned && active >= 3 {
                    self.toast(crate::i18n::gettext(
                        self.locale,
                        "This chat already has three pinned messages",
                    ));
                } else {
                    self.backend.send(Command::SetMessagePinned {
                        chat,
                        message,
                        pinned,
                    });
                }
            }
            Action::SetFavorite(chat, favorite) => {
                if let Some(known) = self.chat_mut(&chat) {
                    known.favorite = favorite;
                    // A new favorite joins the end until the archive numbers it.
                    known.favorite_position = u32::MAX;
                }
                self.backend.send(Command::SetFavorite(chat, favorite));
            }
            Action::ShowDialog(dialog) => {
                self.cancel_contact_dialog_request();
                self.clear_chat_lock_entry();
                if dialog == Dialog::BlockedContacts {
                    self.backend.send(Command::FetchBlocklist);
                }
                if dialog == Dialog::NewChat {
                    self.new_chat_search.clear();
                    self.new_group = None;
                }
                if let Dialog::AddGroupMembers(chat) = &dialog {
                    let Some(existing) = self
                        .chat(chat)
                        .filter(|chat| chat.can_add_members())
                        .map(|chat| chat.participants.clone())
                    else {
                        return;
                    };
                    self.new_chat_search.clear();
                    self.new_group = Some(crate::new_group::Draft::adding(chat.clone(), existing));
                }
                self.emoji_start = None;
                self.mention_start = None;
                if matches!(&dialog, Dialog::CreatePoll(_)) && !self.poll_creating {
                    self.poll_draft = Default::default();
                }
                if matches!(&dialog, Dialog::SendLocation(_)) {
                    self.location_draft.clear();
                }
                if let Dialog::Forward { chat, messages } = &dialog {
                    self.forward_search.clear();
                    self.forward_recipients.clear();
                    self.forward_reviewing = false;
                    // Until the worker has read the messages' forwarding
                    // scores; it refuses a batch over the real limit anyway.
                    self.forward_limit = crate::model::FORWARD_LIMIT;
                    self.backend.send(Command::ForwardLimit {
                        from_chat: chat.clone(),
                        messages: messages.clone(),
                    });
                }
                if dialog == Dialog::PairWithPhone {
                    self.pair_phone.clear();
                }
                if dialog == Dialog::NewContact {
                    self.new_contact_to_phone = self.account().settings.save_contacts_to_phone;
                    self.new_contact_phone.clear();
                    self.new_contact_name.clear();
                    self.new_contact_last.clear();
                    self.new_contact_pending = false;
                }
                self.contact_edit = None;
                self.group_name_edit = None;
                self.group_description_edit = None;
                self.dialog = Some(dialog);
            }
            Action::CloseDialog => {
                if matches!(self.dialog, Some(Dialog::ExportChat { .. }))
                    && self.chat_export.is_some()
                {
                    self.backend.send(Command::CancelChatExport);
                }
                self.cancel_contact_dialog_request();
                self.clear_chat_lock_entry();
                self.dialog = if matches!(
                    self.dialog,
                    Some(Dialog::ConfirmBlock {
                        from_list: true,
                        ..
                    })
                ) {
                    Some(Dialog::BlockedContacts)
                } else {
                    None
                };
                self.invite = None;
                self.forward_search.clear();
                self.forward_recipients.clear();
                self.forward_reviewing = false;
                self.contact_edit = None;
                self.group_name_edit = None;
                self.group_description_edit = None;
                // A group on its way still opens once WhatsApp makes it.
                self.new_group = None;
                self.refocus_composer(ctx);
            }
            Action::EditContact { id, name } => {
                let first = self.contacts.get(&id).and_then(Contact::first_name);
                self.contact_edit = Some(crate::util::editor_names(&name, first));
            }
            Action::SaveContact { id, first, last } => {
                self.contact_edit = None;
                let (full_name, first_name) = compose_name(&first, &last);
                let Some(full_name) = full_name else {
                    return;
                };
                self.backend.send(Command::SaveContact {
                    id,
                    full_name,
                    first_name,
                    to_phone: self.account().settings.save_contacts_to_phone,
                });
            }
            Action::NewContact {
                phone,
                first,
                last,
                to_phone,
            } => {
                let Some(phone) = crate::util::international_phone(&phone) else {
                    self.toast_error(
                        crate::i18n::gettext(
                            self.locale,
                            "Enter a valid international phone number",
                        )
                        .into_owned(),
                    );
                    return;
                };
                self.new_contact_pending = true;
                self.new_contact_sequence = self.new_contact_sequence.wrapping_add(1);
                let request = self.new_contact_sequence;
                self.new_contact_request = Some(request);
                self.new_contact_dialog_request =
                    matches!(self.dialog, Some(Dialog::NewContact)).then_some(request);
                let (full_name, first_name) = compose_name(&first, &last);
                // The dialog's choice starts the next one.
                if let Some(to_phone) = to_phone
                    && full_name.is_some()
                    && to_phone != self.account().settings.save_contacts_to_phone
                {
                    self.account_mut().settings.save_contacts_to_phone = to_phone;
                    self.account_mut().mark_settings_dirty();
                }
                self.backend.send(Command::NewContact {
                    request,
                    phone,
                    full_name,
                    first_name,
                    to_phone: to_phone.unwrap_or(self.account().settings.save_contacts_to_phone),
                });
            }
            Action::ToggleSidebar => self.sidebar_visible = !self.sidebar_visible,
            Action::SetChatFilter(filter) => {
                if self.locked_folder {
                    self.close_locked_folder();
                    self.search.clear();
                    self.search_hits.clear();
                }
                self.chat_filter = filter;
                self.label_filter = None;
                self.show_archived = false;
                self.unread_kept.clear();
                self.remember_list_filter();
            }
            Action::SetCallFilter(filter) => {
                self.call_filter = filter;
                // Kept for the next start, as the chat list's chip is.
                let key = filter.key();
                if self.account().settings.call_filter != key {
                    self.account_mut().settings.call_filter = key;
                    self.account_mut().mark_settings_dirty();
                }
            }
            Action::JoinGroup => {
                use crate::model::InviteState;
                let ready = self.invite.as_ref().and_then(|invite| match &invite.state {
                    InviteState::Ready(info) => {
                        Some((info.id.clone(), invite.code.clone(), info.clone()))
                    }
                    _ => None,
                });
                if let Some((id, code, info)) = ready {
                    if self.chats.iter().any(|chat| chat.id == id) {
                        self.invite = None;
                        self.dialog = None;
                        self.actions.push(Action::OpenChat(id));
                    } else if let Some(invite) = self.invite.as_mut() {
                        invite.state = InviteState::Joining(info);
                        self.backend.send(Command::JoinInvite(code));
                    }
                }
            }
            Action::MuteAllChannels(mute) => {
                let channels: Vec<ChatId> = self
                    .chats
                    .iter()
                    .filter(|chat| chat.is_channel())
                    .map(|chat| chat.id.clone())
                    .collect();
                for chat in channels {
                    self.actions.push(Action::SetMuted(chat, mute.then_some(0)));
                }
            }
            Action::ShowArchived(show) => {
                if self.locked_folder {
                    self.close_locked_folder();
                    self.search.clear();
                    self.search_hits.clear();
                }
                self.show_archived = show;
                self.unread_kept.clear();
            }
            Action::ToggleStarred => {
                // The rail, the list header's Back and Escape all land here. The
                // sidebar has to be open for the list to be visible.
                self.sidebar_visible = true;
                self.show_starred = !self.show_starred;
                if self.show_starred {
                    self.show_archived = false;
                    // The starred list takes the panel the folder held, and
                    // the folder is a locked one: leave it on the way in.
                    if self.locked_folder {
                        self.close_locked_folder();
                        self.search.clear();
                        self.search_hits.clear();
                    }
                    self.backend.send(Command::LoadStarred);
                }
            }
            Action::SelectLabel(label) => self.select_label(label),
            Action::SetChatLabels { chat, labels } => {
                self.backend.send(Command::SetChatLabels { chat, labels });
            }
            Action::CreateLabel { name, color_hex } => {
                let name = name.trim().to_owned();
                if name.is_empty() {
                    return;
                }
                if self.labels.len() >= crate::archive::LABEL_LIMIT {
                    self.toast_error(
                        crate::i18n::gettext(
                            self.locale,
                            "You have {limit} labels, the most WhatsappBro keeps.",
                        )
                        .replace("{limit}", &crate::archive::LABEL_LIMIT.to_string()),
                    );
                    return;
                }
                if let Some(refusal) = self.label_name_refusal(&name, None) {
                    self.toast_error(refusal);
                    return;
                }
                self.backend.send(Command::CreateLabel { name, color_hex });
                self.label_name.clear();
                self.label_color = crate::archive::DEFAULT_COLOR.to_owned();
            }
            Action::UpdateLabel {
                id,
                name,
                color_hex,
            } => {
                let name = name.trim().to_owned();
                if name.is_empty() {
                    return;
                }
                if let Some(refusal) = self.label_name_refusal(&name, Some(&id)) {
                    self.toast_error(refusal);
                    return;
                }
                self.backend.send(Command::UpdateLabel {
                    id,
                    name,
                    color_hex,
                });
            }
            Action::DeleteLabel(id) => {
                self.backend.send(Command::DeleteLabel(id));
                self.label_editing = None;
            }
            // Reading a chat must not pull its row out from under the pointer.
            // Only the filtered list sends this: search results and
            // notifications open chats without keeping them.
            Action::KeepUnread(id) => {
                if self.chat_filter == ChatFilter::Unread {
                    self.unread_kept.insert(id);
                }
            }
            // Ctrl+K and Ctrl+Shift+F search the chat list everywhere; Ctrl+F
            // searches the open chat when there is one.
            Action::FocusSearch => self.actions.push(Action::FocusChatList),
            Action::FocusChatList => {
                // The list search takes over Escape and Enter from the chat's.
                self.close_chat_search();
                self.sidebar_visible = true;
                self.page = Page::Chats;
                self.focus_composer = false;
                self.focus_search = true;
                self.emoji_start = None;
                self.mention_start = None;
            }
            Action::FocusSettingsSearch => {
                self.page = Page::Settings;
                self.focus_settings_search = true;
            }
            Action::SearchSettings(text) => self.settings_search = text,
            Action::FocusComposer => {
                self.focus_search = false;
                self.focus_composer = true;
            }
            Action::ScrollToBottom => {
                self.scroll_to_bottom = true;
                // Ctrl+End and the return-to-bottom button are explicit: they
                // must win over a message bubble's retained keyboard focus.
                self.scroll_to_bottom_forced = true;
                // From the focused message list standing on the newest
                // message, it then follows new messages, as End does.
                if self.messages_focused && self.cursor_on_newest() {
                    self.scroll_to_newest();
                }
            }
            Action::ScrollPage(scroll) => {
                // Reaching the top releases stick-to-bottom, as the wheel and
                // the edge-scroll drag do; reaching the bottom (paging down or
                // End) lets it take over again, so it is left alone here.
                if matches!(scroll, Scroll::PageUp | Scroll::Top) {
                    self.scroll_to_bottom = false;
                }
                self.scroll_page = Some(scroll);
            }
            Action::MessageCursor(step) => {
                use crate::ui::list_nav::Step;
                let Some(chat) = self.open_chat.clone() else {
                    return;
                };
                // The account's field directly, so the window's cursor can
                // change while the messages are borrowed.
                let Some(conversation) = self.accounts[self.active].conversations.get(&chat) else {
                    return;
                };
                let messages = &conversation.messages;
                // The cursor steps through the list's rows, an album being
                // one, as the list resolves it: a cursor naming no loaded
                // message stands on the newest.
                let starts =
                    crate::ui::conversation::row_starts(messages, self.selecting_in(&chat));
                let current = self
                    .message_cursor
                    .get(&chat)
                    .and_then(|id| messages.iter().position(|message| &message.id == id))
                    .map(|index| crate::ui::conversation::row_of(&starts, index))
                    .or(starts.len().checked_sub(1));
                let Some(row) = crate::ui::list_nav::step(current, starts.len(), step) else {
                    return;
                };
                let id = messages[starts[row]].id.clone();
                let newest = row + 1 == starts.len();
                // The reader moved: a replied message still loading does not
                // take the list back later.
                self.pending_follow = None;
                self.message_cursor.insert(chat.clone(), id);
                self.reveal_cursor = true;
                // Home on the oldest loaded message asks for older ones, as
                // scrolling to the top does.
                if step == Step::First && current == Some(0) {
                    self.load_older(&chat, true);
                }
                // However the keys reached the newest message (End, Down,
                // PgDn), the view goes on to the true bottom below it.
                if newest {
                    self.scroll_to_newest();
                } else {
                    self.cursor_followed = None;
                }
            }
            Action::OpenMessageMenu(id) => {
                // The bubble opens its menu when it is next drawn; the
                // current message is brought into view so that it is.
                if let Some(chat) = self.open_chat.clone() {
                    self.open_message_menu = Some((chat, id));
                    self.reveal_cursor = true;
                }
            }
            Action::MessageMenuOpened => self.open_message_menu = None,
            Action::FocusMessages => {
                if self.current_chat().is_some() {
                    // The Calls tab keeps its history beside the chat, as
                    // when a chat opens there, unless a narrow window shows
                    // only the history; every other page gives way to the
                    // chats.
                    if (!matches!(self.page, Page::Calls | Page::Ai))
                        || (self.page == Page::Calls
                            && crate::ui::narrow(ctx)
                            && !self.call_picked())
                        || (self.page == Page::Ai
                            && crate::ui::narrow(ctx)
                            && !self.ai_bot_picked())
                    {
                        self.page = Page::Chats;
                    }
                    self.focus_search = false;
                    self.focus_composer = false;
                    // The list takes focus when it is next drawn.
                    self.focus_messages = true;
                    // On the newest message, it shows the true bottom below
                    // it, as End does.
                    if self.cursor_on_newest() {
                        self.scroll_to_newest();
                    }
                    // Shown as after Tab: the ring goes around the current
                    // message.
                    ctx.data_mut(|data| {
                        data.insert_temp(crate::theme::keyboard_focus_id(), true);
                    });
                } else {
                    self.announcer.say(
                        crate::announcer::Category::Status,
                        crate::i18n::gettext(self.locale, "No chat open"),
                    );
                }
            }
            Action::ScrollTo(id) => {
                self.scroll_to_message(id, true);
            }
            Action::GoToReplied(id) => {
                let Some(chat) = self.open_chat.clone() else {
                    return;
                };
                let loaded = self
                    .conversations
                    .get(&chat)
                    .is_some_and(|conversation| conversation.message(&id).is_some());
                // Not loaded yet: the list keeps its place, rather than fall
                // back to the newest message, and moves once the replied
                // message arrives.
                let asked = self.scroll_to_message(id.clone(), loaded);
                if !loaded {
                    self.pending_follow = Some(PendingFollow {
                        chat,
                        message: id,
                        focus: ctx.memory(|memory| memory.focused()),
                        frame: ctx.cumulative_frame_nr(),
                        asked,
                        answered: false,
                    });
                    let text = crate::i18n::gettext(self.locale, "Loading the replied message");
                    self.announcer.say(crate::announcer::Category::Status, text);
                }
            }
            Action::Search(text) => {
                self.search = text;
                self.search_selected = None;
                // The names and previews compared for the last text are not
                // worth remembering for the next one.
                self.search_keys.borrow_mut().clear();
                let query = self.search.trim().to_owned();
                // Editing the search away from the secret code hides the
                // locked folder again, like leaving the phone's home screen.
                if !self.chat_lock_authenticated() && !self.secret_code_matched() {
                    self.close_locked_folder();
                }
                if query.is_empty() || self.locked_folder_open() || self.secret_code_matched() {
                    self.search_hits.clear();
                    self.search_due = None;
                } else {
                    self.search_due = Some(Instant::now() + SEARCH_DELAY);
                }
            }
            Action::OpenChatSearch => self.open_chat_search(),
            Action::OpenInfo(chat) => self.open_info(chat),
            Action::CloseInfo => {
                self.close_info();
                self.refocus_composer(ctx);
            }
            Action::ShowInfo(view) => {
                if let Some(info) = self.info.as_mut() {
                    // The keyboard follows the view: Back after the media row
                    // opened the media view, the row after Back closed it.
                    self.info_focus = match (info.view, view) {
                        (InfoView::Overview, InfoView::Media(_) | InfoView::Permissions) => {
                            Some(InfoFocus::Back)
                        }
                        (InfoView::Media(_), InfoView::Overview) => Some(InfoFocus::MediaRow),
                        _ => None,
                    };
                    info.view = view;
                }
            }
            Action::RetryInfoMedia => self.request_info_media(),
            Action::CloseContactEdit => self.contact_edit = None,
            Action::CloseChatSearch => {
                self.close_chat_search();
                self.refocus_composer(ctx);
            }
            Action::ChatSearch(query) => {
                self.chat_search = query;
                self.request_chat_search();
            }
            Action::SetChatSearchDay(day) => {
                self.chat_search_day = day;
                self.chat_search_calendar = false;
                if let Some(day) = day {
                    self.chat_search_month = day;
                }
                self.request_chat_search();
            }
            Action::CheckForUpdates => {
                if !self.update_checking && !self.backend.is_offline() {
                    self.update_checking = true;
                    self.last_update_check = Some(Instant::now());
                    self.backend.send(Command::CheckForUpdates { manual: true });
                }
            }
            Action::ShowUpdate => {
                self.show_update = self.update.is_some();
                self.inspect_update();
            }
            Action::CloseUpdate => self.show_update = false,
            Action::DownloadUpdate => self.download_update(),
            Action::InstallUpdate => {
                if matches!(
                    self.update_download,
                    crate::updates::DownloadState::Ready(_)
                ) {
                    let crate::updates::DownloadState::Ready(prepared) = std::mem::replace(
                        &mut self.update_download,
                        crate::updates::DownloadState::Installing,
                    ) else {
                        unreachable!()
                    };
                    self.backend.send(Command::InstallUpdate {
                        prepared,
                        arguments: self.update_arguments.clone(),
                    });
                }
            }
            Action::SetTheme(choice) => {
                self.settings.theme = choice;
                self.settings.custom_theme = None;
                self.settings.custom_theme_cache = None;
                self.mark_settings_dirty();
                self.apply_theme(ctx);
            }
            Action::SetFont(choice) => {
                self.settings.font = choice;
                self.mark_settings_dirty();
                crate::theme::set_font(ctx, choice);
                ctx.request_repaint();
            }
            Action::SetCustomTitlebar(custom) => {
                if self.settings.custom_titlebar != custom {
                    self.settings.custom_titlebar = custom;
                    self.mark_settings_dirty();
                    // The choice is process-wide; tests share one process,
                    // and a window drawn with it would change the layout
                    // of every other test running beside this one.
                    #[cfg(not(test))]
                    fastframe_titlebar::set_enabled(custom);
                    // Decorations are fixed when a window is made. Replace
                    // the window, keeping the chat, the link and any call:
                    // the shell opens the next one at once.
                    if cfg!(any(windows, target_os = "linux")) && !self.window_hidden {
                        self.reopen = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
            Action::SetInterfaceLanguage(choice) => {
                self.settings.interface_language = choice;
                self.locale = crate::i18n::resolve(choice);
                self.mark_settings_dirty();
            }
            Action::SetCustomTheme(filename) => {
                if let Some(theme) = self.custom_themes.find(&filename) {
                    self.settings.custom_theme_cache = Some(theme.clone());
                    self.settings.custom_theme = Some(filename);
                    self.mark_settings_dirty();
                    self.apply_theme(ctx);
                }
            }
            Action::SetWallpaperColor(color) => {
                if self.palette.dark {
                    self.settings.dark_wallpaper_color = color;
                } else {
                    self.settings.wallpaper_color = color;
                }
                self.mark_settings_dirty();
            }
            Action::SetWallpaperDoodles(show) => {
                self.settings.show_wallpaper = show;
                self.mark_settings_dirty();
            }
            Action::PickWallpaperImage => self.backend.send(Command::PickWallpaperImage),
            Action::RemoveWallpaperImage => {
                if self.account_mut().settings.wallpaper_image.take().is_some() {
                    self.account_mut().mark_settings_dirty();
                }
                crate::wallpaper::forget_image(ctx);
                self.backend.send(Command::RemoveWallpaperImage);
            }
            Action::ReloadThemes => self.load_custom_themes(),
            Action::OpenThemesFolder => {
                let directory = self.dirs.config.join("themes");
                std::thread::spawn(move || {
                    if std::fs::create_dir_all(&directory).is_ok() {
                        let _ = open::that(directory);
                    }
                });
            }
            Action::SetShortcutHints(show) => {
                self.settings.show_shortcut_hints = show;
                self.mark_settings_dirty();
            }
            Action::DismissChatLockHint => {
                self.settings.chat_lock_hint_dismissed = true;
                self.mark_settings_dirty();
            }
            Action::OpenLockedFolder => {
                if self.locked_folder_open() || self.secret_code_matched() {
                    self.enter_locked_folder();
                } else {
                    self.clear_chat_lock_entry();
                    self.dialog = Some(Dialog::UnlockLockedChats);
                }
            }
            Action::UnlockLockedFolder(code) => {
                if self.settings.verifies_chat_lock_code(code.trim()) {
                    self.enter_locked_folder();
                } else {
                    self.chat_lock_entry.clear();
                    self.chat_lock_error = true;
                }
            }
            Action::CreateChatLockCode(code) => {
                if self.settings.chat_lock_code_hash.is_none() && !code.trim().is_empty() {
                    self.settings.set_chat_lock_code(Some(code.trim()));
                    self.mark_settings_dirty();
                    self.enter_locked_folder();
                }
            }
            Action::CloseLockedFolder => {
                self.close_locked_folder();
                self.search.clear();
                self.search_hits.clear();
            }
            Action::SetChatLockCode(code) => {
                self.settings.set_chat_lock_code(code.as_deref());
                self.close_locked_folder();
                self.search.clear();
                self.search_hits.clear();
                self.mark_settings_dirty();
            }
            Action::SettingsChanged => self.mark_settings_dirty(),
            Action::SetAccountPrivacy { kind, choice } => {
                // The value lives on the phone: nothing is written without a
                // connection and a snapshot to write against.
                if self.is_connected()
                    && self.account_privacy.editable()
                    && self.account_privacy.begin_set(kind, choice)
                {
                    self.backend
                        .send(Command::SetAccountPrivacy { kind, choice });
                }
            }
            Action::SetNotificationSound { mention, sound } => {
                if mention {
                    self.settings.mention_sound = sound;
                } else {
                    self.settings.message_sound = sound;
                }
                self.mark_settings_dirty();
            }
            Action::PickNotificationSound { mention } => {
                self.backend
                    .send(Command::PickNotificationSound { mention });
            }
            Action::PreviewSound(sound) => crate::notify::play_sound(sound),
            Action::PickDownloadFolder => self.backend.send(Command::PickDownloadFolder),
            Action::SetProfile { name, about } => {
                self.backend.send(Command::SetProfile { name, about });
            }
            Action::PickProfilePicture => self.backend.send(Command::PickProfilePicture),
            Action::EditGroupName(name) => self.group_name_edit = Some(name),
            Action::CloseGroupName => self.group_name_edit = None,
            Action::EditGroupDescription(text) => self.group_description_edit = Some(text),
            Action::CloseGroupDescription => self.group_description_edit = None,
            Action::SetGroupDescription { chat, description } => {
                self.group_description_edit = None;
                self.backend
                    .send(Command::SetGroupDescription { chat, description });
            }
            Action::SetGroupName { chat, name } => {
                self.group_name_edit = None;
                self.group_description_edit = None;
                self.backend.send(Command::SetGroupName { chat, name });
            }
            Action::StartNewGroup => {
                self.new_chat_search.clear();
                self.new_group = Some(Default::default());
            }
            Action::ToggleNewGroupMember(id) => {
                let Some(draft) = self.new_group.as_mut() else {
                    return;
                };
                let adding = !draft.picked(&id);
                if draft.toggle(&id) == crate::new_group::Step::Leave {
                    self.new_group = None;
                } else if adding {
                    // Ready for the next name, as on the phone.
                    self.new_chat_search.clear();
                }
            }
            Action::NewGroupNext => {
                if let Some(draft) = self.new_group.as_mut() {
                    draft.advance();
                }
            }
            Action::NewGroupBack => {
                let adding = self
                    .new_group
                    .as_ref()
                    .is_some_and(|draft| draft.adding.is_some());
                if self
                    .new_group
                    .as_mut()
                    .is_some_and(|draft| draft.back() == crate::new_group::Step::Leave)
                {
                    self.new_group = None;
                    // Add members has no plain list to step back to.
                    if adding {
                        self.actions.push(Action::CloseDialog);
                    }
                }
            }
            Action::PickNewGroupPicture => {
                if self.new_group.is_some() {
                    self.backend.send(Command::PickNewGroupPicture);
                }
            }
            Action::RemoveNewGroupPicture => {
                if let Some(draft) = self.new_group.as_mut() {
                    draft.picture = None;
                }
            }
            Action::CreateGroup => self.create_group(),
            Action::FetchInviteLink(chat) => {
                let asked = self.info_invite.as_ref().is_some_and(|(shown, state)| {
                    shown == &chat && !matches!(state, crate::group_admin::LinkState::Failed(_))
                });
                if !asked && self.chat(&chat).is_some_and(Chat::can_share_invite_link) {
                    self.info_invite = Some((chat.clone(), crate::group_admin::LinkState::Loading));
                    self.backend
                        .send(Command::GroupInviteLink { chat, reset: false });
                }
            }
            Action::CopyInviteLink(chat) => {
                if let Some((_, crate::group_admin::LinkState::Known(link))) = self
                    .info_invite
                    .as_ref()
                    .filter(|(shown, _)| shown == &chat)
                {
                    ctx.copy_text(link.as_str().to_owned());
                    let said = crate::i18n::gettext(self.locale, "Invite link copied");
                    self.toast(said.into_owned());
                }
            }
            Action::ResetInviteLink(chat) => {
                if self.dialog == Some(Dialog::ConfirmResetInviteLink(chat.clone())) {
                    self.dialog = None;
                }
                if self.chat(&chat).is_some_and(Chat::can_manage_group) {
                    self.info_invite = Some((chat.clone(), crate::group_admin::LinkState::Loading));
                    self.backend
                        .send(Command::GroupInviteLink { chat, reset: true });
                }
            }
            Action::AddGroupMembers => {
                let Some(draft) = self.new_group.as_mut().filter(|draft| draft.can_add()) else {
                    return;
                };
                let Some(chat) = draft.adding.clone() else {
                    return;
                };
                draft.creating = true;
                let members = draft.members.clone();
                self.backend
                    .send(Command::AddGroupMembers { chat, members });
            }
            Action::SetGroupPermission {
                chat,
                permission,
                members,
            } => {
                if self.chat(&chat).is_some_and(Chat::can_manage_group) {
                    self.backend.send(Command::SetGroupPermission {
                        chat,
                        permission,
                        members,
                    });
                }
            }
            Action::ChangeGroupMember {
                chat,
                member,
                change,
            } => {
                if matches!(&self.dialog, Some(Dialog::ConfirmRemoveMember { .. })) {
                    self.dialog = None;
                }
                if self.chat(&chat).is_some_and(Chat::can_manage_group) {
                    self.backend.send(Command::ChangeGroupMember {
                        chat,
                        member,
                        change,
                    });
                }
            }
            Action::PickGroupPicture(chat) => self.backend.send(Command::PickGroupPicture(chat)),
            Action::RemoveGroupPicture(chat) => {
                self.backend
                    .send(Command::SetGroupPicture { chat, jpeg: None });
            }
            Action::SetChatSound { chat, sound } => {
                if let Some(known) = self.chat_mut(&chat) {
                    known.notification_sound = sound.clone();
                }
                self.backend.send(Command::SetChatSound { chat, sound });
            }
            Action::PickChatSound(chat) => self.backend.send(Command::PickChatSound(chat)),
            Action::SetChatVoiceSpeed { chat, speed } => self.set_chat_voice_speed(chat, speed),
            Action::SetDisappearingTimer { chat, seconds } => {
                self.backend
                    .send(Command::SetDisappearingTimer { chat, seconds });
            }
            Action::SetDownloadFolder(folder) => {
                self.settings.download_folder = folder.clone();
                self.mark_settings_dirty();
                for account in &self.accounts {
                    account
                        .backend
                        .send(Command::SetDownloadFolder(folder.clone()));
                }
            }
            Action::SetKeepChatsArchived(keep) => {
                self.settings.keep_chats_archived = keep;
                self.mark_settings_dirty();
                for account in &self.accounts {
                    account.backend.send(Command::SetKeepChatsArchived(keep));
                }
            }
            Action::SetProxy(value) => {
                let value = value.trim().to_owned();
                if value == self.settings.proxy {
                    return;
                }
                if !value.is_empty()
                    && let Err(error) = crate::proxy::Proxy::parse(&value)
                {
                    self.toast_error(error);
                    return;
                }
                self.settings.proxy = value.clone();
                self.mark_settings_dirty();
                crate::proxy::configure(&value);
                for account in &self.accounts {
                    account.backend.send(Command::SetProxy(value.clone()));
                }
            }
            Action::SetStartWithSystem(enabled) => {
                let waker = self.waker.clone();
                self.login_item.set(enabled, move || waker.wake());
            }
            Action::ZoomBy(delta) => {
                self.settings.zoom = (self.settings.zoom + delta).clamp(0.6, 2.0);
                self.zoom_applied = false;
                self.mark_settings_dirty();
            }
            Action::ResetZoom => {
                self.settings.zoom = 1.0;
                self.zoom_applied = false;
                self.mark_settings_dirty();
            }
            Action::PairWithPhone(phone) => {
                let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
                if digits.len() < 7 {
                    self.toast_error(
                        "Enter the phone number with its country code, using digits only",
                    );
                } else {
                    self.backend.send(Command::PairWithPhone(digits));
                }
            }
            Action::Unlink => {
                self.dialog = None;
                self.backend.send(Command::Unlink);
            }
            Action::LockApp => self.lock_app(),
            Action::UnlockApp => {
                if let Some(stored) = self.settings.app_lock_hash.clone() {
                    let waker = self.waker.clone();
                    self.app_lock.try_unlock(&stored, move || waker.wake());
                }
            }
            Action::ForgotAppPassword(open) => {
                use crate::app_lock::Forgetting;
                if self.app_lock.forgetting != Forgetting::Unlinking {
                    self.app_lock.forgetting = if open {
                        Forgetting::Confirming
                    } else {
                        Forgetting::No
                    };
                }
            }
            Action::UnlinkLockedApp => {
                // The lock lifts only once WhatsApp has unlinked and the
                // chats are gone (`LinkStatus::LoggedOut`), never before.
                // Every number linked here goes: the lock guards them all.
                if self.app_lock.is_locked() {
                    self.app_lock.forgetting = crate::app_lock::Forgetting::Unlinking;
                    for account in &self.accounts {
                        account.backend.send(Command::Unlink);
                    }
                }
            }
            Action::AppLockForm(mode) => {
                use crate::app_lock::{Form, FormMode};
                // Setting a password must not replace one without it, and
                // changing or removing one needs one to exist.
                let fits = |mode: FormMode| {
                    (mode == FormMode::Set) == self.settings.app_lock_hash.is_none()
                };
                if !self.app_lock.checking() {
                    self.app_lock.form = mode.filter(|mode| fits(*mode)).map(Form::new);
                }
            }
            Action::SubmitAppLockForm => {
                use crate::app_lock::FormMode;
                let stored = self.settings.app_lock_hash.clone();
                let fits = self
                    .app_lock
                    .form
                    .as_ref()
                    .is_some_and(|form| (form.mode == FormMode::Set) == stored.is_none());
                if fits {
                    let waker = self.waker.clone();
                    self.app_lock
                        .submit_form(stored.as_deref(), move || waker.wake());
                } else {
                    self.app_lock.form = None;
                }
            }
            Action::SetAutoLock(after) => {
                self.settings.app_lock_after = after;
                self.app_lock.note_input();
                self.mark_settings_dirty();
            }
            Action::Reconnect => self.backend.send(Command::Reconnect),
            Action::StartOverArchive => {
                self.dialog = None;
                self.backend.send(Command::StartOverArchive);
            }
            Action::Quit => {
                self.quit_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Action::ShowWindow => {
                if self.window_hidden {
                    // The headless loop in `main` will create the window.
                    self.wants_show = true;
                } else if self.wayland && self.raise_on_compositor() {
                    // The compositor (niri) focused the existing window and
                    // switched to its workspace, so nothing is reopened.
                } else if self.wayland {
                    // Wayland drops a programmatic focus or unminimize
                    // request, so a minimized or covered window cannot come
                    // forward that way. Close it and let the shell open a
                    // fresh one at once: the compositor raises a new toplevel,
                    // and a notification click lands on a visible window.
                    self.reopen = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    // Focus alone leaves a minimized window where it is on
                    // Windows, so restore it first.
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
            Action::HideWindow => {
                if self.tray_shown() {
                    self.hide_intent = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            // Route through the configured window-close behavior.
            Action::CloseWindow => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::SwitchAccount(id) => self.switch_account(&id),
            Action::CycleAccount(step) => self.cycle_account(step, Instant::now()),
            Action::AddAccount => self.add_account(),
            Action::CancelAddAccount => {
                // Back to the account the window showed before; leaving an
                // unlinked new account removes it.
                if self.adding_account
                    && let Some(back) = self.account_before_adding.clone().or_else(|| {
                        self.accounts
                            .iter()
                            .find(|account| account.id != self.account().id)
                            .map(|account| account.id.clone())
                    })
                {
                    self.switch_account(&back);
                }
            }
            Action::RemoveAccount(id) => self.remove_account(id),
            Action::ClearMediaCache(id) => {
                if let Some(account) = self.accounts.iter_mut().find(|known| known.id == id) {
                    account.storage_token += 1;
                    account.storage_clearing = true;
                    let token = account.storage_token;
                    account.backend.send(Command::ClearMediaCache { token });
                }
            }
            Action::SetAccountNotifications(id, on) => {
                if let Some(account) = self.accounts.iter_mut().find(|known| known.id == id)
                    && account.settings.notifications != on
                {
                    account.settings.notifications = on;
                    account.mark_settings_dirty();
                }
            }
            _ => unreachable!("handled in apply"),
        }
    }
}
