use super::*;

#[test]
pub(super) fn main_tab_cycle_tracks_hidden_and_read_only_controls() {
    use crate::ui::focus::Stop;
    for page in [
        "nosidebar",
        "rail",
        "empty",
        "channel",
        "search",
        "chat",
        "chat-search",
    ] {
        let mut app = app();
        apply_flags(&mut app, Some(page));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let controls = crate::ui::focus::stops(&ctx);
        assert!(!controls.is_empty());
        assert_eq!(
            controls.iter().any(|(stop, _)| *stop == Stop::Composer),
            !matches!(page, "empty" | "channel")
        );
        assert_eq!(
            controls
                .iter()
                .filter(|(stop, _)| *stop == Stop::Sidebar)
                .count(),
            1,
            "{page}: one button hides or shows the list"
        );
        if page == "nosidebar" {
            assert_eq!(
                controls.iter().map(|(stop, _)| *stop).collect::<Vec<_>>(),
                [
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
                    Stop::Sidebar
                ]
            );
        }
        for backwards in [false, true] {
            ctx.memory_mut(|memory| memory.request_focus(controls[0].1));
            for step in 1..=controls.len() {
                let modifiers = if backwards {
                    egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::NONE
                };
                frame_sized(&mut app, &ctx, 780.0, vec![key(egui::Key::Tab, modifiers)]);
                let index = if backwards {
                    (controls.len() - step % controls.len()) % controls.len()
                } else {
                    step % controls.len()
                };
                assert_eq!(
                    ctx.memory(|memory| memory.focused()),
                    Some(controls[index].1),
                    "{page}, step {step}"
                );
            }
        }
    }
}

#[test]
pub(super) fn dialogs_keep_local_navigation_and_single_focus_borders() {
    for page in [
        "locked-setup",
        "poll-create",
        "new-chat",
        "new-group",
        "new-group-name",
        "location",
    ] {
        let mut app = app();
        apply_flags(&mut app, Some(page));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        // Let the dialog's opening opacity animation finish.
        for _ in 0..8 {
            render(&mut app, &ctx);
        }
        for _ in 0..8 {
            frame_sized(&mut app, &ctx, 780.0, tab());
            // egui's local order transfers focus at the end of a pass,
            // then reveals off-screen dialog rows on subsequent frames.
            render(&mut app, &ctx);
            let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
            if let Some(id) = ctx.memory(|memory| memory.focused()) {
                assert!(
                    ctx.read_response(id).unwrap().layer_id.order >= egui::Order::Foreground,
                    "{page}: focus stays in the dialog"
                );
                assert_single_focus_border(&app, &ctx, &shapes);
            }
        }
    }
}

#[test]
pub(super) fn tab_still_completes_emoji_and_mentions_before_leaving_the_input() {
    for page in ["emoji-complete", "mention"] {
        let mut app = app();
        apply_flags(&mut app, Some(page));
        let before = app.composer.clone();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        frame_sized(&mut app, &ctx, 780.0, tab());
        render(&mut app, &ctx);
        assert_ne!(app.composer, before);
        assert!(app.emoji_start.is_none());
        assert!(app.mention_start.is_none());
        assert_eq!(focused_stop(&ctx), Some(crate::ui::focus::Stop::Composer));
    }
}

#[test]
pub(super) fn question_mark_opens_help_but_never_steals_it_from_text_fields() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let input = egui::Id::new("composer-text");
    ctx.memory_mut(|memory| memory.request_focus(input));
    frame_sized(&mut app, &ctx, 780.0, Vec::new());
    let events = || {
        vec![
            egui::Event::Key {
                key: egui::Key::Questionmark,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            },
            egui::Event::Text("?".into()),
        ]
    };
    frame_sized(&mut app, &ctx, 780.0, events());
    assert_eq!(app.composer, "?");
    assert!(app.dialog.is_none());
    ctx.memory_mut(|memory| memory.surrender_focus(input));
    frame_sized(&mut app, &ctx, 780.0, Vec::new());
    frame_sized(&mut app, &ctx, 780.0, events());
    assert_eq!(app.dialog, Some(crate::model::Dialog::Shortcuts));
}

#[test]
pub(super) fn sending_text_closes_the_emoji_picker() {
    for enter_sends in [true, false] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.settings.enter_sends = enter_sends;
        app.attach(&ctx);
        app.backend.record_demo_commands();
        apply_flags(&mut app, Some("picker"));
        render(&mut app, &ctx);
        app.actions
            .push(crate::model::Action::InsertEmoji("😀".into()));
        render(&mut app, &ctx);
        render(&mut app, &ctx);
        assert_eq!(app.picker, Some(crate::model::PickerTab::Emoji));
        assert_eq!(app.composer, "😀");

        frame_with(
            &mut app,
            &ctx,
            vec![key(
                egui::Key::Enter,
                if enter_sends {
                    egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::NONE
                },
            )],
        );
        assert_eq!(app.composer, "😀\n");
        assert_eq!(app.picker, Some(crate::model::PickerTab::Emoji));
        assert!(
            !app.backend
                .take_demo_commands()
                .iter()
                .any(|command| { matches!(command, crate::backend::Command::SendText { .. }) })
        );

        frame_with(
            &mut app,
            &ctx,
            vec![key(
                egui::Key::Enter,
                if enter_sends {
                    egui::Modifiers::NONE
                } else {
                    egui::Modifiers::COMMAND
                },
            )],
        );
        assert!(app.composer.is_empty(), "the message was dispatched");
        assert!(app.backend.take_demo_commands().iter().any(|command| {
            matches!(command, crate::backend::Command::SendText { text, .. } if text == "😀")
        }));
        assert!(app.picker.is_none(), "sending closes the emoji picker");
    }
}

/// Sending from the emoji picker's Recent row leaves the row in its
/// order until the picker opens again, so the same emoji can be sent
/// twice from where it was (#294).
#[test]
pub(super) fn recent_emoji_keep_their_order_while_the_picker_is_open() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.settings.recent_emoji = vec!["😀".into(), "❤️".into()];
    apply_flags(&mut app, Some("picker"));
    render(&mut app, &ctx);
    assert_eq!(app.picker_recent, Some(vec!["😀".into(), "❤️".into()]));
    app.actions
        .push(crate::model::Action::InsertEmoji("❤️".into()));
    render(&mut app, &ctx);
    assert_eq!(app.settings.recent_emoji[0], "❤️", "remembered at once");
    assert_eq!(
        app.picker_recent,
        Some(vec!["😀".into(), "❤️".into()]),
        "shown as it was"
    );
    app.picker = None;
    render(&mut app, &ctx);
    assert_eq!(app.picker_recent, None);
    apply_flags(&mut app, Some("picker"));
    render(&mut app, &ctx);
    assert_eq!(
        app.picker_recent.as_ref().map(|recent| recent[0].as_str()),
        Some("❤️")
    );
}

/// The About dialog shows the mark the app ships, rendered at its pixel
/// size from the packaged SVG, not a disc drawn in the theme's colours.
#[test]
pub(super) fn about_shows_the_shipped_mark() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.dialog = Some(crate::model::Dialog::About);
    render(&mut app, &ctx);
    let texture = ctx
        .data_mut(|data| {
            data.get_temp::<egui::TextureHandle>(egui::Id::new(("whatsappbro-mark", 44_usize)))
        })
        .expect("the mark was drawn at 44 pixels");
    assert_eq!(texture.size(), [44, 44]);
}

/// The shortcuts dialog stays inside the window: two columns where the
/// window is wide enough, and a list that scrolls where it is too short.
#[test]
pub(super) fn the_shortcuts_dialog_fits_the_window() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.dialog = Some(crate::model::Dialog::Shortcuts);
    for size in [
        [1180.0, 780.0],
        [1600.0, 1000.0],
        [760.0, 560.0],
        [420.0, 380.0],
    ] {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::from(size));
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            });
            output.textures_delta.clear();
        }
        let dialog = ctx
            .memory(|memory| memory.area_rect(egui::Id::new("dialog")))
            .expect("the dialog is open");
        assert!(
            screen.shrink(8.0).contains_rect(dialog),
            "{size:?}: {dialog:?}"
        );
    }
}

/// The profile picture in the chat-list header is the first control Tab
/// reaches outside macOS. Registered as hover first and made clickable
/// afterwards, it dropped focus on every frame and Tab went nowhere.
#[test]
pub(super) fn a_clickable_avatar_keeps_keyboard_focus() {
    let ctx = egui::Context::default();
    crate::theme::install(&ctx);
    let palette = crate::theme::Palette::dark();
    let mut id = None;
    for _ in 0..3 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let response = crate::ui::widgets::clickable_avatar(
                ui,
                &palette,
                "Fixture",
                "1@s.whatsapp.net",
                34.0,
                None,
                "Your profile and settings",
            );
            if id.is_none() {
                response.request_focus();
                id = Some(response.id);
            }
        });
        output.textures_delta.clear();
    }
    assert_eq!(ctx.memory(|memory| memory.focused()), id);
}

/// egui does not scroll to focus by itself; Tab must not lead the focus
/// out of sight in a long page.
#[test]
pub(super) fn tab_scrolls_the_focused_control_into_view() {
    let mut app = app();
    apply_flags(&mut app, Some("settings"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let height = 420.0;
    for _ in 0..3 {
        frame_sized(&mut app, &ctx, height, Vec::new());
    }
    // The chat list only lays out rows it shows.
    let row = |ctx: &egui::Context, id: &str| {
        ctx.data(|data| data.get_temp::<egui::Rect>(crate::ui::chats::chat_row_id(id)))
    };
    let ids: Vec<String> = app.chats.iter().map(|chat| chat.id.clone()).collect();
    let hidden: Vec<&String> = ids
        .iter()
        .filter(|id| row(&ctx, id).is_none_or(|rect| rect.top() >= height))
        .collect();
    assert!(
        !hidden.is_empty(),
        "the window is short enough to hide rows"
    );
    let mut reached_hidden = false;
    for _ in 0..30 {
        frame_sized(&mut app, &ctx, height, tab());
        // egui moves focus at the end of the Tab frame; the next frame
        // scrolls, and egui asks for the frames that show the result.
        for _ in 0..3 {
            frame_sized(&mut app, &ctx, height, Vec::new());
        }
        let Some(focused) = ctx
            .memory(|memory| memory.focused())
            .and_then(|id| ctx.read_response(id))
        else {
            continue;
        };
        assert_eq!(
            focused.interact_rect, focused.rect,
            "the focused control is fully visible"
        );
        reached_hidden |= hidden
            .iter()
            .any(|id| row(&ctx, id).is_some_and(|rect| rect == focused.rect));
    }
    assert!(reached_hidden, "Tab reached chats that were out of view");
}

/// The same with the list hidden, at the window's least height: the
/// chats' avatars scroll between the rail's groups, and the macOS layout,
/// which starts the rail under the traffic lights, leaves them least.
#[test]
pub(super) fn tab_scrolls_a_focused_collapsed_avatar_into_view() {
    for macos in [false, true] {
        let mut app = app();
        apply_flags(&mut app, Some("settings,rail"));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        if macos {
            crate::theme::preview_macos(&ctx);
        }
        // `main`'s least window height.
        let height = 300.0;
        for _ in 0..3 {
            frame_sized(&mut app, &ctx, height, Vec::new());
        }
        let avatar = |ctx: &egui::Context, id: &str| {
            ctx.data(|data| data.get_temp::<egui::Rect>(crate::ui::chats::compact_chat_id(id)))
        };
        let ids: Vec<String> = app.chats.iter().map(|chat| chat.id.clone()).collect();
        let hidden: Vec<&String> = ids
            .iter()
            .filter(|id| avatar(&ctx, id).is_none_or(|rect| rect.top() >= height))
            .collect();
        assert!(
            !hidden.is_empty(),
            "{macos}: the window is short enough to hide avatars"
        );
        let mut reached_hidden = false;
        for _ in 0..40 {
            frame_sized(&mut app, &ctx, height, tab());
            for _ in 0..3 {
                frame_sized(&mut app, &ctx, height, Vec::new());
            }
            let Some(focused) = ctx
                .memory(|memory| memory.focused())
                .and_then(|id| ctx.read_response(id))
            else {
                continue;
            };
            // Settings has its own scrolling; only the rail is under test.
            if !ids
                .iter()
                .any(|id| avatar(&ctx, id).is_some_and(|rect| rect == focused.rect))
            {
                continue;
            }
            assert_eq!(
                focused.interact_rect, focused.rect,
                "{macos}: the focused avatar is fully visible"
            );
            assert!(
                focused.rect.bottom() <= height,
                "{macos}: inside the window: {:?}",
                focused.rect
            );
            reached_hidden |= hidden
                .iter()
                .any(|id| avatar(&ctx, id).is_some_and(|rect| rect == focused.rect));
        }
        assert!(
            reached_hidden,
            "{macos}: Tab reached avatars that were out of view"
        );
    }
}

/// Records the images the UI asks for, answering at once so a frame can be
/// inspected without waiting on a decoding thread.
pub(super) struct CountingImages(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl egui::load::ImageLoader for CountingImages {
    fn id(&self) -> &str {
        "whatsappbro::demo::tests::CountingImages"
    }

    fn load(
        &self,
        _ctx: &egui::Context,
        uri: &str,
        _size_hint: egui::load::SizeHint,
    ) -> egui::load::ImageLoadResult {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(uri.to_owned());
        Ok(egui::load::ImagePoll::Ready {
            image: std::sync::Arc::new(egui::ColorImage::filled(
                [900, 1200],
                egui::Color32::from_rgb(20, 40, 60),
            )),
        })
    }

    fn forget(&self, _uri: &str) {}

    fn forget_all(&self) {}

    fn byte_size(&self) -> usize {
        0
    }
}

#[test]
pub(super) fn pictures_out_of_view_are_not_decoded() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let loads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    ctx.add_image_loader(std::sync::Arc::new(CountingImages(std::sync::Arc::clone(
        &loads,
    ))));

    // Far more picture rows than the window holds, each with its own path
    // so every row would ask for an image of its own.
    let chat = app.chats[0].id.clone();
    app.open_chat = Some(chat.clone());
    let rows: Vec<Message> = (0..40)
        .map(|index| {
            let mut media = media("image/jpeg", 1_000, Some(900), Some(1200));
            media.path = Some(std::path::PathBuf::from(format!(
                "/nonexistent/demo-picture-{index}.jpg"
            )));
            message(
                &chat,
                &format!("picture-{index}"),
                false,
                1_700_000_000 + index,
                Content::Image {
                    motion: None,
                    // A caption keeps each on a row of its own, not in
                    // one album with the others.
                    caption: Some("Picture".into()),
                    media,
                },
            )
        })
        .collect();
    app.conversations.entry(chat).or_default().messages = rows;

    render(&mut app, &ctx);

    let asked = loads
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .filter(|uri| uri.contains("demo-picture-"))
        .count();
    assert!(
        asked < 15,
        "only the rows on screen should be decoded, {asked} of 40 were"
    );
}

#[test]
pub(super) fn video_posters_out_of_view_are_not_registered() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);

    let chat = app.chats[0].id.clone();
    app.open_chat = Some(chat.clone());
    let id = |index: usize| format!("poster-{index}");
    let rows: Vec<Message> = (0..40)
        .map(|index| {
            let mut row = message(
                &chat,
                &id(index),
                false,
                1_700_000_000 + index as i64,
                Content::Video {
                    caption: None,
                    media: media("video/mp4", 820_000, Some(1280), Some(720)),
                    seconds: Some(5),
                    gif: false,
                    note: false,
                },
            );
            row.thumbnail = Some(sample_thumbnail(index as u32));
            row
        })
        .collect();
    app.conversations.entry(chat.clone()).or_default().messages = rows;

    render(&mut app, &ctx);

    // Registering a poster decodes it, so only the rows on screen may have
    // done so, and at least one of them must have. Note that
    // `reduce_texture_memory` drops the raw bytes once the texture is
    // uploaded, so check both pending bytes and uploaded textures.
    let key: String = chat.chars().filter(char::is_ascii_alphanumeric).collect();
    let registered = (0..40)
        .filter(|index| {
            let uri = format!("bytes://thumb-{key}-{}", id(*index));
            ctx.try_load_bytes(&uri).is_ok()
                || ctx
                    .try_load_texture(
                        &uri,
                        egui::TextureOptions::default(),
                        egui::SizeHint::default(),
                    )
                    .is_ok()
        })
        .count();
    assert!(
        (1..15).contains(&registered),
        "only the rows on screen should register a poster, {registered} of 40 did"
    );
}

/// A video sent before WhatsappBro made thumbnails has none. With its file
/// here it still shows as a video; only without either is it a file card.
#[test]
pub(super) fn a_video_without_a_thumbnail_shows_from_its_file() {
    fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
            _ => {}
        }
    }
    let drawn = |app: &mut App, ctx: &egui::Context| {
        let mut shapes = Vec::new();
        for _ in 0..3 {
            shapes = frame_sized(app, ctx, 780.0, Vec::new());
        }
        let mut drawn = Vec::new();
        for clipped in &shapes {
            texts(&clipped.shape, &mut drawn);
        }
        drawn
    };
    let mut app = app();
    apply_flags(&mut app, Some("video"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = SAMPLES[0].id;
    let rows = &mut app.conversations.get_mut(chat).unwrap().messages;
    rows.retain(|row| row.id == "demo-video");
    rows[0].thumbnail = None;
    let card = |drawn: &[String]| drawn.iter().any(|text| text == "Video");
    assert!(
        !card(&drawn(&mut app, &ctx)),
        "a video with its file here is not a file card"
    );

    let rows = &mut app.conversations.get_mut(chat).unwrap().messages;
    if let Content::Video { media, .. } = &mut rows[0].content {
        media.path = None;
    }
    assert!(
        card(&drawn(&mut app, &ctx)),
        "without a thumbnail or a file it is a card to download"
    );
}

#[test]
pub(super) fn sidebar_can_be_hidden_and_the_composer_sends() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.actions.push(crate::model::Action::ToggleSidebar);
    render(&mut app, &ctx);
    assert!(!app.sidebar_visible);
    app.composer = "hello".into();
    app.actions.push(crate::model::Action::SendText {
        chat: sample_ids()[0].into(),
        text: "hello".into(),
        quoting: None,
    });
    render(&mut app, &ctx);
    assert!(app.reply_to.is_none());
}

/// Where the chat list's right edge is: the first chat row spans the
/// list's width.
pub(super) fn chat_list_right(ctx: &egui::Context) -> f32 {
    ctx.data(|data| data.get_temp::<egui::Rect>(crate::ui::chats::chat_row_id(sample_ids()[0])))
        .expect("the first chat is listed")
        .right()
}

/// Drags from `from` through each x in `path` at one height, returning
/// the chat list's right edge after every step, and releases.
pub(super) fn drag_list_edge(app: &mut App, ctx: &egui::Context, from: f32, path: &[f32]) -> Vec<f32> {
    let y = 400.0;
    let press = |x: f32, pressed| egui::Event::PointerButton {
        pos: egui::pos2(x, y),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        app,
        ctx,
        vec![egui::Event::PointerMoved(egui::pos2(from, y))],
    );
    frame_with(app, ctx, vec![press(from, true)]);
    let mut edges = Vec::new();
    for &x in path {
        frame_with(app, ctx, vec![egui::Event::PointerMoved(egui::pos2(x, y))]);
        edges.push(chat_list_right(ctx));
    }
    let last = path.last().copied().unwrap_or(from);
    frame_with(app, ctx, vec![press(last, false)]);
    render(app, ctx);
    edges
}

/// #239: a chat list dragged out past its widest follows the pointer
/// back in the same drag, instead of sticking at its widest.
#[test]
pub(super) fn the_chat_list_shrinks_back_from_its_widest() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let edge = chat_list_right(&ctx);
    let out = (1..=30).map(|step| edge + 10.0 * step as f32);
    let back = (1..=40).map(|step| edge + 300.0 - 5.0 * step as f32);
    let path: Vec<f32> = out.chain(back).collect();
    let edges = drag_list_edge(&mut app, &ctx, edge, &path);
    let end = *path.last().expect("a path");
    assert!(
        (chat_list_right(&ctx) - end).abs() < 12.0,
        "the list stopped at {} with the pointer at {end}: {edges:?}",
        chat_list_right(&ctx)
    );
}

/// #239: a drag to the left, taken on the conversation's side of the
/// list's edge, narrows the list and never widens it.
#[test]
pub(super) fn dragging_the_chat_list_edge_left_never_widens_it() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let start = chat_list_right(&ctx) + 2.0;
    let path: Vec<f32> = (1..=6).map(|step| start - 5.0 * step as f32).collect();
    let edges = drag_list_edge(&mut app, &ctx, start, &path);
    assert!(
        edges.iter().all(|&edge| edge < start),
        "dragging left widened the list: {edges:?}"
    );
    assert!(
        (chat_list_right(&ctx) - (start - 30.0)).abs() < 12.0,
        "the list stopped at {} instead of {}: {edges:?}",
        chat_list_right(&ctx),
        start - 30.0
    );
}

#[cfg(test)]
pub(super) mod wallpaper_tests {
    use super::{app, render};
    use super::samples::*;
pub(super) use super::*;
    use crate::settings::WallpaperColor;
    use egui::epaint::{ClippedShape, Shape};

    fn shapes(app: &mut App, ctx: &egui::Context) -> Vec<Shape> {
        render(app, ctx);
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
        let mut flat = Vec::new();
        fn flatten(shape: Shape, into: &mut Vec<Shape>) {
            match shape {
                Shape::Vec(shapes) => shapes.into_iter().for_each(|shape| flatten(shape, into)),
                shape => into.push(shape),
            }
        }
        for ClippedShape { shape, .. } in output.shapes {
            flatten(shape, &mut flat);
        }
        flat
    }

    /// Where meshes with this texture were painted.
    fn textured(shapes: &[Shape], texture: egui::TextureId) -> Vec<egui::Rect> {
        shapes
            .iter()
            .filter_map(|shape| match shape {
                Shape::Mesh(mesh) if mesh.texture_id == texture => Some(mesh.calc_bounds()),
                _ => None,
            })
            .collect()
    }

    /// Where rectangles of this colour were filled.
    fn filled(shapes: &[Shape], color: egui::Color32) -> Vec<egui::Rect> {
        shapes
            .iter()
            .filter_map(|shape| match shape {
                Shape::Rect(rect) if rect.fill == color => Some(rect.rect),
                _ => None,
            })
            .collect()
    }

    /// The default Theme wallpaper is the palette's chat colour, in the chat,
    /// the preview, and its swatch, and follows a theme switch at once.
    #[test]
    fn the_theme_wallpaper_follows_the_palette() {
        let mut app = app();
        apply_flags(&mut app, Some("theme=Nord.json"));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        assert_eq!(app.settings.dark_wallpaper_color, WallpaperColor::Theme);
        assert!(app.current_chat().is_some(), "the sample opens a chat");
        let nord = app.palette.chat;
        assert_ne!(nord, crate::theme::Palette::dark().chat);
        let chat = shapes(&mut app, &ctx);
        assert!(
            filled(&chat, nord)
                .iter()
                .any(|rect| rect.width() > 600.0 && rect.height() > 600.0),
            "the conversation is filled with the theme's chat colour"
        );
        let (_, doodles) = crate::wallpaper::texture_ids(&ctx);
        assert!(!textured(&chat, doodles).is_empty(), "doodles draw over it");

        app.page = Page::Wallpaper;
        let page = shapes(&mut app, &ctx);
        let fills = filled(&page, nord);
        assert!(
            fills
                .iter()
                .any(|rect| rect.width() > 300.0 && rect.height() > 600.0),
            "the preview shows the theme's chat colour"
        );
        assert!(
            fills.iter().any(|rect| (rect.width() - 80.0).abs() < 1.0),
            "the Theme swatch shows it too"
        );

        // Switching to a light theme recolours the preview with no new choice.
        apply_flags(&mut app, Some("theme=Rose Pine Dawn.json"));
        render(&mut app, &ctx);
        assert!(!app.palette.dark);
        let dawn = app.palette.chat;
        assert_eq!(app.settings.wallpaper_color, WallpaperColor::Theme);
        let page = shapes(&mut app, &ctx);
        assert!(
            filled(&page, dawn)
                .iter()
                .any(|rect| rect.width() > 300.0 && rect.height() > 600.0)
        );
    }

    /// An image covers the chat and the preview in place of colour and
    /// doodles, in light and dark mode, until it is removed.
    #[test]
    fn a_wallpaper_image_replaces_colour_and_doodles() {
        let mut app = app();
        apply_flags(&mut app, Some("wallpaper,wallpaper-image"));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let page = shapes(&mut app, &ctx);
        let (image, doodles) = crate::wallpaper::texture_ids(&ctx);
        let image = image.expect("the image is uploaded");
        let previews = textured(&page, image);
        assert_eq!(previews.len(), 1, "one image fills the preview");
        assert!(previews[0].width() > 300.0 && previews[0].height() > 600.0);
        assert!(textured(&page, doodles).is_empty(), "no doodles over it");

        app.page = Page::Chats;
        let chat = shapes(&mut app, &ctx);
        assert_eq!(
            crate::wallpaper::texture_ids(&ctx).0,
            Some(image),
            "the texture is made once"
        );
        let covers = textured(&chat, image);
        assert_eq!(covers.len(), 1);
        assert!(covers[0].width() > 600.0 && covers[0].height() > 600.0);
        assert!(textured(&chat, doodles).is_empty());

        apply_flags(&mut app, Some("light"));
        let light = shapes(&mut app, &ctx);
        assert!(!app.palette.dark);
        assert_eq!(textured(&light, image).len(), 1, "light mode keeps it");

        app.actions.push(crate::model::Action::RemoveWallpaperImage);
        let chat = shapes(&mut app, &ctx);
        assert!(app.account().settings.wallpaper_image.is_none());
        assert_eq!(crate::wallpaper::texture_ids(&ctx).0, None);
        assert!(textured(&chat, image).is_empty());
        assert!(!textured(&chat, doodles).is_empty(), "the doodles return");
    }
}

#[cfg(test)]
pub(super) mod long_chat_tests {
    use super::app;
    use super::samples::*;
pub(super) use super::*;
    use crate::model::{Action, Content};

    const ROWS: i64 = 1500;

    /// Opens the first sample chat with `ROWS` messages of varied length, far
    /// more than a screen, spread over many days.
    ///
    /// The rows' heights depend on the clock: where the local days start
    /// places the day separators, and the clock format sets each footer's
    /// width and so where a text wraps. The time, zone, and format are fixed
    /// until the returned guard drops, so every run lays out the same rows.
    fn long_chat() -> (App, egui::Context, String, crate::util::fixed_clock::Guard) {
        let clock = crate::util::fixed_clock::set(crate::util::fixed_clock::Clock {
            // 14:00 UTC on Wednesday 11 March 2026.
            now: 1_773_237_600,
            zone: jiff::tz::TimeZone::UTC,
            twelve_hour: false,
        });
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let chat = SAMPLES[0].id.to_owned();
        let conversation = app.conversations.get_mut(&chat).unwrap();
        let template = conversation.messages.last().unwrap().clone();
        conversation.messages.clear();
        for n in 0..ROWS {
            let mut row = template.clone();
            row.id = format!("long-{n}");
            row.from_me = n % 3 == 0;
            row.timestamp = template.timestamp - (ROWS - n) * 3_000;
            // Lengths vary from one line to several, so estimates are off.
            let words = 2 + (n * 7_919 % 70) as usize;
            let body: Vec<&str> = std::iter::repeat_n("lorem", words).collect();
            row.content = Content::text(format!("Row {n} {}", body.join(" ")));
            conversation.messages.push(row);
        }
        // No unread divider: its first placement lays out every row.
        for row in &mut app.chats {
            row.unread = 0;
        }
        app.actions.push(Action::OpenChat(chat.clone()));
        (app, ctx, chat, clock)
    }

    fn frame_output(
        app: &mut App,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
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
    }

    fn frame(
        app: &mut App,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<egui::epaint::ClippedShape> {
        frame_output(app, ctx, events).shapes
    }

    /// A trackpad scroll by `delta` points. Steps under 8 points apply at
    /// once; a larger wheel step would be smoothed over several frames.
    fn wheel(delta: f32) -> Vec<egui::Event> {
        let step = delta / 50.0;
        std::iter::once(egui::Event::PointerMoved(egui::pos2(700.0, 400.0)))
            .chain((0..50).map(|_| egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, step),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            }))
            .collect()
    }

    /// Where each row's text (`Row N ...`) is painted inside its clip rect.
    fn painted_rows(shapes: &[egui::epaint::ClippedShape]) -> std::collections::HashMap<i64, f32> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text)
                    if clipped.clip_rect.contains(text.pos + egui::vec2(1.0, 1.0)) =>
                {
                    let number = text.galley.text().strip_prefix("Row ")?;
                    let number = number.split_whitespace().next()?.parse().ok()?;
                    Some((number, text.pos.y))
                }
                _ => None,
            })
            .collect()
    }

    fn laid_out(ctx: &egui::Context, chat: &str, row: i64) -> bool {
        let id = crate::ui::conversation::bubble_id(chat, &format!("long-{row}")).with("rect");
        ctx.data(|data| data.get_temp::<egui::Rect>(id)).is_some()
    }

    fn selection_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn assert_scroll_inside_content(ctx: &egui::Context, chat: &crate::model::ChatId) {
        let (id, maximum) = ctx
            .data(|data| {
                data.get_temp::<(egui::Id, f32)>(
                    crate::ui::conversation::scroll_metrics_id(chat).with("bounds"),
                )
            })
            .expect("the transcript exposes its measured scroll bounds");
        let state = egui::scroll_area::State::load(ctx, id).unwrap();
        assert!(
            state.offset.y >= 0.0 && state.offset.y <= maximum + 0.5,
            "selection offset {} must stay inside 0..{maximum}",
            state.offset.y
        );
    }

    fn last_layout_count(app: &App, chat: &str) -> usize {
        let measured = &app.conversations[chat].rows;
        let pass = measured.values().filter_map(|row| row.pass).max();
        measured.values().filter(|row| row.pass == pass).count()
    }

    /// Drag through actual text cursors, whose heights and wrapping vary by font.
    fn selection_points(
        shapes: &[egui::epaint::ClippedShape],
        view: egui::Rect,
    ) -> Vec<(i64, egui::Pos2, egui::Pos2)> {
        let mut points: Vec<_> = shapes
            .iter()
            .filter_map(|clipped| {
                let egui::Shape::Text(text) = &clipped.shape else {
                    return None;
                };
                let number = text.galley.text().strip_prefix("Row ")?;
                let number = number.split_whitespace().next()?.parse().ok()?;
                let rect = text.galley.mesh_bounds.translate(text.pos.to_vec2());
                if !view.shrink2(egui::vec2(2.0, 60.0)).contains_rect(rect) {
                    return None;
                }
                let start = text.galley.pos_from_cursor(text.galley.begin()).center();
                let end = text.galley.pos_from_cursor(text.galley.end()).center();
                Some((number, text.pos + start.to_vec2(), text.pos + end.to_vec2()))
            })
            .collect();
        points.sort_by_key(|(number, ..)| *number);
        points
    }

    fn scrolled_selection_chat() -> (App, egui::Context, String, crate::util::fixed_clock::Guard) {
        let (mut app, ctx, chat, clock) = long_chat();
        for row in &mut app.conversations.get_mut(&chat).unwrap().messages {
            if let Content::Text { text, .. } = &mut row.content {
                text.push_str("\nSecond line 🦊 café");
            }
        }
        for _ in 0..4 {
            frame(&mut app, &ctx, Vec::new());
        }
        for _ in 0..12 {
            frame(&mut app, &ctx, wheel(300.0));
        }
        // These tests start from stationary text. End the positioning gesture
        // before choosing cursors: Linux adds a delayed touchpad glide, so a
        // fixed number of idle frames can otherwise capture moving targets.
        app.scrolling.stop();
        for _ in 0..15 {
            frame(&mut app, &ctx, Vec::new());
        }
        (app, ctx, chat, clock)
    }

    #[test]
    fn only_rows_near_the_screen_are_laid_out() {
        let (mut app, ctx, chat, _clock) = long_chat();
        for _ in 0..3 {
            frame(&mut app, &ctx, Vec::new());
        }
        let rows = painted_rows(&frame(&mut app, &ctx, Vec::new()));
        assert!(
            rows.contains_key(&(ROWS - 1)),
            "the newest row is on screen"
        );
        assert!(laid_out(&ctx, &chat, ROWS - 1));
        // The first frame starts at the top, so the oldest rows were laid
        // out once; the middle of the history never was.
        assert!(!laid_out(&ctx, &chat, ROWS / 2), "a far row is skipped");
    }

    /// Dragging visible text must not relayout the entire archive or move the
    /// rows under the pointer. Both drag directions copy the same messages.
    #[test]
    fn selecting_text_in_a_long_chat_keeps_the_view_stable_and_virtualized() {
        for reverse in [false, true] {
            let (mut app, ctx, chat, _clock) = scrolled_selection_chat();
            let view = app.selection_view.lock().unwrap().unwrap();
            let shapes = frame(&mut app, &ctx, Vec::new());
            let before = painted_rows(&shapes);
            let candidates = selection_points(&shapes, view);
            assert!(candidates.len() >= 2, "two complete bodies are visible");
            let (first, start, _) = candidates[0];
            let (last, _, end) = *candidates.last().unwrap();
            let (from, to) = if reverse { (end, start) } else { (start, end) };
            let mut events = vec![
                vec![
                    egui::Event::PointerMoved(from),
                    selection_button(from, true),
                ],
                vec![egui::Event::PointerMoved(to)],
            ];
            events.extend((0..5).map(|_| vec![egui::Event::PointerMoved(to)]));
            events.push(vec![selection_button(to, false)]);
            for events in events {
                let rows = painted_rows(&frame(&mut app, &ctx, events));
                assert_scroll_inside_content(&ctx, &chat);
                assert!(!rows.is_empty(), "selection never scrolls into blank space");
                assert!(
                    (rows[&first] - before[&first]).abs() < 2.0,
                    "a drag inside the view must not move its anchor row"
                );
                let drawn = last_layout_count(&app, &chat);
                assert!(
                    drawn < ROWS as usize / 3,
                    "only the selection and nearby rows need layout, not all {drawn} messages"
                );
            }
            let output = frame_output(&mut app, &ctx, vec![egui::Event::Copy]);
            let copied = output
                .platform_output
                .commands
                .iter()
                .find_map(|command| {
                    if let egui::OutputCommand::CopyText(text) = command {
                        Some(text)
                    } else {
                        None
                    }
                })
                .expect("the selected messages copy");
            assert!(copied.contains(&format!("Row {first} ")), "{copied:?}");
            assert!(copied.contains(&format!("Row {last} ")), "{copied:?}");
            assert!(copied.contains("Second line 🦊 café"), "{copied:?}");
            assert_eq!(copied.matches("Row ").count(), (last - first + 1) as usize);
        }
    }

    /// An off-screen anchor stays copyable while edge scrolling. Clicking
    /// outside the text then releases its pinned rows without closing the chat.
    #[test]
    fn edge_selection_in_a_long_chat_releases_without_blank_overscroll() {
        for down in [false, true] {
            assert_edge_selection_survives_pointer_loss(down);
        }
    }

    fn assert_edge_selection_survives_pointer_loss(down: bool) {
        let (mut app, ctx, chat, _clock) = scrolled_selection_chat();
        let view = app.selection_view.lock().unwrap().unwrap();
        let shapes = frame(&mut app, &ctx, Vec::new());
        let (anchor, start, end) = selection_points(&shapes, view)[0];
        let from = if down { start } else { end };
        let edge = egui::pos2(
            view.center().x,
            if down {
                view.bottom() + 200.0
            } else {
                view.top() - 200.0
            },
        );
        let offset = |ctx: &egui::Context| {
            ctx.data(|data| {
                data.get_temp::<(f32, f32)>(crate::ui::conversation::scroll_metrics_id(&chat))
            })
            .unwrap()
            .0
        };
        let before = offset(&ctx);
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(from),
                selection_button(from, true),
            ],
        );
        for _ in 0..300 {
            let rows = painted_rows(&frame(
                &mut app,
                &ctx,
                vec![egui::Event::PointerMoved(edge), egui::Event::PointerGone],
            ));
            assert!(!rows.is_empty(), "edge selection leaves messages on screen");
            assert_scroll_inside_content(&ctx, &chat);
        }
        assert!(
            if down {
                offset(&ctx) > before + 100.0
            } else {
                offset(&ctx) < before - 100.0
            },
            "the held drag scrolls towards its edge"
        );
        frame(
            &mut app,
            &ctx,
            vec![selection_button(edge, false), egui::Event::PointerGone],
        );
        assert!(ctx.input(|input| input.pointer.latest_pos().is_none()));
        let output = frame_output(&mut app, &ctx, vec![egui::Event::Copy]);
        let copied = output
            .platform_output
            .commands
            .iter()
            .find_map(|command| {
                if let egui::OutputCommand::CopyText(text) = command {
                    Some(text)
                } else {
                    None
                }
            })
            .expect("the off-screen selection anchor remains copyable");
        assert!(copied.contains(&format!("Row {anchor} ")), "{copied:?}");
        assert!(copied.contains("Second line 🦊 café"), "{copied:?}");
        let selected: Vec<i64> = copied
            .lines()
            .filter_map(|line| {
                line.split_once("Row ")?
                    .1
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()
            })
            .collect();
        assert!(
            selected.len() >= 5,
            "the selection crosses several messages"
        );
        assert_eq!(
            if down {
                selected.first()
            } else {
                selected.last()
            },
            Some(&anchor)
        );
        assert!(
            selected.windows(2).all(|pair| pair[1] == pair[0] + 1),
            "no virtualized middle message is omitted: {selected:?}"
        );
        assert!(
            !copied.contains(&format!(
                "Row {} ",
                if down { anchor - 1 } else { anchor + 1 }
            )),
            "the message beyond the anchor is not selected"
        );
        assert!(
            selected[1..selected.len() - 1].iter().any(|number| {
                let id = crate::ui::conversation::bubble_id(&chat, &format!("long-{number}"))
                    .with("body");
                ctx.data(|data| data.get_temp::<egui::Rect>(id))
                    .is_some_and(|rect| !view.intersects(rect))
            }),
            "the copied middle includes text kept outside the viewport"
        );
        let visible = painted_rows(&frame(&mut app, &ctx, Vec::new()));
        let gutter = visible
            .keys()
            .filter(|number| *number % 3 != 0)
            .find_map(|number| {
                let id = crate::ui::conversation::bubble_id(&chat, &format!("long-{number}"))
                    .with("rect");
                ctx.data(|data| data.get_temp::<egui::Rect>(id))
                    .filter(|rect| view.shrink2(egui::vec2(2.0, 20.0)).contains_rect(*rect))
                    .map(|rect| {
                        egui::pos2(
                            (rect.right() + 45.0).min(view.right() - 25.0),
                            rect.center().y,
                        )
                    })
            })
            .expect("an incoming row has an empty gutter beside its text");
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(gutter),
                selection_button(gutter, true),
            ],
        );
        frame(&mut app, &ctx, vec![selection_button(gutter, false)]);
        for _ in 0..3 {
            frame(&mut app, &ctx, Vec::new());
        }
        assert!(
            !ctx.plugin::<egui::text_selection::LabelSelectionState>()
                .lock()
                .has_selection()
        );
        assert_eq!(app.open_chat.as_deref(), Some(chat.as_str()));
        assert!(last_layout_count(&app, &chat) < ROWS as usize / 3);
        assert_scroll_inside_content(&ctx, &chat);
    }

    /// Rows scrolled past are measured for the first time, and their real
    /// heights differ from the estimates, but what is on screen moves only
    /// with the scroll: the same distance for the same scroll every frame.
    #[test]
    fn scrolling_up_moves_the_rows_by_the_scroll_alone() {
        let (mut app, ctx, _, _clock) = long_chat();
        for _ in 0..3 {
            frame(&mut app, &ctx, Vec::new());
        }
        // The first scroll only releases the view from the end.
        frame(&mut app, &ctx, wheel(150.0));
        let mut before = painted_rows(&frame(&mut app, &ctx, wheel(150.0)));
        let mut step = None;
        for n in 0..60 {
            let after = painted_rows(&frame(&mut app, &ctx, wheel(150.0)));
            let moves: Vec<f32> = before
                .iter()
                .filter_map(|(row, y)| Some(after.get(row)? - y))
                .collect();
            assert!(!moves.is_empty(), "some row stays on screen");
            // Whatever the frame moved by, every row on screen took it: a row
            // measured for the first time moves the rows below it and nothing
            // else, so it would stand out here.
            for moved in &moves {
                assert!(
                    (moved - moves[0]).abs() < 1.0,
                    "a row moved {moved} where the frame moves {}",
                    moves[0]
                );
            }
            // The delta that accumulated while the view was still held at the
            // end lands in one frame, so the first frame's step is not the
            // wheel's. Every frame after it is, and it does not change.
            if n > 0 {
                let step = *step.get_or_insert(moves[0]);
                assert!(step > 100.0, "the view scrolls up: {step}");
                assert!(
                    (moves[0] - step).abs() < 1.0,
                    "a frame moved {} where the scroll moves {step}",
                    moves[0]
                );
            }
            before = after;
        }
        assert!(
            before.keys().all(|row| *row < ROWS - 60),
            "the scroll went well into the history: {:?}",
            before.keys()
        );
    }

    #[test]
    fn a_jump_far_up_lands_on_the_message_and_stays_there() {
        let (mut app, ctx, chat, _clock) = long_chat();
        for _ in 0..3 {
            frame(&mut app, &ctx, Vec::new());
        }
        app.actions.push(Action::OpenMessage {
            chat: chat.clone(),
            message: "long-40".into(),
        });
        for _ in 0..3 {
            frame(&mut app, &ctx, Vec::new());
        }
        let first = painted_rows(&frame(&mut app, &ctx, Vec::new()));
        let y = *first.get(&40).expect("the message is on screen");
        assert!(
            (150.0..650.0).contains(&y),
            "the message is near the middle: {y}"
        );
        for _ in 0..5 {
            frame(&mut app, &ctx, Vec::new());
        }
        let later = painted_rows(&frame(&mut app, &ctx, Vec::new()));
        assert_eq!(
            later.get(&40),
            Some(&y),
            "the message stays where it landed"
        );
    }

    /// One frame of a trackpad gesture at `pos`: several small steps, which
    /// egui applies at once, or the fingers lifting when `steps` is empty.
    fn swipe(pos: egui::Pos2, steps: &[f32]) -> Vec<egui::Event> {
        let wheel = |delta: f32, phase| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, delta),
            modifiers: egui::Modifiers::NONE,
            phase,
        };
        std::iter::once(egui::Event::PointerMoved(pos))
            .chain(if steps.is_empty() {
                vec![wheel(0.0, egui::TouchPhase::End)]
            } else {
                steps
                    .iter()
                    .map(|&step| wheel(step, egui::TouchPhase::Move))
                    .collect()
            })
            .collect()
    }

    /// #274: a trackpad scroll that begins over the messages stays with them
    /// when the pointer drifts over the chat list, fingers down and in the
    /// glide after they lift; a gesture that begins over the list scrolls it.
    #[test]
    fn a_scroll_stays_with_the_pane_it_began_over() {
        let (mut app, ctx, chat, _clock) = long_chat();
        // Enough chats for the list to scroll.
        let template = app.chats[1].clone();
        for n in 0..60 {
            let mut extra = template.clone();
            extra.id = format!("39000000{n:04}@s.whatsapp.net");
            app.chats.push(extra);
        }
        for _ in 0..3 {
            frame(&mut app, &ctx, Vec::new());
        }
        let list = |ctx: &egui::Context| {
            ctx.data(|data| data.get_temp::<f32>(crate::ui::chats::list_offset_id()))
                .expect("the chat list has drawn")
        };
        let messages = |ctx: &egui::Context| {
            ctx.data(|data| {
                data.get_temp::<(f32, f32)>(crate::ui::conversation::scroll_metrics_id(&chat))
            })
            .expect("the message list has drawn")
            .0
        };
        let over_list = egui::pos2(250.0, 400.0);
        let over_messages = egui::pos2(700.0, 400.0);
        let settle = |app: &mut App| {
            for _ in 0..90 {
                frame(app, &ctx, Vec::new());
            }
        };

        // Down the list first, so it has room to move either way.
        let before = list(&ctx);
        for _ in 0..4 {
            frame(&mut app, &ctx, swipe(over_list, &[-6.0; 6]));
        }
        frame(&mut app, &ctx, swipe(over_list, &[]));
        settle(&mut app);
        assert!(
            list(&ctx) > before + 50.0,
            "a swipe over the list scrolls it"
        );

        // Up the messages, then over the list with the fingers still down.
        let list_before = list(&ctx);
        let start = messages(&ctx);
        for _ in 0..3 {
            frame(&mut app, &ctx, swipe(over_messages, &[6.0; 6]));
        }
        let over = messages(&ctx);
        assert!(over < start, "the swipe scrolls the messages up");
        for _ in 0..3 {
            frame(&mut app, &ctx, swipe(over_list, &[6.0; 6]));
        }
        assert!(
            messages(&ctx) < over - 50.0,
            "the messages keep scrolling with the pointer over the list"
        );
        assert_eq!(list(&ctx), list_before, "the list holds still");
        // The fingers lift over the list; the glide stays with the messages.
        let lifted = messages(&ctx);
        frame(&mut app, &ctx, swipe(over_list, &[]));
        settle(&mut app);
        assert_eq!(list(&ctx), list_before, "the glide leaves the list alone");
        if cfg!(target_os = "linux") {
            assert!(messages(&ctx) < lifted, "the glide scrolls the messages");
        }

        // A new gesture over the list scrolls the list.
        let still = messages(&ctx);
        for _ in 0..3 {
            frame(&mut app, &ctx, swipe(over_list, &[6.0; 6]));
        }
        assert!(
            list(&ctx) < list_before,
            "a new swipe over the list scrolls it"
        );
        assert_eq!(messages(&ctx), still, "and leaves the messages alone");
    }
}

/// A picture whose file does not have the proportions its message states
/// takes one height on screen and another while scrolled away. At the edge of
/// a transcript held at its end, that must not shake the chat (#179).
#[cfg(test)]
pub(super) mod picture_edge_tests {
    use super::app;
    use super::samples::*;
pub(super) use super::*;
    use crate::model::{Action, Content};

    /// Opens a chat of text rows with an undimensioned portrait picture
    /// `after` rows from the end, in a window `height` points tall.
    fn chat_with_picture(after: i64, height: f32) -> Vec<(String, egui::Pos2)> {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.typing.clear();
        let (photo, _) = sample_files(&app);
        let chat = SAMPLES[0].id.to_owned();
        let conversation = app.conversations.get_mut(&chat).unwrap();
        let template = conversation.messages.last().unwrap().clone();
        conversation.messages.clear();
        let rows = 30 + 1 + after;
        for n in 0..rows {
            let mut row = template.clone();
            row.id = format!("edge-{n}");
            row.from_me = n % 3 == 0;
            row.reactions.clear();
            row.quoted = None;
            row.timestamp = template.timestamp - (rows - n) * 60;
            let words: Vec<&str> =
                std::iter::repeat_n("lorem", 3 + (n * 7 % 20) as usize).collect();
            row.content = Content::text(format!("Row {n} {}", words.join(" ")));
            if n == 30 {
                // The sample photo is portrait; the message gives no size.
                let mut picture = media("image/jpeg", 402_113, None, None);
                picture.path = Some(photo.clone());
                row.content = Content::Image {
                    motion: None,
                    caption: Some("Row 30 picture".into()),
                    media: picture,
                };
            }
            conversation.messages.push(row);
        }
        for row in &mut app.chats {
            row.unread = 0;
        }
        app.open_chat = None;
        app.actions.push(Action::OpenChat(chat));
        let mut time = 0.0;
        let mut frame = |app: &mut App| {
            time += 1.0 / 60.0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1180.0, height),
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
            let view = app.selection_view.lock().unwrap().unwrap();
            output
                .shapes
                .iter()
                .filter(|clipped| view.intersects(clipped.clip_rect))
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if view.contains(text.pos) => {
                        Some((text.galley.text().to_owned(), text.pos))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // Wait for the actual decode before measuring stability. A fixed
        // sleep can expire before the loader runs on a busy CI host.
        let uri = crate::util::image_uri(&photo);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            frame(&mut app);
            if matches!(
                ctx.try_load_texture(
                    &uri,
                    egui::TextureOptions::default(),
                    egui::SizeHint::default()
                ),
                Ok(egui::load::TexturePoll::Ready { .. })
            ) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the sample picture did not decode"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // Let the decoded dimensions reach the transcript's cached row layout.
        for _ in 0..30 {
            frame(&mut app);
        }
        let settled = frame(&mut app);
        for _ in 0..6 {
            assert_eq!(
                frame(&mut app),
                settled,
                "the transcript moved without input ({after} rows below, {height} tall)"
            );
        }
        settled
    }

    #[test]
    fn a_picture_across_the_top_edge_keeps_a_chat_at_its_end_still() {
        // Somewhere in this range the picture straddles the top edge.
        for height in (480..=720).step_by(20) {
            let shown = chat_with_picture(2, height as f32);
            assert!(!shown.is_empty(), "the chat shows its end ({height} tall)");
        }
    }
}

