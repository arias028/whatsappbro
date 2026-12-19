use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_lyrics_follow_wrapped_rows_when_their_words_start() {
        let mut lines = vec![Line {
            start: 1000,
            dur: 12000,
            text: "sunlight starlight moonlight twilight daylight".into(),
            parts: ["sunlight ", "starlight ", "moonlight ", "twilight ", "daylight"]
                .into_iter()
                .enumerate()
                .map(|(i, text)| Part { start: 1000 + 2000 * i as i32, dur: 2000, text: text.into(), bg: false })
                .collect(),
            ..Default::default()
        }];
        let style = LyricStyle::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(140.0, 52.0));
        for (soft, follow, single) in [(false, true, true), (true, false, true), (true, false, false)] {
            let ctx = shot_ctx();
            if !single {
                lines.push(Line { start: 15000, dur: 3000, text: "Next line".into(), ..Default::default() });
            }
            let lyrics = Lyrics { lines: lines.clone(), sync: Sync::Word, provider: crate::lyrics::Provider::BLyricsRich, language: None, songwriters: vec![], unison: None };
            let mut view = View::default();
            let draw = |view: &mut View, t: f64| {
                let now = t + 100.0;
                let input = egui::RawInput { time: Some(now), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let f = Frame { lyrics: &lyrics, key: 1, roman: vec![], trans: vec![], t: t - RICHSYNC_OFFSET, playing: true, now, rect, style: &style, accent: Color32::RED, centered: false, own: Own { size: Some(24.0), padding: Some(0.0), anchor: Some(0.5), follow, ..Own::default() }, glow_boost: 0.0, light: false, soft };
                    view.show(ui, f);
                });
                out.textures_delta.clear();
            };
            draw(&mut view, 1.2);
            let layout = view.layout.as_ref().unwrap();
            let block = &layout.blocks[0];
            assert!(block.height > rect.height());
            let pad_top = layout.pad_top;
            let first = block.words.iter().find(|w| !w.bg).unwrap().pos.y;
            let next = block.words.iter().find(|w| !w.bg && w.pos.y > first + 0.5).unwrap();
            let (next_start, next_center) = (next.start, next.pos.y + next.h / 2.0);
            let start = view.scroll_top;
            draw(&mut view, next_start - SCROLL_OFFSET / 2.0);
            assert_eq!(view.scroll_top, start, "the sung row must stay in place until the next word starts");
            draw(&mut view, next_start + 0.01);
            assert!(view.scroll_top > start, "the view must follow the next row");
            assert!((0.0..=rect.height()).contains(&(pad_top + next_center - view.scroll_top)));
        }
    }

    #[test]
    fn compact_line_synced_lyrics_keep_the_last_wrapped_row_visible() {
        let style = LyricStyle::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(140.0, 52.0));
        for (soft, follow, single) in [(false, true, true), (true, false, true), (true, false, false)] {
            let ctx = shot_ctx();
            let mut lines = vec![Line {
                start: 1000,
                dur: 12000,
                text: "sunlight starlight moonlight twilight daylight".into(),
                ..Default::default()
            }];
            if !single {
                lines.push(Line { start: 15000, dur: 3000, text: "Next line".into(), ..Default::default() });
            }
            let lyrics = Lyrics { lines, sync: Sync::Line, provider: crate::lyrics::Provider::BLyricsRich, language: None, songwriters: vec![], unison: None };
            let mut view = View::default();
            for t in [1.2, 5.0, 9.0, 12.9] {
                let now = t + 100.0;
                let input = egui::RawInput { time: Some(now), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let f = Frame { lyrics: &lyrics, key: 1, roman: vec![], trans: vec![], t: t - LINE_OFFSET, playing: true, now, rect, style: &style, accent: Color32::RED, centered: false, own: Own { size: Some(24.0), padding: Some(0.0), anchor: Some(0.5), follow, ..Own::default() }, glow_boost: 0.0, light: false, soft };
                    view.show(ui, f);
                });
                out.textures_delta.clear();
            }
            let layout = view.layout.as_ref().unwrap();
            let last_row = layout.blocks[0].words.iter().filter(|w| !w.bg)
                .map(|w| w.pos.y + w.h / 2.0)
                .max_by(f32::total_cmp)
                .unwrap();
            assert!(last_row > rect.height(), "fixture must wrap past the viewport");
            let y = layout.pad_top + last_row - view.scroll_top;
            assert!((y - rect.height() / 2.0).abs() < 1.0, "last row should stay centered (soft={soft}, single={single}, y={y})");
        }
    }

    #[test]
    fn slots_are_rewritten_in_place() {
        let ctx = egui::Context::default();
        let img = |w: usize, h: usize| ColorImage::filled([w, h], Color32::WHITE);
        let mut g = Glow::default();
        let a = g.upload(&ctx, None, img(100, 40), "t");
        assert_eq!(a.size, [128, 64]);
        let id = a.tex.id();
        // Smaller, and a little bigger within the slot: the same texture, drawn in part.
        let b = g.upload(&ctx, Some(a), img(60, 30), "t");
        assert_eq!((b.tex.id(), b.used), (id, [60, 30]));
        assert_eq!(b.uv().max, pos2(60.0 / 128.0, 30.0 / 64.0));
        let c = g.upload(&ctx, Some(b), img(120, 60), "t");
        assert_eq!(c.tex.id(), id);
        // Outgrown: a new texture; the old one is kept for the next image that fits it.
        let d = g.upload(&ctx, Some(c), img(300, 40), "t");
        assert_ne!(d.tex.id(), id);
        assert_eq!(g.spare.len(), 1);
        let e = g.upload(&ctx, None, img(90, 50), "t");
        assert_eq!(e.tex.id(), id);
        // Far too big for a small image: not reused.
        let f = g.upload(&ctx, Some(d), img(10, 10), "t");
        assert_eq!(f.size, [64, 64]);
    }

    #[test]
    fn bezier_matches_css_ease() {
        // Reference values of CSS `ease` (cubic-bezier(0.25, 0.1, 0.25, 1)).
        assert!((EASE.at(0.5) - 0.8024).abs() < 0.002);
        assert!((EASE.at(0.25) - 0.4094).abs() < 0.002);
        assert!((EASE_IN.at(0.5) - 0.3153).abs() < 0.002);
        assert_eq!(EASE.at(0.0), 0.0);
        assert_eq!(EASE.at(1.0), 1.0);
    }

    #[test]
    fn parts_split_on_spaces_with_prorated_time() {
        let p = Part { start: 1000, dur: 1000, text: "ab cd".into(), bg: false };
        let t = split_part(&p);
        assert_eq!(t.len(), 3);
        assert!((t[0].start - 1.0).abs() < 1e-9 && (t[0].dur - 0.5).abs() < 1e-9);
        assert!(t[1].space);
        assert!((t[2].start - 1.5).abs() < 1e-9);
    }

    #[test]
    fn rtl_lines_run_from_the_right() {
        let mut fonts = egui::epaint::text::Fonts::new(Default::default(), egui::FontDefinitions::default());
        let mut fv = fonts.with_pixels_per_point(1.0);
        let font = FontId::proportional(20.0);
        let line = |text: &str| line_synced_parts(&Line { start: 0, dur: 1000, text: text.into(), ..Default::default() }).iter().flat_map(split_part).collect::<Vec<_>>();
        let x = |f: &Flow, word: &str| f.words.iter().find(|w| w.text == word).unwrap().pos.x;
        // Hebrew reads from the right; the English inside it keeps its order.
        let f = flow(&mut fv, line("שלום עולם hello world"), &font, 1000.0, 27.0, Align::Right, true);
        assert!(x(&f, "שלום") > x(&f, "עולם"));
        assert!(x(&f, "עולם") > x(&f, "world"));
        assert!(x(&f, "world") > x(&f, "hello"));
        // An English line with a Hebrew phrase: only the phrase turns around.
        let f = flow(&mut fv, line("my song שלום עולם remix"), &font, 1000.0, 27.0, Align::Left, false);
        assert!(x(&f, "song") < x(&f, "עולם") && x(&f, "עולם") < x(&f, "שלום") && x(&f, "שלום") < x(&f, "remix"));
        // A long line wraps instead of running past the edge.
        let f = flow(&mut fv, line(&"word ".repeat(40)), &font, 300.0, 27.0, Align::Left, false);
        assert!(f.height > 27.0 && f.words.iter().all(|w| w.pos.x + w.w <= 300.0 + 0.5));
    }

    /// Where each word of a two-word RTL phrase lands, laid out as before and as now, with
    /// the app's fonts: the first word belongs on the right (the old layout put it left).
    /// Needs the system fonts the app falls back to for Hebrew and Arabic.
    /// `cargo test --release -- --ignored rtl_word_positions --nocapture`
    #[test]
    #[ignore]
    fn rtl_word_positions() {
        let ctx = shot_ctx();
        let font = crate::theme::semibold(26.0);
        for (a, b) in [("אבג", "דהו"), ("عمر", "دياب")] {
            let text = format!("{a} {b}");
            let mean = |g: &Galley, w: &str| {
                let xs: Vec<f32> = g.rows.iter().flat_map(|r| r.row.glyphs.iter()).filter(|gl| w.contains(gl.chr)).map(|gl| gl.pos.x).collect();
                xs.iter().sum::<f32>() / xs.len().max(1) as f32
            };
            let (before, after) = ctx.fonts_mut(|f| (f.layout_no_wrap(text.clone(), font.clone(), Color32::WHITE), f.layout_job(crate::bidi::job(&text, font.clone(), Color32::WHITE))));
            println!("{text}: before first word x {:.0}, second {:.0} | after first {:.0}, second {:.0}", mean(&before, a), mean(&before, b), mean(&after, a), mean(&after, b));
            assert!(mean(&after, a) > mean(&after, b), "{text}: the first word should be on the right");
        }
    }

    /// A finger on a touch screen scrolls the lyrics and a flick coasts on, while a tap on
    /// a line still jumps to it.
    #[test]
    fn a_finger_scrolls_the_lyrics_and_a_tap_still_seeks() {
        use egui::{Event, Modifiers, PointerButton, TouchDeviceId, TouchId, TouchPhase};
        let ctx = shot_ctx();
        let lines: Vec<Line> = (0..30).map(|i| Line { start: i * 4000, dur: 3900, text: format!("line {i}"), ..Default::default() }).collect();
        let lyrics = Lyrics { lines, sync: Sync::Line, provider: crate::lyrics::Provider::BLyricsRich, language: None, songwriters: vec![], unison: None };
        let style: &'static crate::preset::LyricStyle = Box::leak(Box::new(crate::preset::LyricStyle::default()));
        let mut view = View::default();
        let mut now = 100.0;
        let touch = |phase, pos| Event::Touch { device_id: TouchDeviceId(1), id: TouchId(1), phase, pos, force: None };
        let press = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        // One frame, paused at the start; returns where it'd seek.
        let mut frame = |view: &mut View, events: Vec<Event>| {
            let input = egui::RawInput { time: Some(now), predicted_dt: 1.0 / 60.0, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
            now += 1.0 / 60.0;
            let mut seek = None;
            let mut out = ctx.run_ui(input, |ui| {
                let n = lyrics.lines.len();
                let f = Frame { lyrics: &lyrics, key: 1, roman: (0..n).map(|_| None).collect(), trans: vec![None; n], t: 0.5, playing: false, now, rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 500.0)), style, accent: Color32::RED, centered: false, own: Own::default(), glow_boost: 0.0, light: false, soft: false };
                seek = view.show(ui, f).seek;
            });
            out.textures_delta.clear();
            seek
        };
        frame(&mut view, vec![]);
        for resume_during_coast in [false, true] {
            let top = view.scroll_top;
            // Up 200 points, quickly, and let go.
            let mut at = pos2(300.0, 400.0);
            frame(&mut view, vec![touch(TouchPhase::Start, at), Event::PointerMoved(at), press(at, true)]);
            for _ in 0..10 {
                at.y -= 20.0;
                frame(&mut view, vec![touch(TouchPhase::Move, at), Event::PointerMoved(at)]);
            }
            let dragged = view.scroll_top - top;
            assert!((150.0..=210.0).contains(&dragged), "dragged {dragged}");
            frame(&mut view, vec![press(at, false), touch(TouchPhase::End, at), Event::PointerGone]);
            let let_go = view.scroll_top;
            if resume_during_coast {
                assert_ne!(view.coast, 0.0, "flick stopped before resume could cancel it");
                view.resume();
                frame(&mut view, vec![]);
                assert_eq!(view.user_until, 0.0, "coast paused automatic scrolling again");
            } else {
                for _ in 0..10 {
                    frame(&mut view, vec![]);
                }
                assert!(view.scroll_top > let_go + 10.0, "didn't coast: {let_go} → {}", view.scroll_top);
                for _ in 0..120 {
                    frame(&mut view, vec![]);
                }
            }
            assert_eq!(view.coast, 0.0, "still coasting");
        }
        // A tap on a line on screen jumps there.
        let tap = pos2(100.0, 250.0);
        frame(&mut view, vec![touch(TouchPhase::Start, tap), Event::PointerMoved(tap), press(tap, true)]);
        let seek = frame(&mut view, vec![press(tap, false), touch(TouchPhase::End, tap)]);
        assert!(seek.is_some(), "a tap didn't seek");

        // A mouse drag still leaves the lyrics alone, even after using touch.
        let from = pos2(300.0, 400.0);
        let to = pos2(300.0, 200.0);
        frame(&mut view, vec![Event::PointerMoved(from), press(from, true)]);
        frame(&mut view, vec![Event::PointerMoved(to)]);
        frame(&mut view, vec![press(to, false)]);
        assert_eq!(view.user_until, 0.0, "mouse drag paused automatic scrolling");
        assert_eq!(view.coast, 0.0, "mouse drag started coasting");
    }

    /// The app's fonts in a headless egui, for the pictures below.
    fn shot_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, "Inter");
        for _ in 0..2 {
            // The font atlas lands as a texture delta; headless, there is no renderer
            // to apply it, so clear it instead of dropping it unapplied.
            let mut out = ctx.run_ui(Default::default(), |_| {});
            out.textures_delta.clear();
        }
        ctx
    }

    /// Draw a galley's glyphs from the font atlas into `img`, only between `clip` (y).
    fn blit(img: &mut image::RgbaImage, atlas: &ColorImage, at: Pos2, g: &Galley, rgb: [u8; 3], clip: (f32, f32)) {
        let (w, h) = (img.width() as i64, img.height() as i64);
        for row in &g.rows {
            for gl in &row.row.glyphs {
                let uv = gl.uv_rect;
                if uv.is_nothing() {
                    continue;
                }
                let o = at + row.pos.to_vec2() + gl.pos.to_vec2() + uv.offset;
                for (dy, ty) in (uv.min[1]..uv.max[1]).enumerate() {
                    for (dx, tx) in (uv.min[0]..uv.max[0]).enumerate() {
                        let a = atlas.pixels[ty as usize * atlas.size[0] + tx as usize].a() as f32 / 255.0;
                        let (x, y) = ((o.x + dx as f32).round() as i64, (o.y + dy as f32).round() as i64);
                        if a <= 0.0 || x < 0 || y < 0 || x >= w || y >= h || (y as f32) < clip.0 || (y as f32) >= clip.1 {
                            continue;
                        }
                        let p = img.get_pixel_mut(x as u32, y as u32);
                        for c in 0..3 {
                            p[c] = (p[c] as f32 * (1.0 - a) + rgb[c] as f32 * a) as u8;
                        }
                    }
                }
            }
        }
    }

    /// Before/after picture of a lyric line taller than the view, while its 6th row is
    /// sung: the old view stayed at the line's top; the new one pages down with it. The
    /// view positions are the scroll code's (the line's top, then the paging rule).
    /// `YTM_SHOT=<file.png> cargo test --release -- --ignored paging_before_after_png`
    #[test]
    #[ignore]
    fn paging_before_after_png() {
        let ctx = shot_ctx();
        let lyric = "And I keep on running down the same old road that takes me back to you every single night, \
            through the rain and the lights of a city that never learned your name, and I still hear you calling out to me";
        let (width, view_h, font) = (470.0, 230.0, crate::theme::lyric_font_for("Inter", crate::preset::Weight::Bold, 30.0, lyric));
        let lh = 30.0 * 1.333;
        let toks = line_synced_parts(&Line { start: 0, dur: 1000, text: lyric.into(), ..Default::default() }).iter().flat_map(split_part).collect();
        let (words, galleys) = ctx.fonts_mut(|f| {
            let fl = flow(f, toks, &font, width, lh, Align::Left, false);
            let gs: Vec<Arc<Galley>> = fl.words.iter().map(|w| f.layout_no_wrap(w.text.clone(), font.clone(), Color32::WHITE)).collect();
            (fl.words, gs)
        });
        let labels = ctx.fonts_mut(|f| {
            ["Before (0.2.28): the 6th row is being sung, off the bottom", "After: the view pages down with it"].map(|t| f.layout_no_wrap(t.into(), crate::theme::semibold(16.0), Color32::WHITE))
        });
        let atlas = ctx.fonts(|f| f.image());
        let sung_row = 5.0;
        let y_row = sung_row * lh;
        // Old: the line's top. New: the sung row and the one after it in view.
        let tops = [0.0f32, (y_row + lh * 2.0 - view_h).max(0.0)];
        let (col, pad) = (width + 70.0, 30.0);
        let (iw, ih) = ((col * 2.0) as u32, (view_h + 110.0) as u32);
        let mut img = image::RgbaImage::from_pixel(iw, ih, image::Rgba([24, 22, 30, 255]));
        for (k, top) in tops.iter().enumerate() {
            let x0 = pad + col * k as f32;
            let (v0, v1) = (60.0, 60.0 + view_h);
            blit(&mut img, &atlas, pos2(x0, 20.0), &labels[k], [200, 196, 210], (0.0, ih as f32));
            // The view's frame.
            for x in (x0 - 10.0) as u32..(x0 + width + 10.0) as u32 {
                for y in [v0 as u32 - 1, v1 as u32] {
                    img.put_pixel(x, y, image::Rgba([90, 84, 104, 255]));
                }
            }
            for (w, g) in words.iter().zip(&galleys) {
                let row = (w.pos.y / lh).floor();
                let rgb = if row < sung_row { [242, 240, 245] } else if row == sung_row { [196, 160, 255] } else { [110, 106, 120] };
                blit(&mut img, &atlas, pos2(x0 + w.pos.x, v0 + w.pos.y - top), g, rgb, (v0, v1));
            }
        }
        let out = std::env::var("YTM_SHOT").unwrap_or_else(|_| "paging-before-after.png".into());
        img.save(&out).unwrap();
        println!("wrote {out}");
    }

    /// Before/after picture of right-to-left text with the app's fonts (#29), to a PNG.
    /// `YTM_SHOT=<file.png> cargo test --release -- --ignored rtl_before_after_png`
    #[test]
    #[ignore]
    fn rtl_before_after_png() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, "Inter");
        for _ in 0..2 {
            let _ = ctx.run_ui(Default::default(), |_| {});
        }
        let titles = ["عمرو دياب - تملي معاك", "עומר אדם - תגידו לה", "Fairuz - نسم علينا الهوى (Live)"];
        let lyric = "يا ليل الصب متى غده أقيام الساعة موعده رقد السمار فأرقه أسف للبين يردده";
        let (col, width) = (560.0, 470.0);
        let title_font = crate::theme::semibold(26.0);
        let lyric_font = crate::theme::lyric_font_for("Inter", crate::preset::Weight::Bold, 30.0, lyric);
        // (position, galley) for everything drawn.
        let mut draw: Vec<(Pos2, Arc<Galley>)> = Vec::new();
        ctx.fonts_mut(|f| {
            for (i, label) in ["Before (0.2.28)", "After"].into_iter().enumerate() {
                draw.push((pos2(30.0 + col * i as f32, 20.0), f.layout_no_wrap(label.into(), crate::theme::bold(20.0), Color32::WHITE)));
            }
            for (k, t) in titles.iter().enumerate() {
                let y = 70.0 + k as f32 * 50.0;
                draw.push((pos2(30.0, y), f.layout_no_wrap(t.to_string(), title_font.clone(), Color32::WHITE)));
                draw.push((pos2(30.0 + col, y), f.layout_job(crate::bidi::job(t, title_font.clone(), Color32::WHITE))));
            }
            // Lyrics: the old view put the words left to right, wrapping at the width; the
            // new one from the right.
            let y = 240.0;
            let (lh, space) = (30.0 * 1.333, text_size(f, " ", &lyric_font).x);
            let mut at = vec2(0.0, 0.0);
            for word in lyric.split(' ') {
                let g = f.layout_no_wrap(word.into(), lyric_font.clone(), Color32::WHITE);
                if at.x > 0.0 && at.x + g.size().x > width {
                    at = vec2(0.0, at.y + lh);
                }
                let w = g.size().x;
                draw.push((pos2(30.0, y) + at, g));
                at.x += w + space;
            }
            let toks = line_synced_parts(&Line { start: 0, dur: 1000, text: lyric.into(), ..Default::default() }).iter().flat_map(split_part).collect();
            let fl = flow(f, toks, &lyric_font, width, 30.0 * 1.333, Align::Right, true);
            for w in fl.words {
                draw.push((pos2(30.0 + col, y) + w.pos.to_vec2(), f.layout_no_wrap(w.text.clone(), lyric_font.clone(), Color32::WHITE)));
            }
        });
        let atlas = ctx.fonts(|f| f.image());
        let (w, h) = ((col * 2.0) as u32, 470u32);
        let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba([24, 22, 30, 255]));
        // The column divider.
        for y in 0..h {
            img.put_pixel(col as u32 - 15, y, image::Rgba([70, 66, 80, 255]));
        }
        for (at, g) in &draw {
            blit(&mut img, &atlas, *at, g, [242, 240, 245], (0.0, h as f32));
        }
        let out = std::env::var("YTM_SHOT").unwrap_or_else(|_| "rtl-before-after.png".into());
        img.save(&out).unwrap();
        println!("wrote {out}");
    }

    #[test]
    fn line_synced_words_are_staggered() {
        let l = Line { start: 2000, dur: 3000, text: "one two  three".into(), ..Default::default() };
        let p = line_synced_parts(&l);
        let words: Vec<_> = p.iter().filter(|p| !p.text.trim().is_empty()).collect();
        assert_eq!(words[1].start, 2050);
        assert_eq!(words[2].start, 2100);
    }

    #[test]
    fn letter_waves_crest_when_lit() {
        // A 1 s word with 4 letters: the last letter starts later than the first.
        let w = letter_waves(4, 1.0, 0.9);
        assert!(w[0].0 < w[3].0);
        // Zero-duration words float all letters together.
        assert!(letter_waves(3, 0.0, 0.9).iter().all(|w| w.0 == 0.0 && (w.1 - 0.9).abs() < 1e-9));
    }

    #[test]
    fn scroll_durations_follow_the_extension() {
        assert!((scroll_duration(0, 10.0) - (0.750 + 2f64.ln() * 0.08 + 0.02)).abs() < 1e-9);
        assert!((scroll_duration(-3, 10.0) - 0.810).abs() < 1e-9);
        assert!((scroll_duration(2, 10.0) - (0.750 + 4f64.ln() * 0.08 + 0.06)).abs() < 1e-9);
    }

    #[test]
    fn gradient_is_soft_and_never_a_box() {
        let look = WordLook { opacity: 1.0, start: 0.5, end: 0.6, glow: 0.0, glow_alpha: 0.5 };
        let word = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 40.0));
        let m = lit_gradient(&word, 0, 1, word, &look, false, false);
        assert_eq!(m.at(10.0), 1.0);
        assert!(m.at(55.0) > 0.0 && m.at(55.0) < 1.0);
        assert_eq!(m.at(70.0), 0.0);
        assert_eq!(m.cuts().len(), 2);
    }

    #[test]
    fn a_break_finishes_before_the_next_line() {
        // A 6 s break: the exit starts 0.85 s before the next line and lasts 0.35 s.
        let (exit, len, step) = gap_times(10.0, 6.0);
        assert!((exit - 15.15).abs() < 1e-9);
        assert!((len - 0.35).abs() < 1e-9);
        assert!((step - 5.15 / 3.0).abs() < 1e-9);
        // A break too short to count still opens, then uses its whole exit.
        let (exit, len, _) = gap_times(10.0, 1.0);
        assert!((exit - 10.62).abs() < 1e-9);
        assert!((len - 0.35).abs() < 1e-9);
    }

    /// The light renderer (Sonora's) plays a whole song: every frame of the sweep, the
    /// scrolls between lines, and the lines' blur pictures. It must keep moving while
    /// it plays, never light a word glow, and a line's blurred picture must be made
    /// once per radius it's shown at — the cache holds a handful of entries for three
    /// lines, where baking the fade into the image made one per step of it.
    #[test]
    fn light_renderer_paints_a_song() {
        let ctx = shot_ctx();
        let word_parts = |starts: &[i32]| {
            starts
                .iter()
                .map(|s| Part { start: *s, dur: 500, text: "word".into(), bg: false })
                .collect::<Vec<_>>()
        };
        let lines = (0..3)
            .map(|i| Line {
                start: 3000 + i as i32 * 3000,
                dur: 2000,
                text: "word word word".into(),
                parts: word_parts(&[3000 + i * 3000, 3500 + i * 3000, 4000 + i * 3000]),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let lyrics = Lyrics { lines, sync: Sync::Word, provider: crate::lyrics::Provider::LrclibSynced, language: None, songwriters: vec![], unison: None };
        let mut style = crate::preset::LyricStyle::default();
        style.blur = 2.0; // the lines ahead get a picture; the sweep stays sharp
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 400.0));
        let mut view = View::default();
        let mut blurred_meshes = 0;
        let show = |view: &mut View, now: f64, t: f64| {
            let mut moving = false;
            let mut full = ctx.run_ui({
                let mut input = egui::RawInput::default();
                input.time = Some(now);
                input
            }, |ui| {
                let f = Frame { lyrics: &lyrics, key: 7, roman: vec![], trans: vec![], t, playing: true, now, rect, style: &style, accent: Color32::WHITE, centered: false, own: Own::default(), glow_boost: 0.0, light: true, soft: false };
                moving = view.show(ui, f).animating;
            });
            // The blurred pictures upload textures; a headless test has no renderer to
            // hand the upload to, so let it go instead of panicking on drop.
            full.textures_delta.clear();
            (moving, full)
        };
        for k in 0..320 {
            let now = 0.5 + k as f64 / 30.0;
            let (moving, full) = show(&mut view, now, now - 0.5);
            if k == 0 {
                assert!(view.layout.as_ref().is_some_and(|l| l.blocks.len() >= 3));
            }
            if k % 64 == 0 {
                // While it plays the sweep moves, so frames keep being asked for.
                assert!(moving);
            }
            blurred_meshes += full
                .shapes
                .iter()
                .filter(|s| matches!(&s.shape, Shape::Mesh(m) if m.texture_id != TextureId::default()))
                .count();
        }
        // The blur pictures drew, the word glows never did, and the pictures are few:
        // one per line per radius the distance asked for, not per step of a fade.
        assert!(blurred_meshes > 0);
        assert!(view.glow.textures.is_empty());
        assert!(view.glow.lines.len() <= 8, "{} cached line pictures for 3 lines", view.glow.lines.len());
        // Dropping the pictures frees their textures; one more pass collects those
        // frees into a delta this test can clear, or the manager panics on drop.
        drop(view);
        let mut full = ctx.run_ui(egui::RawInput::default(), |_| {});
        full.textures_delta.clear();
    }
}
