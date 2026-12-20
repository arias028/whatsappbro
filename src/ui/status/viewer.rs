use super::*;

pub(super) fn show_viewer_fullscreen(app: &mut App, ui: &mut egui::Ui, window: Rect) {
    let palette = app.palette;
    let ctx = ui.ctx().clone();
    let Some(mut viewer) = app.status_viewer.clone() else {
        return;
    };

    // Preserve the author order captured when the viewer opened so viewing the
    // last unviewed item of an author in Recent advances to the next Recent
    // author instead of jumping into Viewed.
    let mut available = ordered_author_reels(app);
    let mut ordered_reels: Vec<AuthorReel> = Vec::with_capacity(available.len());
    for author_id in &viewer.author_order {
        if let Some(pos) = available.iter().position(|r| r.author == *author_id) {
            ordered_reels.push(available.remove(pos));
        }
    }
    ordered_reels.extend(available);
    let Some(reel_pos) = ordered_reels.iter().position(|r| r.author == viewer.author) else {
        app.actions.push(Action::StopStatusVideo);
        app.status_viewer = None;
        return;
    };
    let reel = &ordered_reels[reel_pos];
    if reel.items.is_empty() {
        app.actions.push(Action::StopStatusVideo);
        app.status_viewer = None;
        return;
    }
    if viewer.index >= reel.items.len() {
        viewer.index = reel.items.len() - 1;
    }
    let current = reel.items[viewer.index].clone();

    // Auto-mark viewed + auto-download image/video media
    if !current.from_me && !current.viewed {
        app.actions.push(Action::MarkStatusViewed {
            author: current.author.clone(),
            id: current.id.clone(),
        });
    }
    if let Some(media) = current.content.media()
        && matches!(media.state, MediaState::Idle)
        && media.path.as_ref().is_none_or(|p| !p.exists())
    {
        app.actions.push(Action::DownloadStatusMedia {
            id: current.id.clone(),
        });
    }

    // Inline auto-play video handling
    let now = ctx.input(|i| i.time);
    let reply_focused = ctx.text_edit_focused();
    let menu_open = viewer.menu_open || viewer.show_reactions || egui::Popup::is_any_open(&ctx);
    let image_loading = matches!(
        &current.content,
        Content::Image { media, .. } if media.path.as_ref().is_none_or(|p| !p.exists())
    );
    let effectively_paused = viewer.paused || reply_focused || menu_open || image_loading;
    if effectively_paused && !viewer.was_paused {
        viewer.elapsed_before_pause =
            (viewer.elapsed_before_pause + (now - viewer.started_at).max(0.0)).min(AUTO_ADVANCE_SECS);
        viewer.was_paused = true;
    } else if !effectively_paused && viewer.was_paused {
        viewer.started_at = now;
        viewer.was_paused = false;
    }

    let video_path = match &current.content {
        Content::Video { media, .. } => media.path.as_ref().filter(|p| p.exists()).cloned(),
        _ => None,
    };
    let is_video = matches!(current.content, Content::Video { .. });
    let is_audio = matches!(current.content, Content::Audio { .. });
    let video_key = format!("status:{}", current.id);

    let mut step_delta: i32 = 0;
    let mut close = false;
    let mut toggle_pause = false;

    let mut video_status: Option<crate::video::Status> = None;
    if is_video {
        if let Some(path) = video_path.as_ref() {
            if viewer.video_started_id.as_deref() != Some(current.id.as_str()) {
                viewer.video_started_id = Some(current.id.clone());
                viewer.video_had_session = false;
                app.actions.push(Action::PlayStatusVideo {
                    id: current.id.clone(),
                    path: path.clone(),
                });
            }
            app.video.saw(&video_key);
            video_status = app.video.status(&video_key);
            if let Some(vs) = video_status.as_ref() {
                viewer.video_had_session = true;
                let playing = matches!(vs.state, crate::video::State::Playing);
                if effectively_paused && playing {
                    app.actions.push(Action::SetStatusVideoPaused(true));
                } else if !effectively_paused && matches!(vs.state, crate::video::State::Paused) {
                    app.actions.push(Action::SetStatusVideoPaused(false));
                }
            } else if viewer.video_had_session && !effectively_paused {
                // Video reached the end: auto-advance to next status
                step_delta = 1;
            }
        }
    } else if viewer.video_started_id.is_some() {
        viewer.video_started_id = None;
        viewer.video_had_session = false;
        app.actions.push(Action::StopStatusVideo);
    }

    // Compute progress & auto-advance
    let elapsed = if effectively_paused {
        viewer.elapsed_before_pause
    } else {
        viewer.elapsed_before_pause + (now - viewer.started_at).max(0.0)
    };
    let progress = if is_video {
        if let Some(vs) = video_status.as_ref() {
            if !effectively_paused {
                ctx.request_repaint_after(std::time::Duration::from_millis(33));
            }
            vs.fraction()
        } else {
            // Keep bar at 0 while downloading / loading first frame
            0.0
        }
    } else {
        if image_loading {
            viewer.started_at = now;
            viewer.elapsed_before_pause = 0.0;
            0.0
        } else {
            if !effectively_paused {
                if elapsed >= AUTO_ADVANCE_SECS {
                    step_delta = 1;
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(33));
                }
            }
            (elapsed / AUTO_ADVANCE_SECS).clamp(0.0, 1.0) as f32
        }
    };

    if !reply_focused && !menu_open {
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
            step_delta = 1;
        } else if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
            step_delta = -1;
        } else if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
            toggle_pause = true;
        }
    }

    // Full-screen dark backdrop matching WhatsApp Web
    let dark = Color32::from_rgb(11, 20, 26);
    ui.painter().rect_filled(window, 0.0, dark);
    let _ = ui.allocate_rect(window, Sense::hover());

    // Drag region along the very top, keeping clear of native caption controls
    let top_chrome = Rect::from_min_size(window.min, vec2(window.width(), 56.0));
    crate::ui::caption_drag(ui, top_chrome);
    let room = crate::ui::caption_room(ui.ctx(), top_chrome, 0.0);

    // Corner Back (left) and Close (right) buttons — clean borderless WA Web icons
    let top_inset = 18.0_f32.max(if room.right > 0.0 || room.left > 0.0 {
        theme::TOP_BAR_HEIGHT + 6.0
    } else {
        18.0
    });
    let back_rect = Rect::from_min_size(
        pos2(window.left() + 20.0, window.top() + top_inset),
        vec2(40.0, 40.0),
    );
    let mut back_ui = ui.new_child(egui::UiBuilder::new().max_rect(back_rect));
    if theme::circle_button(
        &mut back_ui,
        Icon::ArrowLeft,
        40.0,
        Color32::TRANSPARENT,
        Color32::from_white_alpha(28),
        Color32::WHITE,
        "Back",
    )
    .clicked()
    {
        close = true;
    }

    let close_rect = Rect::from_min_size(
        pos2(window.right() - 60.0, window.top() + top_inset),
        vec2(40.0, 40.0),
    );
    let mut close_ui = ui.new_child(egui::UiBuilder::new().max_rect(close_rect));
    if theme::circle_button(
        &mut close_ui,
        Icon::X,
        40.0,
        Color32::TRANSPARENT,
        Color32::from_white_alpha(28),
        Color32::WHITE,
        "Close",
    )
    .clicked()
    {
        close = true;
    }

    // Centered WhatsApp Web vertical story column
    let is_text = matches!(current.content, Content::Text { .. });
    let col_max_w = if is_text { 460.0 } else { 620.0 };
    let col_w = (window.width() - 160.0).clamp(280.0, col_max_w);
    let col_left = window.center().x - col_w * 0.5;
    let bottom_h = if current.from_me { 28.0 } else { 76.0 };
    let header_top = window.top() + top_inset;
    let header_h = 64.0_f32;

    // 1. Segmented progress bar + WhatsApp Web author header
    let story_head_rect = Rect::from_min_size(pos2(col_left, header_top), vec2(col_w, header_h));
    let mut head_ui = ui.new_child(egui::UiBuilder::new().max_rect(story_head_rect));
    let mut more_btn_rect = Rect::NOTHING;
    head_ui.vertical(|ui| {
        let count = reel.items.len().max(1);
        let gap = 4.5;
        let seg_w = ((col_w - gap * (count - 1) as f32) / count as f32).max(4.0);
        let (bar_rect, _) = ui.allocate_exact_size(vec2(col_w, 3.0), Sense::hover());
        for i in 0..count {
            let x = bar_rect.left() + i as f32 * (seg_w + gap);
            let r = Rect::from_min_size(pos2(x, bar_rect.top()), vec2(seg_w, 3.0));
            ui.painter()
                .rect_filled(r, CornerRadius::same(2), Color32::from_white_alpha(75));
            let fill_frac = if i < viewer.index {
                1.0
            } else if i == viewer.index {
                progress
            } else {
                0.0
            };
            if fill_frac > 0.0 {
                let fr = Rect::from_min_size(r.min, vec2((seg_w * fill_frac).max(2.0), 3.0));
                ui.painter()
                    .rect_filled(fr, CornerRadius::same(2), Color32::WHITE);
            }
        }

        ui.add_space(10.0);

        ui.horizontal(|ui| {
            let avatar_rect = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover()).0;
            let display_name = if current.from_me {
                gettext(app.locale, "My status").into_owned()
            } else {
                app.display_name_or(&reel.author, reel.author_name.as_deref())
            };
            let avatar = app.avatar(&reel.author).map(|p| p.to_path_buf());
            widgets::paint_avatar(
                ui,
                &palette,
                avatar_rect,
                &display_name,
                &reel.author,
                avatar.as_deref(),
            );
            ui.add_space(10.0);
            ui.vertical(|ui| {
                theme::text(ui, &display_name, theme::semibold(14.5), Color32::WHITE);
                theme::text(
                    ui,
                    &format_status_time(current.timestamp),
                    theme::regular(12.0),
                    Color32::from_white_alpha(180),
                );
            });

            // Right header icons matching WhatsApp Web: Pause/Play, Mute/Unmute, More (...)
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let more_fill = if viewer.menu_open {
                    Color32::from_rgba_unmultiplied(64, 78, 86, 185)
                } else {
                    Color32::TRANSPARENT
                };
                let more_btn = theme::circle_button(
                    ui,
                    Icon::Ellipsis,
                    36.0,
                    more_fill,
                    Color32::from_white_alpha(38),
                    Color32::WHITE,
                    "Menu",
                );
                more_btn_rect = more_btn.rect;
                if more_btn.clicked() {
                    viewer.menu_open = !viewer.menu_open;
                    if viewer.menu_open {
                        viewer.show_reactions = false;
                    }
                }

                ui.add_space(6.0);
                if is_video || is_audio {
                    let muted = app.video.muted();
                    let vol_icon = if muted { Icon::VolumeX } else { Icon::Volume2 };
                    if theme::circle_button(
                        ui,
                        vol_icon,
                        36.0,
                        Color32::TRANSPARENT,
                        Color32::from_white_alpha(38),
                        Color32::WHITE,
                        if muted { "Unmute" } else { "Mute" },
                    )
                    .clicked()
                    {
                        app.actions.push(Action::ToggleVideoSound);
                    }
                    ui.add_space(6.0);
                }

                let pause_icon = if viewer.paused {
                    Icon::Play
                } else {
                    Icon::Pause
                };
                if theme::circle_button(
                    ui,
                    pause_icon,
                    36.0,
                    Color32::TRANSPARENT,
                    Color32::from_white_alpha(38),
                    Color32::WHITE,
                    if viewer.paused { "Play" } else { "Pause" },
                )
                .clicked()
                {
                    toggle_pause = true;
                }
            });
        });
    });

    // 2. Centered story content stage (full height, inline auto-playing video!)
    let stage_top = header_top + header_h + 8.0;
    let stage_bottom = (window.bottom() - bottom_h - 8.0).max(stage_top + 180.0);
    let stage_rect = Rect::from_min_max(
        pos2(col_left, stage_top),
        pos2(col_left + col_w, stage_bottom),
    );
    let mut stage_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(stage_rect)
            .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
    );
    if render_status_content(
        &mut stage_ui,
        &current,
        stage_rect,
        video_status.as_ref(),
        viewer.paused,
    ) {
        toggle_pause = true;
    }

    // 3. Far-left and far-right floating navigation chevrons (WhatsApp Web style)
    let nav_y = stage_rect.center().y;
    let has_prev = viewer.index > 0 || reel_pos > 0;
    if has_prev {
        let prev_rect =
            Rect::from_center_size(pos2(window.left() + 42.0, nav_y), vec2(44.0, 44.0));
        let mut prev_ui = ui.new_child(egui::UiBuilder::new().max_rect(prev_rect));
        if theme::circle_button(
            &mut prev_ui,
            Icon::ChevronLeft,
            44.0,
            Color32::from_white_alpha(22),
            Color32::from_white_alpha(48),
            Color32::WHITE,
            "Previous",
        )
        .clicked()
        {
            step_delta = -1;
        }
    }
    let has_next = viewer.index + 1 < reel.items.len() || reel_pos + 1 < ordered_reels.len();
    if has_next {
        let next_rect =
            Rect::from_center_size(pos2(window.right() - 42.0, nav_y), vec2(44.0, 44.0));
        let mut next_ui = ui.new_child(egui::UiBuilder::new().max_rect(next_rect));
        if theme::circle_button(
            &mut next_ui,
            Icon::ChevronRight,
            44.0,
            Color32::from_white_alpha(22),
            Color32::from_white_alpha(48),
            Color32::WHITE,
            "Next",
        )
        .clicked()
        {
            step_delta = 1;
        }
    }

    // 4. Bottom reply bar: frameless Smile emoji modal toggle + Liquid Glass
    // "Type a reply…" pill + Liquid Glass Heart / Send orb
    let mut emoji_anchor = Rect::NOTHING;
    if !current.from_me {
        let bar_w = (window.width() - 48.0).clamp(280.0, 560.0);
        let reply_rect = Rect::from_min_max(
            pos2(window.center().x - bar_w * 0.5, window.bottom() - bottom_h),
            pos2(window.center().x + bar_w * 0.5, window.bottom() - 12.0),
        );
        let mut reply_ui = ui.new_child(egui::UiBuilder::new().max_rect(reply_rect));
        reply_ui.vertical_centered(|ui| {
            // Main reply row
            ui.horizontal(|ui| {
                let mut send_reply = false;
                let pill_w = (bar_w - 54.0).max(200.0);
                let pill_slot = ui.painter().add(egui::Shape::Noop);
                let pill_frame = Frame::NONE
                    .fill(Color32::TRANSPARENT)
                    .corner_radius(CornerRadius::same(22))
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.set_min_width(pill_w);
                        ui.set_min_height(30.0);
                        ui.horizontal_centered(|ui| {
                            let smile_color = if viewer.show_reactions {
                                palette.accent
                            } else {
                                Color32::from_white_alpha(195)
                            };
                            let emoji_btn = theme::icon_button(
                                ui,
                                Icon::Smile,
                                20.0,
                                smile_color,
                                Color32::WHITE,
                                "Emoji",
                            );
                            emoji_anchor = emoji_btn.rect;
                            if emoji_btn.clicked() {
                                viewer.show_reactions = !viewer.show_reactions;
                                if viewer.show_reactions {
                                    viewer.menu_open = false;
                                    app.picker_search.clear();
                                    app.picker_focus = true;
                                }
                            }
                            ui.add_space(6.0);
                            let resp = ui.add_sized(
                                vec2((pill_w - 54.0).max(120.0), 24.0),
                                TextEdit::singleline(&mut viewer.reply_text)
                                    .frame(Frame::NONE)
                                    .font(theme::regular(14.5))
                                    .text_color(Color32::WHITE)
                                    .hint_text(
                                        egui::RichText::new("Type a reply…")
                                            .font(theme::regular(14.5))
                                            .color(Color32::from_white_alpha(140)),
                                    ),
                            );
                            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                send_reply = true;
                            }
                        });
                    });
                let pill_rect = pill_frame.response.rect;
                ui.painter().set(
                    pill_slot,
                    crate::ui::glass::surface(
                        &palette,
                        pill_rect,
                        pill_rect.height() / 2.0,
                        Color32::from_rgba_unmultiplied(30, 40, 46, 152),
                    ),
                );

                ui.add_space(10.0);
                let has_text = !viewer.reply_text.trim().is_empty();
                if has_text {
                    if theme::circle_button(
                        ui,
                        Icon::Send,
                        44.0,
                        palette.accent,
                        palette.accent_hover,
                        Color32::WHITE,
                        "Reply",
                    )
                    .clicked()
                    {
                        send_reply = true;
                    }
                } else {
                    let heart_tint = if viewer.liked {
                        Color32::from_rgb(37, 211, 102)
                    } else {
                        Color32::WHITE
                    };
                    if theme::circle_button(
                        ui,
                        Icon::Heart,
                        44.0,
                        Color32::from_rgb(32, 44, 51),
                        Color32::from_rgb(44, 58, 67),
                        heart_tint,
                        "Like status",
                    )
                    .clicked()
                    {
                        viewer.liked = true;
                        app.actions.push(Action::ReplyToStatus {
                            author: current.author.clone(),
                            status_id: current.id.clone(),
                            text: "❤️".to_owned(),
                        });
                        viewer.reply_sent_flash = Some(now);
                    }
                }

                if send_reply && has_text {
                    app.actions.push(Action::ReplyToStatus {
                        author: current.author.clone(),
                        status_id: current.id.clone(),
                        text: std::mem::take(&mut viewer.reply_text),
                    });
                    viewer.show_reactions = false;
                    viewer.reply_sent_flash = Some(now);
                }
            });

            if let Some(sent_at) = viewer.reply_sent_flash
                && now - sent_at < 2.2
            {
                ui.add_space(2.0);
                theme::text(ui, "Reply sent", theme::medium(11.5), palette.accent);
            }
        });
    }

    // 5. Floating Liquid Glass Emoji Picker modal above the reply pill
    // (rendered on Order::Tooltip so it always sits cleanly above the viewer).
    if !current.from_me && emoji_anchor.is_positive() {
        let (picked, should_close) =
            crate::ui::picker::show_status_emoji_picker(app, &ctx, viewer.show_reactions, emoji_anchor);
        if let Some(emoji) = picked {
            viewer.reply_text.push_str(&emoji);
        }
        if should_close {
            viewer.show_reactions = false;
        }
    }

    // 6. Floating Liquid Glass `•••` menu anchored right-aligned under the
    // header More button (Order::Tooltip so it always paints ON TOP of status
    // photos/videos and matches the chat list `•••` menu!).
    let more_fade = crate::motion::fade(
        &ctx,
        egui::Id::new("status-viewer-more-fade"),
        viewer.menu_open,
        0.16,
        0.11,
    );
    if (viewer.menu_open || more_fade > 0.005) && more_btn_rect.is_positive() {
        let delete_label = gettext(app.locale, "Delete");
        let open_chat_label = gettext(app.locale, "Open chat");
        let download_label = gettext(app.locale, "Download");
        let menu_w = widgets::menu_width(
            ui,
            &[
                delete_label.as_ref(),
                open_chat_label.as_ref(),
                download_label.as_ref(),
            ],
            true,
        )
        .max(192.0);
        let menu_x = (more_btn_rect.right() - menu_w)
            .clamp(window.left() + 8.0, (window.right() - menu_w - 8.0).max(window.left() + 8.0));
        let glide = (1.0 - more_fade) * -6.0;
        let menu_y = (more_btn_rect.bottom() + 8.0 + glide)
            .clamp(window.top() + 8.0, (window.bottom() - 110.0).max(window.top() + 8.0));
        let area = egui::Area::new(egui::Id::new("status-viewer-more-menu"))
            .fixed_pos(pos2(menu_x, menu_y))
            .order(egui::Order::Tooltip)
            .show(&ctx, |ui| {
                ui.multiply_opacity(more_fade);
                let bg_slot = ui.painter().add(egui::Shape::Noop);
                let framed = Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width((menu_w - 16.0).max(160.0));
                        if current.from_me {
                            if widgets::menu_item_danger(
                                ui,
                                &palette,
                                Some(Icon::Trash),
                                delete_label.as_ref(),
                            ) {
                                app.actions.push(Action::DeleteStatus {
                                    id: current.id.clone(),
                                });
                                viewer.menu_open = false;
                                if reel.items.len() <= 1 {
                                    close = true;
                                } else {
                                    app.actions.push(Action::StopStatusVideo);
                                    step_delta = 0;
                                    viewer.index = viewer.index.saturating_sub(1);
                                    viewer.started_at = now;
                                    viewer.elapsed_before_pause = 0.0;
                                    viewer.was_paused = false;
                                    viewer.video_started_id = None;
                                    viewer.video_had_session = false;
                                }
                            }
                        } else if widgets::menu_item(
                            ui,
                            &palette,
                            Some(Icon::MessageCircle),
                            open_chat_label.as_ref(),
                        ) {
                            app.actions.push(Action::OpenChat(current.author.clone()));
                            viewer.menu_open = false;
                            close = true;
                        }
                        if let Some(path) = current
                            .content
                            .media()
                            .and_then(|m| m.path.as_ref())
                            .filter(|p| p.exists())
                        {
                            if widgets::menu_item(
                                ui,
                                &palette,
                                Some(Icon::Download),
                                download_label.as_ref(),
                            ) {
                                let name = path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| {
                                        let ext = path
                                            .extension()
                                            .and_then(|e| e.to_str())
                                            .unwrap_or("bin");
                                        format!("status.{ext}")
                                    });
                                app.actions.push(Action::SaveAttachmentAs {
                                    path: path.clone(),
                                    name,
                                });
                                viewer.menu_open = false;
                            }
                        }
                    });
                let rect = framed.response.rect;
                if rect.is_positive() {
                    ui.painter().set(
                        bg_slot,
                        crate::ui::glass::surface_faded(
                            &palette,
                            rect,
                            16.0,
                            palette.glass_popup(),
                            more_fade,
                        ),
                    );
                }
            });
        let menu_rect = area.response.rect;
        if viewer.menu_open
            && ctx.input(|input| {
                input.pointer.any_pressed()
                    && input
                        .pointer
                        .interact_pos()
                        .is_some_and(|pos| !menu_rect.contains(pos) && !more_btn_rect.contains(pos))
            })
        {
            viewer.menu_open = false;
        }
    }

    // Apply pause toggle
    if toggle_pause {
        viewer.paused = !viewer.paused;
        if viewer.paused {
            viewer.elapsed_before_pause = elapsed;
            viewer.was_paused = true;
            if is_video {
                app.actions.push(Action::SetStatusVideoPaused(true));
            }
        } else {
            viewer.started_at = now;
            viewer.was_paused = false;
            if is_video {
                app.actions.push(Action::SetStatusVideoPaused(false));
            }
        }
    }

    // Apply navigation step
    if close {
        app.actions.push(Action::StopStatusVideo);
        app.status_viewer = None;
        return;
    }
    if step_delta > 0 {
        app.actions.push(Action::StopStatusVideo);
        if viewer.index + 1 < reel.items.len() {
            viewer.index += 1;
            viewer.started_at = now;
            viewer.elapsed_before_pause = 0.0;
            viewer.paused = false;
            viewer.was_paused = false;
            viewer.video_started_id = None;
            viewer.video_had_session = false;
            viewer.show_reactions = false;
            viewer.menu_open = false;
            viewer.liked = false;
            app.status_viewer = Some(viewer);
        } else if reel_pos + 1 < ordered_reels.len() {
            let next_reel = &ordered_reels[reel_pos + 1];
            let next_idx = next_reel.items.iter().position(|s| !s.viewed).unwrap_or(0);
            open_viewer_with_order(
                app,
                &ctx,
                next_reel.author.clone(),
                next_idx,
                viewer.author_order,
            );
        } else {
            app.status_viewer = None;
        }
    } else if step_delta < 0 {
        app.actions.push(Action::StopStatusVideo);
        if viewer.index > 0 {
            viewer.index -= 1;
            viewer.started_at = now;
            viewer.elapsed_before_pause = 0.0;
            viewer.paused = false;
            viewer.was_paused = false;
            viewer.video_started_id = None;
            viewer.video_had_session = false;
            viewer.show_reactions = false;
            viewer.menu_open = false;
            viewer.liked = false;
            app.status_viewer = Some(viewer);
        } else if reel_pos > 0 {
            let prev_reel = &ordered_reels[reel_pos - 1];
            open_viewer_with_order(
                app,
                &ctx,
                prev_reel.author.clone(),
                prev_reel.items.len().saturating_sub(1),
                viewer.author_order,
            );
        } else {
            viewer.started_at = now;
            viewer.elapsed_before_pause = 0.0;
            viewer.was_paused = false;
            viewer.video_started_id = None;
            viewer.video_had_session = false;
            app.status_viewer = Some(viewer);
        }
    } else {
        app.status_viewer = Some(viewer);
    }
}

