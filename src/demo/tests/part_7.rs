use super::*;


/// #246: a sweep held at the top edge scrolls the list, and takes every
/// message it passes, rows the list only estimated included.
#[test]
fn a_sweep_held_at_the_top_edge_scrolls_and_selects_what_it_passes() {
    let (mut app, ctx, chat) = sweep_chat(400);
    // Let the rows measured for the first time settle.
    let mut last = None;
    for _ in 0..20 {
        render(&mut app, &ctx);
        let rect = drawn_rect(&ctx, &chat, "m398", "rect");
        if last == Some(rect) {
            break;
        }
        last = Some(rect);
    }
    let view = app
        .selection_view
        .lock()
        .expect("the view rect")
        .expect("the conversation was drawn");
    let on_screen = (0..400)
        .filter(|i| {
            let id = crate::ui::conversation::bubble_id(&chat, &format!("m{i:03}"));
            ctx.data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
                .is_some_and(|rect| view.intersects(rect))
        })
        .count();
    let from = beside(&ctx, &chat, "m398", true);
    let hold = egui::pos2(from.x, view.top() + 4.0);
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(from), primary(from, true)],
    );
    for _ in 0..120 {
        frame_with(&mut app, &ctx, vec![egui::Event::PointerMoved(hold)]);
    }
    frame_with(&mut app, &ctx, vec![primary(hold, false)]);
    render(&mut app, &ctx);
    let ids = selected_ids(&app);
    assert_eq!(ids.last().map(String::as_str), Some("m398"), "{ids:?}");
    assert!(
        ids.len() > on_screen + 5,
        "the sweep scrolled past the first screen: {} of {on_screen}",
        ids.len()
    );
    // Every message between its ends, in order, with none left out.
    let first: usize = ids[0][1..].parse().expect("a numbered id");
    let expected: Vec<String> = (first..=398).map(|i| format!("m{i:03}")).collect();
    assert_eq!(ids, expected);
    assert!(!app.scroll_to_bottom, "heading up releases the pin");
}

/// #241: while selecting, a click on a message's text or beside its
/// bubble adds it, not only a click on the bubble's padding.
#[test]
fn while_selecting_a_click_on_the_text_or_beside_it_selects() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    let chat = sample_ids()[0].to_owned();
    app.actions
        .push(crate::model::Action::SelectMessage("ada-doc".into()));
    render(&mut app, &ctx);
    let rect = |message: &str, part: &str| {
        let id = crate::ui::conversation::bubble_id(&chat, message).with(part);
        ctx.data(|data| data.get_temp::<egui::Rect>(id))
            .unwrap_or_else(|| panic!("{message} is on screen"))
    };
    let click = |app: &mut App, pos: egui::Pos2| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(
            app,
            &ctx,
            vec![egui::Event::PointerMoved(pos), button(true)],
        );
        frame_with(app, &ctx, vec![button(false)]);
        render(app, &ctx);
    };
    let selected = |app: &App| {
        app.selection
            .as_ref()
            .map(|(_, ids)| ids.clone())
            .unwrap_or_default()
    };
    // The middle of the text, where the body takes clicks and drags.
    click(&mut app, rect("ada-reply", "body").center());
    assert_eq!(selected(&app), ["ada-doc", "ada-reply"], "the text selects");
    // The empty strip to the right of an incoming bubble.
    let voice = rect("ada-voice", "rect");
    click(&mut app, egui::pos2(voice.right() + 60.0, voice.center().y));
    assert_eq!(
        selected(&app),
        ["ada-doc", "ada-voice", "ada-reply"],
        "the strip beside the bubble selects"
    );
    // And a second click on the text leaves the message out again.
    click(&mut app, rect("ada-reply", "body").center());
    assert_eq!(selected(&app), ["ada-doc", "ada-voice"]);
}

/// While selecting, as in WhatsApp Web, every row has a check box in a
/// column on the left, the whole width of the row picks it, and the
/// selection stays open with nothing in it.
#[test]
fn while_selecting_every_row_has_a_check_box_on_the_left() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    let chat = sample_ids()[0].to_owned();
    let check = |message: &str| {
        let id = crate::ui::conversation::bubble_id(&chat, message).with("check");
        ctx.data(|data| data.get_temp::<egui::Rect>(id))
    };
    assert!(
        check("ada-reply").is_none(),
        "no check boxes outside a selection"
    );
    app.actions.push(crate::model::Action::StartSelection);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    assert_eq!(app.selection, Some((chat.clone(), Vec::new())));
    let rect = |message: &str| {
        let id = crate::ui::conversation::bubble_id(&chat, message).with("rect");
        ctx.data(|data| data.get_temp::<egui::Rect>(id))
            .unwrap_or_else(|| panic!("{message} is on screen"))
    };
    for (message, own) in [
        ("ada-voice", false),
        ("you-voice", true),
        ("ada-reply", false),
    ] {
        let boxed = check(message).unwrap_or_else(|| panic!("{message} has a check box"));
        let bubble = rect(message);
        assert!(
            boxed.right() < bubble.left(),
            "{message}'s check box sits left of its bubble"
        );
        assert!(bubble.y_range().contains(boxed.center().y));
        if own {
            assert!(
                bubble.right() > rect("ada-voice").right() + 50.0,
                "an own bubble stays on the right"
            );
        }
    }
    let click = |app: &mut App, pos: egui::Pos2| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(
            app,
            &ctx,
            vec![egui::Event::PointerMoved(pos), button(true)],
        );
        frame_with(app, &ctx, vec![button(false)]);
        render(app, &ctx);
    };
    click(&mut app, check("ada-voice").unwrap().center());
    assert_eq!(selected_ids(&app), ["ada-voice"], "the check box picks");
    // The view's margin, left of the check box.
    let margin = check("ada-reply").unwrap().left_center() - egui::vec2(10.0, 0.0);
    click(&mut app, margin);
    assert_eq!(
        selected_ids(&app),
        ["ada-voice", "ada-reply"],
        "the margin picks too"
    );
    click(&mut app, check("ada-voice").unwrap().center());
    click(&mut app, check("ada-reply").unwrap().center());
    assert_eq!(
        app.selection,
        Some((chat.clone(), Vec::new())),
        "unticking every message keeps selecting"
    );
}

#[test]
fn message_checkboxes_describe_the_message_and_checked_state() {
    let mut app = app();
    let chat = sample_ids()[0].to_owned();
    let conversation = app.conversations.get_mut(&chat).unwrap();
    conversation
        .messages
        .retain(|row| matches!(row.id.as_str(), "ada-voice" | "you-voice" | "ada-reply"));
    app.selection = Some((chat.clone(), vec!["ada-voice".into()]));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 780.0),
            )),
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    let tree = output.platform_output.accesskit_update.unwrap();
    let boxes: Vec<_> = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::accesskit::Role::CheckBox)
        .map(|(_, node)| node)
        .collect();
    assert_eq!(boxes.len(), 3);
    let labels: std::collections::HashSet<_> =
        boxes.iter().map(|node| node.label().unwrap()).collect();
    assert_eq!(labels.len(), 3, "each message has a distinct label");
    for row in &app.conversations[&chat].messages {
        let node = boxes
            .iter()
            .find(|node| node.label().unwrap().contains(&row.content.summary()))
            .expect("label identifies the message content");
        let label = node.label().unwrap();
        let sender = if row.from_me {
            "You".to_owned()
        } else {
            app.display_name_or(&row.sender, row.sender_name.as_deref())
        };
        assert!(label.contains(&sender), "label identifies the sender");
        assert!(label.contains(&crate::util::moment_stamp(app.locale, row.timestamp)));
        assert_eq!(
            node.toggled(),
            Some(if row.id == "ada-voice" {
                egui::accesskit::Toggled::True
            } else {
                egui::accesskit::Toggled::False
            })
        );
    }
}

#[test]
fn ineligible_messages_have_neither_selection_boxes_nor_menu_actions() {
    for content in [
        Content::Revoked,
        Content::PhoneOnly {
            view_once: true,
            live_location: false,
            once: None,
        },
        Content::Unsupported {
            what: "Test".into(),
        },
        Content::Poll {
            question: "Lunch?".into(),
            options: vec!["Yes".into(), "No".into()],
            state: Default::default(),
        },
        Content::Interactive {
            text: "Choose an option".into(),
            card: None,
        },
        Content::text("A selectable message"),
    ] {
        let selectable = matches!(content, Content::Text { .. });
        let mut app = app();
        let chat = sample_ids()[0].to_owned();
        let conversation = app.conversations.get_mut(&chat).unwrap();
        conversation.messages.retain(|row| row.id == "ada-reply");
        conversation.messages[0].content = content;
        app.selection = Some((chat.clone(), Vec::new()));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.attach(&ctx);
        for _ in 0..3 {
            render(&mut app, &ctx);
        }
        let check = crate::ui::conversation::bubble_id(&chat, "ada-reply").with("check");
        assert_eq!(
            ctx.data(|data| data.get_temp::<egui::Rect>(check).is_some()),
            selectable
        );
        let pick = crate::ui::conversation::bubble_id(&chat, "ada-reply").with("pick");
        assert_eq!(
            ctx.read_response(pick).unwrap().sense,
            if selectable {
                egui::Sense::click_and_drag()
            } else {
                egui::Sense::hover()
            },
            "only a visible checkbox can receive focus or start a sweep"
        );
        app.selection = None;
        render(&mut app, &ctx);
        app.open_message_menu = message_menu(&app, "ada-reply");
        render(&mut app, &ctx);
        let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
        assert!(nodes.iter().any(|(label, _, _)| label == "Copy message ID"));
        for action in ["Select", "Forward"] {
            assert_eq!(
                nodes.iter().any(|(label, _, _)| label == action),
                selectable,
                "only eligible messages offer {action}"
            );
        }
    }
}

#[test]
fn message_checkboxes_reveal_keyboard_focus_and_outline_the_box() {
    let mut app = app();
    let chat = sample_ids()[0].to_owned();
    let conversation = app.conversations.get_mut(&chat).unwrap();
    let timestamp = conversation.messages.last().unwrap().timestamp;
    conversation.messages = (0..12)
        .map(|index| {
            message(
                &chat,
                &format!("focus-{index}"),
                false,
                timestamp + index,
                Content::text("A short message for keyboard selection"),
            )
        })
        .collect();
    app.selection = Some((chat.clone(), Vec::new()));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    for _ in 0..3 {
        frame_sized(&mut app, &ctx, 360.0, Vec::new());
    }
    frame_sized(&mut app, &ctx, 360.0, tab());
    let (message, pick) = app.conversations[&chat]
        .messages
        .iter()
        .find_map(|row| {
            let id = crate::ui::conversation::bubble_id(&chat, &row.id).with("pick");
            ctx.read_response(id)
                .filter(|response| {
                    response.interact_rect.is_positive()
                        && response.interact_rect.y_range() != response.rect.y_range()
                })
                .map(|response| (row.id.clone(), response))
        })
        .expect("a partially clipped message checkbox is laid out");
    // Request focus inside the pass, as keyboard and accessibility
    // events do, so egui reports gained_focus to the scroll area.
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 360.0),
            )),
            ..Default::default()
        },
        |ui| {
            pick.request_focus();
            app.background_frame(ui.ctx());
            app.frame_ui(ui);
        },
    );
    output.textures_delta.clear();
    for _ in 0..3 {
        frame_sized(&mut app, &ctx, 360.0, Vec::new());
    }
    assert_eq!(ctx.memory(|memory| memory.focused()), Some(pick.id));
    assert!(
        !app.scroll_to_bottom,
        "keyboard focus releases the bottom pin"
    );
    let focused = ctx.read_response(pick.id).unwrap();
    assert_eq!(focused.interact_rect.y_range(), focused.rect.y_range());
    let check = ctx
        .data(|data| {
            data.get_temp::<egui::Rect>(
                crate::ui::conversation::bubble_id(&chat, &message).with("check"),
            )
        })
        .unwrap();
    let outline = ring(&ctx).expect("keyboard focus is visible");
    assert!(outline.contains_rect(check));
    assert!(outline.width() < check.width() + 12.0);
    let mut next_message = None;
    for _ in 0..50 {
        frame_sized(&mut app, &ctx, 360.0, tab());
        frame_sized(&mut app, &ctx, 360.0, Vec::new());
        let focused = ctx.memory(|memory| memory.focused());
        next_message = app.conversations[&chat].messages.iter().find_map(|row| {
            let id = crate::ui::conversation::bubble_id(&chat, &row.id).with("pick");
            (focused == Some(id) && row.id != message).then(|| row.id.clone())
        });
        if next_message.is_some() {
            break;
        }
    }
    let next_message = next_message.expect("Tab reaches another message checkbox");
    frame_sized(
        &mut app,
        &ctx,
        360.0,
        vec![key(egui::Key::Space, egui::Modifiers::NONE)],
    );
    assert_eq!(selected_ids(&app), [next_message]);
}

/// The pinned page shows each pin's notice beside the message it names,
/// rather than every notice together at the end of the transcript.
#[test]
fn the_pinned_page_spreads_its_notices_over_the_transcript() {
    let mut app = app();
    apply_flags(&mut app, Some("pinned"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut notices = Vec::new();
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
                notices = painted_label_centers(&ctx, "You pinned a message");
            },
        );
        output.textures_delta.clear();
    }
    let mut ys: Vec<f32> = notices.iter().map(|pos| pos.y).collect();
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    assert!(
        ys.len() >= 2,
        "the page shows the notices of the pins on screen: {ys:?}"
    );
    assert!(
        ys[ys.len() - 1] - ys[0] > 40.0,
        "each notice sits with its own message, not beside the others: {ys:?}"
    );
}

#[test]
fn the_bubble_menu_stars_the_message() {
    let mut app = app();
    app.backend.record_demo_commands();
    apply_flags(&mut app, Some("react-menu"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut pos = None;
    for _ in 0..3 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 2400.0),
                )),
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
                pos = painted_label_center(&ctx, "Star");
            },
        );
        output.textures_delta.clear();
    }
    let pos = pos.expect("Star is on the bubble menu");
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_sized(
        &mut app,
        &ctx,
        2400.0,
        vec![egui::Event::PointerMoved(pos), button(true)],
    );
    frame_sized(&mut app, &ctx, 2400.0, vec![button(false)]);
    let chat = sample_ids()[0].to_owned();
    let commands = app.backend.take_demo_commands();
    assert!(
        commands.iter().any(|command| matches!(
            command,
            crate::backend::Command::SetStar {
                chat: starred_chat,
                message: starred_message,
                starred: true,
            } if starred_chat == &chat && starred_message == "ada-link"
        )),
        "the bubble menu sends SetStar for that message: {commands:?}"
    );
}

#[test]
fn selected_documents_use_full_rows_and_delete_the_complete_selection() {
    for (for_everyone, switch_chat) in
        [(true, false), (false, false), (true, true), (false, true)]
    {
        let mut app = app();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = backend;
        let chat = sample_ids()[0].to_owned();
        let conversation = app.conversations.get_mut(&chat).unwrap();
        let mut document = conversation.message("ada-doc").unwrap().clone();
        if let Content::Document { media, .. } = &mut document.content {
            // Exercise the downloaded-file control that normally opens a PDF.
            media.path = Some(std::path::PathBuf::from("synthetic-selection-document.pdf"));
        }
        document.from_me = true;
        document.timestamp = crate::util::now();
        conversation.messages = ["pdf-1", "pdf-2", "pdf-3"]
            .map(|id| {
                let mut message = document.clone();
                message.id = id.into();
                message
            })
            .to_vec();
        app.selection = Some((chat.clone(), vec!["pdf-1".into()]));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.attach(&ctx);
        for _ in 0..3 {
            render(&mut app, &ctx);
        }
        let click = |app: &mut App, pos, button| {
            let event = |pressed| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame_with(app, &ctx, vec![egui::Event::PointerMoved(pos), event(true)]);
            frame_with(app, &ctx, vec![event(false)]);
        };
        let rect = |message: &str| {
            ctx.data(|data| {
                data.get_temp::<egui::Rect>(
                    crate::ui::conversation::bubble_id(&chat, message).with("rect"),
                )
            })
            .unwrap()
        };
        click(
            &mut app,
            rect("pdf-2").center(),
            egui::PointerButton::Primary,
        );
        let row = ctx
            .read_response(crate::ui::conversation::bubble_id(&chat, "pdf-3").with("pick"))
            .unwrap()
            .rect;
        click(
            &mut app,
            egui::pos2(row.left() + 15.0, row.center().y),
            egui::PointerButton::Primary,
        );
        assert_eq!(
            app.selection.as_ref().unwrap().1,
            ["pdf-1", "pdf-2", "pdf-3"]
        );
        click(
            &mut app,
            rect("pdf-2").center(),
            egui::PointerButton::Secondary,
        );
        let label = if for_everyone {
            "Delete for everyone"
        } else {
            "Delete for me"
        };
        let pos = accessible_nodes(&mut app, &ctx, Vec::new())
            .into_iter()
            .find(|(text, _, _)| text == label)
            .unwrap()
            .2;
        click(&mut app, pos, egui::PointerButton::Primary);
        assert_eq!(
            app.dialog,
            Some(Dialog::ConfirmDeleteSelection {
                chat: chat.clone(),
                messages: ["pdf-1", "pdf-2", "pdf-3"].map(str::to_owned).to_vec(),
                for_everyone,
            })
        );
        assert_eq!(app.conversations[&chat].messages.len(), 3);
        if switch_chat {
            app.open_chat = Some(SAMPLES[1].id.to_owned());
        }
        let other_count = app.conversations[SAMPLES[1].id].messages.len();
        for _ in 0..3 {
            render(&mut app, &ctx);
        }
        let pos = accessible_nodes(&mut app, &ctx, Vec::new())
            .into_iter()
            .find(|(text, role, _)| text == "Delete" && *role == egui::accesskit::Role::Button)
            .unwrap()
            .2;
        click(&mut app, pos, egui::PointerButton::Primary);
        assert!(
            app.dialog.is_none(),
            "confirmation closes after Delete: {:?}",
            app.dialog
        );
        if for_everyone {
            assert!(
                app.conversations[&chat]
                    .messages
                    .iter()
                    .all(|message| matches!(message.content, Content::Revoked))
            );
        } else {
            assert_eq!(
                app.conversations[&chat].messages.len(),
                3,
                "local removal waits for WhatsApp acknowledgement"
            );
        }
        let requested: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok())
            .filter_map(|command| match command {
                crate::backend::Command::DeleteLocal { chat: target, id }
                    if !for_everyone && target == chat =>
                {
                    Some(id)
                }
                crate::backend::Command::Revoke { chat: target, id }
                    if for_everyone && target == chat =>
                {
                    Some(id)
                }
                _ => None,
            })
            .collect();
        assert_eq!(requested, ["pdf-1", "pdf-2", "pdf-3"]);
        assert!(app.selection.is_none());
        assert_eq!(
            app.conversations[SAMPLES[1].id].messages.len(),
            other_count,
            "confirmation only affects the chat that owned the selection"
        );
    }
}

/// The menu lists actions only: sent, delivery, and read times open from
/// "Message info", and the message id is copied by a row that says so.
#[test]
fn message_menu_lists_actions_only() {
    use egui::accesskit::Role;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = app();
    apply_flags(&mut app, Some("react-menu"));
    app.attach(&ctx);
    render(&mut app, &ctx);
    let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
    let find = |prefix: &str| {
        nodes
            .iter()
            .find(|(label, _, _)| label.starts_with(prefix))
            .unwrap_or_else(|| panic!("no {prefix} row"))
            .clone()
    };
    for status in ["Sent ", "Delivered ", "Read "] {
        assert!(
            nodes.iter().all(|(label, _, _)| !label.starts_with(status)),
            "the menu has no {status}row"
        );
    }
    assert_eq!(find("Message info").1, Role::Button);
    let (_, role, copy) = find("Copy message ID");
    assert_eq!(role, Role::Button);

    let click = |app: &mut App, pos: egui::Pos2| {
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        accessible_nodes(app, &ctx, vec![egui::Event::PointerMoved(pos), press(true)]);
        accessible_nodes(app, &ctx, vec![press(false)]);
    };
    click(&mut app, copy);
    assert!(app.toasts.iter().any(|toast| toast.message == "Copied"));
}

#[test]
fn history_fidelity_message_menu_requests_before_the_chosen_message() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = app();
    apply_flags(&mut app, Some("react-menu"));
    app.attach(&ctx);
    app.backend.record_demo_commands();
    render(&mut app, &ctx);
    let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
    let (_, _, pos) = nodes
        .into_iter()
        .find(|(label, _, _)| label == "Reload earlier messages")
        .expect("reload action");
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    accessible_nodes(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(pos), press(true)],
    );
    accessible_nodes(&mut app, &ctx, vec![press(false)]);
    let commands = app.backend.take_demo_commands();
    assert!(commands.iter().any(|command| matches!(command,
        crate::backend::Command::ReloadHistory { chat, message }
        if Some(chat) == app.open_chat.as_ref() && message == "ada-link")));
    assert!(app.conversations[app.open_chat.as_ref().unwrap()].fetching_phone);
}

/// "Go to replied message" goes where clicking the quote goes, and
/// the list keeps focus on the replied message.
#[test]
fn the_menus_go_to_replied_message_does_what_the_quote_click_does() {
    let (mut on, target) = on_a_reply();
    on.ctx.enable_accesskit();
    open_menu_by_keys(&mut on.app, &on.ctx);
    choose_menu_item(&mut on.app, &on.ctx, "Go to replied message");
    assert_eq!(on.app.message_cursor.get(&on.chat), Some(&target));
    let label = current_message_label(&mut on).expect("the list has focus again");
    let body = on.app.conversations[&on.chat].messages[0].summary();
    assert!(label.contains(body.trim()), "{label} / {body}");
    let (mut clicked, target) = on_a_reply();
    clicked.click(Part::Named("quote"));
    assert_eq!(clicked.app.message_cursor.get(&clicked.chat), Some(&target));
}

/// A downloaded video's keyboard menu fills the window with it through
/// the menu's own "Open in the viewer", where its "Fill the window"
/// button takes it too.
#[test]
fn the_menus_open_in_the_viewer_does_what_the_videos_button_does() {
    let mut video = video_to_fetch();
    if let Some(media) = video.media_at_mut(None) {
        media.path = Some(sample_video());
    }
    let mut on = app_on_attachment(video.clone());
    on.ctx.enable_accesskit();
    on.app.video.silence();
    open_menu_by_keys(&mut on.app, &on.ctx);
    choose_menu_item(&mut on.app, &on.ctx, "Open in the viewer");
    let shown = |app: &App| {
        app.image_preview
            .as_ref()
            .map(|preview| preview.message().to_owned())
    };
    assert_eq!(shown(&on.app).as_deref(), Some("key-fixture"));
    // The video's own button, under a paused video's controls.
    let mut clicked = app_on_attachment(video);
    clicked.app.video.silence();
    clicked.app.actions.push(crate::model::Action::PlayVideo {
        message: "key-fixture".into(),
        path: sample_video(),
    });
    let started = std::time::Instant::now();
    while clicked
        .app
        .video
        .status("key-fixture")
        .is_none_or(|status| status.state != crate::video::State::Playing)
    {
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        render(&mut clicked.app, &clicked.ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    clicked.app.actions.push(crate::model::Action::PlayVideo {
        message: "key-fixture".into(),
        path: sample_video(),
    });
    render(&mut clicked.app, &clicked.ctx);
    let window = clicked
        .ctx
        .data(|data| {
            data.get_temp::<egui::Rect>(egui::Id::new(("video-window", "key-fixture")))
        })
        .expect("the paused video shows its controls");
    let at = window.center();
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut clicked.app,
        &clicked.ctx,
        vec![egui::Event::PointerMoved(at), press(true), press(false)],
    );
    render(&mut clicked.app, &clicked.ctx);
    assert_eq!(shown(&clicked.app), shown(&on.app));
}

/// In a group, "Info about {name}" opens the sender's info panel, as clicking
/// their name or picture does; one's own messages have none.
#[test]
fn the_menus_sender_info_does_what_the_name_click_does() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = app();
    app.attach(&ctx);
    // The groups in a fixed order (the map's own order changes from run
    // to run), and the first plain text message from someone else with
    // their name drawn well inside the window. A text message's click
    // target spans its bubble for selecting, so its name is where a
    // click could be lost.
    let mut groups: Vec<_> = app
        .conversations
        .keys()
        .filter(|chat| chat.ends_with("@g.us"))
        .cloned()
        .collect();
    groups.sort();
    let inside =
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 780.0)).shrink(120.0);
    let (chat, message, name_rect) = groups
        .into_iter()
        .find_map(|chat| {
            app.open_chat = Some(chat.clone());
            // A chat scrolls into place over its first frames.
            for _ in 0..6 {
                render(&mut app, &ctx);
            }
            app.conversations[&chat]
                .messages
                .iter()
                .filter(|message| {
                    !message.from_me && matches!(message.content, Content::Text { .. })
                })
                .find_map(|message| {
                    ctx.data(|data| {
                        data.get_temp::<egui::Rect>(
                            crate::ui::conversation::bubble_id(&chat, &message.id)
                                .with("sender"),
                        )
                    })
                    .filter(|rect| inside.contains_rect(*rect))
                    .map(|rect| (chat.clone(), message.clone(), rect))
                })
        })
        .expect("a group text message from someone else, its sender's name on screen");
    let at = name_rect.center();
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(at), press(true), press(false)],
    );
    render(&mut app, &ctx);
    let by_click = app.info.take().map(|info| info.chat);
    assert_eq!(
        by_click.as_ref(),
        Some(&message.sender),
        "the sender's info"
    );
    render(&mut app, &ctx);
    app.message_cursor.insert(chat.clone(), message.id.clone());
    focus_messages(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::F10, egui::Modifiers::SHIFT);
    let name = app.display_name_or(&message.sender, message.sender_name.as_deref());
    choose_menu_item(
        &mut app,
        &ctx,
        &format!("Info about {}", name.trim_start_matches('~')),
    );
    assert_eq!(
        app.info.map(|info| info.chat),
        by_click,
        "the menu does what the click does"
    );
}

/// From the keys' menu, a replied message that is not loaded is waited
/// for, as G waits for it.
#[test]
fn the_menus_go_to_replied_message_waits_for_one_not_loaded() {
    let (mut on, target) = on_a_reply_not_loaded();
    on.ctx.enable_accesskit();
    open_menu_by_keys(&mut on.app, &on.ctx);
    choose_menu_item(&mut on.app, &on.ctx, "Go to replied message");
    assert_eq!(current_message(&on), "key-fixture");
    assert!(
        spoke(&on.app, "Loading the replied message"),
        "{:?}",
        on.app.announcer.spoken()
    );
    // Focus back in the list from the menu is not a move on.
    deliver(&mut on, vec![target]);
    assert_eq!(current_message(&on), "not-loaded");
}

/// Every button of an interactive card is an entry of the menu the keys
/// open: usable ones act as a click does, unavailable ones do nothing.
/// The menu opened otherwise, as with the pointer, is as it was.
#[test]
fn the_message_menu_lists_interactive_buttons() {
    let count = |nodes: &[(String, egui::accesskit::Role, egui::Pos2)], label: &str| {
        nodes.iter().filter(|(name, _, _)| name == label).count()
    };
    let labels = ["Tell me more", "Choose a session", "Copy invitation code"];
    let unavailable = "Open registration form, unavailable: Open this option in WhatsApp Web or on your phone";
    let start = || {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = app();
        apply_flags(&mut app, Some("interactive-actions"));
        app.backend.record_demo_commands();
        app.attach(&ctx);
        render(&mut app, &ctx);
        (app, ctx)
    };
    let (mut app, ctx) = start();
    let before = accessible_nodes(&mut app, &ctx, Vec::new());
    app.open_message_menu = message_menu(&app, "interactive-card");
    render(&mut app, &ctx);
    let after = accessible_nodes(&mut app, &ctx, Vec::new());
    for label in labels.into_iter().chain([unavailable]) {
        assert_eq!(
            count(&after, label),
            count(&before, label),
            "{label} is no entry of a menu the keys did not open"
        );
    }
    let (mut app, ctx) = start();
    let before = accessible_nodes(&mut app, &ctx, Vec::new());
    ctx.data_mut(|data| data.insert_temp(crate::theme::keyboard_focus_id(), true));
    app.open_message_menu = message_menu(&app, "interactive-card");
    render(&mut app, &ctx);
    let after = accessible_nodes(&mut app, &ctx, Vec::new());
    // The card's own rows carry the same names, so each name appears once
    // more with the menu open.
    for label in labels {
        assert_eq!(
            count(&after, label),
            count(&before, label) + 1,
            "{label} is a menu entry"
        );
    }
    // The unavailable button's entry says why in its name, and is
    // disabled, as the card's own row is.
    assert_eq!(count(&after, unavailable), 1, "the entry names its reason");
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
    let tree = output.platform_output.accesskit_update.unwrap();
    let states: Vec<(bool, bool)> = tree
        .nodes
        .iter()
        .filter(|(_, node)| {
            node.role() == egui::accesskit::Role::Button
                && (node.label() == Some(unavailable)
                    || node.label() == Some("Open registration form"))
        })
        .map(|(_, node)| (node.is_disabled(), node.label() == Some(unavailable)))
        .collect();
    assert_eq!(states.len(), 2, "{states:?}");
    assert!(states.iter().all(|(disabled, _)| *disabled), "{states:?}");
    // The disabled row takes the click: nothing under the menu, which
    // the keys open over the message, acts.
    let commands = click_entry(&mut app, &ctx, unavailable);
    assert!(
        !commands.iter().any(|command| matches!(
            command,
            egui::OutputCommand::OpenUrl(_) | egui::OutputCommand::CopyText(_)
        )),
        "a click on a disabled row reached the card below: {commands:?}"
    );
    assert!(app.dialog.is_none());
    // Chosen from the keys, an entry does what its button's click does.
    let (mut app, ctx) = start();
    let choose = |app: &mut App, label: &str| {
        app.message_cursor
            .insert(SAMPLES[0].id.into(), "interactive-card".into());
        focus_messages(app, &ctx);
        press_key(app, &ctx, egui::Key::F10, egui::Modifiers::SHIFT);
        choose_menu_item(app, &ctx, label);
    };
    choose(&mut app, "Copy invitation code");
    assert!(
        app.toasts.iter().any(|toast| toast.message == "Copied"),
        "the code is copied"
    );
    choose(&mut app, "Choose a session");
    assert!(matches!(
        app.dialog,
        Some(Dialog::InteractiveList { button: 1, .. })
    ));
}

/// Opening the log hands it to the worker, which waits to see it open or
/// shows it in its folder, instead of the fire-and-forget attachment path
/// that opened nothing on Linux desktops without a handler for it.
#[test]
fn opening_the_log_goes_through_the_checked_opener() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    let log = app.dirs.log_file();
    app.actions.push(crate::model::Action::OpenLog(log.clone()));
    render(&mut app, &ctx);
    assert!(
        app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(
                command,
                crate::backend::Command::OpenLog(path) if path == &log
            ))
    );
}

/// A downloaded image's menu copies the picture itself, as the preview
/// does; one that is not downloaded yet offers no copy.
#[test]
fn the_menu_of_a_downloaded_image_copies_it() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let chat = sample_ids()[0].to_owned();
    for downloaded in [true, false] {
        let mut app = app();
        // A real file: a path whose file is gone downloads again instead.
        let (path, _) = sample_files(&app);
        app.attach(&ctx);
        app.backend.record_demo_commands();
        let mut photo = media("image/jpeg", 120_000, Some(800), Some(600));
        photo.path = downloaded.then(|| path.clone());
        app.conversations.get_mut(&chat).unwrap().messages = vec![message(
            &chat,
            "copy-photo",
            false,
            100,
            Content::Image {
                motion: None,
                caption: None,
                media: photo,
            },
        )];
        app.open_message_menu = Some((chat.clone(), "copy-photo".into()));
        render(&mut app, &ctx);
        let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
        let copy = nodes
            .iter()
            .find(|(label, _, _)| label == "Copy image")
            .map(|(_, _, pos)| *pos);
        assert_eq!(
            copy.is_some(),
            downloaded,
            "Copy image only when downloaded"
        );
        let Some(pos) = copy else { continue };
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        accessible_nodes(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(pos), press(true)],
        );
        accessible_nodes(&mut app, &ctx, vec![press(false)]);
        assert!(
            app.backend
                .take_demo_commands()
                .iter()
                .any(|command| matches!(
                    command,
                    crate::backend::Command::PrepareClipboardImage(copied) if copied == &path
                )),
            "the image goes to the clipboard"
        );
    }
}

#[test]
fn enter_submits_the_locked_chat_code_and_keeps_wrong_codes_locked() {
    for code in ["wrong-code", "demo-code"] {
        let mut app = app();
        apply_flags(&mut app, Some("locked-prompt"));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        frame_with(&mut app, &ctx, vec![egui::Event::Text(code.into())]);
        assert_eq!(app.chat_lock_entry, code);
        frame_with(
            &mut app,
            &ctx,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(app.locked_folder, code == "demo-code");
        assert_eq!(app.dialog.is_none(), code == "demo-code");
    }
}

#[test]
fn enter_creates_a_lock_code_only_when_confirmation_matches() {
    for confirmation in ["different", "fixture-code"] {
        let mut app = app();
        apply_flags(&mut app, Some("locked-setup"));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        frame_with(
            &mut app,
            &ctx,
            vec![egui::Event::Text("fixture-code".into())],
        );
        frame_with(
            &mut app,
            &ctx,
            vec![key(egui::Key::Tab, egui::Modifiers::NONE)],
        );
        frame_with(&mut app, &ctx, vec![egui::Event::Text(confirmation.into())]);
        assert_eq!(app.chat_lock_confirm, confirmation);
        frame_with(
            &mut app,
            &ctx,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(app.locked_folder, confirmation == "fixture-code");
        assert_eq!(
            app.settings.verifies_chat_lock_code("fixture-code"),
            confirmation == "fixture-code"
        );
    }
}

#[test]
fn an_open_context_menu_outlines_its_message_without_a_reaction_picker() {
    let mut app = app();
    apply_flags(&mut app, Some("react-menu"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    let id = crate::ui::conversation::bubble_id(sample_ids()[0], "ada-link");
    let target = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
        .unwrap()
        .expand(2.0);
    let accent = app.palette.accent;
    let outline_count = |shapes: &[egui::epaint::ClippedShape]| {
        shapes
            .iter()
            .filter(|shape| {
                matches!(&shape.shape, egui::Shape::Rect(rect)
            if rect.rect == target && rect.stroke.color == accent
                && rect.stroke.width == crate::theme::FOCUS_STROKE_WIDTH
                && rect.stroke_kind == egui::StrokeKind::Outside)
            })
            .count()
    };
    assert!(app.reaction_target.is_none());
    assert_eq!(outline_count(&shapes), 1);
    app.open_message_menu = None;
    egui::Popup::close_id(&ctx, id.with("popup"));
    let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    assert_eq!(outline_count(&shapes), 0);
}

#[test]
fn a_demo_flag_keeps_the_reaction_menu_open() {
    let mut app = app();
    apply_flags(&mut app, Some("react-menu"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    let popup = crate::ui::conversation::bubble_id(&chat, "ada-link").with("popup");
    assert!(
        egui::Popup::is_id_open(&ctx, popup),
        "react-menu opens the message context menu"
    );
}

#[test]
fn a_reaction_picker_choice_uses_the_same_react_path() {
    let mut app = app();
    app.backend.record_demo_commands();
    apply_flags(&mut app, Some("react-picker"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    assert!(app.reaction_target.is_some());

    let chat = sample_ids()[0].to_owned();
    let current = app
        .conversations
        .get(&chat)
        .and_then(|conversation| conversation.message("ada-link"))
        .and_then(crate::ui::conversation::own_reaction);
    let emoji = crate::ui::conversation::reaction_choice(current, "🦀");
    assert_eq!(emoji, "🦀");
    app.actions.push(crate::model::Action::React {
        chat,
        message: "ada-link".into(),
        emoji,
    });
    render(&mut app, &ctx);
    assert!(app.reaction_target.is_none());
    let commands = app.backend.take_demo_commands();
    assert!(commands.iter().any(|command| matches!(
        command,
        crate::backend::Command::React { emoji, .. } if emoji == "🦀"
    )));
}

/// Clicks the published hover control and checks it opens the picker for
/// exactly that message without leaking into reply or the context menu.
#[test]
fn clicking_the_hover_reaction_control_opens_the_picker_for_that_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    let chat = sample_ids()[0].to_owned();
    let message = "ada-link";
    assert!(app.reaction_target.is_none());

    let id = crate::ui::conversation::bubble_id(&chat, message);
    let affordance = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("react-rect")))
        .expect("the hover control publishes its rect");
    let bubble = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
        .expect("the bubble publishes its rect");

    // The control sits beside the bubble, never over its text or link, so
    // it cannot swallow link clicks or text selection.
    assert!(
        !affordance.intersects(bubble),
        "the control {affordance:?} overlaps the bubble {bubble:?}"
    );
    let body = ctx.data(|data| data.get_temp::<egui::Rect>(id.with("body")));
    assert!(
        body.is_none_or(|body| !affordance.intersects(body)),
        "the control {affordance:?} covers the message body"
    );

    // Hover the message, then click the published control.
    let pos = affordance.center();
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(bubble.center())],
    );
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(pos), press(true)],
    );
    frame_with(&mut app, &ctx, vec![press(false)]);
    assert_eq!(
        app.reaction_target,
        Some((chat.clone(), message.to_owned())),
        "the hover control opens the picker for this exact message"
    );
    assert!(
        app.open_message_menu.is_none(),
        "the click opens the picker, not the context menu"
    );
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    assert!(
        !egui::Popup::is_id_open(&ctx, id.with("popup")),
        "the context menu stays closed beside a picker opened from hover"
    );
    assert!(app.reaction_target.is_some(), "the picker stays open");
    assert!(app.reply_to.is_none(), "the click does not start a reply");
}

/// Forward sits a step past reply and opens the same dialog the context
/// menu does, for the message it is drawn beside.
#[test]
fn clicking_the_hover_forward_control_opens_the_forward_dialog() {
    let mut app = app();
    let chat = sample_ids()[0].to_owned();
    app.conversations.get_mut(&chat).unwrap().messages = vec![message(
        &chat,
        "forward-me",
        false,
        100,
        Content::text("Forward me"),
    )];
    let ctx = egui::Context::default();
    app.attach(&ctx);
    for _ in 0..3 {
        render(&mut app, &ctx);
    }

    let id = crate::ui::conversation::bubble_id(&chat, "forward-me");
    let bubble = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
        .expect("the bubble publishes its rect");
    let forward = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("forward-rect")))
        .expect("the forward control publishes its rect");
    assert!(
        !forward.intersects(bubble),
        "the control {forward:?} overlaps the bubble {bubble:?}"
    );

    let pos = forward.center();
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(bubble.center())],
    );
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(pos), press(true)],
    );
    frame_with(&mut app, &ctx, vec![press(false)]);
    assert!(
        matches!(
            &app.dialog,
            Some(Dialog::Forward { messages, .. }) if messages == &["forward-me".to_owned()]
        ),
        "the control forwards this message, got {:?}",
        app.dialog
    );
}

/// The hover control is beside the bubble, so double-click reply and the
/// right-click context menu keep working while it is registered.
#[test]
fn the_hover_reaction_control_leaves_reply_and_the_menu_alone() {
    let mut app = app();
    let chat = sample_ids()[0].to_owned();
    app.conversations.get_mut(&chat).unwrap().messages = vec![message(
        &chat,
        "text",
        false,
        100,
        Content::text("Double-click me"),
    )];
    let ctx = egui::Context::default();
    app.attach(&ctx);
    for _ in 0..3 {
        render(&mut app, &ctx);
    }

    let id = crate::ui::conversation::bubble_id(&chat, "text");
    let affordance = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("react-rect")))
        .expect("the hover control publishes its rect");
    let bubble = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
        .expect("the bubble publishes its rect");
    assert!(
        !affordance.intersects(bubble),
        "the control {affordance:?} overlaps the bubble {bubble:?}"
    );

    // A double-click on the bubble padding still replies, not reacts.
    let pad = bubble.left_center() + egui::vec2(4.0, 0.0);
    let press = |pressed| egui::Event::PointerButton {
        pos: pad,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for events in [
        vec![egui::Event::PointerMoved(pad), press(true)],
        vec![press(false)],
        vec![press(true)],
        vec![press(false)],
        vec![],
    ] {
        frame_with(&mut app, &ctx, events);
    }
    assert_eq!(
        app.reply_to.as_deref(),
        Some("text"),
        "double-click reply keeps working beside the control"
    );
    assert!(app.reaction_target.is_none(), "a double-click never reacts");

    // A right-click on the bubble still opens the context menu, not the
    // picker. The reply bar made the view shorter, and the chat, which
    // sits at the bottom of the view, moved up with it.
    let bubble = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
        .expect("the bubble publishes its rect");
    let press = |pressed| egui::Event::PointerButton {
        pos: bubble.center(),
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(bubble.center()), press(true)],
    );
    frame_with(&mut app, &ctx, vec![press(false)]);
    assert!(
        egui::Popup::is_id_open(&ctx, id.with("popup")),
        "a right-click on the bubble still opens the context menu"
    );
    assert!(
        app.reaction_target.is_none(),
        "the context menu does not open the reaction picker"
    );
}

/// A message scrolled up under the chat header is hidden there, so a
/// right-click on the header does not open that message's menu.
#[test]
fn right_click_on_the_header_does_not_reach_a_message_under_it() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let viewport = app
        .selection_view
        .lock()
        .unwrap()
        .expect("the transcript was drawn");
    let chat = app.open_chat.clone().expect("a chat is open");
    let (id, bubble) = app.conversations[&chat]
        .messages
        .iter()
        .map(|message| crate::ui::conversation::bubble_id(&chat, &message.id))
        .find_map(|id| {
            let rect = ctx.data(|data| data.get_temp::<egui::Rect>(id.with("rect")))?;
            (rect.top() < viewport.top() - 8.0 && rect.bottom() > viewport.top() + 8.0)
                .then_some((id, rect))
        })
        .expect("a message runs under the header");
    let right_click = |app: &mut App, pos: egui::Pos2| {
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(app, &ctx, vec![egui::Event::PointerMoved(pos), press(true)]);
        frame_with(app, &ctx, vec![press(false)]);
        frame_with(app, &ctx, Vec::new());
    };
    let hidden = egui::pos2(bubble.center().x, viewport.top() - 4.0);
    assert!(bubble.contains(hidden));
    right_click(&mut app, hidden);
    assert!(
        !egui::Popup::is_id_open(&ctx, id.with("popup")),
        "the header's right-click opened the hidden message's menu"
    );

    // The visible part of the same message still opens it.
    right_click(
        &mut app,
        egui::pos2(bubble.center().x, viewport.top() + 4.0),
    );
    assert!(
        egui::Popup::is_id_open(&ctx, id.with("popup")),
        "a right-click on the visible part opens the menu"
    );
}

/// A location in our own bubble keeps one width from frame to frame
/// instead of flickering, and stays a card rather than spanning the chat.
#[test]
fn our_location_cards_hold_still() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    apply_flags(&mut app, Some("live"));
    let id = crate::ui::conversation::bubble_id(sample_ids()[0], "ada-location-now");
    let rect =
        |ctx: &egui::Context| ctx.data(|data| data.get_temp::<egui::Rect>(id.with("rect")));
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    let first = rect(&ctx).expect("the location bubble was drawn");
    for _ in 0..4 {
        render(&mut app, &ctx);
        assert_eq!(rect(&ctx), Some(first), "the bubble moved between frames");
    }
    assert!(first.width() < 360.0, "the card spans {}", first.width());
}

#[test]
fn switching_chats_closes_the_reaction_picker() {
    let mut app = app();
    apply_flags(&mut app, Some("react-picker"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    assert!(app.reaction_target.is_some());
    assert_eq!(app.open_chat.as_deref(), Some(sample_ids()[0]));

    app.actions
        .push(crate::model::Action::OpenChat(sample_ids()[1].into()));
    render(&mut app, &ctx);

    assert_eq!(app.open_chat.as_deref(), Some(sample_ids()[1]));
    assert!(
        app.reaction_target.is_none(),
        "switching chats must drop the previous reaction target"
    );
    assert!(app.reaction_anchor.is_none());
}

#[test]
fn reaction_picker_keeps_its_menu_and_target_visible_and_freezes_the_chat() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    apply_flags(&mut app, Some("react-picker"));
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    let id = crate::ui::conversation::bubble_id(sample_ids()[0], "ada-link");
    let menu = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("menu-rect")))
        .unwrap();
    let picker = ctx
        .data(|data| data.get_temp::<egui::Rect>(egui::Id::new("reaction-picker-rect")))
        .unwrap();
    assert!(egui::Popup::is_id_open(&ctx, id.with("popup")));
    assert!(
        !menu.intersects(picker),
        "menu {menu:?} overlaps picker {picker:?}"
    );
    let before = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
        .unwrap();
    assert!(before.intersects(ctx.content_rect()), "target is visible");
    frame_with(
        &mut app,
        &ctx,
        vec![
            egui::Event::PointerMoved(egui::pos2(1150.0, 400.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                phase: egui::TouchPhase::Move,
                delta: egui::vec2(0.0, 180.0),
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    render(&mut app, &ctx);
    let after = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
        .unwrap();
    assert_eq!(before, after, "wheel does not move the target conversation");
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    render(&mut app, &ctx);
    assert!(app.reaction_target.is_none());
    assert!(!egui::Popup::is_id_open(&ctx, id.with("popup")));
}

#[test]
fn opening_settings_does_not_write_account_privacy() {
    let mut app = app();
    app.backend.record_demo_commands();
    apply_flags(&mut app, Some("settings"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let commands = app.backend.take_demo_commands();
    assert!(
        !commands.iter().any(|command| matches!(
            command,
            crate::backend::Command::SetAccountPrivacy { .. }
        )),
        "opening Settings must not write privacy"
    );
}

#[test]
fn set_account_privacy_enqueues_the_phone_write() {
    let mut app = app();
    app.backend.record_demo_commands();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.actions.push(crate::model::Action::SetAccountPrivacy {
        kind: crate::privacy::PrivacyKind::Profile,
        choice: crate::privacy::PrivacyChoice::Nobody,
    });
    render(&mut app, &ctx);
    let commands = app.backend.take_demo_commands();
    assert!(
        commands.iter().any(|command| matches!(
            command,
            crate::backend::Command::SetAccountPrivacy {
                kind: crate::privacy::PrivacyKind::Profile,
                choice: crate::privacy::PrivacyChoice::Nobody,
            }
        )),
        "picking a value writes it to the phone"
    );
    // A second pick waits for the first, and an Except list is never
    // written from here.
    for choice in [
        crate::privacy::PrivacyChoice::Everyone,
        crate::privacy::PrivacyChoice::Except,
    ] {
        app.actions.push(crate::model::Action::SetAccountPrivacy {
            kind: crate::privacy::PrivacyKind::Profile,
            choice,
        });
    }
    app.actions.push(crate::model::Action::SetAccountPrivacy {
        kind: crate::privacy::PrivacyKind::About,
        choice: crate::privacy::PrivacyChoice::Except,
    });
    render(&mut app, &ctx);
    assert!(
        !app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(
                command,
                crate::backend::Command::SetAccountPrivacy { .. }
            )),
        "nothing else is written"
    );
}

#[test]
fn opening_settings_reads_account_privacy_again() {
    let mut app = app();
    app.backend.record_demo_commands();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.actions
        .push(crate::model::Action::Open(crate::model::Page::Settings));
    render(&mut app, &ctx);
    assert!(
        app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(command, crate::backend::Command::FetchAccountPrivacy))
    );
}
