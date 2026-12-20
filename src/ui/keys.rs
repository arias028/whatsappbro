//! Keyboard shortcuts.

use egui::{Key, Modifiers};

use crate::app::App;
use crate::model::{Action, Chat, ChatId, Dialog, InfoView, Page, Scroll};

/// Whether Home, End and Ctrl+End scroll the open chat rather than move the
/// cursor of the focused text field (#456).
fn jump_keys_reach_chat(editing_text: bool, composer_focused: bool, composer_empty: bool) -> bool {
    !editing_text || (composer_focused && composer_empty)
}

/// Routes keyboard commands to actions, respecting overlays and text focus.
pub fn handle(app: &mut App, ctx: &egui::Context) {
    // A focused menu takes what is typed before any shortcut sees it.
    super::widgets::menu_letters(ctx);
    if app.picture_edit.is_some() {
        editor_keys(app, ctx);
        return;
    }
    if app.image_preview.is_some() {
        video_keys(app, ctx);
        preview_keys(app, ctx);
        return;
    }
    if app.sticker_view.is_some() {
        sticker_view_keys(app, ctx);
        return;
    }
    if app.page == Page::Music || app.music_modal_open() {
        return;
    }
    if app.status_viewer.is_some() || app.status_composer.is_some() {
        if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            if let Some(viewer) = app.status_viewer.as_mut()
                && (viewer.menu_open || viewer.show_reactions)
            {
                viewer.menu_open = false;
                viewer.show_reactions = false;
            } else {
                app.status_viewer = None;
                app.status_composer = None;
                app.actions.push(Action::StopStatusVideo);
            }
        }
        return;
    }
    let editing_text = ctx.text_edit_focused();
    let find = find_action(app);
    let archive = archive_action(app);
    let next_account = next_account_action(app);
    let composer_focused = ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text")));
    // Home/End (and Ctrl+End) move the text cursor in a field with text in
    // it, as in any editor; they scroll the chat only from an empty composer
    // or with no field focused.
    let jump_allowed =
        jump_keys_reach_chat(editing_text, composer_focused, app.composer.is_empty());
    let mut actions = Vec::new();
    ctx.input_mut(|input| {
        // The message list's key counts only with its modifier alone:
        // `consume_key` would also take Alt+Shift+2, and on macOS
        // Command+Control+2, which is Command+2's chat.
        let messages_key_free = input.events.iter().any(|event| {
            matches!(
                event,
                egui::Event::Key {
                    key: Key::Num2,
                    pressed: true,
                    modifiers,
                    ..
                } if messages_modifier_alone(*modifiers)
            )
        });
        let mut key = |modifiers: Modifiers, key: Key, action: Action| {
            if input.consume_key(modifiers, key) {
                actions.push(action);
            }
        };
        // Checked first: a plain Ctrl+F binding also matches Ctrl+Shift+F.
        key(
            Modifiers::COMMAND | Modifiers::SHIFT,
            Key::F,
            Action::FocusSearch,
        );
        key(Modifiers::COMMAND, Key::F, find);
        // Before Ctrl+L, which would also match it with Shift held.
        if app.settings.app_lock_hash.is_some() {
            key(
                Modifiers::COMMAND | Modifiers::SHIFT,
                Key::L,
                Action::LockApp,
            );
        }
        key(Modifiers::COMMAND, Key::K, Action::FocusSearch);
        if let Some(next_account) = next_account {
            key(Modifiers::COMMAND | Modifiers::SHIFT, Key::A, next_account);
        }
        if app.is_linked() {
            key(
                Modifiers::COMMAND,
                Key::N,
                Action::ShowDialog(Dialog::NewChat),
            );
        }
        if !editing_text {
            key(
                Modifiers::NONE,
                Key::Questionmark,
                Action::ShowDialog(Dialog::Shortcuts),
            );
        }
        if app.chat_view()
            && app.open_chat.is_some()
            && app.dialog.is_none()
            && !app.show_update
            && app.picker.is_none()
            && app.reaction_target.is_none()
            && app.recording.is_none()
        {
            key(Modifiers::COMMAND, Key::L, Action::FocusComposer);
        }
        if let Some(archive) = archive {
            key(Modifiers::COMMAND, Key::E, archive);
        }
        key(Modifiers::COMMAND, Key::B, Action::ToggleSidebar);
        key(Modifiers::COMMAND, Key::Comma, Action::ToggleSettings);
        key(Modifiers::COMMAND, Key::Q, Action::Quit);
        key(Modifiers::COMMAND, Key::W, Action::CloseWindow);
        key(
            Modifiers::COMMAND,
            Key::Slash,
            Action::ShowDialog(Dialog::Shortcuts),
        );
        key(Modifiers::COMMAND, Key::Plus, Action::ZoomBy(0.1));
        key(Modifiers::COMMAND, Key::Equals, Action::ZoomBy(0.1));
        key(Modifiers::COMMAND, Key::Minus, Action::ZoomBy(-0.1));
        key(Modifiers::COMMAND, Key::Num0, Action::ResetZoom);
        if jump_allowed {
            key(Modifiers::COMMAND, Key::End, Action::ScrollToBottom);
        }
        // Alt+2 goes to the message list. On macOS it is Control+2:
        // Command+1 to 9 open chats there, and Option with a digit types
        // characters some keyboard layouts need, such as # and €.
        if app.dialog.is_none()
            && !app.show_update
            && app.picker.is_none()
            && app.reaction_target.is_none()
            && app.recording.is_none()
            // The call screen covers the chats.
            && (app.call.is_none() || app.call_surface_hidden)
            && messages_key_free
        {
            key(
                if cfg!(target_os = "macos") {
                    Modifiers::CTRL
                } else {
                    Modifiers::ALT
                },
                Key::Num2,
                Action::FocusMessages,
            );
        }
        // The rail's Chats and Calls, by the digit's place on the keyboard:
        // with Shift held, layouts report the digits as their symbols.
        // Ctrl+1..9 without Shift open chats by their place in the list.
        if app.is_linked() {
            match take_destination(input) {
                Some(1) => actions.extend(super::rail::Destination::Chats.actions(app)),
                Some(2) => actions.extend(super::rail::Destination::Calls.actions(app)),
                _ => {}
            }
        }
    });
    drop_shortcut_text(ctx);
    // Escape cancels the topmost state. Menus handle Escape themselves.
    let menu_open = egui::Popup::is_any_open(ctx);
    let search_focused = ctx.memory(|memory| memory.has_focus(egui::Id::new("chat-search")));
    if app.chat_view()
        && app.selection.as_ref().is_some_and(|(chat, selected)| {
            app.open_chat.as_ref() == Some(chat) && !selected.is_empty()
        })
        && app.dialog.is_none()
        && !app.show_update
        && app.picker.is_none()
        && app.reaction_target.is_none()
        && app.recording.is_none()
        && !app.chat_search_calendar
        && !menu_open
        // The selection bar replaces the composer. Its previous frame's
        // focus must not swallow Copy before egui drops that hidden field.
        && (!editing_text || composer_focused)
        && ctx.input(|input| input.events.iter().any(is_copy_event))
        && let Some(text) = super::conversation::selected_text(app)
    {
        // Native clipboard commands arrive as Event::Copy, including Copy
        // from the macOS menu. Consume only when we have text to export;
        // otherwise leave Copy available to egui's text-selection hook.
        ctx.input_mut(|input| {
            input.events.retain(|event| !is_copy_event(event));
        });
        actions.push(Action::CopyText(text));
    }
    // The focused message list takes the arrows, Home, End and the page keys
    // to move its current message, ahead of the scrolling below.
    if app.chat_view()
        && app.dialog.is_none()
        && !app.show_update
        && app.picker.is_none()
        && app.reaction_target.is_none()
        && (app.call.is_none() || app.call_surface_hidden)
        && !menu_open
        && let Some(chat) = app.open_chat.clone()
        && ctx.memory(|memory| memory.has_focus(crate::ui::conversation::messages_list_id(&chat)))
        && let Some(step) =
            crate::ui::list_nav::take_step(ctx, || app.message_page_rows(ctx, &chat))
    {
        actions.push(Action::MessageCursor(step));
    }
    // The focused list's current message takes the keys that act on it.
    if app.dialog.is_none()
        && !app.show_update
        && app.picker.is_none()
        && app.reaction_target.is_none()
        && app.recording.is_none()
        && !menu_open
        // The call screen covers the chats.
        && (app.call.is_none() || app.call_surface_hidden)
        && let Some((chat, id)) = focused_message(app, ctx)
    {
        let taken = message_keys(app, ctx, &chat, &id);
        if !taken.is_empty() {
            // Acting from the keyboard is keyboard navigation, as Tab is:
            // the focus these keys move (into the menu, the picker, the
            // input, a dialog) is shown.
            ctx.data_mut(|data| data.insert_temp(crate::theme::keyboard_focus_id(), true));
            actions.extend(taken);
        }
    }
    // PgUp/PgDn/Home/End scroll the open chat. PgUp/PgDn also work while the
    // composer has focus, since egui's TextEdit does not handle them itself;
    // Home/End keep moving the text cursor in a non-empty field, as ↑ keeps
    // its normal meaning outside an empty composer.
    if app.chat_view()
        && app.open_chat.is_some()
        && app.dialog.is_none()
        && !app.show_update
        && app.picker.is_none()
        && app.reaction_target.is_none()
        && !menu_open
    {
        ctx.input_mut(|input| {
            if take_plain(input, Key::PageUp) {
                actions.push(Action::ScrollPage(Scroll::PageUp));
            }
            if take_plain(input, Key::PageDown) {
                actions.push(Action::ScrollPage(Scroll::PageDown));
            }
            if jump_allowed {
                if take_plain(input, Key::Home) {
                    actions.push(Action::ScrollPage(Scroll::Top));
                }
                if take_plain(input, Key::End) {
                    actions.push(Action::ScrollPage(Scroll::Bottom));
                }
            }
        });
    }
    let escape = (!menu_open || app.reaction_target.is_some())
        && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
    if escape {
        if app.show_update {
            actions.push(Action::CloseUpdate);
        } else if app.dialog.is_some() {
            actions.push(Action::CloseDialog);
        } else if app.recording.is_some() {
            actions.push(Action::CancelRecording);
        } else if app.picker.is_some() || app.reaction_target.is_some() {
            actions.push(Action::ClosePicker);
        } else if app.selection.is_some() {
            // Taken here, the key never reaches the selection bar, and
            // would otherwise fall through to closing the chat.
            actions.push(Action::CancelSelection);
        } else if app.show_starred {
            actions.push(Action::ToggleStarred);
        } else if app.chat_search_visible() && app.chat_search_calendar {
            // The day filter first, then the pane it hangs from.
            app.chat_search_calendar = false;
        } else if app.chat_search_visible() && !composer_focused {
            actions.push(Action::CloseChatSearch);
        } else if app.emoji_start.is_some() {
            actions.push(Action::CloseEmojiSuggestions);
        } else if app.mention_start.is_some() {
            actions.push(Action::CloseMentions);
        } else if !app.pending.is_empty() {
            actions.push(Action::ClearPending);
        } else if app.editing.is_some() {
            actions.push(Action::CancelEdit);
        } else if app.reply_to.is_some() {
            actions.push(Action::CancelReply);
        } else if app.call_fullscreen {
            // The window shrinks back first, and only then does the next Escape put the surface
            // aside. Neither one ends the call; only the hang-up button does that.
            actions.push(Action::ToggleCallFullscreen);
        } else if app.call_surface_open() {
            // The same move the surface's own button makes: the call keeps running, and the bar at
            // the bottom of the chat offers the way back.
            actions.push(Action::LeaveCallSurface);
        } else if app.info_visible() && app.group_name_edit.is_some() {
            // Cancels the group rename and keeps the panel open.
            actions.push(Action::CloseGroupName);
        } else if app.info_visible() && app.group_description_edit.is_some() {
            actions.push(Action::CloseGroupDescription);
        } else if app.info_visible() && app.contact_edit.is_some() {
            actions.push(Action::CloseContactEdit);
        } else if app.info_visible() {
            // After what the composer was in the middle of: the media view
            // goes back to the overview, and the overview closes the panel.
            let media = matches!(
                app.info.as_ref().map(|info| info.view),
                Some(InfoView::Media(_))
            );
            actions.push(if media {
                Action::ShowInfo(InfoView::Overview)
            } else {
                Action::CloseInfo
            });
        } else if app.page == Page::Wallpaper {
            actions.push(Action::Open(Page::Settings));
        } else if app.page == Page::Settings && !app.settings_search.is_empty() {
            actions.push(Action::SearchSettings(String::new()));
        } else if app.page == Page::Calls && app.new_call {
            actions.push(Action::ShowNewCall(false));
        } else if app.page == Page::Calls && super::narrow(ctx) && app.call_picked() {
            // A narrow window shows the picked call's chat over the history:
            // Escape goes back to it, as the chat's Back does.
            actions.push(Action::CloseChat);
        } else if app.page == Page::Ai && super::narrow(ctx) && app.ai_bot_picked() {
            actions.push(Action::CloseChat);
        } else if matches!(app.page, Page::Settings | Page::Calls | Page::Status | Page::Ai) {
            actions.push(Action::Open(Page::Chats));
        } else if search_focused || !app.search.is_empty() {
            if !app.search.is_empty() {
                actions.push(Action::Search(String::new()));
            }
            if app.open_chat.is_some() {
                actions.push(Action::FocusComposer);
            }
        } else if app.chat_search_visible() {
            actions.push(Action::CloseChatSearch);
        } else if app.open_chat.is_some() {
            actions.push(Action::CloseChat);
        } else if app.locked_folder {
            actions.push(Action::CloseLockedFolder);
        }
    }
    if escape {
        keep_focus_on_escape(app, ctx);
    }
    // Enter sends a recording because the text field is hidden.
    if app.recording.is_some()
        && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter))
    {
        actions.push(Action::SendRecording);
    }
    // Alt+Up/Down switches chats without leaving the composer, and so do
    // Ctrl+Shift+[ and Ctrl+Shift+], WhatsApp's own keys. With Shift held,
    // US-style layouts report the brackets as braces, so both spellings
    // count; a layout with another character on the shifted key has Alt.
    let step = ctx.input_mut(|input| {
        let brackets = Modifiers::COMMAND | Modifiers::SHIFT;
        let mut pressed = |modifiers: Modifiers, keys: &[Key]| {
            keys.iter().any(|key| input.consume_key(modifiers, *key))
        };
        if pressed(Modifiers::ALT, &[Key::ArrowDown])
            || pressed(brackets, &[Key::CloseBracket, Key::CloseCurlyBracket])
        {
            1
        } else if pressed(Modifiers::ALT, &[Key::ArrowUp])
            || pressed(brackets, &[Key::OpenBracket, Key::OpenCurlyBracket])
        {
            -1
        } else {
            0
        }
    });
    // Numbered shortcuts use the same ordering and filters as the sidebar.
    let number = if app.page == Page::Chats
        && app.dialog.is_none()
        && !app.show_update
        && app.picker.is_none()
        && app.reaction_target.is_none()
        && app.recording.is_none()
        && !menu_open
    {
        ctx.input_mut(take_chat_number)
    } else {
        None
    };
    if step != 0 || number.is_some() {
        // Switching chats from the keyboard is keyboard navigation, as Tab
        // is: a chat without a message field then hands its focus to the
        // message list rather than to nothing.
        ctx.data_mut(|data| data.insert_temp(crate::theme::keyboard_focus_id(), true));
        let visible = app.visible_chats();
        if !visible.is_empty() {
            let current = app
                .open_chat
                .as_ref()
                .and_then(|open| visible.iter().position(|chat| chat.id == *open));
            let next = number.unwrap_or_else(|| match current {
                Some(index) => (index as i64 + step).rem_euclid(visible.len() as i64) as usize,
                None => 0,
            });
            if let Some(next) = visible.get(next).map(|chat| chat.id.clone()) {
                if number.is_some() {
                    app.search_selected = None;
                }
                // Stepping through the Unread list must not shift it underfoot.
                if app.search.trim().is_empty() && !app.show_archived {
                    actions.push(Action::KeepUnread(next.clone()));
                }
                app.scroll_chat_into_view = Some(next.clone());
                actions.push(Action::OpenChat(next));
            }
        }
    }
    // Arrow Up in an empty, focused composer edits the user's most recent
    // message, as WhatsApp does. The key keeps its normal meaning everywhere
    // else: it navigates open overlays and moves the cursor in a non-empty
    // field.
    let edit_previous = composer_focused
        && app.chat_view()
        && app.open_chat.is_some()
        && app
            .open_chat
            .as_deref()
            .and_then(|id| app.chat(id))
            .is_some_and(Chat::can_send)
        && app.composer.is_empty()
        && app.pending.is_empty()
        && app.editing.is_none()
        && app.picker.is_none()
        && app.reaction_target.is_none()
        && app.dialog.is_none()
        && !app.show_update
        && app.recording.is_none()
        && !menu_open
        && ctx.input_mut(|input| take_plain(input, Key::ArrowUp));
    if let Some(id) = edit_previous.then(|| app.previous_own_editable()).flatten() {
        actions.push(Action::Edit(id));
    }
    app.actions.extend(actions);
}

/// Recognizes native Copy and plain Command/Ctrl+C presses.
fn is_copy_event(event: &egui::Event) -> bool {
    matches!(event, egui::Event::Copy)
        || matches!(event, egui::Event::Key {
            key: Key::C, pressed: true, modifiers, ..
        } if (modifiers.command || modifiers.ctrl)
            && !modifiers.alt && !modifiers.shift)
}

/// The open chat's current message while its message list has keyboard
/// focus: the message the cursor names, or the newest when it names none
/// loaded, as the list itself resolves it. An album is one row, named by
/// its first item. The Calls tab shows the open chat beside its history, so
/// its list counts there too; a narrow window showing only the history has
/// no list on screen, and so none with focus.
pub fn focused_message(app: &App, ctx: &egui::Context) -> Option<(ChatId, String)> {
    use crate::ui::conversation::{row_of, row_starts};
    if !app.chat_view() {
        return None;
    }
    let chat = app.open_chat.as_ref()?;
    if !ctx.memory(|memory| memory.has_focus(crate::ui::conversation::messages_list_id(chat))) {
        return None;
    }
    let messages = &app.conversations.get(chat)?.messages;
    let index = app
        .message_cursor
        .get(chat)
        .and_then(|id| messages.iter().position(|message| &message.id == id))
        .or(messages.len().checked_sub(1))?;
    let starts = row_starts(messages, app.selecting_in(chat));
    let first = starts.get(row_of(&starts, index)).copied().unwrap_or(index);
    Some((chat.clone(), messages.get(first)?.id.clone()))
}

/// Takes this frame's key for the focused message `id`, if any, and returns
/// what it does: each key is the message menu's item of the same name, with
/// the same conditions, so the keys never offer what the menu does not.
/// Shift+F10 opens the menu itself: egui never reports the Applications
/// key. Enter opens no message's menu: only a call, whose menu is all it
/// offers, opens it on Space or Enter too. A key whose item the menu does
/// not offer does nothing, except Shift+Delete, which says why.
fn message_keys(app: &mut App, ctx: &egui::Context, chat: &str, id: &str) -> Vec<Action> {
    use crate::ui::conversation as view;
    // Every key below is a press: a frame without one has nothing to take.
    // On Windows, Shift+Delete arrives as Cut alone.
    if !ctx.input(|input| {
        input.events.iter().any(|event| {
            matches!(
                event,
                egui::Event::Key { pressed: true, .. } | egui::Event::Cut
            )
        })
    }) {
        return Vec::new();
    }
    // While this chat selects messages, a key acting on one message would
    // act behind the selection's back, and the bubbles draw no menu then: one
    // asked for would open only once the selection ends. The keys that move
    // the list still move it.
    if app.selecting_in(chat) {
        return Vec::new();
    }
    let Some(message) = app
        .conversations
        .get(chat)
        .and_then(|conversation| conversation.message(id))
    else {
        return Vec::new();
    };
    // A call in the chat is a record: its menu only calls back, so Space and
    // Enter open that menu and the other keys that act on a message leave it
    // alone.
    let record = matches!(message.content, crate::model::Content::Call { .. });
    let mut actions = Vec::new();
    let mut revoke_refused = None;
    ctx.input_mut(|input| {
        if take_exact(input, Modifiers::SHIFT, Key::F10) {
            actions.push(Action::OpenMessageMenu(id.to_owned()));
        } else if record {
            // Nothing else acts on a call.
            if take_space_or_enter(input) {
                actions.push(Action::OpenMessageMenu(id.to_owned()));
            }
        } else if take_plain(input, Key::R) {
            if view::can_reply(&message.content) {
                actions.push(Action::Reply(id.to_owned()));
                actions.push(Action::FocusComposer);
            }
        } else if let Some(quoted) = &message.quoted
            && take_plain_once(input, Key::G)
        {
            // The quote's jump: the list moves to the replied message, once
            // for a key held down.
            actions.push(view::quote_key_action(quoted));
        } else if take_plain(input, Key::E) {
            actions.push(view::open_reaction_picker_action(chat, id, true));
        } else if take_plain(input, Key::C) {
            let names = |mention: &str| app.mention_name(mention);
            actions.extend(view::copy_key_action(message, &names));
        } else if take_plain(input, Key::F) {
            if crate::app::can_select(&message.content) {
                actions.push(view::forward_action(chat, id));
            }
        } else if take_delete(input, Modifiers::SHIFT) {
            // Never a deletion: the confirmation that "Delete for everyone"
            // opens, where the menu offers it.
            match view::revoke_blocker(message, crate::util::now()) {
                None => actions.push(view::delete_for_everyone_action(chat, id)),
                Some(blocker) => revoke_refused = Some(blocker),
            }
        } else if take_delete(input, Modifiers::NONE) {
            // Never a deletion: the confirmation that "Delete for me" opens.
            actions.push(view::delete_for_me_action(chat, id));
        }
    });
    if let Some(blocker) = revoke_refused {
        let text = view::revoke_refusal_said(app.locale, blocker);
        app.announcer.say(crate::announcer::Category::Status, text);
    }
    actions
}

/// Takes this frame's first press of the Delete key with exactly
/// `modifiers`. A Mac's Delete key is Backspace, and Fn with it is Delete.
/// On Windows egui reports Shift+Delete as Cut, with no key, so a Cut while
/// Shift alone is held is that press; Ctrl+X, also Cut, is left alone.
fn take_delete(input: &mut egui::InputState, modifiers: Modifiers) -> bool {
    if take_exact(input, modifiers, Key::Delete)
        || (cfg!(target_os = "macos") && take_exact(input, modifiers, Key::Backspace))
    {
        return true;
    }
    if !cfg!(target_os = "windows") || modifiers != Modifiers::SHIFT || input.modifiers != modifiers
    {
        return false;
    }
    let mut taken = false;
    input.events.retain(|event| {
        let cut = !taken && matches!(event, egui::Event::Cut);
        taken |= cut;
        !cut
    });
    taken
}

/// Takes an exact Command/Ctrl+1..9 press, leaving modified number keys alone.
fn take_chat_number(input: &mut egui::InputState) -> Option<usize> {
    let keys = [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
        Key::Num7,
        Key::Num8,
        Key::Num9,
    ];
    let mut number = None;
    input.events.retain(|event| {
        if number.is_none()
            && let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            && modifiers.matches_exact(Modifiers::COMMAND)
            && let Some(index) = keys.iter().position(|candidate| candidate == key)
        {
            number = Some(index);
            return false;
        }
        true
    });
    number
}

/// Takes Ctrl+Shift+1 or Ctrl+Shift+2 (Cmd on macOS), the rail's Chats and
/// Calls, and says which. It goes by the key's place on the keyboard: with
/// Shift held, each layout reports the digit as a symbol of its own.
fn take_destination(input: &mut egui::InputState) -> Option<u8> {
    let mut destination = None;
    input.events.retain(|event| {
        if destination.is_none()
            && let egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                ..
            } = event
            && modifiers.matches_exact(Modifiers::COMMAND | Modifiers::SHIFT)
        {
            destination = match physical_key.unwrap_or(*key) {
                Key::Num1 => Some(1),
                Key::Num2 => Some(2),
                _ => None,
            };
            return destination.is_none();
        }
        true
    });
    destination
}

/// Removes this frame's first plain (unmodified) press of `key`, if any, and
/// reports whether one was found. `consume_key` is unsuitable here: it also
/// matches the key with Shift or Alt held, and a plain binding must leave
/// those combinations, such as Shift+Home for text selection, alone.
pub(crate) fn take_plain(input: &mut egui::InputState, key: Key) -> bool {
    take_exact(input, Modifiers::NONE, key)
}

/// [`take_plain`] for a key that acts once however long it is held: its
/// first press counts, and a repeat is taken without acting, so nothing
/// else acts on it either.
fn take_plain_once(input: &mut egui::InputState, key: Key) -> bool {
    let mut taken = None;
    input.events.retain(|event| {
        if taken.is_some() {
            return true;
        }
        if let egui::Event::Key {
            key: found,
            pressed: true,
            repeat,
            modifiers,
            ..
        } = event
            && *found == key
            && *modifiers == Modifiers::NONE
        {
            taken = Some(!repeat);
            return false;
        }
        true
    });
    taken.unwrap_or(false)
}

/// Removes this frame's first press of `key` with exactly `modifiers`, if
/// any, and reports whether one was found.
pub(crate) fn take_exact(input: &mut egui::InputState, modifiers: Modifiers, key: Key) -> bool {
    let wanted = modifiers;
    let mut taken = false;
    input.events.retain(|event| {
        if taken {
            return true;
        }
        let matches = matches!(
            event,
            egui::Event::Key {
                key: found,
                pressed: true,
                modifiers,
                ..
            } if *found == key && *modifiers == wanted
        );
        taken |= matches;
        !matches
    });
    taken
}

/// Takes this frame's first plain Space or, failing that, its first plain
/// Enter: the message list's current message takes the two alike, a held
/// key acting on each repeat.
fn take_space_or_enter(input: &mut egui::InputState) -> bool {
    take_plain(input, Key::Space) || take_plain(input, Key::Enter)
}

/// Handles keys while the image preview is open. No chat shortcut runs, and
/// typing and clipboard input are swallowed; Left/Right browse photos, while
/// Tab, Enter, Space and Up/Down stay for the preview's own controls.
fn preview_keys(app: &mut App, ctx: &egui::Context) {
    let mut actions = Vec::new();
    ctx.input_mut(|input| {
        if input.consume_key(Modifiers::NONE, Key::Escape) {
            actions.push(Action::CloseImagePreview);
        }
        let copy_shortcut = input.consume_key(Modifiers::COMMAND, Key::C)
            || input.consume_key(Modifiers::CTRL, Key::C);
        // The header leaves the copy action out while a clip is on screen, so
        // the shortcut does the same: copying a clip would decode a video as an
        // image and fail.
        if copy_shortcut
            && let Some(preview) = &app.image_preview
            && let Some(path) = preview.path()
            && !preview.shows_video(&app.viewer_media)
        {
            actions.push(Action::CopyImage(path.to_owned()));
        }
        let mut event_actions = Vec::new();
        for event in &input.events {
            if let egui::Event::Key {
                key,
                modifiers,
                pressed: true,
                ..
            } = event
            {
                event_actions.extend(crate::image_preview::preview_action(*key, *modifiers));
            }
        }
        // A clip has no zoom, as its header has no zoom controls.
        let clip = app
            .image_preview
            .as_ref()
            .is_some_and(|preview| preview.shows_video(&app.viewer_media));
        if clip {
            event_actions.retain(|action| {
                !matches!(
                    action,
                    Action::ZoomImageIn
                        | Action::ZoomImageOut
                        | Action::FitImage
                        | Action::ImageActualSize
                )
            });
        }
        actions.extend(event_actions);
        input
            .events
            .retain(|event| !crate::image_preview::consumes_key(event));
    });
    app.actions.extend(actions);
}

/// Keeps keyboard focus where it was on an Escape in the window itself,
/// anywhere in the app, after keyboard navigation or with a screen reader
/// attached; a dialog or the update notice keep their own handling of it.
/// egui lets go of focus on a plain Escape at the start of the pass, before
/// anything is drawn, unless the focused widget claims the key, and a screen
/// reader then hears focus fall to the window. Given back in this pass,
/// which draws the widget again, focus stays on it while Escape still does
/// what `handle` gives it to do: it closes or clears the topmost thing, up
/// to the open chat itself. When that takes the focused widget away, as
/// closing the chat does, focus goes with it once the widget is no longer
/// drawn, as before; with nothing to close, focus stays where it was.
fn keep_focus_on_escape(app: &App, ctx: &egui::Context) {
    if app.dialog.is_some() || app.show_update || ctx.memory(|memory| memory.focused().is_some()) {
        return;
    }
    // Only for the keyboard: a pointer user who clicked into a field sees
    // it let go on Escape, as egui does.
    if escape_keeps_focus(ctx)
        && let Some(id) = focus_before_escape(ctx)
    {
        ctx.memory_mut(|memory| memory.request_focus(id));
    }
}

/// The widget that had focus when this pass began, among those the last
/// pass drew.
fn focus_before_escape(ctx: &egui::Context) -> Option<egui::Id> {
    let drawn: Vec<egui::Id> = ctx.viewport(|viewport| {
        viewport
            .prev_pass
            .widgets
            .layers()
            .flat_map(|(_, widgets)| widgets.iter().map(|widget| widget.id))
            .collect()
    });
    ctx.memory(|memory| {
        drawn
            .into_iter()
            .find(|id| memory.had_focus_last_frame(*id))
    })
}

/// Whether Escape keeps focus where it was: after keyboard navigation, or
/// with a screen reader attached, which always hears where focus goes.
fn escape_keeps_focus(ctx: &egui::Context) -> bool {
    keyboard_or_reader(ctx)
}

/// Whether focus is followed: after keyboard navigation, or with a screen
/// reader attached, which always hears where focus goes. A pointer user
/// sees focus move only on a text field, as its caret and outline.
pub(crate) fn keyboard_or_reader(ctx: &egui::Context) -> bool {
    let keyboard = ctx.data(|data| {
        data.get_temp::<bool>(crate::theme::keyboard_focus_id())
            .unwrap_or(false)
    });
    // A node builder exists only while AccessKit is on.
    let screen_reader = ctx
        .accesskit_node_builder(egui::accesskit_root_id(), |_| ())
        .is_some();
    keyboard || screen_reader
}

/// Drops the text of a digit shortcut taken this frame: a digit with Alt,
/// or with Control on macOS, such as Alt+2. Windows delivers Alt+2 as the
/// key and as the text "2": with the key taken by its shortcut, the text
/// would still reach a focused field and be typed there. Control with a
/// digit types nothing.
fn drop_shortcut_text(ctx: &egui::Context) {
    let held = |modifiers: &Modifiers| {
        if cfg!(target_os = "macos") {
            modifiers.ctrl
        } else {
            modifiers.alt
        }
    };
    ctx.input_mut(|input| {
        // Taken: in this frame's input, but no longer among its events.
        let taken: Vec<&str> = input
            .raw
            .events
            .iter()
            .filter(|event| !input.events.contains(event))
            .filter_map(|event| match event {
                egui::Event::Key {
                    key:
                        key @ (Key::Num0
                        | Key::Num1
                        | Key::Num2
                        | Key::Num3
                        | Key::Num4
                        | Key::Num5
                        | Key::Num6
                        | Key::Num7
                        | Key::Num8
                        | Key::Num9),
                    pressed: true,
                    modifiers,
                    ..
                } if held(modifiers) => Some(key.name()),
                _ => None,
            })
            .collect();
        for digit in taken {
            if let Some(index) = input
                .events
                .iter()
                .position(|event| matches!(event, egui::Event::Text(text) if text == digit))
            {
                input.events.remove(index);
            }
        }
    });
}

/// Handles keys while the cropper covers the window: Escape leaves the
/// staged picture alone, Enter keeps the crop. Enter on a focused button
/// the reader can reach, the cropper's own or the window's above it,
/// presses that button instead, as anywhere else, so Enter on Cancel
/// cancels and Enter on Turn left turns the picture. A control under the
/// cropper, such as the message field it was opened over, leaves Enter to
/// the crop, also in the cropper's first frame, before egui knows it covers
/// that control.
fn editor_keys(app: &mut App, ctx: &egui::Context) {
    let focused = ctx.memory(|memory| memory.focused()).and_then(|focused| {
        ctx.viewport(|viewport| {
            viewport
                .prev_pass
                .widgets
                .get(focused)
                .map(|widget| (widget.layer_id, widget.sense.senses_click()))
        })
    });
    let cropper = egui::LayerId::new(egui::Order::Foreground, super::image_editor::area_id());
    let on_button = focused.is_some_and(|(layer, clicks)| {
        clicks
            && ctx.memory(|memory| {
                // The cropper is the modal layer from the pass after its
                // first: until then everything takes the pointer and the
                // keys, the message field under it too, so only a layer
                // drawn above every Foreground one is surely above it.
                memory.allows_interaction(layer)
                    && (memory.top_modal_layer() == Some(cropper)
                        || layer.order > egui::Order::Foreground)
            })
    });
    let mut actions = Vec::new();
    ctx.input_mut(|input| {
        if input.consume_key(Modifiers::NONE, Key::Escape) {
            actions.push(Action::CancelPictureEdit);
        }
        if !on_button && input.consume_key(Modifiers::NONE, Key::Enter) {
            actions.push(Action::ApplyPictureEdit);
        }
    });
    app.actions.extend(actions);
}

/// Handles a playing clip's keys while the viewer shows it: Space plays or
/// pauses, M mutes, S changes the speed, and the arrows jump five seconds, as
/// they step through the album only while a picture is on the stage. Escape
/// closes the viewer, which puts a video back in its message.
fn video_keys(app: &mut App, ctx: &egui::Context) {
    let Some((message, path)) = app
        .video
        .message()
        .map(str::to_owned)
        .zip(app.video.path().map(std::path::Path::to_owned))
    else {
        return;
    };
    // Only the clip on the viewer: anything else was stopped as it opened.
    let on_screen = app.image_preview.as_ref().is_some_and(|preview| {
        preview.message() == message
            && preview.shows_video(&app.viewer_media)
            && preview.clip_path() == Some(path.as_path())
    });
    if !on_screen {
        return;
    }
    let status = app.video.status(&message);
    let jump = |seconds: f32| {
        let status = status.as_ref()?;
        let total = status.total.as_secs_f32();
        (total > 0.0).then(|| Action::SeekVideo {
            message: message.clone(),
            fraction: ((status.position.as_secs_f32() + seconds) / total).clamp(0.0, 1.0),
        })
    };
    let mut actions = Vec::new();
    ctx.input_mut(|input| {
        if input.consume_key(Modifiers::NONE, Key::Space) {
            actions.push(Action::PlayVideo {
                message: message.clone(),
                path: path.clone(),
            });
        }
        if input.consume_key(Modifiers::NONE, Key::M) {
            actions.push(Action::ToggleVideoSound);
        }
        if input.consume_key(Modifiers::NONE, Key::S) {
            actions.push(Action::CycleVideoSpeed);
        }
        if input.consume_key(Modifiers::NONE, Key::ArrowLeft) {
            actions.extend(jump(-5.0));
        }
        if input.consume_key(Modifiers::NONE, Key::ArrowRight) {
            actions.extend(jump(5.0));
        }
    });
    app.actions.extend(actions);
}

/// Handles keys while a sticker is shown large: Escape closes it, and no
/// chat shortcut or typing reaches the chat behind it.
fn sticker_view_keys(app: &mut App, ctx: &egui::Context) {
    let close = ctx.input_mut(|input| {
        let close = input.consume_key(Modifiers::NONE, Key::Escape);
        input
            .events
            .retain(|event| !crate::image_preview::consumes_key(event));
        close
    });
    if close {
        app.actions.push(Action::CloseStickerPreview);
    }
}

/// Ctrl+F searches the open chat, as in WhatsApp, the chat list when no
/// chat is open, and the settings on the Settings page.
fn find_action(app: &App) -> Action {
    match app.page {
        Page::Settings => Action::FocusSettingsSearch,
        Page::Chats | Page::Calls | Page::Ai if app.open_chat.is_some() => Action::OpenChatSearch,
        _ => Action::FocusSearch,
    }
}

/// Ctrl+E archives the open chat, or unarchives an archived one, as in
/// WhatsApp. Archiving closes the chat, as the chat menus do.
fn archive_action(app: &App) -> Option<Action> {
    if !app.chat_view()
        || app.dialog.is_some()
        || app.show_update
        || app.picker.is_some()
        || app.reaction_target.is_some()
        || app.recording.is_some()
    {
        return None;
    }
    let chat = app.chat(app.open_chat.as_deref()?)?;
    Some(Action::SetArchived(chat.id.clone(), !chat.archived))
}

/// Ctrl+Shift+A shows the next linked number, in the switcher's order and
/// wrapping after the last. An account still being added is left through
/// its own Cancel, not by this shortcut.
fn next_account_action(app: &App) -> Option<Action> {
    if !app.has_several_accounts()
        || app.adding_account
        || app.dialog.is_some()
        || app.show_update
        || app.picker.is_some()
        || app.reaction_target.is_some()
        || app.recording.is_some()
    {
        return None;
    }
    let next = (app.active + 1) % app.accounts.len();
    Some(Action::SwitchAccount(app.accounts[next].id.clone()))
}

/// Control held with no other modifier: on macOS, Command+Control is
/// Command's, which `consume_key` would also match as Control.
fn control_alone(modifiers: Modifiers) -> bool {
    modifiers.ctrl && !modifiers.command && !modifiers.mac_cmd && !modifiers.alt && !modifiers.shift
}

/// The message list's modifier held alone: Control on macOS, Alt elsewhere.
fn messages_modifier_alone(modifiers: Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        control_alone(modifiers)
    } else {
        modifiers.matches_exact(Modifiers::ALT)
    }
}

/// The message list's shortcut: Alt+2, but Control+2 on macOS, where
/// Command with a digit opens a chat. `label` shows "Control" as ⌃ there.
const MESSAGES_KEYS: &str = if cfg!(target_os = "macos") {
    "Control+2"
} else {
    "Alt+2"
};

/// Deletes the current message for me. A Mac's Delete key is Backspace, and
/// Fn+Delete is Delete.
const DELETE_KEYS: &str = if cfg!(target_os = "macos") {
    "Delete / Fn+Delete"
} else {
    "Delete"
};

/// Deletes the current message for everyone, the same keys with Shift.
const DELETE_FOR_EVERYONE_KEYS: &str = if cfg!(target_os = "macos") {
    "Shift+Delete / Shift+Fn+Delete"
} else {
    "Shift+Delete"
};

/// Shortcuts shown in the help dialog.
pub const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+K / Ctrl+Shift+F", "Search chats"),
    ("Ctrl+F", "Search the open chat or the settings"),
    (
        "↑ / ↓, Enter",
        "Walk the open chat's search results and jump to one",
    ),
    ("Ctrl+L", "Focus the message input"),
    ("Alt+↑ / Alt+↓", "Previous / next chat"),
    ("Ctrl+Shift+[ / ]", "Previous / next chat, as in WhatsApp"),
    ("Ctrl+1..9", "Open a chat by its position in the chat list"),
    ("Ctrl+Shift+1", "Chats"),
    ("Ctrl+Shift+2", "Calls"),
    ("↑", "Edit the previous message (when the input is empty)"),
    ("Enter", "Send (Shift+Enter for a new line)"),
    (
        "Escape",
        "Dismiss the current action, return from search, Calls or Starred, or close the chat",
    ),
    ("Ctrl+N", "New chat or message yourself"),
    ("Ctrl+E", "Archive or unarchive the open chat"),
    ("Ctrl+Shift+A", "Switch to the next linked number"),
    (
        "Ctrl+V",
        "Paste text, or stage a picture from the clipboard",
    ),
    ("Ctrl+C", "Copy the selected messages"),
    ("Ctrl+B", "Collapse or expand the chat list"),
    (
        "Ctrl+End",
        "Jump to the newest message (when the input is empty)",
    ),
    (MESSAGES_KEYS, "Go to the message list"),
    (
        "↑ / ↓, Home / End, PgUp / PgDn",
        "Move through messages (in the message list)",
    ),
    ("Shift+F10", "Message menu (in the message list)"),
    ("R", "Reply to the message (in the message list)"),
    ("E", "React to the message (in the message list)"),
    ("C", "Copy the message (in the message list)"),
    ("F", "Forward the message (in the message list)"),
    (
        DELETE_KEYS,
        "Delete the message for me (in the message list)",
    ),
    (
        DELETE_FOR_EVERYONE_KEYS,
        "Delete the message for everyone (in the message list)",
    ),
    ("G", "Go to the replied message (in the message list)"),
    ("PgUp / PgDn", "Scroll the open chat by a page"),
    (
        "Home / End",
        "Top / bottom of the open chat (when the input is empty)",
    ),
    ("Ctrl+,", "Settings"),
    ("Ctrl++ / Ctrl+-", "Zoom in / out"),
    ("Ctrl+0", "Reset zoom"),
    ("← / →", "Previous / next item in the media viewer"),
    ("? / Ctrl+/", "Keyboard shortcuts (? when not typing)"),
    ("Ctrl+Shift+L", "Lock WhatsappBro (with an app lock password)"),
    ("Ctrl+W", "Close the window (WhatsappBro remains in the tray)"),
    ("Ctrl+Q", "Quit"),
];

/// Uses Command and Option labels on macOS.
pub fn label(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        keys.replace("Control", "⌃")
            .replace("Ctrl", "⌘")
            .replace("Strg", "⌘")
            .replace("Alt", "⌥")
    } else {
        keys.to_owned()
    }
}

#[cfg(test)]
mod tests;
