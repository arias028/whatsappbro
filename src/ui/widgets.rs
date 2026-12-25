//! Shared avatars, fields, menus, and badges.

use std::path::Path;

use egui::{
    Align, Color32, CornerRadius, Layout, Rect, Sense, Stroke, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::bidi;
use crate::emoji;
use crate::model::Delivery;
use crate::theme::{self, Icon, Palette};

/// Laid-out text and its color emoji placements.
pub struct Line {
    pub galley: std::sync::Arc<egui::Galley>,
    placements: Vec<String>,
    accessible_text: String,
}

impl Line {
    pub fn size(&self) -> Vec2 {
        self.galley.size()
    }

    pub fn paint(&self, ui: &Ui, pos: egui::Pos2, fallback: Color32) {
        let response = ui.interact(
            Rect::from_min_size(pos, self.size()),
            ui.id()
                .with(("painted-text", pos.x.to_bits(), pos.y.to_bits())),
            Sense::hover(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Label,
                ui.is_enabled(),
                &self.accessible_text,
            )
        });
        ui.painter().galley(pos, self.galley.clone(), fallback);
        emoji::paint(ui, &self.galley, pos, &self.placements);
    }
}

/// Lays out text within `width` and `max_rows`, with an ellipsis and color emoji.
pub fn line(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
    max_rows: usize,
) -> Line {
    let single = text.lines().next().unwrap_or_default();
    if max_rows == 1 && single.chars().any(bidi::is_strong_rtl) {
        return rtl_line(ui, text, single, font, color, width);
    }
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    job.wrap.max_rows = max_rows;
    // Break anywhere for single-line ellipsis; wrap multi-line text at words.
    job.wrap.break_anywhere = max_rows == 1;
    job.wrap.overflow_character = Some('…');
    let mut placements = Vec::new();
    let format = egui::TextFormat::simple(font, color);
    emoji::append(
        ui,
        &mut job,
        &mut placements,
        if max_rows == 1 { single } else { text },
        &format,
    );
    let galley = bidi::layout_job(ui, job);
    Line {
        galley,
        placements,
        accessible_text: text.to_owned(),
    }
}

/// One line of text holding right-to-left script, cut to `width` by its
/// logical end. egui cuts a line in the order it lays glyphs out, which for
/// Arabic and Hebrew is already the visual one, so its ellipsis replaced a
/// letter mid-line and the reordered line overflowed its width (#72). The
/// longest start of the text that fits beside an ellipsis is laid out
/// whole instead, so the ellipsis ends the text as a reader expects.
fn rtl_line(
    ui: &Ui,
    text: &str,
    single: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
) -> Line {
    let format = egui::TextFormat::simple(font, color);
    let layout = |shown: &str| {
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = f32::INFINITY;
        job.wrap.max_rows = 1;
        let mut placements = Vec::new();
        emoji::append(ui, &mut job, &mut placements, shown, &format);
        (bidi::layout_job(ui, job), placements)
    };
    let (mut galley, mut placements) = layout(single);
    if galley.size().x > width {
        let ends: Vec<usize> = single
            .char_indices()
            .map(|(at, _)| at)
            .skip(1)
            .chain(std::iter::once(single.len()))
            .collect();
        // Longest prefix, in characters, that fits with the ellipsis.
        let (mut low, mut high) = (0, ends.len());
        let mut best = layout("…");
        while low < high {
            let middle = (low + high).div_ceil(2);
            let shown = format!("{}…", single[..ends[middle - 1]].trim_end());
            let candidate = layout(&shown);
            if candidate.0.size().x <= width {
                best = candidate;
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        (galley, placements) = best;
    }
    Line {
        galley,
        placements,
        accessible_text: text.to_owned(),
    }
}

/// How long a [`scrolling_text`] rests at each end before it moves.
const SCROLL_REST: f64 = 3.0;
/// The average speed of a [`scrolling_text`] crossing, in points a second.
const SCROLL_SPEED: f64 = 40.0;
/// How wide the faded edge of a [`scrolling_text`] is where the text is cut.
const SCROLL_FADE: f32 = 24.0;

/// Where a line `overflow` points wider than its room is `elapsed` seconds
/// after it appeared: how far it has moved left, and how long until it next
/// needs repainting. It rests at its start, eases across to its end, rests
/// there, and eases back, over and over.
fn scroll_offset(elapsed: f64, overflow: f32) -> (f32, Option<std::time::Duration>) {
    if overflow <= 0.0 {
        return (0.0, None);
    }
    let travel = f64::from(overflow) / SCROLL_SPEED;
    let cycle = 2.0 * (SCROLL_REST + travel);
    let phase = elapsed.max(0.0) % cycle;
    let crossing = |at: f64| {
        let t = (at / travel).clamp(0.0, 1.0);
        // Smoothstep: starts and stops gently, as fast as SCROLL_SPEED on average.
        (t * t * (3.0 - 2.0 * t)) as f32 * overflow
    };
    let rest = |left: f64| Some(std::time::Duration::from_secs_f64(left));
    if phase < SCROLL_REST {
        (0.0, rest(SCROLL_REST - phase))
    } else if phase < SCROLL_REST + travel {
        (
            crossing(phase - SCROLL_REST),
            Some(std::time::Duration::ZERO),
        )
    } else if phase < 2.0 * SCROLL_REST + travel {
        (overflow, rest(2.0 * SCROLL_REST + travel - phase))
    } else {
        let back = phase - 2.0 * SCROLL_REST - travel;
        (overflow - crossing(back), Some(std::time::Duration::ZERO))
    }
}

/// One line of text with color emoji that never leaves the room it is
/// given. Text too wide for it scrolls from end to end, resting at each,
/// and fades into `background` wherever it is cut instead of ending in an
/// ellipsis. Right-to-left text starts at its right edge, where it begins.
pub fn scrolling_text(
    ui: &mut Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    background: Color32,
) -> egui::Response {
    let width = ui.available_width().max(1.0);
    let line = line(ui, text, font, color, f32::INFINITY, 1);
    let (rect, response) = ui.allocate_exact_size(
        vec2(line.size().x.min(width), line.size().y),
        Sense::hover(),
    );
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), text));
    let overflow = line.size().x - rect.width();
    // The clock starts when this text shows here, and again whenever it was
    // missing from the previous pass (the view closed, or the text changed).
    let id = response.id.with(text);
    let now = ui.input(|input| input.time);
    let pass = ui.ctx().cumulative_pass_nr();
    let since = ui.ctx().data_mut(|data| {
        let (since, seen) = data.get_temp_mut_or(id, (now, pass));
        if *seen + 1 < pass {
            *since = now;
        }
        *seen = pass;
        *since
    });
    let (travelled, repaint) = scroll_offset(now - since, overflow);
    // How much of the line is hidden past the left edge.
    let offset = if bidi::base_rtl(text.lines().next().unwrap_or_default()) {
        overflow.max(0.0) - travelled
    } else {
        travelled
    };
    if let Some(after) = repaint {
        // Decorative: stepped while a screen reader is attached.
        crate::motion::request_frame_after(ui.ctx(), after);
    }
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let mut clipped = ui.new_child(UiBuilder::new().max_rect(rect));
    clipped.set_clip_rect(rect.intersect(ui.clip_rect()));
    let origin = pos2(rect.left() - offset, rect.top());
    clipped.painter().galley(origin, line.galley.clone(), color);
    emoji::paint(&clipped, &line.galley, origin, &line.placements);
    // Each edge fades in as the text starts to run past it.
    let fade = SCROLL_FADE.min(rect.width() / 3.0);
    let strength = |hidden: f32| (hidden / fade).clamp(0.0, 1.0);
    if offset > 0.0 {
        fade_left(
            &clipped,
            rect,
            fade,
            background.gamma_multiply(strength(offset)),
        );
    }
    if overflow - offset > 0.0 {
        fade_right(
            &clipped,
            rect,
            fade,
            background.gamma_multiply(strength(overflow - offset)),
        );
    }
    response
}

/// Allocates one truncated line with color emoji.
pub fn rich_text(ui: &mut Ui, text: &str, font: egui::FontId, color: Color32) -> egui::Response {
    let width = ui.available_width().max(1.0);
    let line = line(ui, text, font, color, width, 1);
    let (rect, response) = ui.allocate_exact_size(line.size(), Sense::hover());
    if ui.is_rect_visible(rect) {
        line.paint(ui, rect.min, color);
    }
    response
}

/// Selectable version of [`rich_text`].
pub fn selectable_rich_text(
    ui: &mut Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
) -> egui::Response {
    let width = ui.available_width().max(1.0);
    let line = line(ui, text, font, color, width, 1);
    let (rect, response) = ui.allocate_exact_size(line.size(), Sense::CLICK | Sense::DRAG);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), text));
    // Register emoji placements so copied text restores the original sequences.
    if let Some(rows) = ui.ctx().data(|data| {
        data.get_temp::<std::sync::Arc<std::sync::Mutex<Vec<crate::transcript::Row>>>>(
            egui::Id::new("copy-rows"),
        )
    }) {
        rows.lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(crate::transcript::Row {
                header: String::new(),
                body: line.galley.text().to_owned(),
                placements: line.placements.clone(),
                ..Default::default()
            });
    }
    if ui.is_rect_visible(rect) {
        egui::text_selection::LabelSelectionState::label_text_selection(
            ui,
            &response,
            rect.min,
            line.galley.clone(),
            color,
            egui::Stroke::NONE,
        );
        crate::emoji::paint(ui, &line.galley, rect.min, &line.placements);
    }
    response
}

/// An image for a local file, registered so egui's caches for it can be
/// released once it leaves the screen.
pub fn file_image(ui: &Ui, path: &Path) -> egui::Image<'static> {
    let uri = crate::util::image_uri(path);
    crate::image_cache::touch(ui.ctx(), &uri);
    egui::Image::new(uri)
}

/// Round profile picture, or id-colored initials when no picture is available.
pub fn avatar(
    ui: &mut Ui,
    palette: &Palette,
    name: &str,
    id: &str,
    size: f32,
    picture: Option<&Path>,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_avatar(ui, palette, rect, name, id, picture);
    }
    response
}

/// An avatar that acts as a button. It must be created clickable: first
/// creating it for hover and then calling `interact` registers the same id
/// twice, and the unfocusable first registration makes egui drop keyboard
/// focus from it on every frame.
pub fn clickable_avatar(
    ui: &mut Ui,
    palette: &Palette,
    name: &str,
    id: &str,
    size: f32,
    picture: Option<&Path>,
    label: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    theme::reveal_focus(&response);
    theme::focus_outline(ui, response.id, rect, size / 2.0);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        paint_avatar(ui, palette, rect, name, id, picture);
    }
    response
}

pub fn paint_avatar(
    ui: &Ui,
    palette: &Palette,
    rect: Rect,
    name: &str,
    id: &str,
    picture: Option<&Path>,
) {
    let size = rect.width();
    let mut painted = false;
    if let Some(picture) = picture {
        let image = file_image(ui, picture)
            .fit_to_exact_size(Vec2::splat(size))
            .corner_radius(size / 2.0);
        if let Ok(egui::load::TexturePoll::Ready { .. }) =
            image.load_for_size(ui.ctx(), Vec2::splat(size))
        {
            image.paint_at(ui, rect);
            painted = true;
        }
    }
    if !painted {
        let fill = palette.avatar(crate::util::hue(id));
        ui.painter().circle_filled(rect.center(), size / 2.0, fill);
        if crate::model::ChatKind::from_id(id) == crate::model::ChatKind::Group {
            theme::paint_icon(ui, Icon::Users, rect, size * 0.5, Color32::WHITE);
        } else {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                crate::util::initials(name),
                theme::semibold(size * 0.38),
                Color32::WHITE,
            );
        }
    }
}

pub fn paint_disappearing_badge(ui: &Ui, palette: &Palette, avatar: Rect) {
    let size = (avatar.width() * 0.38).clamp(14.0, 18.0);
    let rect = Rect::from_center_size(
        pos2(avatar.right() - size * 0.15, avatar.bottom() - size * 0.15),
        Vec2::splat(size),
    );
    ui.painter()
        .circle_filled(rect.center(), size * 0.58, palette.surface);
    theme::paint_icon(ui, Icon::Timer, rect, size, palette.accent);
}

/// Outgoing-message status ticks.
pub fn ticks(ui: &Ui, palette: &Palette, rect: Rect, status: Delivery) {
    ticks_in(ui, palette, rect, status, palette.secondary);
}

/// Status ticks with `plain` for the states that are not read or failed,
/// for ticks drawn over a picture.
pub fn ticks_in(ui: &Ui, palette: &Palette, rect: Rect, status: Delivery, plain: Color32) {
    let Some(icon) = tick_icon(status) else {
        return;
    };
    let color = match status {
        Delivery::Read | Delivery::Played => palette.read,
        Delivery::Failed => palette.danger,
        _ => plain,
    };
    theme::paint_icon(ui, icon, rect, rect.height(), color);
}

/// The glyph for a delivery state: our own ticks, both as tall as each
/// other, as people know them from their phone.
pub fn tick_icon(status: Delivery) -> Option<Icon> {
    Some(match status {
        Delivery::None => return None,
        Delivery::Pending => Icon::Clock,
        Delivery::Sent => Icon::DeliveryTick,
        Delivery::Delivered | Delivery::Read | Delivery::Played => Icon::DeliveryTicks,
        Delivery::Failed => Icon::CircleAlert,
    })
}

/// Chat-row unread badge.
pub fn badge(ui: &Ui, palette: &Palette, at: egui::Pos2, count: u32, muted: bool) -> f32 {
    let label = if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label, theme::bold(12.0), palette.on_accent);
    let width = (galley.size().x + 13.0).max(22.0);
    let rect = Rect::from_center_size(at, vec2(width, 22.0));
    let fill = if muted { palette.dim } else { palette.accent };
    ui.painter().rect_filled(rect, 11.0, fill);
    ui.painter().galley(
        rect.center() - galley.size() / 2.0,
        galley,
        palette.on_accent,
    );
    width
}

/// "@" in the round of a count badge: an unread message mentions us.
pub fn mention_badge(ui: &Ui, palette: &Palette, at: egui::Pos2) -> f32 {
    let galley =
        ui.painter()
            .layout_no_wrap("@".to_owned(), theme::semibold(12.0), palette.on_accent);
    let rect = Rect::from_center_size(at, vec2(20.0, 20.0));
    ui.painter()
        .circle_filled(rect.center(), 10.0, palette.accent);
    ui.painter().galley(
        rect.center() - galley.size() / 2.0,
        galley,
        palette.on_accent,
    );
    20.0
}

/// Empty unread reminder: the same round as a count badge, with no digit.
pub fn unread_dot(ui: &Ui, palette: &Palette, at: egui::Pos2, muted: bool) -> f32 {
    let fill = if muted { palette.dim } else { palette.accent };
    ui.painter().circle_filled(at, 5.0, fill);
    10.0
}

/// The unread mark beside a chat: a numbered badge while messages are pending,
/// an empty dot for a chat marked unread by hand, nothing otherwise.
pub fn unread_indicator(
    ui: &Ui,
    palette: &Palette,
    at: egui::Pos2,
    count: u32,
    marked: bool,
    muted: bool,
) -> f32 {
    if count > 0 {
        badge(ui, palette, at, count, muted)
    } else if marked {
        unread_dot(ui, palette, at, muted)
    } else {
        0.0
    }
}

/// The height of a dialog's scrolling body: it grows with the content until
/// the whole dialog takes the window's height less a margin, up to a cap, and
/// then scrolls. Poll results set the measure; give the scroll area this as
/// both its maximum and its minimum scrolled height, so a modal does not
/// shrink it to the space below its first, smaller position.
pub fn dialog_scroll_height(ui: &Ui) -> f32 {
    // What the dialog has laid out above the scroll area: its title, and
    // anything else that stays in place.
    let above = (ui.cursor().top() - ui.min_rect().top()).max(0.0);
    (ui.ctx().content_rect().height() - 158.0 - above)
        .min(592.0 - above)
        .max(100.0)
}

/// Minimum width needed for menu labels.
pub fn menu_width(ui: &Ui, labels: &[&str], icons: bool) -> f32 {
    let widest = labels
        .iter()
        .map(|label| {
            ui.painter()
                .layout_no_wrap(label.to_string(), theme::regular(14.0), Color32::WHITE)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    // Text padding, then `menu_frame`'s margin and its 1-point stroke on each
    // side: without the stroke the widest label lost its last letters.
    widest + if icons { 30.0 } else { 0.0 } + 24.0 + MENU_FRAME_EXTRA
}

/// What `menu_frame` adds to a menu's width: its 6-point margin and its
/// 1-point stroke, on each side.
const MENU_FRAME_EXTRA: f32 = 2.0 * (6.0 + 1.0);

/// The room a submenu leaves between itself and the window's edges.
const SUBMENU_WINDOW_GAP: f32 = 8.0;

/// The width of a submenu's rows: as wide as the widest of `items`, but
/// never wider than the window, where a long label (a custom sound's file
/// name) ends in an ellipsis instead of running off screen.
fn submenu_width(ui: &Ui, items: &[&str]) -> f32 {
    // `menu_width` counts `menu_frame`'s margin and stroke, and the submenu
    // brings its own frame around the rows.
    let fit = menu_width(ui, items, true) - MENU_FRAME_EXTRA;
    let room = ui.ctx().content_rect().width() - MENU_FRAME_EXTRA - 2.0 * SUBMENU_WINDOW_GAP;
    fit.min(room.max(0.0))
}

/// A context-menu entry that opens a submenu, drawn like the plain entries
/// beside it, with a chevron. The submenu is as wide as the widest of
/// `items`, its rows' labels: otherwise its rows take egui's whole
/// `menu_width` and leave a wide blank strip after their text.
pub fn submenu<R>(
    ui: &mut Ui,
    palette: &Palette,
    icon: Icon,
    label: &str,
    items: &[&str],
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 36.0), Sense::click());
    theme::reveal_focus(&response);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    note_menu_row(ui, response.id, label);
    let open = egui::Popup::is_id_open(
        ui.ctx(),
        egui::containers::menu::SubMenu::id_from_widget_id(response.id),
    );
    if ui.is_rect_visible(rect) {
        let hover_t = crate::motion::hover(
            ui.ctx(),
            response.id.with("hover"),
            response.hovered() || open,
        );
        if hover_t > 0.001 {
            let fill = if palette.dark {
                palette.tint(0.11 * hover_t)
            } else {
                palette.tint(0.07 * hover_t)
            };
            ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
        }
        let icon_rect =
            Rect::from_center_size(pos2(rect.left() + 21.0, rect.center().y), Vec2::splat(18.0));
        icon.image(palette.text.gamma_multiply(0.84), 18.0)
            .paint_at(ui, icon_rect);
        let chevron = Rect::from_center_size(
            pos2(rect.right() - 16.0, rect.center().y),
            Vec2::splat(14.0),
        );
        Icon::ChevronRight
            .image(palette.secondary, 14.0)
            .paint_at(ui, chevron);
        let x = rect.left() + 42.0;
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_string(),
            theme::regular(14.0),
            palette.text,
        );
        job.wrap = egui::text::TextWrapping {
            max_width: (chevron.left() - 6.0 - x).max(0.0),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('\u{2026}'),
        };
        let galley = crate::bidi::layout_job(ui, job);
        ui.painter().galley(
            pos2(x, rect.center().y - galley.size().y / 2.0),
            galley,
            palette.text,
        );
    }
    let width = submenu_width(ui, items);
    egui::containers::menu::SubMenu::new().show(ui, &response, |ui| {
        ui.set_width(width);
        add_contents(ui)
    })
}

pub fn menu_item(ui: &mut Ui, palette: &Palette, icon: Option<Icon>, label: &str) -> bool {
    menu_item_enabled(ui, palette, icon, label, true)
}

/// Destructive menu row tinted in `palette.danger` (red icon and label),
/// matching macOS WhatsApp's Delete chat / Block / Leave group rows.
pub fn menu_item_danger(ui: &mut Ui, palette: &Palette, icon: Option<Icon>, label: &str) -> bool {
    menu_item_danger_enabled(ui, palette, icon, label, true)
}

/// Destructive menu row that greys out when disabled.
pub fn menu_item_danger_enabled(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
) -> bool {
    let response = menu_item_styled(ui, palette, icon, label, label, enabled, enabled, true);
    enabled && response.clicked()
}

pub fn menu_item_enabled(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
) -> bool {
    // Drawn either way: a disabled item still shows, greyed out.
    let response = menu_item_response(ui, palette, icon, label, enabled);
    enabled && response.clicked()
}

/// A menu item as [`menu_item_enabled`] draws it, returning its response,
/// for a menu that needs the item's id (to focus it from the keyboard).
pub fn menu_item_response(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
) -> egui::Response {
    menu_item_named(ui, palette, icon, label, label, enabled)
}

/// As [`menu_item_response`], with a screen reader name that differs from the
/// visible `label`, for a row whose unavailability needs explaining.
pub fn menu_item_named(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    accessible: &str,
    enabled: bool,
) -> egui::Response {
    menu_item_focusable(ui, palette, icon, label, accessible, enabled, enabled)
}

/// [`menu_item_named`] whose row can take focus even when disabled, for a
/// menu opened to read one: the screen reader then says it is unavailable,
/// and why, from its name.
pub fn menu_item_focusable(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    accessible: &str,
    enabled: bool,
    focusable: bool,
) -> egui::Response {
    menu_item_styled(ui, palette, icon, label, accessible, enabled, focusable, false)
}

fn menu_item_styled(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    accessible: &str,
    enabled: bool,
    focusable: bool,
    danger: bool,
) -> egui::Response {
    let width = ui.available_width();
    // A disabled row still takes the click, so it does not reach a widget
    // under the menu; `Sense::CLICK` is not focusable, so Tab skips it.
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, 36.0),
        if focusable {
            Sense::click()
        } else {
            Sense::CLICK
        },
    );
    theme::reveal_focus(&response);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            enabled && ui.is_enabled(),
            accessible,
        )
    });
    if focusable {
        note_menu_row(ui, response.id, label);
    }
    if ui.is_rect_visible(rect) {
        let hover_t = crate::motion::hover(
            ui.ctx(),
            response.id.with("hover"),
            enabled && (response.hovered() || response.has_focus()),
        );
        if hover_t > 0.001 {
            let hover_fill = if danger {
                palette.danger.gamma_multiply(0.14 * hover_t)
            } else if palette.dark {
                palette.tint(0.11 * hover_t)
            } else {
                palette.tint(0.07 * hover_t)
            };
            ui.painter()
                .rect_filled(rect, CornerRadius::same(10), hover_fill);
        }
        let color = if !enabled {
            palette.dim
        } else if danger {
            palette.danger
        } else {
            palette.text
        };
        let icon_tint = if !enabled {
            palette.dim
        } else if danger {
            palette.danger
        } else {
            palette.text.gamma_multiply(0.84)
        };
        let mut x = rect.left() + 12.0;
        if let Some(icon) = icon {
            let icon_rect =
                Rect::from_center_size(pos2(x + 9.0, rect.center().y), Vec2::splat(18.0));
            icon.image(icon_tint, 18.0).paint_at(ui, icon_rect);
            x += 30.0;
        }
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_string(),
            theme::regular(14.0),
            color,
        );
        job.wrap = egui::text::TextWrapping {
            max_width: (rect.right() - 12.0 - x).max(0.0),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('\u{2026}'),
        };
        let galley = crate::bidi::layout_job(ui, job);
        ui.painter().galley(
            pos2(x, rect.center().y - galley.size().y / 2.0),
            galley,
            color,
        );
    }
    if enabled && response.clicked() {
        ui.close();
    }
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

/// A menu row that takes focus, as letter navigation knows it.
#[derive(Clone)]
struct MenuRow {
    layer: egui::LayerId,
    id: egui::Id,
    /// The letter its label starts with, folded as [`fold_letter`] folds.
    letter: Option<char>,
}

/// The rows that take focus in the menus drawn so far in this pass, in the
/// order they were drawn, which is the order Tab and the arrows walk them,
/// and those of the pass before.
#[derive(Clone, Default)]
struct MenuRows {
    pass: u64,
    rows: Vec<MenuRow>,
    before: (u64, Vec<MenuRow>),
}

fn menu_rows_id() -> egui::Id {
    egui::Id::new("menu-rows")
}

/// Notes a menu row that takes focus, for [`menu_letters`].
fn note_menu_row(ui: &Ui, id: egui::Id, label: &str) {
    // A popup's first pass only measures it: nothing in it takes focus yet.
    if ui.is_sizing_pass() || !ui.is_enabled() {
        return;
    }
    let pass = ui.ctx().cumulative_pass_nr();
    let row = MenuRow {
        layer: ui.layer_id(),
        id,
        letter: first_letter(label),
    };
    ui.ctx().data_mut(|data| {
        let rows = data.get_temp_mut_or_default::<MenuRows>(menu_rows_id());
        if rows.pass != pass {
            rows.before = (rows.pass, std::mem::take(&mut rows.rows));
            rows.pass = pass;
        }
        rows.rows.push(row);
    });
}

/// The menu rows drawn in the pass before this one: the menus as they are
/// on screen while this pass reads its input.
fn last_menu_rows(ctx: &egui::Context) -> Vec<MenuRow> {
    let Some(before) = ctx.cumulative_pass_nr().checked_sub(1) else {
        return Vec::new();
    };
    ctx.data(|data| data.get_temp::<MenuRows>(menu_rows_id()))
        .map(|rows| {
            if rows.pass == before {
                rows.rows
            } else if rows.before.0 == before {
                rows.before.1
            } else {
                Vec::new()
            }
        })
        .unwrap_or_default()
}

/// The letter a label is found by: its first letter or digit, past any
/// emoji, quote, symbol or direction mark before it.
fn first_letter(label: &str) -> Option<char> {
    label
        .chars()
        .find(|letter| letter.is_alphanumeric())
        .map(fold_letter)
}

/// A letter as letter navigation compares it: in lower case, and an alef
/// with a hamza or madda as the plain alef, the key most layouts type it
/// with.
fn fold_letter(letter: char) -> char {
    match letter {
        '\u{623}' | '\u{625}' | '\u{622}' | '\u{671}' => '\u{627}',
        _ => letter.to_lowercase().next().unwrap_or(letter),
    }
}

/// Moves through the menu that has keyboard focus by letter, as a desktop
/// menu does: each typed character moves focus to the next row whose label
/// starts with it, from the focused row on, wrapping at the end, so the
/// same letter again goes on to the next such row. The row is not chosen:
/// Enter or Space chooses it. A row Tab and the arrows skip, such as a
/// disabled one, is skipped here too.
///
/// It reads what was typed, not which keys were pressed, so it follows any
/// keyboard layout, Arabic too. While a menu row has focus, what is typed
/// goes to no one else, nor do the keys that typed it, so a letter never
/// reaches a shortcut such as the message list's R or the message field.
/// Space, which presses the focused row, is left alone. Called first thing
/// in a frame, before anything else reads its keys.
pub fn menu_letters(ctx: &egui::Context) {
    if !egui::Popup::is_any_open(ctx) {
        return;
    }
    let Some(focused) = ctx.memory(|memory| memory.focused()) else {
        return;
    };
    let rows = last_menu_rows(ctx);
    let Some(layer) = rows
        .iter()
        .find(|row| row.id == focused)
        .map(|row| row.layer)
    else {
        return;
    };
    let typed = ctx.input_mut(take_typed);
    let rows: Vec<&MenuRow> = rows.iter().filter(|row| row.layer == layer).collect();
    let letters: Vec<Option<char>> = rows.iter().map(|row| row.letter).collect();
    let mut at = rows.iter().position(|row| row.id == focused);
    for letter in typed {
        if let Some(found) = next_with_letter(&letters, at, letter) {
            at = Some(found);
        }
    }
    if let Some(row) = at.and_then(|at| rows.get(at))
        && row.id != focused
    {
        ctx.memory_mut(|memory| memory.request_focus(row.id));
        // Moving by letter is keyboard navigation, as the arrows are.
        ctx.data_mut(|data| data.insert_temp(theme::keyboard_focus_id(), true));
    }
}

/// Takes this frame's typed text, apart from spaces, and with it the
/// presses that typed it: those of a key that types a character, with no
/// Ctrl, Command or Alt held.
fn take_typed(input: &mut egui::InputState) -> Vec<char> {
    let mut typed = Vec::new();
    input.events.retain(|event| match event {
        egui::Event::Text(text) if !text.trim().is_empty() => {
            typed.extend(text.chars().filter(|letter| !letter.is_whitespace()));
            false
        }
        _ => true,
    });
    if !typed.is_empty() {
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if types_a_character(*key)
                    && !(modifiers.ctrl || modifiers.command || modifiers.mac_cmd || modifiers.alt)
            )
        });
    }
    typed
}

/// Whether `key` stands for a character: a letter, a digit or a sign, not
/// an arrow, Space, Enter or a function key.
fn types_a_character(key: egui::Key) -> bool {
    use egui::Key;
    !matches!(
        key,
        Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp
    ) && key.symbol_or_name().chars().count() == 1
}

/// The index of the next of `letters` after `from` (from the start when
/// None) that is `typed`, wrapping; `from` itself when it is the only one.
/// None when no row starts with it.
fn next_with_letter(letters: &[Option<char>], from: Option<usize>, typed: char) -> Option<usize> {
    if !typed.is_alphanumeric() {
        return None;
    }
    let typed = fold_letter(typed);
    let start = from.map_or(0, |from| from + 1);
    (0..letters.len())
        .map(|step| (start + step) % letters.len())
        .find(|&index| letters[index] == Some(typed))
}

pub fn menu_separator(ui: &mut Ui, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 11.0), Sense::hover());
    ui.painter().hline(
        rect.x_range().shrink(10.0),
        rect.center().y,
        Stroke::new(1.0, palette.tint(if palette.dark { 0.12 } else { 0.10 })),
    );
}

/// Shows `frame` raised like a message bubble: the same soft lift shadow
/// below it and the faint raised edge along its top, for surfaces that sit
/// on the chat (the composer, and the strips above it).
pub fn raised<R>(
    ui: &mut Ui,
    palette: &Palette,
    frame: egui::Frame,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    // Reserved before the frame paints, so the edge lies under its fill.
    let edge_at = ui.painter().add(egui::Shape::Noop);
    let (fill, radius) = (frame.fill, frame.corner_radius);
    let shown = frame.shadow(palette.bubble_shadow()).show(ui, add);
    ui.painter().set(
        edge_at,
        egui::Shape::rect_filled(
            shown
                .response
                .rect
                .translate(vec2(0.0, -theme::RAISED_EDGE)),
            radius,
            palette.raised_edge(fill),
        ),
    );
    shown
}

/// Shared popup-menu frame with translucent macOS popover styling.
pub fn menu_frame(palette: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.glass_popup())
        .stroke(palette.glass_border())
        .corner_radius(CornerRadius::same(13))
        .inner_margin(egui::Margin::same(6))
        .shadow(palette.float_shadow())
}

/// Transparent-fill popup frame paired with [`with_glass_popup`] so the
/// OpenGL backdrop blur runs beneath the translucent popover tint.
pub fn glass_menu_frame(palette: &Palette, margin: i8, radius: u8) -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(radius))
        .inner_margin(egui::Margin::same(margin))
        .shadow(palette.float_shadow())
}

/// Wraps a popup's contents with real OpenGL frosted-glass blur, translucent
/// popover tint, crisp inner glass border, and a subtle Apple spring entrance.
pub fn with_glass_popup<R>(
    ui: &mut Ui,
    palette: &Palette,
    margin: f32,
    radius: f32,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let t = crate::motion::entrance(
        ui.ctx(),
        ui.layer_id().id.with("glass-popup-entrance"),
        true,
        0.18,
    )
    .clamp(0.0, 1.0);
    ui.multiply_opacity(t);
    let bg = ui.painter().add(egui::Shape::Noop);
    let out = add(ui);
    let rect = ui.min_rect().expand(margin);
    if rect.is_positive() {
        ui.painter().set(
            bg,
            super::glass::surface_faded(palette, rect, radius, palette.glass_popup(), t),
        );
    }
    out
}

/// Apple iOS/macOS WhatsApp attach menu row: vibrant colored circular icon
/// badge (`30px`) with crisp white Phosphor icon and clean `15px` label.
pub fn attach_badge_item(
    ui: &mut Ui,
    palette: &Palette,
    icon: Icon,
    badge_color: Color32,
    label: &str,
) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 44.0), Sense::click());
    theme::reveal_focus(&response);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    note_menu_row(ui, response.id, label);
    if ui.is_rect_visible(rect) {
        let hover_t = crate::motion::hover(
            ui.ctx(),
            response.id.with("hover"),
            response.hovered() || response.has_focus(),
        );
        if hover_t > 0.001 {
            let press = if response.is_pointer_button_down_on() {
                1.3
            } else {
                1.0
            };
            let alpha =
                ((if palette.dark { 0.12 } else { 0.08 }) * hover_t * press).clamp(0.0, 0.25);
            ui.painter()
                .rect_filled(rect, CornerRadius::same(11), palette.tint(alpha));
        }
        let circle_center = pos2(rect.left() + 23.0, rect.center().y);
        let scale = if response.is_pointer_button_down_on() {
            0.94
        } else {
            1.0 + 0.04 * hover_t
        };
        let circle_r = 15.0 * scale;
        ui.painter()
            .circle_filled(circle_center, circle_r, badge_color);
        let icon_rect = Rect::from_center_size(circle_center, Vec2::splat(16.5 * scale));
        theme::paint_icon(ui, icon, icon_rect, 16.5 * scale, Color32::WHITE);

        let x = rect.left() + 50.0;
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_string(),
            theme::regular(15.0),
            palette.text,
        );
        job.wrap = egui::text::TextWrapping {
            max_width: (rect.right() - 12.0 - x).max(0.0),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('\u{2026}'),
        };
        let galley = crate::bidi::layout_job(ui, job);
        ui.painter().galley(
            pos2(x, rect.center().y - galley.size().y / 2.0),
            galley,
            palette.text,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

pub fn empty_state(ui: &mut Ui, palette: &Palette, icon: Icon, title: &str, body: &str) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        theme::icon(ui, icon, 40.0, palette.dim);
        ui.add_space(8.0);
        theme::text(ui, title, theme::semibold(16.0), palette.text);
        ui.add_space(2.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new(body)
                    .font(theme::regular(13.5))
                    .color(palette.secondary),
            )
            .wrap()
            .selectable(false),
        );
    });
}

/// Where the ink of `galley`'s first row centres, from its top: halfway
/// between its first glyph's top and its second's bottom. Laid out from "Hy",
/// that is the span from a capital's top to a descender's bottom, which reads
/// as centred whatever mix of letters a line holds. `None` when either glyph
/// has no ink.
pub fn ink_middle(galley: &egui::Galley) -> Option<f32> {
    let row = galley.rows.first()?;
    let [capital, descender] = [row.glyphs.first()?, row.glyphs.get(1)?];
    let top = capital.pos.y + capital.uv_rect.offset.y;
    let bottom = descender.pos.y + descender.uv_rect.offset.y + descender.uv_rect.size.y;
    (!capital.uv_rect.is_nothing() && !descender.uv_rect.is_nothing())
        .then(|| row.pos.y + (top + bottom) / 2.0)
}

/// Where a capital's ink centres in `galley`'s first row, from its top:
/// halfway between the top and the bottom of its first glyph, laid out from
/// "H", which stands on the baseline. `None` when the glyph has no ink.
pub fn cap_middle(galley: &egui::Galley) -> Option<f32> {
    let row = galley.rows.first()?;
    let capital = row.glyphs.first()?;
    let top = capital.pos.y + capital.uv_rect.offset.y;
    let bottom = top + capital.uv_rect.size.y;
    (!capital.uv_rect.is_nothing()).then(|| row.pos.y + (top + bottom) / 2.0)
}

/// Where a search field's text was laid out last frame, for layout tests.
pub fn search_galley_id(field: egui::Id) -> egui::Id {
    field.with("galley")
}

/// Search field with icon and clear button.
pub fn search_field(
    ui: &mut Ui,
    palette: &Palette,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    width: f32,
) -> egui::Response {
    let height = 38.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let has_focus = ui.memory(|memory| memory.has_focus(id));
    let focus_t = crate::motion::hover(ui.ctx(), id.with("search-focus"), has_focus);
    // Apple macOS Liquid Glass search pill with subtle focus sheen (no green border).
    if palette.vibrant() {
        let fill = palette.tint(theme::TINT_FIELD + theme::TINT_HOVER * focus_t);
        ui.painter().rect_filled(rect, height / 2.0, fill);
        ui.painter().rect_stroke(
            rect,
            height / 2.0,
            palette.glass_border(),
            egui::StrokeKind::Inside,
        );
    } else {
        let fill = theme::blend(
            palette.glass_control(),
            palette.glass_control_hover(),
            focus_t * 0.55,
        );
        ui.painter()
            .add(super::glass::surface(palette, rect, height / 2.0, fill));
        if focus_t > 0.01 {
            let focus_rim = if palette.dark {
                Color32::from_white_alpha((32.0 * focus_t).round() as u8)
            } else {
                Color32::from_black_alpha((20.0 * focus_t).round() as u8)
            };
            ui.painter().rect_stroke(
                rect,
                height / 2.0,
                Stroke::new(1.0, focus_rim),
                egui::StrokeKind::Inside,
            );
        }
    }
    let icon_rect =
        Rect::from_center_size(pos2(rect.left() + 19.0, rect.center().y), Vec2::splat(17.0));
    Icon::Search
        .image(palette.secondary, 17.0)
        .paint_at(ui, icon_rect);
    let format = egui::TextFormat::simple(theme::regular(15.0), palette.text);
    // A capital, from its top to the baseline, centres on the icons, which
    // is where a word reads as centred. Centring the line box left the
    // platform font's text a point or two below the magnifier, since its box
    // has more room above the capitals than below the descenders; centring
    // capitals and descenders together lifted a word without descenders, the
    // usual case, above it.
    let probe = bidi::layout_field(ui, "H", &format, f32::INFINITY);
    let line_height = probe.size().y;
    let middle = cap_middle(&probe).unwrap_or(line_height / 2.0);
    let top = fastframe_text::snap_to_pixels(rect.center().y - middle, ui.ctx().pixels_per_point());
    let field_rect = Rect::from_min_max(
        pos2(rect.left() + 34.0, top),
        pos2(rect.right() - 30.0, top + line_height),
    );
    // The editor is one line tall now; the rest of the pill still focuses
    // it, as it did when the editor filled the pill. Registered first, so
    // the editor and the clear button win their own clicks. Not a tab
    // stop of its own: the editor is.
    let pill = ui
        .interact(rect, id.with("pill"), Sense::CLICK)
        .on_hover_cursor(egui::CursorIcon::Text);
    if pill.clicked() {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(field_rect)
            .layout(Layout::left_to_right(Align::Min)),
    );
    let mut layouter = |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, wrap: f32| {
        bidi::layout_field(ui, buffer.as_str(), &format, wrap)
    };
    let align = if bidi::base_rtl(text) {
        Align::RIGHT
    } else {
        Align::LEFT
    };
    let output = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(
            egui::RichText::new(hint)
                .color(palette.dim)
                .font(theme::regular(14.0)),
        )
        .font(theme::regular(14.0))
        .text_color(palette.text)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .desired_width(field_rect.width())
        .horizontal_align(align)
        .layouter(&mut layouter)
        .show(&mut child);
    ui.ctx().data_mut(|data| {
        data.insert_temp(
            search_galley_id(id),
            Rect::from_min_size(output.galley_pos, output.galley.size()),
        );
    });
    let response = output.response.response;
    theme::focus_outline(ui, response.id, rect, height / 2.0);
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(hint));
    if !text.is_empty() {
        // The button's own size: a smaller box let it overflow downwards,
        // which put the cross below the field's middle.
        let clear_rect = Rect::from_center_size(
            pos2(rect.right() - 17.0, rect.center().y),
            Vec2::splat(15.0 + theme::ICON_BUTTON_PAD),
        );
        let mut clear = ui.new_child(
            UiBuilder::new()
                .max_rect(clear_rect)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        );
        if theme::icon_button(
            &mut clear,
            Icon::X,
            15.0,
            palette.secondary,
            palette.text,
            "Clear",
        )
        .clicked()
        {
            text.clear();
            ui.memory_mut(|memory| memory.request_focus(id));
        }
    }
    response
}

/// Switch control.
/// Switch that shows its state by shape as well as colour: off is an
/// outlined track with a small grey knob, on a filled track with a larger
/// white knob carrying a check (WCAG 1.4.1).
pub fn switch(ui: &mut Ui, palette: &Palette, on: &mut bool) -> egui::Response {
    let size = vec2(40.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool(response.id, *on);
        let fill = egui::lerp(
            egui::Rgba::from(palette.surface_active)..=egui::Rgba::from(palette.accent),
            t,
        );
        let radius = rect.height() / 2.0;
        ui.painter().rect_filled(rect, radius, Color32::from(fill));
        // The outline keeps the off track visible on a light panel.
        if t < 1.0 {
            ui.painter().rect_stroke(
                rect,
                radius,
                Stroke::new(1.5, palette.secondary.gamma_multiply(1.0 - t)),
                egui::StrokeKind::Inside,
            );
        }
        let center = pos2(
            egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t),
            rect.center().y,
        );
        let knob = egui::lerp(
            egui::Rgba::from(palette.secondary)..=egui::Rgba::from(Color32::WHITE),
            t,
        );
        ui.painter()
            .circle_filled(center, egui::lerp(6.0..=8.0, t), Color32::from(knob));
        if t > 0.5 {
            let check = Rect::from_center_size(center, Vec2::splat(12.0));
            Icon::Check
                .image(palette.accent.gamma_multiply((t - 0.5) * 2.0), 12.0)
                .paint_at(ui, check);
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The developer's GitHub profile, linked from the credit line.
pub const AUTHOR_URL: &str = "https://github.com/arias028";

/// "Built with love by arias028", with the name linking to
/// [`AUTHOR_URL`]. Returns whether the name was clicked.
pub fn credit(ui: &mut Ui, palette: &Palette, locale: crate::i18n::Locale) -> bool {
    // Translators: {name} is replaced by the author's name, shown as a link.
    let sentence = crate::i18n::gettext(locale, "Built with love by {name}");
    let (before, after) = sentence.split_once("{name}").unwrap_or((&sentence, ""));
    let mut clicked = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        theme::text(ui, "\u{2665}  ", theme::regular(13.0), palette.danger);
        theme::text(ui, before, theme::regular(13.0), palette.secondary);
        clicked = theme::link(ui, "arias028", theme::medium(13.0), palette.link)
            .on_hover_text(AUTHOR_URL)
            .clicked();
        if !after.is_empty() {
            theme::text(ui, after, theme::regular(13.0), palette.secondary);
        }
    });
    clicked
}

/// Paints and interacts with a clean Apple capsule scrollbar strictly inside
/// `band` (below any floating frosted header and above any floating composer)
/// so the scrollbar never sinks under chrome or clips against row badges.
pub fn floating_scrollbar(
    ui: &mut Ui,
    palette: &Palette,
    scroll_id: egui::Id,
    band: Rect,
    content_height: f32,
) {
    let track = band.shrink2(vec2(0.0, 6.0));
    if !track.is_positive() || content_height <= band.height() + 1.0 {
        return;
    }
    let Some(mut state) = egui::scroll_area::State::load(ui.ctx(), scroll_id) else {
        return;
    };
    let max_offset = (content_height - band.height()).max(1.0);
    let visible_frac = (band.height() / content_height).clamp(0.05, 1.0);
    let thumb_len = (track.height() * visible_frac).clamp(28.0, track.height());
    let travel = (track.height() - thumb_len).max(1.0);
    let frac = (state.offset.y / max_offset).clamp(0.0, 1.0);
    let thumb_top = track.top() + frac * travel;

    let hit_rect = Rect::from_min_max(
        pos2(track.right() - 12.0, track.top()),
        track.right_bottom(),
    );
    let response = ui.interact(
        hit_rect,
        scroll_id.with("floating-bar"),
        Sense::click_and_drag(),
    );
    let pointer_in_band = ui
        .input(|input| input.pointer.latest_pos())
        .is_some_and(|pos| band.contains(pos));
    let dragging = response.dragged();
    let scrolling_now = ui.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::MouseWheel { .. }))
    }) && pointer_in_band;

    if response.drag_started()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let on_thumb = pos.y >= thumb_top && pos.y <= thumb_top + thumb_len;
        let anchor = if on_thumb {
            pos.y - thumb_top
        } else {
            thumb_len * 0.5
        };
        ui.ctx()
            .data_mut(|data| data.insert_temp(response.id.with("anchor"), anchor));
    }
    if dragging && let Some(pos) = response.interact_pointer_pos() {
        let anchor = ui
            .ctx()
            .data(|data| data.get_temp::<f32>(response.id.with("anchor")))
            .unwrap_or(thumb_len * 0.5);
        let new_top = (pos.y - anchor - track.top()).clamp(0.0, travel);
        state.offset.y = (new_top / travel) * max_offset;
        state.store(ui.ctx(), scroll_id);
        ui.ctx().request_repaint();
    } else if response.clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let new_top = (pos.y - thumb_len * 0.5 - track.top()).clamp(0.0, travel);
        state.offset.y = (new_top / travel) * max_offset;
        state.store(ui.ctx(), scroll_id);
        ui.ctx().request_repaint();
    }

    let hover_t = crate::motion::hover(
        ui.ctx(),
        response.id.with("bar-hover"),
        response.hovered() || dragging || pointer_in_band || scrolling_now,
    );
    let active_t = crate::motion::hover(
        ui.ctx(),
        response.id.with("bar-active"),
        response.hovered() || dragging,
    );
    let alpha = 0.22 + 0.30 * hover_t + 0.30 * active_t;
    let width = 3.5 + 2.0 * active_t;
    let right = track.right() - 3.0;
    let thumb_rect = Rect::from_min_max(
        pos2(right - width, thumb_top),
        pos2(right, (thumb_top + thumb_len).min(track.bottom())),
    );
    let base = if palette.dark {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    ui.painter().rect_filled(
        thumb_rect,
        CornerRadius::same((width * 0.5).ceil() as u8),
        base.gamma_multiply(alpha),
    );
}

/// Labeled settings row.
pub fn setting_row(
    ui: &mut Ui,
    palette: &Palette,
    label: &str,
    description: &str,
    control: impl FnOnce(&mut Ui),
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 260.0).max(120.0));
            rich_text(ui, label, theme::medium(14.0), palette.text);
            if !description.is_empty() {
                let description = line(
                    ui,
                    description,
                    theme::regular(12.5),
                    palette.secondary,
                    ui.available_width(),
                    usize::MAX,
                );
                let (rect, _) = ui.allocate_exact_size(description.size(), Sense::hover());
                if ui.is_rect_visible(rect) {
                    description.paint(ui, rect.min, palette.secondary);
                }
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
    ui.add_space(10.0);
}

pub fn paint_vertical_gradient(ui: &Ui, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// The hover or selection behind a chat-list row: an Apple-style flat
/// rounded card inset from the list's edges rather than a full-width band.
pub fn row_highlight(ui: &Ui, palette: &Palette, rect: Rect, color: Color32) {
    highlight_card(ui, palette, rect.shrink2(vec2(8.0, 2.0)), color);
}

/// The card `row_highlight` paints, over `card` itself: the rail's lit and
/// hovered plates look as the selected and hovered chat rows do.
pub fn highlight_card(ui: &Ui, palette: &Palette, card: Rect, color: Color32) {
    let radius = CornerRadius::same(13);
    if palette.vibrant() {
        let strength = if color == palette.surface_active {
            theme::TINT_SELECTED
        } else {
            theme::TINT_HOVER
        };
        ui.painter()
            .rect_filled(card, radius, palette.tint(strength));
        return;
    }
    ui.painter().rect_filled(card, radius, color);
}

/// A round check box for a picking list, as WhatsApp draws one: an outlined
/// circle in the secondary text colour, the accent with a white check once
/// picked. It takes no room in the layout, so it can sit on top of its row.
/// Returns whether it was clicked (never while disabled).
pub fn round_check(
    ui: &Ui,
    palette: &Palette,
    rect: Rect,
    key: &str,
    checked: bool,
    enabled: bool,
    label: &str,
) -> bool {
    let id = ui.id().with(("round-check", key));
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    theme::reveal_focus(&response);
    theme::focus_outline(ui, id, rect.expand(3.0), rect.width() / 2.0 + 3.0);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, checked, label)
    });
    if ui.is_rect_visible(rect) {
        let radius = rect.width() / 2.0 - 1.0;
        if checked {
            ui.painter()
                .circle_filled(rect.center(), radius, palette.accent);
            theme::paint_icon(ui, Icon::Check, rect, rect.width() * 0.7, Color32::WHITE);
        } else {
            let color = if enabled && response.hovered() {
                palette.text
            } else {
                palette.secondary
            };
            ui.painter()
                .circle_stroke(rect.center(), radius - 0.75, egui::Stroke::new(1.5, color));
        }
    }
    enabled
        && response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}

/// The hover behind a row in a dialog's list: flat, since the dialog itself
/// already floats, with a bubble's corners. It stops two points short of the
/// row above and below, leaving four between neighbours; at the sides it
/// keeps the row's width, so the avatars sit four points inside it.
pub fn dialog_row_highlight(ui: &Ui, rect: Rect, color: Color32) {
    ui.painter().rect_filled(
        rect.shrink2(vec2(0.0, 2.0)),
        CornerRadius::same(BUBBLE_RADIUS),
        color,
    );
}

/// Fades the rightmost `width` points of `rect` into `color`, over content
/// that scrolls on past the edge. One gradient quad.
pub fn fade_right(ui: &Ui, rect: Rect, width: f32, color: Color32) {
    let fade = Rect::from_min_max(pos2(rect.right() - width, rect.top()), rect.max);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(fade.left_top(), Color32::TRANSPARENT);
    mesh.colored_vertex(fade.right_top(), color);
    mesh.colored_vertex(fade.right_bottom(), color);
    mesh.colored_vertex(fade.left_bottom(), Color32::TRANSPARENT);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// Fades the leftmost `width` points of `rect` into `color`; the mirror of
/// [`fade_right`].
pub fn fade_left(ui: &Ui, rect: Rect, width: f32, color: Color32) {
    let fade = Rect::from_min_max(rect.min, pos2(rect.left() + width, rect.bottom()));
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(fade.left_top(), color);
    mesh.colored_vertex(fade.right_top(), Color32::TRANSPARENT);
    mesh.colored_vertex(fade.right_bottom(), Color32::TRANSPARENT);
    mesh.colored_vertex(fade.left_bottom(), color);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// Fades the topmost `height` points of `rect` into `color`, for a column
/// that scrolls on above.
pub fn fade_top(ui: &Ui, rect: Rect, height: f32, color: Color32) {
    let fade = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + height));
    vertical_fade(ui, fade, color, Color32::TRANSPARENT);
}

/// Fades the bottom `height` points of `rect` into `color`; the mirror of
/// [`fade_top`].
pub fn fade_bottom(ui: &Ui, rect: Rect, height: f32, color: Color32) {
    let fade = Rect::from_min_max(pos2(rect.left(), rect.bottom() - height), rect.max);
    vertical_fade(ui, fade, Color32::TRANSPARENT, color);
}

/// Fills `rect` with a gradient from `top` to `bottom`.
fn vertical_fade(ui: &Ui, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// A horizontal row of chips that scrolls when it overflows. It draws no
/// scroll bar, which has no room of its own and would lie over the chips: soft
/// edge-fade gradients on the left and right dissolve overflowing chips cleanly
/// instead of hard-clipping them. A plain mouse wheel scrolls the row.
pub fn chip_scroll_row<R>(
    ui: &mut Ui,
    id_salt: &str,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    let output = ui
        .scope(|ui| {
            ui.style_mut().always_scroll_the_only_direction = true;
            egui::ScrollArea::horizontal()
                .id_salt(id_salt)
                .animated(false)
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, add_contents)
        })
        .inner;

    let raw_viewport = output.inner_rect;
    // Clamp strictly to the chip row's own height so the horizontal edge fade
    // never bleeds downward over the chat rows below the filter strip.
    let row_bottom = (raw_viewport.top() + output.content_size.y).min(raw_viewport.bottom());
    let viewport = Rect::from_min_max(
        raw_viewport.left_top(),
        pos2(raw_viewport.right(), row_bottom),
    );
    let offset_x = output.state.offset.x;
    let content_w = output.content_size.x;
    let bg = ui.visuals().panel_fill;
    let fade_w = 34.0_f32.min(viewport.width() * 0.25);

    if fade_w > 1.0 && viewport.is_positive() {
        let painter = ui.painter().with_clip_rect(viewport);
        if offset_x > 1.0 {
            let strength = (offset_x / 18.0).clamp(0.0, 1.0);
            let edge_col = bg.gamma_multiply(strength);
            let left_rect = Rect::from_min_max(
                viewport.left_top(),
                pos2(viewport.left() + fade_w, viewport.bottom()),
            );
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(left_rect.left_top(), edge_col);
            mesh.colored_vertex(left_rect.right_top(), Color32::TRANSPARENT);
            mesh.colored_vertex(left_rect.right_bottom(), Color32::TRANSPARENT);
            mesh.colored_vertex(left_rect.left_bottom(), edge_col);
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(egui::Shape::mesh(mesh));
        }
        let remaining = content_w - (viewport.width() + offset_x);
        if remaining > 1.0 {
            let strength = (remaining / 18.0).clamp(0.0, 1.0);
            let edge_col = bg.gamma_multiply(strength);
            let right_rect = Rect::from_min_max(
                pos2(viewport.right() - fade_w, viewport.top()),
                viewport.right_bottom(),
            );
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(right_rect.left_top(), Color32::TRANSPARENT);
            mesh.colored_vertex(right_rect.right_top(), edge_col);
            mesh.colored_vertex(right_rect.right_bottom(), edge_col);
            mesh.colored_vertex(right_rect.left_bottom(), Color32::TRANSPARENT);
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(egui::Shape::mesh(mesh));
        }
    }
    output
}

/// How far the shadow of a bar or panel reaches over the content beside it.
const SHADOW_REACH: f32 = 9.0;

/// A soft shadow cast downward from `edge`, for a bar that content scrolls
/// under, beneath a hairline in the palette's outline colour. One gradient
/// quad.
pub fn paint_shadow_below(ui: &Ui, palette: &Palette, left: f32, right: f32, edge: f32) {
    ui.painter().rect_filled(
        Rect::from_min_max(pos2(left, edge - 1.0), pos2(right, edge)),
        0.0,
        palette.outline,
    );
    let rect = Rect::from_min_max(pos2(left, edge), pos2(right, edge + SHADOW_REACH));
    ui.painter()
        .add(shadow_mesh(palette, rect, [true, true, false, false]));
}

/// The hairline down the right edge of a panel beside content, in the
/// palette's outline colour and inside the panel, as the one along a bar's
/// bottom is. A stroke centred on the edge would lose the half the content
/// beside it paints over, and all but vanish at some display scales.
pub fn paint_edge_beside(ui: &Ui, palette: &Palette, panel: Rect) {
    ui.painter().rect_filled(
        Rect::from_min_max(
            pos2(panel.right() - 1.0, panel.top()),
            pos2(panel.right(), panel.bottom()),
        ),
        0.0,
        palette.outline,
    );
}

/// The same shadow cast to the right of `edge`, from `top` to `bottom`: for
/// a panel beside content on a lower level, as the chat list is beside the
/// conversation. The panel draws its own hairline.
pub fn paint_shadow_beside(ui: &Ui, palette: &Palette, edge: f32, top: f32, bottom: f32) {
    let rect = Rect::from_min_max(pos2(edge, top), pos2(edge + SHADOW_REACH, bottom));
    ui.painter()
        .add(shadow_mesh(palette, rect, [true, false, false, true]));
}

/// One gradient quad over `rect`, dark at the corners marked in `dark`
/// (left top, right top, right bottom, left bottom) and clear at the others.
fn shadow_mesh(palette: &Palette, rect: Rect, dark: [bool; 4]) -> egui::Shape {
    let shade = palette.lift_shadow().gamma_multiply(0.64);
    let mut mesh = egui::Mesh::default();
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    for (corner, dark) in corners.into_iter().zip(dark) {
        mesh.colored_vertex(corner, if dark { shade } else { Color32::TRANSPARENT });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    egui::Shape::mesh(mesh)
}

/// The side a message bubble's tail points to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Corner radius of a message bubble.
pub const BUBBLE_RADIUS: u8 = 10;
/// How far a bubble's tail reaches out from its side.
pub const TAIL_WIDTH: f32 = 8.0;

/// The corners of a message bubble: the one its tail leaves is square.
pub fn bubble_corners(tail: Option<Side>) -> CornerRadius {
    let mut corners = CornerRadius::same(BUBBLE_RADIUS);
    match tail {
        Some(Side::Left) => corners.nw = 0,
        Some(Side::Right) => corners.ne = 0,
        None => {}
    }
    corners
}

/// A message bubble's backdrop: its soft shadow, its fill, and on the first
/// message of a run a small tail at the top corner toward the sender, as the
/// phone draws it. A handful of vertices; bubbles off screen are culled
/// before tessellation. `pixels_per_point` sets the soft edge the Messages
/// style draws for itself, and `screen` is the span of the view the bubble
/// scrolls in, down which Messages shades your own balloons; WhatsApp's
/// style ignores both.
/// A message bubble's backdrop: Apple macOS WhatsApp rounded balloon geometry
/// (pill single-line, continuous-corner multi-line, curved bottom tail on the
/// last message of a run). In the `Messages` theme outgoing balloons run
/// through Apple's dynamic iMessage blue gradient; in all other themes they
/// keep WhatsApp's green/teal and surface fills with subtle top-to-bottom
/// depth shading and no drop shadow.
pub fn bubble_shape(
    palette: &Palette,
    rect: Rect,
    fill: Color32,
    tail: Option<Side>,
    pixels_per_point: f32,
    screen: egui::Rangef,
) -> egui::Shape {
    let outline = messages_balloon(rect, tail, MESSAGES_SCALE);
    let feather = (1.0 / pixels_per_point).max(0.5);
    if palette.bubbles == theme::BubbleStyle::Messages {
        let gradient = palette
            .bubble_out_gradient()
            .filter(|_| fill == palette.bubble_out);
        let color = |point: egui::Pos2| match gradient {
            Some((top, bottom)) if screen.span() > 0.0 => top.lerp_to_gamma(
                bottom,
                ((point.y - screen.min) / screen.span()).clamp(0.0, 1.0),
            ),
            _ => fill,
        };
        return egui::Shape::mesh(fill_outline(&outline, color, feather));
    }
    let top_tint = if palette.dark {
        fill.lerp_to_gamma(Color32::WHITE, 0.035)
    } else {
        fill.lerp_to_gamma(Color32::WHITE, 0.12)
    };
    let span = rect.height().max(1.0);
    egui::Shape::mesh(fill_outline(
        &outline,
        |point| {
            let t = ((point.y - rect.top()) / span).clamp(0.0, 1.0);
            top_tint.lerp_to_gamma(fill, t)
        },
        feather,
    ))
}

/// Draws a full-bleed captionless image bubble whose corners and tail follow
/// the adjacent image colors `[top_left, top_right, bottom_left, bottom_right]`
/// instead of the theme's bubble fill.
///
/// When `header_cap` is `Some((split_y, header_fill))`, the top strip above
/// `split_y` (a group sender name or quoted reply, plus the rounded top corners
/// of the image beneath it) is filled solidly in `header_fill` using the
/// balloon's exact top-corner geometry, while the lower edge and tail take the
/// matching bottom image corner colors.
#[allow(clippy::too_many_arguments)]
pub fn media_bubble_shape(
    rect: Rect,
    header_cap: Option<(f32, Color32)>,
    corner_fills: [Color32; 4],
    tail: Option<Side>,
    pixels_per_point: f32,
) -> egui::Shape {
    let [tl, tr, bl, br] = corner_fills;
    let outline = messages_balloon(rect, tail, MESSAGES_SCALE);
    let feather = (1.0 / pixels_per_point).max(0.5);
    let mid_x = rect.center().x;
    let mid_y = rect.center().y;
    let body = egui::Shape::mesh(fill_outline(
        &outline,
        |point| {
            let right = point.x > mid_x;
            if header_cap.is_none() && point.y <= mid_y {
                if right { tr } else { tl }
            } else if right {
                br
            } else {
                bl
            }
        },
        feather,
    ));
    let Some((split_y, header_fill)) = header_cap else {
        return body;
    };
    let top_outline = messages_balloon_top(rect, split_y, MESSAGES_SCALE);
    if top_outline.len() < 3 {
        return body;
    }
    let cap = egui::Shape::mesh(fill_outline(&top_outline, |_| header_fill, feather));
    egui::Shape::Vec(vec![body, cap])
}

/// The text size Messages lays its balloons out for on the Mac: ChatKit's
/// `CKUIBehaviorMac.balloonTextFont` is the 13 pt system font.
pub const MESSAGES_TEXT_SIZE: f32 = 13.0;
/// The size of a message's text in WhatsappBro, every theme alike.
pub const MESSAGE_TEXT_SIZE: f32 = 14.5;
/// How much larger than Messages' own a WhatsappBro balloon is drawn: its
/// geometry keeps Apple's proportions to the text it holds.
pub const MESSAGES_SCALE: f32 = MESSAGE_TEXT_SIZE / MESSAGES_TEXT_SIZE;

/// How round a picture without a bubble is in the Messages style: a single
/// line's corner, [`balloon::PILL_RADIUS`] at [`MESSAGES_SCALE`], rounded.
pub const MESSAGES_BUBBLE_RADIUS: u8 = 15;

/// Apple's message balloon, as the vector artwork ChatKit masks Messages'
/// balloons with on the Mac: the `mac-bubble`, `mac-bubble-tailless` and
/// `mac-bubble-multiline` images of
/// `/System/iOSSupport/System/Library/PrivateFrameworks/ChatKit.framework/Resources/Assets.car`
/// (macOS 27, build 26A428), read with `assetutil --info` for their sizes and
/// stretch insets, their PDF paths copied number for number. Lengths are
/// Messages' points at its 13 pt text; x runs out of the balloon toward the
/// tail, y up from the balloon's bottom edge, as in the PDFs.
///
/// The images are 43 points wide, a 38 point body and 5 points beside it for
/// the tail, tailless ones too, so a run's balloons line their bodies up. A
/// single line is 27 points high with circular 13.5 point corners; the
/// multi-line image swaps them for Apple's continuous corner, 14 points each
/// way. Both stretch only between their corners, so the body's straight
/// edges grow and the corners and tail keep their size.
pub mod balloon;
mod messages_balloon;
pub use messages_balloon::*;

#[cfg(test)]
mod tests;
