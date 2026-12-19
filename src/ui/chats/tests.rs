use super::*;

use super::*;

/// A header title shows only when it fits before its buttons, whatever
/// the language makes of it.
#[test]
fn header_titles_make_way_for_their_buttons() {
    let spacing = 8.0;
    // Two 30-point buttons take 30 + 8 + 30 = 68 points, and the title
    // keeps 8 from them.
    let two = row_width(2, 30.0, spacing);
    assert_eq!(two, 68.0);
    assert!(title_fits(100.0, 176.0, two, spacing));
    assert!(!title_fits(100.0, 175.0, two, spacing));
    // A third button, the Settings one off macOS, needs 38 more.
    let three = row_width(3, 30.0, spacing);
    assert!(!title_fits(100.0, 176.0, three, spacing));
    assert!(title_fits(100.0, 214.0, three, spacing));
    assert_eq!(row_width(0, 30.0, spacing), 0.0);
}

/// The title measures its room from the list the header draws: New chat,
/// and Hide the chat list only when the window is wide enough to show the
/// list beside a chat. Calls, Starred and Settings are in the rail.
#[test]
fn header_buttons_follow_the_width() {
    use HeaderButton::{HideList, NewChat};
    let buttons = |width: f32| {
        let ctx = egui::Context::default();
        let mut buttons = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(width, 600.0),
                )),
                ..Default::default()
            },
            |ui| buttons = header_buttons(ui.ctx(), false),
        );
        output.textures_delta.clear();
        buttons
    };
    assert_eq!(buttons(1000.0), [NewChat, HideList]);
    assert_eq!(buttons(400.0), [NewChat]);
}

/// The Calls tab's header carries New call, as WhatsApp's Calls pane
/// does; the new-call list's header and the starred messages' have none.
#[test]
fn the_calls_tab_header_offers_a_new_call() {
    use HeaderButton::NewCall;
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    );
    app.page = Page::Calls;
    let ctx = egui::Context::default();
    assert_eq!(list_header_buttons(&app, &ctx), [NewCall]);
    app.new_call = true;
    assert!(list_header_buttons(&app, &ctx).is_empty());
    app.page = Page::Chats;
    app.show_starred = true;
    assert!(list_header_buttons(&app, &ctx).is_empty());
}

use crate::paths::AppDirs;
use crate::settings::Settings;

#[test]
fn chat_context_menu_stays_compact_in_wide_windows() {
    for width in [360.0, 1180.0, 2000.0] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _events) =
            App::headless(AppDirs::under(directory.path()), Settings::default());
        let chat = Chat::new("fixture@g.us".into(), "Fixture group".into());
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let mut frame = |events| {
            let mut response = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(width, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| response = Some(row(&mut app, ui, &chat)),
            );
            output.textures_delta.clear();
            response.unwrap()
        };
        let response = frame(vec![]);
        let position = response.rect.left_center() + vec2(20.0, 0.0);
        for pressed in [true, false] {
            frame(vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        for _ in 0..3 {
            frame(vec![]);
        }
        let popup = response.id.with("popup");
        assert!(egui::Popup::is_id_open(&ctx, popup));
        let rect = ctx.read_response(popup).expect("chat context menu").rect;
        assert!(
            (190.0..=240.0).contains(&rect.width()),
            "a {width}-point window produced a {}-point menu",
            rect.width()
        );
    }
}

fn click_clear_chat_in_the_list_menu(app: &mut App, chat: &Chat) {
    let label = crate::i18n::gettext(app.locale, "Clear chat");
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut frame = |events| {
        let mut response = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 700.0))),
                events,
                ..Default::default()
            },
            |ui| response = Some(row(app, ui, chat)),
        );
        output.textures_delta.clear();
        (response.unwrap(), output.shapes)
    };
    let (response, _) = frame(vec![]);
    let position = response.rect.left_center() + vec2(20.0, 0.0);
    for pressed in [true, false] {
        frame(vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
    // A popup's first frame measures its contents before its final placement.
    let mut shapes = Vec::new();
    for _ in 0..3 {
        shapes = frame(vec![]).1;
    }
    let popup = response.id.with("popup");
    assert!(egui::Popup::is_id_open(&ctx, popup));
    let menu = ctx.read_response(popup).expect("chat context menu").rect;
    // Click the label the reader sees, rather than guessing its row offset.
    let position = shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == label.as_ref() => {
                let position = text.visual_bounding_rect().center();
                (clipped.clip_rect.contains(position) && menu.contains(position))
                    .then_some(position)
            }
            _ => None,
        })
        .expect("the translated Clear chat item is visible in the chat menu");
    for pressed in [true, false] {
        frame(vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
}

#[test]
fn clear_chat_in_the_list_menu_confirms_for_the_clicked_chat_when_connected() {
    for locale in [crate::i18n::Locale::English, crate::i18n::Locale::German] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _) = App::headless(AppDirs::under(directory.path()), Settings::default());
        let clicked = Chat::new("clicked@g.us".into(), "Clicked group".into());
        let open = Chat::new("open@s.whatsapp.net".into(), "Open chat".into());
        app.open_chat = Some(open.id.clone());
        app.link = crate::backend::LinkStatus::Connected;
        app.locale = locale;

        click_clear_chat_in_the_list_menu(&mut app, &clicked);

        // Only request confirmation for the clicked row: no clearing or navigation.
        assert_eq!(
            app.actions,
            [Action::ShowDialog(Dialog::ConfirmClearChat(
                clicked.id.clone()
            ))],
            "{locale:?}"
        );
        assert_eq!(app.open_chat.as_deref(), Some(open.id.as_str()));
    }
}

#[test]
fn clear_chat_in_the_list_menu_is_disabled_while_disconnected() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(directory.path()), Settings::default());
    let clicked = Chat::new("clicked@g.us".into(), "Clicked group".into());
    let open = Chat::new("open@s.whatsapp.net".into(), "Open chat".into());
    app.open_chat = Some(open.id.clone());
    app.link = crate::backend::LinkStatus::Disconnected {
        reason: "fixture".into(),
    };
    click_clear_chat_in_the_list_menu(&mut app, &clicked);

    assert!(app.actions.is_empty(), "{:?}", app.actions);
    assert_eq!(app.open_chat.as_deref(), Some(open.id.as_str()));
}

#[test]
fn alt_navigation_scrolls_the_destination_chat_into_view() {
    let root = std::env::temp_dir().join(format!(
        "whatsappbro-chat-list-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let (mut app, _events) = App::headless(AppDirs::under(&root), Settings::default());
    let mut first = String::new();
    let mut last = String::new();
    for index in 0..24 {
        let id = format!("49170000{index:04}@s.whatsapp.net");
        let mut chat = Chat::new(id.clone(), format!("Chat {index:02}"));
        chat.last_activity = 100 - i64::from(index);
        if index == 0 {
            first.clone_from(&id);
        }
        last.clone_from(&id);
        app.chats.push(chat);
    }
    app.open_chat = Some(first);

    let ctx = egui::Context::default();
    app.attach(&ctx);
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(360.0, 240.0))),
        events: vec![egui::Event::Key {
            key: egui::Key::ArrowUp,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::ALT,
        }],
        ..Default::default()
    };
    let mut offset = 0.0;
    let mut output = ctx.run_ui(input, |ui| {
        super::super::keys::handle(&mut app, ui.ctx());
        let scroll_id = ui.make_persistent_id(egui::IdSalt::new("chat-list"));
        list(&mut app, ui);
        offset = egui::scroll_area::State::load(ui.ctx(), scroll_id)
            .expect("chat-list scroll state")
            .offset
            .y;
    });
    output.textures_delta.clear();

    assert!(
        app.actions.contains(&Action::OpenChat(last)),
        "Alt+Up wraps to the last visible chat"
    );
    assert!(app.scroll_chat_into_view.is_none(), "reveal was consumed");
    assert!(offset > 0.0, "the list moved down to reveal the last row");
}

/// Moves a drawn list (`id` names where its scroll area's id was kept)
/// to `offset`, as a reader's scrolling would.
fn scroll_list_to(ctx: &egui::Context, id: egui::Id, offset: f32) {
    let id = ctx
        .data(|data| data.get_temp::<egui::Id>(id))
        .expect("the list was drawn");
    let mut state = egui::scroll_area::State::load(ctx, id).expect("scroll state");
    state.offset.y = offset;
    state.store(ctx, id);
}

/// A send follows its chat to the top only from a list that is within a
/// row of the top; further down, the reader keeps their place.
#[test]
fn a_sent_message_scrolls_the_chat_list_to_the_top_only_from_near_it() {
    let (_directory, mut app, ids, ctx) = rail_app(24);
    let frame = |app: &mut App| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(360.0, 240.0))),
                ..Default::default()
            },
            |ui| list(app, ui),
        );
        output.textures_delta.clear();
        ctx.data(|data| data.get_temp::<f32>(list_offset_id()))
            .expect("chat-list offset")
    };
    app.scroll_chat_into_view = ids.last().cloned();
    let scrolled = frame(&mut app);
    assert!(scrolled > theme::ROW_HEIGHT, "the list starts far down");
    app.scroll_chats_to_top = true;
    assert_eq!(
        frame(&mut app),
        scrolled,
        "a reader far down keeps their place"
    );
    assert!(!app.scroll_chats_to_top, "the request was consumed");

    // Just over a row down still counts as working down the list.
    scroll_list_to(&ctx, list_offset_id().with("id"), theme::ROW_HEIGHT + 1.0);
    assert_eq!(frame(&mut app), theme::ROW_HEIGHT + 1.0);
    app.scroll_chats_to_top = true;
    assert_eq!(frame(&mut app), theme::ROW_HEIGHT + 1.0);

    scroll_list_to(&ctx, list_offset_id().with("id"), theme::ROW_HEIGHT / 2.0);
    assert_eq!(frame(&mut app), theme::ROW_HEIGHT / 2.0);
    app.scroll_chats_to_top = true;
    assert_eq!(frame(&mut app), 0.0, "the list is back at the top");
    assert_eq!(frame(&mut app), 0.0, "the list stays at the top");
}

#[test]
fn a_send_while_search_results_show_does_not_move_the_list_later() {
    let (_directory, mut app, ids, ctx) = rail_app(24);
    let frame = |app: &mut App| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(360.0, 240.0))),
                ..Default::default()
            },
            |ui| list(app, ui),
        );
        output.textures_delta.clear();
        ctx.data(|data| data.get_temp::<f32>(list_offset_id()))
            .expect("chat-list offset")
    };
    app.scroll_chat_into_view = ids.last().cloned();
    let scrolled = frame(&mut app);
    assert!(scrolled > 0.0, "the list starts scrolled down");

    app.search = "Chat".into();
    app.scroll_chats_to_top = true;
    frame(&mut app);
    assert!(!app.scroll_chats_to_top, "the request was dropped");
    app.search.clear();
    assert_eq!(frame(&mut app), scrolled, "the list keeps its place");
}

#[test]
fn numbered_shortcuts_reveal_locked_chats_and_consume_the_scroll_request() {
    let (_directory, mut app, ids, ctx) = rail_app(24);
    for chat in &mut app.chats {
        chat.locked = true;
    }
    app.page = Page::Chats;
    app.settings.set_chat_lock_code(Some("fixture-code"));
    app.actions
        .push(Action::UnlockLockedFolder("fixture-code".into()));
    app.background_frame(&ctx);
    assert!(app.locked_folder_open());

    let mut frame = |key: Option<Key>| {
        let mut offset = 0.0;
        let mut height = 0.0;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(360.0, 240.0))),
                events: key
                    .into_iter()
                    .map(|key| egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::COMMAND,
                    })
                    .collect(),
                ..Default::default()
            },
            |ui| {
                super::super::keys::handle(&mut app, ui.ctx());
                let scroll_id = ui.make_persistent_id(egui::IdSalt::new("locked-chats"));
                height = ui.available_height();
                list(&mut app, ui);
                offset = egui::scroll_area::State::load(ui.ctx(), scroll_id)
                    .expect("locked-chats scroll state")
                    .offset
                    .y;
            },
        );
        output.textures_delta.clear();
        (offset, height)
    };
    assert_eq!(frame(None).0, 0.0);
    let (offset, height) = frame(Some(Key::Num9));
    assert!(offset > 0.0, "the ninth locked chat starts off screen");
    assert!(8.0 * theme::ROW_HEIGHT >= offset);
    assert!(9.0 * theme::ROW_HEIGHT <= offset + height + 0.5);
    let (offset, _) = frame(Some(Key::Num1));
    assert_eq!(offset, 0.0, "navigating back reveals the first row");
    assert!(app.actions.contains(&Action::OpenChat(ids[8].clone())));
    assert!(app.actions.contains(&Action::OpenChat(ids[0].clone())));
    assert!(app.scroll_chat_into_view.is_none(), "reveal was consumed");
}

#[test]
fn the_collapsed_list_is_narrow_and_opens_a_chat_on_click() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _events) =
        App::headless(AppDirs::under(directory.path()), Settings::default());
    let mut first = Chat::new("491700000001@s.whatsapp.net".into(), "Alice".into());
    first.unread = 3;
    first.last_activity = 20;
    let second = Chat::new("491700000002@s.whatsapp.net".into(), "Bob".into());
    app.chats.push(first.clone());
    app.chats.push(second.clone());
    app.open_chat = Some(second.id.clone());
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut frame = |events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(360.0, 400.0))),
                events,
                ..Default::default()
            },
            |ui| super::super::rail::show(&mut app, ui, true),
        );
        output.textures_delta.clear();
    };
    frame(vec![]);
    let rect = ctx
        .data(|data| data.get_temp::<Rect>(compact_chat_id(&first.id)))
        .expect("the rail draws every visible chat");
    assert!(
        ctx.data(|data| data.get_temp::<Rect>(compact_chat_id(&second.id)))
            .is_some(),
        "the rail draws the second chat too"
    );
    assert!(
        (rect.width() - compact_width(&ctx)).abs() < 1.0,
        "an avatar cell is one panel wide, not {} points",
        rect.width()
    );
    let position = rect.center();
    for pressed in [true, false] {
        frame(vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
    assert!(
        app.actions.contains(&Action::OpenChat(first.id.clone())),
        "clicking an avatar opens that chat: {:?}",
        app.actions
    );
}

/// Both chip rows overflow in a narrow window (#444). Neither draws a
/// scroll bar, at rest or hovered: a plain vertical wheel scrolls the row.
#[test]
fn narrow_chip_rows_draw_no_scroll_bar_and_follow_the_wheel() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _events) =
        App::headless(AppDirs::under(directory.path()), Settings::default());
    app.labels = (0..8)
        .map(|index| crate::model::Label {
            id: index.to_string(),
            name: format!("Label {index}"),
            color_hex: "#25d366".into(),
            created_at: 0,
        })
        .collect();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    // Narrow enough that both rows scroll.
    let mut frame = |events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(220.0, 400.0))),
                events,
                ..Default::default()
            },
            |ui| filter_chips(&mut app, ui),
        );
        output.textures_delta.clear();
        output.shapes
    };
    frame(vec![]);
    let all = |ctx: &egui::Context| {
        ctx.data(|data| data.get_temp::<Rect>(filter_chip_id(ChatFilter::All)))
            .expect("the filter chips are drawn")
    };
    let first_label = ctx
        .data(|data| data.get_temp::<Rect>(super::labels::chip_id("0")))
        .expect("the first label chip is drawn");

    /// Collects every visible thin rectangle in `shape` into `bars`. A
    /// scroll bar is a thin rectangle; chips are taller.
    fn thin_rects(shape: &egui::Shape, bars: &mut Vec<Rect>) {
        match shape {
            egui::Shape::Vec(shapes) => {
                shapes.iter().for_each(|shape| thin_rects(shape, bars));
            }
            egui::Shape::Rect(rect)
                if rect.rect.height() < 12.0
                    && rect.rect.width() > 12.0
                    && rect.fill.a() > 0 =>
            {
                bars.push(rect.rect);
            }
            _ => {}
        }
    }
    let bars = |shapes: &[egui::epaint::ClippedShape]| {
        let mut bars = Vec::new();
        for clipped in shapes {
            thin_rects(&clipped.shape, &mut bars);
        }
        bars
    };

    // At rest, away from the rows, neither shows a bar.
    let mut shapes = Vec::new();
    for _ in 0..5 {
        shapes = frame(vec![egui::Event::PointerMoved(egui::pos2(110.0, 380.0))]);
    }
    let resting = bars(&shapes);
    assert!(
        resting.is_empty(),
        "the chip rows show bars at rest: {resting:?}"
    );

    for pointer in [all(&ctx).center(), first_label.center()] {
        let mut shapes = Vec::new();
        for _ in 0..5 {
            shapes = frame(vec![egui::Event::PointerMoved(pointer)]);
        }
        let shown = bars(&shapes);
        assert!(shown.is_empty(), "a hovered chip row drew {shown:?}");
    }

    let before = all(&ctx).left();
    // The middle of the row.
    let pointer = egui::pos2(110.0, all(&ctx).center().y);
    frame(vec![
        egui::Event::PointerMoved(pointer),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -60.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        },
    ]);
    frame(vec![egui::Event::PointerMoved(pointer)]);
    assert!(
        all(&ctx).left() < before - 1.0,
        "a vertical wheel left the filter chips at {before}, now {}",
        all(&ctx).left()
    );
}

/// An app with `count` chats, newest first, and a context to draw it in.
fn rail_app(count: usize) -> (tempfile::TempDir, App, Vec<String>, egui::Context) {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _events) =
        App::headless(AppDirs::under(directory.path()), Settings::default());
    let mut ids = Vec::new();
    for index in 0..count {
        let id = format!("49170000{index:04}@s.whatsapp.net");
        let mut chat = Chat::new(id.clone(), format!("Chat {index:03}"));
        chat.last_activity = 10_000 - index as i64;
        app.chats.push(chat);
        ids.push(id);
    }
    let ctx = egui::Context::default();
    app.attach(&ctx);
    (directory, app, ids, ctx)
}

fn rail_frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 400.0))),
            events,
            ..Default::default()
        },
        |ui| {
            super::super::keys::handle(app, ui.ctx());
            super::super::rail::show(app, ui, true);
        },
    );
    output.textures_delta.clear();
}

#[test]
fn the_collapsed_list_lays_out_only_the_avatars_on_screen() {
    let (_directory, mut app, ids, ctx) = rail_app(2_000);
    rail_frame(&mut app, &ctx, vec![]);
    let drawn = ids
        .iter()
        .filter(|id| ctx.data(|data| data.get_temp::<Rect>(compact_chat_id(id)).is_some()))
        .count();
    assert!(drawn > 0, "the first avatars are drawn");
    assert!(
        drawn < 20,
        "a 400-point window has room for a few avatars, yet {drawn} were laid out"
    );
}

/// A backlog reply keeps the collapsed sidebar scrolled down even when
/// normal activity ordering moves the recipient to the top.
#[test]
fn sending_far_down_leaves_the_collapsed_list_scrolled_down() {
    let (_directory, mut app, ids, ctx) = rail_app(40);
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = backend;
    app.open_chat = Some(ids[30].clone());
    app.scroll_chat_into_view = Some(ids[30].clone());
    rail_frame(&mut app, &ctx, vec![]);
    rail_frame(&mut app, &ctx, vec![]);
    let offset = || {
        ctx.data(|data| data.get_temp::<f32>(list_offset_id().with("compact")))
            .expect("the collapsed list was drawn")
    };
    let before = offset();
    assert!(before > COMPACT_CELL, "the rail starts far down");
    app.actions.push(Action::SendText {
        chat: ids[30].clone(),
        text: "Backlog reply fixture".into(),
        quoting: None,
    });
    app.background_frame(&ctx);
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
            command,
            crate::backend::Command::SendText { chat, .. } if chat == ids[30]
        ))
    );
    // Normal activity ordering still moves the replied-to chat up.
    app.chats
        .iter_mut()
        .find(|chat| chat.id == ids[30])
        .unwrap()
        .last_activity = 20_000;
    rail_frame(&mut app, &ctx, vec![]);
    rail_frame(&mut app, &ctx, vec![]);
    assert_eq!(offset(), before, "sending keeps the sidebar offset");
    assert_eq!(app.visible_chats()[0].id, ids[30]);
}

#[test]
fn a_sent_message_scrolls_the_collapsed_list_to_the_top_only_from_near_it() {
    let (_directory, mut app, ids, ctx) = rail_app(40);
    let offset = || {
        ctx.data(|data| data.get_temp::<f32>(list_offset_id().with("compact")))
            .expect("the collapsed list was drawn")
    };
    app.scroll_chat_into_view = Some(ids[39].clone());
    rail_frame(&mut app, &ctx, vec![]);
    rail_frame(&mut app, &ctx, vec![]);
    let scrolled = offset();
    assert!(
        scrolled > COMPACT_CELL,
        "the rail starts scrolled to the end"
    );
    app.scroll_chats_to_top = true;
    rail_frame(&mut app, &ctx, vec![]);
    assert!(!app.scroll_chats_to_top, "the request was consumed");
    assert_eq!(offset(), scrolled, "a reader far down keeps their place");

    scroll_list_to(
        &ctx,
        list_offset_id().with("compact-id"),
        COMPACT_CELL / 2.0,
    );
    rail_frame(&mut app, &ctx, vec![]);
    assert_eq!(offset(), COMPACT_CELL / 2.0);
    app.scroll_chats_to_top = true;
    rail_frame(&mut app, &ctx, vec![]);
    assert_eq!(offset(), 0.0, "the rail is back at the top");
}

#[test]
fn alt_navigation_scrolls_the_collapsed_list_too() {
    let (_directory, mut app, ids, ctx) = rail_app(40);
    app.open_chat = Some(ids[0].clone());
    rail_frame(&mut app, &ctx, vec![]);
    assert!(
        ctx.data(|data| data.get_temp::<Rect>(compact_chat_id(&ids[39])))
            .is_none(),
        "the last avatar starts off screen"
    );
    let alt_up = egui::Event::Key {
        key: egui::Key::ArrowUp,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::ALT,
    };
    rail_frame(&mut app, &ctx, vec![alt_up]);
    assert!(app.actions.contains(&Action::OpenChat(ids[39].clone())));
    assert!(app.scroll_chat_into_view.is_none(), "reveal was consumed");
    rail_frame(&mut app, &ctx, vec![]);
    let rect = ctx
        .data(|data| data.get_temp::<Rect>(compact_chat_id(&ids[39])))
        .expect("the destination avatar is laid out");
    assert!(
        rect.bottom() <= 400.0 + 0.5,
        "the destination avatar is on screen: {rect:?}"
    );
}

#[test]
fn the_secret_code_shows_only_the_way_into_the_locked_folder() {
    let (_directory, mut app, ids, ctx) = rail_app(3);
    app.chats[0].locked = true;
    // A code that also matches an ordinary chat's number.
    app.settings.set_chat_lock_code(Some("0001"));
    app.search = "0001".into();
    rail_frame(&mut app, &ctx, vec![]);
    for id in &ids {
        assert!(
            ctx.data(|data| data.get_temp::<Rect>(compact_chat_id(id)))
                .is_none(),
            "no chat shows while the code is typed"
        );
    }
    let entry = ctx
        .data(|data| data.get_temp::<Rect>(compact_locked_id()))
        .expect("the locked entry is drawn");
    let position = entry.center();
    for pressed in [true, false] {
        rail_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert!(app.actions.contains(&Action::OpenLockedFolder));
}

#[test]
fn collapsing_and_expanding_keeps_the_saved_list_width() {
    let (_directory, mut app, _ids, ctx) = rail_app(3);
    app.settings.sidebar_width = 400.0;
    let frame = |app: &mut App, collapsed: bool| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 600.0))),
                ..Default::default()
            },
            |ui| {
                if collapsed {
                    super::super::rail::show(app, ui, true);
                } else {
                    show(app, ui);
                }
            },
        );
        output.textures_delta.clear();
    };
    frame(&mut app, false);
    frame(&mut app, true);
    frame(&mut app, false);
    assert!(
        (app.settings.sidebar_width - 400.0).abs() < 1.0,
        "the full list came back {} points wide",
        app.settings.sidebar_width
    );
    assert!(!app.actions.contains(&Action::SettingsChanged));
}

#[test]
fn the_widest_badge_stays_inside_the_collapsed_list() {
    let (_directory, _app, _ids, ctx) = rail_app(0);
    let rail = Rect::from_min_size(
        egui::Pos2::ZERO,
        vec2(super::super::rail::WIDTH, COMPACT_CELL),
    );
    let avatar = Rect::from_center_size(rail.center(), Vec2::splat(COMPACT_AVATAR));
    let mut width = 0.0;
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let palette = Palette::dark();
        width = widgets::badge(ui, &palette, compact_badge_center(avatar), 120, true);
    });
    output.textures_delta.clear();
    let center = compact_badge_center(avatar);
    assert!(center.x + width / 2.0 <= rail.right(), "{width} too wide");
    assert!(center.y - 10.0 >= rail.top(), "the badge fits its cell");
}

#[test]
fn preview_label_icon_matches_media_and_calls() {
    assert_eq!(
        preview_label_icon("Photo: Sunset"),
        Some((Icon::Image, false))
    );
    assert_eq!(
        preview_label_icon("Video (0:15)"),
        Some((Icon::Video, false))
    );
    assert_eq!(
        preview_label_icon("Voice message (0:07)"),
        Some((Icon::Mic, false))
    );
    assert_eq!(
        preview_label_icon("Document: spec.pdf"),
        Some((Icon::FileText, false))
    );
    assert_eq!(preview_label_icon("Sticker"), Some((Icon::Sticker, false)));
    assert_eq!(preview_label_icon("Voice call"), Some((Icon::Phone, false)));
    assert_eq!(
        preview_label_icon("Missed voice call"),
        Some((Icon::PhoneMissed, true))
    );
    assert_eq!(
        preview_label_icon("Missed video call"),
        Some((Icon::VideoOff, true))
    );
    assert_eq!(preview_label_icon("Hello world"), None);
}
