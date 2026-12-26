//! WhatsApp Web-style Status page:
//! - Left column: "My status", "Recent" (unviewed, green segmented rings),
//!   "Viewed" (grey segmented rings), and E2EE footer.
//! - Right pane: Empty "Share status updates" view, full-canvas Text / Media
//!   status composer, or cinematic dark Status Viewer with segmented progress
//!   bar, auto-advance, pause/play, navigation, quick reactions, and DM reply.

mod viewer;
use viewer::*;

use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_2, TAU};

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, Rect, Sense, Stroke, TextEdit,
    Vec2, pos2, vec2,
};

use crate::account::{StatusComposerState, StatusViewerState};
use crate::app::App;
use crate::i18n::gettext;
use crate::model::{
    Action, ChatId, Content, MediaState, STATUS_LIFETIME_SECS, StatusItem, StatusPrivacyMode,
};
use crate::theme::{self, Icon};
use crate::ui::widgets;

/// Classic WhatsApp Status background palette (`0xAARRGGBB`).
pub const STATUS_COLORS: [u32; 7] = [
    0xFF1E6E4F, // WhatsApp teal green
    0xFF2B5C8F, // Deep blue
    0xFF7B4397, // Royal purple
    0xFFC94A4A, // Warm coral
    0xFFB86B14, // Amber gold
    0xFF3B4A54, // Slate
    0xFFA8335B, // Berry rose
];

pub(super) const STATUS_FONTS: [(i32, &str); 4] = [(0, "Sans"), (1, "Serif"), (6, "Bold"), (10, "Mono")];
pub(super) const AUTO_ADVANCE_SECS: f64 = 6.0;

fn argb_color(argb: u32) -> Color32 {
    let r = ((argb >> 16) & 0xFF) as u8;
    let g = ((argb >> 8) & 0xFF) as u8;
    let b = (argb & 0xFF) as u8;
    Color32::from_rgb(r, g, b)
}

#[derive(Clone)]
pub(super) struct AuthorReel {
    author: ChatId,
    author_name: Option<String>,
    items: Vec<StatusItem>,
    latest_ts: i64,
}

pub(super) fn active_statuses(app: &App) -> Vec<StatusItem> {
    let cutoff = crate::util::now().saturating_sub(STATUS_LIFETIME_SECS);
    app.statuses
        .iter()
        .filter(|s| s.timestamp >= cutoff)
        .cloned()
        .collect()
}

pub(super) fn grouped_reels(app: &App) -> (Vec<StatusItem>, Vec<AuthorReel>, Vec<AuthorReel>) {
    let all = active_statuses(app);
    let mut mine = Vec::new();
    let mut by_author: BTreeMap<String, Vec<StatusItem>> = BTreeMap::new();
    for item in all {
        if item.from_me {
            mine.push(item);
        } else {
            by_author.entry(item.author.clone()).or_default().push(item);
        }
    }
    mine.sort_by_key(|s| (s.timestamp, s.id.clone()));

    let mut recent = Vec::new();
    let mut viewed = Vec::new();
    for (author, mut items) in by_author {
        items.sort_by_key(|s| (s.timestamp, s.id.clone()));
        let latest_ts = items.last().map(|s| s.timestamp).unwrap_or(0);
        let has_unviewed = items.iter().any(|s| !s.viewed);
        let author_name = items
            .iter()
            .rev()
            .find_map(|s| s.author_name.clone());
        let reel = AuthorReel {
            author,
            author_name,
            items,
            latest_ts,
        };
        if has_unviewed {
            recent.push(reel);
        } else {
            viewed.push(reel);
        }
    }
    recent.sort_by(|a, b| b.latest_ts.cmp(&a.latest_ts));
    viewed.sort_by(|a, b| b.latest_ts.cmp(&a.latest_ts));
    (mine, recent, viewed)
}

pub(super) fn format_status_time(ts: i64) -> String {
    let now = crate::util::now();
    let diff = now.saturating_sub(ts);
    if diff < 60 {
        return "Just now".to_owned();
    }
    if diff < 3600 {
        return format!("{}m ago", diff / 60);
    }
    let clock = crate::util::clock(ts);
    let local_day = |t: i64| {
        jiff::Timestamp::from_second(t)
            .ok()
            .map(|dt| dt.to_zoned(jiff::tz::TimeZone::system()).date())
    };
    if local_day(now) == local_day(ts) {
        format!("Today at {clock}")
    } else {
        format!("Yesterday at {clock}")
    }
}

pub(super) fn privacy_label(app: &App) -> String {
    match app.status_privacy.mode {
        StatusPrivacyMode::Contacts => "Status (My contacts)".to_owned(),
        StatusPrivacyMode::AllowList => {
            format!("Status ({} selected)", app.status_privacy.list_count)
        }
        StatusPrivacyMode::DenyList => {
            format!("Status (Except {})", app.status_privacy.list_count)
        }
        StatusPrivacyMode::Unknown => "Status (Syncing privacy…)".to_owned(),
    }
}

/// Popup menu attached to the `+` button in the Status list header, matching
/// WhatsApp Web ("Photos & videos" / "Text").
pub fn add_status_menu(app: &mut App, ui: &mut egui::Ui, anchor: &egui::Response) {
    let palette = app.palette;
    let media_label = gettext(app.locale, "Photos & videos");
    let text_label = gettext(app.locale, "Text");
    let menu_w = widgets::menu_width(ui, &[media_label.as_ref(), text_label.as_ref()], true);
    egui::Popup::menu(anchor)
        .gap(8.0)
        .width(menu_w)
        .frame(widgets::glass_menu_frame(&palette, 8, 16))
        .show(|ui| {
            widgets::with_glass_popup(ui, &palette, 8.0, 16.0, |ui| {
                if widgets::menu_item(ui, &palette, Some(Icon::Image), media_label.as_ref()) {
                    pick_media_status(app);
                }
                if widgets::menu_item(ui, &palette, Some(Icon::Pencil), text_label.as_ref()) {
                    open_text_composer(app);
                }
            });
        });
}

pub(super) fn open_text_composer(app: &mut App) {
    app.status_viewer = None;
    app.status_composer = Some(StatusComposerState::Text {
        text: String::new(),
        color_idx: 0,
        font_idx: 0,
    });
}

pub(super) fn pick_media_status(app: &mut App) {
    let picked = rfd::FileDialog::new()
        .add_filter(
            "Photos & videos",
            &["jpg", "jpeg", "png", "webp", "gif", "mp4", "mov", "m4v", "webm"],
        )
        .pick_file();
    if let Some(path) = picked {
        app.status_viewer = None;
        app.status_composer = Some(StatusComposerState::Media {
            path,
            caption: String::new(),
        });
    }
}

pub(super) fn ordered_author_reels(app: &App) -> Vec<AuthorReel> {
    let (mine, recent, viewed) = grouped_reels(app);
    let my_id = app.me.clone().unwrap_or_default();
    let mut ordered = Vec::new();
    if !mine.is_empty() && !my_id.is_empty() {
        ordered.push(AuthorReel {
            author: my_id,
            author_name: app.me_name.clone(),
            latest_ts: mine.last().map(|s| s.timestamp).unwrap_or(0),
            items: mine,
        });
    }
    ordered.extend(recent);
    ordered.extend(viewed);
    ordered
}

pub(super) fn open_viewer(app: &mut App, ctx: &egui::Context, author: ChatId, index: usize) {
    let author_order = ordered_author_reels(app)
        .into_iter()
        .map(|reel| reel.author)
        .collect();
    open_viewer_with_order(app, ctx, author, index, author_order);
}

pub(super) fn open_viewer_with_order(
    app: &mut App,
    ctx: &egui::Context,
    author: ChatId,
    index: usize,
    author_order: Vec<ChatId>,
) {
    app.status_composer = None;
    app.actions.push(Action::StopStatusVideo);
    let now = ctx.input(|i| i.time);
    app.status_viewer = Some(StatusViewerState {
        author,
        index,
        author_order,
        started_at: now,
        elapsed_before_pause: 0.0,
        paused: false,
        was_paused: false,
        reply_text: String::new(),
        reply_sent_flash: None,
        video_started_id: None,
        video_had_session: false,
        show_reactions: false,
        menu_open: false,
        liked: false,
    });
}

/// Draws the WhatsApp Web segmented status ring around `center` (1 arc per
/// status update; green for unviewed, grey for viewed).
pub(super) fn paint_status_ring(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    statuses: &[StatusItem],
    accent: Color32,
    viewed_color: Color32,
) {
    if statuses.is_empty() {
        return;
    }
    let count = statuses.len().min(18);
    let gap = if count == 1 { 0.0 } else { 0.14_f32 };
    let sweep = (TAU / count as f32 - gap).max(0.08);
    let steps_per_arc = if count == 1 { 48 } else { 14 };
    for (i, item) in statuses.iter().take(count).enumerate() {
        let color = if item.viewed { viewed_color } else { accent };
        let start = -FRAC_PI_2 + i as f32 * (TAU / count as f32) + gap * 0.5;
        let points: Vec<Pos2> = (0..=steps_per_arc)
            .map(|step| {
                let t = step as f32 / steps_per_arc as f32;
                let angle = start + sweep * t;
                pos2(center.x + radius * angle.cos(), center.y + radius * angle.sin())
            })
            .collect();
        painter.add(egui::Shape::line(points, Stroke::new(2.4, color)));
    }
}

/// Left sidebar column for `Page::Status` ("My status", "Recent", "Viewed").
pub fn list(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let (mine, recent, viewed) = grouped_reels(app);
    let ctx = ui.ctx().clone();

    let search_id = ui.id().with("status-search");
    let mut query = ui
        .data_mut(|d| d.get_temp::<String>(search_id))
        .unwrap_or_default();

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        let avail = (ui.available_width() - 10.0).max(80.0);
        egui::Frame::new()
            .fill(palette.surface_hover)
            .corner_radius(CornerRadius::same(18))
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_width((avail - 24.0).max(40.0));
                ui.horizontal(|ui| {
                    theme::icon(ui, Icon::Search, 14.0, palette.dim);
                    ui.add_space(6.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut query)
                            .frame(egui::Frame::NONE)
                            .hint_text(gettext(app.locale, "Search").as_ref())
                            .desired_width(f32::INFINITY),
                    );
                });
            });
    });
    ui.data_mut(|d| d.insert_temp(search_id, query.clone()));
    let needle = query.trim().to_lowercase();
    let matches_query = |app: &App, reel: &AuthorReel| {
        if needle.is_empty() {
            return true;
        }
        let name = app
            .display_name_or(&reel.author, reel.author_name.as_deref())
            .to_lowercase();
        name.contains(&needle)
    };
    let recent: Vec<_> = recent
        .into_iter()
        .filter(|r| matches_query(app, r))
        .collect();
    let viewed: Vec<_> = viewed
        .into_iter()
        .filter(|r| matches_query(app, r))
        .collect();

    egui::ScrollArea::vertical()
        .id_salt("status-list")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(6.0);

            // "My status" row
            let my_id = app.me.clone().unwrap_or_default();
            my_status_row(app, ui, &ctx, &my_id, &mine);

            // Subtle divider matching WhatsApp Web
            ui.add_space(6.0);
            let div = Rect::from_min_size(
                pos2(ui.cursor().min.x + 16.0, ui.cursor().min.y),
                vec2((ui.available_width() - 32.0).max(0.0), 1.0),
            );
            ui.painter().rect_filled(div, 0.0, palette.outline);
            ui.add_space(10.0);

            if !recent.is_empty() {
                section_heading(ui, &palette, gettext(app.locale, "Recent").as_ref());
                for reel in &recent {
                    reel_row(app, ui, &ctx, reel);
                }
            }

            if !viewed.is_empty() {
                if !recent.is_empty() {
                    ui.add_space(10.0);
                }
                section_heading(ui, &palette, gettext(app.locale, "Viewed").as_ref());
                for reel in &viewed {
                    reel_row(app, ui, &ctx, reel);
                }
            }

            if recent.is_empty() && viewed.is_empty() {
                ui.add_space(28.0);
                ui.vertical_centered(|ui| {
                    theme::text(
                        ui,
                        gettext(app.locale, "No recent updates").as_ref(),
                        theme::medium(13.5),
                        palette.secondary,
                    );
                    ui.add_space(4.0);
                    theme::text(
                        ui,
                        gettext(
                            app.locale,
                            "Status updates from your contacts will appear here.",
                        )
                        .as_ref(),
                        theme::regular(12.0),
                        palette.dim,
                    );
                });
            }

            // E2EE footer matching WhatsApp Web
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                theme::icon(ui, Icon::Lock, 12.0, palette.dim);
                ui.add_space(4.0);
                theme::text(
                    ui,
                    gettext(app.locale, "Your status updates are end-to-end encrypted").as_ref(),
                    theme::regular(11.0),
                    palette.dim,
                );
            });
            ui.add_space(18.0);
        });
}

pub(super) fn section_heading(ui: &mut egui::Ui, palette: &theme::Palette, title: &str) {
    ui.horizontal(|ui| {
        ui.add_space(18.0);
        theme::text(
            ui,
            &title.to_uppercase(),
            theme::medium(11.5),
            palette.secondary,
        );
    });
    ui.add_space(6.0);
}

pub(super) fn my_status_row(
    app: &mut App,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    my_id: &str,
    mine: &[StatusItem],
) {
    let palette = app.palette;
    let selected = app
        .status_viewer
        .as_ref()
        .is_some_and(|v| v.author == my_id && !my_id.is_empty());
    let width = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(vec2(width, 68.0), Sense::hover());
    let card = outer.shrink2(vec2(8.0, 2.0));
    let response = ui
        .interact(card, ui.id().with("my-status-row"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);

    if ui.is_rect_visible(card) {
        let hovered = response.hovered() || response.has_focus();
        let hover_t = crate::motion::hover(ui.ctx(), response.id.with("hover"), hovered);
        if selected || hover_t > 0.001 {
            let bg = if selected {
                palette.surface_active
            } else {
                palette.surface_hover.gamma_multiply(hover_t)
            };
            ui.painter().rect_filled(card, CornerRadius::same(12), bg);
        }

        let avatar_size = 44.0;
        let center = pos2(card.left() + 14.0 + avatar_size / 2.0, card.center().y);
        let avatar_rect = Rect::from_center_size(center, Vec2::splat(avatar_size));
        let avatar = (!my_id.is_empty())
            .then(|| app.avatar(my_id).map(|p| p.to_path_buf()))
            .flatten();
        let my_name = app
            .me_name
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or("You");
        widgets::paint_avatar(
            ui,
            &palette,
            avatar_rect,
            my_name,
            my_id,
            avatar.as_deref(),
        );

        if !mine.is_empty() {
            paint_status_ring(
                ui.painter(),
                center,
                avatar_size / 2.0 + 3.5,
                mine,
                palette.accent,
                palette.accent,
            );
        } else {
            // WhatsApp Web green `+` badge at bottom-right of avatar
            let badge_center = pos2(avatar_rect.right() - 4.0, avatar_rect.bottom() - 4.0);
            ui.painter()
                .circle_filled(badge_center, 9.5, palette.panel);
            ui.painter()
                .circle_filled(badge_center, 8.0, palette.accent);
            let s = Stroke::new(1.8, palette.on_accent);
            ui.painter().line_segment(
                [
                    pos2(badge_center.x - 3.5, badge_center.y),
                    pos2(badge_center.x + 3.5, badge_center.y),
                ],
                s,
            );
            ui.painter().line_segment(
                [
                    pos2(badge_center.x, badge_center.y - 3.5),
                    pos2(badge_center.x, badge_center.y + 3.5),
                ],
                s,
            );
        }

        let text_left = avatar_rect.right() + 14.0;
        let text_width = (card.right() - 12.0 - text_left).max(0.0);
        let title_galley = super::accounts::single_line(
            ui,
            gettext(app.locale, "My status").as_ref(),
            theme::semibold(14.5),
            palette.text,
            text_width,
        );
        let subtitle = if let Some(last) = mine.last() {
            if mine.len() == 1 {
                format_status_time(last.timestamp)
            } else {
                format!("{} updates · {}", mine.len(), format_status_time(last.timestamp))
            }
        } else {
            gettext(app.locale, "Click to add status update").into_owned()
        };
        let sub_galley = super::accounts::single_line(
            ui,
            &subtitle,
            theme::regular(12.5),
            palette.secondary,
            text_width,
        );
        let total_h = title_galley.size().y + 2.0 + sub_galley.size().y;
        let top = card.center().y - total_h / 2.0;
        ui.painter()
            .galley(pos2(text_left, top), title_galley, palette.text);
        ui.painter()
            .galley(pos2(text_left, top + 19.0), sub_galley, palette.secondary);
    }

    if response.clicked() {
        if !mine.is_empty() && !my_id.is_empty() {
            open_viewer(app, ctx, my_id.to_owned(), 0);
        } else {
            open_text_composer(app);
        }
    }
}

pub(super) fn reel_row(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, reel: &AuthorReel) {
    let palette = app.palette;
    let selected = app
        .status_viewer
        .as_ref()
        .is_some_and(|v| v.author == reel.author);
    let width = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(vec2(width, 64.0), Sense::hover());
    let card = outer.shrink2(vec2(8.0, 2.0));
    let response = ui
        .interact(card, ui.id().with(("status-reel", &reel.author)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);

    if ui.is_rect_visible(card) {
        let hovered = response.hovered() || response.has_focus();
        let hover_t = crate::motion::hover(ui.ctx(), response.id.with("hover"), hovered);
        if selected || hover_t > 0.001 {
            let bg = if selected {
                palette.surface_active
            } else {
                palette.surface_hover.gamma_multiply(hover_t)
            };
            ui.painter().rect_filled(card, CornerRadius::same(12), bg);
        }

        let avatar_size = 42.0;
        let center = pos2(card.left() + 14.0 + avatar_size / 2.0, card.center().y);
        let avatar_rect = Rect::from_center_size(center, Vec2::splat(avatar_size));
        let display_name = app.display_name_or(&reel.author, reel.author_name.as_deref());
        let avatar = app.avatar(&reel.author).map(|p| p.to_path_buf());
        widgets::paint_avatar(
            ui,
            &palette,
            avatar_rect,
            &display_name,
            &reel.author,
            avatar.as_deref(),
        );
        paint_status_ring(
            ui.painter(),
            center,
            avatar_size / 2.0 + 3.5,
            &reel.items,
            palette.accent,
            palette.dim,
        );

        let text_left = avatar_rect.right() + 14.0;
        let text_width = (card.right() - 12.0 - text_left).max(0.0);
        let name_galley = super::accounts::single_line(
            ui,
            &display_name,
            theme::semibold(14.0),
            palette.text,
            text_width,
        );
        let subtitle = format_status_time(reel.latest_ts);
        let sub_galley = super::accounts::single_line(
            ui,
            &subtitle,
            theme::regular(12.5),
            palette.secondary,
            text_width,
        );
        let total_h = name_galley.size().y + 2.0 + sub_galley.size().y;
        let top = card.center().y - total_h / 2.0;
        ui.painter()
            .galley(pos2(text_left, top), name_galley, palette.text);
        ui.painter()
            .galley(pos2(text_left, top + 19.0), sub_galley, palette.secondary);
    }

    if response.clicked() {
        let start_idx = reel
            .items
            .iter()
            .position(|s| !s.viewed)
            .unwrap_or(0);
        open_viewer(app, ctx, reel.author.clone(), start_idx);
    }
}

/// Right pane for `Page::Status`: WhatsApp Web-style centered "Share status updates" view.
/// When a status or composer is opened, [`show_overlay`] covers the full window.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    show_empty(app, ui);
}

pub(super) fn status_modal_id() -> egui::Id {
    egui::Id::new("status-fullscreen-overlay")
}

/// Full-screen overlay covering the entire window (sidebar, rail, list, and
/// music bar) whenever the user is viewing a status or composing one, matching
/// WhatsApp Web's full-screen Status Viewer and Status Composer.
pub fn show_overlay(app: &mut App, ctx: &egui::Context) {
    if app.status_composer.is_none() && app.status_viewer.is_none() {
        return;
    }
    let screen = ctx.content_rect();
    let area = egui::Area::new(status_modal_id())
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min);
    egui::Modal::new(status_modal_id())
        .area(area)
        .frame(Frame::NONE.fill(Color32::TRANSPARENT))
        .backdrop_color(Color32::TRANSPARENT)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            ui.set_max_size(screen.size());
            let window = Rect::from_min_size(screen.min, screen.size());
            if app.status_composer.is_some() {
                show_composer_fullscreen(app, ui, window);
            } else if app.status_viewer.is_some() {
                show_viewer_fullscreen(app, ui, window);
            }
        });
}

/// Paints WhatsApp Web's centered empty-state status emblem: a 3-arc outer ring
/// with a solid muted inner disc.
pub(super) fn paint_status_emblem(painter: &egui::Painter, center: Pos2, color: Color32) {
    let outer_r = 28.0_f32;
    let gap = 0.28_f32;
    let sweep = TAU / 3.0 - gap;
    let steps = 20;
    for i in 0..3 {
        let start = -FRAC_PI_2 + i as f32 * (TAU / 3.0) + gap * 0.5;
        let points: Vec<Pos2> = (0..=steps)
            .map(|step| {
                let t = step as f32 / steps as f32;
                let angle = start + sweep * t;
                pos2(
                    center.x + outer_r * angle.cos(),
                    center.y + outer_r * angle.sin(),
                )
            })
            .collect();
        painter.add(egui::Shape::line(points, Stroke::new(4.2, color)));
    }
    painter.circle_filled(center, 16.5, color);
}

pub(super) fn empty_circle_action(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    icon: Icon,
    label: &str,
) -> bool {
    let mut clicked = false;
    ui.allocate_ui_with_layout(
        vec2(108.0, 90.0),
        Layout::top_down(Align::Center),
        |ui| {
            let btn = theme::circle_button(
                ui,
                icon,
                56.0,
                palette.surface,
                palette.surface_hover,
                palette.text,
                label,
            );
            if btn.clicked() {
                clicked = true;
            }
            ui.add_space(10.0);
            theme::text(ui, label, theme::regular(12.5), palette.secondary);
        },
    );
    clicked
}

pub(super) fn show_empty(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let full = ui.available_rect_before_wrap();
    let _ = ui.allocate_rect(full, Sense::hover());

    // Dead-center block (horizontally & vertically) matching WhatsApp Web
    let content_h = 264.0_f32;
    let footer_h = 44.0_f32;
    let usable_h = (full.height() - footer_h).max(content_h);
    let top_y = full.top() + ((usable_h - content_h) * 0.5).max(16.0);
    let center_rect = Rect::from_min_max(
        pos2(full.left() + 24.0, top_y),
        pos2(
            full.right() - 24.0,
            (top_y + content_h + 24.0).min(full.bottom() - footer_h),
        ),
    );

    let mut center_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(center_rect)
            .layout(Layout::top_down(Align::Center)),
    );
    center_ui.vertical_centered(|ui| {
        let (emblem_rect, _) = ui.allocate_exact_size(vec2(68.0, 68.0), Sense::hover());
        paint_status_emblem(
            ui.painter(),
            emblem_rect.center(),
            palette.dim.gamma_multiply(0.85),
        );
        ui.add_space(18.0);
        theme::text(
            ui,
            gettext(app.locale, "Share status updates").as_ref(),
            theme::semibold(28.0),
            palette.text,
        );
        ui.add_space(10.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    gettext(
                        app.locale,
                        "Share photos, videos and text that disappear after 24 hours.",
                    )
                    .as_ref(),
                )
                .font(theme::regular(13.5))
                .color(palette.secondary),
            )
            .wrap()
            .selectable(false),
        );
        ui.add_space(28.0);

        let tiles_w = 108.0 * 2.0 + 20.0;
        let (tiles_rect, _) = ui.allocate_exact_size(vec2(tiles_w, 90.0), Sense::hover());
        let mut tiles_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(tiles_rect)
                .layout(Layout::left_to_right(Align::Min)),
        );
        if empty_circle_action(
            &mut tiles_ui,
            &palette,
            Icon::Pencil,
            gettext(app.locale, "Text status").as_ref(),
        ) {
            open_text_composer(app);
        }
        tiles_ui.add_space(20.0);
        if empty_circle_action(
            &mut tiles_ui,
            &palette,
            Icon::Camera,
            gettext(app.locale, "Photos & videos").as_ref(),
        ) {
            pick_media_status(app);
        }
    });

    // Bottom-center E2EE notice matching WhatsApp Web
    let footer_rect = Rect::from_min_max(
        pos2(full.left() + 16.0, (full.bottom() - 36.0).max(full.top())),
        pos2(full.right() - 16.0, full.bottom() - 12.0),
    );
    let msg = gettext(app.locale, "Your status updates are end-to-end encrypted");
    let galley = ui
        .painter()
        .layout_no_wrap(msg.into_owned(), theme::regular(11.5), palette.dim);
    let total_w = 12.0 + 5.0 + galley.size().x;
    let start_x = footer_rect.center().x - total_w * 0.5;
    let cy = footer_rect.center().y;
    let lock_rect = Rect::from_center_size(pos2(start_x + 6.0, cy), Vec2::splat(12.0));
    theme::paint_icon(ui, Icon::Lock, lock_rect, 12.0, palette.dim);
    ui.painter().galley(
        pos2(start_x + 17.0, cy - galley.size().y * 0.5),
        galley,
        palette.dim,
    );
}

pub(super) fn show_composer_fullscreen(app: &mut App, ui: &mut egui::Ui, window: Rect) {
    let palette = app.palette;
    let privacy = privacy_label(app);
    let posting = app.status_posting;
    let Some(mut composer) = app.status_composer.clone() else {
        return;
    };

    let mut close = false;
    let top_h = 64.0_f32;
    let bottom_h = 72.0_f32;
    let header_rect = Rect::from_min_size(window.min, vec2(window.width(), top_h));
    let room = super::caption_room(ui.ctx(), header_rect, 0.0);

    match &mut composer {
        StatusComposerState::Text {
            text,
            color_idx,
            font_idx,
        } => {
            let bg_argb = STATUS_COLORS[*color_idx % STATUS_COLORS.len()];
            let bg = argb_color(bg_argb);
            let (font_id, font_name) = STATUS_FONTS[*font_idx % STATUS_FONTS.len()];

            ui.painter().rect_filled(window, 0.0, bg);
            let _ = ui.allocate_rect(window, Sense::hover());
            super::caption_drag(ui, header_rect);

            // Top bar (clear of window caption buttons)
            let inset_header = Rect::from_min_max(
                pos2(header_rect.left() + 18.0 + room.left, header_rect.top() + 12.0),
                pos2(
                    header_rect.right() - 18.0 - room.right,
                    header_rect.bottom() - 8.0,
                ),
            );
            let mut head = ui.new_child(egui::UiBuilder::new().max_rect(inset_header));
            head.horizontal_centered(|ui| {
                if theme::circle_button(
                    ui,
                    Icon::X,
                    38.0,
                    Color32::from_black_alpha(65),
                    Color32::from_black_alpha(110),
                    Color32::WHITE,
                    "Close",
                )
                .clicked()
                {
                    close = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Font pill
                    let font_btn = egui::Button::new(
                        egui::RichText::new(format!("T  {font_name}"))
                            .font(theme::semibold(13.0))
                            .color(Color32::WHITE),
                    )
                    .fill(Color32::from_black_alpha(65))
                    .corner_radius(CornerRadius::same(18));
                    if ui.add(font_btn).on_hover_text("Change font").clicked() {
                        *font_idx = (*font_idx + 1) % STATUS_FONTS.len();
                    }
                    ui.add_space(12.0);
                    // Color swatches
                    for (idx, &argb) in STATUS_COLORS.iter().enumerate().rev() {
                        let c = argb_color(argb);
                        let selected = idx == *color_idx % STATUS_COLORS.len();
                        let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                        ui.painter().circle_filled(r.center(), 10.0, c);
                        ui.painter().circle_stroke(
                            r.center(),
                            10.0,
                            Stroke::new(
                                if selected { 2.5 } else { 1.0 },
                                if selected {
                                    Color32::WHITE
                                } else {
                                    Color32::from_white_alpha(120)
                                },
                            ),
                        );
                        if resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            *color_idx = idx;
                        }
                        ui.add_space(4.0);
                    }
                });
            });

            // Dead-center text editor
            let stage_rect = Rect::from_min_max(
                pos2(window.left() + 48.0, window.top() + top_h),
                pos2(window.right() - 48.0, window.bottom() - bottom_h),
            );
            let editor_w = stage_rect.width().clamp(260.0, 620.0);
            let editor_h = stage_rect.height().clamp(140.0, 260.0);
            let editor_rect = Rect::from_center_size(stage_rect.center(), vec2(editor_w, editor_h));
            let mut center_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(editor_rect)
                    .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
            );
            let font = match font_id {
                10 => egui::FontId::monospace(32.0),
                6 => theme::semibold(34.0),
                _ => theme::regular(32.0),
            };
            center_ui.add_sized(
                vec2(editor_w, editor_h),
                TextEdit::multiline(text)
                    .frame(Frame::NONE)
                    .font(font)
                    .text_color(Color32::WHITE)
                    .horizontal_align(Align::Center)
                    .hint_text(
                        egui::RichText::new("Type a status")
                            .color(Color32::from_white_alpha(150)),
                    ),
            );

            // Bottom bar: privacy pill + Send button
            let bottom_rect = Rect::from_min_max(
                pos2(window.left(), window.bottom() - bottom_h),
                window.max,
            );
            ui.painter()
                .rect_filled(bottom_rect, 0.0, Color32::from_black_alpha(75));
            let mut foot = ui.new_child(
                egui::UiBuilder::new().max_rect(bottom_rect.shrink2(vec2(24.0, 14.0))),
            );
            foot.horizontal_centered(|ui| {
                Frame::NONE
                    .fill(Color32::from_black_alpha(70))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::symmetric(14, 7))
                    .show(ui, |ui| {
                        theme::text(
                            ui,
                            &privacy,
                            theme::medium(12.5),
                            Color32::from_white_alpha(230),
                        );
                    });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if posting {
                        ui.spinner();
                    } else {
                        let can_send = !text.trim().is_empty();
                        let btn = theme::circle_button(
                            ui,
                            Icon::Send,
                            44.0,
                            if can_send {
                                palette.accent
                            } else {
                                Color32::from_white_alpha(45)
                            },
                            palette.accent_hover,
                            Color32::WHITE,
                            "Send status",
                        );
                        if can_send && btn.clicked() {
                            app.actions.push(Action::PostTextStatus {
                                text: text.clone(),
                                background_argb: bg_argb,
                                font: font_id,
                            });
                        }
                    }
                });
            });
        }
        StatusComposerState::Media { path, caption } => {
            let dark = Color32::from_rgb(11, 20, 26);
            ui.painter().rect_filled(window, 0.0, dark);
            let _ = ui.allocate_rect(window, Sense::hover());
            super::caption_drag(ui, header_rect);

            let inset_header = Rect::from_min_max(
                pos2(header_rect.left() + 18.0 + room.left, header_rect.top() + 12.0),
                pos2(
                    header_rect.right() - 18.0 - room.right,
                    header_rect.bottom() - 8.0,
                ),
            );
            let mut head = ui.new_child(egui::UiBuilder::new().max_rect(inset_header));
            head.horizontal_centered(|ui| {
                if theme::circle_button(
                    ui,
                    Icon::X,
                    38.0,
                    Color32::from_white_alpha(25),
                    Color32::from_white_alpha(50),
                    Color32::WHITE,
                    "Close",
                )
                .clicked()
                {
                    close = true;
                }
                ui.add_space(12.0);
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Media");
                theme::text(ui, name, theme::medium(14.5), Color32::WHITE);
            });

            // Dead-center media preview
            let stage_rect = Rect::from_min_max(
                pos2(window.left() + 36.0, window.top() + top_h),
                pos2(window.right() - 36.0, window.bottom() - bottom_h - 12.0),
            );
            let mut stage = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(stage_rect)
                    .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
            );
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            let is_video = matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "webm" | "mkv");
            if is_video {
                stage.vertical_centered(|ui| {
                    theme::icon(ui, Icon::Video, 60.0, palette.accent);
                    ui.add_space(12.0);
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Video");
                    theme::text(ui, name, theme::medium(15.5), Color32::WHITE);
                });
            } else {
                let uri = crate::util::image_uri(path);
                let max_size = vec2(
                    (stage_rect.width() - 32.0).max(160.0),
                    (stage_rect.height() - 16.0).max(160.0),
                );
                stage.add(
                    egui::Image::from_uri(uri)
                        .max_size(max_size)
                        .corner_radius(CornerRadius::same(12)),
                );
            }

            // Bottom bar: centered caption pill + privacy + Send button
            let bottom_rect = Rect::from_min_max(
                pos2(window.left(), window.bottom() - bottom_h - 8.0),
                window.max,
            );
            ui.painter()
                .rect_filled(bottom_rect, 0.0, Color32::from_rgb(17, 27, 33));
            let mut foot = ui.new_child(
                egui::UiBuilder::new().max_rect(bottom_rect.shrink2(vec2(24.0, 14.0))),
            );
            foot.horizontal_centered(|ui| {
                Frame::NONE
                    .fill(Color32::from_white_alpha(18))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        theme::text(
                            ui,
                            &privacy,
                            theme::regular(11.5),
                            Color32::from_white_alpha(200),
                        );
                    });
                ui.add_space(12.0);
                let input_w = (ui.available_width() - 78.0).clamp(180.0, 560.0);
                Frame::NONE
                    .fill(Color32::from_rgb(32, 44, 51))
                    .corner_radius(CornerRadius::same(22))
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.add_sized(
                            vec2(input_w, 22.0),
                            TextEdit::singleline(caption)
                                .frame(Frame::NONE)
                                .text_color(Color32::WHITE)
                                .hint_text("Add a caption…"),
                        );
                    });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if posting {
                        ui.spinner();
                    } else if theme::circle_button(
                        ui,
                        Icon::Send,
                        44.0,
                        palette.accent,
                        palette.accent_hover,
                        Color32::WHITE,
                        "Send status",
                    )
                    .clicked()
                    {
                        app.actions.push(Action::PostMediaStatus {
                            path: path.clone(),
                            caption: caption.clone(),
                        });
                    }
                });
            });
        }
    }

    if close {
        app.status_composer = None;
    } else {
        app.status_composer = Some(composer);
    }
}

pub(super) fn fit_aspect(aspect: Vec2, bounds: Vec2) -> Vec2 {
    if aspect.x <= 0.0 || aspect.y <= 0.0 || bounds.x <= 0.0 || bounds.y <= 0.0 {
        return bounds.max(Vec2::splat(1.0));
    }
    let scale = (bounds.x / aspect.x).min(bounds.y / aspect.y);
    vec2((aspect.x * scale).max(1.0), (aspect.y * scale).max(1.0))
}

pub(super) fn paint_caption_overlay(ui: &mut egui::Ui, media_rect: Rect, caption: &str) {
    let cap = caption.trim();
    if cap.is_empty() {
        return;
    }
    let max_w = media_rect.width().clamp(220.0, 520.0) - 24.0;
    let galley = ui.painter().layout(
        cap.to_owned(),
        theme::regular(14.5),
        Color32::WHITE,
        max_w.max(120.0),
    );
    let pad = vec2(16.0, 8.0);
    let box_size = galley.size() + pad * 2.0;
    let pill = Rect::from_center_size(
        pos2(media_rect.center().x, media_rect.bottom() - box_size.y * 0.5 - 12.0),
        box_size,
    );
    ui.painter()
        .rect_filled(pill, CornerRadius::same(10), Color32::from_black_alpha(165));
    ui.painter().galley(
        pos2(pill.center().x - galley.size().x * 0.5, pill.top() + pad.y),
        galley,
        Color32::WHITE,
    );
}

/// Draws the status body inside `stage_rect`. Returns `true` if the user clicked
/// the media/card to toggle Pause/Play.
pub(super) fn render_status_content(
    ui: &mut egui::Ui,
    item: &StatusItem,
    stage_rect: Rect,
    video_status: Option<&crate::video::Status>,
    paused: bool,
) -> bool {
    let mut toggled = false;
    let max_w = stage_rect.width();
    let max_h = stage_rect.height();
    match &item.content {
        Content::Text { text, .. } => {
            let bg = argb_color(item.background_argb.unwrap_or(STATUS_COLORS[0]));
            let card_w = max_w.min(460.0);
            let card_h = max_h.min(720.0);
            let card_rect = Rect::from_center_size(stage_rect.center(), vec2(card_w, card_h));
            ui.painter()
                .rect_filled(card_rect, CornerRadius::same(16), bg);
            let resp = ui
                .interact(card_rect, ui.id().with("status-text-stage"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                toggled = true;
            }
            let inner = card_rect.shrink(28.0);
            let mut text_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
            );
            let font = match item.font {
                Some(10) => egui::FontId::monospace(25.0),
                Some(6) => theme::semibold(27.0),
                _ => theme::medium(25.0),
            };
            text_ui.add(
                egui::Label::new(egui::RichText::new(text).font(font).color(Color32::WHITE))
                    .wrap()
                    .selectable(false),
            );
        }
        Content::Image { caption, media, .. } => {
            let aspect = match (media.width, media.height) {
                (Some(w), Some(h)) if w > 0 && h > 0 => vec2(w as f32, h as f32),
                _ => vec2(9.0, 16.0),
            };
            let size = fit_aspect(aspect, vec2(max_w, max_h));
            let media_rect = Rect::from_center_size(stage_rect.center(), size);
            if let Some(path) = media.path.as_ref().filter(|p| p.exists()) {
                let uri = crate::util::image_uri(path);
                egui::Image::from_uri(uri)
                    .fit_to_exact_size(media_rect.size())
                    .corner_radius(CornerRadius::same(12))
                    .paint_at(ui, media_rect);
            } else {
                ui.painter()
                    .rect_filled(media_rect, CornerRadius::same(12), Color32::from_rgb(20, 30, 36));
                if let Some(thumb) = item.thumbnail.as_deref() {
                    egui::Image::from_bytes(
                        format!("bytes://status-thumb-{}", item.id),
                        thumb.to_vec(),
                    )
                    .fit_to_exact_size(media_rect.size())
                    .corner_radius(CornerRadius::same(12))
                    .paint_at(ui, media_rect);
                }
                let mut spin_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(media_rect)
                        .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
                );
                match &media.state {
                    MediaState::Failed(err) => {
                        theme::text(
                            &mut spin_ui,
                            err,
                            theme::regular(12.5),
                            Color32::from_rgb(255, 130, 130),
                        );
                    }
                    _ => {
                        spin_ui.spinner();
                    }
                }
            }
            let resp = ui
                .interact(media_rect, ui.id().with("status-img-stage"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                toggled = true;
            }
            if let Some(cap) = caption.as_deref() {
                paint_caption_overlay(ui, media_rect, cap);
            }
        }
        Content::Video { caption, media, .. } => {
            let aspect = video_status
                .and_then(|s| s.frame.as_ref())
                .map(|f| f.size())
                .filter(|sz| sz[0] > 0 && sz[1] > 0)
                .map(|sz| vec2(sz[0] as f32, sz[1] as f32))
                .or_else(|| match (media.width, media.height) {
                    (Some(w), Some(h)) if w > 0 && h > 0 => Some(vec2(w as f32, h as f32)),
                    _ => None,
                })
                .unwrap_or_else(|| vec2(9.0, 16.0));
            let size = fit_aspect(aspect, vec2(max_w, max_h));
            let media_rect = Rect::from_center_size(stage_rect.center(), size);

            let has_frame = if let Some(frame) = video_status.and_then(|s| s.frame.as_ref()) {
                // Paint crisp inline decoded video frame with rounded mask feel
                ui.painter().image(
                    frame.id(),
                    media_rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                true
            } else {
                ui.painter()
                    .rect_filled(media_rect, CornerRadius::same(12), Color32::from_rgb(20, 30, 36));
                if let Some(thumb) = item.thumbnail.as_deref() {
                    egui::Image::from_bytes(
                        format!("bytes://status-vthumb-{}", item.id),
                        thumb.to_vec(),
                    )
                    .fit_to_exact_size(media_rect.size())
                    .corner_radius(CornerRadius::same(12))
                    .paint_at(ui, media_rect);
                }
                false
            };

            let resp = ui
                .interact(media_rect, ui.id().with("status-vid-stage"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                toggled = true;
            }

            if !has_frame {
                let mut spin_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(media_rect)
                        .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
                );
                match &media.state {
                    MediaState::Failed(err) => {
                        theme::text(
                            &mut spin_ui,
                            err,
                            theme::regular(12.5),
                            Color32::from_rgb(255, 130, 130),
                        );
                    }
                    _ => {
                        spin_ui.spinner();
                    }
                }
            } else if paused {
                // Subtle center Play indicator when paused (matching WhatsApp Web)
                ui.painter().circle_filled(
                    media_rect.center(),
                    30.0,
                    Color32::from_black_alpha(135),
                );
                let icon_rect = Rect::from_center_size(media_rect.center(), Vec2::splat(26.0));
                theme::paint_icon(ui, Icon::Play, icon_rect, 26.0, Color32::WHITE);
            }

            if let Some(cap) = caption.as_deref() {
                paint_caption_overlay(ui, media_rect, cap);
            }
        }
        other => {
            theme::text(
                ui,
                &other.summary(),
                theme::medium(16.0),
                Color32::from_white_alpha(200),
            );
        }
    }
    toggled
}
