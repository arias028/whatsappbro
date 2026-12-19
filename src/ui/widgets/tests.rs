use super::*;

use super::*;

/// A menu open over a button, with a row for each of `labels` (one
/// starting with `~` disabled), its first row focused, and the frames
/// that letter navigation runs in.
struct LetterMenu {
    ctx: egui::Context,
    labels: Vec<&'static str>,
    rows: Vec<egui::Id>,
    clicked: Vec<usize>,
    /// The events no one took in the last frame.
    left: Vec<egui::Event>,
}

impl LetterMenu {
    fn new(labels: &[&'static str]) -> Self {
        let mut menu = Self {
            ctx: egui::Context::default(),
            labels: labels.to_vec(),
            rows: Vec::new(),
            clicked: Vec::new(),
            left: Vec::new(),
        };
        // The popup's first pass only measures it.
        menu.frame(Vec::new());
        menu.frame(Vec::new());
        let first = menu.rows[0];
        menu.ctx.memory_mut(|memory| memory.request_focus(first));
        menu.frame(Vec::new());
        assert_eq!(menu.focused(), Some(0));
        menu
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        let palette = Palette::dark();
        let labels = self.labels.clone();
        let mut rows = Vec::new();
        let mut clicked = Vec::new();
        let mut left = Vec::new();
        let mut output = self.ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                menu_letters(ui.ctx());
                let button = ui.button("Menu");
                egui::Popup::menu(&button)
                    .open_memory(Some(egui::SetOpenCommand::Bool(true)))
                    .show(|ui| {
                        for (index, label) in labels.iter().enumerate() {
                            let (label, enabled) = match label.strip_prefix('~') {
                                Some(label) => (label, false),
                                None => (*label, true),
                            };
                            let response =
                                menu_item_response(ui, &palette, None, label, enabled);
                            rows.push(response.id);
                            if enabled && response.clicked() {
                                clicked.push(index);
                            }
                        }
                    });
                left = ui.input(|input| input.events.clone());
            },
        );
        output.textures_delta.clear();
        if !rows.is_empty() {
            self.rows = rows;
        }
        self.clicked.extend(clicked);
        self.left = left;
    }

    /// Types `text` as a keyboard does: the key's press, then the text.
    fn type_text(&mut self, key: egui::Key, text: &str) -> Option<usize> {
        self.frame(vec![
            egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Text(text.to_owned()),
        ]);
        self.frame(Vec::new());
        self.focused()
    }

    fn focused(&self) -> Option<usize> {
        let focused = self.ctx.memory(|memory| memory.focused())?;
        self.rows.iter().position(|row| *row == focused)
    }
}

/// A letter moves to the next row whose label starts with it, in either
/// case; the same letter again goes on to the next such row and wraps
/// at the end; a letter no row starts with leaves focus where it is.
#[test]
fn a_letter_moves_to_the_next_row_that_starts_with_it_and_wraps() {
    let mut menu = LetterMenu::new(&[
        "Reply",
        "React",
        "Copy text",
        "Forward",
        "Delete for me",
        "Delete for everyone",
    ]);
    assert_eq!(menu.type_text(egui::Key::C, "c"), Some(2));
    assert_eq!(menu.type_text(egui::Key::D, "D"), Some(4), "either case");
    assert_eq!(menu.type_text(egui::Key::D, "d"), Some(5), "the next one");
    assert_eq!(menu.type_text(egui::Key::D, "d"), Some(4), "wraps");
    assert_eq!(menu.type_text(egui::Key::R, "r"), Some(0), "past the end");
    assert_eq!(menu.type_text(egui::Key::R, "r"), Some(1));
    assert_eq!(menu.type_text(egui::Key::R, "r"), Some(0));
    assert_eq!(menu.type_text(egui::Key::Z, "z"), Some(0), "no Z row");
    assert_eq!(menu.type_text(egui::Key::F, "f"), Some(3));
    assert_eq!(menu.type_text(egui::Key::F, "f"), Some(3), "the only F row");
}

/// A row Tab and the arrows skip, a disabled one, letters skip too.
#[test]
fn letters_skip_the_rows_the_arrows_skip() {
    let mut menu = LetterMenu::new(&["Reply", "~Retry", "React"]);
    assert_eq!(menu.type_text(egui::Key::R, "r"), Some(2));
    assert_eq!(menu.type_text(egui::Key::R, "r"), Some(0));
}

/// Letters follow what was typed, not the key: an Arabic layout's letters
/// find Arabic rows, and an alef with a hamza is found by the plain alef.
#[test]
fn arabic_letters_find_arabic_rows() {
    // Reply, Forward (starting with an alef with a hamza below), Delete
    // (starting with a plain alef), Copy.
    let mut menu = LetterMenu::new(&[
        "\u{631}\u{62f}",
        "\u{625}\u{639}\u{627}\u{62f}\u{629} \u{62a}\u{648}\u{62c}\u{64a}\u{647}",
        "\u{627}\u{62d}\u{630}\u{641}",
        "\u{646}\u{633}\u{62e}",
    ]);
    // The keys an Arabic layout types these letters with.
    assert_eq!(menu.type_text(egui::Key::K, "\u{646}"), Some(3));
    assert_eq!(menu.type_text(egui::Key::H, "\u{627}"), Some(1), "hamza");
    assert_eq!(menu.type_text(egui::Key::H, "\u{627}"), Some(2));
    assert_eq!(menu.type_text(egui::Key::V, "\u{631}"), Some(0));
}

/// A letter only moves focus: no row is chosen, the menu stays open, and
/// neither the text nor the key that typed it is left for anyone else.
/// Space, which presses the focused row, and Ctrl with a letter are left.
#[test]
fn a_letter_chooses_nothing_and_goes_to_no_one_else() {
    let mut menu = LetterMenu::new(&["Reply", "Copy text"]);
    menu.frame(vec![
        egui::Event::Key {
            key: egui::Key::C,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::Text("c".into()),
        egui::Event::Key {
            key: egui::Key::C,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        },
    ]);
    assert_eq!(menu.focused(), Some(1));
    assert!(menu.clicked.is_empty(), "{:?}", menu.clicked);
    assert!(egui::Popup::is_any_open(&menu.ctx));
    assert!(
        matches!(
            menu.left.as_slice(),
            [egui::Event::Key { key: egui::Key::C, modifiers, .. }] if modifiers.command
        ),
        "{:?}",
        menu.left
    );
    menu.frame(vec![egui::Event::Text(" ".into())]);
    assert!(
        matches!(menu.left.as_slice(), [egui::Event::Text(text)] if text == " "),
        "{:?}",
        menu.left
    );
    assert_eq!(menu.focused(), Some(1));
}

/// With focus outside the menu, what is typed is left for that control.
#[test]
fn letters_are_left_alone_without_a_focused_menu_row() {
    let mut menu = LetterMenu::new(&["Reply", "Copy text"]);
    menu.ctx
        .memory_mut(|memory| memory.surrender_focus(menu.rows[0]));
    menu.frame(vec![egui::Event::Text("c".into())]);
    assert!(
        matches!(menu.left.as_slice(), [egui::Event::Text(text)] if text == "c"),
        "{:?}",
        menu.left
    );
}

/// A name too wide for its room rests three seconds at its start, eases
/// to its end at 40 points a second on average, rests there as long, and
/// comes back the same way. One that fits never moves or repaints.
#[test]
fn scrolling_text_steps_its_crossing_while_a_screen_reader_is_attached() {
    use std::time::Duration;
    // Wide text in a narrow room, drawn in the middle of its first
    // crossing (after the 3 s rest), when it asks for every frame.
    let delay = |reader: bool| {
        let ctx = crate::motion::tests::reading(reader);
        let draw = |ctx: &egui::Context, time: f64| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    ui.set_max_width(60.0);
                    scrolling_text(
                        ui,
                        "A picture with a very long name indeed.jpg",
                        egui::FontId::proportional(14.0),
                        Color32::WHITE,
                        Color32::BLACK,
                    );
                },
            );
            output.textures_delta.clear();
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
        };
        draw(&ctx, 0.0);
        draw(&ctx, 3.5)
    };
    assert_eq!(delay(false), Duration::ZERO);
    let stepped = delay(true);
    assert!(
        stepped > Duration::from_millis(75) && stepped <= crate::motion::STEP,
        "{stepped:?}"
    );
}

#[test]
fn scrolling_text_rests_at_each_end_and_crosses_in_between() {
    use std::time::Duration;
    assert_eq!(scroll_offset(10.0, 0.0), (0.0, None));
    // 80 points over: two seconds each way, a ten-second round trip.
    let at = |seconds| scroll_offset(seconds, 80.0);
    assert_eq!(at(0.0), (0.0, Some(Duration::from_secs(3))));
    assert_eq!(at(2.0).0, 0.0);
    assert_eq!(
        at(4.0),
        (40.0, Some(Duration::ZERO)),
        "halfway at the midpoint"
    );
    assert!(at(3.2).0 < 80.0 * 0.1 / 2.0, "starts gently");
    assert_eq!(at(5.0), (80.0, Some(Duration::from_secs(3))));
    assert_eq!(at(7.5).0, 80.0);
    assert_eq!(at(9.0).0, 40.0, "halfway back");
    assert_eq!(at(10.0).0, 0.0, "a new round trip begins at the start");
    assert_eq!(at(14.0).0, 40.0);
}

/// Opens a submenu of `items` in a window `window` points wide, and
/// returns its rows' rect with what `menu_width` asks for them.
fn shown_submenu(items: &[&str], window: f32) -> (Rect, f32) {
    let palette = Palette::dark();
    let ctx = egui::Context::default();
    let row = pos2(60.0, 60.0);
    let frame = |events| {
        let mut shown = None;
        let mut expected = 0.0;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(window, 800.0))),
                events,
                ..Default::default()
            },
            |ui| {
                expected = menu_width(ui, items, true);
                let button = ui.button("Menu");
                egui::Popup::menu(&button)
                    .open_memory(Some(egui::SetOpenCommand::Bool(true)))
                    .at_position(row - vec2(40.0, 20.0))
                    .width(200.0)
                    .frame(menu_frame(&palette))
                    .show(|ui| {
                        shown = submenu(ui, &palette, Icon::Volume2, "Sound", items, |ui| {
                            for item in items {
                                menu_item(ui, &palette, None, item);
                            }
                        })
                        .map(|inner| inner.response.rect);
                    });
            },
        );
        output.textures_delta.clear();
        shown.map(|rect| (rect, expected))
    };
    frame(vec![]);
    let mut shown = None;
    for _ in 0..4 {
        shown = frame(vec![egui::Event::PointerMoved(row)]);
    }
    shown.expect("the submenu opens on hover")
}

/// A submenu is as wide as its labels, not egui's whole `menu_width`,
/// which left a wide blank strip after "Notification sound" and
/// "Labels" rows.
#[test]
fn a_submenu_is_as_wide_as_its_labels() {
    let items = ["Default", "Choose a file…"];
    let (rect, expected) = shown_submenu(&items, 1600.0);
    assert!(
        (rect.width() - expected).abs() <= 4.0,
        "a submenu for {items:?} is {} points wide, not about {expected}",
        rect.width()
    );
}

/// A label wider than the window, such as a custom sound's long file
/// name, leaves the submenu inside the window.
#[test]
fn a_submenu_never_outgrows_the_window() {
    let long = "a very long notification sound file name ".repeat(12) + ".ogg";
    let items = ["Default", long.as_str()];
    let window = 500.0;
    let (rect, expected) = shown_submenu(&items, window);
    assert!(expected > window, "the label is wider than the window");
    assert!(
        rect.left() >= 0.0 && rect.right() <= window,
        "a submenu at {rect:?} runs off a {window}-point window"
    );
    assert!(
        rect.width() + 2.0 * SUBMENU_WINDOW_GAP <= window + 0.5,
        "a submenu {} points wide leaves no gap in a {window}-point window",
        rect.width()
    );
}

/// The header's shadow and the chat list's are one shadow turned a
/// quarter: as dark at the edge casting it, clear as far into the content.
#[test]
fn a_panel_casts_beside_it_the_shadow_a_bar_casts_below() {
    let palette = Palette::dark();
    let mesh = |shape: egui::Shape| match shape {
        egui::Shape::Mesh(mesh) => mesh,
        other => panic!("not a mesh: {other:?}"),
    };
    let below = mesh(shadow_mesh(
        &palette,
        Rect::from_min_max(pos2(100.0, 50.0), pos2(400.0, 50.0 + SHADOW_REACH)),
        [true, true, false, false],
    ));
    let beside = mesh(shadow_mesh(
        &palette,
        Rect::from_min_max(pos2(100.0, 50.0), pos2(100.0 + SHADOW_REACH, 300.0)),
        [true, false, false, true],
    ));
    let shade = palette.lift_shadow().gamma_multiply(0.64);
    assert_ne!(shade, Color32::TRANSPARENT);
    for vertex in &below.vertices {
        let at_edge = vertex.pos.y == 50.0;
        assert_eq!(vertex.color == shade, at_edge, "{:?}", vertex.pos);
        assert!(at_edge || vertex.color == Color32::TRANSPARENT);
    }
    for vertex in &beside.vertices {
        let at_edge = vertex.pos.x == 100.0;
        assert_eq!(vertex.color == shade, at_edge, "{:?}", vertex.pos);
        assert!(at_edge || vertex.color == Color32::TRANSPARENT);
    }
    // Both reach equally far from their edge.
    let reach = |mesh: &egui::Mesh, along: fn(&egui::epaint::Vertex) -> f32| {
        let values: Vec<f32> = mesh.vertices.iter().map(along).collect();
        values.iter().cloned().fold(f32::MIN, f32::max)
            - values.iter().cloned().fold(f32::MAX, f32::min)
    };
    assert_eq!(reach(&below, |v| v.pos.y), reach(&beside, |v| v.pos.x));
}

/// Sent shows one tick and delivered or read two, drawn from our own
/// glyphs, where the second tick reaches as high as the first (#249).
#[test]
fn delivery_ticks_are_our_own_equal_height_glyphs() {
    assert_eq!(tick_icon(Delivery::Sent), Some(Icon::DeliveryTick));
    for status in [Delivery::Delivered, Delivery::Read, Delivery::Played] {
        assert_eq!(tick_icon(status), Some(Icon::DeliveryTicks));
    }
    assert_eq!(tick_icon(Delivery::None), None);
    let svg = include_str!("../../../assets/icons/delivery-ticks.svg");
    let tops: Vec<(f32, f32)> = svg
        .lines()
        .filter_map(|line| line.trim().strip_prefix("<path d=\"M"))
        .map(|path| {
            let numbers: Vec<f32> = path
                .split(['"', ' '])
                .take(6)
                .map(|number| number.parse().expect("a coordinate"))
                .collect();
            // The long arm ends at the path's last point, its top.
            (numbers[4], numbers[5])
        })
        .collect();
    assert_eq!(tops.len(), 2, "two ticks");
    assert_eq!(tops[0].1, tops[1].1, "both ticks are as tall: {tops:?}");
    assert!(tops[1].0 > tops[0].0, "the second tick sits to the right");
}

/// A raised frame lies on its edge: one point higher, under its fill, in
/// the palette's raised-edge colour, with the bubble's lift shadow.
/// A line of Arabic cut to its width ends with the ellipsis where the
/// text ends (its left, in a right-to-left line), inside the width, with
/// whole words before it (#72).
#[test]
fn a_cut_right_to_left_line_stays_in_its_width_and_ends_in_an_ellipsis() {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        for text in [
            "المنصب بتاعك مش هو اللي بيحدد قيمتك في الحياة يا صاحبي",
            "39: المنصب بتاعك مش هو اللي بيحدد قيمتك في الحياة",
        ] {
            let line = line(
                ui,
                text,
                egui::FontId::proportional(13.0),
                Color32::WHITE,
                150.0,
                1,
            );
            let galley = &line.galley;
            assert_eq!(galley.rows.len(), 1, "{text}");
            assert!(galley.size().x <= 150.0, "{text}: {}", galley.size().x);
            let shown = galley.text();
            assert!(shown.ends_with('…'), "{shown}");
            let kept = shown.trim_end_matches('…');
            assert!(text.starts_with(kept), "the start is kept: {shown}");
            // The ellipsis is drawn leftmost: the text ends on the left.
            let row = &galley.rows[0];
            let mark = row.glyphs.iter().find(|glyph| glyph.chr == '…').unwrap();
            assert!(
                row.glyphs
                    .iter()
                    .filter(|glyph| bidi::is_strong_rtl(glyph.chr))
                    .all(|glyph| glyph.pos.x > mark.pos.x),
                "{shown}"
            );
            assert_eq!(line.accessible_text, text);
        }
        // A line that fits is left alone.
        let short = line(
            ui,
            "مرحبا",
            egui::FontId::proportional(13.0),
            Color32::WHITE,
            150.0,
            1,
        );
        assert_eq!(short.galley.text(), "مرحبا");
    });
    output.textures_delta.clear();
}

#[test]
fn a_raised_frame_draws_its_edge_under_its_fill() {
    let palette = Palette::dark();
    let ctx = egui::Context::default();
    let mut rect = Rect::NOTHING;
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        rect = raised(
            ui,
            &palette,
            egui::Frame::new().fill(palette.surface).inner_margin(8),
            |ui| ui.label("x"),
        )
        .response
        .rect;
    });
    output.textures_delta.clear();
    // In paint order, looking inside grouped shapes (a frame groups its
    // shadow with its fill).
    let mut fills: Vec<(Rect, Color32)> = Vec::new();
    let mut pending: Vec<&egui::Shape> = output
        .shapes
        .iter()
        .rev()
        .map(|clipped| &clipped.shape)
        .collect();
    while let Some(shape) = pending.pop() {
        match shape {
            egui::Shape::Vec(shapes) => pending.extend(shapes.iter().rev()),
            egui::Shape::Rect(shape) => fills.push((shape.rect, shape.fill)),
            _ => {}
        }
    }
    let edge = fills
        .iter()
        .position(|(at, fill)| {
            *at == rect.translate(vec2(0.0, -theme::RAISED_EDGE))
                && *fill == palette.raised_edge(palette.surface)
        })
        .expect("the edge is drawn");
    let body = fills
        .iter()
        .position(|(at, fill)| *at == rect && *fill == palette.surface)
        .expect("the frame is drawn");
    assert!(edge < body, "the edge lies under the fill");
}

#[test]
fn a_tail_squares_its_corner_and_points_toward_the_sender() {
    assert_eq!(bubble_corners(None), CornerRadius::same(BUBBLE_RADIUS));
    let left = bubble_corners(Some(Side::Left));
    assert_eq!((left.nw, left.ne), (0, BUBBLE_RADIUS));
    let right = bubble_corners(Some(Side::Right));
    assert_eq!((right.nw, right.ne), (BUBBLE_RADIUS, 0));

    let rect = Rect::from_min_size(pos2(100.0, 50.0), vec2(200.0, 40.0));
    let palette = Palette::light();
    let tail_reach = TAIL_WIDTH * MESSAGES_SCALE;
    let feather = 0.5;
    let left_shape = bubble_shape(
        &palette,
        rect,
        palette.bubble_out,
        Some(Side::Left),
        2.0,
        SCREEN,
    );
    let egui::Shape::Mesh(left_mesh) = left_shape else {
        panic!("a bubble is a smooth triangle mesh");
    };
    assert!(
        left_mesh
            .vertices
            .iter()
            .any(|v| v.pos.x < rect.left() - tail_reach * 0.5),
        "left tail extends outside the left edge"
    );
    assert!(
        left_mesh
            .vertices
            .iter()
            .all(|v| v.pos.x <= rect.right() + feather + 0.01)
    );

    let right_shape = bubble_shape(
        &palette,
        rect,
        palette.bubble_out,
        Some(Side::Right),
        2.0,
        SCREEN,
    );
    let egui::Shape::Mesh(right_mesh) = right_shape else {
        panic!("a bubble is a smooth triangle mesh");
    };
    assert!(
        right_mesh
            .vertices
            .iter()
            .any(|v| v.pos.x > rect.right() + tail_reach * 0.5),
        "right tail extends outside the right edge"
    );
    assert!(
        right_mesh
            .vertices
            .iter()
            .all(|v| v.pos.x >= rect.left() - feather - 0.01)
    );

    let tailless_shape = bubble_shape(&palette, rect, palette.bubble_in, None, 2.0, SCREEN);
    let egui::Shape::Mesh(tailless_mesh) = tailless_shape else {
        panic!("a bubble is a smooth triangle mesh");
    };
    assert!(
        tailless_mesh
            .vertices
            .iter()
            .all(|v| v.pos.x >= rect.left() - feather - 0.01
                && v.pos.x <= rect.right() + feather + 0.01)
    );
}

/// WhatsApp's bubbles render as clean shadow-free balloon meshes (tailed and
/// tailless) in both built-in Apple dark and light palettes.
#[test]
fn whatsapp_bubbles_are_unchanged() {
    let rect = Rect::from_min_size(pos2(100.5, 50.25), vec2(213.75, 41.5));
    for palette in [Palette::dark(), Palette::light()] {
        for tail in [None, Some(Side::Left), Some(Side::Right)] {
            for (fill, ppp) in [(palette.bubble_out, 1.0), (palette.bubble_in, 1.5)] {
                let egui::Shape::Mesh(mesh) =
                    bubble_shape(&palette, rect, fill, tail, ppp, SCREEN)
                else {
                    panic!("expected shadow-free Mesh bubble shape");
                };
                assert!(!mesh.vertices.is_empty());
                assert!(!mesh.indices.is_empty());
            }
        }
    }
}

/// Every shape-checking test below draws into this view.
const SCREEN: egui::Rangef = egui::Rangef {
    min: 0.0,
    max: 800.0,
};

/// Twice the signed area of `outline`: positive when it runs clockwise
/// on screen, where y grows down.
fn twice_area(outline: &[egui::Pos2]) -> f32 {
    (0..outline.len())
        .map(|i| {
            let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
            a.x * b.y - b.x * a.y
        })
        .sum()
}

/// The balloon mirrored back from the left, in the same order, so its
/// tail is checked as a right one.
fn as_right(rect: Rect, side: Side, scale: f32) -> Vec<egui::Pos2> {
    let mut outline = messages_balloon(rect, Some(side), scale);
    if side == Side::Left {
        for point in &mut outline {
            point.x = rect.left() + rect.right() - point.x;
        }
        outline.reverse();
    }
    outline
}

/// One line of Messages' text and two, at a scale: 29.3 and 44.6 points
/// high at its own size.
fn balloons(scale: f32) -> [Rect; 2] {
    [29.3, 44.6]
        .map(|height| Rect::from_min_size(pos2(100.0, 100.0), vec2(180.0, height) * scale))
}

/// The tail curls out of the bottom corner exactly as far as Apple's:
/// its tip 4.7935 points past the body's side and 0.3959 above its
/// bottom, nothing below the bottom edge or past the other side, and
/// the side straight down to 7.5 points above the bottom.
#[test]
fn messages_tail_reaches_as_far_as_apples() {
    for scale in [1.0, MESSAGES_SCALE, 2.0] {
        for rect in balloons(scale) {
            for side in [Side::Right, Side::Left] {
                let outline = as_right(rect, side, scale);
                let tip = outline
                    .iter()
                    .copied()
                    .max_by(|a, b| a.x.total_cmp(&b.x))
                    .unwrap();
                let expected = pos2(
                    rect.right() + balloon::TIP[0] * scale,
                    rect.bottom() - balloon::TIP[1] * scale,
                );
                assert!(
                    tip.distance(expected) < 1e-3,
                    "{side:?} at {scale}: the tip is at {tip:?}, not {expected:?}"
                );
                assert!(
                    outline.iter().all(|point| point.y <= rect.bottom() + 1e-3
                        && point.y >= rect.top() - 1e-3
                        && point.x >= rect.left() - 1e-3),
                    "{side:?} at {scale}: the balloon leaves its body's bounds"
                );
                // The side: points on the body's edge reach down to the
                // tail's start and no further.
                let lowest_on_side = outline
                    .iter()
                    .filter(|point| (point.x - rect.right()).abs() < 1e-3)
                    .map(|point| point.y)
                    .fold(f32::MIN, f32::max);
                assert!(
                    (lowest_on_side - (rect.bottom() - balloon::TAIL_RISE * scale)).abs()
                        < 1e-3,
                    "{side:?} at {scale}: the side leaves for the tail at {lowest_on_side}"
                );
            }
            // Without a tail the body is all there is.
            let tailless = messages_balloon(rect, None, scale);
            let right = tailless.iter().map(|p| p.x).fold(f32::MIN, f32::max);
            assert!((right - rect.right()).abs() < 1e-3);
        }
    }
}

/// A single line has circular corners of 13.5 points; several lines
/// Apple's continuous corner, which meets its edges 14 points from the
/// corner and passes through the joins of its three curves.
#[test]
fn messages_corners_are_apples() {
    for scale in [1.0, MESSAGES_SCALE, 2.0] {
        let [single, multiple] = balloons(scale);
        let radius = balloon::PILL_RADIUS * scale;
        let centre = single.left_top() + vec2(radius, radius);
        let corner: Vec<_> = messages_balloon(single, None, scale)
            .into_iter()
            .filter(|point| point.x <= centre.x && point.y <= centre.y)
            .collect();
        assert!(corner.len() > 4, "the corner is a curve");
        for point in &corner {
            // Apple's arc is a cubic, a few thousandths off the circle.
            assert!(
                (point.distance(centre) - radius).abs() < 0.01 * scale,
                "{point:?} is off the {radius} point corner"
            );
        }
        let outline = messages_balloon(multiple, None, scale);
        let reach = balloon::CORNER * scale;
        for expected in [
            multiple.left_top() + vec2(0.0, reach),
            multiple.left_top() + vec2(reach, 0.0),
            multiple.right_top() + vec2(-6.767_773, 1.828_331) * scale,
            multiple.right_top() + vec2(-1.828_331, 6.767_773) * scale,
            multiple.left_bottom() + vec2(6.767_773, -1.828_331) * scale,
        ] {
            assert!(
                outline.iter().any(|point| point.distance(expected) < 1e-3),
                "the continuous corner misses {expected:?} at {scale}"
            );
        }
        // A taller balloon of several lines keeps the same corners.
        let tall = Rect::from_min_size(multiple.min, vec2(multiple.width(), 300.0));
        assert!(
            messages_balloon(tall, Some(Side::Right), scale)
                .iter()
                .any(|point| point.distance(tall.right_top() + vec2(-reach, 0.0)) < 1e-3)
        );
    }
}

/// Every balloon, any size, tail or none, is one closed outline that
/// never crosses itself, runs clockwise, and repeats no point.
#[test]
fn messages_balloons_are_simple_closed_outlines() {
    let crosses = |a: egui::Pos2, b: egui::Pos2, c: egui::Pos2, d: egui::Pos2| {
        let turn = |p: egui::Pos2, q: egui::Pos2, r: egui::Pos2| {
            (q - p).x * (r - p).y - (q - p).y * (r - p).x
        };
        let (d1, d2) = (turn(a, b, c), turn(a, b, d));
        let (d3, d4) = (turn(c, d, a), turn(c, d, b));
        d1 * d2 < 0.0 && d3 * d4 < 0.0
    };
    let sizes = [
        vec2(10.0, 10.0),
        vec2(30.0, 20.0),
        vec2(36.0, 32.7),
        vec2(400.0, 32.7),
        vec2(60.0, 49.8),
        vec2(420.0, 240.0),
    ];
    for scale in [1.0, MESSAGES_SCALE, 2.0] {
        for size in sizes {
            let rect = Rect::from_min_size(pos2(12.5, 40.25), size);
            for tail in [None, Some(Side::Left), Some(Side::Right)] {
                let outline = messages_balloon(rect, tail, scale);
                let n = outline.len();
                assert!(n >= 8, "{size:?} {tail:?}: {n} points");
                assert!(
                    twice_area(&outline) > 0.0,
                    "{size:?} {tail:?}: not clockwise"
                );
                for i in 0..n {
                    assert!(
                        outline[i].distance(outline[(i + 1) % n]) > 1e-5,
                        "{size:?} {tail:?}: a point repeats at {i}"
                    );
                    for j in i + 2..n {
                        if (j + 1) % n == i {
                            continue;
                        }
                        assert!(
                            !crosses(
                                outline[i],
                                outline[(i + 1) % n],
                                outline[j],
                                outline[(j + 1) % n]
                            ),
                            "{size:?} {tail:?} at {scale}: edges {i} and {j} cross"
                        );
                    }
                }
            }
        }
    }
}

/// The balloon grows with the text it holds: at twice the scale, a body
/// twice the size has a tail reaching twice as far and four times the
/// area. WhatsappBro's scale is its text size over Messages' 13 points.
#[test]
fn messages_balloons_scale_with_text_size() {
    assert_eq!(MESSAGES_SCALE, MESSAGE_TEXT_SIZE / MESSAGES_TEXT_SIZE);
    assert_eq!(
        MESSAGES_BUBBLE_RADIUS,
        (balloon::PILL_RADIUS * MESSAGES_SCALE).round() as u8
    );
    for (rect, tail) in balloons(1.0).into_iter().zip([Some(Side::Right), None]) {
        let small = messages_balloon(rect, tail, 1.0);
        let big = messages_balloon(Rect::from_min_size(rect.min, rect.size() * 2.0), tail, 2.0);
        let ratio = twice_area(&big) / twice_area(&small);
        assert!((ratio - 4.0).abs() < 0.02, "{ratio}");
        let reach = |outline: &[egui::Pos2]| {
            outline.iter().map(|p| p.x).fold(f32::MIN, f32::max) - rect.left()
        };
        assert!((reach(&big) - 2.0 * reach(&small)).abs() < 1e-3);
    }
}

/// The outline is filled exactly, concave notch and all: its triangles
/// cover its area and no more, every point has a filled vertex and a
/// clear one just outside, a feather one pixel wide at every scale, all
/// in one mesh so nothing can open between tail and body. Tailless
/// balloons are meshes too.
#[test]
fn messages_balloons_are_filled_as_their_outline() {
    let palette = Palette::messages();
    let rect = Rect::from_min_size(pos2(100.0, 100.0), vec2(200.0, 34.0));
    for tail in [Some(Side::Right), Some(Side::Left), None] {
        let outline = messages_balloon(rect, tail, MESSAGES_SCALE);
        let area = |a: egui::Pos2, b: egui::Pos2, c: egui::Pos2| {
            ((b - a).x * (c - a).y - (b - a).y * (c - a).x).abs() / 2.0
        };
        let triangles = ear_clip(&outline, 1.0);
        assert_eq!(triangles.len(), outline.len() - 2);
        let covered: f32 = triangles
            .iter()
            .map(|t| {
                area(
                    outline[t[0] as usize],
                    outline[t[1] as usize],
                    outline[t[2] as usize],
                )
            })
            .sum();
        let polygon = twice_area(&outline) / 2.0;
        assert!(
            (covered - polygon).abs() < 0.5,
            "{tail:?}: {covered} for {polygon}"
        );
        for ppp in [1.0, 1.25, 1.5, 2.0] {
            let egui::Shape::Mesh(mesh) =
                bubble_shape(&palette, rect, palette.bubble_in, tail, ppp, SCREEN)
            else {
                panic!("a Messages balloon is one mesh");
            };
            assert_eq!(mesh.vertices.len(), outline.len() * 2);
            for (pair, point) in mesh.vertices.chunks(2).zip(&outline) {
                assert_eq!(pair[0].color, palette.bubble_in);
                assert_eq!(pair[1].color, Color32::TRANSPARENT);
                // Half a pixel either side of the outline, wider only
                // where a sharp corner keeps the strip's width.
                let inner = pair[0].pos.distance(*point) * ppp;
                let outer = pair[1].pos.distance(*point) * ppp;
                assert!((0.499..=1.001).contains(&inner), "{inner} at {ppp}");
                assert!((inner - outer).abs() < 1e-3, "{inner} and {outer}");
            }
            // The fill uses only filled vertices, so it meets the
            // feather along shared edges.
            let strip = 6 * outline.len();
            assert!(mesh.indices[strip..].iter().all(|index| index % 2 == 0));
        }
    }
}

/// Your own balloons shade from the palette's colour at the top of the
/// view to Messages' deeper one at its bottom; others' stay flat, and
/// WhatsApp's palettes have no gradient.
#[test]
fn messages_own_balloons_shade_down_the_view() {
    for palette in [Palette::messages(), Palette::messages_light()] {
        let (top, bottom) = palette.bubble_out_gradient().expect("a gradient");
        assert_eq!(top, palette.bubble_out);
        let at = |y: f32| Rect::from_min_size(pos2(100.0, y), vec2(200.0, 34.0));
        let colour = |rect: Rect, fill: Color32| {
            let egui::Shape::Mesh(mesh) =
                bubble_shape(&palette, rect, fill, Some(Side::Right), 2.0, SCREEN)
            else {
                panic!("a Messages balloon is one mesh");
            };
            mesh.vertices[0].color
        };
        let high = colour(at(0.0), palette.bubble_out);
        let low = colour(at(SCREEN.max - 34.0), palette.bubble_out);
        assert_eq!(colour(at(-200.0), palette.bubble_out), top);
        assert!(high != low && low != top);
        let lum = |c: Color32| u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b());
        assert!(lum(low) < lum(high), "deeper toward the bottom");
        assert_eq!(colour(at(SCREEN.max + 200.0), palette.bubble_out), bottom);
        assert_eq!(colour(at(400.0), palette.bubble_in), palette.bubble_in);
    }
    assert_eq!(Palette::dark().bubble_out_gradient(), None);
    assert_eq!(Palette::light().bubble_out_gradient(), None);
}

/// The knob radius and the track outline a switch paints in one state.
fn switch_shapes(on: bool) -> (f32, f32) {
    let ctx = egui::Context::default();
    crate::theme::install(&ctx);
    let mut value = on;
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        switch(ui, &crate::theme::Palette::light(), &mut value);
    });
    output.textures_delta.clear();
    let mut knob = 0.0_f32;
    let mut outline = 0.0_f32;
    for clipped in &output.shapes {
        match &clipped.shape {
            egui::Shape::Circle(circle) => knob = knob.max(circle.radius),
            egui::Shape::Rect(rect) => outline = outline.max(rect.stroke.width),
            _ => {}
        }
    }
    (knob, outline)
}

/// On and off differ in shape, not only in colour (WCAG 1.4.1).
#[test]
fn a_switch_shows_its_state_without_colour() {
    let (off_knob, off_outline) = switch_shapes(false);
    let (on_knob, on_outline) = switch_shapes(true);
    assert!(off_outline > 0.0, "the off track is outlined");
    assert_eq!(on_outline, 0.0, "the on track is filled, not outlined");
    assert!(on_knob > off_knob, "the knob grows when on");
}
