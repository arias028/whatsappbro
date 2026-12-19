use super::*;


/// Message text can be selected and copied.
#[test]
fn message_text_can_be_swept_and_copied() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    // Use a currently visible message body.
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 780.0));
    let rect = ["ada-format", "ada-link", "ada-reply", "ada-tall"]
        .iter()
        .find_map(|id| {
            let key = crate::ui::conversation::bubble_id(&chat, id).with("body");
            ctx.data(|data| data.get_temp::<egui::Rect>(key))
                .filter(|rect| screen.contains_rect(*rect))
        })
        .expect("a text body on screen");
    let from = egui::pos2(rect.left() + 2.0, rect.center().y);
    let to = egui::pos2(rect.center().x, rect.center().y);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut copied = None;
    for events in [
        vec![egui::Event::PointerMoved(from), press(from, true)],
        vec![egui::Event::PointerMoved(to)],
        vec![press(to, false)],
        vec![egui::Event::Copy],
        vec![],
    ] {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        });
        output.textures_delta.clear();
        for command in output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text);
            }
        }
    }
    let copied = copied.expect("the sweep put text on the clipboard");
    assert!(!copied.trim().is_empty(), "{copied:?}");
}

/// Seeding a selection turns on full layout for the virtualized row
/// list, renumbering every positional widget id under the pressed row.
/// The press's own row must stay addressable or egui drops the
/// selection it just created.
#[test]
fn message_text_selects_with_virtualized_rows() {
    let mut app = app();
    let chat = sample_ids()[0].to_owned();
    // A history taller than the nearby-row margin puts the earliest
    // messages in placeholder rows, so the first selection flips the
    // layout mode while the drag is already under way.
    app.conversations.get_mut(&chat).unwrap().messages = (0..400)
        .map(|i| {
            message(
                &chat,
                &format!("m{i:03}"),
                i % 3 == 0,
                1_700_000_000 + i64::from(i),
                Content::text(format!("message number {i}")),
            )
        })
        .collect();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    // The end-pinned list shows the newest message: press it, sweep
    // across the text, and copy the result.
    let key = crate::ui::conversation::bubble_id(&chat, "m399").with("body");
    let body = ctx
        .data(|data| data.get_temp::<egui::Rect>(key))
        .expect("the newest message is on screen");
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 780.0));
    assert!(screen.contains_rect(body), "m399 body on screen: {body:?}");
    let from = egui::pos2(body.left() + 2.0, body.center().y);
    let to = egui::pos2(body.center().x, body.center().y);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut copied = None;
    for events in [
        vec![egui::Event::PointerMoved(from), press(from, true)],
        vec![egui::Event::PointerMoved(to)],
        vec![egui::Event::PointerMoved(to)],
        vec![press(to, false)],
        vec![egui::Event::Copy],
        vec![],
    ] {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        });
        output.textures_delta.clear();
        for command in output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text);
            }
        }
    }
    let copied = copied.expect("the sweep put text on the clipboard");
    assert!(copied.contains("number 39"), "{copied:?}");
    // The sweep stays inside one short line. A selection that silently
    // re-anchors to another row copies every row it lands across.
    assert!(!copied.contains('\n'), "{copied:?}");
}

/// A sweep across messages in a long history copies each of them (#269),
/// and a row the list stopped laying out keeps no body rect, so the
/// selection tests never aim at where it used to be.
#[test]
fn a_copy_across_messages_survives_rows_skipped_above() {
    let mut app = app();
    let chat = sample_ids()[0].to_owned();
    app.conversations.get_mut(&chat).unwrap().messages = (0..400)
        .map(|i| {
            message(
                &chat,
                &format!("m{i:03}"),
                i % 3 == 0,
                1_700_000_000 + i64::from(i),
                Content::text(format!("message number {i}")),
            )
        })
        .collect();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    // The rows near the end settle over the first frames of a long chat's
    // first showing; the sweep starts once they have.
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let body = |id: &str| {
        let key = crate::ui::conversation::bubble_id(&chat, id).with("body");
        ctx.data(|data| data.get_temp::<egui::Rect>(key))
    };
    assert!(body("m000").is_none(), "{:?}", body("m000"));
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 780.0));
    let first = body("m397").expect("m397 on screen");
    let last = body("m399").expect("m399 on screen");
    assert!(screen.contains_rect(first) && screen.contains_rect(last));
    let from = egui::pos2(first.left() + 2.0, first.center().y);
    // Reach the last line's end so the assertion identifies message 399,
    // instead of relying on a prefix shared with messages 397 and 398.
    let to = last.right_bottom() - egui::vec2(1.0, 5.0);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut copied = None;
    for events in [
        vec![egui::Event::PointerMoved(from), press(from, true)],
        vec![egui::Event::PointerMoved(to)],
        vec![egui::Event::PointerMoved(to)],
        vec![press(to, false)],
        vec![egui::Event::Copy],
        vec![],
    ] {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        });
        output.textures_delta.clear();
        for command in output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text);
            }
        }
    }
    let copied = copied.expect("the sweep put text on the clipboard");
    for number in ["number 397", "number 398", "number 399"] {
        assert!(copied.contains(number), "{number}: {copied:?}");
    }
    assert_eq!(copied.matches("] ").count(), 3, "{copied:?}");
}

#[test]
fn message_text_selection_starts_in_the_bubble_padding() {
    let mut app = app();
    let chat = sample_ids()[0].to_owned();
    app.conversations.get_mut(&chat).unwrap().messages = vec![message(
        &chat,
        "padding-target",
        false,
        1_700_000_000,
        Content::text("A forgiving selection target"),
    )];
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);

    let id = crate::ui::conversation::bubble_id(&chat, "padding-target");
    let body = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("body")))
        .expect("the message body is on screen");
    let target = ctx
        .read_response(id.with("body-text"))
        .expect("the selection target is on screen")
        .rect;
    let bubble = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
        .expect("the message bubble is on screen");
    assert!(target.contains(bubble.center()));
    let from = egui::pos2(target.right() - 2.0, target.bottom() - 2.0);
    let to = body.center();
    assert!(target.contains(from));
    assert!(
        !body.contains(from),
        "the sweep starts outside the text: {from:?}"
    );

    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 780.0));
    let mut copied = None;
    for events in [
        vec![egui::Event::PointerMoved(from), press(from, true)],
        vec![egui::Event::PointerMoved(to)],
        vec![press(to, false)],
        vec![egui::Event::Copy],
        vec![],
    ] {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        });
        output.textures_delta.clear();
        for command in output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text);
            }
        }
    }

    let copied = copied.expect("a sweep from the padding copies text");
    assert!(!copied.trim().is_empty(), "{copied:?}");
    assert!("A forgiving selection target".contains(copied.trim()));
}

/// Link navigation uses the painted text bounds, while padding remains
/// available for selection and reply without opening a browser.
#[test]
fn expanded_selection_padding_does_not_activate_message_links() {
    let mut app = app();
    let chat = SAMPLES[0].id.to_owned();
    let row = message(
        &chat,
        "link-padding",
        false,
        1_700_000_000,
        Content::text("https://example.com/"),
    );
    app.conversations.get_mut(&chat).unwrap().messages = vec![row];
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    for _ in 0..4 {
        render(&mut app, &ctx);
    }
    let id = crate::ui::conversation::bubble_id(&chat, "link-padding");
    let body = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("body")))
        .unwrap();
    let bubble = ctx
        .data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
        .unwrap();
    let padding = egui::pos2(bubble.left() + 2.0, body.center().y);
    assert!(!body.contains(padding));
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut opened = Vec::new();
    for pos in [padding, body.center()] {
        for events in [
            vec![egui::Event::PointerMoved(pos), press(pos, true)],
            vec![press(pos, false)],
        ] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                app.background_frame(ui.ctx());
                app.frame_ui(ui);
            });
            output.textures_delta.clear();
            for command in output.platform_output.commands {
                if let egui::OutputCommand::OpenUrl(url) = command {
                    opened.push(url.url);
                }
            }
        }
        if pos == padding {
            assert!(opened.is_empty(), "padding cannot open the link");
        }
    }
    assert_eq!(
        opened,
        ["https://example.com/"],
        "the painted link still opens"
    );
}

#[test]
fn expanded_text_selection_preserves_quote_and_preview_clicks() {
    for kind in ["quote", "preview"] {
        let mut app = app();
        let chat = sample_ids()[0].to_owned();
        let mut row = message(
            &chat,
            "cards",
            false,
            1_700_000_001,
            Content::Text {
                text: "Text below a card".into(),
                preview: (kind == "preview").then(|| LinkPreview {
                    url: "https://example.com/selection-fixture".into(),
                    title: Some("Fixture preview".into()),
                    description: None,
                }),
            },
        );
        if kind == "quote" {
            row.quoted = Some(Quoted {
                labelled: None,
                chat: None,
                id: "original".into(),
                sender: chat.clone(),
                sender_name: Some("Fixture".into()),
                summary: "Original text".into(),
                mentions: Vec::new(),
            });
        }
        app.conversations.get_mut(&chat).unwrap().messages = vec![
            message(
                &chat,
                "original",
                false,
                1_700_000_000,
                Content::text("Original text"),
            ),
            row,
        ];
        let ctx = egui::Context::default();
        app.attach(&ctx);
        for _ in 0..3 {
            render(&mut app, &ctx);
        }
        let id = crate::ui::conversation::bubble_id(&chat, "cards");
        let card = ctx
            .data(|data| data.get_temp::<egui::Rect>(id.with(kind)))
            .unwrap();
        let target = ctx.read_response(id.with("body-text")).unwrap().rect;
        assert!(
            !target.contains(card.center()),
            "{kind}: {target:?} overlaps {card:?}"
        );
        let pos = card.center();
        let mut opened = Vec::new();
        for pressed in [true, false] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1180.0, 780.0),
                    )),
                    events: vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                |ui| {
                    let ctx = ui.ctx().clone();
                    app.background_frame(&ctx);
                    app.frame_ui(ui);
                },
            );
            output.textures_delta.clear();
            opened.extend(
                output.platform_output.commands.into_iter().filter_map(
                    |command| match command {
                        egui::OutputCommand::OpenUrl(url) => Some(url.url),
                        _ => None,
                    },
                ),
            );
        }
        if kind == "quote" {
            assert_eq!(app.scroll_anchor.as_deref(), Some("original"));
        } else {
            assert_eq!(opened, ["https://example.com/selection-fixture"]);
        }
    }
}

#[test]
fn a_drag_selects_short_messages_on_opposite_sides_of_the_chat() {
    let mut app = app();
    let chat = sample_ids()[0].to_owned();
    app.conversations.get_mut(&chat).unwrap().messages = vec![
        message(&chat, "left", false, 100, Content::text("Left first")),
        message(&chat, "right", true, 200, Content::text("Right second")),
        message(&chat, "last", false, 300, Content::text("Left last")),
    ];
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let body = |id| {
        ctx.data(|data| {
            data.get_temp::<egui::Rect>(
                crate::ui::conversation::bubble_id(&chat, id).with("body"),
            )
        })
        .unwrap()
    };
    let left = body("left");
    let right = body("right");
    assert!(
        left.right() < right.left(),
        "the bubbles must not overlap horizontally"
    );
    let from = egui::pos2(left.left() + 1.0, left.center().y);
    let below = egui::pos2(750.0, 1100.0);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut copied = String::new();
    for events in [
        vec![egui::Event::PointerMoved(from), press(from, true)],
        vec![egui::Event::PointerMoved(below), egui::Event::PointerGone],
        vec![egui::Event::PointerMoved(below)],
        vec![press(below, false)],
        vec![egui::Event::Copy],
        vec![],
    ] {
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
                app.background_frame(&ui.ctx().clone());
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
        for command in output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = text;
            }
        }
    }
    assert_eq!(copied.matches("] ").count(), 3, "{copied:?}");
    for text in ["Left first", "Right second", "Left last"] {
        assert!(copied.contains(text), "{copied:?}");
    }
}

#[test]
fn a_double_click_on_the_bubble_padding_replies() {
    let reply =
        reply_after_double_click("text", |rect, _| rect.left_center() + egui::vec2(4.0, 0.0));
    assert_eq!(reply.as_deref(), Some("text"));
}

#[test]
fn a_double_click_beside_the_bubble_replies() {
    let reply = reply_after_double_click("text", |rect, _| {
        rect.right_center() + egui::vec2(120.0, 0.0)
    });
    assert_eq!(reply.as_deref(), Some("text"));
}

#[test]
fn a_double_click_on_the_text_selects_the_word_without_replying() {
    let reply = reply_after_double_click("text", |_, body| {
        let body = body.expect("a text body");
        body.left_center() + egui::vec2(12.0, 0.0)
    });
    assert_eq!(reply, None);
}

#[test]
fn a_double_click_on_a_deleted_message_does_not_reply() {
    let reply = reply_after_double_click("gone", |rect, _| {
        rect.right_center() + egui::vec2(120.0, 0.0)
    });
    assert_eq!(reply, None);
}

/// Selection continues and scrolls after the pointer leaves the window.
#[test]
fn a_drag_out_of_the_window_keeps_selecting() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    // Scroll away from the end before extending the selection.
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 780.0));
    let ids: Vec<String> = app.conversations[&chat]
        .messages
        .iter()
        .map(|message| message.id.clone())
        .collect();
    let body_of = |ctx: &egui::Context, id: &str| {
        let key = crate::ui::conversation::bubble_id(&chat, id).with("body");
        ctx.data(|data| data.get_temp::<egui::Rect>(key))
            .filter(|rect| screen.contains_rect(*rect))
    };
    let sweepable = |content: &crate::model::Content| -> Option<String> {
        match content {
            crate::model::Content::Text { text, .. } => Some(crate::markup::plain(text, &[])),
            crate::model::Content::Image {
                caption: Some(caption),
                ..
            } => Some(crate::markup::plain(caption, &[])),
            _ => None,
        }
    };
    let (start, start_text) = ids
        .iter()
        .find_map(|id| {
            let rect = body_of(&ctx, id)?;
            let text = sweepable(&app.conversations[&chat].message(id)?.content)?;
            Some((rect, text))
        })
        .expect("a swept text body on screen");
    let from = egui::pos2(start.left() + 4.0, start.center().y);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    // Simulate leaving the window with a PointerGone event.
    let centre = app
        .selection_view
        .lock()
        .expect("the view rect")
        .expect("the conversation was drawn")
        .center()
        .x;
    let below = egui::pos2(centre, 1100.0);
    let mut frames: Vec<Vec<egui::Event>> = vec![
        vec![egui::Event::PointerMoved(from), press(from, true)],
        vec![egui::Event::PointerMoved(below), egui::Event::PointerGone],
    ];
    frames.extend((0..14).map(|_| vec![egui::Event::PointerMoved(below)]));
    frames.push(vec![press(below, false)]);
    frames.push(vec![egui::Event::Copy]);
    frames.push(vec![]);
    let mut copied = None;
    for events in frames {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        });
        output.textures_delta.clear();
        for command in output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text);
            }
        }
    }
    let copied = copied.expect("the drag still put text on the clipboard");
    assert!(
        copied.matches("] ").count() >= 2,
        "the selection should span messages: {copied:?}"
    );
    // The copied text must include the off-screen selection start.
    let opening: String = start_text.chars().take(12).collect();
    assert!(
        copied.contains(opening.trim_end()),
        "the scrolled-away start should be copied: {copied:?}"
    );
}

/// Dragging near the top scrolls up from a bottom-pinned list.
#[test]
fn a_held_drag_at_the_top_edge_scrolls_the_list_up() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    let ids: Vec<String> = app.conversations[&chat]
        .messages
        .iter()
        .map(|message| message.id.clone())
        .collect();
    let rect_of = |ctx: &egui::Context, id: &str| {
        let key = crate::ui::conversation::bubble_id(&chat, id).with("rect");
        ctx.data(|data| data.get_temp::<egui::Rect>(key))
    };
    let before: Vec<(String, f32)> = ids
        .iter()
        .filter_map(|id| rect_of(&ctx, id).map(|rect| (id.clone(), rect.top())))
        .collect();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 780.0));
    // Use the frame's stored message-view rect because platform insets vary.
    let view = app
        .selection_view
        .lock()
        .expect("the view rect")
        .expect("the conversation was drawn");
    // Press lower down, then drag into the top edge, as when selecting.
    let start = egui::pos2(view.center().x, view.top() + 80.0);
    let hold = egui::pos2(view.center().x, view.top() + 10.0);
    let press = egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    let mut frames: Vec<Vec<egui::Event>> = vec![vec![egui::Event::PointerMoved(start), press]];
    frames.extend((0..12).map(|_| vec![egui::Event::PointerMoved(hold)]));
    for events in frames {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        });
        output.textures_delta.clear();
    }
    let moved = before
        .iter()
        .filter_map(|(id, top)| rect_of(&ctx, id).map(|rect| rect.top() - top))
        .fold(f32::MIN, f32::max);
    assert!(
        moved > 20.0,
        "the list should have scrolled up; best {moved}"
    );
    assert!(!app.scroll_to_bottom, "heading up releases the pin");
}

/// A click held still near the top edge does not scroll.
#[test]
fn a_click_held_at_the_top_edge_does_not_scroll() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    let ids: Vec<String> = app.conversations[&chat]
        .messages
        .iter()
        .map(|message| message.id.clone())
        .collect();
    let rect_of = |ctx: &egui::Context, id: &str| {
        let key = crate::ui::conversation::bubble_id(&chat, id).with("rect");
        ctx.data(|data| data.get_temp::<egui::Rect>(key))
    };
    let before: Vec<(String, f32)> = ids
        .iter()
        .filter_map(|id| rect_of(&ctx, id).map(|rect| (id.clone(), rect.top())))
        .collect();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 780.0));
    // Use the frame's stored message-view rect because platform insets vary.
    let view = app
        .selection_view
        .lock()
        .expect("the view rect")
        .expect("the conversation was drawn");
    let start = egui::pos2(view.center().x, view.top() + 10.0);
    let hold = egui::pos2(view.center().x, view.top() + 10.0);
    let press = egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    let mut frames: Vec<Vec<egui::Event>> = vec![vec![egui::Event::PointerMoved(start), press]];
    frames.extend((0..12).map(|_| vec![egui::Event::PointerMoved(hold)]));
    for events in frames {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        });
        output.textures_delta.clear();
    }
    let moved = before
        .iter()
        .filter_map(|(id, top)| rect_of(&ctx, id).map(|rect| rect.top() - top))
        .fold(f32::MIN, f32::max);
    assert!(
        moved.abs() < 1.0,
        "a still click should not scroll; moved {moved}"
    );
}

/// Selection scrolls only near a view edge.
#[test]
fn a_drag_at_the_edge_scrolls_and_in_the_middle_does_not() {
    use crate::ui::conversation::edge_scroll;
    assert_eq!(edge_scroll(300.0, 100.0, 700.0), 0.0);
    assert!(edge_scroll(110.0, 100.0, 700.0) < 0.0, "near the top: up");
    assert!(
        edge_scroll(690.0, 100.0, 700.0) > 0.0,
        "near the bottom: down"
    );
    assert!(
        edge_scroll(105.0, 100.0, 700.0) < edge_scroll(130.0, 100.0, 700.0),
        "closer pulls harder"
    );
    assert_eq!(
        edge_scroll(-500.0, 100.0, 700.0),
        edge_scroll(20.0, 100.0, 700.0),
        "the pull tops out past the edge"
    );
}

/// Multi-message copies include WhatsApp-style timestamps and senders.
#[test]
fn a_copy_across_messages_names_each_writer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    // Let asynchronous sample-image decoding finish before dragging.
    std::thread::sleep(std::time::Duration::from_millis(300));
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 780.0));
    let ids: Vec<String> = app.conversations[&chat]
        .messages
        .iter()
        .map(|message| message.id.clone())
        .collect();
    let mut bodies: Vec<egui::Rect> = ids
        .iter()
        .filter_map(|id| {
            let key = crate::ui::conversation::bubble_id(&chat, id).with("body");
            ctx.data(|data| data.get_temp::<egui::Rect>(key))
                .filter(|rect| screen.contains_rect(*rect))
        })
        .collect();
    bodies.sort_by(|a, b| a.top().total_cmp(&b.top()));
    assert!(bodies.len() >= 2, "two text bodies on screen");
    let from = egui::pos2(bodies[0].left() + 2.0, bodies[0].center().y);
    let to = bodies[1].center();
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut copied = None;
    for events in [
        vec![egui::Event::PointerMoved(from), press(from, true)],
        vec![egui::Event::PointerMoved(to)],
        vec![press(to, false)],
        vec![egui::Event::Copy],
        vec![],
    ] {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        });
        output.textures_delta.clear();
        for command in output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text);
            }
        }
    }
    let copied = copied.expect("the sweep put text on the clipboard");
    assert!(copied.starts_with('['), "{copied:?}");
    assert!(copied.matches("] ").count() >= 2, "{copied:?}");
    assert!(copied.lines().count() >= 2, "{copied:?}");
}

/// A failed message must say so in words, to screen readers as well as on
/// screen, not only with a red icon.
#[test]
fn a_failed_message_is_labelled_for_screen_readers() {
    let mut app = app();
    apply_flags(&mut app, Some("failed"));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    render(&mut app, &ctx);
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
    let tree = output
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    let hints = tree
        .nodes
        .iter()
        .filter(|(_, node)| {
            node.label()
                .or_else(|| node.value())
                .is_some_and(|label| label.starts_with("This message could not be sent"))
        })
        .count();
    assert_eq!(hints, 1, "exactly the failed message carries the hint");
}

/// Every control the line under the header draws is reachable without a
/// pointer: the row opens its message and the pin beside it steps to the
/// next pin, and both are labelled buttons.
#[test]
fn the_pinned_line_is_one_button_that_names_its_place() {
    let mut app = app();
    apply_flags(&mut app, Some("pinned"));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    render(&mut app, &ctx);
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
    let tree = output
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    let labels: Vec<&str> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label())
        .collect();
    let lines: Vec<&&str> = labels
        .iter()
        .filter(|label| label.starts_with("Pinned message "))
        .collect();
    assert_eq!(lines.len(), 1, "one line for all the pins: {labels:?}");
    assert!(
        lines[0].starts_with("Pinned message 1 of 3: "),
        "it names the newest pin and the count: {lines:?}"
    );
}

/// Voice controls keep their width and order in right-aligned bubbles.
#[test]
fn an_own_voice_message_keeps_its_bubble_narrow() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    let id = crate::ui::conversation::bubble_id(&chat, "you-voice").with("rect");
    let rect = ctx
        .data(|data| data.get_temp::<egui::Rect>(id))
        .expect("the bubble was drawn");
    assert!(
        (240.0..=345.0).contains(&rect.width()),
        "{} wide",
        rect.width()
    );
}

/// A button that cannot act yet must say so, on screen and to screen
/// readers, instead of looking like any other button and ignoring clicks.
#[test]
fn number_dialogs_disable_their_actions_until_the_number_is_complete() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();

    let mut app = app();
    apply_flags(&mut app, Some("phone"));
    app.attach(&ctx);
    render(&mut app, &ctx);
    assert!(button_disabled(&mut app, &ctx, "Get a code"));
    app.pair_phone = "15551234567".into();
    render(&mut app, &ctx);
    assert!(!button_disabled(&mut app, &ctx, "Get a code"));

    let mut app = self::app();
    apply_flags(&mut app, Some("new-contact"));
    app.attach(&ctx);
    render(&mut app, &ctx);
    assert!(button_disabled(&mut app, &ctx, "Message"));
    assert!(button_disabled(&mut app, &ctx, "Save contact"));
    assert!(!button_disabled(&mut app, &ctx, "Cancel"));
    app.new_contact_phone = "15551234567".into();
    render(&mut app, &ctx);
    assert!(!button_disabled(&mut app, &ctx, "Message"));
    assert!(!button_disabled(&mut app, &ctx, "Save contact"));
}

/// The chat list's menu offers Mute as one submenu, with WhatsApp's
/// choices of how long; a muted chat offers Unmute alone.
#[test]
fn the_chat_menu_mutes_through_a_submenu() {
    fn texts(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => out.push((
                text.galley.text().to_owned(),
                text.galley.rect.translate(text.pos.to_vec2()),
            )),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
            _ => {}
        }
    }
    let drawn = |shapes: &[egui::epaint::ClippedShape]| {
        let mut out = Vec::new();
        for clipped in shapes {
            texts(&clipped.shape, &mut out);
        }
        out
    };
    let find = |shapes: &[egui::epaint::ClippedShape], label: &str| {
        drawn(shapes)
            .into_iter()
            .find(|(text, _)| text == label)
            .map(|(_, rect)| rect)
    };
    let click = |pos| {
        [true, false].map(|pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        })
    };
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    app.open_chat_menu = Some(chat.clone());
    let mut shapes = Vec::new();
    for _ in 0..3 {
        shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    }
    for old in [
        "Mute for 8 hours",
        "Mute for a week",
        "Mute indefinitely",
        "Unmute",
    ] {
        assert!(find(&shapes, old).is_none(), "{old} is not a menu row");
    }
    let mute = find(&shapes, "Mute").expect("the menu has a Mute row");
    for _ in 0..4 {
        shapes = frame_sized(
            &mut app,
            &ctx,
            780.0,
            vec![egui::Event::PointerMoved(mute.center())],
        );
    }
    for choice in ["8 hours", "1 week"] {
        assert!(
            find(&shapes, choice).is_some(),
            "the submenu offers {choice}"
        );
    }
    let always = find(&shapes, "Always").expect("the submenu offers Always");
    app.actions.clear();
    let [press, release] = click(always.center());
    frame_sized(
        &mut app,
        &ctx,
        780.0,
        vec![egui::Event::PointerMoved(always.center()), press],
    );
    frame_sized(&mut app, &ctx, 780.0, vec![release]);
    let now = crate::util::now();
    assert!(
        app.chat(&chat).expect("chat").muted(now),
        "Always mutes the chat"
    );

    // Muted, the menu offers Unmute alone.
    app.open_chat_menu = Some(chat.clone());
    for _ in 0..3 {
        shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    }
    assert!(
        find(&shapes, "Unmute").is_some(),
        "a muted chat offers Unmute"
    );
    assert!(find(&shapes, "Mute").is_none(), "and no Mute submenu");
}

#[test]
fn muting_a_chat_takes_effect_at_once() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    let now = crate::util::now();
    assert!(!app.chat(&chat).expect("chat").muted(now));
    app.actions
        .push(crate::model::Action::SetMuted(chat.clone(), Some(0)));
    render(&mut app, &ctx);
    assert!(app.chat(&chat).expect("chat").muted(now));
    app.actions
        .push(crate::model::Action::SetMuted(chat.clone(), None));
    render(&mut app, &ctx);
    assert!(!app.chat(&chat).expect("chat").muted(now));
}

#[test]
fn editing_puts_the_text_back_and_escape_stops() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    let own = app
        .conversations
        .get(&chat)
        .and_then(|conversation| {
            conversation.messages.iter().rev().find(|message| {
                message.from_me && matches!(message.content, Content::Text { .. })
            })
        })
        .map(|message| message.id.clone())
        .expect("an own text message");
    app.actions.push(crate::model::Action::Edit(own.clone()));
    render(&mut app, &ctx);
    assert_eq!(app.editing.as_deref(), Some(own.as_str()));
    assert!(!app.composer.is_empty());
    let composer_id = egui::Id::new("composer-text");
    let cursor = egui::TextEdit::load_state(&ctx, composer_id)
        .and_then(|state| state.cursor.char_range())
        .map(|range| range.primary.index.0);
    assert_eq!(cursor, Some(app.composer.chars().count()));
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    assert!(app.editing.is_none());
    assert!(app.composer.is_empty());
    let cursor = egui::TextEdit::load_state(&ctx, composer_id)
        .and_then(|state| state.cursor.char_range())
        .map(|range| range.primary.index.0);
    assert_eq!(cursor, Some(0));
}

#[test]
fn arrow_up_in_an_empty_composer_edits_the_previous_own_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = sample_ids()[0].to_owned();
    let expected = app
        .conversations
        .get(&chat)
        .and_then(|conversation| {
            conversation.messages.iter().rev().find_map(|message| {
                match (&message.from_me, &message.content) {
                    (true, Content::Text { text, .. }) => {
                        Some((message.id.clone(), text.clone()))
                    }
                    _ => None,
                }
            })
        })
        .expect("an own text message");
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::ArrowUp, egui::Modifiers::NONE)],
    );
    assert_eq!(app.editing.as_deref(), Some(expected.0.as_str()));
    assert_eq!(app.composer, expected.1);
    let composer_id = egui::Id::new("composer-text");
    let cursor = egui::TextEdit::load_state(&ctx, composer_id)
        .and_then(|state| state.cursor.char_range())
        .map(|range| range.primary.index.0);
    assert_eq!(cursor, Some(app.composer.chars().count()));
}

#[test]
fn arrow_up_leaves_a_non_empty_composer_alone() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    frame_with(&mut app, &ctx, vec![egui::Event::Text("draft".into())]);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::ArrowUp, egui::Modifiers::NONE)],
    );
    assert!(app.editing.is_none());
    assert_eq!(app.composer, "draft");
}

#[test]
fn brackets_are_text_in_the_composer_and_switch_chats_with_ctrl_shift() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let open = app.open_chat.clone().expect("the demo opens a chat");
    // Plain and shifted brackets are text for the focused composer.
    frame_with(
        &mut app,
        &ctx,
        vec![
            key(egui::Key::CloseBracket, egui::Modifiers::NONE),
            egui::Event::Text("]".into()),
            key(egui::Key::CloseCurlyBracket, egui::Modifiers::SHIFT),
            egui::Event::Text("}".into()),
        ],
    );
    assert_eq!(app.composer, "]}");
    assert_eq!(app.open_chat.as_deref(), Some(open.as_str()));
    // With Ctrl+Shift the same key steps to the next chat and the input
    // keeps the focus, as Alt+Down does.
    let next = {
        let visible = app.visible_chats();
        let at = visible
            .iter()
            .position(|chat| chat.id == open)
            .expect("the open chat is listed");
        visible[(at + 1) % visible.len()].id.clone()
    };
    frame_with(
        &mut app,
        &ctx,
        vec![key(
            egui::Key::CloseCurlyBracket,
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        )],
    );
    assert_eq!(app.open_chat.as_deref(), Some(next.as_str()));
    render(&mut app, &ctx);
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
}
