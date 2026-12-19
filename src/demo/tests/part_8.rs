use super::*;


/// The gear opens settings, and a second click on it closes them again,
/// landing back on the chat that was open. No close button is added.
#[test]
fn a_second_click_on_the_settings_button_closes_settings() {
    use crate::ui::focus::Stop;
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().expect("a chat is open to start");
    // The macOS header carries neither the avatar nor the gear: Settings
    // lives in the menu bar there, and a headless test draws no menu bar.
    // The toggle is the same action everywhere, so macOS drives it through
    // the action and the clicks are exercised where the buttons exist.
    if crate::theme::macos_chrome(&ctx) {
        for expected in [crate::model::Page::Settings, crate::model::Page::Chats] {
            app.actions.push(crate::model::Action::ToggleSettings);
            frame_sized(&mut app, &ctx, 780.0, Vec::new());
            assert_eq!(app.page, expected, "the action toggles the page");
        }
        assert_eq!(
            app.open_chat.as_deref(),
            Some(chat.as_str()),
            "closing settings lands back on the chat that was open"
        );
        return;
    }
    let gear = |ctx: &egui::Context| {
        let id = crate::ui::focus::stops(ctx)
            .into_iter()
            .find(|(stop, _)| *stop == Stop::Settings)
            .map(|(_, id)| id)
            .expect("the settings button is drawn");
        ctx.read_response(id).expect("it publishes its rect").rect
    };
    let click = |app: &mut App, ctx: &egui::Context, rect: egui::Rect| {
        let pos = rect.center();
        for pressed in [true, false] {
            frame_sized(
                app,
                ctx,
                780.0,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    };
    click(&mut app, &ctx, gear(&ctx));
    assert_eq!(
        app.page,
        crate::model::Page::Settings,
        "the first click opens settings"
    );
    click(&mut app, &ctx, gear(&ctx));
    assert_eq!(
        app.page,
        crate::model::Page::Chats,
        "the second click closes settings"
    );
    assert_eq!(
        app.open_chat.as_deref(),
        Some(chat.as_str()),
        "closing settings lands back on the chat that was open"
    );
}

/// While Settings are showing, the gear says what a click does now: a
/// screen reader reads the label, not the accent colour. The avatar keeps
/// switching accounts.
#[test]
fn the_settings_button_says_it_closes_settings() {
    let mut app = app();
    let ctx = egui::Context::default();
    // The macOS header has no settings button: the app menu holds them.
    if crate::theme::macos_chrome(&ctx) {
        return;
    }
    ctx.enable_accesskit();
    app.attach(&ctx);
    let labels = |app: &mut App, ctx: &egui::Context| -> Vec<String> {
        let mut labels = Vec::new();
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1180.0, 780.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let ctx = ui.ctx().clone();
                    app.background_frame(&ctx);
                    app.frame_ui(ui);
                },
            );
            output.textures_delta.clear();
            labels = output
                .platform_output
                .accesskit_update
                .expect("accessibility tree")
                .nodes
                .iter()
                .filter_map(|(_, node)| node.label().map(str::to_owned))
                .collect();
        }
        labels
    };
    let closed = labels(&mut app, &ctx);
    assert!(
        closed.contains(&"Switch account".to_owned()),
        "the avatar opens the account switcher: {closed:?}"
    );
    assert!(
        closed.contains(&"Settings (Ctrl+,)".to_owned()),
        "the gear opens settings: {closed:?}"
    );
    app.actions
        .push(crate::model::Action::Open(crate::model::Page::Settings));
    let open = labels(&mut app, &ctx);
    assert!(
        open.contains(&"Close settings (Ctrl+,)".to_owned()),
        "the gear says it closes settings: {open:?}"
    );
}

/// Our avatar opens the accounts and "Add account", nothing else: the
/// settings have their own button beside it. With one number that is how
/// a second one is added.
#[test]
fn the_switcher_lists_only_accounts_and_adding_one() {
    let mut app = app();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    app.account_menu = true;
    let mut labels = Vec::new();
    for _ in 0..3 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
        labels = output
            .platform_output
            .accesskit_update
            .expect("accessibility tree")
            .nodes
            .iter()
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect();
    }
    assert!(labels.contains(&"Add account".to_owned()), "{labels:?}");
    let name = app.account().display_label(app.locale);
    assert!(
        labels.iter().any(|label| label.starts_with(&name)),
        "the one account is listed: {labels:?}"
    );
    for gone in ["Profile and settings", "Close settings"] {
        assert!(!labels.contains(&gone.to_owned()), "{gone}: {labels:?}");
    }
}

/// Each account in the switcher has a bell, and a muted one says so to a
/// screen reader on its row, not only by its crossed-out bell.
#[test]
fn the_switcher_says_which_accounts_are_muted() {
    let mut app = app();
    apply_flags(&mut app, Some("accounts-muted"));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    let mut nodes = Vec::new();
    for _ in 0..3 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
        nodes = output
            .platform_output
            .accesskit_update
            .expect("accessibility tree")
            .nodes
            .into_iter()
            .map(|(_, node)| node)
            .collect();
    }
    let bells: Vec<_> = nodes
        .iter()
        .filter(|node| node.label() == Some("Mute notifications"))
        .map(|node| node.toggled() == Some(egui::accesskit::Toggled::True))
        .collect();
    assert_eq!(bells, [false, true], "one bell per account, the second on");
    // Only the muted account's row says so, not the one on screen.
    let said: Vec<_> = nodes
        .iter()
        .filter_map(|node| node.label())
        .filter(|label| label.ends_with(", notifications muted"))
        .collect();
    let muted = app.accounts[1].display_label(app.locale);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with(&muted), "{said:?}");
}

#[test]
fn account_privacy_fetch_fills_the_rows() {
    let mut app = app();
    app.account_privacy = crate::privacy::Snapshot::default();
    app.account_privacy.apply_fetch(
        vec![(
            crate::privacy::PrivacyKind::LastSeen,
            crate::privacy::PrivacyChoice::Nobody,
        )],
        false,
    );
    assert_eq!(
        app.account_privacy
            .get(crate::privacy::PrivacyKind::LastSeen),
        Some(crate::privacy::PrivacyChoice::Nobody)
    );
    assert!(app.account_privacy.loaded);
}

#[test]
fn picking_the_current_reaction_from_the_picker_clears_it() {
    let mut app = app();
    apply_flags(&mut app, Some("react-custom"));
    let chat = sample_ids()[0].to_owned();
    let current = app
        .conversations
        .get(&chat)
        .and_then(|conversation| conversation.message("ada-link"))
        .and_then(crate::ui::conversation::own_reaction);
    assert_eq!(current, Some("🦀"));
    assert_eq!(crate::ui::conversation::reaction_choice(current, "🦀"), "");
    assert_eq!(
        crate::ui::conversation::reaction_choice(current, "🎉"),
        "🎉"
    );
}

#[test]
fn another_users_trophy_reaction_is_on_the_group_photo() {
    let mut app = app();
    apply_flags(&mut app, Some("react-other"));
    assert_eq!(app.open_chat.as_deref(), Some(sample_ids()[1]));
    let photo = app
        .conversations
        .get(sample_ids()[1])
        .and_then(|conversation| conversation.message("group-photo"))
        .expect("group photo");
    assert!(
        photo
            .reactions
            .iter()
            .any(|reaction| !reaction.from_me && reaction.emoji == "🏆"),
        "Mira's trophy should sit on the group photo"
    );
}

#[test]
fn the_favorites_chip_lists_favorites() {
    use crate::model::ChatFilter;
    let mut app = app();
    // Every chip has to be on screen to be clicked, and the row scrolls
    // once the sidebar is too narrow for all of them.
    app.settings.sidebar_width = 520.0;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    // Clicking the chip's own rect, so a translated label does not matter.
    let click = |app: &mut App, filter: ChatFilter| {
        let rect = ctx
            .data(|data| data.get_temp::<egui::Rect>(crate::ui::chats::filter_chip_id(filter)))
            .expect("the chip is on screen");
        let pos = rect.center();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(app, &ctx, vec![egui::Event::PointerMoved(pos), press(true)]);
        frame_with(app, &ctx, vec![press(false)]);
        render(app, &ctx);
    };
    click(&mut app, ChatFilter::Favorites);
    assert_eq!(app.chat_filter, ChatFilter::Favorites);
    let favorites = app.visible_chats();
    assert!(!favorites.is_empty(), "the sample has a favorite");
    assert!(favorites.iter().all(|chat| chat.favorite));
    let favorite = favorites[0].clone();
    // The mark itself comes off the menu, and the chip follows it.
    let mark = app.chat(&favorite.id).expect("the chat").favorite;
    app.actions.push(crate::model::Action::SetFavorite(
        favorite.id.clone(),
        !mark,
    ));
    render(&mut app, &ctx);
    assert!(!app.chat(&favorite.id).expect("the chat").favorite);
    assert!(
        app.visible_chats().iter().all(|chat| chat.favorite),
        "an unmarked chat leaves the chip"
    );
}

#[test]
fn a_filter_chip_narrows_the_chat_list_and_a_second_click_clears_it() {
    use crate::model::ChatFilter;
    let mut app = app();
    // Every chip has to be on screen to be clicked, and the row scrolls
    // once the sidebar is too narrow for all of them.
    app.settings.sidebar_width = 520.0;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let everything = app.visible_chats().len();
    let click = |app: &mut App, filter| {
        let rect = ctx
            .data(|data| data.get_temp::<egui::Rect>(crate::ui::chats::filter_chip_id(filter)))
            .expect("the chip is on screen");
        let pos = rect.center();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(app, &ctx, vec![egui::Event::PointerMoved(pos), press(true)]);
        frame_with(app, &ctx, vec![press(false)]);
        render(app, &ctx);
    };
    click(&mut app, ChatFilter::Groups);
    assert_eq!(app.chat_filter, ChatFilter::Groups);
    let groups = app.visible_chats();
    assert!(!groups.is_empty() && groups.len() < everything);
    assert!(groups.iter().all(|chat| chat.is_group()));
    click(&mut app, ChatFilter::Groups);
    assert_eq!(app.chat_filter, ChatFilter::All);
    assert_eq!(app.visible_chats().len(), everything);
}

#[test]
fn a_chat_clicked_in_the_unread_list_stays_there_once_read() {
    use crate::model::ChatFilter;
    let mut app = app();
    app.chats
        .iter_mut()
        .find(|chat| chat.name == "Grace Hopper")
        .expect("sample chat")
        .unread = 1;
    app.chat_filter = ChatFilter::Unread;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let listed: Vec<String> = app
        .visible_chats()
        .iter()
        .map(|chat| chat.id.clone())
        .collect();
    assert!(listed.len() >= 2, "the sample has several unread chats");
    for id in &listed {
        let rect = ctx
            .data(|data| data.get_temp::<egui::Rect>(crate::ui::chats::chat_row_id(id)))
            .expect("the row is on screen");
        let pos = rect.center();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(pos), press(true)],
        );
        frame_with(&mut app, &ctx, vec![press(false)]);
        assert_eq!(app.open_chat.as_deref(), Some(id.as_str()));
        // The headless window may not read the chat; read it here.
        for chat in &mut app.chats {
            if chat.id == *id {
                chat.unread = 0;
            }
        }
        render(&mut app, &ctx);
    }
    let after: Vec<String> = app
        .visible_chats()
        .iter()
        .map(|chat| chat.id.clone())
        .collect();
    assert_eq!(after, listed, "every opened chat is still listed");
}

/// Opening the dialog must not delete anything on its own, and confirming
/// must delete with the scope the menu asked for.
#[test]
fn confirming_a_message_deletion_uses_the_chosen_scope() {
    for (page, message, expected_everyone) in [
        ("delete-message", "ada-emoji", true),
        ("delete-message-mine", "ada-format", false),
    ] {
        let mut app = app();
        let (backend, mut commands, events) = crate::backend::Backend::recording_with_events();
        app.backend = backend;
        apply_flags(&mut app, Some(page));
        assert_eq!(
            app.dialog,
            Some(crate::model::Dialog::ConfirmDeleteMessage {
                chat: SAMPLES[0].id.to_owned(),
                message: message.to_owned(),
                for_everyone: expected_everyone,
            })
        );
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.attach(&ctx);
        render(&mut app, &ctx);
        // Laying the dialog out must not delete the message.
        assert!(
            app.conversations
                .values()
                .any(|conversation| conversation.message(message).is_some()),
            "{page}: the message survives an open dialog"
        );

        let pos = accessible_nodes(&mut app, &ctx, Vec::new())
            .into_iter()
            .find(|(label, role, _)| {
                label == "Delete" && *role == egui::accesskit::Role::Button
            })
            .map(|(_, _, centre)| centre)
            .expect("the confirm button is on screen");
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(pos), press(true)],
        );
        frame_with(&mut app, &ctx, vec![press(false)]);

        assert!(app.dialog.is_none(), "{page}: the dialog closes");
        let row = app
            .conversations
            .values()
            .find_map(|conversation| conversation.message(message));
        if expected_everyone {
            assert!(
                matches!(
                    row.map(|message| &message.content),
                    Some(crate::model::Content::Revoked)
                ),
                "{page}: a revoked message stays as a tombstone"
            );
        } else {
            assert!(
                row.is_some(),
                "{page}: the message waits for sync acceptance"
            );
            assert!(std::iter::from_fn(|| commands.try_recv().ok()).any(
                |command| matches!(command, crate::backend::Command::DeleteLocal { chat, id }
                    if chat == SAMPLES[0].id && id == message)
            ));
            events
                .send(crate::backend::Event::MessageDeleted {
                    chat: SAMPLES[0].id.to_owned(),
                    id: message.to_owned(),
                })
                .unwrap();
            app.background_frame(&ctx);
            assert!(app.conversations[SAMPLES[0].id].message(message).is_none());
        }
    }
}

/// Alt+Up/Down and Ctrl+Shift+[ ] switch chats while the question is up.
/// Confirming afterwards must still delete in the chat the message came
/// from, not in whichever chat is open by then.
#[test]
fn a_message_deletion_confirmed_after_switching_chats_stays_in_its_chat() {
    let own_chat = SAMPLES[0].id;
    for (page, message, everyone) in [
        ("delete-message", "ada-emoji", true),
        ("delete-message-mine", "ada-format", false),
    ] {
        let mut app = app();
        let (backend, mut commands, events) = crate::backend::Backend::recording_with_events();
        app.backend = backend;
        apply_flags(&mut app, Some(page));
        app.open_chat = Some(SAMPLES[1].id.to_owned());
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.attach(&ctx);
        render(&mut app, &ctx);

        let pos = accessible_nodes(&mut app, &ctx, Vec::new())
            .into_iter()
            .find(|(label, role, _)| {
                label == "Delete" && *role == egui::accesskit::Role::Button
            })
            .map(|(_, _, centre)| centre)
            .expect("the confirm button is on screen");
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(pos), press(true)],
        );
        frame_with(&mut app, &ctx, vec![press(false)]);

        let row = app.conversations[own_chat].message(message);
        if everyone {
            assert!(
                matches!(
                    row.map(|message| &message.content),
                    Some(crate::model::Content::Revoked)
                ),
                "{page}: the message is revoked in its own chat"
            );
        } else {
            assert!(row.is_some(), "{page}: the message waits in its own chat");
            assert!(std::iter::from_fn(|| commands.try_recv().ok()).any(
                |command| matches!(command, crate::backend::Command::DeleteLocal { chat, id }
                    if chat == own_chat && id == message)
            ));
            events
                .send(crate::backend::Event::MessageDeleted {
                    chat: own_chat.to_owned(),
                    id: message.to_owned(),
                })
                .unwrap();
            app.background_frame(&ctx);
            assert!(app.conversations[own_chat].message(message).is_none());
        }
    }
}

/// The confirmation opens over the sticker picker; answering it must not
/// count as a click outside the picker.
#[test]
fn confirming_a_pack_removal_keeps_the_picker_open() {
    let mut app = app();
    // Without the chat list the picker sits left of the centred dialog.
    apply_flags(&mut app, Some("remove-pack,nosidebar"));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    render(&mut app, &ctx);
    assert!(app.picker.is_some(), "the picker is open under the dialog");
    let pos = accessible_nodes(&mut app, &ctx, Vec::new())
        .into_iter()
        .find(|(label, role, _)| label == "Remove" && *role == egui::accesskit::Role::Button)
        .map(|(_, _, centre)| centre)
        .expect("the confirm button is on screen");
    let picker = ctx
        .memory(|memory| memory.area_rect(egui::Id::new("picker")))
        .expect("the picker is laid out");
    assert!(
        !picker.contains(pos),
        "the button must lie outside the picker for this test to mean anything"
    );
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(pos), press(true)],
    );
    frame_with(&mut app, &ctx, vec![press(false)]);
    assert!(app.dialog.is_none(), "the dialog closes");
    assert_eq!(
        app.picker,
        Some(crate::model::PickerTab::Stickers),
        "the picker stays open"
    );
}

#[test]
fn errors_stay_until_dismissed_while_info_fades() {
    let mut app = app();
    app.toast("Copied");
    app.toast_error("Could not open the folder: permission denied");
    let long_ago = std::time::Instant::now() - std::time::Duration::from_secs(60);
    for toast in &mut app.toasts {
        toast.created = long_ago;
    }
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let kinds: Vec<_> = app.toasts.iter().map(|toast| toast.kind.clone()).collect();
    assert_eq!(kinds, [crate::model::ToastKind::Error]);

    let rect = ctx
        .data(|data| data.get_temp::<egui::Rect>(crate::ui::toast_close_id(0)))
        .expect("the error has a close button");
    let pos = rect.center();
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(pos), press(true)],
    );
    frame_with(&mut app, &ctx, vec![press(false)]);
    assert!(app.toasts.is_empty(), "the close button dismisses it");
}

#[test]
fn repeated_errors_neither_stack_nor_pile_up() {
    let mut app = app();
    app.toast_error("Offline");
    app.toast_error("Offline");
    assert_eq!(app.toasts.len(), 1, "a repeat replaces the earlier copy");
    for index in 0..5 {
        app.toast_error(format!("Failure {index}"));
    }
    let messages: Vec<_> = app
        .toasts
        .iter()
        .map(|toast| toast.message.as_str())
        .collect();
    assert_eq!(messages, ["Failure 2", "Failure 3", "Failure 4"]);
    for index in 0..8 {
        app.toast(format!("Information {index}"));
    }
    let errors: Vec<_> = app
        .toasts
        .iter()
        .filter(|toast| toast.kind == crate::model::ToastKind::Error)
        .map(|toast| toast.message.as_str())
        .collect();
    assert_eq!(errors, ["Failure 2", "Failure 3", "Failure 4"]);
}

#[test]
fn toasts_leave_the_composer_uncovered() {
    let mut app = app();
    apply_flags(&mut app, Some("toasts"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let composer = ctx
        .data(|data| data.get_temp::<egui::Rect>(crate::ui::composer_rect_id()))
        .expect("a chat is open");
    let toasts = ctx
        .memory(|memory| memory.area_rect(egui::Id::new("toasts")))
        .expect("toasts are shown");
    assert!(
        toasts.bottom() <= composer.top(),
        "toasts {toasts:?} overlap the composer {composer:?}"
    );
}

#[test]
fn toast_text_and_buttons_share_a_vertical_center() {
    for message in [
        "This message is not stored on this computer",
        "A longer synthetic error with enough words to wrap onto several lines without pushing the buttons out of alignment 🙂",
    ] {
        let mut app = app();
        app.toast_error(message);
        let ctx = egui::Context::default();
        app.attach(&ctx);
        for _ in 0..3 {
            render(&mut app, &ctx);
        }
        let id = crate::ui::toast_close_id(0);
        let (text, close) = ctx.data(|data| {
            (
                data.get_temp::<egui::Rect>(id.with("text")).unwrap(),
                data.get_temp::<egui::Rect>(id).unwrap(),
            )
        });
        assert!(
            (text.center().y - close.center().y).abs() < 1.0,
            "text {text:?}, close {close:?}"
        );
    }
}

#[test]
fn bubble_hit_rects_follow_the_layout() {
    // Ensure the right-click rect follows messages after initial scrolling.
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    let id = crate::ui::conversation::bubble_id(&chat, "ada-link");
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    let settled = ctx.read_response(id).expect("on screen").rect;
    assert!(
        settled.top() >= 0.0 && settled.bottom() <= 780.0,
        "the last message's hit rect is where it is drawn: {settled:?}"
    );
}

#[test]
fn an_opened_chat_stays_at_its_end_until_the_reader_scrolls() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    assert!(app.at_bottom, "opens at the end");
    // Keep the view pinned when content grows after opening.
    let chat = sample_ids()[0].to_owned();
    let when = crate::util::now();
    let tall = message(
        &chat,
        "late-tall",
        false,
        when,
        Content::text("a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl"),
    );
    app.conversations
        .get_mut(&chat)
        .expect("open chat")
        .messages
        .push(tall);
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    assert!(app.at_bottom, "still at the end after content grew");
    assert!(app.scroll_to_bottom, "and still pinned");
    // Wheel input releases automatic bottom pinning.
    frame_with(
        &mut app,
        &ctx,
        vec![
            egui::Event::PointerMoved(egui::pos2(800.0, 400.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 300.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            },
        ],
    );
    assert!(!app.scroll_to_bottom, "a wheel releases the pin");
}

#[test]
fn page_keys_scroll_the_open_chat_and_jump_to_its_ends() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    let when = crate::util::now();
    let conversation = app.conversations.get_mut(&chat).expect("open chat");
    for n in 0..60 {
        conversation.messages.push(message(
            &chat,
            &format!("page-key-{n}"),
            n % 2 == 0,
            when - (60 - n),
            Content::text(format!("Line {n}")),
        ));
    }
    render(&mut app, &ctx);
    assert!(app.at_bottom, "opens at the end");
    // PgUp scrolls up by about a page and releases the pin to the end.
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::PageUp, egui::Modifiers::NONE)],
    );
    settle_key_scroll(&mut app, &ctx);
    assert!(!app.at_bottom, "PgUp leaves the end");
    assert!(!app.scroll_to_bottom, "PgUp releases the pin");
    // PgDn pages back down by the same amount.
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::PageDown, egui::Modifiers::NONE)],
    );
    settle_key_scroll(&mut app, &ctx);
    assert!(app.at_bottom, "PgDn returns to the end it paged from");
    // Home reaches the top of the loaded history.
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Home, egui::Modifiers::NONE)],
    );
    settle_key_scroll(&mut app, &ctx);
    assert!(!app.at_bottom, "Home leaves the end");
    // End returns to the newest message.
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::End, egui::Modifiers::NONE)],
    );
    settle_key_scroll(&mut app, &ctx);
    assert!(app.at_bottom, "End reaches the newest message");
    // With text in the focused composer, Home moves the text cursor
    // instead of scrolling.
    app.composer = "draft".into();
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Home, egui::Modifiers::NONE)],
    );
    settle_key_scroll(&mut app, &ctx);
    assert!(app.at_bottom, "Home in a non-empty composer did not scroll");
    assert_eq!(app.composer, "draft", "the composer text is unchanged");
}

#[test]
fn ctrl_end_reaches_the_bottom_despite_a_focused_message_bubble() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 25, "bubble-focus");
    insert_poll_message(
        &mut app,
        &chat,
        20,
        "bubble-focus-poll",
        crate::util::now() - 5,
    );
    render(&mut app, &ctx);
    assert!(app.at_bottom, "opens at the end");
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::PageUp, egui::Modifiers::NONE)],
    );
    settle_key_scroll(&mut app, &ctx);
    assert!(!app.at_bottom, "set up off the end");
    // A message bubble keeps keyboard focus, as it would while reading
    // older messages after Tab navigation.
    focus_bubble(&ctx, &chat, "bubble-focus-poll");
    render(&mut app, &ctx);
    // Ctrl+End is explicit: it must still reach the bottom.
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::End, egui::Modifiers::COMMAND)],
    );
    settle_key_scroll(&mut app, &ctx);
    assert!(
        app.at_bottom,
        "Ctrl+End reached the end despite the focused bubble"
    );
}

#[test]
fn plain_end_animates_to_the_bottom_despite_a_focused_message_bubble() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 25, "end-focus");
    insert_poll_message(
        &mut app,
        &chat,
        20,
        "end-focus-poll",
        crate::util::now() - 5,
    );
    render(&mut app, &ctx);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::PageUp, egui::Modifiers::NONE)],
    );
    settle_key_scroll(&mut app, &ctx);
    assert!(!app.at_bottom, "set up off the end");
    focus_bubble(&ctx, &chat, "end-focus-poll");
    render(&mut app, &ctx);
    // End does not depend on the keyboard-navigation guard at all, so it
    // reaches the bottom despite the focused bubble, eased rather than
    // instant.
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::End, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);
    assert!(!app.at_bottom, "End eases rather than jumping instantly");
    settle_key_scroll(&mut app, &ctx);
    assert!(
        app.at_bottom,
        "End reached the end despite the focused bubble"
    );
}

#[test]
fn home_reaches_the_top_exactly_and_pgup_moves_about_a_page() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 60, "home-exact");
    render(&mut app, &ctx);
    measure_all_rows(&mut app, &ctx);
    let (before, viewport_height) = scroll_metrics(&ctx, &chat);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::PageUp, egui::Modifiers::NONE)],
    );
    settle_key_scroll(&mut app, &ctx);
    let (after_page_up, _) = scroll_metrics(&ctx, &chat);
    let moved = before - after_page_up;
    assert!(
        (moved - viewport_height * 0.9).abs() < 2.0,
        "PgUp moved {moved}, expected about {} of a {viewport_height} viewport",
        viewport_height * 0.9
    );
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Home, egui::Modifiers::NONE)],
    );
    settle_key_scroll(&mut app, &ctx);
    let (after_home, _) = scroll_metrics(&ctx, &chat);
    assert!(
        after_home.abs() < 0.5,
        "Home settled at {after_home}, not the top"
    );
}

#[test]
fn pgup_eases_toward_its_target_instead_of_jumping() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 60, "pgup-anim");
    render(&mut app, &ctx);
    measure_all_rows(&mut app, &ctx);
    let (before, viewport_height) = scroll_metrics(&ctx, &chat);
    let target = before - viewport_height * 0.9;
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::PageUp, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);
    let (soon, _) = scroll_metrics(&ctx, &chat);
    assert!(
        soon < before && soon > target,
        "PgUp jumped straight to {soon} instead of easing from {before} toward {target}"
    );
    settle_key_scroll(&mut app, &ctx);
    let (settled, _) = scroll_metrics(&ctx, &chat);
    assert!(
        (settled - target).abs() < 2.0,
        "PgUp settled at {settled}, expected about {target}"
    );
}

#[test]
fn a_wheel_event_stops_an_in_flight_key_scroll_animation() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 60, "wheel-stop");
    render(&mut app, &ctx);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::PageUp, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);
    // A wheel event interrupts the in-flight animation.
    frame_with(
        &mut app,
        &ctx,
        vec![
            egui::Event::PointerMoved(egui::pos2(800.0, 400.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -300.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            },
        ],
    );
    let (after_wheel, _) = scroll_metrics(&ctx, &chat);
    // The wheel turns down, against PgUp. egui eases a wheel turn over a
    // few frames, so the offset may keep moving down; a PgUp animation
    // still in flight would pull it back up toward its target instead.
    settle_key_scroll(&mut app, &ctx);
    let (later, _) = scroll_metrics(&ctx, &chat);
    assert!(
        later >= after_wheel - 2.0,
        "the PgUp animation kept pulling up ({after_wheel} -> {later}) after the wheel event"
    );
}

#[test]
fn ctrl_end_during_a_pgup_animation_still_reaches_the_bottom() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 60, "redirect");
    render(&mut app, &ctx);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::PageUp, egui::Modifiers::NONE)],
    );
    // Partway through the eased eighteen or so frames: enough progress to
    // leave the end, but the PgUp animation is still under way.
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    assert!(!app.at_bottom, "PgUp is under way");
    // An instant jump requested while the PgUp animation is in flight
    // must still land exactly at the end, not be pulled back toward the
    // PgUp target by the animation still in progress.
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::End, egui::Modifiers::COMMAND)],
    );
    settle_key_scroll(&mut app, &ctx);
    assert!(
        app.at_bottom,
        "Ctrl+End during the PgUp animation still reaches the end"
    );
}

#[test]
fn home_during_an_end_animation_reaches_the_top_exactly() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 60, "end-home");
    render(&mut app, &ctx);
    press_and_step(&mut app, &ctx, egui::Key::PageUp);
    settle_key_scroll(&mut app, &ctx);
    press_and_step(&mut app, &ctx, egui::Key::End);
    press_and_step(&mut app, &ctx, egui::Key::Home);
    settle_key_scroll(&mut app, &ctx);
    let (offset, _) = scroll_metrics(&ctx, &chat);
    assert!(offset.abs() < 0.5, "Home settled at {offset}, not the top");
}

#[test]
fn home_during_a_pgdn_animation_reaches_the_top_exactly() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 60, "pgdn-home");
    render(&mut app, &ctx);
    for _ in 0..2 {
        press_and_step(&mut app, &ctx, egui::Key::PageUp);
        settle_key_scroll(&mut app, &ctx);
    }
    press_and_step(&mut app, &ctx, egui::Key::PageDown);
    press_and_step(&mut app, &ctx, egui::Key::Home);
    settle_key_scroll(&mut app, &ctx);
    let (offset, _) = scroll_metrics(&ctx, &chat);
    assert!(offset.abs() < 0.5, "Home settled at {offset}, not the top");
}

#[test]
fn end_includes_a_message_that_arrives_during_its_animation() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 60, "end-arrival");
    render(&mut app, &ctx);
    for _ in 0..2 {
        press_and_step(&mut app, &ctx, egui::Key::PageUp);
        settle_key_scroll(&mut app, &ctx);
    }
    press_and_step(&mut app, &ctx, egui::Key::End);
    assert!(!app.at_bottom, "End is under way");
    let tall = (0..30)
        .map(|n| format!("Line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.conversations
        .get_mut(&chat)
        .expect("open chat")
        .messages
        .push(message(
            &chat,
            "end-arrival-tall",
            false,
            crate::util::now() + 1,
            Content::text(tall),
        ));
    settle_key_scroll(&mut app, &ctx);
    assert!(
        app.at_bottom,
        "End reached the bottom below the new message"
    );
    assert!(app.scroll_to_bottom, "End pins later messages to the end");
}

#[test]
fn ctrl_end_during_a_pgup_animation_jumps_at_once() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 60, "ctrl-end-now");
    render(&mut app, &ctx);
    press_and_step(&mut app, &ctx, egui::Key::PageUp);
    render(&mut app, &ctx);
    assert!(!app.at_bottom, "PgUp is under way");
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::End, egui::Modifiers::COMMAND)],
    );
    frame_with(&mut app, &ctx, Vec::new());
    assert!(app.at_bottom, "Ctrl+End jumped to the end at once");
    let (jumped, _) = scroll_metrics(&ctx, &chat);
    for _ in 0..20 {
        frame_with(&mut app, &ctx, Vec::new());
        let (offset, _) = scroll_metrics(&ctx, &chat);
        assert!(
            offset >= jumped - 0.5 && app.at_bottom,
            "the PgUp animation pulled the view back up ({jumped} -> {offset})"
        );
    }
}

/// G18: End in the focused message list does what the return-to-bottom
/// button does: the view reaches the true bottom, below the typing
/// bubble, so the button goes away and the bubble is in view. From near
/// the end, and from the top.
#[test]
fn end_in_the_message_list_reaches_the_true_bottom() {
    let (mut app, ctx, chat, _events) = typing_long_chat();
    short_of_the_end(&mut app, &ctx, &chat);
    press_key(&mut app, &ctx, egui::Key::End, egui::Modifiers::NONE);
    settle_key_scroll(&mut app, &ctx);
    at_the_true_bottom(&mut app, &ctx, &chat, "End");

    press_key(&mut app, &ctx, egui::Key::Home, egui::Modifiers::NONE);
    settle_key_scroll(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::End, egui::Modifiers::NONE);
    settle_key_scroll(&mut app, &ctx);
    at_the_true_bottom(&mut app, &ctx, &chat, "End from the top");
}

/// G18: Down, or PgDn, onto the newest message reaches the true bottom
/// as End does.
#[test]
fn down_onto_the_newest_message_reaches_the_true_bottom() {
    for key in [egui::Key::ArrowDown, egui::Key::PageDown] {
        let (mut app, ctx, chat, _events) = typing_long_chat();
        short_of_the_end(&mut app, &ctx, &chat);
        press_key(&mut app, &ctx, key, egui::Modifiers::NONE);
        settle_key_scroll(&mut app, &ctx);
        at_the_true_bottom(&mut app, &ctx, &chat, &format!("{key:?}"));
    }
}

/// G18: Alt+2 landing on the newest message, with the view short of it,
/// reaches the true bottom too.
#[test]
fn alt_2_landing_on_the_newest_message_reaches_the_true_bottom() {
    let (mut app, ctx, chat, _events) = typing_long_chat();
    short_of_the_end(&mut app, &ctx, &chat);
    let newest = app.conversations[&chat].messages.last().unwrap().id.clone();
    app.message_cursor.insert(chat.clone(), newest);
    press_key(&mut app, &ctx, egui::Key::Tab, egui::Modifiers::NONE);
    assert_ne!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&chat)),
        "Tab left the list"
    );
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    settle_key_scroll(&mut app, &ctx);
    at_the_true_bottom(&mut app, &ctx, &chat, "Alt+2");
}

/// G18: after End, a new message from the contact is followed, as it is
/// after the button: the view stays at the true bottom below it.
#[test]
fn new_messages_follow_after_end_in_the_message_list() {
    let (mut app, ctx, chat, events) = typing_long_chat();
    short_of_the_end(&mut app, &ctx, &chat);
    press_key(&mut app, &ctx, egui::Key::End, egui::Modifiers::NONE);
    settle_key_scroll(&mut app, &ctx);
    assert!(app.at_bottom);
    let (before, _) = scroll_metrics(&ctx, &chat);
    let tall = (0..12)
        .map(|n| format!("Line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    events
        .send(crate::backend::Event::Messages {
            chat: chat.clone(),
            messages: vec![message(
                &chat,
                "true-bottom-arrival",
                false,
                crate::util::now() + 1,
                Content::text(tall),
            )],
            older: false,
            complete: true,
        })
        .unwrap();
    settle_key_scroll(&mut app, &ctx);
    let (after, _) = scroll_metrics(&ctx, &chat);
    assert!(
        after > before + 100.0,
        "the view followed ({before} -> {after})"
    );
    assert!(app.at_bottom, "still at the end below the new message");
    assert!(!return_to_bottom_shown(&mut app, &ctx));
    assert!(
        (offset_after_the_button(&mut app, &ctx, &chat) - after).abs() < 0.5,
        "followed to where the button would take it"
    );
}

/// G18: after End, deleting the followed newest message moves the
/// cursor to the message before it, and new messages are still followed
/// from there.
#[test]
fn new_messages_follow_after_the_followed_message_is_deleted() {
    let (mut app, ctx, chat, events) = typing_long_chat();
    short_of_the_end(&mut app, &ctx, &chat);
    press_key(&mut app, &ctx, egui::Key::End, egui::Modifiers::NONE);
    settle_key_scroll(&mut app, &ctx);
    assert!(app.at_bottom);
    let messages = &app.conversations[&chat].messages;
    let newest = messages.last().unwrap().id.clone();
    let before_newest = messages[messages.len() - 2].id.clone();
    events
        .send(crate::backend::Event::MessageDeleted {
            chat: chat.clone(),
            id: newest,
        })
        .unwrap();
    settle_key_scroll(&mut app, &ctx);
    assert_eq!(app.message_cursor[&chat], before_newest);
    let (before, _) = scroll_metrics(&ctx, &chat);
    let tall = (0..12)
        .map(|n| format!("Line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    events
        .send(crate::backend::Event::Messages {
            chat: chat.clone(),
            messages: vec![message(
                &chat,
                "after-deletion-arrival",
                false,
                crate::util::now() + 1,
                Content::text(tall),
            )],
            older: false,
            complete: true,
        })
        .unwrap();
    settle_key_scroll(&mut app, &ctx);
    let (after, _) = scroll_metrics(&ctx, &chat);
    assert!(
        after > before + 100.0,
        "the view followed ({before} -> {after})"
    );
    assert!(app.at_bottom, "still at the end below the new message");
    assert!(!return_to_bottom_shown(&mut app, &ctx));
    assert!(
        (offset_after_the_button(&mut app, &ctx, &chat) - after).abs() < 0.5,
        "followed to where the button would take it"
    );
    assert_eq!(
        app.cursor_followed,
        Some((chat.clone(), before_newest)),
        "the cursor's new message is followed"
    );
}

/// G18: Ctrl+End with the list's cursor on the newest message, reached
/// by a jump rather than the arrows, reaches the true bottom and follows
/// new messages there too.
#[test]
fn ctrl_end_on_the_newest_message_follows_new_messages() {
    let (mut app, ctx, chat, events) = typing_long_chat();
    short_of_the_end(&mut app, &ctx, &chat);
    let newest = app.conversations[&chat].messages.last().unwrap().id.clone();
    app.message_cursor.insert(chat.clone(), newest);
    press_key(&mut app, &ctx, egui::Key::End, egui::Modifiers::COMMAND);
    settle_key_scroll(&mut app, &ctx);
    at_the_true_bottom(&mut app, &ctx, &chat, "Ctrl+End");
    let (before, _) = scroll_metrics(&ctx, &chat);
    events
        .send(crate::backend::Event::Messages {
            chat: chat.clone(),
            messages: vec![message(
                &chat,
                "ctrl-end-arrival",
                false,
                crate::util::now() + 1,
                Content::text("One more\nover\nthree lines"),
            )],
            older: false,
            complete: true,
        })
        .unwrap();
    settle_key_scroll(&mut app, &ctx);
    let (after, _) = scroll_metrics(&ctx, &chat);
    assert!(
        after > before + 20.0,
        "the view followed ({before} -> {after})"
    );
    assert!(app.at_bottom);
}

/// G18: the wheel still scrolls away from the end after End; the keys'
/// jump to the end does not hold the view there against the pointer.
#[test]
fn the_wheel_still_leaves_the_end_after_end_in_the_message_list() {
    let (mut app, ctx, chat, _events) = typing_long_chat();
    short_of_the_end(&mut app, &ctx, &chat);
    press_key(&mut app, &ctx, egui::Key::End, egui::Modifiers::NONE);
    settle_key_scroll(&mut app, &ctx);
    assert!(app.at_bottom);
    let (bottom, _) = scroll_metrics(&ctx, &chat);
    let over_messages = egui::pos2(700.0, 400.0);
    for _ in 0..3 {
        frame_with(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(over_messages),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, 120.0),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                },
            ],
        );
    }
    for _ in 0..30 {
        frame_with(&mut app, &ctx, Vec::new());
    }
    let (offset, _) = scroll_metrics(&ctx, &chat);
    assert!(
        offset < bottom - 100.0,
        "the wheel scrolled up ({bottom} -> {offset})"
    );
    assert!(!app.at_bottom);
    assert!(!app.scroll_to_bottom, "nothing pulls the view back down");
    assert!(return_to_bottom_shown(&mut app, &ctx));
}

#[test]
fn a_held_pgup_moves_on_every_frame_and_stops_after_release() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 400, "held-pgup");
    render(&mut app, &ctx);
    let mut time = ctx.input(|input| input.time);
    let held = [key(egui::Key::PageUp, egui::Modifiers::NONE)];
    // A first run measures the rows the held key passes, so the second
    // run's offsets carry no row-height compensation.
    frames_at_60(&mut app, &ctx, &chat, &mut time, 20, &held);
    frames_at_60(&mut app, &ctx, &chat, &mut time, 40, &[]);
    let end = [key(egui::Key::End, egui::Modifiers::NONE)];
    frames_at_60(&mut app, &ctx, &chat, &mut time, 1, &end);
    frames_at_60(&mut app, &ctx, &chat, &mut time, 40, &[]);
    assert!(app.at_bottom, "set up at the end");
    let (before, viewport_height) = scroll_metrics(&ctx, &chat);
    let offsets = frames_at_60(&mut app, &ctx, &chat, &mut time, 20, &held);
    // The first frame only queues the key; each later one moves.
    let mut previous = offsets[0];
    let mut stalled = 0;
    for (frame, &offset) in offsets.iter().enumerate().skip(1) {
        if offset < previous - 0.5 {
            stalled = 0;
        } else {
            stalled += 1;
            assert!(
                stalled <= 1,
                "a held PgUp paused at frame {frame}: {offsets:?}"
            );
        }
        previous = offset;
    }
    // After release it settles within the animation's longest duration.
    let released = frames_at_60(&mut app, &ctx, &chat, &mut time, 40, &[]);
    let settled = released[20];
    assert!(
        (released[39] - settled).abs() < 0.5,
        "still moving after release: {released:?}"
    );
    let expected = before - 20.0 * viewport_height * 0.9;
    assert!(
        (settled - expected).abs() < 3.0,
        "twenty PgUp presses settled at {settled}, expected about {expected}"
    );
}

#[test]
fn a_wheel_turn_stops_home_before_its_next_step() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 400, "wheel-home");
    render(&mut app, &ctx);
    let mut time = ctx.input(|input| input.time);
    // A held PgUp to the top and End back measure every row, so the
    // offsets below carry no row-height compensation.
    let held = [key(egui::Key::PageUp, egui::Modifiers::NONE)];
    frames_at_60(&mut app, &ctx, &chat, &mut time, 80, &held);
    let end = [key(egui::Key::End, egui::Modifiers::NONE)];
    frames_at_60(&mut app, &ctx, &chat, &mut time, 1, &end);
    frames_at_60(&mut app, &ctx, &chat, &mut time, 40, &[]);
    assert!(app.at_bottom, "set up at the end");
    let home = [key(egui::Key::Home, egui::Modifiers::NONE)];
    frames_at_60(&mut app, &ctx, &chat, &mut time, 1, &home);
    let under_way = frames_at_60(&mut app, &ctx, &chat, &mut time, 3, &[]);
    let before = under_way[2];
    assert!(before > 5000.0, "Home is far from the top: {before}");
    let wheel = [
        egui::Event::PointerMoved(egui::pos2(800.0, 400.0)),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -300.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        },
    ];
    let turned = frames_at_60(&mut app, &ctx, &chat, &mut time, 1, &wheel)[0];
    // The wheel turns down, against Home: the offset may only grow.
    assert!(
        turned >= before - 0.5,
        "Home still stepped on the wheel's frame ({before} -> {turned})"
    );
    let later = frames_at_60(&mut app, &ctx, &chat, &mut time, 30, &[]);
    assert!(
        later.iter().all(|&offset| offset >= turned - 0.5),
        "Home kept stepping after the wheel: {later:?}"
    );
}

#[test]
fn a_repeated_pgup_during_its_animation_adds_another_page() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = sample_ids()[0].to_owned();
    lengthen_chat(&mut app, &chat, 60, "pgup-repeat");
    render(&mut app, &ctx);
    measure_all_rows(&mut app, &ctx);
    let (before, viewport_height) = scroll_metrics(&ctx, &chat);
    press_and_step(&mut app, &ctx, egui::Key::PageUp);
    press_and_step(&mut app, &ctx, egui::Key::PageUp);
    settle_key_scroll(&mut app, &ctx);
    let (settled, _) = scroll_metrics(&ctx, &chat);
    let expected = before - viewport_height * 1.8;
    assert!(
        (settled - expected).abs() < 2.0,
        "two PgUp presses settled at {settled}, expected about {expected}"
    );
}

/// Platforms deliver only the Ctrl+V release for a picture paste, and a
/// quick tap lets go of Ctrl before V (#494). A typed V is never a paste.
#[test]
fn a_picture_paste_is_seen_on_the_key_release() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let picture = || {
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new("fixture-clipboard-image"),
                (2_usize, 2_usize, vec![200_u8; 16]),
            )
        })
    };
    let v = |pressed, modifiers| egui::Event::Key {
        key: egui::Key::V,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    let command = egui::Event::ModifiersChanged(egui::Modifiers::COMMAND);
    let none = egui::Event::ModifiersChanged(egui::Modifiers::NONE);
    // Ctrl held until V goes up; egui-winit swallowed the press.
    picture();
    frame_with(&mut app, &ctx, vec![command.clone()]);
    frame_with(
        &mut app,
        &ctx,
        vec![v(false, egui::Modifiers::COMMAND), none.clone()],
    );
    assert_eq!(app.pending.len(), 1, "a held Ctrl+V");
    // A quick tap: Ctrl comes up first, all within one frame.
    picture();
    frame_with(
        &mut app,
        &ctx,
        vec![
            command.clone(),
            none.clone(),
            v(false, egui::Modifiers::NONE),
        ],
    );
    assert_eq!(app.pending.len(), 2, "a quick tap releasing Ctrl first");
    // The same tap spread over frames.
    picture();
    frame_with(&mut app, &ctx, vec![command]);
    frame_with(&mut app, &ctx, vec![none]);
    frame_with(&mut app, &ctx, vec![v(false, egui::Modifiers::NONE)]);
    assert_eq!(app.pending.len(), 3, "a tap across frames");
    // Typing V reaches us as a press, and its release is no paste.
    picture();
    frame_with(&mut app, &ctx, vec![v(true, egui::Modifiers::NONE)]);
    frame_with(&mut app, &ctx, vec![v(false, egui::Modifiers::NONE)]);
    assert_eq!(app.pending.len(), 3, "a plain V is typing");
}

#[test]
fn switching_chats_cannot_send_another_chats_pasted_images_on_enter() {
    use crate::model::Action;
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    let first = SAMPLES[0].id.to_owned();
    let second = SAMPLES[1].id.to_owned();
    for color in [40, 80] {
        app.actions.push(Action::PasteImage {
            width: 2,
            height: 2,
            rgba: vec![color; 16],
        });
    }
    render(&mut app, &ctx);
    app.composer = "Pictures for the first chat".into();
    app.actions.push(Action::OpenChat(second));
    render(&mut app, &ctx);
    assert!(app.pending.is_empty());
    assert!(app.composer.is_empty());
    app.backend.take_demo_commands();
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert!(
        !app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(
                command,
                crate::backend::Command::SendImage { .. }
                    | crate::backend::Command::SendFiles { .. }
                    | crate::backend::Command::SendText { .. }
            ))
    );
    app.actions.push(Action::OpenChat(first.clone()));
    render(&mut app, &ctx);
    assert_eq!(app.pending.len(), 2);
    assert_eq!(app.composer, "Pictures for the first chat");
    app.backend.take_demo_commands();
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    let commands = app.backend.take_demo_commands();
    let images: Vec<_> = commands
        .iter()
        .filter_map(|command| match command {
            crate::backend::Command::SendImage { chat, caption, .. } => Some((chat, caption)),
            _ => None,
        })
        .collect();
    assert_eq!(images.len(), 2);
    assert!(images.iter().all(|(chat, _)| *chat == &first));
    assert_eq!(images[0].1.as_deref(), Some("Pictures for the first chat"));
    assert!(images[1].1.is_none());
    assert!(app.pending.is_empty());
}

#[test]
fn a_pasted_picture_waits_for_its_caption() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    let before = app.conversations[&chat].messages.len();
    app.actions.push(crate::model::Action::PasteImage {
        width: 2,
        height: 2,
        rgba: vec![200; 16],
    });
    render(&mut app, &ctx);
    assert_eq!(app.pending.len(), 1, "staged, not sent");
    assert_eq!(app.conversations[&chat].messages.len(), before);
    app.actions.push(crate::model::Action::SendPending {
        account: app.account().id.clone(),
        chat: chat.clone(),
        caption: "look".into(),
        mentions: Vec::new(),
    });
    render(&mut app, &ctx);
    assert!(app.pending.is_empty(), "sent with the caption");
}

#[test]
fn widths_probe() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    for id in ["ada-doc", "you-voice", "ada-reply", "ada-link", "ada-photo"] {
        let key = crate::ui::conversation::bubble_id(&chat, id).with("rect");
        if let Some(rect) = ctx.data(|data| data.get_temp::<egui::Rect>(key)) {
            eprintln!(
                "{id}: {:.0} wide, {:.0}..{:.0}",
                rect.width(),
                rect.left(),
                rect.right()
            );
        }
        let card = crate::ui::conversation::bubble_id(&chat, id).with("card");
        if let Some(rect) = ctx.data(|data| data.get_temp::<egui::Rect>(card)) {
            eprintln!(
                "  card: {:.0} wide, {:.0}..{:.0}",
                rect.width(),
                rect.left(),
                rect.right()
            );
        }
        for kind in ["quote", "preview"] {
            let key = crate::ui::conversation::bubble_id(&chat, id).with(kind);
            if let Some(rect) = ctx.data(|data| data.get_temp::<egui::Rect>(key)) {
                eprintln!(
                    "  {kind}: {:.0} wide, {:.0}..{:.0}",
                    rect.width(),
                    rect.left(),
                    rect.right()
                );
            }
        }
        let body = crate::ui::conversation::bubble_id(&chat, id).with("body");
        if let Some(rect) = ctx.data(|data| data.get_temp::<egui::Rect>(body)) {
            eprintln!(
                "  body: {:.0} wide, {:.0}..{:.0}",
                rect.width(),
                rect.left(),
                rect.right()
            );
        }
    }
}
