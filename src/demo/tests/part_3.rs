use super::*;


/// The quote's own click is as it was: the list's cursor goes to the
/// replied message at once, loaded or not.
#[test]
fn the_quote_click_still_jumps_at_once() {
    let (mut on, _) = on_a_reply_not_loaded();
    on.click(Part::Named("quote"));
    assert_eq!(
        on.app.message_cursor.get(&on.chat).map(String::as_str),
        Some("not-loaded")
    );
}

/// G goes where clicking the quote goes: the list moves to the replied
/// message, keeps focus, and reads that message.
#[test]
fn g_goes_to_the_replied_message_as_its_quote_click_does() {
    let (mut on, target) = on_a_reply();
    press_key(&mut on.app, &on.ctx, egui::Key::G, egui::Modifiers::NONE);
    assert_eq!(on.app.message_cursor.get(&on.chat), Some(&target));
    let label = current_message_label(&mut on).expect("the list keeps focus");
    let body = on.app.conversations[&on.chat].messages[0].summary();
    assert!(label.contains(body.trim()), "{label} / {body}");
    // The click on the quote lands on the same message.
    let (mut clicked, target) = on_a_reply();
    clicked.click(Part::Named("quote"));
    assert_eq!(clicked.app.message_cursor.get(&clicked.chat), Some(&target));
}

/// Shift, Ctrl and Alt with a message key are left alone.
#[test]
fn modified_message_keys_do_not_act() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    for modifiers in [
        egui::Modifiers::SHIFT,
        egui::Modifiers::COMMAND,
        egui::Modifiers::ALT,
    ] {
        press_key(&mut app, &ctx, egui::Key::R, modifiers);
        assert!(app.reply_to.is_none(), "R with {modifiers:?} replied");
    }
    // F10 needs Shift alone, and Shift+Enter is no menu key either.
    for (key, modifiers) in [
        (egui::Key::F10, egui::Modifiers::NONE),
        (
            egui::Key::F10,
            egui::Modifiers::SHIFT | egui::Modifiers::COMMAND,
        ),
        (egui::Key::Enter, egui::Modifiers::SHIFT),
    ] {
        press_key(&mut app, &ctx, key, modifiers);
        assert!(
            !egui::Popup::is_any_open(&ctx),
            "{key:?} with {modifiers:?}"
        );
    }
}

#[test]
fn shift_f10_opens_the_message_menu_with_focus_inside() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::F10, egui::Modifiers::SHIFT);
    assert!(egui::Popup::is_any_open(&ctx));
    let focused = ctx.memory(|memory| memory.focused());
    let chat = app.open_chat.clone().unwrap();
    assert_ne!(
        focused,
        Some(crate::ui::conversation::messages_list_id(&chat)),
        "focus moved into the menu"
    );
    let newest = app.conversations[&chat].messages.last().unwrap().id.clone();
    let popup = crate::ui::conversation::bubble_id(&chat, &newest).with("popup");
    assert_eq!(
        focused_layer(&ctx).map(|layer| layer.id),
        Some(popup),
        "a menu item has focus"
    );
    assert!(
        app.open_message_menu.is_none(),
        "opened once, not pinned open"
    );
}

/// Shift+F10 lands on a row of the menu whatever the message holds: a
/// deleted message has no Reply, Star or Select, and its menu still
/// takes focus rather than leaving it on the list behind.
#[test]
fn the_keyboard_menu_focuses_a_row_on_every_kind_of_message() {
    let sample = app();
    let mut kinds: Vec<Content> = Vec::new();
    let mut chats: Vec<_> = sample.conversations.keys().collect();
    chats.sort();
    for chat in chats {
        for message in &sample.conversations[chat].messages {
            let kind = std::mem::discriminant(&message.content);
            if !kinds
                .iter()
                .any(|known| std::mem::discriminant(known) == kind)
            {
                kinds.push(message.content.clone());
            }
        }
    }
    kinds.push(Content::Unsupported {
        what: "Fixture unsupported".into(),
    });
    assert!(kinds.iter().any(|kind| matches!(kind, Content::Revoked)));
    for content in kinds {
        let what = format!("{content:?}");
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let chat = focus_fixture_message(&mut app, &ctx, content);
        press_key(&mut app, &ctx, egui::Key::F10, egui::Modifiers::SHIFT);
        let popup = crate::ui::conversation::bubble_id(&chat, "key-fixture").with("popup");
        assert!(egui::Popup::is_id_open(&ctx, popup), "{what}: the menu");
        assert_eq!(
            focused_layer(&ctx).map(|layer| layer.id),
            Some(popup),
            "{what}: a menu row has focus"
        );
    }
}

/// A deleted message from someone in a group focuses the menu's first
/// row, their info, which comes before Delete for me.
#[test]
fn a_deleted_group_messages_keyboard_menu_focuses_its_first_row() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = app();
    app.attach(&ctx);
    let mut groups: Vec<_> = app
        .conversations
        .keys()
        .filter(|chat| chat.ends_with("@g.us"))
        .cloned()
        .collect();
    groups.sort();
    let (chat, sender) = groups
        .into_iter()
        .find_map(|chat| {
            let sender = app.conversations[&chat]
                .messages
                .iter()
                .find(|message| !message.from_me)?
                .sender
                .clone();
            Some((chat, sender))
        })
        .expect("a group with a message from someone else");
    app.open_chat = Some(chat.clone());
    render(&mut app, &ctx);
    let conversation = app.conversations.get_mut(&chat).unwrap();
    let newest = conversation.messages.last().unwrap().timestamp + 60;
    let mut deleted = message(&chat, "key-fixture", false, newest, Content::Revoked);
    deleted.sender = sender.clone();
    conversation.messages.push(deleted);
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::F10, egui::Modifiers::SHIFT);
    let name = app.display_name_or(&sender, None);
    assert_eq!(
        focused_label(&mut app, &ctx),
        Some(format!("Info about {}", name.trim_start_matches('~')))
    );
}

/// Enter is no menu key: on a text message, where Space has nothing to
/// do, it does nothing either, and the list keeps focus.
#[test]
fn enter_on_a_text_message_does_nothing() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = focus_fixture_message(&mut app, &ctx, Content::text("Fixture plain text"));
    app.actions.clear();
    press_key(&mut app, &ctx, egui::Key::Enter, egui::Modifiers::NONE);
    assert!(!egui::Popup::is_any_open(&ctx), "no menu opened");
    assert!(app.open_message_menu.is_none());
    assert!(
        app.dialog.is_none() && app.reply_to.is_none() && app.reaction_target.is_none(),
        "nothing acted on the message"
    );
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&chat)),
        "the list keeps focus"
    );
}

#[test]
fn escape_closes_the_message_menu_and_returns_to_the_list() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    open_menu_by_keys(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!egui::Popup::is_any_open(&ctx));
    let chat = app.open_chat.clone().unwrap();
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&chat))
    );
    assert!(app.open_chat.is_some(), "Escape closed the menu only");
}

#[test]
fn tab_and_the_arrows_stay_in_a_menu_opened_from_the_keyboard() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let popup = open_menu_by_keys(&mut app, &ctx);
    for (key, modifiers) in [
        (egui::Key::Tab, egui::Modifiers::NONE),
        (egui::Key::Tab, egui::Modifiers::SHIFT),
        (egui::Key::ArrowDown, egui::Modifiers::NONE),
        (egui::Key::ArrowUp, egui::Modifiers::NONE),
    ] {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..24 {
            press_key(&mut app, &ctx, key, modifiers);
            assert!(egui::Popup::is_id_open(&ctx, popup), "{key:?} closed it");
            let layer = focused_layer(&ctx);
            assert_eq!(
                layer.map(|layer| layer.id),
                Some(popup),
                "{key:?} with {modifiers:?} left the menu"
            );
            seen.insert(ctx.memory(|memory| memory.focused()));
        }
        assert!(seen.len() > 1, "{key:?} with {modifiers:?} moved focus");
    }
}

/// Typing a letter in the message menu moves focus to the next item that
/// starts with it, as in a desktop menu, and the screen reader is told
/// of the new item as it is for the arrows. The item is not chosen, and
/// the letter reaches neither the message list's keys (R, E) nor the
/// message field.
#[test]
fn a_letter_moves_through_the_message_menu_without_acting() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let popup = open_menu_by_keys(&mut app, &ctx);
    let typed = |app: &mut App, key: egui::Key, text: &str| {
        frame_with(
            app,
            &ctx,
            vec![
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::Text(text.to_owned()),
            ],
        );
        render(app, &ctx);
        assert!(egui::Popup::is_id_open(&ctx, popup), "{text:?} closed it");
        assert_eq!(
            focused_layer(&ctx).map(|layer| layer.id),
            Some(popup),
            "{text:?} left the menu"
        );
        let tree = tree_after(app, &ctx, None);
        node(&tree, tree.focus)
            .and_then(|node| node.label().map(str::to_owned))
            .expect("the focused item is named")
    };
    for (key, letter) in [
        (egui::Key::C, 'c'),
        (egui::Key::D, 'd'),
        (egui::Key::R, 'r'),
    ] {
        let label = typed(&mut app, key, &letter.to_string());
        assert!(
            label.to_lowercase().starts_with(letter),
            "{letter}: focus on {label:?}"
        );
    }
    typed(&mut app, egui::Key::E, "e");
    assert!(app.reply_to.is_none(), "R did not reply");
    assert!(app.reaction_target.is_none(), "E did not react");
    assert!(
        app.dialog.is_none() && app.toasts.is_empty(),
        "nothing chosen"
    );
    assert!(
        app.composer.is_empty(),
        "{:?} reached the field",
        app.composer
    );
}

/// Tab and Shift+Tab in a menu the keys opened stop on named items only:
/// the menu's background takes clicks but is no Tab stop of its own.
#[test]
fn tab_in_a_menu_opened_from_the_keyboard_never_lands_on_an_unnamed_node() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    ctx.enable_accesskit();
    let popup = open_menu_by_keys(&mut app, &ctx);
    for modifiers in [egui::Modifiers::NONE, egui::Modifiers::SHIFT] {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..40 {
            press_key(&mut app, &ctx, egui::Key::Tab, modifiers);
            assert!(egui::Popup::is_id_open(&ctx, popup), "Tab closed it");
            let tree = tree_after(&mut app, &ctx, None);
            let focused = tree
                .nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .map(|(_, node)| node.clone())
                .expect("the focused node is in the tree");
            let named = focused
                .label()
                .is_some_and(|label| !label.trim().is_empty());
            assert!(
                named,
                "Tab with {modifiers:?} landed on an unnamed {:?}",
                focused.role()
            );
            seen.insert(tree.focus);
        }
        assert!(seen.len() > 1, "Tab with {modifiers:?} moved focus");
    }
}

#[test]
fn c_copies_the_focused_message_text() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    focus_fixture_message(&mut app, &ctx, Content::text("Fixture copy text"));
    press_key(&mut app, &ctx, egui::Key::C, egui::Modifiers::NONE);
    assert!(
        app.toasts.iter().any(|toast| toast.message == "Copied"),
        "{:?}",
        app.toasts
    );
    assert!(
        app.announcer
            .spoken()
            .iter()
            .any(|spoken| spoken.contains("Copied"))
    );
}

#[test]
fn c_copies_a_downloaded_photo_and_nothing_from_one_not_downloaded() {
    for downloaded in [true, false] {
        let mut app = app();
        // A real file: a path whose file is gone downloads again instead.
        let (path, _) = sample_files(&app);
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.backend.record_demo_commands();
        render(&mut app, &ctx);
        let mut photo = media("image/jpeg", 120_000, Some(800), Some(600));
        photo.path = downloaded.then(|| path.clone());
        focus_fixture_message(
            &mut app,
            &ctx,
            Content::Image {
                motion: None,
                caption: None,
                media: photo,
            },
        );
        app.backend.take_demo_commands();
        press_key(&mut app, &ctx, egui::Key::C, egui::Modifiers::NONE);
        let copied = app.backend.take_demo_commands().iter().any(|command| {
            matches!(
                command,
                crate::backend::Command::PrepareClipboardImage(copied) if copied == &path
            )
        });
        assert_eq!(copied, downloaded);
        assert!(!app.toasts.iter().any(|toast| toast.message == "Copied"));
    }
}

#[test]
fn f_opens_the_forward_dialog_for_the_focused_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = focus_fixture_message(&mut app, &ctx, Content::text("Fixture forward"));
    press_key(&mut app, &ctx, egui::Key::F, egui::Modifiers::NONE);
    assert_eq!(
        app.dialog,
        Some(crate::model::Dialog::Forward {
            chat,
            messages: vec!["key-fixture".into()],
        })
    );
}

/// The Calls tab keeps the open chat beside its history, and the list's
/// current message takes its keys there as on the chats' page. A narrow
/// window that shows only the history has no list on screen: there the
/// keys act on no message.
#[test]
fn the_message_keys_work_beside_the_call_history() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.page = crate::model::Page::Calls;
    render(&mut app, &ctx);
    let chat = focus_fixture_message(&mut app, &ctx, Content::text("Fixture forward"));
    assert_eq!(app.page, crate::model::Page::Calls, "the history stays");
    let list = crate::ui::conversation::messages_list_id(&chat);
    assert!(ctx.memory(|memory| memory.has_focus(list)));
    press_key(&mut app, &ctx, egui::Key::F, egui::Modifiers::NONE);
    assert_eq!(
        app.dialog,
        Some(crate::model::Dialog::Forward {
            chat,
            messages: vec!["key-fixture".into()],
        })
    );

    // Narrow, the Calls tab shows only its history beside a chat that
    // was not picked from it.
    app.dialog = None;
    let narrow = |app: &mut App, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(500.0, 780.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
    };
    for _ in 0..2 {
        narrow(&mut app, Vec::new());
    }
    narrow(
        &mut app,
        vec![egui::Event::Key {
            key: egui::Key::F,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(app.page, crate::model::Page::Calls);
    assert_eq!(app.dialog, None, "no message on screen to forward");
}

/// Delete asks first, and only to delete the message for me: Shift+Delete
/// is the one for everyone.
#[test]
fn delete_asks_to_delete_the_focused_message_for_me() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = focus_fixture_message(&mut app, &ctx, Content::text("Fixture delete"));
    press_key(&mut app, &ctx, egui::Key::Delete, egui::Modifiers::NONE);
    assert_eq!(
        app.dialog,
        Some(crate::model::Dialog::ConfirmDeleteMessage {
            chat: chat.clone(),
            message: "key-fixture".into(),
            for_everyone: false,
        })
    );
    assert!(
        app.conversations[&chat].message("key-fixture").is_some(),
        "nothing is deleted before the confirmation"
    );
}

/// Shift+Delete on our own message, sent within WhatsApp's time limit,
/// opens the dialog the menu's "Delete for everyone" opens, and deletes
/// nothing until it is confirmed. On another's message it opens nothing
/// and says why.
#[test]
fn shift_delete_asks_to_delete_the_focused_message_for_everyone() {
    let mut ours = app();
    let ctx = egui::Context::default();
    ours.attach(&ctx);
    ours.backend.record_demo_commands();
    render(&mut ours, &ctx);
    let chat = focus_fixture_message(&mut ours, &ctx, Content::text("Fixture revoke"));
    let fixture = ours
        .conversations
        .get_mut(&chat)
        .unwrap()
        .messages
        .iter_mut()
        .find(|message| message.id == "key-fixture")
        .unwrap();
    fixture.from_me = true;
    fixture.timestamp = crate::util::now();
    press_key(&mut ours, &ctx, egui::Key::Delete, egui::Modifiers::SHIFT);
    assert_eq!(
        ours.dialog,
        Some(crate::model::Dialog::ConfirmDeleteMessage {
            chat: chat.clone(),
            message: "key-fixture".into(),
            for_everyone: true,
        })
    );
    assert!(
        !matches!(
            ours.conversations[&chat]
                .message("key-fixture")
                .unwrap()
                .content,
            Content::Revoked
        ),
        "nothing is deleted before the confirmation"
    );
    assert!(
        !ours
            .backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(command, crate::backend::Command::Revoke { .. })),
        "nothing is sent before the confirmation"
    );

    // Another's message: no dialog, and the reason.
    let mut theirs = app();
    let ctx = egui::Context::default();
    theirs.attach(&ctx);
    render(&mut theirs, &ctx);
    focus_fixture_message(&mut theirs, &ctx, Content::text("Fixture revoke"));
    theirs.announcer = Default::default();
    press_key(&mut theirs, &ctx, egui::Key::Delete, egui::Modifiers::SHIFT);
    assert_eq!(theirs.dialog, None);
    assert!(
        theirs.announcer.spoken().iter().any(|spoken| spoken
            .contains("Delete for everyone, unavailable: Only messages you sent")),
        "{:?}",
        theirs.announcer.spoken()
    );
}

#[test]
fn e_opens_the_reaction_picker_with_focus_in_its_search() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = focus_fixture_message(&mut app, &ctx, Content::text("Fixture react"));
    press_key(&mut app, &ctx, egui::Key::E, egui::Modifiers::NONE);
    assert_eq!(app.reaction_target, Some((chat, "key-fixture".into())));
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(egui::Id::new("reaction-emoji-search"))
    );
}

/// An album is one row of the list, which its first picture names: the
/// keys act on that picture even when the list's cursor was left on a
/// later one, and its menu opens with focus inside.
#[test]
fn the_message_keys_act_on_an_albums_first_picture() {
    let start = || {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let ids = album_fixture(&mut app, 3);
        let chat = app.open_chat.clone().unwrap();
        render(&mut app, &ctx);
        focus_messages(&mut app, &ctx);
        app.message_cursor.insert(chat.clone(), ids[2].clone());
        (app, ctx, chat, ids)
    };
    let (mut app, ctx, _, ids) = start();
    press_key(&mut app, &ctx, egui::Key::R, egui::Modifiers::NONE);
    assert_eq!(app.reply_to.as_deref(), Some(ids[0].as_str()));
    let (mut app, ctx, chat, ids) = start();
    press_key(&mut app, &ctx, egui::Key::F10, egui::Modifiers::SHIFT);
    let popup = crate::ui::conversation::bubble_id(&chat, &ids[0]).with("popup");
    assert!(egui::Popup::is_id_open(&ctx, popup), "the album's menu");
    assert_eq!(
        focused_layer(&ctx).map(|layer| layer.id),
        Some(popup),
        "a menu item has focus"
    );
}

/// A call in the chat is a record, with no replies, reactions or
/// deletion in its menu: only Space, Enter and Shift+F10 act on it, each
/// opening that menu with focus on calling back.
#[test]
fn a_call_entry_takes_only_the_menu_keys() {
    let call = || {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let chat = focus_fixture_message(
            &mut app,
            &ctx,
            Content::Call {
                video: false,
                status: crate::model::CallStatus::Missed,
                duration: 0,
                group: false,
                participants: None,
            },
        );
        (app, ctx, chat)
    };
    let (mut app, ctx, _) = call();
    for key in [
        egui::Key::R,
        egui::Key::E,
        egui::Key::C,
        egui::Key::F,
        egui::Key::Delete,
    ] {
        app.actions.clear();
        press_key(&mut app, &ctx, key, egui::Modifiers::NONE);
        assert!(
            app.reply_to.is_none() && app.reaction_target.is_none() && app.dialog.is_none(),
            "{key:?} acted on a call"
        );
        assert!(!egui::Popup::is_any_open(&ctx), "{key:?} opened a menu");
    }
    for (key, modifiers) in [
        (egui::Key::Space, egui::Modifiers::NONE),
        (egui::Key::Enter, egui::Modifiers::NONE),
        (egui::Key::F10, egui::Modifiers::SHIFT),
    ] {
        let (mut app, ctx, chat) = call();
        press_key(&mut app, &ctx, key, modifiers);
        let popup = crate::ui::conversation::bubble_id(&chat, "key-fixture").with("popup");
        assert!(
            egui::Popup::is_id_open(&ctx, popup),
            "{key:?}: the call's menu"
        );
        assert_eq!(
            focused_layer(&ctx).map(|layer| layer.id),
            Some(popup),
            "{key:?}: Voice call has focus"
        );
    }
}

/// A group call's menu has no choice, only why: opened from the keys,
/// that row takes focus and says it, so the reader does not land nowhere.
#[test]
fn a_group_call_entrys_menu_focuses_why_it_has_no_choice() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = focus_fixture_message(
        &mut app,
        &ctx,
        Content::Call {
            video: false,
            status: crate::model::CallStatus::Missed,
            duration: 0,
            group: true,
            participants: None,
        },
    );
    press_key(&mut app, &ctx, egui::Key::Enter, egui::Modifiers::NONE);
    let popup = crate::ui::conversation::bubble_id(&chat, "key-fixture").with("popup");
    assert!(egui::Popup::is_id_open(&ctx, popup), "the call's menu");
    assert_eq!(
        focused_layer(&ctx).map(|layer| layer.id),
        Some(popup),
        "its row has focus"
    );
    assert_eq!(
        focused_label(&mut app, &ctx).as_deref(),
        Some("Group calls happen on the phone")
    );
}

/// Escape or a chosen emoji closes a picker opened by E, and focus goes
/// back to the list rather than nowhere.
#[test]
fn the_reaction_picker_from_e_returns_focus_to_the_list() {
    for key in [egui::Key::Escape, egui::Key::Enter] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let chat = focus_fixture_message(&mut app, &ctx, Content::text("Fixture react"));
        press_key(&mut app, &ctx, egui::Key::E, egui::Modifiers::NONE);
        assert!(app.reaction_target.is_some());
        press_key(&mut app, &ctx, key, egui::Modifiers::NONE);
        assert!(app.reaction_target.is_none(), "{key:?} closed the picker");
        assert_eq!(
            ctx.memory(|memory| memory.focused()),
            Some(crate::ui::conversation::messages_list_id(&chat)),
            "{key:?}"
        );
    }
}

/// A menu opened from the keyboard and then left by a chat switch, not
/// closed, takes no focus when its chat is opened again: opening a chat
/// focuses the message field.
#[test]
fn a_menu_left_by_a_chat_switch_takes_no_focus_later() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    open_menu_by_keys(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    press_key(&mut app, &ctx, egui::Key::ArrowDown, egui::Modifiers::ALT);
    assert_ne!(app.open_chat.as_ref(), Some(&chat));
    press_key(&mut app, &ctx, egui::Key::ArrowUp, egui::Modifiers::ALT);
    assert_eq!(app.open_chat.as_ref(), Some(&chat));
    assert!(!egui::Popup::is_any_open(&ctx));
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(egui::Id::new("composer-text"))
    );
}

/// A shortcut that takes focus out of a keyboard-opened menu closes it,
/// so it does not stay open unseen holding the arrows and Escape.
#[test]
fn a_shortcut_out_of_the_message_menu_closes_it() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    open_menu_by_keys(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::L, egui::Modifiers::COMMAND);
    assert!(!egui::Popup::is_any_open(&ctx), "the menu closed");
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(egui::Id::new("composer-text")),
        "focus stays where the shortcut put it"
    );
}

#[test]
fn the_message_menus_reaction_buttons_have_names() {
    let mut app = app();
    app.settings.reaction_emoji = vec![("🦀".into(), 5)];
    let ctx = egui::Context::default();
    app.attach(&ctx);
    open_menu_by_keys(&mut app, &ctx);
    ctx.enable_accesskit();
    let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
    for name in ["🦀", "React with any emoji"] {
        assert!(
            nodes
                .iter()
                .any(|(label, role, _)| label == name
                    && *role == egui::accesskit::Role::Button),
            "no button named {name}"
        );
    }
}

/// A menu asked for in one chat and not yet drawn when the reader moves
/// to another chat does not open when they come back.
#[test]
fn a_pending_message_menu_is_dropped_by_a_chat_change() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let other = sample_ids()
        .into_iter()
        .find(|id| *id != chat)
        .unwrap()
        .to_owned();
    let newest = app.conversations[&chat].messages.last().unwrap().id.clone();
    app.actions
        .push(crate::model::Action::OpenMessageMenu(newest));
    app.actions.push(crate::model::Action::OpenChat(other));
    render(&mut app, &ctx);
    app.actions.push(crate::model::Action::OpenChat(chat));
    render(&mut app, &ctx);
    assert!(!egui::Popup::is_any_open(&ctx));
    assert!(app.open_message_menu.is_none());
}

#[test]
fn announcer_nodes_are_in_every_frame() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    app.announcer
        .say(crate::announcer::Category::Status, "Fixture status");
    let labels = accessible_labels(&mut app, &ctx);
    assert!(
        labels.iter().any(|label| label == "Fixture status"),
        "{labels:?}"
    );
}

#[test]
fn the_lock_screen_draws_no_chat_name_or_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("app-lock"));
    let labels = accessible_labels(&mut app, &ctx);
    assert!(labels.iter().any(|label| label == "Unlock"), "{labels:?}");
    let leaks = |labels: &[String]| -> Vec<String> {
        SAMPLES
            .iter()
            .flat_map(|sample| {
                std::iter::once(sample.name).chain(sample.lines.iter().map(|(_, line)| *line))
            })
            .filter(|private| labels.iter().any(|label| label.contains(private)))
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(leaks(&labels), Vec::<String>::new());
    assert!(
        app.copy_rows
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_empty(),
        "no message body is drawn for copying"
    );
    // The same app unlocked shows them, so the check above means something.
    app.app_lock.release();
    let labels = accessible_labels(&mut app, &ctx);
    assert!(!leaks(&labels).is_empty());
}

/// Lays out each synthetic demo screen and checks that its controls fit the visible surface.
#[test]
fn keeping_a_crop_stages_the_cropped_picture_and_remembers_its_original() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("crop"));
    render(&mut app, &ctx);
    let edit = app.picture_edit.clone().expect("the cropper is open");
    // A region well inside the picture, so the size proves the crop ran.
    app.picture_edit = Some(crate::model::PictureEdit {
        crop: crate::model::PictureCrop {
            x: 10,
            y: 20,
            width: 40,
            height: 30,
        },
        ..edit
    });
    app.actions.push(crate::model::Action::ApplyPictureEdit);
    render(&mut app, &ctx);
    crate::demo::tour::respond(&mut app);
    let staged = app.pending.first().expect("a picture is staged");
    let path = match &staged.item {
        crate::app::Pending::File(path) => path.clone(),
        _ => panic!("the crop should leave a file staged"),
    };
    assert_eq!(image::image_dimensions(&path).expect("reads"), (40, 30));
    assert!(
        app.picture_origins.contains_key(&staged.id),
        "the original is remembered against that attachment, so cropping again starts over from it"
    );
    assert!(app.picture_edit.is_none(), "keeping the crop closes it");
}

#[test]
fn reopening_a_cropped_pasted_picture_finds_its_pixels_again() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("staged"));
    render(&mut app, &ctx);
    let at = app
        .pending
        .iter()
        .position(|staged| matches!(staged.item, crate::app::Pending::Picture { .. }))
        .expect("the demo stages a pasted picture");
    let target = app.pending[at].id;
    let (rgba, width, height) = match &app.pending[at].item {
        crate::app::Pending::Picture {
            width,
            height,
            rgba,
            ..
        } => (rgba.clone(), *width as u32, *height as u32),
        _ => unreachable!(),
    };
    // What keeping a crop leaves behind: a file in the strip, and the
    // pixels it came from remembered against that attachment.
    app.pending[at].item = crate::app::Pending::File("/fixture/edited.jpg".into());
    app.picture_origins.insert(
        target,
        crate::model::PictureOrigin {
            source: crate::model::PictureSource::Pasted(rgba),
            width,
            height,
            crop: crate::model::PictureCrop::full(width, height),
            turns: 0,
        },
    );
    app.actions.push(crate::model::Action::EditPicture(target));
    render(&mut app, &ctx);
    assert!(
        matches!(
            app.picture_edit.as_ref().map(|edit| &edit.source),
            Some(crate::model::PictureSource::Pasted(_))
        ),
        "the cropper opened on the pixels it came from"
    );
    assert!(
        app.picture_texture.is_some(),
        "and found something to draw them with, rather than an empty frame"
    );
}

#[test]
fn the_crop_page_opens_on_the_photo_it_stages() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    // Both pages at once: staged fills the strip before crop adds its own.
    apply_flags(&mut app, Some("staged,crop"));
    render(&mut app, &ctx);
    let edit = app.picture_edit.as_ref().expect("the cropper is open");
    let at = app.staged_at(edit.target).expect("the target is staged");
    let staged = match &app.pending[at].item {
        crate::app::Pending::File(path) => path.clone(),
        _ => panic!("the cropper points at the file it staged"),
    };
    assert!(
        matches!(&edit.source, crate::model::PictureSource::File(path) if *path == staged),
        "the editor and the staged attachment are the same picture"
    );
}

/// A file's cropper opens as its size arrives, in the frame that
/// drains it, while the message field it was asked for from still has
/// focus: egui only drops it from the next frame on. Enter in that
/// first frame keeps the crop, as in every frame after it, rather than
/// reach the field and send the draft with the picture.
#[test]
fn enter_in_the_croppers_first_frame_keeps_the_crop() {
    let root = tempfile::Builder::new()
        .prefix("whatsappbro-demo-")
        .tempdir()
        .unwrap();
    let (mut app, events) = App::headless(AppDirs::under(root.path()), Settings::default());
    ROOTS.with(|roots| roots.borrow_mut().push(root));
    populate(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let (photo, _) = sample_files(&app);
    let (width, height) = image::image_dimensions(&photo).unwrap();
    let target = app.stage(crate::app::Pending::File(photo));
    render(&mut app, &ctx);
    app.composer = "A draft".into();
    let composer = crate::ui::conversation::composer_id();
    ctx.memory_mut(|memory| memory.request_focus(composer));
    render(&mut app, &ctx);
    assert_eq!(ctx.memory(|memory| memory.focused()), Some(composer));
    app.backend.record_demo_commands();
    let frame = |app: &mut App, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
    };
    // Asked for with the pointer: focus stays in the field.
    app.actions.push(crate::model::Action::EditPicture(target));
    frame(&mut app, Vec::new());
    assert!(app.picture_edit.is_none(), "a file waits for its size");
    assert_eq!(ctx.memory(|memory| memory.focused()), Some(composer));
    events
        .send(crate::backend::Event::PictureInspected {
            target,
            result: Ok((width, height)),
        })
        .unwrap();
    frame(
        &mut app,
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let commands = app.backend.take_demo_commands();
    assert!(
        !commands.iter().any(|command| matches!(
            command,
            crate::backend::Command::SendText { .. }
                | crate::backend::Command::SendImage { .. }
                | crate::backend::Command::SendFiles { .. }
        )),
        "{commands:?}"
    );
    assert_eq!(app.composer, "A draft");
    assert!(app.picture_edit.is_none(), "Enter kept the crop");
}

#[test]
fn direct_delete_controls_use_the_selected_locale() {
    for for_everyone in [false, true] {
        let mut app = app();
        app.locale = crate::i18n::Locale::PortugueseBrazil;
        app.dialog = Some(crate::model::Dialog::ConfirmDeleteMessage {
            chat: SAMPLES[0].id.to_owned(),
            message: "fixture".into(),
            for_everyone,
        });
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let labels = accessible_labels(&mut app, &ctx);
        for expected in [
            if for_everyone {
                "Apagar para todos?"
            } else {
                "Apagar para mim?"
            },
            "Apagar",
            "Cancelar",
        ] {
            assert!(labels.iter().any(|label| label == expected), "{labels:?}");
        }
    }
}

#[test]
fn deletion_dialog_distinguishes_direct_messages_from_selected_batches() {
    for for_everyone in [false, true] {
        for count in [0, 1, 2] {
            let mut app = app();
            let chat = SAMPLES[0].id.to_owned();
            app.dialog = Some(if count == 0 {
                crate::model::Dialog::ConfirmDeleteMessage {
                    chat,
                    message: "fixture".into(),
                    for_everyone,
                }
            } else {
                crate::model::Dialog::ConfirmDeleteSelection {
                    chat,
                    messages: (0..count).map(|i| format!("fixture-{i}")).collect(),
                    for_everyone,
                }
            });
            let ctx = egui::Context::default();
            app.attach(&ctx);
            let labels = accessible_labels(&mut app, &ctx);
            let text = labels.join("\n");
            if count == 0 {
                assert!(!text.contains("selected message"), "{text}");
            } else {
                assert!(
                    text.contains(&format!("{count} selected message")),
                    "{text}"
                );
                if count == 2 {
                    assert!(text.contains("selected messages"), "{text}");
                }
            }
        }
    }
}

#[test]
fn the_archive_failure_demo_keeps_the_chat_and_shows_the_error() {
    for flags in ["archive-failed", "archive-failed,light"] {
        let mut app = app();
        apply_flags(&mut app, Some(flags));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        assert_eq!(app.open_chat.as_deref(), Some(SAMPLES[0].id));
        assert!(
            !app.chats
                .iter()
                .find(|chat| chat.id == SAMPLES[0].id)
                .unwrap()
                .archived
        );
        assert!(
            app.toasts
                .iter()
                .any(|toast| toast.message
                    == "Could not confirm archiving on WhatsApp. Try again")
        );
        press_key(&mut app, &ctx, egui::Key::E, egui::Modifiers::COMMAND);
        assert_eq!(app.open_chat.as_deref(), Some(SAMPLES[0].id));
        assert!(
            !app.chats
                .iter()
                .find(|chat| chat.id == SAMPLES[0].id)
                .unwrap()
                .archived
        );
        crate::demo::tour::respond(&mut app);
        render(&mut app, &ctx);
        assert!(
            app.chats
                .iter()
                .find(|chat| chat.id == SAMPLES[0].id)
                .unwrap()
                .archived
        );
        assert!(app.open_chat.is_none());
    }
}

#[test]
/// Checks all synthetic demo surfaces fit their tested window sizes and themes.
fn every_surface_lays_out() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    for id in sample_ids() {
        apply_flags(&mut app, Some(id));
        render(&mut app, &ctx);
    }
    for page in [
        "export-chat",
        "export-chat,light",
        "export-chat-progress",
        "export-chat-progress,light",
        "blocked",
        "blocked-contacts",
        "block-confirm",
        "chat-menu",
        "archive-failed",
        "archive-failed,light",
        "chat-header-menu",
        "channel",
        "meta-ai",
        "locked",
        "locked-open",
        "locked-prompt",
        "locked-setup",
        "app-lock",
        "app-lock-wrong",
        "app-lock-forgot",
        "app-lock-settings",
        "app-lock-setup",
        "new-chat",
        "new-group",
        "new-group-name",
        "new-group-creating",
        "new-contact-number",
        "carousel-viewer",
        "media-album",
        "media-album-before",
        "media-album-replies",
        "media-album-replies,light",
        "media-album-oversized",
        "media-album-oversized,light",
        "media-album-midnight",
        "media-album-midnight,light",
        "unnamed-group",
        "keyring",
        "interactive",
        "interactive-actions",
        "interactive-media",
        "interactive-list",
        "interactive-list-dialog",
        "carousel",
        "carousel-pair",
        "poll-empty",
        "poll-voted",
        "poll-results",
        "message-info",
        "message-info-unknown",
        "message-info-partial",
        "message-info-direct",
        "motion",
        "motion-playing",
        "motion-preview",
        "motion-viewer",
        "voice-presence",
        "video",
        "video-playing",
        "video-expanded",
        "shared-contact",
        "note-playing",
        "empty",
        "rtl",
        "disappearing",
        "disappearing-direct",
        "disappearing-off",
        "disappearing-notice",
        "disappearing-notice-group",
        "disappearing,group-info",
        "disappearing-direct,info",
        "disappearing-off,info",
        "disappearing-timer-menu",
        "disappearing-timer-menu-direct",
        "disappearing-saving",
        "disappearing-saving-group",
        "disappearing-readonly-group",
        "settings",
        "settings-search=Notifications",
        "settings-search=System",
        "settings-search=Storage",
        "clear-media",
        "wallpaper",
        "wallpaper,light",
        "wallpaper,wallpaper-image",
        "wallpaper,wallpaper-image,light",
        "wallpaper,theme=Nord.json",
        "wallpaper-image",
        "update",
        "update-downloading",
        "update-ready",
        "update-failed",
        "update-managed",
        "themes",
        "settings,omarchy",
        "settings,omarchy-light",
        "poll",
        "poll-create",
        "theme=Catppuccin.json",
        "theme=Catppuccin Latte.json",
        "theme=Nord.json",
        "theme=Ristretto.json",
        "theme=Rose Pine.json",
        "theme=Rose Pine Moon.json",
        "theme=Rose Pine Dawn.json",
        "theme=Tokyo Night.json",
        "shortcuts",
        "about",
        "failed",
        "info",
        "info-media",
        "info-docs",
        "info-links",
        "group-info",
        "group-info-rename",
        "group-info-locked",
        "group-info-saving",
        "group-admin",
        "group-admin-menu",
        "group-permissions",
        "group-add-members",
        "group-reset-link",
        "group-remove-member",
        "forward",
        "forward-selected",
        "forward-review",
        "forward-full",
        "forward-once",
        "unlink",
        "leave-group",
        "left-group",
        "leave-channel",
        "toasts",
        "delete-chat",
        "clear-chat",
        "invite",
        "unread-divider",
        "quotes",
        "quote-jump",
        "select",
        "delete-message",
        "delete-message-mine",
        "remove-pack",
        "delete-selection",
        "select-delete",
        "new-contact",
        "accounts",
        "accounts,light",
        "accounts-closed",
        "accounts-muted",
        "accounts-muted,light",
        "account-menu",
        "light",
        "archived",
        "chat-search",
        "chat-search-day",
        "chat-search-rtl",
        "unread",
        "private",
        "favorites",
        "groups",
        "offline",
        "syncing",
        "picker",
        "stickers",
        "sticker-favorites",
        "sticker-received",
        "sticker-pack",
        "sticker-search",
        "sticker-animated",
        "sticker-add",
        "sticker-view",
        "sticker-pack-message",
        "sticker-maker",
        "sticker-pack-view",
        "typing",
        "composer-tools",
        "link-preview",
        "link-preview,light",
        "link-preview-loading",
        "mention",
        "mention-everyone",
        "emoji-complete",
        "reply",
        "private-reply",
        "private-reply,light",
        "private-reply-menu",
        "private-reply-menu,light",
        "private-reply-locked-source",
        "private-reply-locked-source,light",
        "edit",
        "unsent-voice",
        "transfers",
        "scrolled",
        "reactions",
        "typers",
        "nosidebar",
        "wide",
        "rail",
        "search",
        "forward-portuguese",
        "staged",
        "view-once-off",
        "view-once",
        "view-once,light",
        "attachment-draft-away",
        "attachment-draft-return",
        "crop",
        "compose-emoji",
        "voice",
        "voice,voice-menu",
        "recording",
        "preview",
        "gifs",
        "gifs-badkey",
        "react-menu",
        "starred",
        "star-menu",
        "react-picker",
        "react-picker-empty",
        "react-custom",
        "react-other",
        "calls",
        "calls-chat",
        "calls-info",
        "calls-missed",
        "calls-missed-none",
        "new-call",
        "call-entries",
        "call-bubbles",
        "call-bubbles,light",
        "call",
        "call-active",
        "call-outgoing",
        "call-connecting",
        "call-failed",
        "call-devices",
        "call-ended",
        "call-strip",
        "call-group",
        "call-group-active",
        "call-group-video",
        "call-group-muted",
        "call-group-calling",
        "call-group-on-phone",
        "call-link",
        "calls-link",
        "call-video",
        "call-video,light",
        "call-video-incoming",
        "call-video-off",
        "pinned",
    ] {
        let mut app = self::app();
        apply_flags(&mut app, Some(page));
        render(&mut app, &ctx);
    }
    for page in ["login", "pair", "phone"] {
        let mut app = self::app();
        apply_flags(&mut app, Some(page));
        render(&mut app, &ctx);
        assert!(!app.is_linked());
    }
}

/// With the title bar WhatsappBro draws on Windows and Linux, no header
/// control lies under the caption buttons, at either end of the top edge
/// and in each layout: GNOME's buttons at the right or the left, and
/// Windows' taller row. Headers that reach a corner leave the buttons
/// room beside their own controls, or move them down when narrow.
///
/// Not on macOS, which never draws them: its headers keep the traffic
/// lights' layout under any preview, and drag the window from their top
/// (fastframe-titlebar's drag area, which senses clicks) wherever the
/// caption buttons would stand.
#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "macOS has the traffic lights, never the drawn caption buttons"
)]
fn header_controls_keep_clear_of_the_drawn_caption_buttons() {
    use fastframe_titlebar::Footprint;
    let footprints = [
        // GNOME elsewhere than GNOME: minimize, maximize and close.
        Footprint {
            left: 0.0,
            right: 3.0 * 36.0 + 14.0,
            height: 41.0,
        },
        // A button layout on the left, such as `close,minimize,maximize:`.
        Footprint {
            left: 3.0 * 36.0 + 14.0,
            right: 0.0,
            height: 41.0,
        },
        // Windows: three square buttons centred in the header's height.
        Footprint {
            left: 0.0,
            right: 3.0 * 36.0 + 5.0,
            height: crate::theme::TOP_BAR_HEIGHT,
        },
    ];
    let wide = egui::vec2(1180.0, 780.0);
    let narrow = egui::vec2(480.0, 720.0);
    let pages = [
        ("chat", wide),
        ("info", wide),
        ("chat-search", wide),
        ("empty", wide),
        ("chat", narrow),
        ("info", narrow),
        ("empty", narrow),
        ("chat", egui::vec2(700.0, 600.0)),
        ("call-active", wide),
        ("call", wide),
        ("call-active", narrow),
        ("call-group", wide),
        ("call-group-active", wide),
        ("call-group-active", narrow),
        ("call-group-video", wide),
        ("call-group-video", narrow),
        ("call-group-muted", wide),
        ("call-group-calling", wide),
        ("call-group-on-phone", wide),
        ("call-group-on-phone", narrow),
        ("calls-link", wide),
        ("settings", wide),
        ("settings", narrow),
        ("calls", wide),
        ("calls-info", wide),
        ("calls-info", narrow),
        // The rail beside the list, and alone beside a hidden list.
        ("nosidebar", wide),
        ("settings,nosidebar", wide),
        ("empty,nosidebar", wide),
        ("calls,nosidebar", wide),
        ("archived", wide),
        ("archived,nosidebar", wide),
        ("locked-open", wide),
        ("app-lock", wide),
        ("login", wide),
        ("offline", wide),
        ("offline,empty", wide),
        ("offline,settings", wide),
        ("preview", wide),
    ];
    for footprint in footprints {
        for (page, size) in pages {
            let mut app = self::app();
            apply_flags(&mut app, Some(page));
            let ctx = egui::Context::default();
            app.attach(&ctx);
            crate::theme::preview_titlebar(&ctx, footprint);
            render_sized(&mut app, &ctx, size);
            let under = widgets_under(&ctx, &caption_rects(footprint, size.x));
            assert!(
                under.is_empty(),
                "{page} at {size:?} with {footprint:?}: {under:?} under the caption buttons"
            );
        }
    }
    // Without the room, the chat header's own buttons stand where the
    // caption buttons go: the check above sees them.
    let mut app = self::app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render_sized(&mut app, &ctx, wide);
    assert!(!widgets_under(&ctx, &caption_rects(footprints[0], wide.x)).is_empty());
}

/// A header shares the caption row only at a corner it reaches: beside
/// the buttons when its content fits, under them otherwise, and not at
/// all below the row or away from the edge.
#[test]
fn a_header_makes_room_only_at_the_corner_it_reaches() {
    use crate::ui::{CaptionRoom, caption_room};
    let ctx = egui::Context::default();
    crate::theme::preview_titlebar(
        &ctx,
        fastframe_titlebar::Footprint {
            left: 50.0,
            right: 122.0,
            height: 41.0,
        },
    );
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            ..Default::default()
        },
        |ui| {
            let ctx = ui.ctx();
            let rect = |x0: f32, y0: f32, x1: f32| {
                egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y0 + 44.0))
            };
            // The conversation header, 14 points in from the right edge.
            assert_eq!(
                caption_room(ctx, rect(334.0, 8.0, 986.0), 320.0),
                CaptionRoom {
                    left: 0.0,
                    right: 108.0,
                    top: 0.0
                }
            );
            // The chat list at the left, with the left-hand buttons.
            assert_eq!(
                caption_room(ctx, rect(14.0, 8.0, 306.0), 200.0),
                CaptionRoom {
                    left: 36.0,
                    right: 0.0,
                    top: 0.0
                }
            );
            // Too narrow for its content beside both ends: under them.
            assert_eq!(
                caption_room(ctx, rect(14.0, 8.0, 986.0), 900.0),
                CaptionRoom {
                    left: 0.0,
                    right: 0.0,
                    top: 33.0
                }
            );
            // Below the caption row, or between the corners: nothing.
            assert_eq!(
                caption_room(ctx, rect(334.0, 60.0, 986.0), 320.0),
                CaptionRoom::default()
            );
            assert_eq!(
                caption_room(ctx, rect(334.0, 8.0, 700.0), 320.0),
                CaptionRoom::default()
            );
        },
    );
    output.textures_delta.clear();
}

/// The drawn title bar's room goes in full screen, where the buttons go.
#[test]
fn the_drawn_caption_buttons_take_no_room_in_full_screen() {
    let ctx = egui::Context::default();
    crate::theme::preview_titlebar(
        &ctx,
        fastframe_titlebar::Footprint {
            left: 0.0,
            right: 122.0,
            height: 41.0,
        },
    );
    assert!(crate::theme::drawn_titlebar(&ctx));
    assert!(crate::theme::chrome_in_headers(&ctx));
    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .fullscreen = Some(true);
    let mut output = ctx.run_ui(input, |ui| {
        assert_eq!(
            crate::theme::caption_footprint(ui.ctx()),
            fastframe_titlebar::Footprint::default()
        );
        let room = crate::ui::caption_room(ui.ctx(), ui.max_rect(), 0.0);
        assert_eq!(room, crate::ui::CaptionRoom::default());
    });
    output.textures_delta.clear();
}

#[test]
/// Checks header layout at different zoom levels with the sidebar shown or hidden.
fn macos_headers_fit_when_zoomed_with_and_without_the_sidebar() {
    for zoom in [0.6, 1.0, 2.0] {
        for page in [
            "history-date",
            "chat",
            "nosidebar",
            "settings",
            "settings,nosidebar",
            "empty,nosidebar",
            "rail",
            "settings,rail",
            "empty,rail",
            "archived",
            "offline",
            "login",
        ] {
            let mut app = self::app();
            app.settings.zoom = zoom;
            apply_flags(&mut app, Some(page));
            let ctx = egui::Context::default();
            app.attach(&ctx);
            crate::theme::preview_macos(&ctx);
            render(&mut app, &ctx);
            assert!(
                (crate::theme::traffic_light_inset(&ctx) * ctx.zoom_factor() - 84.0).abs()
                    < 0.01
            );
            let mut input = egui::RawInput::default();
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .fullscreen = Some(true);
            let mut output = ctx.run_ui(input, |ui| {
                assert_eq!(crate::theme::traffic_light_inset(ui.ctx()), 0.0);
                app.frame_ui(ui);
            });
            output.textures_delta.clear();
        }
    }
}

/// Exports only selected messages in chat order, including off-screen text.
#[test]
fn selected_messages_copy_in_chat_order_including_offscreen_text() {
    let (mut app, ctx, chat) = sweep_chat(400);
    let conversation = app.conversations.get_mut(&chat).unwrap();
    conversation.messages[1].content = Content::text("*First* 👨‍👩‍👧‍👦\nsecond line");
    conversation.messages[399].content = Content::text("Last café 🇹🇷");
    app.selection = Some((chat.clone(), vec!["m399".into(), "m001".into()]));
    render(&mut app, &ctx);
    assert!(
        ctx.data(|data| data.get_temp::<egui::Rect>(
            crate::ui::conversation::bubble_id(&chat, "m001").with("body")
        ))
        .is_none(),
        "the first selected message is outside the virtualized viewport"
    );
    let copied = copied_text(&mut app, &ctx, egui::Event::Copy);
    assert_eq!(copied.len(), 1, "one clipboard write per copy command");
    let text = &copied[0];
    assert!(text.starts_with('['), "uses transcript sharing headers");
    assert!(text.contains("First 👨‍👩‍👧‍👦\nsecond line\n["), "{text}");
    assert!(text.ends_with("Last café 🇹🇷"), "{text}");
    assert!(
        !text.contains("message number"),
        "unselected rows are excluded"
    );
    assert_eq!(selected_ids(&app), ["m399", "m001"], "copy keeps selection");
}
