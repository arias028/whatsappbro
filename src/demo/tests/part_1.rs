use super::*;


/// Two contacts typing in the open group keep the window drawing every
/// refresh, but only about ten times a second while a screen reader is
/// attached: at the display's rate its thread could not answer the
/// reader's window messages in time.
#[test]
fn a_contact_typing_steps_the_window_only_with_a_screen_reader() {
    let run = |reader: bool| {
        let mut app = app();
        apply_flags(&mut app, Some("typers"));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        if reader {
            ctx.enable_accesskit();
        }
        let mut delay = std::time::Duration::MAX;
        // Avatars and media load on threads that ask for a frame when
        // they finish; measure once three frames in a row had none
        // pending.
        let mut settled = 0;
        for frame in 0..400 {
            if ctx.has_pending_images() {
                settled = 0;
                std::thread::sleep(std::time::Duration::from_millis(10));
            } else {
                settled += 1;
            }
            if frame >= 8 && settled > 3 {
                break;
            }
            let input = egui::RawInput {
                time: Some(10.0 + f64::from(frame) * 0.1),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            });
            output.textures_delta.clear();
            delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        (delay, ctx.repaint_causes())
    };
    let from_the_dots = |causes: &[egui::RepaintCause]| {
        causes
            .iter()
            .any(|cause| cause.file.ends_with("conversation.rs"))
    };
    let (plain, causes) = run(false);
    assert_eq!(plain, std::time::Duration::ZERO, "{causes:?}");
    assert!(from_the_dots(&causes), "{causes:?}");
    let (stepped, causes) = run(true);
    assert!(
        stepped > std::time::Duration::from_millis(75) && stepped <= crate::motion::STEP,
        "{stepped:?}: {causes:?}"
    );
    assert!(from_the_dots(&causes), "{causes:?}");
}

/// A sent message moves its chat up, and a chat list within a row of the
/// top follows it there; a list scrolled further down keeps its place.
#[test]
fn sending_a_message_scrolls_the_chat_list_back_to_the_top_only_from_near_it() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let offset = || {
        ctx.data(|data| data.get_temp::<f32>(crate::ui::chats::list_offset_id()))
            .expect("the chat list was drawn")
    };
    // Short enough that the sample chats do not all fit.
    let render = |app: &mut App| {
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 420.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            });
            output.textures_delta.clear();
        }
    };
    let send = |app: &mut App| {
        let last = app.visible_chats().last().map(|chat| chat.id.clone());
        app.actions.push(crate::model::Action::SendText {
            chat: last.expect("sample chats"),
            text: "Fixture".into(),
            quoting: None,
        });
        render(app);
    };
    let last = app.visible_chats().last().map(|chat| chat.id.clone());
    app.scroll_chat_into_view = last;
    render(&mut app);
    let far = offset();
    assert!(far > crate::theme::ROW_HEIGHT, "the list starts far down");
    send(&mut app);
    assert_eq!(offset(), far, "a reader far down keeps their place");

    let near = crate::theme::ROW_HEIGHT / 2.0;
    let id = ctx
        .data(|data| data.get_temp::<egui::Id>(crate::ui::chats::list_offset_id().with("id")))
        .expect("the chat list was drawn");
    let mut state = egui::scroll_area::State::load(&ctx, id).expect("scroll state");
    state.offset.y = near;
    state.store(&ctx, id);
    render(&mut app);
    assert_eq!(offset(), near, "the list is just below the top");
    send(&mut app);
    assert_eq!(offset(), 0.0, "the list is back at the top");
}

/// Enter opens the batch menu while retaining the selected messages and checkbox focus.
#[test]
fn keyboard_activation_opens_batch_delete_without_changing_selection() {
    let mut app = app();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    let chat = SAMPLES[0].id;
    let selected = vec!["ada-doc".to_owned(), "ada-reply".to_owned()];
    app.selection = Some((chat.into(), selected.clone()));
    render(&mut app, &ctx);
    let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
    assert!(
        nodes
            .iter()
            .any(|(label, _, _)| label.starts_with("Select message from ")),
        "selection rows have accessible labels"
    );
    let pick = crate::ui::conversation::bubble_id(chat, "ada-reply").with("pick");
    ctx.memory_mut(|memory| memory.request_focus(pick));
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);
    assert!(egui::Popup::is_id_open(&ctx, pick.with("popup")));
    assert_eq!(app.selection.as_ref().unwrap().1, selected);
    assert!(app.dialog.is_none(), "opening the menu never deletes");
    let bubble = crate::ui::conversation::bubble_id(chat, "ada-reply");
    let row_outline = ctx
        .data(|data| data.get_temp::<crate::theme::FocusOutline>(pick.with("focus-outline")))
        .unwrap();
    let bubble_outline = ctx
        .data(|data| data.get_temp::<crate::theme::FocusOutline>(bubble.with("focus-outline")))
        .unwrap();
    let check = ctx
        .data(|data| data.get_temp::<egui::Rect>(bubble.with("check")))
        .unwrap();
    assert!(row_outline.rect.contains_rect(check));
    assert_eq!(row_outline.rect, bubble_outline.rect);
}

/// A clicked notification lands on the message it announced and keeps it
/// in view, even with the unread divider far above it.
#[test]
fn an_opened_message_stays_in_view_below_a_distant_unread_divider() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = SAMPLES[0].id;
    let conversation = app.conversations.get_mut(chat).unwrap();
    let mut template = conversation.messages.last().unwrap().clone();
    template.from_me = false;
    for n in 0..40 {
        let mut row = template.clone();
        row.id = format!("unread-{n}");
        row.timestamp = template.timestamp + 1 + n;
        row.content = crate::model::Content::text(format!("Unread line {n}"));
        conversation.messages.push(row);
    }
    let mut announced = template.clone();
    announced.id = "announced".into();
    announced.timestamp = template.timestamp + 100;
    announced.content = crate::model::Content::text("The announced message");
    conversation.messages.push(announced);
    app.chats
        .iter_mut()
        .find(|row| row.id == chat)
        .unwrap()
        .unread = 41;
    app.open_chat = None;

    app.actions.push(crate::model::Action::OpenMessage {
        chat: chat.into(),
        message: "announced".into(),
    });
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    let visible = shapes.iter().any(|clipped| {
        matches!(&clipped.shape, egui::Shape::Text(text)
            if text.galley.text().contains("The announced message")
                && clipped.clip_rect.contains(text.pos + egui::vec2(1.0, 1.0)))
    });
    assert!(visible, "the announced message is on screen");
}

/// Paints the self-chat through the real bubble path and checks what reaches
/// the screen: every row in bidi order, brackets mirrored, the message
/// flush right, and the time on its own row at the bottom right.
#[test]
fn rtl_self_chat_bubbles_render_like_whatsapp() {
    fn collect(
        shape: &egui::Shape,
        out: &mut Vec<(egui::Pos2, std::sync::Arc<egui::Galley>)>,
        images: &mut Vec<egui::Rect>,
    ) {
        match shape {
            egui::Shape::Text(text) => out.push((text.pos, text.galley.clone())),
            egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
                images.push(mesh.calc_bounds());
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, out, images);
                }
            }
            _ => {}
        }
    }
    let mut app = app();
    apply_flags(&mut app, Some("rtl-self"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    let mut texts = Vec::new();
    let mut images = Vec::new();
    for shape in &shapes {
        collect(&shape.shape, &mut texts, &mut images);
    }
    let atlas = ctx.fonts(|fonts| fonts.image());
    let clocks: Vec<String> = app.conversations[ME]
        .messages
        .iter()
        .map(|message| crate::util::clock(message.timestamp))
        .collect();
    assert_ne!(clocks[0], clocks[1], "each bubble has its own time");
    for (first_line, clock) in [
        ("בדיקת RTL בלבד\n", &clocks[0]),
        ("שלום!\n", &clocks[1]),
        ("إلى السطر التالي\n", &clocks[2]),
    ] {
        let (pos, body) = texts
            .iter()
            .find(|(_, galley)| galley.text().starts_with(first_line))
            .unwrap_or_else(|| panic!("painted body starting {first_line:?}"));
        crate::bidi::assert_rows_follow_uba(body, &atlas);
        crate::bidi::assert_right_aligned(body);
        let body_right = body
            .rows
            .iter()
            .flat_map(|placed| {
                placed
                    .row
                    .glyphs
                    .iter()
                    .map(move |glyph| pos.x + placed.pos.x + glyph.max_x())
            })
            .fold(f32::NEG_INFINITY, f32::max);
        let body_bottom = pos.y + body.rows.last().expect("rows").rect().max.y;
        let (time_pos, time) = texts
            .iter()
            .find(|(_, galley)| galley.text() == clock.as_str())
            .unwrap_or_else(|| panic!("painted time {clock}"));
        assert!(
            time_pos.y >= body_bottom - 0.5,
            "time at {} overlaps the last row ending at {body_bottom}",
            time_pos.y
        );
        let gap = body_right - (time_pos.x + time.size().x);
        assert!(
            (0.0..40.0).contains(&gap),
            "time should end beside the ticks at the right edge, {gap} short of it"
        );
        let body_rect = body
            .rows
            .iter()
            .map(|placed| placed.rect().translate(pos.to_vec2()))
            .reduce(|a, b| a.union(b))
            .expect("rows");
        let row_height = body.rows[0].row.size.y;
        // A picture may overhang its row: Apple's cell, transparent above
        // and below the emoji, and Segoe UI Emoji's narrower families,
        // drawn at their full height, reach up to a tenth of a row past it.
        let overhang = row_height * 0.1;
        // Only images inside the text are emoji; a wallpaper tile behind
        // the bubble can have its centre there too.
        let emoji: Vec<&egui::Rect> = images
            .iter()
            .filter(|image| {
                body_rect
                    .expand2(egui::vec2(1.0, overhang))
                    .contains_rect(**image)
            })
            .collect();
        let placeholders = body.text().matches(crate::emoji::PLACEHOLDER).count();
        if crate::emoji::available() {
            assert_eq!(emoji.len(), placeholders, "one bitmap per emoji");
        }
        for image in &emoji {
            assert!(
                image.width().max(image.height()) >= row_height,
                "emoji {image:?} shrank below the row height {row_height}"
            );
        }
        for placed in &body.rows {
            for glyph in &placed.row.glyphs {
                if glyph.uv_rect.is_nothing()
                    || glyph.chr.is_whitespace()
                    || glyph.chr == crate::emoji::PLACEHOLDER
                {
                    continue;
                }
                let ink = egui::Rect::from_min_size(
                    *pos + placed.pos.to_vec2() + egui::vec2(glyph.pos.x, 0.0),
                    egui::vec2(glyph.advance_width, placed.row.size.y),
                );
                for image in &emoji {
                    // Only a sideways overlap in the same line counts.
                    assert!(
                        !image.shrink2(egui::vec2(0.5, overhang)).intersects(ink),
                        "emoji at {image:?} overlaps {:?} at {ink:?}",
                        glyph.chr
                    );
                }
            }
        }
    }
}

#[test]
fn interactive_text_participates_in_selection_and_transcripts() {
    let mut app = app();
    apply_flags(&mut app, Some("interactive"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let rows = app.copy_rows.lock().unwrap();
    assert!(rows.iter().any(|row| row.body.contains("Tell me more")));
    assert!(
        rows.iter()
            .all(|row| !row.body.contains("View full message"))
    );
    assert!(rows.iter().filter(|row| row.body == "Tell me more").count() == 1);
    let body =
        crate::ui::conversation::bubble_id(SAMPLES[0].id, "interactive-reply").with("body");
    let rect = ctx
        .data(|data| data.get_temp::<egui::Rect>(body))
        .expect("selectable body");
    assert!(rect.is_positive());
}

#[test]
fn interactive_card_images_join_transcripts_once() {
    for (single, body) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut app = app();
        carousel_sample(&mut app, 2);
        let message = &mut app.conversations.get_mut(SAMPLES[0].id).unwrap().messages[0];
        message.reactions = vec![crate::model::Reaction {
            sender: SAMPLES[0].id.into(),
            from_me: false,
            emoji: "👍".into(),
        }];
        let Content::Interactive {
            card: Some(card), ..
        } = &mut message.content
        else {
            panic!("interactive sample");
        };
        if !body {
            card.body.clear();
        }
        if single {
            card.image = card.carousel[0].image.clone();
            card.carousel.clear();
        }
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let rows = app.copy_rows.lock().unwrap();
        let case = format!("single card: {single}, body: {body}");
        assert_eq!(
            rows.iter()
                .filter(|row| row.marker.as_deref() == Some("[photo]"))
                .count(),
            1,
            "{case}"
        );
        // Carousel cards are parts of one message, not replies or reactions.
        assert_eq!(
            rows.iter().filter(|row| !row.reactions.is_empty()).count(),
            1,
            "{case}"
        );
    }
}

#[test]
fn interactive_links_and_replies_activate_by_click_and_keyboard() {
    let mut app = app();
    apply_flags(&mut app, Some("interactive"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let run = |app: &mut App, events| {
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
        output
            .platform_output
            .commands
            .into_iter()
            .filter_map(|command| match command {
                egui::OutputCommand::OpenUrl(url) => Some(url.url),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    app.backend.record_demo_commands();
    for (id, expected) in [
        ("interactive-card", Vec::new()),
        ("interactive-link", vec!["https://example.com/".to_owned()]),
    ] {
        let button = crate::ui::conversation::bubble_id(SAMPLES[0].id, id)
            .with(("interactive-button", 0usize));
        let rect = ctx
            .data(|data| data.get_temp::<egui::Rect>(button))
            .unwrap();
        let pos = rect.center();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        run(&mut app, vec![egui::Event::PointerMoved(pos), press(true)]);
        assert_eq!(run(&mut app, vec![press(false)]), expected);
        assert_eq!(app.conversations[SAMPLES[0].id].messages.len(), 3);
    }
    let commands = app.backend.take_demo_commands();
    assert_eq!(commands.iter().filter(|command| matches!(command, crate::backend::Command::ReplyInteractive { chat, message, button: 0, choice: None } if chat == SAMPLES[0].id && message == "interactive-card")).count(), 1);
    let reply_button = crate::ui::conversation::bubble_id(SAMPLES[0].id, "interactive-card")
        .with(("interactive-action", 0usize));
    ctx.memory_mut(|memory| memory.request_focus(reply_button));
    run(&mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
    assert!(
        app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(
                command,
                crate::backend::Command::ReplyInteractive {
                    button: 0,
                    choice: None,
                    ..
                }
            ))
    );
    let button = crate::ui::conversation::bubble_id(SAMPLES[0].id, "interactive-link")
        .with(("interactive-action", 0usize));
    ctx.memory_mut(|memory| memory.request_focus(button));
    assert_eq!(
        run(&mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]),
        vec!["https://example.com/"]
    );
}

#[test]
fn phone_number_link_opens_its_actions_from_the_keyboard() {
    let mut app = app();
    app.backend.record_demo_commands();
    let chat = SAMPLES[0].id;
    let row = app
        .conversations
        .get_mut(chat)
        .unwrap()
        .message_mut("ada-link")
        .unwrap();
    let body = "اتصل على +99 (999) 99999-9999";
    row.content = Content::text(body);
    row.from_me = false;

    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let run = |app: &mut App, events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(460.0, 780.0),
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
        output.platform_output.commands
    };
    // Register controls at the same width used by synthetic keyboard
    // input so a wrapped link has the same hit-region id in both passes.
    run(&mut app, vec![]);
    let phone_links = crate::ui::focus::stops(&ctx)
        .into_iter()
        .filter_map(|(stop, id)| {
            matches!(stop, crate::ui::focus::Stop::PhoneLink(_)).then_some(id)
        })
        .collect::<Vec<_>>();
    assert!(
        !phone_links.is_empty(),
        "the phone link is keyboard reachable"
    );
    let phone = phone_links[0];
    let phone_last = *phone_links.last().unwrap();
    // The stops on either side, not named ones: how many header buttons
    // fit this width differs by platform.
    let order = crate::ui::focus::stops(&ctx)
        .into_iter()
        .map(|(_, id)| id)
        .collect::<Vec<_>>();
    let beside = |id: egui::Id, step: usize| {
        let at = order.iter().position(|stop| *stop == id).unwrap();
        order[(at + step) % order.len()]
    };
    let previous = beside(phone, order.len() - 1);
    let next = beside(phone_last, 1);
    let open_menu = |app: &mut App, from: egui::Id, target: egui::Id, tab: egui::Modifiers| {
        ctx.memory_mut(|memory| memory.request_focus(from));
        run(app, vec![key(egui::Key::Tab, tab)]);
        assert_eq!(ctx.memory(|memory| memory.focused()), Some(target));
        run(app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        run(app, vec![]);
        assert!(egui::Popup::is_id_open(&ctx, target.with("popup")));
    };
    let click = |app: &mut App, rect: egui::Rect| {
        let pos = rect.center();
        let button = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        run(app, vec![egui::Event::PointerMoved(pos), button(true)]);
        run(app, vec![button(false)])
    };

    open_menu(&mut app, previous, phone, egui::Modifiers::NONE);
    let copy_rect = ctx
        .data(|data| data.get_temp::<egui::Rect>(phone.with("test-copy-action")))
        .unwrap();
    let copied = click(&mut app, copy_rect)
        .into_iter()
        .find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text),
            _ => None,
        })
        .unwrap();
    assert_eq!(copied, "+99 (999) 99999-9999");

    open_menu(&mut app, next, phone_last, egui::Modifiers::SHIFT);
    let message_rect = ctx
        .data(|data| data.get_temp::<egui::Rect>(phone_last.with("test-message-action")))
        .unwrap();
    click(&mut app, message_rect);
    // The menu is activated through the existing NewContact command,
    // whose worker path checks whether the number is registered.
    assert!(
        app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(
                command,
                crate::backend::Command::NewContact {
                    phone,
                    full_name: None,
                    ..
                } if phone == "99999999999999"
            ))
    );
}

#[test]
fn interactive_lists_copy_codes_and_unavailable_actions_use_the_correct_paths() {
    let mut app = app();
    apply_flags(&mut app, Some("interactive-actions"));
    app.backend.record_demo_commands();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let run = |app: &mut App, events| {
        let mut out = ctx.run_ui(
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
        out.textures_delta.clear();
        out.platform_output.commands
    };
    let bubble = crate::ui::conversation::bubble_id(SAMPLES[0].id, "interactive-card");
    // Keyboard opens the modal; choosing a row sends only its index.
    ctx.memory_mut(|memory| memory.request_focus(bubble.with(("interactive-action", 1usize))));
    run(&mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
    render(&mut app, &ctx);
    assert!(
        !app.backend
            .take_demo_commands()
            .iter()
            .any(|c| matches!(c, crate::backend::Command::ReplyInteractive { .. }))
    );
    assert!(matches!(
        app.dialog,
        Some(Dialog::InteractiveList { button: 1, .. })
    ));
    let option = bubble.with(("interactive-option", 1usize, 1usize));
    assert!(
        ctx.data(|data| data.get_temp::<egui::Rect>(option))
            .is_some()
    );
    ctx.memory_mut(|memory| memory.request_focus(option));
    run(&mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
    assert!(app.backend.take_demo_commands().iter().any(|c| matches!(
        c,
        crate::backend::Command::ReplyInteractive {
            button: 1,
            choice: Some(1),
            ..
        }
    )));
    assert!(app.dialog.is_none(), "choosing an item closes the dialog");
    render(&mut app, &ctx);
    for index in [2usize, 3] {
        let rect = ctx
            .data(|data| {
                data.get_temp::<egui::Rect>(bubble.with(("interactive-button", index)))
            })
            .unwrap();
        let press = |pressed| egui::Event::PointerButton {
            pos: rect.center(),
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        run(
            &mut app,
            vec![egui::Event::PointerMoved(rect.center()), press(true)],
        );
        let output = run(&mut app, vec![press(false)]);
        let copied: Vec<_> = output
            .iter()
            .filter_map(|c| {
                if let egui::OutputCommand::CopyText(text) = c {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            copied,
            if index == 2 {
                vec!["CEDAR20"]
            } else {
                Vec::new()
            }
        );
        assert!(!app.backend.take_demo_commands().iter().any(|c| matches!(
            c,
            crate::backend::Command::ReplyInteractive { .. }
                | crate::backend::Command::SendText { .. }
        )));
    }
}

#[test]
fn interactive_replies_disable_only_while_unavailable_or_sending() {
    for state in ["offline", "readonly", "own", "pending", "available"] {
        let mut app = app();
        apply_flags(&mut app, Some("interactive"));
        app.backend.record_demo_commands();
        match state {
            "offline" => app.link = crate::backend::LinkStatus::Connecting,
            "readonly" => {
                app.chats
                    .iter_mut()
                    .find(|chat| chat.id == SAMPLES[0].id)
                    .unwrap()
                    .read_only = true
            }
            "own" => {
                app.conversations.get_mut(SAMPLES[0].id).unwrap().messages[0].from_me = true
            }
            "pending" => {
                app.interactive_sending
                    .insert((SAMPLES[0].id.into(), "interactive-card".into()));
            }
            _ => {}
        }
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let id = crate::ui::conversation::bubble_id(SAMPLES[0].id, "interactive-card")
            .with(("interactive-button", 0usize));
        let rect = ctx.data(|data| data.get_temp::<egui::Rect>(id)).unwrap();
        let press = |pressed| egui::Event::PointerButton {
            pos: rect.center(),
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(rect.center()), press(true)],
        );
        frame_with(&mut app, &ctx, vec![press(false)]);
        let sent = app
            .backend
            .take_demo_commands()
            .iter()
            .any(|c| matches!(c, crate::backend::Command::ReplyInteractive { .. }));
        assert_eq!(sent, state == "available", "{state}");
    }
}

#[test]
fn interactive_rows_stay_inside_the_bubble_at_narrow_widths() {
    for (width, light, own) in [
        (640.0, false, false),
        (640.0, true, false),
        (1180.0, false, false),
        (640.0, false, true),
        (1180.0, true, true),
    ] {
        let mut app = app();
        apply_flags(&mut app, Some("interactive-media"));
        if own {
            let message = &mut app.conversations.get_mut(SAMPLES[0].id).unwrap().messages[0];
            message.from_me = true;
            message.sender = ME.into();
        }
        if light {
            app.settings.theme = ThemeChoice::Light;
        }
        let ctx = egui::Context::default();
        app.attach(&ctx);
        for _ in 0..4 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 1100.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    app.frame_ui(ui);
                },
            );
            output.textures_delta.clear();
        }
        let bubble = crate::ui::conversation::bubble_id(SAMPLES[0].id, "interactive-card");
        let bounds = ctx
            .data(|data| data.get_temp::<egui::Rect>(bubble.with("rect")))
            .unwrap();
        assert!(bounds.right() <= width + 1.0, "{bounds:?}");
        for index in 0..3usize {
            let row = ctx
                .data(|data| {
                    data.get_temp::<egui::Rect>(bubble.with(("interactive-button", index)))
                })
                .unwrap();
            assert!(row.left() >= bounds.left() && row.right() <= bounds.right());
            assert!(row.height() >= 44.0);
        }
    }
}

#[test]
fn poll_results_keep_zero_vote_options_visible() {
    let mut app = app();
    poll_sample(&mut app, true, true);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let id = crate::ui::conversation::bubble_id(SAMPLES[0].id, "poll-demo");
    let viewport = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("poll-results-viewport")))
        .unwrap();
    for index in 0..3usize {
        let row = ctx
            .data(|data| data.get_temp::<egui::Rect>(id.with(("poll-result-option", index))))
            .unwrap();
        assert!(
            viewport.contains_rect(row),
            "option {index}: {row:?}, viewport: {viewport:?}"
        );
    }
}

#[test]
fn receipt_privacy_demo_keeps_played_voice_visible() {
    let mut app = app();
    apply_flags(&mut app, Some("chat,receipts-off,receipts-played"));
    assert!(app.account_receipts_off);
    let conversation = &app.conversations[SAMPLES[0].id];
    assert!(conversation.messages.iter().any(|message| {
        message.from_me
            && matches!(message.content, Content::Audio { .. })
            && message.status == crate::model::Delivery::Played
    }));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
}

/// Message info grows with its content like poll results, so a short
/// list, the note about missing receipts included, shows without
/// scrolling.
#[test]
fn short_message_info_shows_in_full() {
    for page in [
        "message-info-partial",
        "message-info-unknown",
        "message-info-direct",
    ] {
        let mut app = app();
        apply_flags(&mut app, Some(page));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let Some(Dialog::MessageInfo { chat, message }) = app.dialog.clone() else {
            panic!("{page}: no message info");
        };
        let id = crate::ui::conversation::bubble_id(&chat, &message);
        let viewport = ctx
            .data(|data| data.get_temp::<egui::Rect>(id.with("message-info-viewport")))
            .unwrap();
        let content = ctx
            .data(|data| data.get_temp::<egui::Vec2>(id.with("message-info-content")))
            .unwrap();
        assert!(
            content.y <= viewport.height() + 0.5,
            "{page}: content {content:?}, viewport {viewport:?}"
        );
    }
}

#[test]
fn list_dialog_dismissal_and_connection_changes_do_not_send_replies() {
    for state in ["escape", "disconnected", "pending", "edited", "removed"] {
        let mut app = app();
        interactive_list_sample(&mut app);
        app.backend.record_demo_commands();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        app.actions
            .push(crate::model::Action::ShowDialog(Dialog::InteractiveList {
                chat: SAMPLES[0].id.into(),
                message: "interactive-card".into(),
                button: 0,
            }));
        render(&mut app, &ctx);
        let option = crate::ui::conversation::bubble_id(SAMPLES[0].id, "interactive-card")
            .with(("interactive-option", 0usize, 0usize));
        match state {
            "disconnected" => {
                app.link = LinkStatus::Disconnected {
                    reason: "Offline".into(),
                }
            }
            "pending" => {
                app.interactive_sending
                    .insert((SAMPLES[0].id.into(), "interactive-card".into()));
            }
            "edited" => {
                app.conversations.get_mut(SAMPLES[0].id).unwrap().messages[0].edited = true
            }
            "removed" => app
                .conversations
                .get_mut(SAMPLES[0].id)
                .unwrap()
                .messages
                .clear(),
            _ => {}
        }
        render(&mut app, &ctx);
        ctx.memory_mut(|memory| memory.request_focus(option));
        frame_with(
            &mut app,
            &ctx,
            vec![key(
                if state == "escape" {
                    egui::Key::Escape
                } else {
                    egui::Key::Enter
                },
                egui::Modifiers::NONE,
            )],
        );
        assert!(
            !app.backend
                .take_demo_commands()
                .iter()
                .any(|c| matches!(c, crate::backend::Command::ReplyInteractive { .. })),
            "{state}"
        );
        if state == "escape" {
            assert!(app.dialog.is_none());
        }
    }
}

#[test]
fn poll_results_open_only_with_votes_and_ballots_send_choices() {
    for voted in [false, true] {
        let mut app = app();
        poll_sample(&mut app, voted, false);
        app.backend.record_demo_commands();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let bubble = crate::ui::conversation::bubble_id(SAMPLES[0].id, "poll-demo");
        let rect = ctx
            .data(|data| data.get_temp::<egui::Rect>(bubble.with("poll-results-rect")))
            .unwrap();
        let click = |pressed| egui::Event::PointerButton {
            pos: rect.center(),
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(rect.center()), click(true)],
        );
        frame_with(&mut app, &ctx, vec![click(false)]);
        assert_eq!(
            matches!(app.dialog, Some(Dialog::PollResults { .. })),
            voted
        );
        assert!(
            !app.backend
                .take_demo_commands()
                .iter()
                .any(|c| matches!(c, crate::backend::Command::VotePoll { .. }))
        );
        if !voted {
            let rect = ctx
                .data(|data| data.get_temp::<egui::Rect>(bubble.with(("poll-option", 1usize))))
                .unwrap();
            let click = |pressed| egui::Event::PointerButton {
                pos: rect.center(),
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: egui::Modifiers::NONE,
            };
            frame_with(
                &mut app,
                &ctx,
                vec![egui::Event::PointerMoved(rect.center()), click(true)],
            );
            frame_with(&mut app, &ctx, vec![click(false)]);
            assert!(app.backend.take_demo_commands().iter().any(|c| matches!(c, crate::backend::Command::VotePoll { choices, .. } if choices == &[1])));
        }
    }
}

/// A call in the chat is a bubble as wide as its words, on either side:
/// in an own bubble the row runs right to left, and its text column once
/// took every point the row offered, stretching across the transcript.
#[test]
fn a_call_bubble_is_as_wide_as_its_words() {
    let mut app = app();
    let chat = SAMPLES[0].id;
    app.open_chat = Some(chat.to_owned());
    let call = |id: &str, from_me: bool| {
        message(
            chat,
            &format!("{}{id}", crate::model::CALL_ENTRY_PREFIX),
            from_me,
            crate::util::now(),
            Content::Call {
                video: false,
                status: crate::model::CallStatus::Declined,
                duration: 0,
                group: false,
                participants: None,
            },
        )
    };
    let conversation = app.conversations.get_mut(chat).unwrap();
    conversation.messages.push(call("width-in", false));
    conversation.messages.push(call("width-out", true));
    app.scroll_to_bottom = true;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let width = |id: &str| {
        let id = crate::ui::conversation::bubble_id(
            chat,
            &format!("{}{id}", crate::model::CALL_ENTRY_PREFIX),
        )
        .with("rect");
        ctx.data(|data| data.get_temp::<egui::Rect>(id))
            .expect("the call bubble was drawn")
            .width()
    };
    let incoming = width("width-in");
    let own = width("width-out");
    assert!(own < 240.0, "an own call bubble fits its words: {own}");
    assert!(
        (own - incoming).abs() < 24.0,
        "both sides are alike: {own} and {incoming}"
    );
}

/// A chat shorter than the view sits at its bottom, by the composer, as
/// on WhatsApp (#378), and stays there when a message arrives.
#[test]
fn a_short_chat_sits_at_the_bottom_of_the_view() {
    let mut app = app();
    short_chat_sample(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let chat = SAMPLES[0].id;
    let rect_of = |app: &App, ctx: &egui::Context, index: usize| {
        let message = &app.conversations[chat].messages[index];
        let id = crate::ui::conversation::bubble_id(chat, &message.id).with("rect");
        ctx.data(|data| data.get_temp::<egui::Rect>(id)).unwrap()
    };
    let first = rect_of(&app, &ctx, 0);
    let last = rect_of(&app, &ctx, 1);
    // The window is 780 points tall; the composer takes its foot.
    assert!(first.top() > 300.0, "the messages moved down: {first:?}");
    assert!(
        last.bottom() > 600.0,
        "the last one is by the composer: {last:?}"
    );

    let mut arrival = app.conversations[chat].messages[1].clone();
    arrival.id = "short-arrival".into();
    arrival.timestamp += 1;
    app.conversations
        .get_mut(chat)
        .unwrap()
        .messages
        .push(arrival);
    render(&mut app, &ctx);
    let newest = rect_of(&app, &ctx, 2);
    assert!(
        (newest.bottom() - last.bottom()).abs() < 2.0,
        "the newest message takes the bottom: {newest:?} {last:?}"
    );
    assert!(
        rect_of(&app, &ctx, 0).top() < first.top(),
        "older ones move up"
    );
}

#[test]
fn carousel_cards_scroll_without_widening_the_chat_and_copy_locally() {
    for (width, cards) in [(640.0, 3), (1180.0, 3), (1180.0, 2), (1180.0, 1)] {
        let mut app = app();
        carousel_sample(&mut app, cards);
        app.backend.record_demo_commands();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let run = |app: &mut App, events| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 1100.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.background_frame(&ctx);
                    app.frame_ui(ui);
                },
            );
            out.textures_delta.clear();
            out
        };
        for _ in 0..4 {
            run(&mut app, vec![]);
        }
        let bubble = crate::ui::conversation::bubble_id(SAMPLES[0].id, "interactive-card");
        let bounds = ctx
            .data(|data| data.get_temp::<egui::Rect>(bubble.with("rect")))
            .unwrap();
        assert!(bounds.right() <= width + 1.0, "{bounds:?}");
        let first = ctx
            .data(|data| data.get_temp::<egui::Rect>(bubble.with(("carousel-card", 0usize))))
            .unwrap();
        if cards > 1 {
            let second = ctx
                .data(|data| {
                    data.get_temp::<egui::Rect>(bubble.with(("carousel-card", 1usize)))
                })
                .unwrap();
            assert!(second.left() >= first.right());
        }
        if cards < 3 {
            for direction in [-1, 1] {
                assert!(
                    ctx.data(|data| data
                        .get_temp::<egui::Rect>(bubble.with(("carousel-arrow", direction))))
                        .is_none(),
                    "fitting cards need no navigation arrows"
                );
            }
            let last = ctx
                .data(|data| {
                    data.get_temp::<egui::Rect>(bubble.with(("carousel-card", cards - 1)))
                })
                .unwrap();
            let output = run(&mut app, vec![]);
            let stamp =
                crate::util::clock(app.conversations[SAMPLES[0].id].messages[0].timestamp);
            let time = output
                .shapes
                .iter()
                .find_map(|shape| {
                    let egui::Shape::Text(text) = &shape.shape else {
                        return None;
                    };
                    (text.galley.text() == stamp
                        && bounds.contains(text.pos)
                        && text.pos.y >= last.bottom())
                    .then(|| egui::Rect::from_min_size(text.pos, text.galley.size()))
                })
                .expect("timestamp below the cards");
            assert!(
                (time.right() - last.right()).abs() < 1.0,
                "timestamp {time:?} must follow the last card {last:?}"
            );
        }
        let id = crate::ui::conversation::bubble_id(SAMPLES[0].id, "interactive-card-card-0")
            .with(("interactive-action", 0usize));
        ctx.memory_mut(|memory| memory.request_focus(id));
        let output = run(&mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        assert!(
            output
                .platform_output
                .commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text == "DRAW20"))
        );
        assert!(!app.backend.take_demo_commands().iter().any(|c| matches!(
            c,
            crate::backend::Command::ReplyInteractive { .. }
                | crate::backend::Command::SendText { .. }
        )));
    }
}

#[test]
fn carousel_arrows_navigate_without_activating_cards_and_preserve_wheel_scrolling() {
    let mut app = app();
    carousel_sample(&mut app, 3);
    // Put action rows beneath the arrows to catch clicks reaching a card.
    if let Content::Interactive {
        card: Some(card), ..
    } = &mut app.conversations.get_mut(SAMPLES[0].id).unwrap().messages[0].content
    {
        for child in &mut card.carousel {
            child.image = None;
        }
    }
    app.backend.record_demo_commands();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let time = std::cell::Cell::new(0.0);
    let run = |app: &mut App, events| {
        time.set(time.get() + 1.0 / 60.0);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 780.0),
                )),
                time: Some(time.get()),
                events,
                ..Default::default()
            },
            |ui| {
                app.background_frame(&ctx);
                app.frame_ui(ui);
            },
        );
        out.textures_delta.clear();
        assert!(
            out.platform_output.commands.iter().all(|command| !matches!(
                command,
                egui::OutputCommand::OpenUrl(_) | egui::OutputCommand::CopyText(_)
            )),
            "navigation must not activate a card action"
        );
    };
    let settle = |app: &mut App| {
        for _ in 0..40 {
            run(app, vec![]);
        }
    };
    settle(&mut app);
    let bubble = crate::ui::conversation::bubble_id(SAMPLES[0].id, "interactive-card");
    let arrow = |direction| {
        ctx.data(|data| data.get_temp::<egui::Rect>(bubble.with(("carousel-arrow", direction))))
    };
    let first_card = || {
        ctx.data(|data| data.get_temp::<egui::Rect>(bubble.with(("carousel-card", 0usize))))
            .unwrap()
    };
    let start = first_card().left();
    assert!(arrow(-1).is_none());
    assert!(arrow(1).is_some());
    let viewport = ctx
        .data(|data| data.get_temp::<egui::Rect>(bubble.with("carousel-viewport")))
        .unwrap();
    let top = first_card().top();
    // A vertical mouse wheel with Shift is mapped by egui to horizontal
    // motion; it must survive the app's trackpad axis-lock handling.
    for unit in [egui::MouseWheelUnit::Line, egui::MouseWheelUnit::Point] {
        for direction in [-1.0, 1.0] {
            let delta = direction
                * if unit == egui::MouseWheelUnit::Line {
                    3.0
                } else {
                    360.0
                };
            run(
                &mut app,
                vec![
                    egui::Event::PointerMoved(viewport.center()),
                    egui::Event::MouseWheel {
                        unit,
                        delta: egui::vec2(0.0, delta),
                        modifiers: egui::Modifiers::SHIFT,
                        phase: egui::TouchPhase::Move,
                    },
                ],
            );
            settle(&mut app);
            assert!(
                (first_card().top() - top).abs() < 1.0,
                "Shift-wheel must not move the chat vertically"
            );
            if delta < 0.0 {
                assert!(
                    first_card().left() < start - 10.0,
                    "Shift-wheel advances cards"
                );
            } else {
                assert!(
                    (first_card().left() - start).abs() < 1.0,
                    "Shift-wheel goes back"
                );
            }
        }
    }
    for end in [false, true] {
        let rect = arrow(1).expect("next card");
        let click = |pressed| egui::Event::PointerButton {
            pos: rect.center(),
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        run(
            &mut app,
            vec![egui::Event::PointerMoved(rect.center()), click(true)],
        );
        run(&mut app, vec![click(false)]);
        settle(&mut app);
        assert!(first_card().left() < start - 10.0);
        assert!(arrow(-1).is_some());
        assert_eq!(arrow(1).is_none(), end);
    }
    let end = first_card().left();
    ctx.memory_mut(|memory| memory.request_focus(bubble.with(("carousel-arrow", -1))));
    run(&mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
    settle(&mut app);
    assert!(first_card().left() > end + 10.0, "keyboard goes back");
    assert!(arrow(1).is_some());
    run(
        &mut app,
        vec![
            egui::Event::PointerMoved(viewport.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(1000.0, 0.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            },
        ],
    );
    settle(&mut app);
    assert!(
        (first_card().left() - start).abs() < 1.0,
        "wheel returns to the first card"
    );
    assert!(arrow(-1).is_none());
    assert!(arrow(1).is_some());
    assert!(
        app.reply_to.is_none(),
        "arrows do not trigger a message reply"
    );
    assert!(
        !app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(
                command,
                crate::backend::Command::ReplyInteractive { .. }
                    | crate::backend::Command::SendText { .. }
            ))
    );
}

#[test]
fn issue_126_arabic_word_order_in_both_quotes_and_composer() {
    fn collect(shape: &egui::Shape, galleys: &mut Vec<std::sync::Arc<egui::Galley>>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == "مساء الخير" => {
                galleys.push(text.galley.clone());
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, galleys);
                }
            }
            _ => {}
        }
    }
    let mut app = app();
    apply_flags(&mut app, Some("arabic-reply"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    let mut galleys = Vec::new();
    for shape in shapes {
        collect(&shape.shape, &mut galleys);
    }
    assert_eq!(
        galleys.len(),
        4,
        "original, incoming quote, outgoing quote, composer preview"
    );
    let mut reversed = Vec::new();
    for (index, galley) in galleys.into_iter().enumerate() {
        let x = |letter| {
            galley
                .rows
                .iter()
                .flat_map(|row| row.glyphs.iter())
                .find(|glyph| glyph.chr == letter)
                .expect("Arabic glyph")
                .pos
                .x
        };
        if x('م') <= x('خ') {
            reversed.push((index, x('م'), x('خ')));
        }
        assert_eq!(galley.text(), "مساء الخير", "copy retains logical order");
        let mut repeated = (*galley).clone();
        crate::bidi::reorder_rtl_runs(&mut repeated);
        assert_eq!(
            repeated, *galley,
            "a second layout correction must not reverse the words again"
        );
    }
    assert!(
        reversed.is_empty(),
        "مساء must be right of الخير; reversed instances (index, م x, خ x): {reversed:?}"
    );
}

/// Issue #184: "٤٥" drew as "٥٤". Every number on the `rtl` page, in the
/// bubbles, the quote, the chat list preview, and the composer, must read
/// left to right, alone or inside right-to-left text.
#[test]
fn issue_184_numbers_read_left_to_right_everywhere() {
    fn collect(shape: &egui::Shape, galleys: &mut Vec<std::sync::Arc<egui::Galley>>) {
        match shape {
            egui::Shape::Text(text) => galleys.push(text.galley.clone()),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, galleys);
                }
            }
            _ => {}
        }
    }
    let mut app = app();
    apply_flags(&mut app, Some("rtl"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    let mut galleys = Vec::new();
    for shape in shapes {
        collect(&shape.shape, &mut galleys);
    }
    let count = |text: &str| galleys.iter().filter(|g| g.text() == text).count();
    assert!(
        count("٤٥") >= 3,
        "bubble, quote, and chat list preview of \"٤٥\""
    );
    assert_eq!(count("١٢:٣٠"), 1, "composer");
    assert_eq!(
        galleys
            .iter()
            .filter(|g| g.text().replace(crate::emoji::PLACEHOLDER, "") == RTL_NUMBERS)
            .count(),
        1,
        "bubble with numbers inside Arabic"
    );
    let mut reversed = Vec::new();
    for galley in &galleys {
        for placed in &galley.rows {
            // A row that was never reordered keeps its glyphs in shaped
            // order, so compare them in logical (cluster) order.
            let mut logical: Vec<_> = placed.row.glyphs.iter().collect();
            logical.sort_by_key(|glyph| glyph.cluster);
            for pair in logical.windows(2) {
                let [left, right] = pair else { continue };
                if left.chr.is_numeric() && right.chr.is_numeric() && left.pos.x >= right.pos.x
                {
                    reversed.push((galley.text().to_owned(), left.chr, right.chr));
                }
            }
        }
    }
    assert!(reversed.is_empty(), "reversed digits: {reversed:?}");
}

#[test]
fn the_sample_has_every_kind_of_row() {
    let app = app();
    assert!(app.chats.len() >= 5);
    assert!(app.chats.iter().any(|chat| chat.is_group()));
    assert!(app.chats.iter().any(|chat| chat.is_channel()));
    assert!(app.chats.iter().any(|chat| chat.archived));
    assert!(app.chats.iter().any(|chat| chat.pinned));
    let ada = app.conversations.get(sample_ids()[0]).expect("first chat");
    assert!(
        ada.messages
            .iter()
            .any(|m| matches!(m.content, Content::Image { .. }))
    );
    assert!(
        ada.messages
            .iter()
            .any(|m| matches!(m.content, Content::Revoked))
    );
    assert!(ada.messages.iter().any(|m| m.quoted.is_some()));
}

#[test]
fn demo_assets_stay_in_the_demo_directories() {
    let mut app = app();
    let avatar = app.avatar(sample_ids()[0]).expect("sample avatar");
    assert!(avatar.starts_with(app.dirs.avatar_cache_dir()));
    assert!(avatar.is_file());
    apply_flags(&mut app, Some("voice"));
    assert!(app.dirs.media_cache_dir().join("demo-voice.ogg").is_file());
}

#[test]
fn custom_controls_and_messages_expose_accessible_labels() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::theme::install(&ctx);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let palette = crate::theme::Palette::dark();
        crate::theme::icon_button(
            ui,
            crate::theme::Icon::Send,
            20.0,
            palette.text,
            palette.accent,
            "Send message",
        );
        crate::ui::widgets::rich_text(
            ui,
            "Fixture hello 🙂",
            crate::theme::regular(14.0),
            palette.text,
        );
        let text = crate::markup::layout(
            ui,
            "*Fixture body* 🙂",
            &[],
            &crate::markup::Style {
                size: 14.0,
                color: palette.text,
                secondary: palette.secondary,
                link: palette.accent,
                mention: palette.accent,
            },
            300.0,
        );
        let (rect, response) =
            ui.allocate_exact_size(text.galley.size(), egui::Sense::click_and_drag());
        crate::markup::paint_selectable(ui, &text, &response, rect.min, palette.text, true);
    });
    output.textures_delta.clear();
    let tree = output
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    let labels: Vec<_> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().or_else(|| node.value()))
        .collect();
    for expected in ["Send message", "Fixture hello 🙂", "Fixture body 🙂"] {
        assert!(
            labels.contains(&expected),
            "missing accessible label: {expected}"
        );
    }
}

#[test]
fn locked_folder_chats_accept_messages() {
    let mut app = app();
    apply_flags(&mut app, Some("locked-open"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    assert!(
        app.search.is_empty(),
        "unlocking must not expose the code in search"
    );
    ctx.enable_accesskit();
    assert!(app.current_chat().unwrap().can_send());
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
    let labels: Vec<_> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().or_else(|| node.value()))
        .collect();
    assert!(
        !labels.contains(&"Locked chats are read-only in WhatsappBro"),
        "{labels:?}"
    );
    assert!(!labels.contains(&"admins"));
}

#[test]
fn blocking_surfaces_show_the_confirmed_state_and_hide_locked_names() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("blocked"));
    assert!(
        accessible_labels(&mut app, &ctx)
            .iter()
            .any(|text| text == "You blocked this contact")
    );
    assert!(crate::ui::focus::control(&ctx, crate::ui::focus::Stop::Composer).is_some());
    app.recording = Some(crate::audio::Recorder::simulated(
        crate::backend::Waker::default(),
    ));
    assert!(
        accessible_labels(&mut app, &ctx)
            .iter()
            .any(|text| text == "Discard")
    );
    app.recording = None;
    app.composer = "Preserved draft".into();
    for light in [false, true] {
        app.settings.theme = if light {
            ThemeChoice::Light
        } else {
            ThemeChoice::Dark
        };
        apply_flags(&mut app, Some("blocked-contacts"));
        let chat = app
            .chats
            .iter_mut()
            .find(|chat| chat.id == SAMPLES[0].id)
            .unwrap();
        chat.locked = true;
        chat.name = "Private blocking fixture".into();
        app.contacts.remove(SAMPLES[0].id);
        let labels = accessible_labels(&mut app, &ctx).join("\n");
        assert!(
            labels.contains("Blocked contacts") && labels.contains("Locked chat"),
            "{labels}"
        );
        assert!(!labels.contains("Private blocking fixture"), "{labels}");
        assert_eq!(app.composer, "Preserved draft");
        render_sized(&mut app, &ctx, egui::vec2(420.0, 600.0));
    }
    for (ids, failed, expected) in [
        (None, true, "Could not load blocked contacts."),
        (Some(Default::default()), false, "No blocked contacts"),
    ] {
        app.blocklist.ids = ids;
        app.blocklist.failed = failed;
        assert!(
            accessible_labels(&mut app, &ctx)
                .iter()
                .any(|text| text == expected)
        );
    }
}
