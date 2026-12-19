use super::*;

pub fn strip(app: &mut App, ui: &mut Ui, now: f64) {
    let ctx = ui.ctx().clone();
    let r = ctx.content_rect();
    // Its background moves the window; a double-click goes back to the full window.
    // The seek line's band along the bottom stays out of it, so a press there seeks
    // instead of dragging the window (and on macOS, where the strip keeps the system
    // frame, the bottom edge is easy to land on by mistake).
    let drag = Rect::from_min_max(r.min, pos2(r.right(), r.bottom() - SEEK_BAND));
    if titlebar::drag_strip(ui, drag, "mini").double_clicked() {
        app.actions.push(Action::Mini(false));
    }
    ui.painter().rect_filled(r, theme::thumb_radius() + 1.0, theme::panel(0.62));

    // An Automix handoff keeps the outgoing song here until the next one is louder.
    let hold = app.mix_hold().is_some();
    let track = if hold { app.shown().cloned() } else { app.current().cloned() };
    let pad = 12.0;
    let art = Rect::from_min_size(r.min + Vec2::splat(pad), Vec2::splat(r.height() - 2.0 * pad - 4.0));
    match &track {
        Some(t) => paint_cover(ui, art, &t.thumbs, theme::thumb_radius() + 1.0, 1.0),
        None => {
            ui.painter().rect_filled(art, theme::thumb_radius() + 1.0, theme::glass(0.08));
            icon_at(ui, art.center(), icon::MUSIC, 28.0, theme::text_faint());
        }
    }
    // The song's animated cover over the still: Apple's clip for its release, or
    // Spotify's canvas where Apple has none.
    if let Some(t) = &track {
        let px = (art.width() * ctx.pixels_per_point()).round().max(256.0) as u32;
        if let Some(s) = app.animated_cover(&ctx, t, px) {
            widgets::paint_motion(ui, art, theme::thumb_radius() + 1.0, &s);
        }
    }

    // Title and artists.
    let x0 = art.right() + 12.0;
    let x1 = r.right() - 10.0;
    let text_w = (x1 - x0).max(20.0);
    let (title, artists) = match &track {
        Some(t) => (t.title.clone(), t.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")),
        None => ("Nothing playing".to_owned(), String::new()),
    };
    let explicit = track.as_ref().is_some_and(|t| t.explicit);
    let tr = super::widgets::title_at(ui, pos2(x0, art.top() + 1.0), &title, explicit, theme::semibold(14.5), theme::text(), text_w);
    if let Some(t) = &track {
        named(ui.interact(tr, ui.id().with("mini-title"), Sense::hover()), &super::widgets::song_name(&t.title, t.explicit)).on_hover_text(&t.title);
    }
    let ar = text_at(ui, pos2(x0, art.top() + 22.0), &artists, theme::regular(12.5), theme::text_dim(), text_w);
    // The quality glyph follows the artists, centred on their line, when there's room.
    let bw = crate::ui::nowplaying::audio_badge_icon_width(app, true);
    if bw > 0.0 && ar.right() + 8.0 + bw <= x1 {
        crate::ui::nowplaying::audio_badge_icon(app, ui, pos2(ar.right() + 8.0 + bw / 2.0, ar.center().y), true);
    }

    // Top right: pin, full window, close. They show while the pointer is on the strip (or
    // one of them has the keyboard), over a backdrop, so the title has the whole width.
    let scope = ui.id();
    // By a key, not the label: the pin's changes, and its focus has to stay.
    let btn_id = move |key: &str| scope.with(("mini-btn", key));
    let focused = ctx.memory(|m| m.focused()).is_some_and(|f| ["close", "full", "pin"].iter().any(|k| btn_id(k) == f));
    let over = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| r.contains(p));
    let reveal = theme::anim_bool(&ctx, "mini-btns", over || focused, 0.15);
    let count = if titlebar::custom() { 3.0 } else { 2.0 };
    let backdrop = Rect::from_min_max(pos2(r.right() - 6.0 - 30.0 * count - 2.0, r.top() + 2.0), pos2(r.right() - 2.0, r.top() + 38.0));
    // Opaque, so the title under it fades out instead of showing through.
    let pill = theme::lerp_color(crate::ui::shell::base_color(app), if theme::light() { Color32::WHITE } else { Color32::BLACK }, 0.55);
    ui.painter().rect_filled(backdrop, 9.0, pill.gamma_multiply(reveal));
    let mut bx = r.right() - 6.0;
    let mut top_btn = |ui: &mut Ui, glyph: char, key: &str, name: &str, close: bool, on: bool| -> bool {
        let b = Rect::from_min_size(pos2(bx - 28.0, r.top() + 6.0), Vec2::splat(28.0));
        bx -= 30.0;
        let resp = ui.interact(b, btn_id(key), Sense::click());
        let resp = named(resp, name).on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand);
        let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
        let down = resp.is_pointer_button_down_on();
        if h > 0.0 {
            let fill = if close { Color32::from_rgb(0xC4, 0x2B, 0x1C).gamma_multiply(h) } else { theme::glass(if down { 0.16 } else { 0.10 } * h) };
            ui.painter().rect_filled(b, 6.0, fill.gamma_multiply(reveal));
        }
        let idle = if on { theme::text() } else { theme::text_dim() };
        let fg = theme::lerp_color(idle, if close { Color32::WHITE } else { theme::text() }, h);
        icon_at(ui, b.center(), glyph, if down { 13.0 } else { 14.0 }, fg.gamma_multiply(reveal));
        if resp.has_focus() {
            ui.painter().rect_stroke(b.shrink(1.0), 6.0, egui::Stroke::new(1.5, theme::text()), egui::StrokeKind::Inside);
        }
        // Not while still hidden: a quick click there was meant for the strip.
        resp.clicked() && (reveal > 0.5 || resp.has_focus())
    };
    // The system's frame has its own close button.
    if titlebar::custom() && top_btn(ui, icon::X, "close", "Close", true, false) {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
    if top_btn(ui, icon::MAXIMIZE_2, "full", "Full window (Ctrl+M)", false, false) {
        app.actions.push(Action::Mini(false));
    }
    let pinned = app.mini.pinned;
    if top_btn(ui, if pinned { icon::PIN } else { icon::PIN_OFF }, "pin", if pinned { "Stop keeping on top" } else { "Keep on top" }, false, pinned) {
        app.mini.set_pinned(&ctx, !pinned);
    }

    // One group, centred under the text: like, previous, play, next, volume. Hovering
    // the volume slides a volume track over the group, as the player bar's does.
    let cy = art.bottom() - 17.0;
    let cx = (x0 + x1) / 2.0;
    let enabled = track.is_some();
    let vol = app.audio.volume();
    let vpos = pos2(cx + 88.0, cy);
    let vhit = Rect::from_center_size(vpos, Vec2::splat(32.0));
    let slider = Rect::from_min_max(pos2(cx - 88.0, cy - 10.0), pos2(cx + 58.0, cy + 10.0));
    let open_id = ui.id().with("mini-vol-open");
    let was_open = ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
    // Pointer position, not `rect_contains_pointer`: layers above the mini player's own
    // (window chrome, the drag regions) would otherwise hide the pointer from it.
    let hover = |r: Rect| ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| r.contains(p));
    let band = Rect::from_min_max(pos2(slider.left() - 4.0, cy - 14.0), pos2(vhit.right(), cy + 14.0));
    let open = hover(vhit) || ui.rect_contains_pointer(vhit) || (was_open && (hover(band) || ui.input(|i| i.pointer.any_down())));
    ui.data_mut(|d| d.insert_temp(open_id, open));
    if open != was_open {
        ctx.request_repaint();
    }
    let reveal = theme::anim_bool(&ctx, "mini-vol-reveal", open, 0.15);
    if reveal < 0.5 {
        // The same glyphs the player bar draws, a size down.
        let small = |ui: &mut Ui, c: Pos2, key: &str, glyph: &'static [u8], name: &str| -> bool {
            let b = Rect::from_center_size(c, Vec2::splat(34.0));
            let resp = ui.interact(b, ui.id().with(("mini-t", key)), Sense::click());
            let resp = named(resp, name).on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand);
            let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.15);
            glyphs::draw(ui, c, 20.0, glyph, theme::lerp_color(theme::text_dim(), theme::text(), h));
            resp.clicked()
        };
        if small(ui, pos2(cx - 44.0, cy), "prev", glyphs::PREVIOUS, "Previous") && enabled {
            app.prev();
        }
        if small(ui, pos2(cx + 44.0, cy), "next", glyphs::NEXT, "Next") && enabled {
            app.next();
        }
        let playing = app.playing();
        let pr = Rect::from_center_size(pos2(cx, cy), Vec2::splat(40.0));
        let presp = named(ui.interact(pr, ui.id().with("mini-play"), Sense::click()), if playing { "Pause" } else { "Play" }).on_hover_cursor(egui::CursorIcon::PointingHand);
        let ph = theme::anim_bool(&ctx, presp.id.with("h"), presp.hovered(), 0.15);
        let c = pr.center();
        let morph = theme::anim_bool(&ctx, "mini-play-morph", playing || app.buffering, 0.18);
        let fg = theme::lerp_color(theme::text_dim(), theme::text(), 0.55 + 0.45 * ph);
        if app.buffering {
            let a = now as f32 * 6.0;
            let pts = (0..20).map(|i| c + vec2((a + i as f32 * 0.22).cos(), (a + i as f32 * 0.22).sin()) * 7.0).collect();
            ui.painter().add(egui::Shape::Path(egui::epaint::PathShape::line(pts, egui::epaint::PathStroke::new(2.0, fg))));
            ctx.request_repaint_after(Duration::from_millis(33));
        } else {
            if morph < 1.0 {
                glyphs::draw(ui, c, 26.0, glyphs::PLAY, theme::with_alpha(fg, 1.0 - morph));
            }
            if morph > 0.0 {
                glyphs::draw(ui, c, 26.0, glyphs::PAUSE, theme::with_alpha(fg, morph));
            }
        }
        if presp.clicked() && enabled {
            app.toggle();
        }

        if let Some(t) = &track {
            // Keep the displayed song rateable during a handoff. Otherwise use the
        // song version if it is standing in for a music video.
            let t = if hold { t.clone() } else { app.playing_track().cloned().unwrap_or_else(|| t.clone()) };
            let liked = app.song_is_liked(&t.id);
            let lpos = pos2(cx - 88.0, cy);
            let lresp = ui.interact(Rect::from_center_size(lpos, Vec2::splat(32.0)), ui.id().with("mini-like"), Sense::click());
            let name = if liked { "Remove like" } else { "Like" };
            let lresp = named(lresp, name).on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand);
            let lh = theme::anim_bool(&ctx, lresp.id.with("h"), lresp.hovered(), 0.15);
            let pop = theme::anim_bool(&ctx, ("liked", &t.id), liked, 0.3);
            // A liked song keeps a soft disc behind its star, as the player bar's does.
            let disc = (0.17 * pop + 0.10 * lh).min(0.30);
            if disc > 0.0 {
                ui.painter().circle_filled(lpos, 16.0, theme::glass(disc));
            }
            let size = 18.0 * (1.0 + 0.25 * (pop * std::f32::consts::PI).sin());
            let tint = theme::lerp_color(theme::lerp_color(theme::text_dim(), theme::text(), lh), app.accent_color(), pop);
            // Held, the star drains and the like goes only once the hold is done (see `ratings`).
            let gesture = crate::ui::ratings::like_gesture(ui, &lresp, (&t.id, app.generation), liked, None);
            glyphs::draw(ui, lpos, size, glyphs::STAR, tint);
            if pop > 0.0 {
                glyphs::draw(ui, lpos, size, glyphs::STAR_FILLED, theme::with_alpha(app.accent_color(), pop * (1.0 - gesture.progress)));
            }
            if gesture.hint {
                crate::ui::ratings::unlike_hint(ui, &lresp);
            }
            if gesture.activate {
                app.actions.push(Action::Like(t.clone(), !liked));
            }
        }
    } else {
        let track_r = Rect::from_center_size(slider.center(), vec2(slider.width(), 4.0));
        ui.painter().rect_filled(track_r, 2.0, theme::glass(0.16));
        let fill = Rect::from_min_size(track_r.min, vec2(track_r.width() * vol, 4.0));
        ui.painter().rect_filled(fill, 2.0, theme::text());
        ui.painter().circle_filled(pos2(fill.right(), track_r.center().y), 6.0, theme::text());
        let sresp = ui.interact(slider.expand2(vec2(0.0, 8.0)), ui.id().with("mini-vol-slider"), Sense::click_and_drag());
        let sresp = sresp.on_hover_cursor(egui::CursorIcon::PointingHand);
        sresp.widget_info(|| egui::WidgetInfo::slider(true, vol as f64, "Volume"));
        if let Some(p) = sresp.interact_pointer_pos()
            && (sresp.clicked() || sresp.dragged())
        {
            app.audio.set_volume(((p.x - track_r.left()) / track_r.width()).clamp(0.0, 1.0));
        }
    }

    // Volume: hover slides the track out, click mutes, scroll to change.
    let vol = app.audio.volume();
    let vresp = ui.interact(vhit, ui.id().with("mini-vol"), Sense::click());
    let pct = format!("Volume {}%", (vol * 100.0).round());
    let vresp = named(vresp, "Mute").on_hover_text(pct).on_hover_cursor(egui::CursorIcon::PointingHand);
    let vh = theme::anim_bool(&ctx, vresp.id.with("h"), vresp.hovered(), 0.15);
    ui.painter().circle_filled(vpos, 16.0, theme::glass(0.1 * vh));
    let vglyph = glyphs::VOLUME[glyphs::volume_step(vol)];
    glyphs::draw(ui, vpos, 18.0, vglyph, theme::lerp_color(theme::text_dim(), theme::text(), vh));
    if vresp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            app.audio.set_volume((vol + scroll / 600.0).clamp(0.0, 1.0));
        }
    }
    if vresp.clicked() {
        let stash = crate::ui::shell::unmute_id();
        if vol > 0.0 {
            ui.data_mut(|d| d.insert_temp(stash, vol));
            app.audio.set_volume(0.0);
        } else {
            app.audio.set_volume(ui.data(|d| d.get_temp::<f32>(stash)).unwrap_or(0.6));
        }
    }

    seek_line(app, ui, r, track.as_ref());
}

/// What's on the play button, `k` times its size: play, pause or a spinner.
pub(super) fn play_glyph(app: &App, ui: &Ui, c: Pos2, k: f32, glyph: Color32, now: f64) {
    let morph = theme::anim_bool(ui.ctx(), "mini-play-morph", app.playing() || app.buffering, 0.18);
    if app.buffering {
        let a = now as f32 * 6.0;
        let pts = (0..20).map(|i| c + vec2((a + i as f32 * 0.22).cos(), (a + i as f32 * 0.22).sin()) * 7.0 * k).collect();
        ui.painter().add(egui::Shape::Path(egui::epaint::PathShape::line(pts, egui::epaint::PathStroke::new(2.0, glyph))));
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    } else if morph > 0.5 {
        widgets::pause_bars(ui, c, 6.5 * k * (2.0 * morph - 1.0).max(0.4), glyph);
    } else {
        widgets::play_triangle(ui, c + vec2(1.2 * k, 0.0), 7.0 * k * (1.0 - 2.0 * morph).max(0.4), glyph);
    }
}

/// The audible position and playing state, an Automix handoff aware: its first half is
/// still the outgoing song's tail, which the pill's lyrics and credit follow.
pub(super) fn song_pos(app: &App) -> (f64, bool) {
    let playing = if app.mix_hold().is_some() { app.audio.status.outgoing_playing() } else { app.playing() };
    let pos = match app.mix_hold() {
        Some(h) => app.mix_hold_pos(h) as f64 - app.audio.status.latency().as_secs_f64(),
        None => {
            let pos = app.audio.status.position_smooth().as_secs_f64();
            // A paused position already reflects the last heard audio or a seek target.
            if playing { pos - app.audio.status.latency().as_secs_f64() } else { pos }
        }
    };
    (pos, playing)
}

/// The song the player shows, like the strip's: an Automix handoff keeps the outgoing
/// song here until the next one is louder.
pub(super) fn shown_track(app: &App) -> Option<crate::model::Track> {
    if app.mix_hold().is_some() { app.shown().cloned() } else { app.current().cloned() }
}

/// The pill: cover in a progress ring, title and artists; pointing at it slides out
/// previous, play, next, the card's button and close. Drag to move, double-click for the
/// full window. The card grows out of it with more of the song and its controls.
pub fn pill(app: &mut App, ui: &mut Ui, now: f64) {
    let ctx = ui.ctx().clone();
    let r = ctx.content_rect();
    let backup_prompt = app.backup_prompt == crate::ui::BackupPrompt::Open && !app.backup_stream;
    if app.mini.card && !backup_prompt && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.mini.set_card(&ctx, false);
    }
    // The card waits for its window: grown, and moved up when it opens upwards.
    let tall = r.height() >= CARD_WINDOW.y - 1.0;
    // The card's size until the window has it, also after something else (Windows leaving
    // a snap) sizes it back down: only closing the card shrinks it.
    if app.mini.tall && app.mini.switch.is_none() {
        if tall {
            app.mini.grown = true;
        } else {
            app.mini.limits(&ctx, true);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(CARD_WINDOW));
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
    if app.mini.card && tall && app.mini.up && !app.mini.lifted && !app.mini.lift(&ctx, true) {
        if app.mini.fits_down(&ctx) {
            app.mini.up = false;
        } else {
            app.mini.set_card(&ctx, false);
        }
    }
    let card_on = app.mini.card;
    // A seek dragged in the card ends with it; the arrow keys' (`seek_wheel`) goes on.
    if !card_on && !app.seek_wheel.seeking() {
        app.seek_drag = None;
    }
    let ready = app.mini.grown && (app.mini.lifted || !app.mini.up);
    // Back from the full window: no card half-shrunk from when it was left.
    if app.mini.shape.is_none() {
        ctx.animate_bool_with_time(egui::Id::new("pill-card"), card_on && ready, 0.0);
    }
    let grow = theme::anim_bool(&ctx, "pill-card", card_on && ready, 0.3).clamp(0.0, 1.0);
    // Shut: the window back to the pill's size.
    if !card_on && app.mini.tall && grow <= 0.0 {
        app.mini.shrink(&ctx);
    }
    let low = app.mini.lifted;
    let width_id = egui::Id::new("pill-width");
    let was = ctx.data(|d| d.get_temp::<f32>(width_id)).unwrap_or(PILL_REST);
    let over = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| pill_rect(r, was, low).contains(p));
    // The keyboard opens it too, or Tab would land on buttons nobody can see.
    let focused = ctx.memory(|m| m.focused()).is_some_and(|f| ["prev", "play", "next", "lyrics", "card", "close"].iter().any(|k| pill_btn(k) == f));
    let active = over || focused || card_on;
    // A toast takes the text's place, with the pill opened for the room, until it's pointed at.
    let toast = app.toast.as_ref().filter(|_| !active).map(|(msg, _)| msg.clone());
    if app.toast.is_some() {
        ctx.request_repaint_after(Duration::from_millis(500));
    }
    // Lyrics mode can keep the pill at its open width even while the pointer is away; the
    // controls still only slide out on hover.
    let extended = app.mini.lyrics && app.mini.pill_extended;
    // Unison's credit opens it too, so the submitter's name fits.
    let credit = app.mini.lyrics && pill_credit(app).is_some();
    let open = theme::anim_bool(&ctx, "pill-open", active || toast.is_some() || extended || credit || backup_prompt, if backup_prompt { 0.0 } else { 0.18 });
    let reveal = theme::anim_bool(&ctx, "pill-buttons", active, 0.18);
    let width = egui::lerp(PILL_REST..=PILL_OPEN, open);
    ctx.data_mut(|d| d.insert_temp(width_id, width));
    let (small, card) = (pill_rect(r, width, low), card_rect(r));
    let rect = Rect::from_min_max(small.min.lerp(card.min, grow), small.max.lerp(card.max, grow));
    let radius = egui::lerp(PILL_HEIGHT / 2.0..=CARD_RADIUS, grow);
    app.mini.shape_to(&ctx, rect, radius);

    // Only once it has settled: a quick second click on More or Less mustn't land on what's
    // fading in under the pointer, nor count as a double-click on the background. Opening
    // upwards, the volume slider grows under where More was: it waits out a slow
    // double-click (Windows allows half a second) too.
    let wait = app.mini.card_at + 0.5 - ctx.input(|i| i.time);
    if app.mini.card && wait > 0.0 {
        ctx.request_repaint_after(Duration::from_secs_f64(wait));
    }
    let settled = if grow < 0.5 { grow <= 0.0 } else { app.mini.card && grow >= 0.99 && wait <= 0.0 };
    let mut back = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    if !settled {
        back.disable();
    }
    let drag = titlebar::drag_strip(&back, rect, "mini");
    let held = shown_track(app);
    let name = held.as_ref().map_or_else(|| "Nothing playing".to_owned(), |t| widgets::song_name(&t.title, t.explicit).into_owned());
    if named(drag, &name).double_clicked() {
        app.actions.push(Action::Mini(false));
    }
    ui.painter().rect_filled(rect, radius, crate::ui::shell::base_color(app));
    // The cover, full-bleed under everything the card draws: cropped to fill, dimmed the
    // theme's way so the normal lyrics and controls keep their colours over it. The blur
    // index blends the sharp cover with the app's blurred cover art.
    if app.mini.cover_bg && grow > 0.5 {
        // Use the still cover behind the card. The blur slider blends two layers at
        // paint time, so all its positions share the same blurred texture. A handoff
        // keeps the outgoing song's art, so it's the shown song the cover must be.
        let covered = app.art_key.as_deref().filter(|id| held.as_ref().is_some_and(|t| &t.id == id)).zip(app.track_art.as_ref());
        match covered {
            Some((id, art)) if app.mini.cover_tex.as_ref().is_none_or(|(key, _)| key != id) => {
                let image = egui::ColorImage::from_rgba_unmultiplied([crate::art::SIZE as usize; 2], &art.rgba);
                let tex = ui.ctx().load_texture("mini-cover-blur", image, egui::TextureOptions::LINEAR);
                app.mini.cover_tex = Some((id.to_owned(), tex));
            }
            None => app.mini.cover_changed(),
            _ => {}
        };
        if let Some(t) = &held {
            let fade = ((grow - 0.5) * 2.0).clamp(0.0, 1.0);
            let alpha = (app.mini.cover_opacity / 100.0).clamp(0.0, 1.0) * fade;
            let blur = (app.mini.cover_blur / 10.0).clamp(0.0, 1.0);
            if alpha > 0.001 {
                let mut art = ui.new_child(egui::UiBuilder::new().max_rect(card));
                art.set_clip_rect(rect.intersect(ui.clip_rect()));
                if let Some((_, tex)) = &app.mini.cover_tex {
                    // The 64×64 backdrop art, cropped to the card's shape like the cover.
                    let aspect = card.width() / card.height().max(1.0);
                    let size = if aspect >= 1.0 { vec2(1.0, 1.0 / aspect) } else { vec2(aspect, 1.0) };
                    let uv = Rect::from_center_size(pos2(0.5, 0.5), size);
                    egui::Image::from_texture(tex).uv(uv).tint(Color32::WHITE).paint_at(&art, card);
                }
                // The sharp cover over it: at blur 0 it covers the blurred layer whole;
                // higher indices let more of the blur through.
                let sharp = if app.mini.cover_tex.is_some() { 1.0 - blur } else { 1.0 };
                if sharp > 0.001 {
                    let tint = if theme::light() { Color32::from_gray(224) } else { Color32::from_gray(140) };
                    widgets::paint_cover_fill(&art, card, &t.thumbs, tint.gamma_multiply(sharp));
                }
                let scrim = if theme::light() { theme::with_alpha(Color32::WHITE, 0.5) } else { theme::shade(0.3) };
                ui.painter().rect_filled(rect, radius, scrim);
                // Fade the whole backdrop (art and scrim) into the card's own colour, so
                // the opacity is the share of the art in the final background.
                ui.painter().rect_filled(rect, radius, crate::ui::shell::base_color(app).gamma_multiply(1.0 - alpha));
            }
        }
    }
    ui.painter().rect_stroke(rect, radius, egui::Stroke::new(1.0, theme::glass(0.18)), egui::StrokeKind::Inside);

    // One fades out before the other fades in, inside the shape as it grows.
    let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    inside.set_clip_rect(rect.intersect(ui.clip_rect()));
    // Disabled without dimming: the fade is enough.
    if !settled {
        inside.visuals_mut().disabled_alpha = 1.0;
        inside.disable();
    }
    if grow < 0.5 {
        inside.multiply_opacity(1.0 - grow * 2.0);
        pill_row(app, &mut inside, small, reveal, toast, now, false, active);
    } else {
        inside.multiply_opacity(grow * 2.0 - 1.0);
        card_body(app, &mut inside, card, now);
    }
}

/// A pill button's id, the same wherever it's asked for (the pill's focus check, its row).
pub(super) fn pill_btn(key: &str) -> egui::Id {
    egui::Id::new(("pill-btn", key))
}

/// What's in the pill: the cover in a progress ring, title and artists or a toast, and the
/// buttons that slide out. `in_card`: the same row sits at the bottom of the card's lyrics.
#[allow(clippy::too_many_arguments)]
pub(super) fn pill_row(app: &mut App, ui: &mut Ui, rect: Rect, reveal: f32, toast: Option<String>, now: f64, in_card: bool, active: bool) {
    let ctx = ui.ctx().clone();
    // The cover, with how far the song has got around it.
    let track = shown_track(app);
    let c = pos2(rect.left() + 27.0, rect.center().y);
    let total = song_length(app, track.as_ref());
    let frac = if total > 0.0 { (song_progress(app, total) / total).clamp(0.0, 1.0) } else { 0.0 };
    ui.painter().circle_stroke(c, 18.5, egui::Stroke::new(2.0, theme::glass(0.2)));
    if frac > 0.0 {
        let steps = ((frac * 64.0).ceil() as usize).max(2);
        let pts = (0..=steps).map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * frac * i as f32 / steps as f32;
            c + vec2(a.cos(), a.sin()) * 18.5
        });
        ui.painter().add(egui::Shape::Path(egui::epaint::PathShape::line(pts.collect(), egui::epaint::PathStroke::new(2.0, app.accent_color()))));
    }
    let art = Rect::from_center_size(c, Vec2::splat(32.0));
    match &track {
        Some(t) => paint_cover(ui, art, &t.thumbs, 16.0, 1.0),
        None => {
            ui.painter().rect_filled(art, 16.0, theme::glass(0.08));
            icon_at(ui, c, icon::MUSIC, 15.0, theme::text_faint());
        }
    }

    // Title and artists, making room for the buttons as they slide out. The collapsed
    // pill's mic takes one more button's room there (the card's capsule has its own).
    let shift = if CARD { 26.0 } else { 0.0 };
    let extra = if in_card { 0.0 } else { 26.0 };
    let x0 = c.x + 30.0;
    let text_w = (rect.right() - 14.0 - (126.0 + shift + extra) * reveal - x0).max(10.0);
    let cy = rect.center().y;
    let (title, artists) = match &track {
        Some(t) => (t.title.clone(), t.artist_line()),
        None => ("Nothing playing".to_owned(), String::new()),
    };
    let explicit = track.as_ref().is_some_and(|t| t.explicit);
    // The pill's lyric line: Lucid's look whatever theme the app uses, opening when the
    // lyrics are on and the pointer is away while the title and artists slide up out of it.
    let lyrics_on = app.mini.lyrics && !in_card;
    // Unison's credit takes the title's place once the lyrics are sung, pointer or not.
    let credit = if lyrics_on { pill_credit(app) } else { None };
    let lyrics_show = lyrics_on && !active && toast.is_none() && app.mini.pill_lyric_live && credit.is_none();
    let lyrics_k = theme::anim_bool(&ctx, "pill-lyrics", lyrics_show, 0.22).clamp(0.0, 1.0);
    // With the wide lyrics pill the line gets the extended text area even at rest.
    let lyric_rest = if lyrics_on && app.mini.pill_extended { PILL_OPEN } else { PILL_REST };
    let lyric_area = Rect::from_min_max(pos2(rect.right() - lyric_rest + 57.0, rect.top() + 1.0), pos2(rect.right() - 14.0, rect.bottom() - 1.0));
    if lyrics_on && toast.is_none() && credit.is_none() && (lyrics_k > 0.001 || !active) {
        let shifted = lyric_area.translate(vec2(0.0, (1.0 - lyrics_k) * 18.0));
        let mut lyric_ui = ui.new_child(egui::UiBuilder::new().max_rect(lyric_area));
        lyric_ui.set_clip_rect(lyric_area);
        lyric_ui.multiply_opacity(lyrics_k);
        pill_lyrics(app, &mut lyric_ui, shifted, lyric_area, now);
    }
    let details_k = 1.0 - lyrics_k;
    if let Some(msg) = toast {
        let g = ui.painter().layout(msg, theme::semibold(13.0), theme::text(), text_w);
        ui.painter().galley(pos2(x0, cy - g.size().y / 2.0), g, theme::text());
    } else if details_k > 0.001 {
        let mut detail_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        detail_ui.multiply_opacity(details_k);
        let dy = -lyrics_k * 18.0;
        if let Some(c) = &credit {
            let links = crate::ui::karaoke::unison_parts(c).into_iter().filter_map(|(text, url)| Some((text, url?)));
            for ((text, url), (y, font, color)) in links.zip([(cy - 17.0, theme::semibold(13.0), theme::text()), (cy + 2.0, theme::regular(11.5), theme::text_dim())]) {
                credit_link(&detail_ui, pos2(x0, y + dy), &text, &url, font, color, text_w);
            }
        } else {
            widgets::title_at(&detail_ui, pos2(x0, cy - 17.0 + dy), &title, explicit, theme::semibold(13.0), theme::text(), text_w);
            text_at(&detail_ui, pos2(x0, cy + 2.0 + dy), &artists, theme::regular(11.5), theme::text_dim(), text_w);
        }
    }

    // Clickable once most of the way out: a quick pass over the pill shouldn't press
    // anything. Until then Tab can still get to them, which opens the pill. In the card's
    // lyrics the row is already out and its buttons are live.
    let live = reveal > 0.5 && (!app.mini.card || in_card);
    let button = |ui: &mut Ui, center: Pos2, key: &str, name: &str| -> egui::Response {
        let sense = if live { Sense::click() } else { Sense::focusable_noninteractive() };
        // The collapsed pill's mic fits in the gap before the card button with a
        // slightly smaller hit target; the card's capsule keeps the roomier one.
        let hit = if in_card { 28.0 } else { 24.0 };
        let resp = named(ui.interact(Rect::from_center_size(center, Vec2::splat(hit)), pill_btn(key), sense), name);
        if resp.has_focus() {
            ui.painter().circle_stroke(center, 14.0, egui::Stroke::new(1.5, theme::text()));
        }
        if live { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
    };
    let enabled = track.is_some();
    let right = rect.right();
    // Which way it'll open from here, while the window is the pill's.
    let up = if app.mini.tall { app.mini.up } else { app.mini.opens_up(&ctx) };
    let mut buttons = vec![(113.0 + shift + extra, icon::SKIP_BACK, "prev", "Previous"), (47.0 + shift + extra, icon::SKIP_FORWARD, "next", "Next"), (21.0, icon::X, "close", "Close")];
    if CARD {
        let (glyph, name) = if in_card { (icon::CHEVRON_UP, "Less") } else if up { (icon::CHEVRON_UP, "More") } else { (icon::CHEVRON_DOWN, "More") };
        buttons.push((47.0, glyph, "card", name));
    }
    if !in_card {
        // Left of the expand chevron: prev, play, next, lyrics, more, close. The mic
        // takes the card button's slot where there is no card button (Linux/macOS).
        buttons.push((47.0 + shift, icon::MIC_VOCAL, "lyrics", "Lyrics"));
    }
    for (dx, glyph, key, name) in buttons {
        let center = pos2(right - dx, cy);
        let resp = button(ui, center, key, name);
        let hot = live && resp.hovered();
        if hot {
            ui.painter().circle_filled(center, 13.0, theme::glass(0.12));
        }
        let active_lyrics = key == "lyrics" && app.mini.lyrics;
        let color = if active_lyrics { app.accent_color() } else if hot { theme::text() } else { theme::text_dim() };
        icon_at(ui, center, glyph, if key == "close" { 13.0 } else { 16.0 }, color.gamma_multiply(reveal));
        if resp.clicked() {
            match key {
                "prev" if enabled => app.prev(),
                "next" if enabled => app.next(),
                "lyrics" => app.mini.lyrics = !app.mini.lyrics,
                "card" => app.mini.set_card(&ctx, !in_card),
                "close" => close_window(app, &ctx),
                _ => {}
            }
        }
    }
    let center = pos2(right - 80.0 - shift - extra, cy);
    let resp = button(ui, center, "play", if app.playing() { "Pause" } else { "Play" });
    ui.painter().circle_filled(center, 15.0, if theme::light() { theme::text() } else { Color32::WHITE }.gamma_multiply(reveal));
    play_glyph(app, ui, center, 0.82, theme::on_text().gamma_multiply(reveal), now);
    if resp.clicked() && enabled {
        app.toggle();
    }
}

/// Unison's credit, when it's the pill's turn to show it.
pub(super) fn pill_credit(app: &App) -> Option<crate::lyrics::UnisonCredit> {
    let (id, set) = app.lyrics.as_ref()?;
    let lyrics = app.lyric_prefs.choose(id, set).and_then(|p| set.get(p))?;
    if lyrics.sync == crate::lyrics::Sync::None {
        return None;
    }
    let (pos, _) = song_pos(app);
    let off = app.lyric_prefs.offset(id, lyrics.provider, lyrics.sync == crate::lyrics::Sync::Word);
    credit_due(app, lyrics, pos - off, off).and(lyrics.unison.clone())
}

/// Unison asks for its credit under the last line. The mini views show one line at a time,
/// so it gets its own turn: after the last sung line, or [`CREDIT_SECS`] before the song
/// ends or crossfades away if that comes first. Some: it's due, with the last line's end.
/// `t` is lyric time: the position less the lyrics' offset `off`.
pub(super) fn credit_due(app: &App, lyrics: &crate::lyrics::Lyrics, t: f64, off: f64) -> Option<f64> {
    lyrics.unison.as_ref().filter(|_| lyrics.provider.is_unison())?;
    // The renderer's last sung line, so the card's credits block is the one in focus.
    let last = lyrics.lines.iter().rev().find(|l| !l.instrumental)?;
    let end = f64::from(last.end()) / 1000.0;
    let len = f64::from(song_length(app, app.current()));
    // As the audio engine crossfades: in real time (more of the song when faster), and
    // only for songs longer than twice the fade.
    let speed = f64::from(app.audio.status.speed());
    let fade = if app.crossfade { f64::from(app.crossfade_secs) * speed } else { 0.0 };
    let fade = if len > 2.0 * fade { fade } else { 0.0 };
    let due = if len > 0.0 { end.min(len - fade - CREDIT_SECS * speed - off) } else { end };
    (t >= due).then_some(end)
}

/// One part of Unison's credit in the pill: a link, underlined on hover.
pub(super) fn credit_link(ui: &Ui, pos: Pos2, text: &str, url: &str, font: egui::FontId, color: Color32, width: f32) {
    let g = widgets::galley(ui, text, font, color, width);
    let r = Rect::from_min_size(pos, g.size());
    let resp = ui.interact(r, ui.id().with(("pill-unison", url)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, text));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().hline(r.x_range(), r.bottom() - 1.0, egui::Stroke::new(1.0, color));
    }
    if resp.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    ui.painter().galley(pos, g.clone(), color);
    // The buttons squeeze it while the pointer is on the pill: the whole credit as a tip.
    widgets::tip_if_elided(ui, r, &g, text);
}

/// The pill's lyric line: Lucid's look and word sweep, always, whatever theme the rest of
/// the app uses. It gets the whole lyrics set so its normal scroll rolls the next line in.
pub(super) fn pill_lyrics(app: &mut App, ui: &mut Ui, area: Rect, clip: Rect, now: f64) {
    let Some((id, set)) = app.lyrics.as_ref() else {
        app.mini.pill_lyric_live = false;
        return;
    };
    let Some(lyrics) = app.lyric_prefs.choose(id, set).and_then(|p| set.get(p)) else {
        app.mini.pill_lyric_live = false;
        return;
    };
    if lyrics.sync == crate::lyrics::Sync::None {
        app.mini.pill_lyric_live = false;
        return;
    }
    let (pos, playing) = song_pos(app);
    let pos = app.lyric_clock.tick(pos, playing, now, app.audio.status.speed() as f64);
    let t = pos - app.lyric_prefs.offset(id, lyrics.provider, lyrics.sync == crate::lyrics::Sync::Word);
    let t_ms = (t * 1000.0) as i32;
    let has_line = lyrics.lines.iter().any(|l| !l.instrumental && !l.text.trim().is_empty() && l.start <= t_ms);
    if !has_line {
        app.mini.pill_lyric_live = false;
        return;
    }
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut h);
        lyrics.provider.key().hash(&mut h);
        "lucid".hash(&mut h);
        13.0_f32.to_bits().hash(&mut h);
        h.finish()
    };
    if app.mini.pill_lyric_key != key || app.mini.pill_lyric_lines.is_none() {
        app.mini.pill_lyric_key = key;
        app.mini.pill_lyric_view.reset();
        app.mini.pill_lyric_h = 0.0;
        // Keep the songwriters and Unison credit: the renderer appends them after the
        // last line, and the lyrics must carry their attribution here too.
        app.mini.pill_lyric_lines = Some(lyrics.clone());
    }
    let full = app.mini.pill_lyric_lines.as_ref().expect("the pill's lyrics were cached above");
    let target_h = if app.mini.pill_lyric_h > 0.0 { (app.mini.pill_lyric_h + 12.0).min(area.height()) } else { area.height() };
    let band_h = ui.ctx().animate_value_with_time(egui::Id::new(("pill-lyric-band", key)), target_h, 0.2);
    let band = Rect::from_center_size(area.center(), vec2(area.width(), band_h));
    let mut line_ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
    line_ui.set_clip_rect(band.intersect(area).intersect(clip));
    let lucid = crate::preset::get("lucid");
    let frame = crate::ui::karaoke::Frame {
        lyrics: full,
        key,
        roman: Vec::new(),
        trans: Vec::new(),
        t,
        playing,
        now,
        rect: area,
        style: &lucid.lyrics,
        accent: crate::preset::hex(&lucid.accent).unwrap_or(Color32::WHITE),
        centered: false,
        own: crate::ui::karaoke::Own {
            scale: 1.0,
            weight: None,
            size: Some(13.0),
            anchor: Some(0.5),
            padding: Some(0.0),
            // Light mode gets black ink instead of a dark backdrop behind Lucid's white.
            ink: theme::light().then_some(Color32::BLACK),
            follow: true,
            active_row: true,
        },
        glow_boost: 0.0,
        light: false,
        soft: false,
    };
    let mut view = std::mem::take(&mut app.mini.pill_lyric_view);
    let out = view.show(&mut line_ui, frame);
    app.mini.pill_lyric_view = view;
    if out.active_h > 0.0 {
        app.mini.pill_lyric_h = out.active_h;
    }
    if out.animating {
        crate::ui::pace::repaint_after(ui.ctx(), Duration::from_millis(16));
    }
    app.mini.pill_lyric_live = true;
}

/// The card's lyrics: the line being sung (and, with the chrome hidden, the lines around
/// it), drawn by the same renderer Now playing uses so its word-by-word sweep is kept.
pub(super) fn card_lyrics(app: &mut App, ui: &mut Ui, area: Rect, open: f32, now: f64) {
    let message = |ui: &Ui, msg: &str| {
        let g = widgets::galley(ui, msg, theme::regular(13.0), theme::text_dim(), area.width() - 24.0);
        ui.painter().galley(area.center() - g.size() / 2.0, g, theme::text_dim());
    };
    let Some((id, set)) = app.lyrics.as_ref() else {
        app.mini.set_card_lyric_height(ui.ctx(), 0.0);
        return message(ui, "Loading lyrics…");
    };
    let Some(lyrics) = app.lyric_prefs.choose(id, set).and_then(|p| set.get(p)) else {
        app.mini.set_card_lyric_height(ui.ctx(), 0.0);
        return message(ui, "No lyrics for this song");
    };
    if lyrics.sync == crate::lyrics::Sync::None {
        app.mini.set_card_lyric_height(ui.ctx(), 0.0);
        return message(ui, "These lyrics aren't synced");
    }
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut h);
        lyrics.provider.key().hash(&mut h);
        // A download's submitter arrives after its lyrics.
        lyrics.unison.hash(&mut h);
        app.theme_id.hash(&mut h);
        app.lyric_prefs.target.hash(&mut h);
        h.finish()
    };
    if app.mini.lyric_key != key || app.mini.lyric_lines.is_none() {
        app.mini.lyric_key = key;
        app.mini.lyric_view.reset();
        // Keep the songwriters and Unison credit: the renderer appends them after the
        // last line, and the lyrics must carry their attribution here too.
        app.mini.lyric_lines = Some(lyrics.clone());
    }
    let full = app.mini.lyric_lines.as_ref().expect("the lyrics were cached above");
    let (pos, playing) = song_pos(app);
    let pos = app.lyric_clock.tick(pos, playing, now, app.audio.status.speed() as f64);
    let off = app.lyric_prefs.offset(id, lyrics.provider, lyrics.sync == crate::lyrics::Sync::Word);
    let t = pos - off;
    // Unison's credit gets its turn before a crossfade can take the song away.
    let t = credit_due(app, lyrics, t, off).map_or(t, |end| t.max(end + 0.05));
    // The whole lyrics are fed to the renderer, so its normal scroll runs between lines.
    // With the chrome showing, the band is only the line being sung: the next line rolls
    // through during the transition, but at rest only the active line is in the card. With
    // the chrome hidden, the band opens to the whole card and the neighbours show, fading
    // toward its edges like the normal player.
    let target_h = if app.mini.lyric_h > 0.0 { (app.mini.lyric_h + 12.0).min(area.height()) } else { 96.0_f32.min(area.height()) };
    let one_h = ui.ctx().animate_value_with_time(egui::Id::new(("mini-lyric-band", key)), target_h, 0.2);
    let band_h = egui::lerp(one_h..=area.height(), open.clamp(0.0, 1.0));
    let band = Rect::from_center_size(area.center(), vec2(area.width(), band_h));
    let mut line_ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
    line_ui.set_clip_rect(band.intersect(area));
    let frame = crate::ui::karaoke::Frame {
        lyrics: full,
        key,
        roman: Vec::new(),
        trans: Vec::new(),
        t,
        playing,
        now,
        rect: area,
        style: &app.look().lyrics,
        accent: app.accent_color(),
        centered: true,
        own: crate::ui::karaoke::Own {
            scale: app.lyric_prefs.text_scale,
            weight: None,
            size: None,
            anchor: None,
            padding: None,
            // The card goes light in light mode: its lyrics go black to stay readable.
            ink: theme::light().then_some(Color32::BLACK),
            follow: false,
            active_row: false,
        },
        glow_boost: if app.lyric_prefs.glow_boost { app.lyric_prefs.glow_strength } else { 0.0 },
        light: false,
        soft: true,
    };
    let mut view = std::mem::take(&mut app.mini.lyric_view);
    let out = view.show(&mut line_ui, frame);
    app.mini.lyric_view = view;
    if let Some(s) = out.seek && app.mix_hold().is_none() {
        // A line clicked in the card seeks like one in Now playing: leave any reader
        // scrolling behind, and put the line's time on the player's clock.
        let at = s + app.lyric_prefs.offset(id, full.provider, full.sync == crate::lyrics::Sync::Word) + app.audio.status.latency().as_secs_f64();
        app.mini.lyric_view.resume();
        app.actions.push(Action::Seek(at.max(0.0) as f32));
    }
    app.mini.set_card_lyric_height(ui.ctx(), out.active_h);
    if out.animating {
        crate::ui::pace::repaint_after(ui.ctx(), Duration::from_millis(16));
    }
}

/// The pill's card: where it's playing from, the cover, song details and the like,
/// a seek bar with the times, shuffle / previous / play / next / repeat, and volume.
pub(super) fn card_body(app: &mut App, ui: &mut Ui, cr: Rect, now: f64) {
    let ctx = ui.ctx().clone();
    let (l, rt, top) = (cr.left() + 18.0, cr.right() - 18.0, cr.top());
    let track = shown_track(app);
    let enabled = track.is_some();
    let button = |ui: &mut Ui, c: Pos2, glyph: char, size: f32, name: &str, active: bool| {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_center_size(c, Vec2::splat(size + 16.0))));
        widgets::icon_button(&mut child, glyph, size, name, active)
    };

    // In lyrics mode the card can be just the lyrics: its top bar and player controls
    // slide away until the pointer comes back, and a moment after it leaves.
    let lyrics_mode = app.mini.lyrics && enabled;
    let wants_autohide = lyrics_mode && app.mini.lyrics_autohide && !ctx.input(|i| i.has_touch_screen());
    // Only while a line is there to keep the card's company: messages and the lead-in
    // before the first line keep the bars. A song change keeps the old answer for its
    // first frame, so the chrome doesn't flash back in.
    let autohide = wants_autohide && app.mini.lyric_h > 0.0;
    let hovered = ctx.pointer_hover_pos().is_some_and(|p| cr.contains(p));
    if hovered {
        app.mini.chrome_at = now;
    }
    let lingering = now - app.mini.chrome_at < 0.35;
    // The header uses generated widget IDs; retain them for the next frame's focus check.
    let header_focus = egui::Id::new("mini-card-header-focus");
    let focused = ctx.memory(|m| m.focused()).is_some_and(|id| {
        ["prev", "play", "next", "card", "close"].iter().any(|k| pill_btn(k) == id)
            || ctx.data(|d| d.get_temp::<Vec<egui::Id>>(header_focus)).is_some_and(|ids| ids.contains(&id))
    });
    let target = !autohide || hovered || focused || lingering || app.toast.is_some();
    // One value drives both bars and the lyric area, so they leave and the line recentres
    // as a single motion. Not auto-hiding, it's held fully out.
    let chrome = theme::anim_bool(&ctx, "mini-chrome", target, if wants_autohide { 0.32 } else { 0.0 }).clamp(0.0, 1.0);
    // With the chrome out of the way, the lyrics open from the active line to the whole
    // card; hovering closes them again as the bars come back.
    let open = if wants_autohide { 1.0 - chrome } else { 0.0 };
    if autohide && !hovered && lingering {
        ctx.request_repaint_after(Duration::from_secs_f64(0.35 - (now - app.mini.chrome_at)));
    }

    let mut header_ids = Vec::new();
    if chrome > 0.001 {
        let mut header_ui = ui.new_child(egui::UiBuilder::new().max_rect(cr));
        header_ui.set_clip_rect(cr.intersect(ui.clip_rect()));
        header_ui.multiply_opacity(chrome);
        // Faded out, its buttons mustn't take clicks meant for the lyrics.
        if chrome < 0.5 {
            header_ui.visuals_mut().disabled_alpha = 1.0;
            header_ui.disable();
        }
        let ui = &mut header_ui;
        let mut header_button = |ui: &mut Ui, c, glyph, size, name, active| {
            let resp = button(ui, c, glyph, size, name, active);
            header_ids.push(resp.id);
            resp.clicked()
        };
        // Where it's playing from (its name opens it in the full window); keep on top, the full
        // window and back to the pill beside it.
        let head = top + 30.0 - (1.0 - chrome) * HEADER_H;
        if header_button(ui, pos2(rt - 8.0, head), if app.mini.up { icon::CHEVRON_DOWN } else { icon::CHEVRON_UP }, 16.0, "Less", false) {
            app.mini.set_card(&ctx, false);
        }
        if header_button(ui, pos2(rt - 42.0, head), icon::MAXIMIZE_2, 14.0, "Full window (Ctrl+M)", false) {
            app.actions.push(Action::Mini(false));
        }
        let pinned = app.mini.pinned;
        if header_button(ui, pos2(rt - 76.0, head), if pinned { icon::PIN } else { icon::PIN_OFF }, 14.0, if pinned { "Stop keeping on top" } else { "Keep on top" }, pinned) {
            app.mini.set_pinned(&ctx, !pinned);
        }
        let lyrics = app.mini.lyrics;
        let mic = pos2(rt - 110.0, head);
        if header_button(ui, mic, icon::MIC_VOCAL, 14.0, "Lyrics", lyrics) && enabled {
            app.mini.lyrics = !lyrics;
        }
        let head_w = rt - 134.0 - l;
        // A toast ("Only the host can shuffle the jam", "Sign in to like songs") takes the header's place while
        // it lasts, kept through its fade-out.
        let toast_id = egui::Id::new("card-toast");
        if let Some((msg, _)) = &app.toast {
            ctx.data_mut(|d| d.insert_temp(toast_id, msg.clone()));
        }
        // Still opening: whatever the toast is now, without fading out an old one.
        if !ui.is_enabled() {
            ctx.animate_bool_with_time(egui::Id::new(toast_id), app.toast.is_some(), 0.0);
        }
        let tt = theme::anim_bool(&ctx, toast_id, app.toast.is_some(), 0.2).clamp(0.0, 1.0);
        if let Some(msg) = ctx.data(|d| d.get_temp::<String>(toast_id)).filter(|_| tt > 0.0) {
            let g = ui.painter().layout(msg, theme::semibold(13.0), theme::text().gamma_multiply(tt), head_w);
            ui.painter().galley(pos2(l, head - g.size().y / 2.0 + 4.0 * (1.0 - tt)), g, theme::text());
        }
        // Faded under the toast, and not clickable once it has mostly taken over.
        let live = tt < 0.5;
        {
            let mut from_ui = ui.new_child(egui::UiBuilder::new().max_rect(cr));
            from_ui.multiply_opacity(1.0 - tt);
            let ui = &mut from_ui;
            match app.playing_from() {
                Some((label, name, target)) => {
                    text_at(ui, pos2(l, head - 16.0), label, theme::regular(11.0), theme::text_faint(), head_w);
                    let (nr, elided) = widgets::text_at_elided(ui, pos2(l, head - 1.0), &name, theme::semibold(13.0), theme::text(), head_w);
                    let sense = if live { Sense::click() } else { Sense::hover() };
                    let resp = named(ui.interact(nr, ui.id().with("card-from"), sense), &name);
                    if live { header_ids.push(resp.id); }
                    let resp = if live { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
                    let resp = if elided { resp.on_hover_text(&name) } else { resp };
                    if resp.hovered() && live {
                        ui.painter().hline(nr.x_range(), nr.bottom(), egui::Stroke::new(1.0, theme::text()));
                    }
                    if resp.clicked() {
                        // Liked Music is Library › Songs, where it was played from.
                        let liked = matches!(&target, crate::model::Target::Playlist(id) if id == crate::ui::lists::LIKED_MUSIC);
                        app.actions.push(Action::Mini(false));
                        app.actions.push(if liked { Action::Go(crate::ui::Page::Library(crate::ui::LibTab::Songs)) } else { Action::Open(target) });
                    }
                }
                None => {
                    text_at(ui, pos2(l, head - 8.0), "Now playing", theme::semibold(13.0), theme::text_dim(), head_w);
                }
            }
        }
    }

    ctx.data_mut(|d| d.insert_temp(header_focus, header_ids));

    if lyrics_mode {
        let bar = Rect::from_min_max(pos2(cr.left() + 7.0, cr.bottom() - 12.0 - 56.0), pos2(cr.right() - 7.0, cr.bottom() - 12.0));
        // The lyrics take the room the chrome leaves. With it out, equal insets top and
        // bottom put the line being sung at the card's own centre.
        let area_top = egui::lerp(top + HEADER_H..=top + 12.0, 1.0 - chrome);
        let area_bottom = egui::lerp(bar.top() - 8.0..=cr.bottom() - 12.0, 1.0 - chrome);
        let area = Rect::from_min_max(pos2(l, area_top), pos2(cr.right() - 38.0, area_bottom));
        card_lyrics(app, ui, area, open, now);
        // The same capsule as the collapsed pill, sliding out the bottom of the card.
        if chrome > 0.001 {
            let bar = bar.translate(vec2(0.0, (1.0 - chrome) * (bar.height() + 16.0)));
            ui.painter().rect_filled(bar, bar.height() / 2.0, theme::panel(0.4).gamma_multiply(chrome));
            ui.painter().rect_stroke(bar, bar.height() / 2.0, egui::Stroke::new(1.0, theme::glass(0.16).gamma_multiply(chrome)), egui::StrokeKind::Inside);
            let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar));
            bar_ui.set_clip_rect(bar.intersect(ui.clip_rect()));
            bar_ui.multiply_opacity(chrome);
            // Faded out, its buttons mustn't take clicks meant for the lyrics.
            if chrome < 0.5 {
                bar_ui.visuals_mut().disabled_alpha = 1.0;
                bar_ui.disable();
            }
            pill_row(app, &mut bar_ui, bar, 1.0, None, now, true, true);
        }
        // The right edge sets the volume: no slider in the card's lyrics.
        let zone = Rect::from_min_max(pos2(cr.right() - 36.0, area_top), pos2(cr.right() - 6.0, area_bottom));
        let zresp = ui.interact(zone, ui.id().with("card-vol"), Sense::hover());
        let scroll = if zresp.hovered() { ui.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
        if scroll != 0.0 {
            let vol = (app.audio.volume() + scroll / 600.0).clamp(0.0, 1.0);
            app.audio.set_volume(vol);
            app.mini.volume_at = now + 1.2;
        }
        let show = zresp.hovered() || now < app.mini.volume_at;
        if show {
            let vol = app.audio.volume();
            let alpha = if zresp.hovered() { 1.0 } else { ((app.mini.volume_at - now) / 1.2).clamp(0.0, 1.0) as f32 };
            // A small percentage at the top of the strip, then the level itself.
            let pct = format!("{}%", (vol * 100.0).round() as u32);
            let g = widgets::galley(ui, &pct, theme::regular(10.0), theme::text().gamma_multiply(alpha), zone.width());
            let tag = Rect::from_center_size(pos2(zone.center().x, zone.top() + g.size().y / 2.0 + 3.0), g.size() + vec2(6.0, 3.0));
            ui.painter().rect_filled(tag, 3.0, theme::shade(0.75).gamma_multiply(alpha));
            ui.painter().galley(pos2(tag.center().x - g.size().x / 2.0, tag.center().y - g.size().y / 2.0), g, theme::text().gamma_multiply(alpha));
            let track = Rect::from_min_max(pos2(zone.center().x - 1.5, tag.bottom() + 6.0), pos2(zone.center().x + 1.5, zone.bottom() - 8.0));
            ui.painter().rect_filled(track, 1.5, theme::glass(0.25 * alpha));
            let fill = Rect::from_min_max(pos2(track.left(), track.bottom() - track.height() * vol), track.max);
            ui.painter().rect_filled(fill, 1.5, theme::with_alpha(app.accent_color(), alpha));
            if !zresp.hovered() {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
        }
        return;
    }

    // The cover, title, artists, album and the like.
    let art = Rect::from_min_size(pos2(l, top + 60.0), Vec2::splat(68.0));
    match &track {
        Some(t) => paint_cover(ui, art, &t.thumbs, theme::thumb_radius() + 4.0, 1.0),
        None => {
            ui.painter().rect_filled(art, theme::thumb_radius() + 4.0, theme::glass(0.08));
            icon_at(ui, art.center(), icon::MUSIC, 26.0, theme::text_faint());
        }
    }
    // The cover is the card's play/pause: a click there, and again to carry on.
    let art_hit = ui.interact(art, ui.id().with("card-art"), Sense::click());
    let art_hit = named(art_hit, if app.playing() { "Pause" } else { "Play" });
    let art_hit = if enabled { art_hit.on_hover_cursor(egui::CursorIcon::PointingHand) } else { art_hit };
    if art_hit.clicked() && enabled {
        app.toggle();
    }
    let x0 = art.right() + 14.0;
    let text_w = (rt - 34.0 - x0).max(20.0);
    match &track {
        Some(t) => {
            let tr = widgets::title_at(ui, pos2(x0, art.top() + 6.0), &t.title, t.explicit, theme::semibold(15.0), theme::text(), text_w);
            named(ui.interact(tr, ui.id().with("card-title"), Sense::hover()), &widgets::song_name(&t.title, t.explicit)).on_hover_text(&t.title);
            text_at(ui, pos2(x0, art.top() + 27.0), &t.artist_line(), theme::regular(12.5), theme::text_dim(), text_w);
            if let Some(album) = &t.album {
                text_at(ui, pos2(x0, art.top() + 45.0), &album.name, theme::regular(12.0), theme::text_faint(), text_w);
            }
        }
        None => {
            text_at(ui, pos2(x0, art.center().y - 9.0), "Nothing playing", theme::semibold(15.0), theme::text_dim(), text_w);
        }
    }
    if let Some(t) = &track {
        // Keep the displayed song rateable during a handoff. Otherwise use the
        // song version if it is standing in for a music video.
        let t = if app.mix_hold().is_some() { t } else { app.playing_track().unwrap_or(t) };
        let liked = app.song_is_liked(&t.id);
        let lpos = pos2(rt - 8.0, art.center().y);
        let lresp = ui.interact(Rect::from_center_size(lpos, Vec2::splat(32.0)), ui.id().with(("card-like", &t.id, app.generation)), Sense::click());
        let name = if liked { "Remove like" } else { "Like" };
        let lresp = named(lresp, name).on_hover_cursor(egui::CursorIcon::PointingHand);
        let gesture = crate::ui::ratings::like_gesture(ui, &lresp, (&t.id, app.generation), liked, None);
        let lh = theme::anim_bool(&ctx, lresp.id.with("h"), lresp.hovered(), 0.15);
        let pop = theme::anim_bool(&ctx, ("liked", &t.id), liked, 0.3);
        // A liked song keeps a soft disc behind its star, as the player bar's does.
        let disc = (0.17 * pop + 0.10 * lh).min(0.30);
        if disc > 0.0 {
            ui.painter().circle_filled(lpos, 16.0, theme::glass(disc));
        }
        let size = RATING_ICON_SIZE * (1.0 + 0.25 * (pop * std::f32::consts::PI).sin());
        let tint = theme::lerp_color(theme::lerp_color(theme::text_dim(), theme::text(), lh), app.accent_color(), pop);
        glyphs::draw(ui, lpos, size, glyphs::STAR, tint);
        if pop > 0.0 {
            glyphs::draw(ui, lpos, size, glyphs::STAR_FILLED, theme::with_alpha(app.accent_color(), pop * (1.0 - gesture.progress)));
        }
        if gesture.hint {
            crate::ui::ratings::unlike_hint(ui, &lresp);
        }
        if gesture.activate {
            let track = t.clone();
            app.actions.push(Action::Like(track, !liked));
        }
    }

    card_seek(app, ui, Rect::from_min_max(pos2(l, top + 146.0), pos2(rt, top + 146.0)), track.as_ref());

    // Shuffle, previous, play, next, repeat.
    let cy = top + 192.0;
    let cx = cr.center().x;
    let spos = pos2(cx - 104.0, cy);
    if button(ui, spos, icon::SHUFFLE, 16.0, "Shuffle", app.queue.shuffled()).clicked() {
        app.shuffle_toggle();
    }
    if app.queue.shuffled() {
        ui.painter().circle_filled(spos + vec2(0.0, 15.0), 2.0, app.accent_color());
    }
    if button(ui, pos2(cx - 54.0, cy), icon::SKIP_BACK, 20.0, "Previous", false).clicked() && enabled {
        app.prev();
    }
    if button(ui, pos2(cx + 54.0, cy), icon::SKIP_FORWARD, 20.0, "Next", false).clicked() && enabled {
        app.next();
    }
    use crate::ui::Repeat;
    let (rep_icon, rep_on) = match app.queue.repeat {
        Repeat::Off => (icon::REPEAT, false),
        Repeat::All => (icon::REPEAT, true),
        Repeat::One => (icon::REPEAT_1, true),
    };
    let rpos = pos2(cx + 104.0, cy);
    if button(ui, rpos, rep_icon, 16.0, "Repeat", rep_on).clicked() {
        app.queue.repeat = match app.queue.repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
    }
    if rep_on {
        ui.painter().circle_filled(rpos + vec2(0.0, 15.0), 2.0, app.accent_color());
    }
    let playing = app.playing();
    let pr = Rect::from_center_size(pos2(cx, cy), Vec2::splat(44.0));
    let presp = named(ui.interact(pr, ui.id().with("card-play"), Sense::click()), if playing { "Pause" } else { "Play" }).on_hover_cursor(egui::CursorIcon::PointingHand);
    let ph = theme::anim_bool(&ctx, presp.id.with("h"), presp.hovered(), 0.15);
    let scale = if presp.is_pointer_button_down_on() { 0.92 } else { 1.0 + 0.05 * ph };
    ui.painter().circle_filled(pr.center(), 22.0 * scale, if theme::light() { theme::text() } else { Color32::WHITE });
    play_glyph(app, ui, pr.center(), 1.15, theme::on_text(), now);
    widgets::focus_ring(ui, &presp, pr, 22.0);
    if presp.clicked() && enabled {
        app.toggle();
    }

    // Volume: the speaker mutes, the slider sets it.
    let vy = top + 232.0;
    let vol = app.audio.volume();
    let vglyph = if vol == 0.0 { icon::VOLUME_X } else if vol < 0.5 { icon::VOLUME_1 } else { icon::VOLUME_2 };
    if button(ui, pos2(l + 6.0, vy), vglyph, 16.0, if vol == 0.0 { "Unmute" } else { "Mute" }, false).clicked() {
        toggle_mute(app, ui);
    }
    crate::ui::shell::volume_slider(app, ui, Rect::from_min_max(pos2(l + 30.0, vy - 10.0), pos2(rt, vy + 10.0)), "card-vol");
}

/// Mute, keeping the volume to go back to, or go back to it.
pub(super) fn toggle_mute(app: &mut App, ui: &Ui) {
    let vol = app.audio.volume();
    let stash = crate::ui::shell::unmute_id();
    if vol > 0.0 {
        ui.data_mut(|d| d.insert_temp(stash, vol));
        app.audio.set_volume(0.0);
    } else {
        app.audio.set_volume(ui.data(|d| d.get_temp::<f32>(stash)).unwrap_or(0.6));
    }
}

/// The card's seek bar along `line`, with the time so far and the song's length under it.
pub(super) fn card_seek(app: &mut App, ui: &mut Ui, line: Rect, track: Option<&crate::model::Track>) {
    let held = app.mix_hold().is_some();
    let total = song_length(app, track);
    let pos = app.seek_drag.filter(|_| !held).unwrap_or(song_progress(app, total)).min(total.max(0.0));
    let resp = ui.interact(line.expand2(vec2(4.0, 9.0)), ui.id().with("card-seek"), if held { Sense::hover() } else { Sense::click_and_drag() });
    let resp = if total > 0.0 && !held { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    resp.widget_info(|| egui::WidgetInfo::slider(total > 0.0 && !held, pos as f64, "Seek"));
    if !held { app.seek_wheel.hover(&resp); }
    let h = theme::anim_bool(ui.ctx(), "card-seek-h", total > 0.0 && !held && (resp.hovered() || resp.dragged()), 0.15);
    let thick = 4.0 + 2.0 * h;
    let bar = Rect::from_center_size(line.center(), vec2(line.width(), thick));
    ui.painter().rect_filled(bar, thick / 2.0, theme::glass(0.18));
    let frac = if total > 0.0 { pos / total } else { 0.0 };
    let fill = Rect::from_min_size(bar.min, vec2(bar.width() * frac, thick));
    ui.painter().rect_filled(fill, thick / 2.0, app.accent_color());
    if h > 0.0 {
        ui.painter().circle_filled(pos2(fill.right(), bar.center().y), 6.0 * h, theme::text());
    }
    let font = theme::regular(11.0);
    widgets::time_at(ui, pos2(bar.left(), bar.bottom() + 7.0), egui::Align2::LEFT_TOP, &fmt_time(pos as u32), font.clone(), theme::text_faint());
    let g = widgets::time_galley(ui, &crate::ui::fmt_end(pos, total, app.time_left), font.clone(), theme::text_faint());
    let r = Rect::from_min_size(pos2(bar.right() - g.size().x, bar.bottom() + 7.0), g.size());
    // With no length yet there's no time left to show: just the 0:00.
    if total > 0.0 {
        // As wide as it gets (all the time left), so a second click doesn't land on the card
        // (a double click there opens the main window).
        let w = widgets::time_galley(ui, &crate::ui::fmt_end(0.0, total, true), font, theme::text_faint()).size().x;
        // Below the seek line's own hit, so a click just under its end still seeks.
        let hit = Rect::from_min_max(pos2(bar.right() - w, r.top().max(resp.rect.bottom())), r.max);
        widgets::time_toggle(ui, hit, r.min, g, [theme::text_faint(), theme::text()], &mut app.time_left);
    } else {
        ui.painter().galley(r.min, g, theme::text_faint());
    }
    let at = |p: Pos2| ((p.x - bar.left()) / bar.width()).clamp(0.0, 1.0) * total;
    if !held && total > 0.0
        && let Some(p) = resp.interact_pointer_pos()
    {
        if resp.dragged() {
            app.seek_drag = Some(at(p));
        }
        if resp.drag_stopped() || resp.clicked() {
            app.seek_drag = None;
            app.actions.push(Action::Seek(at(p)));
        }
    }
}

/// Picture in picture: the video filling the window (its cover for a song that plays
/// after it). Pointed at, previous / play / next over it, pin, the full window and close
/// at the top right, and a seek line. Drag to move, double-click for the full window.
pub fn video_pip(app: &mut App, ui: &mut Ui, now: f64) {
    let ctx = ui.ctx().clone();
    let r = ctx.content_rect();
    if titlebar::drag_strip(ui, r, "pip").double_clicked() {
        app.actions.push(Action::Mini(false));
    }
    ui.painter().rect_filled(r, 0.0, Color32::BLACK);
    let track = app.current().cloned();
    let video = app.shown_video().cloned();
    let frame = video.as_ref().and_then(|t| crate::ui::nowplaying::video_frame(app, &ctx, t));
    // The window takes its shape (see `keep_shape`); a song without a video leaves it be.
    app.mini.video_shape = frame.as_ref().map(|tex| tex.size_vec2()).filter(|s| s.x > 0.0 && s.y > 0.0).map(|s| s.x / s.y);
    match (&frame, &video, &track) {
        (Some(tex), _, _) => {
            let size = tex.size_vec2();
            let fit = size * (r.width() / size.x).min(r.height() / size.y);
            egui::Image::from_texture((tex.id(), fit)).paint_at(ui, Rect::from_center_size(r.center(), fit));
        }
        (None, Some(v), _) => {
            let fit = vec2(16.0, 9.0) * (r.width() / 16.0).min(r.height() / 9.0);
            crate::ui::nowplaying::video_placeholder(ui, Rect::from_center_size(r.center(), fit), v, 0.0);
        }
        (None, None, Some(t)) => paint_cover(ui, Rect::from_center_size(r.center(), Vec2::splat(r.height() - 24.0)), &t.thumbs, theme::thumb_radius() + 2.0, 1.0),
        (None, None, None) => icon_at(ui, r.center(), icon::MUSIC, 32.0, theme::text_faint()),
    }

    // The controls, while pointed at (or one has the keyboard).
    let keys = ["prev", "play", "next", "pin", "full", "close"];
    let btn_id = |key: &str| egui::Id::new(("pip-btn", key));
    let focused = ctx.memory(|m| m.focused()).is_some_and(|f| keys.iter().any(|k| btn_id(k) == f));
    let over = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| r.contains(p));
    let reveal = theme::anim_bool(&ctx, "pip-controls", over || focused, 0.15);
    if reveal <= 0.0 {
        return;
    }
    ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha((110.0 * reveal) as u8));
    let enabled = track.is_some();
    let btn = |ui: &mut Ui, c: Pos2, side: f32, key: &str, name: &str| -> egui::Response {
        let b = Rect::from_center_size(c, Vec2::splat(side));
        let resp = named(ui.interact(b, btn_id(key), Sense::click()), name).on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand);
        let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
        if h > 0.0 {
            ui.painter().circle_filled(c, side / 2.0, Color32::WHITE.gamma_multiply(0.16 * h * reveal));
        }
        if resp.has_focus() {
            ui.painter().circle_stroke(c, side / 2.0 - 1.0, egui::Stroke::new(1.5, Color32::WHITE));
        }
        resp
    };
    // Not while still fading in: a quick click there was meant for the window.
    let live = |resp: &egui::Response| resp.clicked() && (reveal > 0.5 || resp.has_focus());
    let white = Color32::WHITE.gamma_multiply(reveal);

    // Previous, play, next, in the middle.
    let c = r.center();
    let gap = (r.width() * 0.16).clamp(48.0, 84.0);
    let prev = btn(ui, c - vec2(gap, 0.0), 44.0, "prev", "Previous");
    glyphs::draw(ui, c - vec2(gap, 0.0), 22.0, glyphs::PREVIOUS, white);
    if live(&prev) && enabled {
        app.prev();
    }
    let next = btn(ui, c + vec2(gap, 0.0), 44.0, "next", "Next");
    glyphs::draw(ui, c + vec2(gap, 0.0), 22.0, glyphs::NEXT, white);
    if live(&next) && enabled {
        app.next();
    }
    let play = btn(ui, c, 56.0, "play", if app.playing() { "Pause" } else { "Play" });
    ui.painter().circle_filled(c, 26.0, white);
    play_glyph(app, ui, c, 1.3, Color32::BLACK.gamma_multiply(reveal), now);
    if live(&play) && enabled {
        app.toggle();
    }

    // Top right: close (with no system frame to have one), the full window, pin.
    let mut x = r.right() - 22.0;
    let mut corner = |ui: &mut Ui, glyph: char, key: &str, name: &str| -> bool {
        let resp = btn(ui, pos2(x, r.top() + 22.0), 32.0, key, name);
        icon_at(ui, pos2(x, r.top() + 22.0), glyph, 16.0, white);
        x -= 36.0;
        live(&resp)
    };
    if titlebar::custom() && corner(ui, icon::X, "close", "Close") {
        close_window(app, &ctx);
    }
    if corner(ui, icon::MAXIMIZE_2, "full", "Full window (Ctrl+M)") {
        app.actions.push(Action::Mini(false));
    }
    let pinned = app.mini.pinned;
    if corner(ui, if pinned { icon::PIN } else { icon::PIN_OFF }, "pin", if pinned { "Stop keeping on top" } else { "Keep on top" }) {
        app.mini.set_pinned(&ctx, !pinned);
    }

    let mut faded = ui.new_child(egui::UiBuilder::new().max_rect(r));
    faded.multiply_opacity(reveal);
    seek_line(app, &mut faded, r, track.as_ref());
}

/// What the mini player's × does.
pub(super) fn close_window(app: &mut App, ctx: &egui::Context) {
    match CLOSE {
        CloseButton::LikeFullWindow => ctx.send_viewport_cmd(ViewportCommand::Close),
        CloseButton::Expand => app.actions.push(Action::Mini(false)),
    }
}

/// The song's length in seconds: the audio's, else what it's listed with, else 0. An
/// Automix handoff keeps the outgoing song's own length while it's still the louder.
pub(super) fn song_length(app: &App, track: Option<&crate::model::Track>) -> f32 {
    if let Some(h) = app.mix_hold() {
        return h.total;
    }
    app.audio.status.duration().map(|d| d.as_secs_f32()).or(track.and_then(|t| t.duration).map(|d| d as f32)).unwrap_or(0.0)
}

/// The song's progress in seconds: an Automix handoff's outgoing position while its
/// first half is still the one playing, else the player's.
pub(super) fn song_progress(app: &App, total: f32) -> f32 {
    if let Some(h) = app.mix_hold() {
        return app.mix_hold_pos(h);
    }
    app.audio.status.position_smooth().as_secs_f32().min(total.max(0.0))
}

/// A line along the bottom; thicker on hover, with the time under the pointer.
pub(super) fn seek_line(app: &mut App, ui: &mut Ui, r: Rect, track: Option<&crate::model::Track>) {
    let status = app.audio.status.clone();
    let hold = app.mix_hold().map(|h| (h.total, app.mix_hold_pos(h)));
    let total = match &hold {
        Some((total, _)) => *total,
        None => status.duration().map(|d| d.as_secs_f32()).or(track.and_then(|t| t.duration).map(|d| d as f32)).unwrap_or(0.0),
    };
    let smooth = match &hold {
        Some((_, pos)) => *pos,
        None => status.position_smooth().as_secs_f32(),
    };
    let held = hold.is_some();
    let pos = app.seek_drag.unwrap_or(smooth).min(total.max(0.0));
    // Runs the window's full width, like Apple's strip; the corner radius is small
    // enough that the bottom edge rounds it off on its own. The band is taller than
    // the line — and clear of the transport above it — so a press anywhere near the
    // line lands on the seek, however imprecise the pointer (a trackpad especially).
    let (l, rr) = (r.left(), r.right());
    let hit = Rect::from_min_max(pos2(l, r.bottom() - SEEK_BAND), pos2(rr, r.bottom()));
    let resp = ui.interact(hit, ui.id().with("mini-seek"), if held { Sense::hover() } else { Sense::click_and_drag() });
    let resp = if total > 0.0 && !held { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    resp.widget_info(|| egui::WidgetInfo::slider(total > 0.0 && !held, pos as f64, "Seek"));
    app.seek_wheel.hover(&resp);
    let h = theme::anim_bool(ui.ctx(), "mini-seek-h", total > 0.0 && !held && (resp.hovered() || resp.dragged()), 0.15);
    let thick = 4.0 + 3.0 * h;
    let line = Rect::from_min_max(pos2(l, r.bottom() - thick), pos2(rr, r.bottom()));
    ui.painter().rect_filled(line, 0.0, theme::glass(0.2));
    let frac = if total > 0.0 { pos / total } else { 0.0 };
    ui.painter().rect_filled(Rect::from_min_size(line.min, vec2(line.width() * frac, thick)), 0.0, app.accent_color());
    let at = |p: Pos2| ((p.x - l) / (rr - l).max(1.0)).clamp(0.0, 1.0) * total;
    if h > 0.0
        && let Some(p) = resp.hover_pos().or(resp.interact_pointer_pos())
    {
        // With the time left on, what would be left from there.
        let txt = crate::ui::fmt_running(at(p), total, app.time_left);
        let g = widgets::time_galley(ui, &txt, theme::semibold(11.5), Color32::WHITE);
        let half = g.size().x / 2.0 + 6.0;
        let x = p.x.clamp(r.left() + half + 2.0, r.right() - half - 2.0);
        let bg = Rect::from_center_size(pos2(x, line.top() - 13.0), g.size() + vec2(12.0, 5.0));
        ui.painter().rect_filled(bg, 5.0, theme::shade(0.8).gamma_multiply(h));
        ui.painter().galley(bg.min + vec2(6.0, 2.5), g, Color32::WHITE.gamma_multiply(h));
    }
    if total > 0.0
        && let Some(p) = resp.interact_pointer_pos()
    {
        if resp.dragged() {
            app.seek_drag = Some(at(p));
        }
        if resp.drag_stopped() || resp.clicked() {
            app.seek_drag = None;
            app.actions.push(Action::Seek(at(p)));
        }
    }
}

