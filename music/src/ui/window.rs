use super::*;

impl App {
    pub(crate) fn embedded_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let screen = ui.max_rect();
        crate::set_screen_rect(&ctx, screen);

        let now = ctx.input(|i| i.time);
        self.sync_ratings(&ctx, now);
        self.sync_look();
        let look = self.look();
        let np = theme::anim_bool_timed(&ctx, "np-open", self.np_open && self.current().is_some(), 0.42);
        let light = self.light_pages(&ctx) && np < 0.5 && !self.fullscreen;
        theme::set_mode(&ctx, light);
        if self.chrome_applied.as_deref() != Some(look.id.as_str()) {
            theme::apply_chrome(&ctx, look);
            self.chrome_applied = Some(look.id.clone());
        }
        let look = self.look();

        // Temporarily apply BitChord's scoped style (visuals, corner radius, spacing,
        // `music-*` typography) without leaking out to WhatsappBro's outer rail/dialogs.
        let prev_style = ctx.global_style();
        ctx.set_global_style(theme::music_style());

        // Handle Music keyboard shortcuts while no WhatsappBro modal has focus.
        self.shortcuts(&ctx);

        let accent = self.accent_color();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("accent"), accent));
        let progress: Arc<Vec<(String, f32)>> = Arc::new(
            self.download_runs
                .iter()
                .filter(|r| !r.title.is_empty())
                .map(|r| (r.key.clone(), r.done as f32 / r.total.max(1) as f32))
                .collect(),
        );
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("download-progress"), progress));
        crate::images::sweep(&ctx);

        let app_style = &look.app;
        let covered = !self.fullscreen && np >= 1.0;
        let bar_strip = egui::Rect::from_min_max(
            egui::pos2(screen.left(), screen.bottom() - self.bar_height()),
            screen.max,
        );

        ui.scope(|ui| {
            ui.set_clip_rect(screen);
            shell::background(self, ui, screen, now, covered.then_some(bar_strip));
            if covered {
                egui::Panel::bottom("music-player-covered")
                    .resizable(false)
                    .exact_size(self.bar_height())
                    .frame(egui::Frame::new())
                    .show_separator_line(false)
                    .show(ui, |ui| shell::player_bar(self, ui, now, false));
            } else {
                use crate::preset::SidebarStyle;
                let side_alpha = app_style.sidebar_alpha.clamp(0.0, 1.0);
                let side_margin = egui::Margin { left: 14, right: 14, top: 16, bottom: 16 };
                let side_frame = match app_style.sidebar {
                    SidebarStyle::Glass => egui::Frame::new().fill(theme::panel(side_alpha)).inner_margin(side_margin),
                    SidebarStyle::Transparent => egui::Frame::new().inner_margin(side_margin),
                    SidebarStyle::Solid => egui::Frame::new().fill(look.solid()).inner_margin(side_margin),
                    SidebarStyle::Floating => egui::Frame::new()
                        .fill(theme::panel(side_alpha.max(0.3)))
                        .stroke(egui::Stroke::new(1.0, theme::glass(0.08)))
                        .corner_radius(egui::CornerRadius::same(theme::panel_radius().max(12)))
                        .outer_margin(egui::Margin { left: 10, right: 4, top: 10, bottom: 10 })
                        .inner_margin(egui::Margin::symmetric(12, 14)),
                };
                let side_w = shell::SIDEBAR_W - (shell::SIDEBAR_W - shell::rail_w()) * shell::sidebar_collapse(self, &ctx);
                egui::Panel::left("music-nav")
                    .resizable(false)
                    .exact_size(side_w)
                    .frame(side_frame)
                    .show_separator_line(false)
                    .show(ui, |ui| shell::sidebar(self, ui));
                let section = ui.available_rect_before_wrap();
                let q = theme::anim_bool(&ctx, "queue-drawer", self.queue_open && !self.np_open, 0.25);
                if q > 0.01 {
                    let room = screen.width() - side_w - shell::QUEUE_PAGE_MIN;
                    let w = shell::queue_w(self, room);
                    let panel = egui::Panel::right("music-queue")
                        .resizable(false)
                        .exact_size(w * q)
                        .frame(egui::Frame::new().fill(theme::panel(0.42)).inner_margin(egui::Margin { left: 14, right: 14, top: 16, bottom: 16 }))
                        .show_separator_line(false)
                        .show(ui, |ui| shell::queue_drawer(self, ui));
                    if q >= 1.0 {
                        shell::queue_resize_handle(self, &ctx, panel.response.rect, room);
                    }
                }
                let main_right = ui.available_rect_before_wrap().right();
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().inner_margin(egui::Margin { left: pages::PAGE_INSET, right: 0, top: 14, bottom: 0 }))
                    .show(ui, |ui| {
                        shell::top_bar(self, ui);
                        ui.add_space(2.0);
                        pages::page(self, ui, now);
                    });
                let strip = egui::Rect::from_min_max(
                    egui::pos2(section.left(), screen.bottom() - self.bar_height()),
                    egui::pos2(main_right, screen.bottom()),
                );
                egui::Area::new(egui::Id::new("music-player-bar"))
                    .fixed_pos(strip.min)
                    .order(egui::Order::Middle)
                    .show(&ctx, |ui| {
                        ui.scope_builder(egui::UiBuilder::new().max_rect(strip).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                            shell::player_bar(self, ui, now, true);
                        });
                    });
            }
        });

        // When Now Playing is visible, `embedded_modal` draws it (plus dialogs/toasts)
        // on top of the full window (`Order::Foreground`) so the underlying Music/Chat layout
        // stays completely still without widening or shifting.
        if !self.has_modal_open() {
            self.draw_dialog(&ctx);
            palette::show(self, &ctx);
            notes::card(self, &ctx);
            notes::dialog(self, &ctx);
            if let Some(url) = self.share_pending.take() {
                ctx.copy_text(url);
            }
            shell::suggestions(self, &ctx);
            shell::toast(self, &ctx, now);
        }

        ctx.set_global_style(prev_style);
    }

    /// Compact persistent mini-player strip rendered at the bottom of WhatsappBro when
    /// viewing Chats/Calls while a track is loaded. Returns `true` if the user clicked
    /// to navigate back into the Music view.
    pub(crate) fn embedded_mini_bar(
        &mut self,
        ui: &mut Ui,
        fg: Color32,
        dim: Color32,
        faint: Color32,
        accent: Color32,
        dark: bool,
    ) -> bool {
        let Some(track) = self.current().cloned() else {
            return false;
        };
        let prev_light = theme::set_mode(ui.ctx(), !dark);
        let open_music = false;
        let playing = self.playing();
        let buffering = self.buffering;
        let dur_ms = self.audio.status.duration_ms.load(std::sync::atomic::Ordering::Relaxed);
        let total = if dur_ms > 0 {
            Duration::from_millis(dur_ms)
        } else {
            Duration::from_secs(track.duration.unwrap_or(0) as u64)
        };
        let total_secs = total.as_secs_f32();
        let pos = if playing && !buffering {
            self.audio.status.position_smooth()
        } else {
            self.resume_at.unwrap_or_else(|| self.audio.status.position())
        };
        let shown_pos = self.seek_drag.unwrap_or(pos.as_secs_f32()).clamp(0.0, total_secs.max(0.0));
        let frac = if total_secs > 0.0 {
            (shown_pos / total_secs).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let bar_rect = ui.max_rect();
        // Full-width subtle top border and interactive seek progress line along the top edge.
        ui.painter().hline(
            bar_rect.x_range(),
            bar_rect.top() + 0.5,
            egui::Stroke::new(1.0, theme::glass(if dark { 0.10 } else { 0.08 })),
        );
        let seek_hit = egui::Rect::from_min_max(
            bar_rect.left_top(),
            egui::pos2(bar_rect.right() - 22.0, bar_rect.top() + 9.0),
        );
        let seek_resp = ui.interact(
            seek_hit,
            ui.id().with("mini-strip-seek"),
            if total_secs > 0.0 { egui::Sense::click_and_drag() } else { egui::Sense::hover() },
        );
        let seek_resp = if total_secs > 0.0 {
            seek_resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            seek_resp
        };
        let seek_h = theme::anim_bool(
            ui.ctx(),
            "mini-strip-seek-h",
            total_secs > 0.0 && (seek_resp.hovered() || seek_resp.dragged()),
            0.14,
        );
        let line_h = 2.0 + 2.0 * seek_h;
        let track_rect = egui::Rect::from_min_max(
            bar_rect.left_top(),
            egui::pos2(bar_rect.right(), bar_rect.top() + line_h),
        );
        ui.painter().rect_filled(track_rect, 0.0, theme::glass(if dark { 0.10 } else { 0.08 }));
        if frac > 0.0 {
            let fill_rect = egui::Rect::from_min_max(
                bar_rect.left_top(),
                egui::pos2(bar_rect.left() + bar_rect.width() * frac, bar_rect.top() + line_h),
            );
            ui.painter().rect_filled(fill_rect, 0.0, accent);
        }
        if total_secs > 0.0
            && let Some(p) = seek_resp.interact_pointer_pos()
        {
            let target_s = ((p.x - bar_rect.left()) / bar_rect.width().max(1.0)).clamp(0.0, 1.0) * total_secs;
            if seek_resp.dragged() {
                self.seek_drag = Some(target_s);
            }
            if seek_resp.drag_stopped() || seek_resp.clicked() {
                self.seek_drag = None;
                self.actions.push(Action::Seek(target_s));
            }
        }

        // Content row cleanly inset and vertically centered beneath the progress hairline,
        // leaving room on the top-right for the compact hide button.
        let content = egui::Rect::from_min_max(
            egui::pos2(bar_rect.left() + 14.0, bar_rect.top() + 5.0),
            egui::pos2(bar_rect.right() - 22.0, bar_rect.bottom() - 2.0),
        );
        let cy = content.center().y;

        // Left: cover art + track title/artist.
        let art_rect = egui::Rect::from_center_size(egui::pos2(content.left() + 19.0, cy), egui::vec2(38.0, 38.0));
        widgets::paint_cover(ui, art_rect, &track.thumbs, 6.0, 1.0);
        if ui
            .interact(art_rect, ui.id().with("mini-art"), egui::Sense::click())
            .on_hover_text("Open Now Playing")
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.np_tab = NpTab::Lyrics;
            self.np_open = true;
        }

        let right_w = 228.0_f32.min((content.width() - 120.0).max(120.0));
        let info_max_w = ((content.width() - 48.0 - right_w) * 0.42).clamp(96.0, 220.0);
        let text_x = art_rect.right() + 10.0;
        let (title_r, _) = widgets::text_at_elided(
            ui,
            egui::pos2(text_x, cy - 16.0),
            &track.title,
            theme::semibold(13.0),
            fg,
            info_max_w,
        );
        let (artist_r, _) = widgets::text_at_elided(
            ui,
            egui::pos2(text_x, cy + 2.0),
            &track.artist_line(),
            theme::regular(11.5),
            dim,
            info_max_w,
        );
        let info_rect = title_r.union(artist_r);
        let info_hit = egui::Rect::from_min_max(
            egui::pos2(text_x, content.top() + 2.0),
            egui::pos2(info_rect.right().max(text_x + 40.0), content.bottom() - 2.0),
        );
        if ui
            .interact(info_hit, ui.id().with("mini-info"), egui::Sense::click())
            .on_hover_text(&track.title)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.np_tab = NpTab::Lyrics;
            self.np_open = true;
        }

        // Right: transport + time + expand straight into the Now Playing / Lyrics modal
        // while staying on the active Chat tab.
        let right_rect = egui::Rect::from_min_max(
            egui::pos2(content.right() - right_w, content.top()),
            content.max,
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(right_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if widgets::icon_button(ui, theme::icon::MAXIMIZE_2, 16.0, "Open Now Playing", false).clicked() {
                    self.np_tab = NpTab::Lyrics;
                    self.np_open = true;
                }
                let time_label = if !total.is_zero() {
                    format!("{} / {}", fmt_time(shown_pos as u32), fmt_time(total.as_secs() as u32))
                } else {
                    fmt_time(shown_pos as u32)
                };
                ui.label(egui::RichText::new(time_label).font(theme::regular(11.5)).color(faint));
                if widgets::icon_button(ui, theme::icon::SKIP_FORWARD, 17.0, "Next", false).clicked() {
                    self.next();
                }
                let play_icon = if playing || buffering { theme::icon::PAUSE } else { theme::icon::PLAY };
                if widgets::icon_button(ui, play_icon, 20.0, if playing { "Pause" } else { "Play" }, playing)
                    .clicked()
                {
                    self.toggle();
                }
                if widgets::icon_button(ui, theme::icon::SKIP_BACK, 17.0, "Previous", false).clicked() {
                    self.prev();
                }
            },
        );

        // Compact hide button tucked into the top-right corner above the expand button,
        // strictly inside `bar_rect`.
        let close_rect = egui::Rect::from_center_size(
            egui::pos2(bar_rect.right() - 10.0, bar_rect.top() + 12.0),
            egui::vec2(14.0, 14.0),
        );
        let close_resp = ui
            .interact(close_rect, ui.id().with("mini-hide"), egui::Sense::click())
            .on_hover_text("Hide mini player")
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let close_h = theme::anim_bool(ui.ctx(), close_resp.id.with("h"), close_resp.hovered(), 0.15);
        if close_h > 0.0 {
            ui.painter().circle_filled(
                close_rect.center(),
                close_rect.width() / 2.0,
                theme::glass(0.12 * close_h),
            );
        }
        let close_color = theme::lerp_color(faint, fg, close_h);
        widgets::icon_at(ui, close_rect.center(), theme::icon::X, 10.0, close_color);
        if close_resp.clicked() {
            self.mini_bar_hidden_for = Some(track.id.clone());
        }

        // Center: plain Apple Music-style synced lyric text (no container pill, no icon).
        let lyric_left = info_hit.right() + 16.0;
        let lyric_right = right_rect.left() - 16.0;
        let lyric_avail = lyric_right - lyric_left;
        if lyric_avail >= 120.0
            && let Some(lyric) = self.active_lyric_preview(Duration::from_secs_f32(shown_pos))
        {
            let active_style = lyric.sweep.is_some();
            let font = if active_style { theme::bold(14.0) } else { theme::semibold(13.0) };
            let dim_ink = theme::with_alpha(fg, if dark { 0.34 } else { 0.32 });
            let full_galley = ui.painter().layout_no_wrap(lyric.text.clone(), font.clone(), dim_ink);
            let full_w = full_galley.size().x;
            let text_box_w = lyric_avail.min(540.0);
            let draw_w = full_w.min(text_box_w);
            let hit_rect = egui::Rect::from_center_size(
                egui::pos2((lyric_left + lyric_right) * 0.5, cy),
                egui::vec2(draw_w.max(60.0), 32.0),
            );
            let resp = ui
                .interact(hit_rect, ui.id().with("mini-lyric"), egui::Sense::click())
                .on_hover_text(format!("{}\nClick to open Lyrics", lyric.text))
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let hover_lift = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.14);

            let text_left = hit_rect.center().x - draw_w * 0.5;
            let text_clip = egui::Rect::from_min_max(
                egui::pos2(text_left, content.top()),
                egui::pos2(text_left + draw_w, content.bottom()),
            );
            let sweep_edge = match &lyric.sweep {
                Some(MiniSweep::Word { done, active, frac }) => {
                    let x0 = if done.is_empty() {
                        0.0
                    } else {
                        ui.painter().layout_no_wrap(done.clone(), font.clone(), fg).size().x
                    };
                    let x1 = if active.is_empty() {
                        x0
                    } else {
                        let mut next = done.clone();
                        next.push_str(active);
                        ui.painter().layout_no_wrap(next, font.clone(), fg).size().x
                    };
                    Some((x0 + (x1 - x0) * *frac).clamp(0.0, full_w))
                }
                _ => None,
            };
            let scroll_x = match sweep_edge {
                Some(edge) if full_w > draw_w => (edge - draw_w * 0.60).clamp(0.0, full_w - draw_w),
                _ => 0.0,
            };
            let text_pos = egui::pos2(text_left - scroll_x, cy - full_galley.size().y * 0.5);
            let lp = ui.painter().with_clip_rect(text_clip);
            let base_alpha = (if dark { 0.34 } else { 0.32 } + 0.14 * hover_lift).min(1.0);
            lp.galley(text_pos, full_galley.clone(), theme::with_alpha(fg, base_alpha));

            match &lyric.sweep {
                Some(MiniSweep::Word { .. }) => {
                    let edge = sweep_edge.unwrap_or(0.0);
                    const RAMP: f32 = 18.0;
                    let full_x = text_pos.x + (edge - RAMP * 0.45).max(0.0);
                    let zero_x = text_pos.x + edge + RAMP * 0.55;
                    let mid_x = (full_x + zero_x) * 0.5;
                    let slice = |x0: f32, x1: f32, alpha: f32| {
                        let x0 = x0.max(text_clip.left()).min(text_clip.right());
                        let x1 = x1.max(text_clip.left()).min(text_clip.right());
                        if x1 <= x0 {
                            return;
                        }
                        let clip = egui::Rect::from_min_max(
                            egui::pos2(x0, text_clip.top()),
                            egui::pos2(x1, text_clip.bottom()),
                        );
                        ui.painter()
                            .with_clip_rect(clip)
                            .galley_with_override_text_color(text_pos, full_galley.clone(), theme::with_alpha(fg, alpha));
                    };
                    slice(text_pos.x, full_x, 1.0);
                    slice(full_x, mid_x, 0.72);
                    slice(mid_x, zero_x, 0.30);
                }
                Some(MiniSweep::Line { fade }) => {
                    lp.galley_with_override_text_color(text_pos, full_galley, theme::with_alpha(fg, *fade));
                }
                None => {}
            }

            if resp.clicked() {
                self.np_tab = NpTab::Lyrics;
                self.np_open = true;
            }
        }

        theme::set_mode(ui.ctx(), prev_light);
        let _ = faint;
        open_music
    }

    /// True while the Now Playing overlay modal is open or animating on screen.
    pub(crate) fn has_modal_open(&self) -> bool {
        self.np_anim_visible || (self.np_open && self.current().is_some())
    }

    /// Renders the Now Playing / Lyrics modal directly over the active window (`rect`)
    /// when opened from Chats/Calls/Settings without leaving the active tab.
    pub(crate) fn embedded_modal(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        let open_now = self.np_open && self.current().is_some();
        let t = theme::anim_bool_timed(ctx, "np-open", open_now, 0.42);
        if t <= 0.001 {
            return;
        }
        crate::set_screen_rect(ctx, rect);
        let now = ctx.input(|i| i.time);
        self.sync_ratings(ctx, now);
        self.sync_look();
        let look = self.look();
        if self.chrome_applied.as_deref() != Some(look.id.as_str()) {
            theme::apply_chrome(ctx, look);
            self.chrome_applied = Some(look.id.clone());
        }
        let accent = self.accent_color();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("accent"), accent));
        crate::images::sweep(ctx);

        let prev_style = ctx.global_style();
        ctx.set_global_style(theme::music_style());
        let prev_mode = theme::set_mode(ctx, false);

        self.shortcuts(ctx);
        nowplaying::overlay(self, ctx, now);
        self.draw_dialog(ctx);
        palette::show(self, ctx);
        notes::card(self, ctx);
        notes::dialog(self, ctx);
        if let Some(url) = self.share_pending.take() {
            ctx.copy_text(url);
        }
        shell::suggestions(self, ctx);
        shell::toast(self, ctx, now);

        theme::set_mode(ctx, prev_mode);
        ctx.set_global_style(prev_style);
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // The app paints every pixel of its own windows, so the root never sees this.
        [0.0, 0.0, 0.0, 0.0]
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        pace::frame(ctx);
        self.lyric_view.release_hidden(ctx.cumulative_pass_nr());
        let now = ctx.input(|i| i.time);
        // The clip's colours stand in only while it's on screen — the frame just drawn
        // said so (`animated_cover`); once one hasn't, back to the still cover's.
        if !self.clip_shown || self.clip_leads.as_deref() != self.current_id() {
            self.drop_cover_clip(now);
        }
        self.clip_shown = false;
        self.sync_look();
        self.pump(ctx, now);
        self.sync_sleep();
        self.sync_staged();
        // A sorted playlist that loads again in a while, for its new order.
        if let Some(t) = self.sorting.values().filter_map(lists::SortWait::due).reduce(f64::min) {
            ctx.request_repaint_after(Duration::from_secs_f64((t - now).max(0.0)));
        }
        self.skip_segments(ctx, now);
        // System media controls and taskbar buttons follow the player however it changed.
        let playing = self.playing() || self.buffering;
        if let Some(m) = &mut self.media {
            // Play and pause from the OS skip the frame while they'd do what `toggle` does.
            m.set_direct(self.queue.index.is_some() && self.resume_at.is_none() && !self.jam.locked());
            // Not for a song shown without loading, while the last one may still be stopping.
            if self.resume_at.is_none() {
                m.sync_length(self.audio.status.stream_duration(self.generation));
            }
            // A song not loaded yet is at its start point; the player may still be stopping.
            m.sync(playing, self.buffering, self.resume_at.unwrap_or_else(|| self.audio.status.position()));
            if let Some(wait) = m.sync_volume(self.audio.volume()) {
                ctx.request_repaint_after(wait);
            }
            m.sync_modes(self.queue.shuffled(), self.queue.repeat);
        }
        self.request_lyric_extras();
        // Upload: files from the picker. Files dropped on the window are local music:
        // they play from where they are, which is what dropping them in asks for.
        let picked = self.picked_uploads.lock().unwrap().take().unwrap_or_default();
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).filter(|p| !p.as_os_str().is_empty()).collect());
        if !picked.is_empty() {
            self.upload_files(picked);
        }
        if !dropped.is_empty() {
            self.add_local(ctx, dropped);
        }
        // Local music: files added or removed since the page last looked, and the last
        // add's count for its toast.
        if self.local_seen != crate::local::revision() {
            self.read_local();
        }
        if let Some(n) = self.take_local_added() {
            self.toast(if n == 0 {
                "No new songs in those files".to_owned()
            } else if n == 1 {
                "Added 1 song to Local music".to_owned()
            } else {
                format!("Added {n} songs to Local music")
            });
        }
        transfer::poll(self, ctx, now);
        let wayland = integrations::is_wayland(frame);
        self.wayland = wayland;
        if crate::deeplink::take_show() {
            self.bring_back(ctx, wayland);
        }
        for invite in crate::deeplink::take() {
            self.bring_back(ctx, wayland);
            match invite {
                crate::deeplink::Invite::Jam(code) => jam::open_link(self, code, None),
                crate::deeplink::Invite::Party(code, server) => jam::open_link(self, code, server),
            }
        }
        for a in std::mem::take(&mut self.actions) {
            self.apply(a);
        }
        jam::tick(self, ctx);
        self.seek_wheel_rest(ctx, now);
        jam::dev_script(self, ctx, now);
        // The Discord sign-in window landed: file the account, bring the gateway up.
        if let Some(r) = self.take_discord_link_result() {
            match r {
                Ok((token, user)) => {
                    self.discord_link_token = Some(token);
                    if user.is_some() {
                        self.discord_link_user = user;
                    }
                    self.set_discord_enabled(self.discord_enabled);
                    self.toast(match &self.discord_link_user {
                        Some(u) => format!("Discord connected as {}", u.name),
                        None => "Discord connected".to_owned(),
                    });
                }
                Err(e) => self.toast(format!("Connecting Discord failed: {e}")),
            }
        }
        if self.page_changed < 0.0 {
            self.page_changed = now;
        }
        // Dev hook: YTM_NP_TOGGLE_AT=<secs>[,<secs>…] clicks the Lyrics chip at those times.
        if let Some(v) = dev_var("YTM_NP_TOGGLE_AT") {
            let times: Vec<f64> = v.split(',').filter_map(|t| t.parse().ok()).collect();
            let id = egui::Id::new("dev-np-toggles");
            let done: usize = ctx.data(|d| d.get_temp(id)).unwrap_or(0);
            if let Some(&t) = times.get(done) {
                if now >= t {
                    ctx.data_mut(|d| d.insert_temp(id, done + 1));
                    self.np_tab = if self.np_tab == NpTab::Lyrics { NpTab::Art } else { NpTab::Lyrics };
                } else {
                    ctx.request_repaint_after(Duration::from_secs_f64(t - now));
                }
            }
        }
        fit_window_to_monitor(ctx);
        // Dev hook: YTM_MINI=<secs>[,<secs>…] switches between the mini player and the
        // full window at those times (YTM_MINI=1: the mini player after a second).
        if let Some(v) = dev_var("YTM_MINI") {
            let times: Vec<f64> = v.split(',').filter_map(|t| t.parse().ok()).collect();
            let id = egui::Id::new("dev-mini");
            let done: usize = ctx.data(|d| d.get_temp(id)).unwrap_or(0);
            if let Some(&t) = times.get(done) {
                if now >= t {
                    ctx.data_mut(|d| d.insert_temp(id, done + 1));
                    self.mini.request(done.is_multiple_of(2));
                } else {
                    ctx.request_repaint_after(Duration::from_secs_f64((t - now).min(0.2)));
                }
            }
        }
        if let Some(on) = self.mini.take_request() {
            self.set_mini(ctx, on, now);
        }
        self.mini.tick(ctx, now);
        recognize::tick(self, ctx);
        self.tray_window(ctx, frame);
        self.window_hidden = self.hidden_to_tray || ctx.input(|i| i.viewport().minimized == Some(true));
        if let Some((slot, result)) = self.discord_artwork.take_import() {
            match result {
                Ok(file) => self.discord_prefs.images[slot].file = Some(file),
                Err(err) => self.toast(format!("Could not import Discord artwork: {err:#}")),
            }
        }
        self.sync_discord(ctx);
        self.sync_song_notification(ctx);
        self.sync_lastfm();
        let focused = ctx.input(|i| i.focused);
        let refocused = focused && !self.was_focused;
        self.was_focused = focused;
        // In the tray, or minimized: nothing would be seen, so nothing is drawn. eframe
        // skips a minimized window itself, but not one hidden in the tray (it can't tell on
        // Windows or X11), and would otherwise draw the whole window, background and all,
        // for every frame the player asks for. The player's bookkeeping above is all in
        // `logic`; `ui` below returns before drawing anything while hidden.
        if self.window_hidden {
            if self.playing() || self.buffering {
                ctx.request_repaint_after(Duration::from_millis(250));
            } else {
                // Fully idle and hidden, nothing else schedules a repaint: keep a
                // slow heartbeat going anyway, so a show request (from the tray, or
                // a later launch) is always picked up within seconds, even if its
                // wake-up was lost.
                ctx.request_repaint_after(Duration::from_secs(2));
            }
            return;
        }
        self.sync_tempo();
        self.sync_server_queue(refocused, now);
        self.tick_updates(ctx, now);
        let np = widgets::NowPlaying {
            song: self.current_id().map(str::to_owned),
            source: self.queue_source.clone(),
            playing: self.playing() || self.buffering,
        };
        ctx.data_mut(|d| d.insert_temp(widgets::NowPlaying::id(), np));
        let hold = f64::from(self.toast_hold()) + 0.4;
        if let Some((_, t)) = &mut self.toast {
            if *t < 0.0 {
                *t = now;
            } else if now - *t > hold {
                self.toast = None;
            }
        }
        if self.toast.is_none() {
            self.settle();
        } else if self.undo.is_some() {
            // Its time runs out even with the window hidden, when nothing else draws.
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        // Frame pacing: idle costs nothing. The background drifts slowly, so ~15 fps
        // reads as smooth on pages; the now-playing view runs at 30 fps (25 on a page
        // showing the playing row's bars), and the synced
        // lyrics ask for every frame while they animate (the karaoke sweep must be
        // smooth). Each egui frame re-lays-out the UI, so frame rate is the main CPU cost.
        let playing = self.playing();
        if self.np_open && playing && !self.mini.busy() {
            // Blur off halves the rate — but the record's spin and a moving cover
            // read as stutter at half of it, so they keep the full one.
            let spinning = !self.reduce_motion && self.look().cover.shape == crate::preset::Shape::Record;
            let clip = self.animated_covers && self.clip_leads.as_deref() == self.current_id();
            let wait = if self.disable_blur && !self.lyrics_full_rate && !spinning && !clip {
                Duration::from_millis(66)
            } else {
                Duration::from_millis(33)
            };
            pace::repaint_after(ctx, wait);
        } else if playing && widgets::equalizer_shown(ctx) {
            // The playing row's bars need a steady, full rate to read as smooth.
            pace::repaint_after(ctx, Duration::from_millis(16));
        } else if playing && self.anim_bg && !self.disable_blur && shell::pages_bg_moves(self.look()) {
            pace::repaint_after(ctx, Duration::from_millis(66));
        } else if playing || self.buffering {
            let word_sync = self.lyric_choice().is_some_and(|l| l.sync == crate::lyrics::Sync::Word);
            ctx.request_repaint_after(Duration::from_millis(if word_sync { 33 } else { 120 }));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // The recognize card's own window shows with the app's in the tray or minimized
        // too, so it goes on before the hidden window's early return.
        recognize::popout(self, &ctx);
        if self.window_hidden {
            // Hidden to the tray or minimized: nothing decodes for.
            if self.video.take().is_some() {
                self.video_frame = None;
                self.glow = None;
            }
            // Nothing shows while the window is hidden (tray, minimized).
            return;
        }
        // Picture in picture goes on with the video, on the way there and back included;
        // the strip doesn't.
        if self.mini.busy() && !mini::video_active() && self.video.take().is_some() {
            self.video_frame = None;
            self.glow = None;
        }
        self.shortcuts(&ctx);
        // Full screen is now playing's: whatever closes it (L, a link to a page, the queue
        // emptied under it) leaves full screen too, or the window would stay full screen
        // with nothing in it (#239).
        if self.fullscreen && !(self.np_open && self.current().is_some()) {
            self.set_fullscreen(&ctx, false);
        }
        self.rating_settings.share_unlike_settings(&ctx);
        let now = ctx.input(|i| i.time);
        let screen = ctx.content_rect();

        self.sync_ratings(&ctx, now);
        self.sync_look();
        let look = self.look();
        // Now playing is dark; once it's most of the way up, so is the player bar under it.
        let np = theme::anim_bool_timed(&ctx, "np-open", self.np_open && self.current().is_some(), 0.42);
        let light = self.light_pages(&ctx) && np < 0.5 && !self.fullscreen;
        theme::set_mode(&ctx, light);
        #[cfg(target_os = "linux")]
        theme::sync_window_theme(&ctx, self.light_pages(&ctx));
        if self.chrome_applied.as_deref() != Some(look.id.as_str()) {
            if self.chrome_applied.is_none() {
                ctx.add_texture_loader(Arc::new(crate::images::Textures::default()));
            }
            theme::apply_chrome(&ctx, look);
            self.chrome_applied = Some(look.id.clone());
        }
        let accent = self.accent_color();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("accent"), accent));
        // How far each album or playlist being downloaded has got, for its cover's veil.
        let progress: Arc<Vec<(String, f32)>> = Arc::new(self.download_runs.iter().filter(|r| !r.title.is_empty()).map(|r| (r.key.clone(), r.done as f32 / r.total.max(1) as f32)).collect());
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("download-progress"), progress));
        let app_style = &look.app;
        // Once now playing has slid all the way up it hides everything but the player
        // bar, so the pages and the full-screen background under it aren't drawn.
        let covered = !self.fullscreen && np >= 1.0;
        let bar_strip = egui::Rect::from_min_max(egui::pos2(screen.left(), screen.bottom() - self.bar_height()), screen.max);
        titlebar::set_fullscreen(&ctx, self.fullscreen);
        // The mini player, or nothing but the background while the window changes size.
        dev::dev_memory(&ctx, now);
        // Decoded copies of thumbnails whose widgets went away before a texture existed
        // (fast scrolling): egui's loaders keep them until forgotten by name.
        crate::images::sweep(&ctx);
        dev::dev_probe(&ctx);
        let layout = self.mini.layout(&ctx);
        // Mid-switch to or from the mini player, the frame stays as it is.
        titlebar::sync(&ctx, (layout != mini::Layout::Blank).then_some(layout == mini::Layout::Full));
        // Picture in picture comes before the rest: the video fills the window, and the
        // window keeps square corners.
        if layout == mini::Layout::Mini && mini::video_active() {
            crate::fullscreen::set_rounded(None);
            mini::video_pip(self, ui, now);
            // Any shape: by every edge and corner, unlike the strip.
            titlebar::resize_edges(&ctx);
            // A toast would cover the compact prompt.
            if !self.draw_backup_prompt(&ctx, true) {
                shell::toast(self, &ctx, now);
            }
            self.mini.fade_in(&ctx, now, Color32::BLACK);
            dev_screenshot(&ctx, now);
            return;
        }
        // The pill draws itself, its card, its shape and the toast.
        if layout == mini::Layout::Mini && mini::pill_active() {
            mini::pill(self, ui, now);
            self.draw_backup_prompt(&ctx, true);
            dev_screenshot(&ctx, now);
            return;
        }
        // The strip's window is cut to the same corner as the artwork it frames; the
        // full window keeps its corners.
        crate::fullscreen::set_rounded((layout == mini::Layout::Mini).then(|| (theme::thumb_radius() + 1.0) * ctx.pixels_per_point()));
        if layout != mini::Layout::Full {
            shell::background(self, ui, screen, now, None);
            if layout == mini::Layout::Mini {
                mini::strip(self, ui, now);
                titlebar::resize_sides(&ctx);
                if !self.draw_backup_prompt(&ctx, true) {
                    shell::toast(self, &ctx, now);
                }
                self.mini.fade_in(&ctx, now, shell::base_color(self));
            }
            dev_screenshot(&ctx, now);
            return;
        }
        shell::background(self, ui, screen, now, covered.then_some(bar_strip));
        if !self.fullscreen && !covered {
            // The top of the window, down to the search box's row: what's on it comes after.
            titlebar::drag_area(ui, egui::Rect::from_min_size(screen.min, egui::vec2(screen.width(), titlebar::HEIGHT)), "main");
        }
        if !self.fullscreen && covered {
            // Now playing hides the pages: the player bar keeps its full-width place.
            egui::Panel::bottom("player").resizable(false)
                .exact_size(self.bar_height())
                .frame(egui::Frame::new())
                .show_separator_line(false)
                .show(ui, |ui| shell::player_bar(self, ui, now, false));
        }
        if !self.fullscreen && !covered {
            use crate::preset::SidebarStyle;
            let side_alpha = app_style.sidebar_alpha.clamp(0.0, 1.0);
            // The logo's row is 32 points tall. On macOS it starts below the traffic
            // lights, which have the top row to themselves.
            let below = titlebar::below_lights(&ctx) as i8;
            let side_margin = egui::Margin { left: 14, right: 14, top: titlebar::top_margin(16, 32.0) + below, bottom: 16 };
            let side_frame = match app_style.sidebar {
                SidebarStyle::Glass => egui::Frame::new().fill(theme::panel(side_alpha)).inner_margin(side_margin),
                SidebarStyle::Transparent => egui::Frame::new().inner_margin(side_margin),
                SidebarStyle::Solid => egui::Frame::new().fill(look.solid()).inner_margin(side_margin),
                SidebarStyle::Floating => egui::Frame::new()
                    .fill(theme::panel(side_alpha.max(0.3)))
                    .stroke(egui::Stroke::new(1.0, theme::glass(0.08)))
                    .corner_radius(egui::CornerRadius::same(theme::panel_radius().max(12)))
                    .outer_margin(egui::Margin { left: 10, right: 4, top: 10 + below, bottom: 10 })
                    .inner_margin(egui::Margin::symmetric(12, 14)),
            };
            // As wide as it's drawn: the rail's width once collapsed.
            let side_w = shell::SIDEBAR_W - (shell::SIDEBAR_W - shell::rail_w()) * shell::sidebar_collapse(self, &ctx);
            // The sidebar first, so it runs the window's full height: the player floats
            // over the main section only, and the page content scrolls under it.
            egui::Panel::left("nav").resizable(false)
                .exact_size(side_w)
                .frame(side_frame)
                .show_separator_line(false)
                .show(ui, |ui| shell::sidebar(self, ui));
            let section = ui.available_rect_before_wrap();
            let q = theme::anim_bool(&ctx, "queue-drawer", self.queue_open && !self.np_open, 0.25);
            if q > 0.01 {
                // As wide as it was dragged, leaving the page room beside it.
                let room = screen.width() - side_w - shell::QUEUE_PAGE_MIN;
                let w = shell::queue_w(self, room);
                let panel = egui::Panel::right("queue").resizable(false)
                    .exact_size(w * q)
                    // Only the scroll bar's strip stays off the window's edge (and the
                    // resize border): the bar hugs the edge there, clear of the rows.
                    .frame(egui::Frame::new().fill(theme::panel(0.42)).inner_margin(egui::Margin { left: 14, right: titlebar::edge_inset() as i8, top: 16, bottom: 16 }))
                    .show_separator_line(false)
                    .show(ui, |ui| shell::queue_drawer(self, ui));
                // Once it's all the way out: the left edge drags.
                if q >= 1.0 {
                    shell::queue_resize_handle(self, &ctx, panel.response.rect, room);
                }
            }
            let main_right = ui.available_rect_before_wrap().right();
            egui::CentralPanel::default()
                // Nothing at the right: the pages' scroll bar hugs the window's edge (the
                // page keeps its own gutter inside), like the base this fork came from.
                // `pages::PAGE_INSET` on the left: full-bleed art (the artist's banner,
                // home's hero) paints across it to reach the sidebar's edge.
                .frame(egui::Frame::new().inner_margin(egui::Margin { left: pages::PAGE_INSET, right: 0, top: titlebar::top_margin(14, 42.0), bottom: 0 }))
                .show(ui, |ui| {
                    shell::top_bar(self, ui);
                    ui.add_space(2.0);
                    pages::page(self, ui, now);
                });
            // The player: a frosted strip over the bottom of the main section, above the
            // pages, so their last rows fade under it instead of stopping at a seam.
            let strip = egui::Rect::from_min_max(egui::pos2(section.left(), screen.bottom() - self.bar_height()), egui::pos2(main_right, screen.bottom()));
            egui::Area::new(egui::Id::new("player-bar"))
                .fixed_pos(strip.min)
                .order(egui::Order::Middle)
                .show(&ctx, |ui| {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(strip).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                        shell::player_bar(self, ui, now, true);
                    });
                });
        }
        if np > 0.001 {
            let pages = theme::set_mode(&ctx, false);
            nowplaying::overlay(self, &ctx, now);
            theme::set_mode(&ctx, pages);
        }
        self.draw_dialog(&ctx);
        palette::show(self, &ctx);
        notes::card(self, &ctx);
        notes::dialog(self, &ctx);
        if let Some(url) = self.share_pending.take() { ctx.copy_text(url); }
        shell::suggestions(self, &ctx);
        recognize::inline(self, &ctx);
        shell::toast(self, &ctx, now);

        // The player keeps the window buttons too: the top right stays the window's.
        titlebar::window_buttons(&ctx);
        titlebar::resize_edges(&ctx);
        // Back from the mini player.
        self.mini.fade_in(&ctx, now, shell::base_color(self));

        if dev_var("YTM_THEME_TOUR").is_some() {
            self.theme_tour(&ctx, now);
        } else {
            dev_screenshot(&ctx, now);
        }
    }

    /// Dev hook: `YTM_FAKE_POINTER=x,y` parks a synthetic pointer there, for testing
    /// hover behaviour without touching the real mouse.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.zoom = ctx.zoom_factor();
        dev_script(ctx, raw);
        // Dev hook: YTM_FAKE_WHEEL="secs,notches" injects one wheel event, for testing.
        if let Some((at, n)) = dev_var("YTM_FAKE_WHEEL").and_then(|v| {
            let (a, n) = v.split_once(',')?;
            Some((a.parse::<f64>().ok()?, n.parse::<f32>().ok()?))
        }) {
            let fired = egui::Id::new("dev-wheel-fired");
            let t = raw.time.unwrap_or(0.0);
            if t >= at && !ctx.data(|d| d.get_temp::<bool>(fired).unwrap_or(false)) {
                ctx.data_mut(|d| d.insert_temp(fired, true));
                raw.events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, -n),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                });
            } else if t < at {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        // Dev hook: YTM_LOG_WHEEL=1 logs the wheel events the window sends.
        if dev_var("YTM_LOG_WHEEL").is_some() {
            for e in raw.events.iter().filter(|e| matches!(e, egui::Event::MouseWheel { .. })) {
                log::info!("wheel t={:.3} {e:?}", raw.time.unwrap_or(0.0));
            }
        }
        let viewport_h = raw.screen_rect.map_or(800.0, |r| r.height());
        // Ahead of smooth scrolling: the wheel over a seek bar seeks rather than scrolls.
        self.seek_by_wheel(ctx, &mut raw.events, raw.time.unwrap_or(0.0));
        if self.wheel.filter(&mut raw.events, raw.time.unwrap_or(0.0), raw.predicted_dt, viewport_h) {
            ctx.request_repaint();
        }
        if let Some((x, y)) = dev_var("YTM_FAKE_POINTER").and_then(|v| {
            let (x, y) = v.split_once(',')?;
            Some((x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?))
        }) {
            raw.events.retain(|e| !matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerGone));
            raw.events.push(egui::Event::PointerMoved(egui::pos2(x, y)));
        }
    }

    /// egui's memory is a lot of scroll offsets and text cursors, written every 30 s
    /// and parsed at every launch. Nothing needs it back but the zoom, saved in `save`.
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // Where eframe reads it back from, before it sizes the window: the saved size is
        // in points at this zoom. Everything else in egui's memory starts fresh.
        storage.set_string("egui", format!("(options:(zoom_factor:{:?}))", self.zoom));
        if std::env::var_os("YTM_MUTE").is_none() {
            storage.set_string("volume", self.audio.own_volume().to_string());
        }
        let repeat = match self.queue.repeat {
            Repeat::Off => "off",
            Repeat::All => "all",
            Repeat::One => "one",
        };
        storage.set_string("repeat", repeat.into());
        let b = |v: bool| if v { "1" } else { "0" }.to_owned();
        storage.set_string("autoplay", b(self.autoplay));
        storage.set_string("recent_searches", serde_json::to_string(&self.recent_searches).unwrap_or_default());
        storage.set_string("jam_name", self.jam.name.clone());
        storage.set_string("jam_server", self.jam_server.clone());
        storage.set_string("jam_user", self.jam_user.clone());
        storage.set_string("jam_device", self.jam_device.clone());
        let cache = self.logged_in.then(|| AccountCache {
            name: self.account_name.clone(),
            avatar: self.account_avatar.clone(),
            playlists: self.library.as_ref().map(|l| l.playlists.clone()).or_else(|| self.sidebar_cache.clone()).unwrap_or_default(),
        });
        storage.set_string("account_cache", cache.and_then(|c| serde_json::to_string(&c).ok()).unwrap_or_default());
        storage.set_string("normalize", self.normalize.key().to_owned());
        storage.set_string("log_volume", b(self.log_volume));
        storage.set_string("pause_fade", b(self.pause_fade));
        storage.set_string("skip_silence", b(self.skip_silence));
        storage.set_string("high_quality", b(self.high_quality));
        storage.set_string("backup_stream", b(self.backup_stream));
        storage.set_string("local_network", b(self.local_network));
        storage.set_string("play_songs", b(self.play_songs));
        storage.set_string("show_video", b(self.show_video));
        storage.set_string("video_quality", self.video_quality.to_string());
        storage.set_string("video_fill", b(self.video_fill));
        storage.set_string("ambient_light", b(self.ambient_light));
        storage.set_string("hide_search_videos", b(self.hide_search_videos));
        storage.set_string("hide_explicit", b(self.hide_explicit));
        self.rating_settings.save(storage);
        storage.set_string("list_sorts", serde_json::to_string(&self.sorts.sorts).unwrap_or_default());
        storage.set_string("podcasts", b(self.show_podcasts));
        storage.set_string("comments", b(self.show_comments));
        storage.set_string("restricted_mode", b(self.restricted_mode));
        let folder = crate::downloads::folder();
        storage.set_string("download_dir", if folder == crate::downloads::default_folder() { String::new() } else { folder.display().to_string() });
        storage.set_string("output_device", self.destination.key());
        storage.set_string("output_device_name", self.destination_name.clone());
        // eframe has just saved the window's geometry. Minimized or in the tray that's
        // 0×0 at -32000, which would reopen as a speck: keep the last real one instead.
        if self.window_hidden {
            if let Some(w) = &self.good_window {
                storage.set_string("window", w.clone());
            }
        } else {
            self.good_window = storage.get_string("window");
        }
        // In the mini player, the full window's place is the one to reopen at.
        self.mini.save(storage);
        if let Some(w) = self.mini.full_window() {
            storage.set_string("window", w.clone());
            self.good_window = Some(w);
        }
        storage.set_string("close_to_tray", b(self.close_to_tray));
        storage.set_string("mini_x11", b(self.mini_x11));
        storage.set_string("song_notifications", b(self.song_notifications));
        storage.set_string("sidebar_collapsed", b(self.sidebar_collapsed));
        // The sidebar's playlist order, completed with any playlist that appeared since
        // it was last changed (so a drag can place them all).
        if let Some(l) = &self.library {
            for c in &l.playlists {
                if let Target::Playlist(id) = &c.target
                    && !self.playlist_order.contains(id)
                {
                    self.playlist_order.push(id.clone());
                }
            }
        }
        storage.set_string("playlist_order", self.playlist_order.join("\n"));
        storage.set_string("hidden_playlists", self.hidden_playlists.iter().cloned().collect::<Vec<_>>().join("\n"));
        storage.set_string("pinned_playlists", serde_json::to_string(&self.pinned).unwrap_or_default());
        // Pretend versions (dev hook) mustn't decide the real "what's new".
        if std::env::var_os("YTM_UPDATE_AS").is_none() {
            storage.set_string("last_version", crate::update::current_version());
        }
        if let Some(v) = &self.update_seen {
            storage.set_string("update_seen", v.clone());
        }
        storage.set_string("update_channel", if self.update_nightly { "nightly" } else { "stable" }.to_owned());
        storage.set_string("queue_width", format!("{:.0}", self.queue_w));
        storage.set_string("discord_enabled", b(self.discord_enabled));
        storage.set_string("discord", serde_json::to_string(&self.discord_prefs).unwrap_or_default());
        storage.set_string("discord_user", self.discord_link_user.as_ref().and_then(|u| serde_json::to_string(u).ok()).unwrap_or_default());
        if dev_var("YTM_APPEARANCE").is_none() {
            storage.set_string("appearance", self.appearance.key().to_owned());
        }
        if std::env::var_os("YTM_THEME").is_none() {
            storage.set_string("theme", self.theme_id.clone());
        }
        if dev_var("YTM_FONT").is_none() {
            storage.set_string("font", theme::font_choice());
        }
        storage.set_string("accent_controls", b(self.accent_controls));
        storage.set_string("anim_bg", b(self.anim_bg));
        storage.set_string("reactive_bg", b(self.reactive_bg));
        if dev_var("YTM_VISUAL").is_none() {
            storage.set_string("disable_blur", b(self.disable_blur));
        }
        storage.set_string("animated_covers", b(self.animated_covers));
        storage.set_string("signature_api", self.signature_api.clone());
        let hires_source = dedupe_hires(self.hires_sources.iter().map(String::as_str)).join("\n");
        let hires_disabled: Vec<&str> = self.hires_sources.iter().enumerate().filter(|(i, _)| !self.hires_enabled.get(*i).copied().unwrap_or(true)).map(|(_, s)| s.trim()).filter(|s| !s.is_empty()).collect();
        let hires_disabled = hires_disabled.join("\n");
        // app.ron keeps its copy for a version that reads nothing else, but the
        // sources' own file is the one written to survive a kill mid-save.
        crate::sources::store(self.backend.data_dir(), &crate::sources::Sources { hires_source: hires_source.clone(), hires_disabled: hires_disabled.clone() });
        storage.set_string("hires_source", hires_source);
        storage.set_string("hires_disabled", hires_disabled);
        storage.set_string("prefer_atmos", b(self.prefer_atmos));
        storage.set_string("show_nerd_stats", b(self.show_nerd_stats));
        storage.set_string("disable_direct_stream", b(self.disable_direct_stream));
        storage.set_string("jiosaavn", b(self.jiosaavn));
        storage.set_string("jiosaavn_quality", self.jiosaavn_quality.key().to_owned());
        storage.set_string("monochrome", b(self.monochrome));
        storage.set_string("mono_servers", self.mono_servers.join("\n"));
        storage.set_string("addons_on", b(self.addons_on));
        storage.set_string("mono_servers_on", b(self.mono_servers_on));
        storage.set_string("youtube_on", b(self.youtube_on));
        storage.set_string("source_priority", self.source_order.iter().map(|k| k.key()).collect::<Vec<_>>().join("\n"));
        storage.set_string("sponsorblock", b(self.sponsorblock));
        storage.set_string("time_left", b(self.time_left));
        storage.set_string("gapless", b(self.gapless));
        storage.set_string("crossfade", b(self.crossfade));
        storage.set_string("automix", b(self.automix));
        storage.set_string("crossfade_secs", self.crossfade_secs.to_string());
        storage.set_string("eq", b(self.eq_on));
        storage.set_string("eq_gains", self.eq_gains.map(|g| g.to_string()).join(","));
        storage.set_string("eq_no_clip", b(self.eq_no_clip));
        storage.set_string("tempo", b(self.tempo_on));
        storage.set_string("keep_pitch", b(self.keep_pitch));
        storage.set_string("show_roman", b(self.show_roman));
        storage.set_string("show_trans", b(self.show_trans));
        storage.set_string("lyrics_full_rate", b(self.lyrics_full_rate));
        // Background test runs mustn't change the listener's sources or per-song picks.
        if std::env::var_os("YTM_BACKGROUND").is_none() || std::env::var_os("YTM_SAVE_SESSION").is_some() {
            self.lyric_prefs.save(storage);
        }
        storage.set_string("np_art", b(self.np_tab == NpTab::Art));
        storage.set_string("np_bg", self.np_bg.map(|m| m.name().to_owned()).unwrap_or_default());
        storage.set_string("np_vol_dial", b(self.np_vol_dial));
        // Dev hook: YTM_VISUAL tries a preset without saving it as the listener's.
        if dev_var("YTM_VISUAL").is_none() {
            storage.set_string("visual_preset", self.visual.key().to_owned());
        }
        storage.set_string("reduce_motion", b(self.reduce_motion));
        storage.set_string("cover_fx", b(self.cover_fx));
        storage.set_string("lyric_fx", b(self.lyric_fx));
        storage.set_string("lyric_light", b(self.lyric_light));
        self.keybinds.bindings.save(storage);
        // Background test runs leave the user's real "last song" alone unless asked, and
        // where long tracks were left.
        let test_run = std::env::var_os("YTM_BACKGROUND").is_some() && std::env::var_os("YTM_SAVE_SESSION").is_none();
        if let Some(s) = self.session_json().filter(|_| !test_run) {
            storage.set_string(SESSION_KEY, s);
        }
        if !test_run {
            self.note_where_left();
            storage.set_string("resume_points", serde_json::to_string(&self.resume).unwrap_or_default());
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.settle_now();
        if let (Some(bg), Some(gl)) = (&self.bg, gl) {
            bg.destroy(gl);
        }
        // Presence doesn't come down with the app on its own — Discord keeps showing
        // it for a while after the app behind it goes — so the card goes here, before
        // anything that relaunches or installs.
        if let Some(d) = self.discord.take() {
            d.quit();
        }
        if let Some(link) = self.discord_link.take() {
            // The linked card lives on the account's gateway session; the session
            // goes here too, which takes the card with it.
            if let Some(token) = self.discord_link_token.clone() {
                link.set_presence(token, None);
            }
            link.shutdown();
        }
        // A downloaded update installs only when the user restarted for it; nothing is
        // installed behind their back as the app closes. The settings' backup into the
        // update is `main`'s to take, after `run_native` has torn eframe's storage
        // (and the background thread that writes app.ron) down — here that write
        // would still be on its way, and a backup taken off it could race it.
        if let Some(u) = &self.updater
            && self.restart_for_update
        {
            u.install(true);
        } else if self.restart_app {
            crate::RESTART.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

pub(in crate::ui) const SESSION_KEY: &str = "session";

/// How many animated covers may be decoding at once: the player's sleeve, the mini
/// player's, and a few pages' worth. The least recently used one makes way for a new
/// view, and a view nothing has asked for lately is dropped outright.
pub(in crate::ui) const MOTION_VIEWS: usize = 8;

/// One entry per distinct addon link. Only an exact repeat is dropped: a second link on
/// the same addon host (a refreshed token, or another addon served from there) is a
/// source the user asked for and stays. The backend still talks to each exact link
/// once, so a link pasted twice can't fire duplicate searches and streams at one
/// server, which is how a working source starts answering 502.
pub(in crate::ui) fn dedupe_hires<'a>(links: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for link in links {
        let link = link.trim();
        if !link.is_empty() && seen.insert(link.to_owned()) {
            out.push(link.to_owned());
        }
    }
    out
}

/// The heights offered for music videos. Decoding is on the CPU: 720p is easy, 1080p takes
/// about three times as much.
pub(in crate::ui) const VIDEO_QUALITIES: [u32; 4] = [1080, 720, 480, 360];

/// The last unfiltered Home feed, shown at launch until the new one arrives.
#[derive(serde::Serialize, serde::Deserialize)]
pub(in crate::ui) struct HomeCache {
    pub logged_in: bool,
    pub chips: Vec<crate::model::Chip>,
    pub shelves: Vec<crate::model::Shelf>,
}

impl HomeCache {
    /// Writes it (`None` removes it) off the UI thread. A write started later always wins,
    /// and a half-written file is never left behind.
    pub(in crate::ui) fn store(dir: &std::path::Path, cache: Option<Self>) {
        static STARTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        static WRITTEN: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
        let n = STARTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let path = dir.join(HOME_CACHE);
        std::thread::spawn(move || {
            let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
            if *written > n {
                return;
            }
            *written = n;
            match cache.and_then(|c| serde_json::to_vec(&c).ok()) {
                Some(json) => {
                    let tmp = path.with_extension("json.tmp");
                    let _ = std::fs::write(&tmp, json).and_then(|_| std::fs::rename(&tmp, &path));
                }
                None => {
                    let _ = std::fs::remove_file(&path);
                }
            }
        });
    }
}

pub(in crate::ui) const HOME_CACHE: &str = "home.json";

/// What the sidebar and the account button show, kept for the next launch.
#[derive(serde::Serialize, serde::Deserialize)]
pub(in crate::ui) struct AccountCache {
    pub(in crate::ui) name: Option<String>,
    pub(in crate::ui) avatar: Option<String>,
    pub(in crate::ui) playlists: Vec<Card>,
}

/// When the sleep timer pauses: at a moment (the audio thread pauses then, see
/// `AudioCmd::SleepAt`), or once the song playing ends, holding the next one at its start.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Sleep {
    At(std::time::Instant),
    SongEnd,
}

/// What's saved between launches so the player picks up where it left off.
#[derive(serde::Serialize, serde::Deserialize)]
pub(in crate::ui) struct Session {
    pub(in crate::ui) queue: Vec<Track>,
    pub(in crate::ui) index: usize,
    pub(in crate::ui) position_ms: u64,
    pub(in crate::ui) duration_ms: u64,
    #[serde(default)]
    pub(in crate::ui) listened_at: u64,
    /// The song version that was playing for the current music video: the position is its.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::ui) playing_as: Option<Track>,
    /// Shuffled: the order to go back to, so shuffle is still on after a restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::ui) unshuffled: Option<Vec<Track>>,
}

/// The song playing now, for the event it's owed when it stops being current.
pub(crate) struct Watched {
    pub(in crate::ui) track: Track,
    /// Unix seconds once it actually began playing, which is the event's timestamp.
    pub(in crate::ui) started: Option<u64>,
    pub(in crate::ui) played: f32,
}

/// The song version playing in place of the music video `listed`, in play `generation`.
pub(crate) struct PlayingAs {
    pub(in crate::ui) generation: u64,
    pub(in crate::ui) listed: String,
    pub(in crate::ui) song: Track,
}

/// The next track staged into the audio engine for gapless handoff behind `after`.
pub(crate) struct StagedNext {
    pub(in crate::ui) after: u64,
    pub(in crate::ui) generation: u64,
    pub(in crate::ui) repeat_one: bool,
    pub(in crate::ui) want_song: bool,
    pub(in crate::ui) track: Track,
}


/// A restored window size can exceed the monitor (e.g. saved after maximizing),
/// leaving the player bar partly off-screen. Once at startup, maximize instead.
pub(in crate::ui) fn fit_window_to_monitor(ctx: &egui::Context) {
    let done = egui::Id::new("fit-window-checked");
    if ctx.data(|d| d.get_temp::<bool>(done).unwrap_or(false)) {
        return;
    }
    if std::env::var_os("YTM_BACKGROUND").is_some() {
        // eframe re-applies the saved (often maximized) window state regardless of the
        // builder, so push the test window off-screen here, before it's ever shown.
        ctx.data_mut(|d| d.insert_temp(done, true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(-4000.0, 0.0)));
        // YTM_SIZE=WxH tests other window sizes (e.g. the narrow layout).
        let size = std::env::var("YTM_SIZE").ok().and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some(egui::vec2(w.parse().ok()?, h.parse().ok()?))
        });
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size.unwrap_or(egui::vec2(1920.0, 1057.0))));
        return;
    }
    let (outer, monitor, maximized) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().monitor_size, i.viewport().maximized));
    let (Some(outer), Some(monitor)) = (outer, monitor) else { return };
    ctx.data_mut(|d| d.insert_temp(done, true));
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, monitor);
    // A saved size below the minimum (closed while minimized saves a tiny one, which
    // eframe restores as-is) would open a window too small to see: start over centred.
    let min = egui::Vec2::from(crate::MIN_SIZE);
    if maximized != Some(true) && (outer.width() < min.x || outer.height() < min.y) {
        let size = egui::Vec2::from(crate::DEFAULT_SIZE).min(monitor * 0.9).max(min);
        log::info!("window {outer:?} is below the minimum size; resetting to {size:?}");
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(((monitor - size) / 2.0).max(egui::Vec2::ZERO).to_pos2()));
        return;
    }
    // A little slack for the invisible resize borders Windows adds around the frame.
    if maximized != Some(true) && !screen.expand(12.0).contains_rect(outer) {
        log::info!("window {outer:?} exceeds monitor {monitor:?}; maximizing");
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
    }
}

/// Fisher-Yates with a clock-seeded xorshift; shuffling doesn't need a real RNG crate.
pub fn shuffle<T>(v: &mut [T]) {
    let mut x = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x9e37_79b9_7f4a_7c15, |d| d.as_nanos() as u64)
        | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

/// The OS's encrypted credential store, where sign-ins are kept: the settings text
/// names the one the app is actually using.
pub fn secret_store() -> &'static str {
    if cfg!(target_os = "macos") {
        "the login Keychain"
    } else if cfg!(windows) {
        "Windows Credential Manager"
    } else {
        "the system keyring"
    }
}

/// The output device picker's entry for following the OS's own choice, named after it.
pub fn system_device_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS default"
    } else if cfg!(windows) {
        "Windows default"
    } else {
        "System default"
    }
}

/// Whether this copy looks for updates at all: the installed or portable app (which
/// update themselves), or the .deb (which is only told when a new version is out). It
/// can't change while running, and the check touches the disk, so it runs once.
pub(in crate::ui) fn updatable() -> bool {
    static UPDATABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *UPDATABLE.get_or_init(|| crate::update::installed() || crate::update::portable_dir().is_some() || crate::update::packaged())
}

pub fn fmt_time(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The time still to go ("-0:51"), with `left` and a length to count down from. Whole
/// seconds of both, so the time so far and the time left add up to the length; never
/// past it.
pub(in crate::ui) fn fmt_left(pos: f32, total: f32, left: bool) -> Option<String> {
    (left && total > 0.0).then(|| format!("-{}", fmt_time((total as u32).saturating_sub(pos as u32))))
}

/// The right end of a time split along a seek bar: the song's length, or with `left` the
/// time still to go ("0:36 ... -0:51").
pub fn fmt_end(pos: f32, total: f32, left: bool) -> String {
    fmt_left(pos, total, left).unwrap_or_else(|| fmt_time(total as u32))
}

/// A running time as one label: "0:36 / 1:27", or with `left` the time still to go of
/// the length ("-0:51 / 1:27"), so one side runs and the other stays put either way.
/// `msg` without the request URLs reqwest's errors name ("… for url (https://…)"), which
/// tell a listener nothing and run a toast across the window (#361). The log keeps them.
pub(in crate::ui) fn without_urls(mut msg: String) -> String {
    const AT: &str = " for url (";
    while let Some(start) = msg.find(AT) {
        // Up to the bracket that closes it.
        let open = start + AT.len() - 1;
        let mut depth = 0;
        let end = msg[open..].char_indices().find_map(|(i, c)| {
            depth += match c {
                '(' => 1,
                ')' => -1,
                _ => 0,
            };
            (depth == 0).then_some(open + i + 1)
        });
        let Some(end) = end else { break };
        msg.replace_range(start..end, "");
    }
    msg
}


pub fn fmt_running(pos: f32, total: f32, left: bool) -> String {
    format!("{} / {}", fmt_left(pos, total, left).unwrap_or_else(|| fmt_time(pos as u32)), fmt_time(total as u32))
}
