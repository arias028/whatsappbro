use super::*;

pub(in crate::ui) fn lyrics_panel(app: &mut App, ui: &mut Ui, rect: Rect, now: f64, centered: bool) {
    // Lent out for the frame rather than cloned (the drawing needs `app` mutably).
    let Some((id, set)) = app.lyrics.take() else {
        ui.add_space(rect.height() * 0.35);
        ui.vertical_centered(|ui| {
            ui.spinner();
            ui.label(egui::RichText::new("Loading lyrics…").color(theme::text_dim()));
        });
        return;
    };
    if let Some(lyrics) = app.lyric_prefs.choose(&id, &set).and_then(|p| set.get(p)) {
        let panel = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 4.0));
        if lyrics.sync == Sync::None {
            plain_lyrics(app, ui, panel, lyrics);
        } else {
            synced(app, ui, panel, &id, lyrics, now, centered);
        }
    } else {
        ui.add_space(rect.height() * 0.4);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new("No lyrics found for this song").font(theme::semibold(20.0)).color(theme::text_dim()));
        });
    }
    app.lyrics = Some((id, set));
}

/// Romanization and translation for each line, the way the extension picks them: what
/// the lyrics ship (Apple-style TTML) first, then Unison/Google.
pub(in crate::ui) fn decorations<'a>(
    show_roman: bool,
    show_trans: bool,
    target: &'a str,
    extras: Option<&'a (String, String, String, crate::translate::Extras)>,
    id: &str,
    lyrics: &'a Lyrics,
) -> (Vec<Option<karaoke::Roman<'a>>>, Vec<Option<&'a str>>) {
    let extras = extras.filter(|(v, s, t, _)| v == id && s == lyrics.provider.key() && t == target).map(|(_, _, _, e)| e);
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    // A blank romanization would draw an empty pill box with nothing inside it.
    let worth = |r: &str, l: &crate::lyrics::Line| !r.trim().is_empty() && !same(r, &l.text);
    let roman = lyrics
        .lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if !show_roman || l.instrumental {
                return None;
            }
            if let Some(r) = l.romanization.as_deref().filter(|r| worth(r, l)) {
                return Some(if l.timed_roman.is_empty() { karaoke::Roman::Text(r) } else { karaoke::Roman::Timed(&l.timed_roman, r) });
            }
            let r = extras?.roman.get(i)?.as_deref()?;
            worth(r, l).then_some(karaoke::Roman::Text(r))
        })
        .collect();
    let trans = lyrics
        .lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if !show_trans || l.instrumental {
                return None;
            }
            let t = crate::ui::lyric_prefs::shipped_translation(l, target).or_else(|| extras?.trans.get(i)?.as_deref())?;
            (!same(t, &l.text)).then_some(t)
        })
        .collect();
    (roman, trans)
}

pub(in crate::ui) fn synced(app: &mut App, ui: &mut Ui, rect: Rect, id: &str, lyrics: &Lyrics, now: f64, narrow: bool) {
    // Settings › Appearance: the theme's lyrics with the blur and glow off, built once
    // per theme and kept on the App — the karaoke view caches its layout by the style's
    // address, so a fresh copy each frame would relayout every frame.
    if !app.lyric_fx && app.plain_style.as_ref().is_none_or(|(theme, _)| *theme != app.look().id) {
        let look = app.look();
        let mut plain = look.lyrics.clone();
        plain.blur = 0.0;
        plain.glow = 0.0;
        if let Some(css) = &mut plain.css {
            css.past = css.past.map(|[opacity, _]| [opacity, 0.0]);
            css.upcoming = css.upcoming.map(|[opacity, _]| [opacity, 0.0]);
        }
        app.plain_style = Some((look.id.clone(), plain));
    }
    let style = if app.lyric_fx {
        &app.look().lyrics
    } else {
        &app.plain_style.as_ref().expect("just built").1
    };
    let accent = app.accent_color();
    let centered = narrow || style.align == crate::preset::Align::Center;
    let playing = if app.mix_hold().is_some() { app.audio.status.outgoing_playing() } else { app.playing() };
    // Audible position: the device plays what the player hands it a buffer later. A
    // handoff's first half is still the outgoing song's tail, which lines up with it.
    let pos = match app.mix_hold() {
        Some(h) => app.mix_hold_pos(h) as f64 - app.audio.status.latency().as_secs_f64(),
        None => {
            let pos = app.audio.status.position_smooth().as_secs_f64();
            // A paused position already reflects the last heard audio or a seek target.
            if playing { pos - app.audio.status.latency().as_secs_f64() } else { pos }
        }
    };
    let pos = app.lyric_clock.tick(pos, playing, now, app.audio.status.speed() as f64);
    let t = pos - app.lyric_prefs.offset(id, lyrics.provider, lyrics.sync == Sync::Word);
    let (roman, trans) = decorations(
        app.show_roman,
        app.show_trans,
        &app.lyric_prefs.target,
        app.lyrics_extras.as_deref(),
        id,
        lyrics,
    );
    // The decoration strings only change when the song, its source, the theme or the
    // romanization/translation settings do; hashing all of them every frame of the
    // sweep was O(the lyrics' whole text). The identity is pointers and short strings.
    let identity = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::ptr::from_ref(lyrics).hash(&mut h);
        id.hash(&mut h);
        lyrics.provider.key().hash(&mut h);
        app.theme_id.hash(&mut h);
        app.show_roman.hash(&mut h);
        app.show_trans.hash(&mut h);
        app.lyric_prefs.target.hash(&mut h);
        app.lyrics_extras
            .as_ref()
            .map(std::sync::Arc::as_ptr)
            .hash(&mut h);
        h.finish()
    };
    let key = match app.decorations_key {
        Some((seen, key)) if seen == identity => key,
        _ => {
            let key = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                id.hash(&mut h);
                lyrics.provider.key().hash(&mut h);
                lyrics.unison.hash(&mut h);
                app.theme_id.hash(&mut h);
                for r in &roman {
                    match r {
                        Some(karaoke::Roman::Timed(_, s)) | Some(karaoke::Roman::Text(s)) => s.hash(&mut h),
                        None => 0u8.hash(&mut h),
                    }
                }
                trans.hash(&mut h);
                h.finish()
            };
            app.decorations_key = Some((identity, key));
            key
        }
    };
    let glow_boost = if app.lyric_prefs.glow_boost { app.lyric_prefs.glow_strength } else { 0.0 };
    let own = karaoke::Own { scale: app.lyric_prefs.text_scale, weight: None, size: None, anchor: None, padding: None, ink: None, follow: false, active_row: false };
    let frame = karaoke::Frame { lyrics, key, roman, trans, t, playing, now, rect, style, accent, centered, own, glow_boost, light: app.lyric_light, soft: false };
    // The view lives in `app`; the frame borrows `app` for decorations, so swap it out.
    let mut view = std::mem::take(&mut app.lyric_view);
    let out = if karaoke::dev_off("view") { karaoke::Out { seek: None, animating: true, user_scrolling: false, active_h: 0.0 } } else { view.show(ui, frame) };
    app.lyric_view = view;
    if let Some(s) = out.seek {
        app.actions.push(Action::Seek(s as f32));
    }
    if out.animating {
        if app.lyrics_full_rate {
            // As fast as the screen shows them: vsync, or `pace::frame`, sets the rate.
            ui.ctx().request_repaint();
        } else {
            // Smooth, without following a fast monitor: frame rate is the main CPU and GPU cost.
            crate::ui::pace::repaint_after(ui.ctx(), std::time::Duration::from_millis(16));
        }
    }
    // The extension's `.autoscroll-resume-button` (YouTube Music's rem is 10 px): a frosted
    // pill under the top edge in the lyrics font at 600, 1.75rem; padding .5rem 1rem;
    // white 5% fill, 1px white 10% border, radius 1rem, over a 5px backdrop blur (which
    // reads as about twice those on screen). It slides down from -3em to 2em as it fades
    // in, and its text glows on hover.
    let shown = theme::anim_bool(ui.ctx(), "lyr-resume", out.user_scrolling, 0.2);
    if shown > 0.0 {
        let font = theme::lyric_font(&style.font, crate::preset::Weight::Semibold, 17.5);
        let g = widgets::galley(ui, "Resume Autoscroll", font, Color32::WHITE, rect.width() - 40.0);
        let size = g.size() + vec2(20.0, 10.0) + Vec2::splat(2.0);
        let em = 17.5;
        let y = rect.top() + 8.0 + egui::lerp(-3.0 * em..=0.5 * em, theme::ease_out(shown));
        let r = Rect::from_min_size(pos2(rect.center().x - size.x / 2.0, y), size);
        let resp = ui.interact(r, ui.id().with("lyr-resume-btn"), if out.user_scrolling { Sense::click() } else { Sense::hover() });
        let resp = named(resp, "Resume Autoscroll").on_hover_cursor(egui::CursorIcon::PointingHand);
        let hover = theme::anim_bool(ui.ctx(), "lyr-resume-h", resp.hovered() && out.user_scrolling, 0.25);
        let p = ui.painter().with_clip_rect(rect.expand2(vec2(0.0, 4.0)));
        p.rect_filled(r, 10.0, theme::with_alpha(Color32::WHITE, 0.10 * shown));
        p.rect_stroke(r, 10.0, egui::Stroke::new(1.0, theme::with_alpha(Color32::WHITE, 0.2 * shown)), egui::StrokeKind::Inside);
        let at = r.center() - g.size() / 2.0;
        if hover > 0.0
            && let Some((tex, glow_rect, uv)) = app.lyric_view.text_glow(ui.ctx(), g.clone(), at, 15.0)
        {
            // `text-shadow: 0 0 1.5rem var(--blyrics-glow-color)`: a real blur of the letters.
            let glow = crate::preset::paint(&style.glow_color, accent);
            p.image(tex, glow_rect, uv, theme::with_alpha(glow, hover * shown));
        }
        p.galley_with_override_text_color(at, g, theme::with_alpha(Color32::WHITE, shown));
        if shown < 1.0 {
            ui.ctx().request_repaint();
        }
        if resp.clicked() {
            app.lyric_view.resume();
        }
    }
}

pub(in crate::ui) fn plain_lyrics(app: &mut App, ui: &mut Ui, rect: Rect, lyrics: &Lyrics) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    egui::ScrollArea::vertical().id_salt("plain-lyrics").auto_shrink(false).show(&mut child, |ui| {
        let cur = app.current().cloned();
        let sync_state = cur.as_ref().and_then(|t| app.lyrics_sync.as_ref().filter(|s| s.video_id == t.id).cloned());
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("These lyrics aren't synced").font(theme::regular(13.0)).color(theme::text_faint()));
            ui.add_space(8.0);
            if let Some(t) = cur.as_ref() {
                let busy = sync_state.as_ref().is_some_and(|s| s.busy);
                if busy {
                    if let Some(st) = sync_state.as_ref() {
                        ui.label(
                            egui::RichText::new(format!("Syncing {}% ({})", st.progress, st.stage))
                                .font(theme::semibold(12.5))
                                .color(Color32::from_rgb(120, 220, 150)),
                        );
                    }
                } else {
                    let btn_label = if sync_state.as_ref().is_some_and(|s| s.error.is_some()) {
                        "Retry sync"
                    } else {
                        "Sync lyrics"
                    };
                    if ui
                        .add(
                            egui::Button::new(egui::RichText::new(btn_label).font(theme::semibold(12.0)).color(Color32::WHITE))
                                .fill(Color32::from_white_alpha(28))
                                .corner_radius(8.0),
                        )
                        .clicked()
                    {
                        let plain_text = lyrics.lines.iter().map(|ln| ln.text.as_str()).collect::<Vec<_>>().join("\n");
                        let duration_ms = t
                            .duration
                            .map(|s| s as u64 * 1000)
                            .or_else(|| app.audio.status.duration().map(|d| d.as_millis() as u64));
                        app.lyrics_sync = Some(crate::ui::LyricsSyncUi {
                            video_id: t.id.clone(),
                            progress: 0,
                            stage: "starting".to_owned(),
                            error: None,
                            busy: true,
                        });
                        app.backend.request(crate::backend::Req::SyncLyrics {
                            video_id: t.id.clone(),
                            plain_lyrics: Some(plain_text),
                            title: t.title.clone(),
                            artist: t.artist_line(),
                            duration_ms,
                            force: false,
                        });
                    }
                }
            }
        });
        if let Some(st) = sync_state.as_ref() {
            if st.busy {
                ui.add_space(6.0);
                ui.add(
                    egui::ProgressBar::new(st.progress as f32 / 100.0)
                        .desired_width(220.0)
                        .desired_height(5.0)
                        .fill(Color32::from_rgb(90, 210, 130)),
                );
                ui.ctx().request_repaint();
            } else if let Some(err) = st.error.as_deref() {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!("Sync error: {err}"))
                        .font(theme::regular(12.0))
                        .color(Color32::from_rgb(255, 110, 110)),
                );
            }
        }
        ui.add_space(14.0);
        let style = &app.look().lyrics;
        let size = (32.0 * style.size.clamp(0.6, 1.6)).min(rect.width() / 12.5).max(18.0);
        for l in &lyrics.lines {
            let font = theme::lyric_font_for(&style.font, style.weight, size, &l.text);
            let color = theme::with_alpha(Color32::WHITE, 0.85);
            if crate::bidi::has_rtl(&l.text) {
                // Wrapped in reading order, each row in display order; RTL lines start on the right.
                let width = ui.available_width();
                let g = super::widgets::galley_wrapped(ui, &l.text, font, color, width, usize::MAX);
                let (r, _) = ui.allocate_exact_size(vec2(width, g.size().y), Sense::hover());
                let x = if crate::bidi::rtl_base(&l.text) { r.right() - g.size().x } else { r.left() };
                ui.painter().galley(pos2(x, r.top()), g, color);
            } else {
                ui.label(egui::RichText::new(&l.text).font(font).color(color));
            }
            ui.add_space(size * 0.25);
        }
        if let Some(c) = &lyrics.unison {
            ui.add_space(14.0);
            let text = |t: String| egui::RichText::new(t).font(theme::regular(11.5)).color(theme::text_faint());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (part, url) in karaoke::unison_parts(c) {
                    match url {
                        Some(url) => {
                            ui.add(egui::Hyperlink::from_label_and_url(text(part), url));
                        }
                        None => {
                            ui.label(text(part));
                        }
                    }
                }
            });
        }
        ui.add_space(80.0);
    });
}

/// Sync-type colours from the extension's dock (syllable, word, line, unsynced).
pub(in crate::ui) fn sync_color(k: SyncKind) -> Color32 {
    match k {
        SyncKind::Syllable => Color32::from_rgb(196, 160, 255),
        SyncKind::Word => Color32::from_rgb(130, 200, 255),
        SyncKind::Line => Color32::from_rgb(255, 205, 110),
        SyncKind::Unsynced => Color32::from_rgb(170, 170, 170),
    }
}

pub(in crate::ui) fn sync_label(k: SyncKind) -> &'static str {
    match k {
        SyncKind::Syllable => "Syllable synced",
        SyncKind::Word => "Word synced",
        SyncKind::Line => "Line synced",
        SyncKind::Unsynced => "Not synced",
    }
}

/// The ⋯ menu: the song's actions, and with lyrics showing, the source picker,
/// translation and romanization toggles, and this song's timing offset above them.
pub(in crate::ui) fn options_menu(app: &mut App, ui: &mut Ui, rect: Rect, track: &crate::model::Track, lyrics: bool, compact: bool) {
    let resp = ui.interact(rect, ui.id().with("np-options"), Sense::click());
    let resp = named(resp, "Options").on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered() || open, 0.12);
    // A round button, or one that fits the window buttons' notch.
    if compact {
        crate::ui::titlebar::notch_highlight(ui, rect, h, resp.is_pointer_button_down_on() || open);
        if resp.has_focus() {
            ui.painter().rect_stroke(rect, 7.0, egui::Stroke::new(1.5, theme::text()), egui::StrokeKind::Inside);
        }
    } else {
        ui.painter().circle_filled(rect.center(), 17.0, theme::glass(0.09 + 0.07 * h));
    }
    let (gap, dot) = if compact { (5.0, 1.5) } else { (6.0, 1.9) };
    for dx in [-gap, 0.0, gap] {
        ui.painter().circle_filled(rect.center() + vec2(dx, 0.0), dot, theme::with_alpha(Color32::WHITE, 0.75 + 0.25 * h));
    }
    egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        // Kept short: the song's first rows as icons, the lyrics settings under a
        // header, so it fits the window.
        ui.set_width(256.0);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.add_space(4.0);
        // No Like here: the star under the cover does the liking, and this menu keeps
        // to what a playing song's ⋯ is for — its first rows as a row of icons.
        widgets::song_action_icons(ui, track, &mut app.actions);
        menu_divider(ui);
        // The source, translation and timing are what the menu is for while the lyrics
        // are up. Collapsed under a header by default, since these settings only matter
        // while the lyrics are up and the menu is tight.
        if lyrics {
            let key = ui.id().with("np-lyrics-expanded");
            let mut expanded: bool = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
            if lyrics_options_header(ui, expanded) {
                expanded = !expanded;
                ui.data_mut(|d| d.insert_temp(key, expanded));
            }
            if expanded {
                lyric_options(app, ui);
            }
            menu_divider(ui);
        }
        if app.shown_video().is_some() {
            quality_rows(app, ui);
            menu_divider(ui);
        }
        // Not in a jam: pausing would pause everyone in it.
        if !app.jam.active() {
            sleep_row(app, ui);
            menu_divider(ui);
        }
        // No "Play next" / "Add to queue" here: the song is already playing, and the
        // loop button on the player bar is the right tool for what comes next. Each
        // panel hides the way comments does — back to the artwork, the same trip the
        // L/Q keys make — and its glyph is the one the player bar's button carries.
        let lyrics = app.np_tab == NpTab::Lyrics;
        if widgets::menu_row(ui, if lyrics { "Hide lyrics" } else { "View lyrics" }, |ui, at, color| glyphs::draw(ui, at, 18.0, glyphs::LYRICS, color)) {
            app.np_tab = if lyrics { NpTab::Art } else { NpTab::Lyrics };
        }
        let queue = app.np_tab == NpTab::UpNext;
        if widgets::menu_row(ui, if queue { "Hide queue" } else { "View queue" }, |ui, at, color| glyphs::draw(ui, at, 18.0, glyphs::QUEUE, color)) {
            app.np_tab = if queue { NpTab::Art } else { NpTab::UpNext };
        }
        if app.show_comments {
            let tab = app.np_tab == NpTab::Comments;
            if widgets::menu_action(ui, Some(icon::USERS), if tab { "Hide comments" } else { "View comments" }) {
                app.np_tab = if tab { NpTab::Art } else { NpTab::Comments };
            }
        }
        if widgets::menu_action(ui, Some(icon::RADIO), "Start radio") {
            app.actions.push(Action::Radio(track.clone()));
        }
        // Quality toggle at the bottom: revert when hi-res is playing, upgrade when not.
        let hires_playing = app.audio_info.as_ref().is_some_and(|(_, i)| i.lossless() || i.atmos);
        // The upgrade button shows whenever an upgrade could come from somewhere —
        // any of the configured music sources, not just the custom addon URLs, since
        // Monochrome servers, Monochrome's built-in streamer, and JioSaavn all swap
        // a YouTube stream in place the same way (see `try_upgrade_hires`).
        let addons_ready = app.addons_on && app.hires_sources.iter().enumerate().any(|(i, s)| {
            !s.trim().is_empty() && app.hires_enabled.get(i).copied().unwrap_or(true)
        });
        let any_upgrade_source = addons_ready || app.mono_servers_on || app.monochrome || app.jiosaavn;
        if hires_playing || any_upgrade_source {
            menu_divider(ui);
            if hires_playing {
                if widgets::menu_action(ui, Some(icon::MUSIC), "Revert quality") {
                    app.actions.push(Action::RevertQuality);
                }
            }
            // Upgrade stays visible even on a hi-res track: the listener may want to try
            // another source. Before, `Upgrade quality` was the else-branch of `hires_playing`,
            // so any song that already played in hi-res looked as if the option had gone
            // missing from the menu.
            if any_upgrade_source && widgets::menu_action(ui, Some(icon::MUSIC), "Upgrade quality") {
                app.actions.push(Action::UpgradeQuality);
            }
        }
        ui.add_space(4.0);
    });
}

/// The header row that opens [`lyric_options`]. Collapsed by default to save the
/// menu's vertical space — the source picker, translation toggle, romanization toggle
/// and timing nudge only matter while the lyrics are up, so they don't need to be on
/// the menu's first screen. Doesn't close the popup on click: expanding is a state
/// change, not an action, and the listener should see the rows appear in place.
pub(in crate::ui) fn lyrics_options_header(ui: &mut Ui, expanded: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let resp = named(resp, "Lyrics options").on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
    if h > 0.0 {
        ui.painter().rect_filled(rect, 7.0, theme::glass(0.12 * h));
    }
    let color = if resp.hovered() { theme::text() } else { theme::text_dim() };
    widgets::icon_at(ui, pos2(rect.left() + 19.0, rect.center().y), icon::LIST_MUSIC, 16.0, color);
    ui.painter().text(pos2(rect.left() + 40.0, rect.center().y), egui::Align2::LEFT_CENTER, "Lyrics options", theme::regular(14.0), theme::text());
    let chevron = if expanded { icon::CHEVRON_DOWN } else { icon::CHEVRON_RIGHT };
    widgets::icon_at(ui, pos2(rect.right() - 19.0, rect.center().y), chevron, 16.0, color);
    resp.clicked()
}

/// The sleep timer on one row, with what's left on it; the choices open beside the menu.
pub(in crate::ui) fn sleep_row(app: &mut App, ui: &mut Ui) {
    let minutes = |m: u64| format!("{m} min");
    let left = match app.sleep {
        None => "Off".to_owned(),
        Some(Sleep::SongEnd) => "End of song".to_owned(),
        Some(Sleep::At(at)) => minutes(at.saturating_duration_since(std::time::Instant::now()).as_secs().div_ceil(60)),
    };
    let mut pick = None;
    submenu_row(ui, "Sleep timer", &left, None, true, |ui| {
        ui.set_width(200.0);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.add_space(4.0);
        if widgets::menu_choice(ui, "Off", app.sleep.is_none()) {
            pick = Some(None);
        }
        for m in [15, 30, 45, 60] {
            if widgets::menu_choice(ui, &minutes(m), false) {
                pick = Some(Some(Sleep::At(std::time::Instant::now() + std::time::Duration::from_secs(m * 60))));
            }
        }
        if widgets::menu_choice(ui, "End of song", app.sleep == Some(Sleep::SongEnd)) {
            pick = Some(Some(Sleep::SongEnd));
        }
        ui.add_space(4.0);
    });
    if let Some(sleep) = pick {
        app.set_sleep(sleep);
    }
}

pub(in crate::ui) fn lyric_options(app: &mut App, ui: &mut Ui) {
    let Some((id, set)) = app.lyrics.as_ref() else { return };
    let id = id.clone();
    let available = app.lyric_prefs.available(set);
    let Some(shown) = app.lyric_prefs.choose(&id, set) else { return };
    let n = available.len();
    let mut pick = None;
    // One row, the source shown on it; the others open beside the menu.
    let label = if n > 1 { "Lyrics source" } else { "Only lyrics source" };
    submenu_row(ui, label, shown.name(), Some(sync_color(shown.sync())), n > 1, |ui| {
        ui.set_width(300.0);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.add_space(4.0);
        for p in &available {
            if source_row(ui, p.name(), p.sync(), *p == shown) {
                pick = Some(*p);
                ui.close();
            }
        }
        ui.add_space(4.0);
    });
    let tip = format!("Translation · {}", lang_name(&app.lyric_prefs.target));
    switch_row(ui, &tip, &mut app.show_trans);
    switch_row(ui, "Romanization", &mut app.show_roman);
    // This song's timing for the shown source: ‹ +0.0s ›
    let off = app.lyric_prefs.song_offset(&id, shown);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    ui.painter().text(pos2(row.left() + 12.0, row.center().y), egui::Align2::LEFT_CENTER, "Timing", theme::regular(14.0), theme::text());
    let mut sub = ui.new_child(egui::UiBuilder::new().max_rect(row.shrink2(vec2(8.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
    sub.spacing_mut().item_spacing.x = 2.0;
    if mini_icon(&mut sub, icon::CHEVRON_RIGHT, "Lyrics later (+0.1 s)", true).clicked() {
        app.lyric_prefs.set_song_offset(&id, shown, off + 0.1);
    }
    let label = format!("{off:+.1}s").replace("+0.0", "0.0");
    if mini_text(&mut sub, &label, false, "This song's lyrics timing. Double-click to reset.").double_clicked() {
        app.lyric_prefs.set_song_offset(&id, shown, 0.0);
    }
    if mini_icon(&mut sub, icon::CHEVRON_LEFT, "Lyrics earlier (−0.1 s)", true).clicked() {
        app.lyric_prefs.set_song_offset(&id, shown, off - 0.1);
    }
    // Re-sync button so users can overwrite an incomplete or inaccurate S3 sync anytime.
    let sync_state = app.lyrics_sync.as_ref().filter(|s| s.video_id == id).cloned();
    let busy = sync_state.as_ref().is_some_and(|s| s.busy);
    let sync_label = match sync_state.as_ref() {
        Some(st) if st.busy => format!("Syncing {}%…", st.progress),
        Some(st) if st.error.is_some() => "Retry re-sync".to_owned(),
        _ => "Re-sync lyrics".to_owned(),
    };
    let (srow, sresp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), if busy { Sense::hover() } else { Sense::click() });
    let sresp = named(sresp, "Re-sync lyrics");
    let sresp = if busy { sresp } else { sresp.on_hover_cursor(egui::CursorIcon::PointingHand) };
    let sh = theme::anim_bool(ui.ctx(), sresp.id.with("h"), !busy && sresp.hovered(), 0.12);
    if sh > 0.0 {
        ui.painter().rect_filled(srow, 7.0, theme::glass(0.10 * sh));
    }
    let scol = if busy {
        Color32::from_rgb(120, 220, 150)
    } else if sync_state.as_ref().is_some_and(|s| s.error.is_some()) {
        Color32::from_rgb(255, 130, 130)
    } else {
        theme::text()
    };
    ui.painter().text(pos2(srow.left() + 12.0, srow.center().y), egui::Align2::LEFT_CENTER, &sync_label, theme::regular(14.0), scol);
    if let Some(st) = sync_state.as_ref() {
        if st.busy {
            ui.ctx().request_repaint();
        }
    }
    if !busy && sresp.clicked() {
        let plain_text = set
            .sources
            .iter()
            .find(|l| l.provider == crate::lyrics::Provider::YoutubePlain && !l.lines.is_empty())
            .or_else(|| set.sources.iter().find(|l| !l.lines.is_empty()))
            .map(|l| l.lines.iter().map(|ln| ln.text.as_str()).collect::<Vec<_>>().join("\n"));
        let (title, artist, duration_ms) = app.current().map_or_else(
            || (String::new(), String::new(), None),
            |t| {
                let dur = t
                    .duration
                    .map(|s| s as u64 * 1000)
                    .or_else(|| app.audio.status.duration().map(|d| d.as_millis() as u64));
                (t.title.clone(), t.artist_line(), dur)
            },
        );
        app.lyrics_sync = Some(crate::ui::LyricsSyncUi {
            video_id: id.clone(),
            progress: 0,
            stage: "starting".to_owned(),
            error: None,
            busy: true,
        });
        app.backend.request(crate::backend::Req::SyncLyrics {
            video_id: id.clone(),
            plain_lyrics: plain_text,
            title,
            artist,
            duration_ms,
            force: true,
        });
        ui.close();
    }
    if let Some(err) = sync_state.as_ref().and_then(|s| s.error.as_deref()) {
        let (erow, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
        text_at(ui, pos2(erow.left() + 12.0, erow.top()), err, theme::regular(11.0), Color32::from_rgb(255, 110, 110), erow.width() - 24.0);
    }
    if let Some(p) = pick.filter(|p| *p != shown) {
        app.lyric_prefs.pick(&id, set, p);
        log::info!("lyrics: showing {} ({}/{}) by choice", p.key(), available.iter().position(|x| *x == p).map_or(0, |i| i + 1), n);
        app.lyric_view.reset();
    }
}

/// A row naming something and what it's at (`value`, after `dot` when there is one); when
/// `opens`, an arrow, and `contents` beside the menu on hover or click.
pub(in crate::ui) fn submenu_row(ui: &mut Ui, label: &str, value: &str, dot: Option<Color32>, opens: bool, contents: impl FnOnce(&mut Ui)) {
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), if opens { Sense::click() } else { Sense::hover() });
    let resp = named(resp, label);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::containers::menu::SubMenu::id_from_widget_id(resp.id));
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), opens && (resp.hovered() || open), 0.12);
    if h > 0.0 {
        ui.painter().rect_filled(row, 7.0, theme::glass(0.12 * h));
    }
    ui.painter().text(pos2(row.left() + 12.0, row.center().y), egui::Align2::LEFT_CENTER, label, theme::regular(14.0), theme::text());
    let arrow = if opens { 22.0 } else { 0.0 };
    let value_g = widgets::galley(ui, value, theme::regular(13.0), theme::text_dim(), row.width() * 0.5);
    let value_x = row.right() - 12.0 - arrow - value_g.size().x;
    if let Some(c) = dot {
        ui.painter().circle_filled(pos2(value_x - 9.0, row.center().y), 3.0, c);
    }
    let value_pos = pos2(value_x, row.center().y - value_g.size().y / 2.0);
    widgets::galley_tipped(ui, value_pos, value_g, theme::text_dim(), value);
    if opens {
        widgets::icon_at(ui, pos2(row.right() - 18.0, row.center().y), icon::CHEVRON_RIGHT, 14.0, theme::text_dim());
        egui::containers::menu::SubMenu::new().show(ui, &resp, contents);
    }
}

pub(in crate::ui) fn menu_caption(ui: &mut Ui, text: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    ui.painter().text(pos2(r.left() + 12.0, r.center().y + 2.0), egui::Align2::LEFT_CENTER, text, theme::semibold(11.0), theme::text_faint());
}

pub(in crate::ui) fn menu_divider(ui: &mut Ui) {
    ui.add_space(5.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r.shrink2(vec2(8.0, 0.0)), 0.0, theme::glass(0.08));
    ui.add_space(5.0);
}

// ------------------------------------------------------------------ audio quality

pub(in crate::ui) fn badge_font(small: bool) -> egui::FontId {
    theme::semibold(if small { 9.0 } else { 11.0 })
}

pub(in crate::ui) fn glyph_side(small: bool) -> f32 {
    if small { 11.0 } else { 13.0 }
}

/// Whether the mark leads with an icon: Apple's lossless wave, or Dolby's double-D.
pub(in crate::ui) fn has_quality_glyph(info: &crate::hires::Info) -> bool {
    info.atmos || info.lossless()
}

/// Apple's lossless wave, and Dolby's own Atmos lockup from its newsroom asset page.
pub(in crate::ui) fn quality_icon(atmos: bool) -> &'static [u8] {
    if atmos {
        include_bytes!("../../../assets/quality/atmos.png")
    } else {
        include_bytes!("../../../assets/quality/lossless.png")
    }
}

pub(in crate::ui) fn quality_icon_aspect(atmos: bool) -> f32 {
    if atmos { 665.0 / 95.0 } else { 86.0 / 60.0 }
}

/// Just the glyph: the double-D cropped off the lockup's left, for the mini player and
/// the mixing badge where the words come from elsewhere.
pub(in crate::ui) fn quality_mark_aspect(atmos: bool) -> f32 {
    if atmos { 106.0 / 95.0 } else { 86.0 / 60.0 }
}

/// The icon as white pixels with its own alpha, so it takes the badge's tint.
pub(in crate::ui) fn quality_icon_texture(ui: &Ui, atmos: bool, mark: bool) -> egui::TextureHandle {
    let ctx = ui.ctx();
    let id = egui::Id::new(("quality-icon", atmos, mark));
    if let Some(tex) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return tex;
    }
    let rgba = image::load_from_memory(quality_icon(atmos)).expect("quality icon").to_rgba8();
    let rgba = if mark && atmos {
        image::imageops::crop_imm(&rgba, 0, 0, 106, rgba.height()).to_image()
    } else {
        rgba
    };
    let mut img = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
    for p in &mut img.pixels {
        *p = Color32::from_white_alpha(p.a());
    }
    let tex = ctx.load_texture(if atmos { "dolby-atmos" } else { "apple-lossless" }, img, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

pub(in crate::ui) fn paint_quality_icon(ui: &Ui, center: egui::Pos2, height: f32, atmos: bool, tint: Color32, mark: bool) {
    let w = height * if mark { quality_mark_aspect(atmos) } else { quality_icon_aspect(atmos) };
    let rect = Rect::from_center_size(center, vec2(w, height));
    let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    ui.painter().image(quality_icon_texture(ui, atmos, mark).id(), rect, uv, tint);
}

/// How wide the quality mark is, so a line can leave room for it.
pub(in crate::ui) fn audio_badge_width(ui: &Ui, app: &App, small: bool) -> f32 {
    let Some((_, info)) = app.audio_info.as_ref() else {
        if app.upgrading_quality {
            let label = "Upgrading quality";
            let text = widgets::galley(ui, label, badge_font(small), Color32::WHITE, 200.0).size().x;
            return text + glyph_side(small) + 5.0;
        }
        return 0.0;
    };
    let gh = glyph_side(small);
    if info.atmos && !app.mixing() {
        return gh * quality_icon_aspect(true);
    }
    let label = if app.mixing() { "Mixing" } else { info.badge() };
    let text = widgets::galley(ui, label, badge_font(small), Color32::WHITE, 200.0).size().x;
    if has_quality_glyph(info) { text + gh * quality_mark_aspect(info.atmos) + 5.0 } else { text }
}

/// The quality mark — a glyph and the stream's name, tinted with the theme — drawn at
/// `at`; a click opens its details. Returns how much room it took.
pub(in crate::ui) fn audio_badge(app: &App, ui: &mut Ui, at: egui::Pos2, small: bool) -> f32 {
    if app.audio_info.is_none() && app.upgrading_quality {
        // A background upgrade at work: the wave pulses while the addons are asked.
        let font = badge_font(small);
        let gh = glyph_side(small);
        let now = ui.input(|i| i.time);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        let pulse = ((now * 3.5).sin() * 0.5 + 0.5) as f32;
        let alpha = 0.35 + 0.65 * pulse;
        let accent = app.accent_color();
        let ink = theme::with_alpha(theme::lerp_color(accent, Color32::WHITE, 0.20), alpha);
        let mark = theme::with_alpha(accent, alpha);
        let g = widgets::galley(ui, "Upgrading quality", font, ink, 200.0);
        let w = audio_badge_width(ui, app, small);
        let h = g.size().y.max(gh);
        let rect = Rect::from_min_size(at, vec2(w, h));
        let resp = ui.interact(rect, ui.id().with("audio-badge-upgrading"), Sense::hover());
        named(resp, "Audio quality").on_hover_text("Checking hi-res addons and upgrading audio quality...");
        let mut x = at.x;
        crate::ui::glyphs::draw(ui, pos2(x + gh / 2.0, at.y + h / 2.0), gh, crate::ui::glyphs::WAVE, mark);
        x += gh + 5.0;
        ui.painter().galley(pos2(x, at.y + (h - g.size().y) / 2.0), g, ink);
        return w;
    }
    let Some((_, info)) = app.audio_info.as_ref() else { return 0.0 };
    let font = badge_font(small);
    // A mix in progress wears its own name over the quality mark; the details keep the truth.
    let g = widgets::galley(ui, if app.mixing() { "Mixing" } else { info.badge() }, font, Color32::WHITE, 200.0);
    let gh = glyph_side(small);
    // Dolby's lockup carries its own words, so it stands alone instead of beside them.
    let lockup = info.atmos && !app.mixing();
    let glyph = has_quality_glyph(info) && !lockup;
    let w = audio_badge_width(ui, app, small);
    let h = if lockup { gh } else { g.size().y.max(if glyph { gh } else { 0.0 }) };
    let rect = Rect::from_min_size(at, vec2(w, h));
    let resp = ui.interact(rect, ui.id().with("audio-badge"), Sense::click());
    let resp = named(resp, "Audio quality").on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let hover = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered() || open, 0.12);
    // Lossless and Atmos wear the song's colour; anything lossy stays quiet.
    let (ink, tint) = if info.lossless() || info.atmos {
        let accent = app.accent_color();
        (theme::lerp_color(accent, Color32::WHITE, 0.10 + 0.30 * hover), theme::with_alpha(accent, 0.85 + 0.15 * hover))
    } else {
        (theme::with_alpha(theme::text_dim(), 0.85 + 0.15 * hover), theme::text_dim())
    };
    if lockup {
        paint_quality_icon(ui, rect.center(), gh, true, tint, false);
    } else {
        let mut x = at.x;
        if glyph {
            let icon_w = gh * quality_mark_aspect(info.atmos);
            paint_quality_icon(ui, pos2(x + icon_w / 2.0, at.y + h / 2.0), gh, info.atmos, tint, true);
            x += icon_w + 5.0;
        }
        ui.painter().galley(pos2(x, at.y + (h - g.size().y) / 2.0), g, ink);
    }
    egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| audio_info_menu(ui, info));
    w
}

/// Just the quality glyph, centred on `center`, for the mini player's artist line.
pub(in crate::ui) fn audio_badge_icon_width(app: &App, small: bool) -> f32 {
    if app.audio_info.is_none() && app.upgrading_quality {
        return glyph_side(small);
    }
    let Some((_, info)) = app.audio_info.as_ref().filter(|(_, i)| has_quality_glyph(i)) else { return 0.0 };
    glyph_side(small) * quality_mark_aspect(info.atmos)
}

pub(in crate::ui) fn audio_badge_icon(app: &App, ui: &mut Ui, center: egui::Pos2, small: bool) {
    if app.audio_info.is_none() && app.upgrading_quality {
        let gh = glyph_side(small);
        let now = ui.input(|i| i.time);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        let pulse = ((now * 3.5).sin() * 0.5 + 0.5) as f32;
        let alpha = 0.35 + 0.65 * pulse;
        let accent = app.accent_color();
        let mark = theme::with_alpha(accent, alpha);
        crate::ui::glyphs::draw(ui, center, gh, crate::ui::glyphs::WAVE, mark);
        return;
    }
    let Some((_, info)) = app.audio_info.as_ref().filter(|(_, i)| has_quality_glyph(i)) else { return };
    let gh = glyph_side(small);
    let rect = Rect::from_center_size(center, vec2(gh * quality_mark_aspect(info.atmos), gh));
    let resp = ui.interact(rect, ui.id().with("audio-badge"), Sense::click());
    let resp = named(resp, "Audio quality").on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let hover = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered() || open, 0.12);
    let accent = app.accent_color();
    let tint = theme::with_alpha(accent, 0.85 + 0.15 * hover);
    paint_quality_icon(ui, center, gh, info.atmos, tint, true);
    egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| audio_info_menu(ui, info));
}

/// What the stream is: its source, format and the numbers under those.
pub(in crate::ui) fn audio_info_menu(ui: &mut Ui, info: &crate::hires::Info) {
    ui.set_width(300.0);
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    ui.add_space(4.0);
    menu_caption(ui, "AUDIO QUALITY");
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let g = widgets::galley(ui, info.badge(), theme::semibold(17.0), theme::text(), 200.0);
    let mut x = r.left() + 12.0;
    if info.atmos {
        // The lockup says "Dolby Atmos" itself.
        let ih = 15.0;
        let icon_w = ih * quality_icon_aspect(true);
        paint_quality_icon(ui, pos2(x + icon_w / 2.0, r.center().y), ih, true, theme::text(), false);
    } else {
        if has_quality_glyph(info) {
            let ih = 17.0;
            let icon_w = ih * quality_mark_aspect(false);
            paint_quality_icon(ui, pos2(x + icon_w / 2.0, r.center().y), ih, false, theme::text(), true);
            x += icon_w + 8.0;
        }
        ui.painter().galley(pos2(x, r.center().y - g.size().y / 2.0), g.clone(), theme::text());
    }
    menu_divider(ui);
    info_row(ui, "Source", if info.source.is_empty() { &info.host } else { &info.source });
    if !info.codec.is_empty() {
        info_row(ui, "Codec", &info.codec.to_ascii_uppercase());
    }
    if let Some(kbps) = bitrate(info) {
        info_row(ui, "Bitrate", &format!("{} kbps", thousands(kbps)));
    }
    if let Some(hz) = info.sample_rate {
        info_row(ui, "Sample rate", &rate_text(hz));
    }
    if let Some(bits) = info.bit_depth {
        info_row(ui, "Bit depth", &format!("{bits}-bit"));
    }
    if let Some(n) = info.channels {
        let text = match n {
            1 => "Mono".to_owned(),
            2 => "Stereo".to_owned(),
            _ => format!("{n} channels"),
        };
        info_row(ui, "Channels", &text);
    }
    if info.size > 0 {
        info_row(ui, "Size", &size_text(info.size));
    }
    if info.duration_ms > 0 {
        info_row(ui, "Duration", &crate::ui::fmt_time((info.duration_ms / 1000) as u32));
    }
    ui.add_space(6.0);
}

pub(in crate::ui) fn info_row(ui: &mut Ui, label: &str, value: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    ui.painter().text(pos2(r.left() + 12.0, r.center().y), egui::Align2::LEFT_CENTER, label, theme::regular(13.0), theme::text_dim());
    let g = widgets::galley(ui, value, theme::semibold(13.0), theme::text(), 190.0);
    ui.painter().galley(pos2(r.right() - 12.0 - g.size().x, r.center().y - g.size().y / 2.0), g, theme::text());
}

/// The stated bitrate, or the one the file's size and length imply.
pub(in crate::ui) fn bitrate(info: &crate::hires::Info) -> Option<u32> {
    info.bitrate_kbps
        .or_else(|| (info.duration_ms > 0 && info.size > 0).then(|| (info.size * 8 / info.duration_ms) as u32))
        .filter(|k| *k > 0)
}

pub(in crate::ui) fn thousands(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub(in crate::ui) fn rate_text(hz: u32) -> String {
    if hz % 1000 == 0 { format!("{} kHz", hz / 1000) } else { format!("{:.1} kHz", hz as f64 / 1000.0) }
}

pub(in crate::ui) fn size_text(bytes: u64) -> String {
    if bytes >= 1024 * 1024 { format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)) } else { format!("{:.0} KB", bytes as f64 / 1024.0) }
}

pub(in crate::ui) fn channels_text(n: u16) -> String {
    match n {
        1 => "Mono".to_owned(),
        2 => "Stereo".to_owned(),
        _ => format!("{n} channels"),
    }
}

/// Stats for nerds, on the foot of the sleeve: what the decoder is being fed, from
/// whichever source. Nothing while the setting is off.
pub(in crate::ui) fn nerd_stats(app: &App, ui: &Ui, art: Rect, round: bool) {
    let Some((_, stats)) = app.stream_stats.as_ref().filter(|_| app.show_nerd_stats) else { return };
    let ink = theme::with_alpha(Color32::WHITE, 0.65);
    let g = widgets::galley(ui, &stats_line(stats), theme::semibold(11.0), ink, art.width() - 20.0);
    // A disc narrows toward its foot: the line rises until it fits across.
    let foot = if round {
        let r = art.width() / 2.0;
        let half = (g.size().x / 2.0 + 10.0).min(r);
        art.center().y + (r * r - half * half).sqrt() - 8.0
    } else {
        art.bottom() - 8.0
    };
    let at = pos2(art.center().x - g.size().x / 2.0, foot - g.size().y);
    // Plain white washes out over a pale cover; the shadow under it keeps it legible.
    ui.painter().galley_with_override_text_color(at + vec2(0.0, 1.0), g.clone(), Color32::from_black_alpha(140));
    ui.painter().galley(at, g, ink);
}

/// The stats as one line: `Opus · 48 kHz · 133 kbps · Stereo`.
pub(in crate::ui) fn stats_line(s: &crate::stream::Stats) -> String {
    let mut parts = vec![s.codec.clone()];
    if let Some(bits) = s.bit_depth {
        parts.push(format!("{bits}-bit"));
    }
    parts.push(rate_text(s.sample_rate));
    if let Some(kbps) = s.bitrate_kbps {
        parts.push(format!("{} kbps", thousands(kbps)));
    }
    parts.push(channels_text(s.channels));
    parts.join(" · ")
}

/// A lyrics source on one line: its sync type's dot, name and sync type, with a check
/// on the one shown.
pub(in crate::ui) fn source_row(ui: &mut Ui, name: &str, sync: SyncKind, current: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let resp = named(resp, &format!("Lyrics source {name}")).on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
    if h > 0.0 || current {
        ui.painter().rect_filled(rect, 7.0, theme::glass(0.05 * current as u8 as f32 + 0.08 * h));
    }
    ui.painter().circle_filled(pos2(rect.left() + 16.0, rect.center().y), 3.0, sync_color(sync));
    let kind = widgets::galley(ui, sync_label(sync), theme::regular(12.0), theme::text_faint(), 90.0);
    let kind_x = rect.right() - 34.0 - kind.size().x;
    ui.painter().galley(pos2(kind_x, rect.center().y - kind.size().y / 2.0), kind, theme::text_faint());
    let x = rect.left() + 30.0;
    text_at(ui, pos2(x, rect.center().y - 9.0), name, theme::regular(13.5), theme::text(), kind_x - x - 8.0);
    if current {
        widgets::icon_at(ui, pos2(rect.right() - 16.0, rect.center().y), icon::CHECK, 14.0, theme::text());
    }
    resp.clicked()
}

/// The height of the menu's lyrics rows.
pub(in crate::ui) const ROW: f32 = 32.0;

/// A label with an on/off switch; the whole row toggles.
pub(in crate::ui) fn switch_row(ui: &mut Ui, label: &str, on: &mut bool) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let resp = named(resp, label).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *on = !*on;
    }
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
    if h > 0.0 {
        ui.painter().rect_filled(rect, 7.0, theme::glass(0.08 * h));
    }
    ui.painter().text(pos2(rect.left() + 12.0, rect.center().y), egui::Align2::LEFT_CENTER, label, theme::regular(14.0), theme::text());
    let t = theme::anim_bool(ui.ctx(), resp.id.with("t"), *on, 0.16);
    let track = Rect::from_center_size(pos2(rect.right() - 27.0, rect.center().y), vec2(32.0, 18.0));
    let accent = ui.ctx().data(|d| d.get_temp::<Color32>(egui::Id::new("accent"))).unwrap_or(theme::RED);
    ui.painter().rect_filled(track, 9.0, theme::lerp_color(theme::glass(0.16 + 0.06 * h), accent, t));
    let knob = pos2(egui::lerp(track.left() + 9.0..=track.right() - 9.0, t), track.center().y);
    ui.painter().circle_filled(knob, 7.0, Color32::WHITE);
}

/// A small icon button (24 × 24).
pub(in crate::ui) fn mini_icon(ui: &mut Ui, glyph: char, tip: &str, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 24.0), if enabled { Sense::click() } else { Sense::hover() });
    let resp = named(resp, tip).on_hover_text(tip);
    let resp = if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered() && enabled, 0.12);
    if h > 0.0 {
        ui.painter().rect_filled(rect, 7.0, theme::glass(0.12 * h));
    }
    let a = if enabled { 0.6 + 0.35 * h } else { 0.25 };
    widgets::icon_at(ui, rect.center(), glyph, 14.0, theme::with_alpha(Color32::WHITE, a));
    resp
}

/// A small text toggle or label (24 px tall), highlighted when `on`.
pub(in crate::ui) fn mini_text(ui: &mut Ui, text: &str, on: bool, tip: &str) -> egui::Response {
    let font = theme::semibold(12.0);
    let g = ui.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font, Color32::WHITE));
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 12.0, 24.0), Sense::click());
    let resp = named(resp, tip).on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
    let gold = Color32::from_rgb(255, 214, 120);
    let fill = if on { theme::with_alpha(Color32::from_rgb(255, 196, 64), 0.16 + 0.06 * h) } else { theme::glass(0.12 * h) };
    if fill.a() > 0 {
        ui.painter().rect_filled(rect, 7.0, fill);
    }
    let color = if on { gold } else { theme::with_alpha(Color32::WHITE, 0.6 + 0.35 * h) };
    ui.painter().galley_with_override_text_color(rect.center() - g.size() / 2.0, g, color);
    resp
}

pub(in crate::ui) fn lang_name(code: &str) -> &str {
    crate::ui::lyric_prefs::LANGUAGES.iter().find(|(c, _)| *c == code).map_or(code, |(_, n)| n)
}

