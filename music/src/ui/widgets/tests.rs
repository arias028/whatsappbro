use super::*;

#[cfg(test)]
mod elided_tests {
    #[test]
    fn elided_detects_single_and_multiline_truncation() {
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = egui::FontId::proportional(13.0);
            let long = "A long setting description that cannot fit in a narrow column without being cut off";
            let cut = super::galley(ui, long, font.clone(), egui::Color32::WHITE, 80.0);
            assert!(super::is_elided(&cut, long));
            let fit = super::galley(ui, "Short", font.clone(), egui::Color32::WHITE, 200.0);
            assert!(!super::is_elided(&fit, "Short"));
            let literal = super::galley(ui, "Wait…", font.clone(), egui::Color32::WHITE, 200.0);
            assert!(!super::is_elided(&literal, "Wait…"));
            let wrap_cut = super::galley_wrapped(ui, long, font.clone(), egui::Color32::WHITE, 80.0, 2);
            assert!(super::is_elided(&wrap_cut, long));
            let wrap_fit = super::galley_wrapped(ui, "Short text", font, egui::Color32::WHITE, 200.0, 2);
            assert!(!super::is_elided(&wrap_fit, "Short text"));
        });
        out.textures_delta.clear();
    }
}

#[cfg(test)]
mod time_tests {
    #[test]
    fn running_times_keep_their_width() {
        let ctx = egui::Context::default();
        // Inter, the app's own font, whose figures are proportional unless asked otherwise.
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("inter".into(), std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../../../assets/fonts/Inter-Regular.ttf"))));
        fonts.families.insert(egui::FontFamily::Proportional, vec!["inter".into()]);
        ctx.set_fonts(fonts);
        // Nothing paints these frames: their texture uploads are let go on purpose.
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = egui::FontId::proportional(13.0);
            let width = |s: &str| super::time_galley(ui, s, font.clone(), egui::Color32::WHITE).rows[0].row.size.x;
            // Inter's 1 is narrower than its 0, so these differ as plain text.
            let plain = |s: &str| ui.painter().layout_no_wrap(s.to_owned(), font.clone(), egui::Color32::WHITE).size().x;
            assert!((plain("1:11") - plain("0:00")).abs() > 0.5);
            for s in ["1:11", "0:00", "2:47", "9:58", "4:44 / 3:21"] {
                let base = if s.len() > 4 { width("0:00 / 0:00") } else { width("0:00") };
                assert!((width(s) - base).abs() < 0.01, "{s}: {} vs {base}", width(s));
            }
        });
        out.textures_delta.clear();
    }
}

#[cfg(test)]
mod shelf_scroll_tests {
    use super::{shelf_page_starts, shelf_page_target};

    #[test]
    fn arrows_visit_aligned_pages_in_both_directions() {
        let pages = shelf_page_starts(14, 5);
        assert_eq!(pages, [0, 5, 9]);
        let mut target = 0.0;
        for direction in [1, 1, -1] {
            target = shelf_page_target(&pages, 198.0, 9.0 * 198.0, target, direction);
        }
        assert_eq!(target, 5.0 * 198.0);
        assert_eq!(shelf_page_target(&pages, 198.0, 9.0 * 198.0, 0.0, -1), 0.0);
    }

    #[test]
    fn short_final_page_is_filled_without_overscrolling() {
        assert_eq!(shelf_page_starts(4, 3), [0, 1]);
        assert_eq!(shelf_page_starts(3, 3), [0]);
        assert_eq!(shelf_page_starts(1, 3), [0]);
        // The old last page is between new page starts after more picks arrive.
        assert_eq!(shelf_page_target(&shelf_page_starts(11, 3), 436.0, 8.0 * 436.0, 2.0 * 436.0, 1), 3.0 * 436.0);
    }
}

#[cfg(test)]
mod shelf_touch_tests {
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, TouchDeviceId, TouchId, TouchPhase, Vec2, pos2, vec2};

    /// A page that scrolls up and down with two shelves of cards in it, under a finger
    /// or a mouse.
    struct Page {
        ctx: egui::Context,
        time: f64,
        /// Room above the shelves; changing it moves them on the page.
        above: f32,
        /// The arrows' nudge for the top shelf, next frame.
        nudge: i32,
        /// How many cards the top shelf has, whether more can come in at its end, and where
        /// its arrows could go as last drawn.
        count: usize,
        more: bool,
        arrows: (bool, bool),
        /// How wide its cards are.
        card: f32,
        /// The top shelf's key: the page it's on, as `pages` gives it.
        key: String,
        /// Each shelf's first card, as last drawn, and where it started.
        cards: [Rect; 2],
        start: [Pos2; 2],
        clicks: usize,
    }

    /// How far each shelf has scrolled, and the page.
    #[derive(Debug, Clone, Copy)]
    struct Seen {
        shelf: [f32; 2],
        page: f32,
    }

    #[derive(Clone, Copy)]
    enum How {
        Finger,
        Mouse(PointerButton),
    }

    const LEFT: How = How::Mouse(PointerButton::Primary);

    impl Page {
        fn new(touch_screen: bool) -> Self {
            let mut p = Self { ctx: egui::Context::default(), time: 0.0, above: 100.0, nudge: 0, count: 20, more: false, arrows: (false, false), card: 150.0, key: "shelf-a".into(), cards: [Rect::NOTHING; 2], start: [Pos2::ZERO; 2], clicks: 0 };
            if touch_screen {
                // A touch elsewhere first, so the page knows there's a touch screen.
                p.frame(vec![touch(TouchPhase::Start, pos2(790.0, 590.0)), touch(TouchPhase::End, pos2(790.0, 590.0))]);
            }
            p.idle(3);
            p.start = p.cards.map(|c| c.min);
            p
        }

        fn frame(&mut self, events: Vec<Event>) {
            let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(self.time), predicted_dt: 1.0 / 60.0, events, ..Default::default() };
            self.time += 1.0 / 60.0;
            let ctx = self.ctx.clone();
            let key = self.key.clone();
            let (above, nudge, count, more, width) = (self.above, std::mem::take(&mut self.nudge), self.count, self.more, self.card);
            let mut arrows = (false, false);
            let mut cards = [Rect::NOTHING; 2];
            let mut clicks = 0;
            let mut out = ctx.run_ui(raw, |ui| {
                egui::ScrollArea::vertical().id_salt("page").auto_shrink(false).show(ui, |ui| {
                    ui.add_space(above);
                    for (s, card) in cards.iter_mut().enumerate() {
                        let (id, nudge, count, width) = if s == 0 { (key.as_str(), nudge, count, width) } else { ("shelf-b", 0, 20, 150.0) };
                        if s == 0 {
                            arrows = super::shelf_arrows(ui, id, more);
                        }
                        super::h_scroll(ui, id, nudge, count, width, 10.0, |ui| {
                            for i in 0..count {
                                let (r, resp) = ui.allocate_exact_size(vec2(width, 150.0), egui::Sense::click());
                                if i == 0 {
                                    *card = r;
                                }
                                clicks += usize::from(resp.clicked());
                            }
                        });
                        ui.add_space(50.0);
                    }
                    ui.add_space(2000.0);
                });
            });
            out.textures_delta.clear();
            self.cards = cards;
            self.arrows = arrows;
            self.clicks += clicks;
        }

        fn idle(&mut self, frames: usize) {
            for _ in 0..frames {
                self.frame(vec![]);
            }
        }

        fn seen(&self) -> Seen {
            let moved = |s: usize| self.start[s] - self.cards[s].min;
            Seen { shelf: [moved(0).x, moved(1).x], page: moved(0).y }
        }

        /// On shelf `s`, `x` points from the window's left.
        fn on(&self, s: usize, x: f32) -> Pos2 {
            pos2(x, self.cards[s].center().y)
        }

        /// A drag from `from` by `by` in `steps`, let go at the end; returns what had moved
        /// just before letting go.
        fn drag(&mut self, how: How, from: Pos2, by: Vec2, steps: usize) -> Seen {
            let button = match how {
                How::Finger => PointerButton::Primary,
                How::Mouse(b) => b,
            };
            let press = |pos, pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
            let finger = |phase, pos| match how {
                How::Finger => vec![touch(phase, pos)],
                How::Mouse(_) => vec![],
            };
            self.frame([finger(TouchPhase::Start, from), vec![Event::PointerMoved(from), press(from, true)]].concat());
            let mut at = from;
            for _ in 0..steps {
                at += by / steps as f32;
                self.frame([finger(TouchPhase::Move, at), vec![Event::PointerMoved(at)]].concat());
            }
            let seen = self.seen();
            self.frame([vec![press(at, false)], finger(TouchPhase::End, at)].concat());
            seen
        }
    }

    fn touch(phase: TouchPhase, pos: Pos2) -> Event {
        Event::Touch { device_id: TouchDeviceId(1), id: TouchId(1), phase, pos, force: None }
    }

    #[test]
    fn swiping_up_on_the_cards_scrolls_the_page() {
        let mut p = Page::new(true);
        let seen = p.drag(How::Finger, p.on(0, 300.0), vec2(4.0, -150.0), 10);
        assert!(seen.page > 100.0, "the page didn't scroll: {seen:?}");
        assert_eq!(seen.shelf, [0.0, 0.0], "a shelf moved: {seen:?}");
    }

    #[test]
    fn swiping_sideways_on_the_cards_scrolls_the_shelf() {
        let mut p = Page::new(true);
        let seen = p.drag(How::Finger, p.on(0, 400.0), vec2(-150.0, 4.0), 10);
        assert!(seen.shelf[0] > 100.0, "the shelf didn't scroll: {seen:?}");
        assert_eq!(seen.page, 0.0, "the page moved: {seen:?}");
    }

    #[test]
    fn a_finger_lifted_after_swiping_up_leaves_the_shelf_and_the_page_coasts_on() {
        let mut p = Page::new(true);
        let held = p.drag(How::Finger, p.on(0, 400.0), vec2(-40.0, -200.0), 10);
        p.idle(60);
        let after = p.seen();
        assert_eq!(after.shelf, [0.0, 0.0], "a shelf moved: {after:?}");
        assert!(after.page > held.page + 50.0, "the page didn't coast on: {held:?} then {after:?}");
    }

    #[test]
    fn a_finger_on_the_lower_shelf_after_the_shelves_moved_scrolls_only_it() {
        let mut p = Page::new(true);
        // The shelves move up the page, and a finger lands on the lower one where it is now.
        p.above = 0.0;
        p.idle(1);
        let seen = p.drag(How::Finger, p.on(1, 400.0), vec2(-150.0, 0.0), 10);
        assert_eq!(seen.shelf[0], 0.0, "the upper shelf moved: {seen:?}");
        assert!(seen.shelf[1] > 100.0, "the lower shelf didn't scroll: {seen:?}");
    }

    #[test]
    fn the_mouse_drags_the_shelf_sideways_even_when_it_starts_down() {
        let mut p = Page::new(false);
        let seen = p.drag(LEFT, p.on(1, 400.0), vec2(-150.0, 20.0), 10);
        assert!(seen.shelf[1] > 100.0, "the shelf didn't scroll: {seen:?}");
        assert_eq!((seen.shelf[0], seen.page), (0.0, 0.0), "something else moved: {seen:?}");
    }

    #[test]
    fn a_wobbly_click_is_a_click_and_leaves_the_shelf() {
        let mut p = Page::new(false);
        p.drag(LEFT, p.on(0, 80.0), vec2(-4.0, 1.0), 2);
        p.idle(30);
        assert_eq!(p.clicks, 1);
        assert_eq!(p.seen().shelf, [0.0, 0.0]);
    }

    #[test]
    fn other_mouse_buttons_dont_drag_the_shelf() {
        let mut p = Page::new(false);
        for b in [PointerButton::Secondary, PointerButton::Middle] {
            p.drag(How::Mouse(b), p.on(0, 400.0), vec2(-200.0, 0.0), 10);
        }
        p.idle(30);
        assert_eq!(p.seen().shelf, [0.0, 0.0]);
    }

    #[test]
    fn swiping_back_while_it_coasts_turns_it_around() {
        let mut p = Page::new(true);
        let forward = p.drag(How::Finger, p.on(0, 400.0), vec2(-250.0, 0.0), 10);
        assert!(forward.shelf[0] > 100.0, "the shelf didn't scroll: {forward:?}");
        let gone = p.seen().shelf[0];
        let back = p.drag(How::Finger, p.on(0, 100.0), vec2(250.0, 0.0), 10);
        assert!(back.shelf[0] < gone - 100.0, "the shelf didn't come back: from {gone} to {back:?}");
    }

    #[test]
    fn a_click_that_moves_as_far_as_a_click_may_leaves_the_shelf() {
        let mut p = Page::new(false);
        let at = p.on(0, 300.0);
        // Moved just before the press, too: that's not part of it.
        p.frame(vec![Event::PointerMoved(at - vec2(50.0, 0.0))]);
        p.drag(LEFT, at, vec2(-6.0, 0.0), 1);
        p.idle(30);
        assert_eq!(p.clicks, 1);
        assert_eq!(p.seen().shelf, [0.0, 0.0]);
    }

    #[test]
    fn a_touchpad_swipe_back_during_a_coast_takes_over() {
        let flick = |swipe_back: bool| {
            let mut p = Page::new(false);
            p.drag(LEFT, p.on(0, 600.0), vec2(-200.0, 0.0), 4);
            if swipe_back {
                for _ in 0..5 {
                    p.frame(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(26.0, 0.0), phase: TouchPhase::Move, modifiers: Modifiers::NONE }]);
                }
            }
            p.idle(90);
            p.seen().shelf[0]
        };
        let (alone, back) = (flick(false), flick(true));
        assert!(alone - back > 100.0, "the swipe back went {}", alone - back);
    }

    #[test]
    fn an_arrow_during_a_coast_goes_to_the_next_page() {
        let mut p = Page::new(false);
        p.drag(LEFT, p.on(0, 600.0), vec2(-200.0, 0.0), 4);
        p.idle(2);
        let from = p.seen().shelf[0];
        p.nudge = 1;
        p.idle(90);
        let to = p.seen().shelf[0];
        // Cards are 160 apart and four or five fit, so the next page is past `from`, within 800.
        assert!(to > from && to - from <= 800.0 && to % 160.0 == 0.0, "from {from} to {to}");
    }

    #[test]
    fn arrows_go_only_where_the_shelf_has_more_to_show() {
        let mut p = Page::new(false);
        assert_eq!(p.arrows, (false, true), "at the start");
        p.nudge = 1;
        p.idle(90);
        assert_eq!(p.arrows, (true, true), "in the middle");
        for _ in 0..5 {
            p.nudge = 1;
            p.idle(90);
        }
        assert_eq!(p.arrows, (true, false), "at the end");
        // More can come in there.
        p.more = true;
        p.idle(1);
        assert_eq!(p.arrows, (true, true), "at the end, with more to come");
        // Fewer cards than fit, even left scrolled, and even with more to come.
        p.count = 3;
        p.idle(3);
        assert_eq!(p.arrows, (false, false), "all on show");
    }

    #[test]
    fn arrows_know_the_end_as_soon_as_a_click_sends_the_shelf_there() {
        let mut p = Page::new(false);
        p.count = 6;
        p.idle(3);
        assert_eq!(p.arrows, (false, true));
        p.nudge = 1;
        p.idle(2);
        assert_eq!(p.arrows, (true, false), "gliding to the end");
        p.idle(90);
        assert_eq!(p.arrows, (true, false), "there");
    }

    #[test]
    fn arrows_reveal_the_tail_of_a_single_clipped_card_and_return() {
        let mut p = Page::new(false);
        (p.count, p.card) = (1, 400.0);
        p.idle(3);
        assert_eq!(p.arrows, (false, false), "the card fits");

        p.card = 1000.0;
        p.idle(3);
        assert_eq!(p.arrows, (false, true), "the card is clipped");
        p.nudge = 1;
        p.idle(90);
        assert_eq!(p.arrows, (true, false), "the trailing edge is visible");
        p.nudge = -1;
        p.idle(90);
        assert_eq!(p.arrows, (false, true), "back to the start");

        p.drag(LEFT, p.on(0, 600.0), vec2(-40.0, 0.0), 12);
        p.idle(90);
        assert_eq!(p.arrows, (true, true), "dragged between the destinations");
    }

    #[test]
    fn a_shelf_on_another_page_starts_at_its_beginning() {
        let mut p = Page::new(false);
        p.nudge = 1;
        p.idle(90);
        // Let go while it coasts, then open the next artist.
        p.drag(LEFT, p.on(0, 600.0), vec2(-300.0, 0.0), 3);
        let scrolled = p.seen().shelf[0];
        assert!(scrolled > 0.0);
        p.key = "shelf-a-next".into();
        p.idle(90);
        assert_eq!((p.seen().shelf[0], p.arrows), (0.0, (false, true)), "the next page's shelf");
        // It scrolls on its own, by arrow and by drag.
        p.nudge = 1;
        p.idle(90);
        assert_eq!(p.arrows, (true, true));
        p.drag(LEFT, p.on(0, 600.0), vec2(-200.0, 0.0), 4);
        p.idle(90);
        assert!(p.seen().shelf[0] > 0.0);
    }

    #[test]
    fn arrows_follow_a_drag() {
        let mut p = Page::new(false);
        p.drag(LEFT, p.on(0, 600.0), vec2(-200.0, 0.0), 4);
        p.idle(90);
        assert_eq!(p.arrows, (true, true));
        for _ in 0..3 {
            p.drag(LEFT, p.on(0, 100.0), vec2(600.0, 0.0), 4);
            p.idle(90);
        }
        assert_eq!(p.arrows, (false, true));
    }
}
