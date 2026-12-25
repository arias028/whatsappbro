use super::*;

/// Private quotes open existing source groups and ignore locally deleted sources.
#[test]
pub(super) fn a_private_quote_returns_to_its_source_group() {
    for source_present in [true, false] {
        let ctx = egui::Context::default();
        let mut app = app();
        let group = SAMPLES[1].id;
        let original = app
            .conversations
            .get(group)
            .unwrap()
            .message("group-photo")
            .unwrap()
            .clone();
        let chat = original.sender.clone();
        let mut reply = message(
            &chat,
            "private-reply",
            true,
            original.timestamp + 1,
            Content::text("See you there"),
        );
        reply.quoted = Some(Quoted {
            labelled: Some(original.content.labelled()),
            chat: Some(group.into()),
            id: original.id,
            sender: original.sender,
            sender_name: original.sender_name,
            summary: original.content.summary(),
            mentions: original.mentions,
        });
        app.chats.push(Chat::new(chat.clone(), "Tom".into()));
        app.conversations.insert(
            chat.clone(),
            crate::app::Conversation {
                messages: vec![reply],
                requested: true,
                complete: true,
                ..Default::default()
            },
        );
        app.open_chat = Some(chat.clone());
        if !source_present {
            app.chats.retain(|known| known.id != group);
            app.conversations.remove(group);
        }
        app.attach(&ctx);
        render(&mut app, &ctx);
        let rect = ctx
            .data(|data| {
                data.get_temp::<egui::Rect>(
                    crate::ui::conversation::bubble_id(&chat, "private-reply").with("quote"),
                )
            })
            .expect("the private quote is drawn");
        let pos = rect.center();
        for pressed in [true, false] {
            accessible_nodes(
                &mut app,
                &ctx,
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
        assert_eq!(
            app.open_chat.as_deref(),
            Some(if source_present { group } else { &chat })
        );
        if source_present {
            assert_eq!(app.scroll_anchor.as_deref(), Some("group-photo"));
        }
    }
}

/// Long translated unavailable-quote labels leave Cancel visible and clickable.
#[test]
pub(super) fn an_unavailable_private_quote_keeps_cancel_inside_a_narrow_composer() {
    for locale in [crate::i18n::Locale::English, crate::i18n::Locale::German] {
        for width in [260.0, 360.0] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut app = app();
            apply_flags(&mut app, Some("private-reply-locked-source"));
            app.locale = locale;
            app.sidebar_visible = false;
            app.attach(&ctx);
            let mut cancel = None;
            let mut frame = |events| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 780.0),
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
                if let Some(tree) = output.platform_output.accesskit_update {
                    for (_, node) in tree.nodes {
                        if node.label() == Some("Cancel reply (Esc)")
                            && let Some(bounds) = node.bounds()
                        {
                            let scale = ctx.pixels_per_point() as f64;
                            cancel = Some(egui::Rect::from_min_max(
                                egui::pos2(
                                    (bounds.x0 / scale) as f32,
                                    (bounds.y0 / scale) as f32,
                                ),
                                egui::pos2(
                                    (bounds.x1 / scale) as f32,
                                    (bounds.y1 / scale) as f32,
                                ),
                            ));
                        }
                    }
                }
                cancel
            };
            frame(vec![]);
            let cancel = frame(vec![]).expect("the unavailable quote exposes Cancel");
            let strip = ctx
                .data(|data| {
                    data.get_temp::<egui::Rect>(crate::ui::conversation::reply_strip_id())
                })
                .unwrap();
            assert!(
                strip.contains_rect(cancel),
                "{locale:?}: {strip:?} {cancel:?}"
            );
            assert!(cancel.left() >= 0.0 && cancel.right() <= width);
            for pressed in [true, false] {
                frame(vec![
                    egui::Event::PointerMoved(cancel.center()),
                    egui::Event::PointerButton {
                        pos: cancel.center(),
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            assert!(app.reply_to.is_none());
        }
    }
}

#[test]
pub(super) fn numbered_shortcuts_clear_the_arrow_selection_in_search_results() {
    let mut app = app();
    let mut first = Chat::new("search-fixture-1@g.us".into(), "Search fixture one".into());
    first.last_activity = 2_000_000_000;
    let mut second = Chat::new("search-fixture-2@g.us".into(), "Search fixture two".into());
    second.last_activity = first.last_activity - 1;
    app.chats.extend([first, second]);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::K, egui::Modifiers::COMMAND)],
    );
    render(&mut app, &ctx);
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::Text("Search fixture".into())],
    );
    let matches: Vec<_> = app
        .visible_chats()
        .into_iter()
        .map(|chat| chat.id.clone())
        .collect();
    assert_eq!(matches.len(), 2);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
    );
    assert_eq!(app.search_selected.as_ref(), matches.first());
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Num2, egui::Modifiers::COMMAND)],
    );
    render(&mut app, &ctx);
    assert_eq!(app.open_chat.as_ref(), matches.get(1));
    assert!(app.search_selected.is_none());
    assert_eq!(app.search, "Search fixture");
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
}

#[test]
pub(super) fn numbered_shortcuts_switch_chats_keep_drafts_and_focus_the_composer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let original = app.open_chat.clone().unwrap();
    assert_eq!(app.visible_chats()[0].id, original);
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::Text("unsent draft".into())],
    );
    let target = app.visible_chats()[1].id.clone();
    assert_ne!(target, original);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Num2, egui::Modifiers::COMMAND)],
    );
    assert_eq!(app.open_chat.as_ref(), Some(&target));
    render(&mut app, &ctx);
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Num1, egui::Modifiers::COMMAND)],
    );
    assert_eq!(app.open_chat.as_ref(), Some(&original));
    assert_eq!(app.composer, "unsent draft");
}

#[test]
pub(super) fn a_quote_names_the_people_its_text_mentions() {
    let mut app = app();
    apply_flags(&mut app, Some("quotes"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut shapes = Vec::new();
    for _ in 0..3 {
        shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    }
    let quote = app.conversations[SAMPLES[1].id]
        .messages
        .iter()
        .find(|row| row.id == "quote-own")
        .and_then(|row| row.quoted.clone())
        .expect("a quote");
    let mention = quote.mentions.first().expect("the quote mentions Jonas");
    assert!(quote.summary.contains(&format!("@{}", mention.user)));
    let named = format!("@{} will do", app.mention_name(&mention.id));
    fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
            _ => {}
        }
    }
    let mut drawn = Vec::new();
    for clipped in &shapes {
        texts(&clipped.shape, &mut drawn);
    }
    let quotes: Vec<_> = drawn
        .iter()
        .filter(|text| text.contains("will do"))
        .collect();
    assert!(
        quotes.iter().any(|text| text.starts_with(&named)),
        "{named:?} not among {quotes:?}"
    );
    assert!(
        quotes
            .iter()
            .all(|text| !text.contains(&format!("@{}", mention.user))),
        "a raw number is drawn: {quotes:?}"
    );
}

#[test]
pub(super) fn a_quote_bar_takes_the_quoted_senders_colour() {
    let mut app = app();
    apply_flags(&mut app, Some("quotes"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut shapes = Vec::new();
    for _ in 0..3 {
        shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    }
    let group = SAMPLES[1].id;
    let quoted = |id: &str| {
        app.conversations[group]
            .messages
            .iter()
            .find(|row| row.id == id)
            .and_then(|row| row.quoted.clone())
            .expect("a quote")
            .sender
    };
    let palette = app.palette;
    let bar = |sender: &str, bubble: egui::Color32| {
        crate::theme::readable_on(
            bubble,
            palette.sender(crate::util::hue(sender)),
            palette.text,
            3.0,
        )
    };
    let expected = [
        bar(&quoted("group-reply"), palette.bubble_in),
        bar(&quoted("quote-own"), palette.bubble_out),
    ];
    fn bars(shape: &egui::Shape, out: &mut Vec<egui::Color32>) {
        match shape {
            egui::Shape::Rect(rect) if (rect.rect.width() - 4.0).abs() < 0.01 => {
                out.push(rect.fill)
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| bars(shape, out)),
            _ => {}
        }
    }
    let mut drawn = Vec::new();
    for clipped in &shapes {
        bars(&clipped.shape, &mut drawn);
    }
    for colour in expected {
        assert!(drawn.contains(&colour), "{colour:?} not among {drawn:?}");
    }
}

#[test]
pub(super) fn a_message_reached_from_a_quote_flashes_across_the_view_then_fades() {
    fn rects(shape: &egui::Shape, out: &mut Vec<(egui::Rect, egui::Color32)>) {
        match shape {
            egui::Shape::Rect(rect) => out.push((rect.rect, rect.fill)),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| rects(shape, out)),
            _ => {}
        }
    }
    fn frame_at(
        app: &mut App,
        ctx: &egui::Context,
        time: f64,
    ) -> Vec<(egui::Rect, egui::Color32)> {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                time: Some(time),
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
        let mut out = Vec::new();
        for clipped in &output.shapes {
            rects(&clipped.shape, &mut out);
        }
        out
    }
    let mut app = app();
    apply_flags(&mut app, Some("quote-jump"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    for _ in 0..3 {
        frame_at(&mut app, &ctx, 10.0);
    }
    let since = app
        .jump_highlight
        .as_ref()
        .and_then(|jump| jump.since)
        .expect("the quoted message came into view");
    let band = app.palette.accent.gamma_multiply(0.22);
    let shown = frame_at(&mut app, &ctx, since + 0.5);
    let widest = shown
        .iter()
        .filter(|(_, fill)| *fill == band)
        .map(|(rect, _)| rect.width())
        .fold(0.0, f32::max);
    assert!(
        widest > 600.0,
        "the band spans the message view, not the bubble: {widest}"
    );
    frame_at(
        &mut app,
        &ctx,
        since + crate::app::JumpHighlight::DURATION + 0.1,
    );
    assert!(app.jump_highlight.is_none(), "the flash ends");
    let after = frame_at(
        &mut app,
        &ctx,
        since + crate::app::JumpHighlight::DURATION + 0.2,
    );
    assert!(!after.iter().any(|(_, fill)| *fill == band));
}

/// Runs one frame of the given height with these input events.
pub(super) fn frame_sized(
    app: &mut App,
    ctx: &egui::Context,
    height: f32,
    events: Vec<egui::Event>,
) -> Vec<egui::epaint::ClippedShape> {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, height),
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
    output.shapes
}

pub(super) fn tab() -> Vec<egui::Event> {
    vec![egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]
}

pub(super) fn ring(ctx: &egui::Context) -> Option<egui::Rect> {
    ctx.data(|data| data.get_temp::<egui::Rect>(crate::ui::focus_ring_id()))
}

/// Tab outlines the focused control; a click hides the outline again.
#[test]
pub(super) fn keyboard_focus_is_outlined_until_the_pointer_is_used() {
    let mut app = app();
    apply_flags(&mut app, Some("settings"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    assert_eq!(ring(&ctx), None, "no outline before any key");
    for _ in 0..3 {
        frame_sized(&mut app, &ctx, 780.0, tab());
        frame_sized(&mut app, &ctx, 780.0, Vec::new());
    }
    let focused = ctx
        .memory(|memory| memory.focused())
        .and_then(|id| ctx.read_response(id))
        .expect("Tab focuses a control");
    let outline = ring(&ctx).expect("the focused control is outlined");
    assert!(outline.contains_rect(focused.interact_rect));

    let pos = egui::pos2(900.0, 40.0);
    frame_sized(
        &mut app,
        &ctx,
        780.0,
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(ring(&ctx), None, "the pointer hides the outline");
}

#[test]
pub(super) fn composer_focus_uses_the_whole_field_and_tab_uses_a_circular_record_ring() {
    let mut app = app();
    app.settings.show_shortcut_hints = true;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let input = egui::Id::new("composer-text");
    ctx.memory_mut(|memory| memory.request_focus(input));
    frame_sized(&mut app, &ctx, 780.0, Vec::new());
    let field = ctx
        .data(|data| data.get_temp::<crate::theme::FocusOutline>(input.with("focus-outline")))
        .unwrap();
    let text = ctx.read_response(input).unwrap();
    assert!(field.rect.contains_rect(text.rect));
    assert!(field.rect.width() > text.rect.width());
    assert_eq!(
        ring(&ctx),
        Some(field.rect),
        "input focus outlines the composer's rounded field"
    );
    assert_eq!(
        ctx.data(
            |data| data.get_temp::<egui::LayerId>(crate::ui::focus_ring_id().with("layer"))
        ),
        Some(text.layer_id)
    );
    frame_sized(&mut app, &ctx, 780.0, tab());
    frame_sized(&mut app, &ctx, 780.0, Vec::new());
    let focused = ctx.memory(|memory| memory.focused()).unwrap();
    let record = ctx
        .data(|data| data.get_temp::<crate::theme::FocusOutline>(focused.with("focus-outline")))
        .unwrap();
    assert!((record.radius * 2.0 - record.rect.width()).abs() < 0.01);
    assert_eq!(record.rect.width(), record.rect.height());
    assert_eq!(ring(&ctx), Some(record.rect));
    // Continue through the primary controls, never the message contents.
    for _ in 0..30 {
        frame_sized(&mut app, &ctx, 780.0, tab());
        for _ in 0..3 {
            frame_sized(&mut app, &ctx, 780.0, Vec::new());
        }
        if let Some(id) = ctx.memory(|memory| memory.focused()) {
            let response = ctx.read_response(id).expect("focused target is rendered");
            assert!(
                ring(&ctx).is_some(),
                "missing outline for {id:?}: {:?}",
                response.rect
            );
            assert!(
                response.interact_rect.is_positive(),
                "focus is visible: {id:?} {:?} {:?}",
                response.rect,
                response.interact_rect
            );
        }
    }
}

#[test]
pub(super) fn filters_stay_on_one_line_and_locked_is_only_shown_when_needed() {
    use crate::ui::rail::{Destination, destination_id};
    let mut app = app();
    for chat in &mut app.chats {
        chat.locked = false;
    }
    app.open_chat = None;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    assert!(
        ctx.read_response(destination_id(Destination::Locked))
            .is_none(),
        "no locked chats: no Locked in the rail"
    );
    app.chats[0].locked = true;
    render(&mut app, &ctx);
    let locked = ctx
        .read_response(destination_id(Destination::Locked))
        .expect("Locked joins the rail's bottom group")
        .rect;
    let settings = ctx
        .read_response(destination_id(Destination::Settings))
        .unwrap()
        .rect;
    assert!(locked.bottom() <= settings.top());
    let chips: Vec<_> = crate::model::ChatFilter::EVERY
        .into_iter()
        .map(|filter| {
            ctx.data(|data| {
                data.get_temp::<egui::Rect>(crate::ui::chats::filter_chip_id(filter))
            })
            .unwrap()
        })
        .collect();
    for rect in &chips {
        assert!((rect.top() - chips[0].top()).abs() < 0.1);
    }
}

#[test]
pub(super) fn tab_after_record_does_not_focus_a_group_sender_or_passive_message() {
    let mut app = app();
    let group = app
        .chats
        .iter()
        .find(|chat| chat.is_group())
        .unwrap()
        .id
        .clone();
    let sender = "15550000123@s.whatsapp.net";
    app.contacts.insert(
        sender.into(),
        Contact {
            id: sender.into(),
            full_name: Some("Alex Fixture".into()),
            first_name: None,
            push_name: None,
        },
    );
    let mut row = message(
        &group,
        "plain-group-message",
        false,
        crate::util::now(),
        Content::text("A synthetic message"),
    );
    row.sender = sender.into();
    app.conversations.get_mut(&group).unwrap().messages = vec![row];
    app.open_chat = Some(group.clone());
    app.settings.show_shortcut_hints = false;
    app.focus_composer = true;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let bubble = crate::ui::conversation::bubble_id(&group, "plain-group-message");
    assert!(!ctx.read_response(bubble).unwrap().sense.is_focusable());
    for _ in 0..2 {
        frame_sized(&mut app, &ctx, 780.0, tab());
        render(&mut app, &ctx);
    }
    assert_eq!(focused_stop(&ctx), Some(crate::ui::focus::Stop::Attach));
    assert!(ring(&ctx).is_some());
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(
        app.composer_tools_open,
        "Enter opens the composer tools menu"
    );
}

/// A draft sits as far below the field's top as above its bottom: the
/// span from the capitals' top to the descenders' bottom centres on the
/// plus and emoji buttons at every scale. Centring the line box left
/// typed text two points high at 133%; centring the capitals alone left
/// it low, since descenders reach further down than accents rise.
#[test]
pub(super) fn the_composers_text_centres_on_its_controls_at_every_scale() {
    use crate::ui::focus::Stop;
    const DRAFT: &str = "Hy";
    for scale in [1.0_f32, 1.25, 1.333_333, 1.5, 2.0] {
        let mut app = app();
        app.composer = DRAFT.into();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let mut shapes = Vec::new();
        for _ in 0..4 {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                ..Default::default()
            };
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(scale);
            let mut output = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            });
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        assert!((ctx.pixels_per_point() - scale).abs() < 1e-4);
        let id = crate::ui::focus::stops(&ctx)
            .into_iter()
            .find(|(found, _)| *found == Stop::Attach)
            .map(|(_, id)| id)
            .expect("the plus is drawn");
        let control = ctx.read_response(id).unwrap().rect.center().y;
        let mut ink: Option<(f32, f32)> = None;
        let mut stack: Vec<&egui::Shape> =
            shapes.iter().map(|clipped| &clipped.shape).collect();
        while let Some(shape) = stack.pop() {
            match shape {
                egui::Shape::Vec(shapes) => stack.extend(shapes.iter()),
                egui::Shape::Text(text) if text.galley.text() == DRAFT => {
                    for row in &text.galley.rows {
                        for glyph in row
                            .glyphs
                            .iter()
                            .filter(|glyph| !glyph.uv_rect.is_nothing())
                        {
                            let top =
                                text.pos.y + row.pos.y + glyph.pos.y + glyph.uv_rect.offset.y;
                            let bottom = top + glyph.uv_rect.size.y;
                            ink =
                                Some(ink.map_or((top, bottom), |(t, b)| {
                                    (t.min(top), b.max(bottom))
                                }));
                        }
                    }
                }
                _ => {}
            }
        }
        let (top, bottom) = ink.expect("the draft is painted");
        let middle = (top + bottom) / 2.0;
        // Within a physical pixel, plus rounding: snapping to the grid
        // may cost up to one, and macOS positions glyphs unhinted.
        assert!(
            (middle - control).abs() <= 1.0 / scale + 0.05,
            "at {scale}x the text centres on {middle}, the controls on {control}"
        );
    }
}

/// Every painted copy of `needle` in `shapes`: its ink's top and bottom
/// (the glyphs' own pixels, not the line box) and its galley's rect.
pub(super) fn painted_ink(
    shapes: &[egui::epaint::ClippedShape],
    needle: &str,
) -> Vec<(f32, f32, egui::Rect)> {
    let mut found = Vec::new();
    let mut stack: Vec<&egui::Shape> = shapes.iter().map(|clipped| &clipped.shape).collect();
    while let Some(shape) = stack.pop() {
        match shape {
            egui::Shape::Vec(shapes) => stack.extend(shapes.iter()),
            egui::Shape::Text(text) if text.galley.text() == needle => {
                let mut ink: Option<(f32, f32)> = None;
                for row in &text.galley.rows {
                    for glyph in row
                        .glyphs
                        .iter()
                        .filter(|glyph| !glyph.uv_rect.is_nothing())
                    {
                        let top = text.pos.y + row.pos.y + glyph.pos.y + glyph.uv_rect.offset.y;
                        let bottom = top + glyph.uv_rect.size.y;
                        ink = Some(
                            ink.map_or((top, bottom), |(t, b)| (t.min(top), b.max(bottom))),
                        );
                    }
                }
                if let Some((top, bottom)) = ink {
                    found.push((
                        top,
                        bottom,
                        egui::Rect::from_min_size(text.pos, text.galley.size()),
                    ));
                }
            }
            _ => {}
        }
    }
    found
}

/// The chat list's search field centres a capital's ink, from its top to
/// the baseline, on the field and its icons at every scale; the hint sits
/// on the same line, and the clear button's cross on the same centre.
/// Centring the line box left text below the magnifier and the cross
/// lower still, and centring descenders too lifted most words above it.
#[test]
pub(super) fn the_search_fields_text_centres_on_its_icons_at_every_scale() {
    // A capital's ink, from its top to the baseline, centres on the field.
    const DRAFT: &str = "H";
    let field = egui::Id::new("chat-search");
    for scale in [1.0_f32, 1.25, 1.333_333, 1.5, 2.0] {
        let mut ink_at = None;
        let mut hint_at = None;
        for text in [DRAFT, ""] {
            let mut app = app();
            app.search = text.into();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            app.attach(&ctx);
            let mut shapes = Vec::new();
            let mut nodes = Vec::new();
            for _ in 0..4 {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1180.0, 780.0),
                    )),
                    ..Default::default()
                };
                input
                    .viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .native_pixels_per_point = Some(scale);
                let mut output = ctx.run_ui(input, |ui| {
                    let ctx = ui.ctx().clone();
                    app.background_frame(&ctx);
                    app.frame_ui(ui);
                });
                output.textures_delta.clear();
                shapes = output.shapes;
                nodes = output
                    .platform_output
                    .accesskit_update
                    .map(|update| {
                        update
                            .nodes
                            .into_iter()
                            .filter_map(|(_, node)| {
                                let label = node.label()?.to_owned();
                                let bounds = node.bounds()?;
                                Some((label, ((bounds.y0 + bounds.y1) / 2.0) as f32))
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
            }
            let pill = ctx
                .read_response(field.with("pill"))
                .expect("the search field is drawn")
                .rect;
            let centre = pill.center().y;
            let tolerance = 1.0 / scale + 0.05;
            let galley = ctx
                .data(|data| {
                    data.get_temp::<egui::Rect>(crate::ui::widgets::search_galley_id(field))
                })
                .expect("the field publishes its text's place");
            if text.is_empty() {
                let (_, _, hint) = painted_ink(&shapes, "Search")
                    .into_iter()
                    .find(|(_, _, rect)| pill.contains(rect.center()))
                    .expect("the hint is painted in the field");
                assert!(
                    (hint.top() - galley.top()).abs() < 0.01,
                    "at {scale}x the hint starts at {}, typed text at {}",
                    hint.top(),
                    galley.top()
                );
                hint_at = Some(hint.top());
            } else {
                let (top, bottom, _) = painted_ink(&shapes, DRAFT)
                    .into_iter()
                    .find(|(_, _, rect)| pill.contains(rect.center()))
                    .expect("the draft is painted in the field");
                let middle = (top + bottom) / 2.0;
                assert!(
                    (middle - centre).abs() <= tolerance,
                    "at {scale}x the text centres on {middle}, the field on {centre}"
                );
                let clear = nodes
                    .iter()
                    .find(|(label, _)| label == "Clear")
                    .map(|(_, y)| *y)
                    .expect("the clear button is labelled");
                assert!(
                    (clear - centre).abs() <= tolerance,
                    "at {scale}x the clear button centres on {clear}, the field on {centre}"
                );
                ink_at = Some(galley.top());
            }
        }
        assert_eq!(ink_at, hint_at, "at {scale}x hint and text share a line");
    }
}

/// A call entry draws as WhatsApp's: the glyph's disc centred on the
/// title and detail together, the detail under the title at its start,
/// and the time on the detail's line at the bubble's end, on both sides
/// of a group, where a sender's name heads the bubble.
#[test]
pub(super) fn a_call_entry_centres_its_glyph_and_tucks_its_time_beside_the_detail() {
    let mut app = app();
    apply_flags(&mut app, Some("call-bubbles"));
    let chat = SAMPLES[1].id;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut shapes = Vec::new();
    for _ in 0..4 {
        shapes = frame_sized(&mut app, &ctx, 1400.0, Vec::new());
    }
    let calls: Vec<Message> = app.conversations[chat]
        .messages
        .iter()
        .filter(|message| matches!(message.content, Content::Call { .. }))
        .cloned()
        .collect();
    assert_eq!(calls.len(), 6, "the sample files six calls");
    let mut discs = Vec::new();
    let mut stack: Vec<&egui::Shape> = shapes.iter().map(|clipped| &clipped.shape).collect();
    while let Some(shape) = stack.pop() {
        match shape {
            egui::Shape::Vec(shapes) => stack.extend(shapes.iter()),
            egui::Shape::Circle(circle) if (circle.radius - 18.0).abs() < 0.01 => {
                discs.push(circle.center);
            }
            _ => {}
        }
    }
    for message in &calls {
        let entry = crate::ui::calls::Entry::of(message).unwrap();
        let bubble = ctx
            .data(|data| {
                data.get_temp::<egui::Rect>(
                    crate::ui::conversation::bubble_id(chat, &message.id).with("rect"),
                )
            })
            .unwrap_or_else(|| panic!("{} is drawn", message.id));
        let inside = |rect: &egui::Rect| bubble.contains(rect.center());
        let title = painted_ink(&shapes, &entry.title(app.locale))
            .into_iter()
            .map(|(_, _, rect)| rect)
            .find(inside)
            .unwrap_or_else(|| panic!("{}'s title is painted", message.id));
        let disc = discs
            .iter()
            .copied()
            .find(|centre| bubble.contains(*centre))
            .unwrap_or_else(|| panic!("{}'s glyph sits in a disc", message.id));
        let footer = ctx
            .data(|data| {
                data.get_temp::<egui::Rect>(crate::ui::conversation::footer_id(
                    chat,
                    &message.id,
                ))
            })
            .expect("the time is drawn");
        assert!(disc.x < title.left(), "{}: the disc leads", message.id);
        assert!(
            footer.right() <= bubble.right() - 9.0 && footer.bottom() <= bubble.bottom(),
            "{}: the time stays inside the bubble's padding",
            message.id
        );
        match entry.detail(app.locale) {
            Some(detail) => {
                let detail = painted_ink(&shapes, &detail)
                    .into_iter()
                    .map(|(_, _, rect)| rect)
                    .find(inside)
                    .unwrap_or_else(|| panic!("{}'s detail is painted", message.id));
                assert!(
                    (detail.left() - title.left()).abs() < 0.01,
                    "{}: title and detail share a start",
                    message.id
                );
                assert!(detail.top() >= title.bottom(), "{}", message.id);
                let block = (title.top() + detail.bottom()) / 2.0;
                assert!(
                    (disc.y - block).abs() <= 1.0,
                    "{}: the disc centres on {}, the words on {block}",
                    message.id,
                    disc.y
                );
                assert!(
                    (footer.center().y - detail.center().y).abs() <= 0.5,
                    "{}: the time sits on the detail's line",
                    message.id
                );
                assert!(
                    footer.left() >= detail.right() + 8.0,
                    "{}: the time follows the detail",
                    message.id
                );
            }
            None => {
                assert!(footer.top() >= title.bottom(), "{}", message.id);
                let block = (title.top() + footer.bottom()) / 2.0;
                assert!(
                    (disc.y - block).abs() <= 1.0,
                    "{}: the disc centres on {}, title and time on {block}",
                    message.id,
                    disc.y
                );
            }
        }
    }
}

/// The theme row links to the website's guide to writing a theme.
#[test]
pub(super) fn the_theme_row_opens_the_guide_to_making_a_theme() {
    let mut app = app();
    app.page = crate::model::Page::Settings;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
    let pos = nodes
        .into_iter()
        .find(|(label, role, _)| {
            label == "How to make a theme" && *role == egui::accesskit::Role::Button
        })
        .map(|(_, _, centre)| centre)
        .expect("the guide button is on the Settings page");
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
            output
                .platform_output
                .commands
                .into_iter()
                .filter_map(|command| match command {
                    egui::OutputCommand::OpenUrl(open) => Some(open.url),
                    _ => None,
                }),
        );
    }
    assert_eq!(opened, ["https://github.com/arias028/whatsappbro"]);
}

/// The chat list is one clickable surface: each row starts where the one
/// above ends, with no gap or rule between them.
#[test]
pub(super) fn chat_rows_touch_with_no_gap_between_them() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let rects: Vec<egui::Rect> = app
        .visible_chats()
        .iter()
        .filter_map(|chat| {
            ctx.data(|data| {
                data.get_temp::<egui::Rect>(crate::ui::chats::chat_row_id(&chat.id))
            })
        })
        .collect();
    assert!(rects.len() >= 3, "several rows are on screen");
    for pair in rects.windows(2) {
        assert!(
            (pair[1].top() - pair[0].bottom()).abs() < 0.01,
            "a gap between rows: {:?} then {:?}",
            pair[0],
            pair[1]
        );
    }
}

/// A reply strip sits right on the composer it belongs to.
#[test]
pub(super) fn the_reply_strip_sits_close_above_the_composer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().expect("a chat is open");
    app.reply_to = app
        .conversations
        .get(&chat)
        .and_then(|conversation| conversation.messages.last())
        .map(|message| message.id.clone().into());
    for _ in 0..4 {
        frame_sized(&mut app, &ctx, 780.0, Vec::new());
    }
    let (strip, pill) = ctx.data(|data| {
        (
            data.get_temp::<egui::Rect>(crate::ui::conversation::reply_strip_id()),
            data.get_temp::<egui::Rect>(crate::ui::conversation::composer_pill_id()),
        )
    });
    let (strip, pill) = (
        strip.expect("the strip is drawn"),
        pill.expect("the composer"),
    );
    let gap = pill.top() - strip.bottom();
    assert!(
        (gap - crate::ui::conversation::STRIP_GAP).abs() < 0.5,
        "the strip ends {gap} above the composer"
    );
}

/// The emoji and @mention suggestion lists sit on the composer as the
/// strips do: as wide as it, and a strip's gap above it.
#[test]
pub(super) fn suggestion_lists_sit_close_above_the_composer() {
    for page in ["emoji-complete", "mention"] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some(page));
        for _ in 0..4 {
            frame_sized(&mut app, &ctx, 780.0, Vec::new());
        }
        let (list, pill) = ctx.data(|data| {
            (
                data.get_temp::<egui::Rect>(crate::ui::conversation::suggestion_list_id()),
                data.get_temp::<egui::Rect>(crate::ui::conversation::composer_pill_id()),
            )
        });
        let (list, pill) = (
            list.expect("the list is drawn"),
            pill.expect("the composer"),
        );
        let gap = pill.top() - list.bottom();
        assert!(
            (gap - crate::ui::conversation::STRIP_GAP).abs() < 0.5,
            "{page}: the list ends {gap} above the composer"
        );
        assert!(
            (list.left() - pill.left()).abs() < 0.5
                && (list.right() - pill.right()).abs() < 0.5,
            "{page}: the list {list:?} spans the composer {pill:?}"
        );
    }
}

/// The chat list's header and the conversation's start their first row
/// at the same height and make it as tall, so the titles line up, in the
/// macOS layout (no title bar, traffic lights on the row) as elsewhere.
#[test]
pub(super) fn both_headers_share_their_first_row() {
    for macos in [false, true] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        if macos {
            crate::theme::preview_macos(&ctx);
        }
        for _ in 0..3 {
            frame_sized(&mut app, &ctx, 780.0, Vec::new());
        }
        let (list, chat) = ctx.data(|data| {
            (
                data.get_temp::<egui::Rect>(crate::ui::chats::header_row_id()),
                data.get_temp::<egui::Rect>(crate::ui::conversation::header_row_id()),
            )
        });
        let (list, chat) = (
            list.expect("the chat list"),
            chat.expect("the conversation"),
        );
        assert!(
            (list.top() - chat.top()).abs() < 0.5
                && (list.height() - chat.height()).abs() < 0.5,
            "macOS {macos}: chat list row {list:?}, conversation row {chat:?}"
        );
    }
}

/// In the Apple composer (`[+]  [text ... 😊]  [🎤]`), the text sits inside
/// the center pill with the emoji button tucked at its right end.
#[test]
pub(super) fn the_composers_text_follows_the_emoji_button_closely() {
    use crate::ui::focus::Stop;
    for draft in ["", "A synthetic draft"] {
        let mut app = app();
        app.composer = draft.into();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        for _ in 0..4 {
            frame_sized(&mut app, &ctx, 780.0, Vec::new());
        }
        let plus = crate::ui::focus::stops(&ctx)
            .into_iter()
            .find(|(found, _)| *found == Stop::Attach)
            .and_then(|(_, id)| ctx.read_response(id))
            .expect("the plus button is drawn")
            .rect;
        let emoji = crate::ui::focus::stops(&ctx)
            .into_iter()
            .find(|(found, _)| *found == Stop::Emoji)
            .and_then(|(_, id)| ctx.read_response(id))
            .expect("the emoji button is drawn")
            .rect;
        let text = ctx
            .read_response(egui::Id::new("composer-text"))
            .expect("the field is drawn")
            .rect;
        assert!(
            text.left() > plus.right() && emoji.left() >= text.right() - 1.0,
            "{draft:?}: plus={plus:?}, text={text:?}, emoji={emoji:?}"
        );
    }
}

/// Plus, emoji, the first line of text and send or record share the
/// rounded field's vertical centre; a longer draft keeps them on its
/// last line.
#[test]
pub(super) fn composer_controls_share_the_fields_vertical_centre() {
    use crate::ui::focus::Stop;
    let centre = |ctx: &egui::Context, stop: Stop| {
        let id = crate::ui::focus::stops(ctx)
            .into_iter()
            .find(|(found, _)| *found == stop)
            .map(|(_, id)| id)
            .unwrap_or_else(|| panic!("{stop:?} is drawn"));
        ctx.read_response(id).unwrap().rect.center().y
    };
    let measure = |app: &mut App, ctx: &egui::Context| {
        for _ in 0..3 {
            frame_sized(app, ctx, 780.0, Vec::new());
        }
        let pill = ctx
            .data(|data| {
                data.get_temp::<egui::Rect>(crate::ui::conversation::composer_pill_id())
            })
            .expect("the composer is drawn");
        let text = ctx
            .read_response(egui::Id::new("composer-text"))
            .unwrap()
            .rect;
        (
            pill,
            text,
            [Stop::Attach, Stop::Emoji, Stop::Send].map(|stop| centre(ctx, stop)),
        )
    };
    for (draft, hints) in [("", false), ("A synthetic draft", false), ("", true)] {
        let mut app = app();
        app.settings.show_shortcut_hints = hints;
        app.composer = draft.into();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let (pill, text, controls) = measure(&mut app, &ctx);
        let middle = pill.center().y;
        // The text's ink, not its line box, centres on the field: see
        // `the_composers_text_centres_on_its_controls_at_every_scale`.
        assert!(
            pill.contains_rect(text),
            "text {text:?} leaves the field {pill:?}"
        );
        for (stop, y) in [Stop::Attach, Stop::Emoji, Stop::Send].iter().zip(controls) {
            assert!(
                (y - middle).abs() <= 1.0,
                "{stop:?} {y} vs field {middle} ({draft:?})"
            );
        }
    }
    // Three lines: the controls stay centred on the last line.
    let mut app = app();
    app.composer = "one\ntwo\nthree".into();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let (pill, text, controls) = measure(&mut app, &ctx);
    // One line is 40pt tall; three clearly outgrow it.
    assert!(pill.height() > 70.0, "the field grew: {pill:?}");
    let line = text.height() / 3.0;
    let last = text.bottom() - line / 2.0;
    // The last line's ink centres on the controls, which puts its line box
    // up to a couple of points higher (Inter's box is roomier above).
    for (stop, y) in [Stop::Attach, Stop::Emoji, Stop::Send].iter().zip(controls) {
        assert!(
            (0.0..=2.5).contains(&(y - last)),
            "{stop:?} {y} vs last line {last}"
        );
    }
}

/// A keystroke that wraps the draft onto another line, or joins it back,
/// shows the grown field in that same frame: sizing it from the frame
/// before made the field and its text jump while typing.
#[test]
pub(super) fn typing_never_shows_the_composer_a_frame_late() {
    for scale in [1.0_f32, 1.25, 1.5] {
        let mut app = app();
        app.focus_composer = true;
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(scale);
        app.attach(&ctx);
        render(&mut app, &ctx);
        for _ in 0..3 {
            frame_with(&mut app, &ctx, Vec::new());
        }
        let snap = |ctx: &egui::Context| {
            ctx.data(|data| {
                (
                    data.get_temp::<egui::Rect>(crate::ui::conversation::composer_pill_id()),
                    data.get_temp::<egui::Rect>(crate::ui::conversation::composer_text_id()),
                )
            })
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let draft = "A synthetic line that keeps going until it wraps across the composer, with enough words after that to be sure it reaches a second row.";
        let mut events: Vec<egui::Event> = draft
            .chars()
            .map(|ch| egui::Event::Text(ch.to_string()))
            .collect();
        events.extend((0..draft.len()).map(|_| key(egui::Key::Backspace)));
        events.push(egui::Event::Text("one\ntwo\nthree".into()));
        let mut heights = std::collections::BTreeSet::new();
        for (index, event) in events.into_iter().enumerate() {
            frame_with(&mut app, &ctx, vec![event]);
            let typed = snap(&ctx);
            frame_with(&mut app, &ctx, Vec::new());
            let settled = snap(&ctx);
            let (Some(pill), Some(text)) = settled else {
                panic!("the composer is drawn")
            };
            // The field, and where its text starts, must not move once
            // the keystroke has landed. (egui lays out the first
            // character typed into an empty field a frame late, so the
            // text's far corner is not compared.)
            let (Some(typed_pill), Some(typed_text)) = typed else {
                panic!("the composer is drawn")
            };
            assert!(
                (typed_pill.min - pill.min).length() < 0.5
                    && (typed_pill.max - pill.max).length() < 0.5
                    && (typed_text.min - text.min).length() < 0.5,
                "event {index} at scale {scale}: {typed:?} then {settled:?}"
            );
            assert!(
                pill.contains_rect(text),
                "text {text:?} leaves the field {pill:?}"
            );
            heights.insert(pill.height() as u32);
        }
        assert!(
            heights.len() >= 3,
            "the draft wrapped and grew: {heights:?}"
        );
    }
}

/// The send button sits evenly in the field's rounded end: as far from
/// its right edge as from its top and bottom.
#[test]
pub(super) fn the_send_button_is_inset_evenly_in_the_field() {
    let mut app = app();
    app.composer = "A synthetic draft".into();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    for _ in 0..3 {
        frame_sized(&mut app, &ctx, 780.0, Vec::new());
    }
    let pill = ctx
        .data(|data| data.get_temp::<egui::Rect>(crate::ui::conversation::composer_pill_id()))
        .expect("the composer is drawn");
    let id = crate::ui::focus::stops(&ctx)
        .into_iter()
        .find(|(stop, _)| *stop == crate::ui::focus::Stop::Send)
        .map(|(_, id)| id)
        .expect("send is drawn");
    let send = ctx.read_response(id).unwrap().rect;
    let right = pill.right() - send.right();
    let bottom = pill.bottom() - send.bottom();
    assert!(
        (right - bottom).abs() <= 1.0,
        "send is {right} from the right and {bottom} from the bottom"
    );
    // The plus mirrors it in the left end, and emoji stays close by.
    let rect = |stop| {
        let id = crate::ui::focus::stops(&ctx)
            .into_iter()
            .find(|(found, _)| *found == stop)
            .map(|(_, id)| id)
            .unwrap_or_else(|| panic!("{stop:?} is drawn"));
        ctx.read_response(id).unwrap().rect
    };
    let plus = rect(crate::ui::focus::Stop::Attach);
    let emoji = rect(crate::ui::focus::Stop::Emoji);
    let left = plus.center().x - pill.left();
    let right = pill.right() - send.center().x;
    assert!(
        (left - right).abs() <= 1.0,
        "plus centre is {left} from the left, send's {right} from the right"
    );
    let apart = send.center().x - emoji.center().x;
    assert!(apart <= 48.0, "emoji and send are {apart} apart");
}

/// The recorder runs discard, time, waveform and send from left to right,
/// with the waveform taking the space between.
#[test]
pub(super) fn the_recorder_waveform_fills_the_field() {
    let mut app = app();
    app.recording = Some(crate::audio::Recorder::rehearsal());
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    for _ in 0..3 {
        frame_sized(&mut app, &ctx, 780.0, Vec::new());
    }
    let wave = ctx
        .data(|data| data.get_temp::<egui::Rect>(crate::ui::conversation::recording_wave_id()))
        .expect("the recorder is drawn");
    // The window is 1180 points wide; the old strip stopped at 150.
    assert!(
        wave.width() > 400.0,
        "the waveform is {} wide",
        wave.width()
    );
}

#[test]
pub(super) fn the_plus_menu_sends_files_or_creates_a_poll_and_closes() {
    let click = |app: &mut App, ctx: &egui::Context, pos: egui::Pos2| {
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(app, ctx, vec![egui::Event::PointerMoved(pos), press(true)]);
        frame_with(app, ctx, vec![press(false)]);
        render(app, ctx);
    };
    let plus = |ctx: &egui::Context| {
        let id = crate::ui::focus::stops(ctx)
            .into_iter()
            .find(|(stop, _)| *stop == crate::ui::focus::Stop::Attach)
            .map(|(_, id)| id)
            .expect("the plus button is a tab stop");
        (id, ctx.read_response(id).unwrap().rect.center())
    };
    // Row 0 sends files, row 1 documents, row 2 sends a location, row 3
    // creates a poll.
    for row in [0.0, 1.0, 2.0, 3.0] {
        let mut app = app();
        app.settings.show_shortcut_hints = false;
        let chat = app.open_chat.clone().unwrap();
        app.backend.record_demo_commands();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let (id, center) = plus(&ctx);
        click(&mut app, &ctx, center);
        assert!(app.composer_tools_open, "the plus button opens the menu");
        let menu = ctx
            .memory(|memory| memory.area_rect(id.with("composer-tools")))
            .expect("the menu is shown");
        assert!(
            menu.bottom() <= center.y,
            "the menu opens above the composer"
        );
        let item = egui::pos2(
            menu.center().x,
            menu.top() + menu.height() * (1.0 + 2.0 * row) / 8.0,
        );
        click(&mut app, &ctx, item);
        assert!(
            !app.composer_tools_open,
            "choosing an entry closes the menu"
        );
        let commands = app.backend.take_demo_commands();
        let picked = commands.iter().find_map(|command| match command {
            crate::backend::Command::PickFiles {
                chat: id,
                documents,
            } if *id == chat => Some(*documents),
            _ => None,
        });
        if row == 0.0 {
            assert_eq!(picked, Some(false), "Send files opens the file picker");
            assert_eq!(app.dialog, None);
        } else if row == 1.0 {
            assert_eq!(picked, Some(true), "documents open the file picker");
            assert_eq!(app.dialog, None);
        } else if row == 2.0 {
            assert_eq!(picked, None);
            assert_eq!(app.dialog, Some(crate::model::Dialog::SendLocation(chat)));
        } else {
            assert_eq!(picked, None);
            assert_eq!(app.dialog, Some(crate::model::Dialog::CreatePoll(chat)));
        }
    }
}

#[test]
pub(super) fn the_plus_menu_closes_for_the_picker_and_is_hidden_while_editing() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.actions
        .push(crate::model::Action::SetComposerTools(true));
    render(&mut app, &ctx);
    assert!(app.composer_tools_open);
    app.actions.push(crate::model::Action::TogglePicker(
        crate::model::PickerTab::Emoji,
    ));
    render(&mut app, &ctx);
    assert!(!app.composer_tools_open, "the emoji picker closes the menu");
    assert!(app.picker.is_some());
    app.actions
        .push(crate::model::Action::SetComposerTools(true));
    render(&mut app, &ctx);
    assert!(app.picker.is_none(), "the menu closes the emoji picker");
    let own = app.conversations[app.open_chat.as_deref().unwrap()]
        .messages
        .iter()
        .rev()
        .find(|message| message.from_me && matches!(message.content, Content::Text { .. }))
        .map(|message| message.id.clone())
        .expect("an own text message to edit");
    assert!(app.composer_tools_open);
    app.actions.push(crate::model::Action::Edit(own));
    render(&mut app, &ctx);
    assert!(app.editing.is_some());
    assert!(!app.composer_tools_open, "editing closes the menu");
    assert!(
        !crate::ui::focus::stops(&ctx)
            .iter()
            .any(|(stop, _)| *stop == crate::ui::focus::Stop::Attach),
        "editing hides the plus button"
    );
}

pub(super) fn focused_stop(ctx: &egui::Context) -> Option<crate::ui::focus::Stop> {
    let focused = ctx.memory(|memory| memory.focused());
    crate::ui::focus::stops(ctx)
        .into_iter()
        .find(|(_, id)| Some(*id) == focused)
        .map(|(stop, _)| stop)
}

pub(super) fn assert_single_focus_border(
    app: &App,
    ctx: &egui::Context,
    shapes: &[egui::epaint::ClippedShape],
) {
    let rect = ring(ctx).expect("a visible focus border at every stop");
    let outline = ctx.memory(|memory| memory.focused()).and_then(|id| {
        ctx.data(|data| data.get_temp::<crate::theme::FocusOutline>(id.with("focus-outline")))
    });
    let color = if outline.is_some_and(|outline| outline.fill == app.palette.accent) {
        app.palette.on_accent
    } else {
        app.palette.accent
    };
    fn borders(shape: &egui::Shape, rect: egui::Rect, accent: egui::Color32) -> usize {
        match shape {
            egui::Shape::Vec(shapes) => shapes
                .iter()
                .map(|shape| borders(shape, rect, accent))
                .sum(),
            egui::Shape::Rect(shape)
                if shape.stroke.color == accent
                    && shape.rect.intersects(rect)
                    && shape.stroke.width > 0.0 =>
            {
                assert_eq!(shape.rect, rect, "no second inner or outer border");
                assert_eq!(shape.stroke.width, 1.0, "every focus border is one point");
                assert_eq!(shape.stroke_kind, egui::StrokeKind::Inside);
                1
            }
            _ => 0,
        }
    }
    let mut count = 0;
    for shape in shapes {
        let found = borders(&shape.shape, rect, color);
        if found > 0 {
            assert!(
                shape.clip_rect.contains_rect(rect),
                "unclipped border: {rect:?} in {:?}, stop {:?}",
                shape.clip_rect,
                focused_stop(ctx)
            );
        }
        count += found;
    }
    assert_eq!(count, 1, "exactly one focus border");
}

#[test]
pub(super) fn main_tab_cycle_skips_rich_messages_and_chat_rows_in_both_directions() {
    use crate::ui::focus::Stop;
    for (hints, ready, macos) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let mut app = app();
        app.settings.show_shortcut_hints = hints;
        // This tests navigation through a fixed transcript, not live
        // typing-indicator expiry while a slower CI runner draws it.
        app.typing.clear();
        if ready {
            app.composer = "A synthetic draft".into();
        }
        app.settings.sidebar_width = 280.0;
        // Keep all the sample images, replies and reactions, but render
        // them as group messages too, including clickable sender avatars.
        let direct = app.open_chat.clone().unwrap();
        let group = app
            .chats
            .iter()
            .find(|chat| chat.is_group())
            .unwrap()
            .id
            .clone();
        let messages = app.conversations[&direct].messages.clone();
        assert!(
            messages
                .iter()
                .any(|message| matches!(message.content, Content::Image { .. }))
        );
        assert!(messages.iter().any(|message| !message.reactions.is_empty()));
        assert!(messages.iter().any(|message| message.quoted.is_some()));
        app.conversations.get_mut(&group).unwrap().messages = messages;
        app.open_chat = Some(group.clone());
        app.focus_composer = true;
        let ctx = egui::Context::default();
        app.attach(&ctx);
        if macos {
            crate::theme::preview_macos(&ctx);
        }
        render(&mut app, &ctx);
        // Let media decoding and the initial bottom-scroll settle before
        // measuring whether keyboard navigation moves the transcript.
        for _ in 0..20 {
            frame_sized(&mut app, &ctx, 780.0, Vec::new());
        }
        // The same on macOS: the rail carries Settings there too, beside
        // the app menu.
        let expected = vec![
            Stop::Composer,
            Stop::Send,
            Stop::Attach,
            Stop::Emoji,
            Stop::ChatSearch,
            Stop::Messages,
            Stop::Chats,
            Stop::Calls,
            Stop::Starred,
            Stop::Archived,
            Stop::Locked,
            Stop::Settings,
            Stop::Profile,
            Stop::NewChat,
            Stop::Sidebar,
            Stop::Search,
            Stop::All,
            Stop::Unread,
            Stop::Private,
            Stop::Favorites,
            Stop::Groups,
            Stop::Channels,
        ];
        assert_eq!(
            crate::ui::focus::stops(&ctx)
                .iter()
                .map(|(stop, _)| *stop)
                .collect::<Vec<_>>(),
            expected
        );
        let last = &app.conversations[&group].messages.last().unwrap().id;
        let bubble_rect = crate::ui::conversation::bubble_id(&group, last).with("rect");
        let initial_rect = ctx
            .data(|data| data.get_temp::<egui::Rect>(bubble_rect))
            .unwrap();
        for backwards in [false, true] {
            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("composer-text")));
            for step in 1..=expected.len() * 2 {
                let modifiers = if backwards {
                    egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::NONE
                };
                frame_sized(&mut app, &ctx, 780.0, vec![key(egui::Key::Tab, modifiers)]);
                let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
                let index = if backwards {
                    (expected.len() - step % expected.len()) % expected.len()
                } else {
                    step % expected.len()
                };
                assert_eq!(
                    focused_stop(&ctx),
                    Some(expected[index]),
                    "step {step}, backwards {backwards}"
                );
                assert_single_focus_border(&app, &ctx, &shapes);
                assert_eq!(
                    ctx.data(|data| data.get_temp::<egui::Rect>(bubble_rect)),
                    Some(initial_rect),
                    "Tab never scrolls the conversation: step {step}, backwards {backwards}"
                );
            }
        }
        // Pointer/accessibility focus on a chat row must not trap Tab
        // within the list. Both directions rejoin the primary cycle.
        let row = ctx
            .data(|data| {
                data.get_temp::<egui::Id>(crate::ui::chats::chat_row_id(&direct).with("widget"))
            })
            .unwrap();
        assert!(ctx.read_response(row).unwrap().sense.is_focusable());
        for (modifiers, expected_stop) in [
            (egui::Modifiers::NONE, Stop::Composer),
            (egui::Modifiers::SHIFT, Stop::Channels),
        ] {
            ctx.memory_mut(|memory| memory.request_focus(row));
            frame_sized(&mut app, &ctx, 780.0, vec![key(egui::Key::Tab, modifiers)]);
            assert_eq!(focused_stop(&ctx), Some(expected_stop));
        }
    }
}

