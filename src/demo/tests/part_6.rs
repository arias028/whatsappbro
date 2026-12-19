use super::*;


/// A sticker shown large offers the favorite toggle that matches its
/// state, and a click on the sticker itself closes it.
#[test]
fn a_large_sticker_toggles_its_favorite_and_closes_on_click() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("sticker-view"));
    app.backend.record_demo_commands();
    render(&mut app, &ctx);
    let received = app.sticker_view.as_ref().expect("open").path().to_owned();
    let click = |app: &mut App, pos: egui::Pos2| {
        let press = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(app, &ctx, vec![egui::Event::PointerMoved(pos), press(true)]);
        frame_with(app, &ctx, vec![press(false)]);
        render(app, &ctx);
    };
    let button = || {
        ctx.data(|data| {
            data.get_temp::<egui::Rect>(crate::ui::image_preview::sticker_favorite_id())
        })
        .expect("the favorite button is drawn")
    };

    click(&mut app, button().center());
    let commands = app.backend.take_demo_commands();
    assert!(
        commands.iter().any(
            |command| matches!(command, crate::backend::Command::SaveSticker { path } if *path == received)
        ),
        "{commands:?}"
    );

    // Once the favorite copy arrives, the same button removes it.
    let copy = app.dirs.media_cache_dir().join(format!(
        "{}.webp",
        crate::backend::sticker_store::content_hash(&std::fs::read(&received).unwrap())
    ));
    app.stickers_saved.push(copy.clone());
    render(&mut app, &ctx);
    click(&mut app, button().center());
    let commands = app.backend.take_demo_commands();
    assert!(
        commands.iter().any(
            |command| matches!(command, crate::backend::Command::ForgetSticker { path } if *path == copy)
        ),
        "{commands:?}"
    );
    assert!(app.sticker_view.is_some(), "the buttons leave it open");

    let above = button().center_top() - egui::vec2(0.0, 120.0);
    click(&mut app, above);
    assert!(
        app.sticker_view.is_none(),
        "a click on the sticker closes it"
    );
}

/// A sticker whose file was deleted is forgotten and downloads again on
/// its own, instead of staying a blank placeholder (#603).
#[test]
fn a_sticker_whose_file_is_gone_downloads_again() {
    for animated in [true, false] {
        let (mut app, ctx, _events, _path) = unreadable_sticker("gone.webp", animated);
        let mut downloads = Vec::new();
        assert!(
            render_until(&mut app, &ctx, &mut downloads, |_, downloads| {
                !downloads.is_empty()
            }),
            "animated: {animated}: the sticker downloads again"
        );
        assert_eq!(downloads, [false], "animated: {animated}");
        let media = sticker_media(&app);
        assert_eq!(media.path, None, "animated: {animated}");
        assert!(
            matches!(media.state, crate::model::MediaState::Downloading),
            "animated: {animated}: {:?}",
            media.state
        );
    }
}

/// A sticker whose file does not decode shows the failed state and
/// downloads again only when clicked: a fresh copy that still does not
/// decode stays failed rather than downloading forever, and one that
/// decodes is drawn, not answered with the earlier failure (#603).
#[test]
fn a_sticker_that_does_not_decode_retries_only_when_clicked() {
    for animated in [true, false] {
        let (mut app, ctx, events, path) = unreadable_sticker("broken.webp", animated);
        std::fs::write(&path, b"not a sticker").unwrap();
        let chat = app.open_chat.clone().unwrap();
        let failed = |app: &App, _: &[bool]| {
            matches!(
                sticker_media(app).state,
                crate::model::MediaState::Failed(_)
            )
        };
        let click = |app: &mut App, downloads: &mut Vec<bool>| {
            let pos = bubble_rect(&ctx, &chat, "ada-sticker")
                .expect("the sticker is drawn")
                .center();
            for pressed in [true, false] {
                frame_with(
                    app,
                    &ctx,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            pressed,
                            button: egui::PointerButton::Primary,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            assert!(
                render_until(app, &ctx, downloads, |_, downloads| !downloads.is_empty()),
                "animated: {animated}: the click downloads it again"
            );
            assert_eq!(*downloads, [true], "animated: {animated}");
            assert!(app.sticker_view.is_none(), "the click is not a preview");
            downloads.clear();
        };
        let arrives = |events: &std::sync::mpsc::Sender<crate::backend::Event>| {
            events
                .send(crate::backend::Event::Media {
                    card: None,
                    chat: chat.clone(),
                    message: "ada-sticker".into(),
                    result: Ok(path.clone()),
                })
                .unwrap();
        };
        let mut downloads = Vec::new();
        for attempt in 0..2 {
            assert!(
                render_until(&mut app, &ctx, &mut downloads, failed),
                "animated: {animated}, attempt {attempt}: the bubble shows the failure"
            );
            assert_eq!(sticker_media(&app).path, None);
            // Settled: no download starts by itself.
            let settled = std::time::Instant::now() + std::time::Duration::from_millis(200);
            render_until(&mut app, &ctx, &mut downloads, |_, _| {
                std::time::Instant::now() > settled
            });
            assert!(
                downloads.is_empty(),
                "animated: {animated}, attempt {attempt}: no automatic download"
            );
            click(&mut app, &mut downloads);
            if attempt == 0 {
                // The same file arrives again, and still does not decode.
                arrives(&events);
            }
        }
        // This time a good copy arrives under the same name.
        std::fs::write(&path, stock::ANIMATED_STICKER).unwrap();
        arrives(&events);
        let shown = std::time::Instant::now() + std::time::Duration::from_millis(500);
        render_until(&mut app, &ctx, &mut downloads, |app, _| {
            sticker_media(app).path.is_none() || std::time::Instant::now() > shown
        });
        let media = sticker_media(&app);
        assert_eq!(media.path.as_ref(), Some(&path), "animated: {animated}");
        assert!(
            matches!(media.state, crate::model::MediaState::Idle),
            "animated: {animated}: {:?}",
            media.state
        );
        assert!(downloads.is_empty());
    }
}

/// The viewer steps through an animated sticker's frames on its own.
#[test]
fn an_animated_sticker_plays_in_the_viewer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    animated_sticker_sample(&mut app);
    app.picker = None;
    let path = app.stickers[0].clone();
    render(&mut app, &ctx);
    app.actions
        .push(crate::model::Action::PreviewSticker(path.clone()));
    let drawn = |app: &mut App| {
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
        output
            .shapes
            .iter()
            .map(|clipped| clipped.shape.texture_id())
            .collect::<std::collections::HashSet<_>>()
    };
    let first = drawn(&mut app);
    assert!(app.sticker_view.as_ref().expect("open").animated());
    let mut seen = std::collections::HashSet::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while seen.len() < 3 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(30));
        seen.extend(drawn(&mut app).difference(&first).copied());
    }
    assert!(
        seen.len() >= 3,
        "the viewer showed {} new frames",
        seen.len()
    );
}

/// Escape closes a large sticker without reaching the chat behind it.
#[test]
fn escape_closes_a_large_sticker() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("sticker-view"));
    render(&mut app, &ctx);
    assert!(app.sticker_view.is_some());
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);
    assert!(app.sticker_view.is_none());
    assert!(app.open_chat.is_some(), "the chat stays open");
}

/// "Show in the chat" closes the viewer and brings the message it was
/// showing into view. Closing alone left the chat where it was, so after
/// stepping back through the album the message the button names stayed out
/// of sight.
#[test]
fn showing_the_previewed_message_in_the_chat_scrolls_to_it() {
    use egui::accesskit::Role;
    let mut app = app();
    // The demo page that opens the viewer over the sample chat's album:
    // the header's message actions only exist when the viewer has an item.
    apply_flags(&mut app, Some("preview"));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    render(&mut app, &ctx);
    assert!(app.image_preview.is_some(), "the viewer is open");
    assert!(
        !app.viewer_media.is_empty(),
        "the album the actions belong to is loaded"
    );

    let at = accessible_nodes(&mut app, &ctx, Vec::new())
        .into_iter()
        .find(|(label, role, _)| label == "Show in the chat" && *role == Role::Button)
        .map(|(_, _, centre)| centre)
        .expect("the viewer offers Show in the chat");
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(at), press(true)],
    );
    frame_with(&mut app, &ctx, vec![press(false)]);
    render(&mut app, &ctx);

    assert!(app.image_preview.is_none(), "the viewer closes");
    // The anchor itself is consumed by the frame that scrolls to it, so
    // the highlight is what still names the message here.
    let highlight = app
        .jump_highlight
        .as_ref()
        .expect("the chat is brought to the message the viewer was showing");
    assert_eq!(highlight.message, "preview-1");
    assert_eq!(highlight.chat, crate::demo::SAMPLES[0].id);
}

/// Ctrl++ zooms the picture, not the whole interface, including when the
/// layout needs Shift to type the plus.
#[test]
fn zoom_shortcuts_zoom_the_previewed_image_only() {
    let mut app = app();
    let ctx = egui::Context::default();
    let fitted = open_sample_preview(&mut app, &ctx);
    let interface_zoom = ctx.zoom_factor();

    let ctrl_shift = egui::Modifiers {
        ctrl: true,
        shift: true,
        command: !cfg!(target_os = "macos"),
        ..Default::default()
    };
    frame_with(&mut app, &ctx, vec![key(egui::Key::Equals, ctrl_shift)]);
    render(&mut app, &ctx);
    let first = app.image_preview.as_ref().unwrap().zoom();
    assert!(
        (first - fitted * 1.25).abs() < 1e-4,
        "zooms from the fitted size"
    );
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Plus, egui::Modifiers::COMMAND)],
    );
    render(&mut app, &ctx);
    assert!((app.image_preview.as_ref().unwrap().zoom() - first * 1.25).abs() < 1e-4);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Num0, egui::Modifiers::COMMAND)],
    );
    render(&mut app, &ctx);
    assert!(app.image_preview.as_ref().unwrap().is_fit());
    assert_eq!(ctx.zoom_factor(), interface_zoom);
}

/// In a narrow window a long image name stays clear of the preview's
/// buttons: cut before the first of them, it rests at its start, scrolls
/// to its end, rests, and scrolls back.
#[test]
fn a_long_image_name_scrolls_beside_the_preview_buttons() {
    long_image_name_scrolls(
        "holiday_photo_from_the_beach_with_everyone_at_sunset.jpg",
        false,
    );
}

/// A right-to-left name begins at its right edge, so it rests there first
/// and scrolls towards its end on the left.
#[test]
fn a_long_right_to_left_image_name_starts_at_its_right_edge() {
    long_image_name_scrolls("תמונה_מהחופשה_בים_עם_כל_המשפחה_בשקיעה_הארוכה.jpg", true);
}

#[test]
fn connection_banner_stays_below_the_header_without_moving_the_list() {
    fn text_rect(shapes: &[egui::epaint::ClippedShape], needle: &str) -> egui::Rect {
        fn find(shape: &egui::Shape, needle: &str) -> Option<egui::Rect> {
            match shape {
                egui::Shape::Text(text) if text.galley.text().contains(needle) => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, needle)),
                _ => None,
            }
        }
        shapes
            .iter()
            .find_map(|shape| find(&shape.shape, needle))
            .expect("banner text")
    }
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let header_id = crate::ui::chats::header_row_id();
    let original = ctx
        .data(|data| data.get_temp::<egui::Rect>(header_id))
        .unwrap();
    app.syncing = true;
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    let shapes = frame_sized(&mut app, &ctx, 780.0, vec![]);
    let list_header = ctx
        .data(|data| data.get_temp::<egui::Rect>(header_id))
        .unwrap();
    assert_eq!(list_header.top(), original.top());
    let chat_header = ctx
        .data(|data| data.get_temp::<egui::Rect>(crate::ui::conversation::header_row_id()))
        .unwrap();
    let banner = text_rect(&shapes, "Loading chat history");
    assert!(banner.left() >= chat_header.left());
    assert!(banner.top() >= chat_header.bottom());
    // The list-only layout retains the notice and its actions too.
    let narrow_frame = |app: &mut App| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 780.0),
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
        output.shapes
    };
    app.open_chat = None;
    for _ in 0..3 {
        narrow_frame(&mut app);
    }
    let shapes = narrow_frame(&mut app);
    let header = ctx
        .data(|data| data.get_temp::<egui::Rect>(header_id))
        .unwrap();
    assert!(text_rect(&shapes, "Loading chat history").top() >= header.bottom());
}

#[test]
fn clicking_compact_reactions_opens_the_list_without_sending_a_reaction() {
    let mut app = app();
    app.backend.record_demo_commands();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let reactor = "15550009999@s.whatsapp.net";
    app.conversations
        .get_mut(&chat)
        .unwrap()
        .messages
        .iter_mut()
        .find(|message| message.id == "ada-photo")
        .unwrap()
        .reactions
        .push(crate::model::Reaction {
            sender: reactor.into(),
            from_me: false,
            emoji: "👍".into(),
        });
    app.me = Some("15550000000@s.whatsapp.net".into());

    let id = "ada-photo";
    let bubble = crate::ui::conversation::bubble_id(&chat, id);
    for _ in 0..4 {
        render(&mut app, &ctx);
    }
    let requests = app.backend.take_demo_commands();
    for expected in [reactor, "15550000000@s.whatsapp.net"] {
        assert!(requests.iter().any(|command| matches!(command, crate::backend::Command::FetchAvatar { id, full: false } if id == expected)), "missing avatar request for {expected}");
    }
    let response = ctx
        .read_response(bubble.with("reactions"))
        .expect("reaction badge");
    assert!(response.rect.width() < 140.0);
    let at = response.rect.center();
    frame_sized(&mut app, &ctx, 780.0, vec![egui::Event::PointerMoved(at)]);
    frame_sized(&mut app, &ctx, 780.0, vec![primary(at, true)]);
    frame_sized(&mut app, &ctx, 780.0, vec![primary(at, false)]);
    assert!(egui::Popup::is_id_open(&ctx, bubble.with("reaction-list")));
    assert!(
        !app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(command, crate::backend::Command::React { .. }))
    );
    let labels = accessible_labels(&mut app, &ctx);
    assert!(labels.iter().any(|label| label == "You"), "{labels:?}");
    frame_sized(
        &mut app,
        &ctx,
        780.0,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    assert!(!egui::Popup::is_id_open(&ctx, bubble.with("reaction-list")));
    egui::Popup::open_id(&ctx, bubble.with("reaction-list"));
    accessible_nodes(&mut app, &ctx, vec![]);
    let nodes = accessible_nodes(&mut app, &ctx, vec![]);
    let own = nodes.iter().find(|(label, _, _)| label == "You").unwrap().2;
    frame_sized(&mut app, &ctx, 780.0, vec![egui::Event::PointerMoved(own)]);
    frame_sized(&mut app, &ctx, 780.0, vec![primary(own, true)]);
    frame_sized(&mut app, &ctx, 780.0, vec![primary(own, false)]);
    assert!(app.backend.take_demo_commands().iter().any(|command| matches!(command,
        crate::backend::Command::React { chat: target_chat, message, emoji } if *target_chat == chat && message == id && emoji.is_empty())));
}

#[test]
fn enter_retries_a_failed_gif_page_without_clearing_results() {
    for (next, query, expected_offset, retained) in [
        (Some(24), " cats ", 24, 6),
        (None, "cats", 0, 0),
        (Some(24), "dogs", 0, 0),
    ] {
        let mut app = app();
        app.backend.record_demo_commands();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some("gifs-more"));
        app.gif_query = "cats".into();
        app.picker_search = query.into();
        app.gif_next_offset = next;
        app.gif_error = Some(crate::model::GifError {
            message: "Page failed".into(),
            bad_key: false,
        });
        render(&mut app, &ctx);
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("gif-search")));
        frame_sized(
            &mut app,
            &ctx,
            780.0,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(
            app.gif_results.len(),
            retained,
            "query={query}, next={next:?}"
        );
        assert!(
            app.backend
                .take_demo_commands()
                .iter()
                .any(|command| matches!(command,
            crate::backend::Command::SearchGifs { offset, query: sent, .. }
                if *offset == expected_offset && sent == query.trim()))
        );
    }
}

#[test]
fn a_later_gif_key_error_keeps_results_and_retries_the_same_page() {
    let mut app = app();
    app.backend.record_demo_commands();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    apply_flags(&mut app, Some("gifs-more"));
    app.gif_error = Some(crate::model::GifError {
        message: "Key rejected".into(),
        bad_key: true,
    });
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    assert_eq!(app.gif_results.len(), 6);
    app.settings.giphy_key = "corrected-offline-demo".into();
    let search = ctx.read_response(egui::Id::new("gif-search")).unwrap().rect;
    frame_sized(
        &mut app,
        &ctx,
        780.0,
        vec![
            egui::Event::PointerMoved(egui::pos2(search.center().x, search.bottom() + 40.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -1000.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            },
        ],
    );
    render(&mut app, &ctx);
    let nodes = accessible_nodes(&mut app, &ctx, vec![]);
    let retry = nodes
        .iter()
        .find(|(label, _, _)| label == "Retry")
        .expect("Retry stays visible with the key prompt")
        .2;
    frame_sized(
        &mut app,
        &ctx,
        780.0,
        vec![egui::Event::PointerMoved(retry)],
    );
    frame_sized(&mut app, &ctx, 780.0, vec![primary(retry, true)]);
    frame_sized(&mut app, &ctx, 780.0, vec![primary(retry, false)]);
    assert_eq!(app.gif_results.len(), 6);
    assert!(app.backend.take_demo_commands().iter().any(|command| matches!(command,
        crate::backend::Command::SearchGifs { offset: 24, key, .. } if key == "corrected-offline-demo")));
}

#[test]
fn composer_format_menu_preserves_selection_for_mouse_and_keyboard() {
    for keyboard in [false, true] {
        let mut app = app();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.attach(&ctx);
        app.composer = "Hi 👋 café!".into();
        render(&mut app, &ctx);
        let id = egui::Id::new("composer-text");
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(3),
                egui::text::CCursor::new(9),
            )));
        egui::TextEdit::store_state(&ctx, id, state);
        ctx.memory_mut(|memory| memory.request_focus(id));
        render(&mut app, &ctx);
        let rect = ctx.read_response(id).unwrap().rect;
        let at = rect.center();
        let secondary = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        if keyboard {
            frame_sized(
                &mut app,
                &ctx,
                780.0,
                vec![key(egui::Key::F10, egui::Modifiers::SHIFT)],
            );
        } else {
            frame_sized(
                &mut app,
                &ctx,
                780.0,
                vec![egui::Event::PointerMoved(at), secondary(true)],
            );
            frame_sized(&mut app, &ctx, 780.0, vec![secondary(false)]);
        }
        let nodes = accessible_nodes(&mut app, &ctx, vec![]);
        let bold = nodes
            .iter()
            .find(|(label, _, _)| label == "Bold")
            .expect("Bold menu item")
            .2;
        if keyboard {
            frame_sized(
                &mut app,
                &ctx,
                780.0,
                vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
            );
        } else {
            frame_sized(&mut app, &ctx, 780.0, vec![egui::Event::PointerMoved(bold)]);
            frame_sized(&mut app, &ctx, 780.0, vec![primary(bold, true)]);
            frame_sized(&mut app, &ctx, 780.0, vec![primary(bold, false)]);
        }
        assert_eq!(app.composer, "Hi *👋 café*!", "keyboard={keyboard}");
        assert_eq!(ctx.memory(|memory| memory.focused()), Some(id));
        frame_sized(
            &mut app,
            &ctx,
            780.0,
            vec![key(egui::Key::Z, egui::Modifiers::COMMAND)],
        );
        assert_eq!(
            app.composer, "Hi 👋 café!",
            "one Undo removes the formatting"
        );
        frame_sized(
            &mut app,
            &ctx,
            780.0,
            vec![key(
                egui::Key::Z,
                egui::Modifiers {
                    command: true,
                    shift: true,
                    ..Default::default()
                },
            )],
        );
        assert_eq!(app.composer, "Hi *👋 café*!");
        if keyboard {
            frame_sized(
                &mut app,
                &ctx,
                780.0,
                vec![key(egui::Key::F10, egui::Modifiers::SHIFT)],
            );
            render(&mut app, &ctx);
            frame_sized(
                &mut app,
                &ctx,
                780.0,
                vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
            );
            assert!(!egui::Popup::is_id_open(&ctx, id.with("popup")));
            assert_eq!(ctx.memory(|memory| memory.focused()), Some(id));
            assert_eq!(app.composer, "Hi *👋 café*!");
        }
    }
}

/// The GIF tab is the only caller of its animation cache, so closing the
/// picker has to empty it: no sweep would run for it again.
#[test]
fn closing_the_picker_releases_the_gif_animations() {
    let scope = crate::ui::picker::gif_animations();
    let held = |ctx: &egui::Context, seed| crate::animation::resident(ctx, scope, seed);
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("gifs"));
    app.picker = Some(crate::model::PickerTab::Gifs);
    render(&mut app, &ctx);
    let before = held(&ctx, Some(std::path::Path::new("tile.webp")));
    render(&mut app, &ctx);
    assert_eq!(held(&ctx, None), before, "an open tab keeps its tiles");
    app.picker = None;
    render(&mut app, &ctx);
    assert_eq!(held(&ctx, None), 0);
}

#[test]
fn preview_navigation_stays_at_the_stage_edges() {
    fn controls(shapes: &[egui::epaint::ClippedShape]) -> Vec<egui::Rect> {
        fn collect(shape: &egui::Shape, out: &mut Vec<egui::Rect>) {
            match shape {
                egui::Shape::Circle(circle) if (circle.radius - 20.0).abs() < 1.1 => {
                    out.push(egui::Rect::from_center_size(
                        circle.center,
                        egui::Vec2::splat(40.0),
                    ));
                }
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in shapes {
            collect(&clipped.shape, &mut out);
        }
        out
    }
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("preview"));
    render(&mut app, &ctx);
    let paths: Vec<_> = app.conversations[app.open_chat.as_ref().unwrap()]
        .messages
        .iter()
        .filter_map(|message| message.content.media()?.path.as_ref())
        .map(|path| crate::util::image_uri(path))
        .collect();
    for _ in 0..200 {
        render(&mut app, &ctx);
        let ready = paths.iter().all(|uri| {
            matches!(
                ctx.try_load_texture(
                    uri,
                    egui::TextureOptions::default(),
                    egui::SizeHint::default()
                ),
                Ok(egui::load::TexturePoll::Ready { .. })
            )
        });
        if ready {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    render(&mut app, &ctx);
    app.composer = "unsent draft".into();
    let picture = preview_frame(&mut app, &ctx, vec![]);
    let initial = app
        .image_preview
        .as_ref()
        .unwrap()
        .path()
        .map(std::path::Path::to_owned);
    let hidden = frame_sized(
        &mut app,
        &ctx,
        780.0,
        vec![egui::Event::PointerMoved(egui::pos2(5.0, 5.0))],
    );
    assert!(
        controls(&hidden).is_empty(),
        "outside the modal hides the arrows"
    );
    let beside = egui::pos2(picture.left() - 5.0, picture.center().y);
    let hidden = frame_sized(
        &mut app,
        &ctx,
        780.0,
        vec![egui::Event::PointerMoved(beside)],
    );
    assert!(
        controls(&hidden).len() == 2,
        "the stage beside the photo also shows the arrows"
    );
    frame_sized(
        &mut app,
        &ctx,
        780.0,
        vec![egui::Event::PointerMoved(picture.center())],
    );
    let shown = frame_sized(&mut app, &ctx, 780.0, vec![]);
    let buttons = controls(&shown);
    assert_eq!(buttons.len(), 2);
    assert!(
        buttons[0].left() < picture.left() && buttons[1].right() > picture.right(),
        "the arrows sit at the stage edges, outside this photo"
    );
    assert!(buttons[0].center().x < picture.center().x);
    assert!(buttons[1].center().x > picture.center().x);

    let original_buttons = buttons.clone();
    let next = buttons[1].center();
    frame_sized(&mut app, &ctx, 780.0, vec![egui::Event::PointerMoved(next)]);
    let hovered = frame_sized(&mut app, &ctx, 780.0, vec![]);
    assert_eq!(
        controls(&hovered).len(),
        2,
        "hovering an arrow keeps it visible"
    );
    frame_sized(&mut app, &ctx, 780.0, vec![primary(next, true)]);
    frame_sized(&mut app, &ctx, 780.0, vec![primary(next, false)]);
    assert_ne!(
        app.image_preview
            .as_ref()
            .unwrap()
            .path()
            .map(std::path::Path::to_owned),
        initial
    );
    assert!(app.image_preview.as_ref().unwrap().is_fit());
    preview_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(picture.center())],
    );
    let shown = frame_sized(&mut app, &ctx, 780.0, vec![]);
    let buttons = controls(&shown);
    assert_eq!(buttons.len(), 2);
    assert_eq!(
        buttons, original_buttons,
        "changing photo preserves button positions"
    );
    let previous = buttons[0].center();
    frame_sized(
        &mut app,
        &ctx,
        780.0,
        vec![egui::Event::PointerMoved(previous)],
    );
    frame_sized(&mut app, &ctx, 780.0, vec![primary(previous, true)]);
    frame_sized(&mut app, &ctx, 780.0, vec![primary(previous, false)]);
    assert_eq!(
        app.image_preview
            .as_ref()
            .unwrap()
            .path()
            .map(std::path::Path::to_owned),
        initial
    );
    assert_eq!(app.composer, "unsent draft");
    app.actions.push(crate::model::Action::ImageActualSize);
    preview_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(picture.center())],
    );
    let zoomed = frame_sized(&mut app, &ctx, 780.0, vec![]);
    assert_eq!(
        controls(&zoomed).len(),
        2,
        "a zoomed photo keeps its arrows"
    );
    let gone = frame_sized(&mut app, &ctx, 780.0, vec![egui::Event::PointerGone]);
    assert!(
        controls(&gone).is_empty(),
        "leaving the window hides the arrows"
    );
}

/// One notch of the mouse wheel zooms like the + button and the opposite
/// notch undoes it, also with Ctrl/Cmd held, which egui turns into its own
/// steeper zoom curve. The interface keeps its own zoom.
#[test]
fn a_wheel_notch_zooms_the_previewed_image_like_the_zoom_buttons() {
    let mut app = app();
    let ctx = egui::Context::default();
    let fitted = open_sample_preview(&mut app, &ctx);
    let interface_zoom = ctx.zoom_factor();
    let picture = preview_frame(&mut app, &ctx, vec![]);
    for modifiers in [egui::Modifiers::NONE, egui::Modifiers::COMMAND] {
        for (notch, expected) in [(1.0, fitted * 1.25), (-1.0, fitted)] {
            wheel_at(
                &mut app,
                &ctx,
                picture.center(),
                egui::MouseWheelUnit::Line,
                notch,
                modifiers,
            );
            let scale = app.image_preview.as_ref().unwrap().scale();
            assert!(
                (scale - expected).abs() < 1e-4,
                "{modifiers:?} notch {notch}: {scale}, not {expected}"
            );
        }
    }
    assert_eq!(ctx.zoom_factor(), interface_zoom);
}

/// egui keeps zooming a Ctrl/Cmd+wheel notch after the key comes up, so
/// letting go early must still leave exactly one step.
#[test]
fn releasing_ctrl_mid_notch_still_zooms_one_step() {
    let mut app = app();
    let ctx = egui::Context::default();
    let fitted = open_sample_preview(&mut app, &ctx);
    let centre = preview_frame(&mut app, &ctx, vec![]).center();
    preview_frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
            egui::Event::PointerMoved(centre),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, 1.0),
                modifiers: egui::Modifiers::COMMAND,
                phase: egui::TouchPhase::Move,
            },
        ],
    );
    for _ in 0..3 {
        preview_frame(&mut app, &ctx, vec![]);
    }
    preview_frame(
        &mut app,
        &ctx,
        vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
    );
    for _ in 0..40 {
        preview_frame(&mut app, &ctx, vec![]);
    }
    let scale = app.image_preview.as_ref().unwrap().scale();
    assert!(
        (scale - fitted * 1.25).abs() < 1e-4,
        "{scale}, not {}",
        fitted * 1.25
    );
}

/// A pinch follows the fingers, even with Ctrl/Cmd held.
#[test]
fn a_pinch_zooms_the_previewed_image_by_its_own_factor() {
    let mut app = app();
    let ctx = egui::Context::default();
    let fitted = open_sample_preview(&mut app, &ctx);
    let centre = preview_frame(&mut app, &ctx, vec![]).center();
    preview_frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
            egui::Event::PointerMoved(centre),
            egui::Event::Zoom(1.2),
        ],
    );
    let scale = app.image_preview.as_ref().unwrap().scale();
    assert!(
        (scale - fitted * 1.2).abs() < 1e-4,
        "{scale}, not {}",
        fitted * 1.2
    );
}

/// The batch-deletion demo references real messages from its chat.
#[test]
fn the_batch_delete_demo_uses_existing_messages() {
    let mut app = app();
    apply_flags(&mut app, Some("delete-selection"));
    let Some(Dialog::ConfirmDeleteSelection { chat, messages, .. }) = &app.dialog else {
        panic!("batch confirmation");
    };
    assert_eq!(messages.len(), 2);
    for id in messages {
        assert!(app.conversations[chat].message(id).is_some(), "{id}");
    }
}

/// The selection bar's Delete menu opens the batch confirmation for the
/// whole selection, and offers Delete for everyone only when every
/// selected message can still be revoked.
#[test]
fn the_selection_bar_deletes_the_whole_selection() {
    for own in [false, true] {
        let mut app = app();
        let chat = SAMPLES[0].id.to_owned();
        let ids = ["ada-format", "ada-reply"];
        if own {
            let conversation = app.conversations.get_mut(&chat).unwrap();
            for id in ids {
                let message = conversation.message_mut(id).unwrap();
                message.from_me = true;
                message.timestamp = crate::util::now();
            }
        }
        app.selection = Some((chat.clone(), ids.map(str::to_owned).to_vec()));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.attach(&ctx);
        for _ in 0..3 {
            render(&mut app, &ctx);
        }
        let click = |app: &mut App, pos| {
            let event = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame_with(app, &ctx, vec![egui::Event::PointerMoved(pos), event(true)]);
            frame_with(app, &ctx, vec![event(false)]);
        };
        let find = |app: &mut App, label: &str| {
            accessible_nodes(app, &ctx, Vec::new())
                .into_iter()
                .find(|(text, _, _)| text == label)
                .map(|(_, _, pos)| pos)
        };
        let delete = find(&mut app, "Delete…").expect("the selection bar offers Delete");
        click(&mut app, delete);
        render(&mut app, &ctx);
        let everyone = find(&mut app, "Delete for everyone").expect("menu item");
        click(&mut app, everyone);
        if own {
            assert_eq!(
                app.dialog,
                Some(Dialog::ConfirmDeleteSelection {
                    chat: chat.clone(),
                    messages: ids.map(str::to_owned).to_vec(),
                    for_everyone: true,
                })
            );
            continue;
        }
        assert!(
            app.dialog.is_none(),
            "others' messages cannot be deleted for everyone"
        );
        render(&mut app, &ctx);
        let pos = match find(&mut app, "Delete for me") {
            Some(pos) => pos,
            None => {
                click(&mut app, delete);
                render(&mut app, &ctx);
                find(&mut app, "Delete for me").expect("menu item")
            }
        };
        click(&mut app, pos);
        assert_eq!(
            app.dialog,
            Some(Dialog::ConfirmDeleteSelection {
                chat: chat.clone(),
                messages: ids.map(str::to_owned).to_vec(),
                for_everyone: false,
            })
        );
    }
}

/// macOS and Wayland report trackpad scrolling in points; a two-finger
/// scroll moves a picture larger than the area.
#[test]
fn a_trackpad_scroll_moves_the_previewed_image_instead_of_zooming() {
    let mut app = app();
    let ctx = egui::Context::default();
    open_sample_preview(&mut app, &ctx);
    app.actions.push(crate::model::Action::ImageActualSize);
    render(&mut app, &ctx);
    let before = preview_frame(&mut app, &ctx, vec![]);
    wheel_at(
        &mut app,
        &ctx,
        before.center(),
        egui::MouseWheelUnit::Point,
        -60.0,
        egui::Modifiers::NONE,
    );
    let after = preview_frame(&mut app, &ctx, vec![]);
    assert!(
        before.top() - after.top() > 30.0,
        "{before:?} did not scroll to {after:?}"
    );
    let preview = app.image_preview.as_ref().unwrap();
    assert!(!preview.is_fit());
    assert_eq!(preview.zoom(), 1.0);
}

/// Zooming with the wheel keeps the picture point under the pointer in
/// place, as laid out on screen.
#[test]
fn wheel_zoom_keeps_the_pointed_at_pixel_under_the_pointer() {
    let mut app = app();
    let ctx = egui::Context::default();
    open_sample_preview(&mut app, &ctx);
    // A fitted picture fills the area's height, centred: its centre is
    // the area's.
    let pointer = preview_frame(&mut app, &ctx, vec![]).center() + egui::vec2(-200.0, -150.0);
    // Larger than the area both ways, so each axis can scroll.
    app.actions.push(crate::model::Action::ImageActualSize);
    app.actions.push(crate::model::Action::ZoomImageIn);
    render(&mut app, &ctx);
    let before = preview_frame(&mut app, &ctx, vec![]);
    let spot = (pointer - before.min) / before.size();
    wheel_at(
        &mut app,
        &ctx,
        pointer,
        egui::MouseWheelUnit::Line,
        1.0,
        egui::Modifiers::NONE,
    );
    let after = preview_frame(&mut app, &ctx, vec![]);
    assert!(after.width() > before.width() * 1.2, "the wheel zoomed");
    let drift = after.min + spot * after.size() - pointer;
    assert!(drift.length() < 1.5, "the pixel drifted by {drift:?}");
}

/// A picture larger than the area follows a mouse drag.
#[test]
fn dragging_moves_a_zoomed_picture() {
    let mut app = app();
    let ctx = egui::Context::default();
    open_sample_preview(&mut app, &ctx);
    let start = preview_frame(&mut app, &ctx, vec![]).center();
    app.actions.push(crate::model::Action::ImageActualSize);
    render(&mut app, &ctx);
    let before = preview_frame(&mut app, &ctx, vec![]);
    preview_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(start), primary(start, true)],
    );
    let end = start - egui::vec2(0.0, 150.0);
    for step in 1..=10 {
        let pos = start - egui::vec2(0.0, 15.0 * step as f32);
        preview_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)]);
    }
    preview_frame(&mut app, &ctx, vec![primary(end, false)]);
    let after = preview_frame(&mut app, &ctx, vec![]);
    assert!(
        before.top() - after.top() > 100.0,
        "{before:?} did not follow the drag to {after:?}"
    );
}

/// Double-clicking switches between fitting and the original size, as
/// the header's Fit/% control does.
#[test]
fn double_clicking_the_picture_toggles_fit_and_original_size() {
    let mut app = app();
    let ctx = egui::Context::default();
    open_sample_preview(&mut app, &ctx);
    let centre = preview_frame(&mut app, &ctx, vec![]).center();
    double_click_at(&mut app, &ctx, centre);
    let preview = app.image_preview.as_ref().unwrap();
    assert!(!preview.is_fit());
    assert_eq!(preview.zoom(), 1.0);
    // Frames are 1/60 s apart: wait out egui's triple-click window
    // (twice the double-click delay) so the next two clicks are a
    // double click of their own.
    for _ in 0..14 {
        render(&mut app, &ctx);
    }
    double_click_at(&mut app, &ctx, centre);
    assert!(app.image_preview.as_ref().unwrap().is_fit());
}

/// The original size opens with the double-clicked point in the middle
/// of the area rather than wherever the top left lands.
#[test]
fn double_click_centres_the_clicked_point_at_original_size() {
    let mut app = app();
    let ctx = egui::Context::default();
    open_sample_preview(&mut app, &ctx);
    // Fitted, the picture spans the area's height, centred.
    let fitted = preview_frame(&mut app, &ctx, vec![]);
    let spot = egui::vec2(0.5, 0.4);
    double_click_at(&mut app, &ctx, fitted.min + spot * fitted.size());
    let actual = preview_frame(&mut app, &ctx, vec![]);
    let clicked = actual.min + spot * actual.size();
    assert!(
        (clicked - fitted.center()).length() < 1.5,
        "{clicked:?} is not the centre {:?}",
        fitted.center()
    );
}

#[test]
fn colon_starts_emoji_autocomplete_in_the_composer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);

    frame_with(&mut app, &ctx, vec![egui::Event::Text(":".into())]);
    render(&mut app, &ctx);

    assert_eq!(app.composer, ":");
    assert_eq!(app.emoji_start, Some(0));
    assert_eq!(app.picker, None);
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
}

#[test]
fn emoji_autocomplete_selects_with_the_keyboard() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);

    frame_with(&mut app, &ctx, vec![egui::Event::Text(":".into())]);
    frame_with(&mut app, &ctx, vec![egui::Event::Text("gri".into())]);
    render(&mut app, &ctx);
    assert_eq!(app.composer, ":gri");
    assert_eq!(app.emoji_selected, 0, "a new query selects its first match");
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
    );
    assert_eq!(app.emoji_selected, 1);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);

    assert!(!app.composer.is_empty() && !app.composer.contains(':'));
    assert!(app.emoji_start.is_none());
    assert_eq!(app.picker, None);
    assert_eq!(app.settings.recent_emoji.first(), Some(&app.composer));
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
}

#[test]
fn enter_keeps_its_normal_behavior_when_no_emoji_matches() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);

    frame_with(&mut app, &ctx, vec![egui::Event::Text(":".into())]);
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::Text("notarealemojiquery".into())],
    );
    render(&mut app, &ctx);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );

    assert!(app.composer.is_empty(), "Enter sends the literal text");
    assert!(app.emoji_start.is_none());
}

#[test]
fn escape_dismisses_emoji_autocomplete_without_changing_text() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);

    frame_with(&mut app, &ctx, vec![egui::Event::Text(":".into())]);
    frame_with(&mut app, &ctx, vec![egui::Event::Text("gri".into())]);
    render(&mut app, &ctx);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);

    assert_eq!(app.composer, ":gri");
    assert!(app.emoji_start.is_none());
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
}

#[test]
fn space_ends_emoji_autocomplete_as_literal_text() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);

    frame_with(&mut app, &ctx, vec![egui::Event::Text(":".into())]);
    frame_with(&mut app, &ctx, vec![egui::Event::Text("gri".into())]);
    frame_with(&mut app, &ctx, vec![egui::Event::Text(" ".into())]);

    assert_eq!(app.composer, ":gri ");
    assert!(app.emoji_start.is_none());
}

#[test]
fn configured_send_shortcut_bypasses_emoji_autocomplete() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.settings.enter_sends = false;
    app.attach(&ctx);
    render(&mut app, &ctx);

    frame_with(&mut app, &ctx, vec![egui::Event::Text(":".into())]);
    frame_with(&mut app, &ctx, vec![egui::Event::Text("gri".into())]);
    render(&mut app, &ctx);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::COMMAND)],
    );

    assert!(app.composer.is_empty(), "Ctrl+Enter still sends");
    assert!(app.emoji_start.is_none());
}

#[test]
fn escape_returns_from_search_to_the_composer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);

    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::K, egui::Modifiers::COMMAND)],
    );
    render(&mut app, &ctx);
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("chat-search"))));

    frame_with(&mut app, &ctx, vec![egui::Event::Text("ada".into())]);
    assert_eq!(app.search, "ada");
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);

    assert!(app.search.is_empty());
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
}

#[test]
fn arrows_pick_a_chat_search_result_and_enter_opens_it_for_typing() {
    let mut app = app();
    let mut first = Chat::new(
        "491700009001@s.whatsapp.net".into(),
        "Forsaken Alpha".into(),
    );
    first.last_activity = 2_000_000_000;
    let mut second = Chat::new("491700009002@s.whatsapp.net".into(), "Forsaken Beta".into());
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
    frame_with(&mut app, &ctx, vec![egui::Event::Text("Forsaken".into())]);
    assert_eq!(app.search, "Forsaken");

    let matches: Vec<_> = app
        .visible_chats()
        .into_iter()
        .map(|chat| chat.id.clone())
        .collect();
    assert_eq!(matches.len(), 2, "only the two fixtures match");
    // Shift+↓ keeps selecting text in the field.
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::ArrowDown, egui::Modifiers::SHIFT)],
    );
    assert_eq!(app.search_selected, None);

    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
    );
    assert_eq!(app.search_selected.as_ref(), matches.first());
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
    );
    assert_eq!(app.search_selected.as_ref(), matches.get(1));

    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);

    assert_eq!(app.open_chat.as_ref(), matches.get(1));
    assert!(app.search.is_empty());
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
}

#[test]
fn at_sign_selects_a_group_member_without_leaving_the_composer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.actions
        .push(crate::model::Action::OpenChat(SAMPLES[1].id.into()));
    render(&mut app, &ctx);

    frame_with(&mut app, &ctx, vec![egui::Event::Text("@".into())]);
    frame_with(&mut app, &ctx, vec![egui::Event::Text("mi".into())]);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );

    assert_eq!(app.composer, "@Mira ");
    assert!(app.mention_start.is_none());
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
}

#[test]
fn right_click_anywhere_on_a_message_opens_its_menu() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    let chat = sample_ids()[0].to_owned();
    // Test right-click through an inner link-preview response.
    let id = crate::ui::conversation::bubble_id(&chat, "ada-link");
    let rect = ctx
        .read_response(id)
        .expect("the link message is on screen")
        .rect;
    let on_card = rect.left_top() + egui::vec2(rect.width() / 2.0, 40.0);
    let button = |pressed| egui::Event::PointerButton {
        pos: on_card,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(on_card), button(true)],
    );
    frame_with(&mut app, &ctx, vec![button(false)]);
    let popup = id.with("popup");
    assert!(
        egui::Popup::is_id_open(&ctx, popup),
        "a right-click on the preview card opens the message menu"
    );
    render(&mut app, &ctx);
    assert!(egui::Popup::is_id_open(&ctx, popup), "and it stays open");
}

/// #240: a right-click in the empty strip beside a bubble opens that
/// message's menu, on either side of the chat.
#[test]
fn right_click_beside_a_message_opens_its_menu() {
    let chat = sample_ids()[0].to_owned();
    for (message, own) in [("ada-voice", false), ("ada-doc", true)] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        for _ in 0..3 {
            render(&mut app, &ctx);
        }
        let id = crate::ui::conversation::bubble_id(&chat, message);
        let rect = ctx
            .data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
            .unwrap_or_else(|| panic!("{message} is on screen"));
        let beside = if own {
            egui::pos2(rect.left() - 60.0, rect.center().y)
        } else {
            egui::pos2(rect.right() + 60.0, rect.center().y)
        };
        let button = |pressed| egui::Event::PointerButton {
            pos: beside,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(beside), button(true)],
        );
        frame_with(&mut app, &ctx, vec![button(false)]);
        render(&mut app, &ctx);
        assert!(
            egui::Popup::is_id_open(&ctx, id.with("popup")),
            "a right-click beside {message} opens its menu"
        );
    }
}

#[test]
fn ctrl_click_selects_messages_and_shift_click_takes_the_ones_between() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    let chat = sample_ids()[0].to_owned();
    // A click in the bubble's margin, beside its time: the text and
    // media inside take clicks for themselves.
    let click = |app: &mut App, message: &str, modifiers: egui::Modifiers| {
        let id = crate::ui::conversation::bubble_id(&chat, message);
        let rect = ctx
            .data(|data| data.get_temp::<egui::Rect>(id.with("rect")))
            .unwrap_or_else(|| panic!("{message} is on screen"));
        let pos = rect.right_bottom() - egui::vec2(5.0, 2.0);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame_with(
            app,
            &ctx,
            vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::PointerMoved(pos),
                button(true),
            ],
        );
        frame_with(app, &ctx, vec![button(false)]);
        frame_with(
            app,
            &ctx,
            vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
        );
    };
    let selected = |app: &App| app.selection.as_ref().map(|(_, ids)| ids.clone());
    click(&mut app, "ada-doc", egui::Modifiers::NONE);
    assert_eq!(selected(&app), None, "a plain click selects nothing");
    click(&mut app, "ada-doc", egui::Modifiers::COMMAND);
    assert_eq!(selected(&app), Some(vec!["ada-doc".to_owned()]));
    click(&mut app, "ada-reply", egui::Modifiers::SHIFT);
    assert_eq!(
        selected(&app),
        Some(
            ["ada-doc", "ada-voice", "you-voice", "ada-reply"]
                .map(str::to_owned)
                .to_vec()
        ),
        "Shift-click takes every message between"
    );
    click(&mut app, "ada-voice", egui::Modifiers::NONE);
    assert_eq!(
        selected(&app),
        Some(
            ["ada-doc", "you-voice", "ada-reply"]
                .map(str::to_owned)
                .to_vec()
        ),
        "a click while selecting leaves one out"
    );
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    frame_with(&mut app, &ctx, Vec::new());
    assert_eq!(selected(&app), None, "Escape ends the selection");
    assert_eq!(app.open_chat, Some(chat), "and leaves the chat open");
}

/// #246: while selecting, a drag over messages sweeps them into the
/// selection, text included, and dragging back leaves rows out again.
#[test]
fn a_drag_while_selecting_sweeps_messages_over_their_text() {
    let (mut app, ctx, chat) = sweep_chat(8);
    app.actions
        .push(crate::model::Action::SelectMessage("m001".into()));
    render(&mut app, &ctx);
    let body = |id: &str| drawn_rect(&ctx, &chat, id, "body").center();
    let (from, via, to) = (body("m003"), body("m004"), body("m005"));
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(from), primary(from, true)],
    );
    for pos in [via, to, to] {
        frame_with(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)]);
    }
    assert_eq!(
        selected_ids(&app),
        ["m001", "m003", "m004", "m005"],
        "the sweep adds every row from the press to the pointer"
    );
    assert!(!text_selected(&ctx), "the drag swept messages, not text");
    // Back over the row it began on: the rows passed again drop out.
    for _ in 0..2 {
        frame_with(&mut app, &ctx, vec![egui::Event::PointerMoved(from)]);
    }
    assert_eq!(selected_ids(&app), ["m001", "m003"]);
    frame_with(&mut app, &ctx, vec![egui::Event::PointerMoved(via)]);
    frame_with(&mut app, &ctx, vec![primary(via, false)]);
    render(&mut app, &ctx);
    assert_eq!(selected_ids(&app), ["m001", "m003", "m004"]);
    assert!(app.sweep.is_none(), "releasing ends the sweep");
    // Moving without the button does not sweep further.
    frame_with(&mut app, &ctx, vec![egui::Event::PointerMoved(to)]);
    render(&mut app, &ctx);
    assert_eq!(selected_ids(&app), ["m001", "m003", "m004"]);
    // A click still toggles, and Shift-click still takes a range.
    let click = |app: &mut App, pos: egui::Pos2, modifiers: egui::Modifiers| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame_with(
            app,
            &ctx,
            vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::PointerMoved(pos),
                button(true),
            ],
        );
        frame_with(app, &ctx, vec![button(false)]);
        frame_with(
            app,
            &ctx,
            vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
        );
        render(app, &ctx);
    };
    click(&mut app, body("m003"), egui::Modifiers::NONE);
    assert_eq!(selected_ids(&app), ["m001", "m004"]);
    click(&mut app, body("m006"), egui::Modifiers::SHIFT);
    // From the message clicked last, as before.
    assert_eq!(selected_ids(&app), ["m001", "m003", "m004", "m005", "m006"]);
}

/// #246: outside selection mode, a drag that starts beside the bubbles,
/// off the text, starts selecting and sweeps the messages it passes. A
/// drag over the text still selects the text.
#[test]
fn a_drag_beside_the_bubbles_starts_selecting_messages() {
    let (mut app, ctx, chat) = sweep_chat(8);
    // Over the text, a drag selects text as before.
    let text = drawn_rect(&ctx, &chat, "m002", "body");
    let (start, end) = (
        egui::pos2(text.left() + 2.0, text.center().y),
        text.center(),
    );
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(start), primary(start, true)],
    );
    frame_with(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    frame_with(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    frame_with(&mut app, &ctx, vec![primary(end, false)]);
    assert!(text_selected(&ctx), "the drag over the text selects text");
    assert!(app.selection.is_none(), "and no messages");
    render(&mut app, &ctx);
    // Beside the bubbles, it sweeps messages instead.
    let from = beside(&ctx, &chat, "m003", false);
    let to = beside(&ctx, &chat, "m005", false);
    let via = beside(&ctx, &chat, "m004", true);
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(from), primary(from, true)],
    );
    for pos in [via, to, to] {
        frame_with(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)]);
    }
    frame_with(&mut app, &ctx, vec![primary(to, false)]);
    render(&mut app, &ctx);
    assert_eq!(selected_ids(&app), ["m003", "m004", "m005"]);
    assert!(app.sweep.is_none());
    // A click beside a bubble in selection mode still toggles it.
    let pos = beside(&ctx, &chat, "m004", true);
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(pos), primary(pos, true)],
    );
    frame_with(&mut app, &ctx, vec![primary(pos, false)]);
    render(&mut app, &ctx);
    assert_eq!(selected_ids(&app), ["m003", "m005"]);
}
