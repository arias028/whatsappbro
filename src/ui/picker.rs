//! The picker above the composer: emoji, GIFs, and stickers.
//! Also the full emoji picker used to react to a message.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::{
    Align, Align2, CornerRadius, Frame, Key, Layout, Margin, Modifiers, Rect, Sense, Stroke, Vec2,
    pos2, vec2,
};

use crate::app::App;
use crate::emoji;
use crate::i18n::gettext;
use crate::model::{Action, Dialog, PickerTab, StickerPack, StickerShelf};
use crate::theme::{self, Icon, Palette};

use super::conversation;
use super::widgets;

const WIDTH: f32 = 432.0;
const HEIGHT: f32 = 410.0;
/// Frame inner margin on each side. Placement uses the outer size.
const FRAME_MARGIN: i8 = 10;
/// Minimum emoji cell width. Columns expand to fill the grid.
const CELL: f32 = 38.0;

/// An emoji-grid heading or row.
enum Row {
    Header(&'static str),
    Emoji {
        first: usize,
        values: Vec<&'static str>,
    },
}

/// The picker's `Area`, the layer it is drawn on.
pub(crate) fn area_id() -> egui::Id {
    egui::Id::new("picker")
}

/// The reaction picker's `Area`, the layer it is drawn on.
pub(crate) fn reaction_area_id() -> egui::Id {
    egui::Id::new("reaction-picker")
}

/// The animation cache of the GIF tab's playing tiles.
pub(crate) fn gif_animations() -> egui::Id {
    egui::Id::new("gif-picker")
}

/// Whether the GIF tab is what the picker draws this pass.
fn gif_tab_shown(app: &App) -> bool {
    app.picker == Some(PickerTab::Gifs)
        && app.reaction_target.is_none()
        && !app.app_lock.is_locked()
}

/// Frees the GIF tab's animations once it is not drawn. The tab is their only
/// caller, so they would never reach another idle sweep. Called before the
/// lock screen's early return, since a locked app draws no picker either.
pub fn release_gif_animations(app: &App, ctx: &egui::Context) {
    if !gif_tab_shown(app) {
        crate::animation::release(ctx, gif_animations());
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    if app.picker == Some(PickerTab::Emoji) && app.reaction_target.is_none() {
        if app.picker_recent.is_none() {
            app.picker_recent = Some(app.settings.recent_emoji.clone());
        }
    } else {
        app.picker_recent = None;
    }
    if app.reaction_target.is_some() {
        reaction_picker(app, ctx);
        return;
    }
    let fade_id = area_id().with("fade");
    let Some(tab) = app.picker else {
        let _ = crate::motion::fade(ctx, fade_id, false, 0.18, 0.12);
        return;
    };
    let palette = app.palette;
    let Some(anchor) = app.picker_anchor else {
        let _ = crate::motion::fade(ctx, fade_id, false, 0.18, 0.12);
        return;
    };
    let fade = crate::motion::fade(ctx, fade_id, true, 0.18, 0.12);
    let glide = (1.0 - fade) * 8.0;
    let screen = ctx.content_rect();
    let outer_w = WIDTH + f32::from(FRAME_MARGIN) * 2.0;
    let outer_h = HEIGHT + f32::from(FRAME_MARGIN) * 2.0;
    let x = (anchor.right() - outer_w)
        .clamp(screen.left() + 8.0, (screen.right() - outer_w - 8.0).max(8.0));
    let y = (anchor.top() - outer_h - 10.0 + glide).max(screen.top() + 8.0);
    let area = egui::Area::new(area_id())
        .fixed_pos(pos2(x, y))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.multiply_opacity(fade);
            let bg_slot = ui.painter().add(egui::Shape::Noop);
            let framed = Frame::new()
                .fill(egui::Color32::TRANSPARENT)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::same(FRAME_MARGIN))
                .show(ui, |ui| {
                    ui.set_width(WIDTH);
                    ui.set_height(HEIGHT);
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let body_height = HEIGHT - 46.0;
                    ui.allocate_ui_with_layout(
                        vec2(WIDTH, body_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| match tab {
                            PickerTab::Emoji => emoji_tab(app, ui, &palette),
                            PickerTab::Gifs => gif_tab(app, ui, &palette),
                            PickerTab::Stickers => sticker_tab(app, ui, &palette),
                        },
                    );
                    // Bottom segmented [ Emoji | GIF | Sticker ] pill.
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                        tabs(app, ui, &palette, tab);
                    });
                });
            let rect = framed.response.rect;
            if rect.is_positive() {
                ui.painter().set(
                    bg_slot,
                    super::glass::surface_faded(
                        &palette,
                        rect,
                        16.0,
                        palette.glass_popup(),
                        fade,
                    ),
                );
            }
        });
    // Close on outside clicks, except on the toggle button, a sticker menu, or
    // a dialog the picker opened.
    let rect = area.response.rect;
    let clicked_outside = !egui::Popup::is_any_open(ctx)
        && app.dialog.is_none()
        && ctx.input(|input| {
            input.pointer.any_pressed()
                && input
                    .pointer
                    .interact_pos()
                    .is_some_and(|pos| !rect.contains(pos) && !anchor.contains(pos))
        });
    if clicked_outside {
        app.actions.push(Action::ClosePicker);
    }
}

/// Floating Liquid Glass emoji picker modal for the full-screen Status Viewer.
/// Rendered on [`egui::Order::Tooltip`] so it always sits cleanly above the
/// Status Viewer's foreground modal. Returns `(picked_emoji, should_close)`.
pub fn show_status_emoji_picker(
    app: &mut App,
    ctx: &egui::Context,
    open: bool,
    anchor: Rect,
) -> (Option<String>, bool) {
    let fade_id = egui::Id::new("status-emoji-picker-fade");
    let fade = crate::motion::fade(ctx, fade_id, open, 0.18, 0.12);
    if !open && fade <= 0.005 {
        return (None, false);
    }
    if open && app.picker_recent.is_none() {
        app.picker_recent = Some(app.settings.recent_emoji.clone());
    }
    let palette = app.palette;
    let glide = (1.0 - fade) * 8.0;
    let screen = ctx.content_rect();
    let outer_w = WIDTH + f32::from(FRAME_MARGIN) * 2.0;
    let outer_h = HEIGHT + f32::from(FRAME_MARGIN) * 2.0;
    let x = anchor
        .left()
        .clamp(screen.left() + 8.0, (screen.right() - outer_w - 8.0).max(8.0));
    let y = (anchor.top() - outer_h - 12.0 + glide).max(screen.top() + 8.0);
    let mut picked = None;
    let area = egui::Area::new(egui::Id::new("status-emoji-picker"))
        .fixed_pos(pos2(x, y))
        .order(egui::Order::Tooltip)
        .show(ctx, |ui| {
            ui.multiply_opacity(fade);
            let bg_slot = ui.painter().add(egui::Shape::Noop);
            let framed = Frame::new()
                .fill(egui::Color32::TRANSPARENT)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::same(FRAME_MARGIN))
                .show(ui, |ui| {
                    ui.set_width(WIDTH);
                    ui.set_height(HEIGHT);
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let has_recent = app
                        .picker_recent
                        .as_ref()
                        .unwrap_or(&app.settings.recent_emoji)
                        .iter()
                        .any(|emoji| emoji::lookup(emoji).is_some());
                    category_tabs(
                        app,
                        ui,
                        &palette,
                        "status-emoji-grid",
                        "Recent",
                        has_recent,
                    );
                    let width = ui.available_width();
                    let grid_height = ui.available_height().max(0.0);
                    ui.allocate_ui_with_layout(
                        vec2(width, grid_height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            if open {
                                picked = emoji_grid(
                                    app,
                                    ui,
                                    &palette,
                                    "status-emoji-search",
                                    "status-emoji-grid",
                                    "Recent",
                                );
                            }
                        },
                    );
                });
            let rect = framed.response.rect;
            if rect.is_positive() {
                ui.painter().set(
                    bg_slot,
                    super::glass::surface_faded(
                        &palette,
                        rect,
                        16.0,
                        palette.glass_popup(),
                        fade,
                    ),
                );
            }
        });
    let rect = area.response.rect;
    let should_close = open
        && ctx.input(|input| {
            input.pointer.any_pressed()
                && input
                    .pointer
                    .interact_pos()
                    .is_some_and(|pos| !rect.contains(pos) && !anchor.contains(pos))
        });
    (picked, should_close)
}

fn tabs(app: &mut App, ui: &mut egui::Ui, palette: &Palette, current: PickerTab) {
    let locale = app.locale;
    let emoji = gettext(locale, "Emoji");
    let gif = gettext(locale, "GIF");
    let stickers = gettext(locale, "Stickers");
    let entries = [
        (PickerTab::Emoji, Icon::Smile, emoji.as_ref()),
        (PickerTab::Gifs, Icon::Gif, gif.as_ref()),
        (PickerTab::Stickers, Icon::Sticker, stickers.as_ref()),
    ];
    let seg_w = 58.0;
    let pill_h = 34.0;
    let pill_w = seg_w * entries.len() as f32;
    let (row_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), pill_h), Sense::hover());
    let pill_rect = Rect::from_center_size(row_rect.center(), vec2(pill_w, pill_h));
    let radius = pill_h / 2.0;
    ui.painter().rect_filled(pill_rect, radius, palette.panel);
    ui.painter().rect_stroke(
        pill_rect,
        radius,
        Stroke::new(1.0, palette.outline),
        egui::StrokeKind::Inside,
    );
    for (idx, (tab, icon, label)) in entries.iter().enumerate() {
        let seg = Rect::from_min_size(
            pos2(pill_rect.left() + idx as f32 * seg_w, pill_rect.top()),
            vec2(seg_w, pill_h),
        );
        let selected = *tab == current;
        let response = ui
            .interact(seg, ui.id().with(("picker-seg", idx)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(*label);
        if ui.is_rect_visible(seg) {
            let hover_t = crate::motion::hover(ui.ctx(), response.id.with("hover"), response.hovered());
            if selected {
                let inner = seg.shrink(3.0);
                let active_fill = if palette.dark {
                    palette.surface_active
                } else {
                    egui::Color32::from_rgb(0xea, 0xe8, 0xe6)
                };
                ui.painter()
                    .rect_filled(inner, inner.height() / 2.0, active_fill);
            } else if hover_t > 0.001 {
                let inner = seg.shrink(3.0);
                ui.painter().rect_filled(
                    inner,
                    inner.height() / 2.0,
                    palette.surface_hover.gamma_multiply(hover_t),
                );
            }
            if idx > 0 {
                ui.painter().line_segment(
                    [
                        pos2(seg.left(), pill_rect.top() + 8.0),
                        pos2(seg.left(), pill_rect.bottom() - 8.0),
                    ],
                    Stroke::new(1.0, palette.outline),
                );
            }
            let fg = if selected {
                palette.text
            } else {
                theme::blend(palette.secondary, palette.text, hover_t)
            };
            theme::paint_icon(ui, *icon, seg, 19.0, fg);
        }
        if response.clicked() && *tab != current {
            app.actions.push(Action::TogglePicker(*tab));
        }
    }
}

fn search_box(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: &str,
    text: &mut String,
    hint: &str,
) -> egui::Response {
    let width = ui.available_width();
    widgets::search_field(ui, palette, egui::Id::new(id), text, hint, width)
}

// --- emoji ---------------------------------------------------------------

fn group_name(group: emojis::Group) -> &'static str {
    match group {
        emojis::Group::SmileysAndEmotion => "Smileys & Emotion",
        emojis::Group::PeopleAndBody => "People & Body",
        emojis::Group::AnimalsAndNature => "Animals & Nature",
        emojis::Group::FoodAndDrink => "Food & Drink",
        emojis::Group::TravelAndPlaces => "Travel & Places",
        emojis::Group::Activities => "Activities",
        emojis::Group::Objects => "Objects",
        emojis::Group::Symbols => "Symbols",
        emojis::Group::Flags => "Flags",
    }
}

fn usable_recent(recent: &[String]) -> Vec<&'static str> {
    recent
        .iter()
        .filter_map(|emoji| emoji::lookup(emoji).map(|emoji| emoji.as_str()))
        .collect()
}

/// About as many emoji as an opening picker shows: ten columns of eight
/// rows, with a row to spare.
const FIRST_PAGE: usize = 90;

/// What an emoji picker shows as it opens: its category tabs, the recent
/// emoji, then the first group, up to a page. Their pictures are queued
/// before the first frame asks for them.
pub fn first_page(recent: &[String]) -> Vec<&'static str> {
    CATEGORIES
        .iter()
        .map(|(_, icon, _)| *icon)
        .chain(
            usable_recent(recent)
                .into_iter()
                .chain(emoji::catalogue().map(|emoji| emoji.as_str()))
                .take(FIRST_PAGE),
        )
        .collect()
}

fn rows_for(
    query: &str,
    recent: &[String],
    columns: usize,
    recent_label: &'static str,
) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    let mut rows = Vec::new();
    let mut next = 0;
    let mut chunk = |rows: &mut Vec<Row>, list: Vec<&'static str>| {
        for part in list.chunks(columns) {
            let first = next;
            next += part.len();
            rows.push(Row::Emoji {
                first,
                values: part.to_vec(),
            });
        }
    };
    if !query.is_empty() {
        let found: Vec<&'static str> = emoji::catalogue()
            .filter(|emoji| {
                emoji.name().to_lowercase().contains(&query)
                    || emoji
                        .shortcodes()
                        .any(|code| code.to_lowercase().contains(&query))
            })
            .map(|emoji| emoji.as_str())
            .collect();
        if found.is_empty() {
            rows.push(Row::Header("Nothing matches"));
        } else {
            chunk(&mut rows, found);
        }
        return rows;
    }
    let recent = usable_recent(recent);
    if !recent.is_empty() {
        rows.push(Row::Header(recent_label));
        chunk(&mut rows, recent);
    }
    for group in emojis::Group::iter() {
        rows.push(Row::Header(group_name(group)));
        chunk(
            &mut rows,
            group
                .emojis()
                .filter(|emoji| emoji::offered(emoji))
                .map(|emoji| emoji.as_str())
                .collect(),
        );
    }
    rows
}

fn place_picker(screen: Rect, anchor: Option<Rect>, width: f32, height: f32) -> egui::Pos2 {
    let max_x = (screen.right() - width - 8.0).max(screen.left() + 8.0);
    let x = match anchor {
        Some(anchor) => anchor.left().clamp(screen.left() + 8.0, max_x),
        None => (screen.center().x - width / 2.0).clamp(screen.left() + 8.0, max_x),
    };
    let y = match anchor {
        Some(anchor) => {
            let above = anchor.top() - height - 10.0;
            if above >= screen.top() + 8.0 {
                above
            } else {
                (anchor.bottom() + 10.0)
                    .min((screen.bottom() - height - 8.0).max(screen.top() + 8.0))
            }
        }
        None => (screen.center().y - height / 2.0).max(screen.top() + 8.0),
    };
    pos2(x, y)
}

/// Category tabs under an emoji grid, WhatsApp-style. The first entry stands
/// for the grid's own recent section, whatever it is called there.
const CATEGORIES: &[(Option<emojis::Group>, &str, &str)] = &[
    (None, "🕒", "Frequently Used"),
    (
        Some(emojis::Group::SmileysAndEmotion),
        "😀",
        "Smileys & Emotion",
    ),
    (Some(emojis::Group::PeopleAndBody), "👋", "People & Body"),
    (
        Some(emojis::Group::AnimalsAndNature),
        "🐻",
        "Animals & Nature",
    ),
    (Some(emojis::Group::FoodAndDrink), "🍔", "Food & Drink"),
    (
        Some(emojis::Group::TravelAndPlaces),
        "🚗",
        "Travel & Places",
    ),
    (Some(emojis::Group::Activities), "⚽", "Activities"),
    (Some(emojis::Group::Objects), "💡", "Objects"),
    (Some(emojis::Group::Symbols), "🔣", "Symbols"),
    (Some(emojis::Group::Flags), "🏁", "Flags"),
];

fn category_entries(
    has_recent: bool,
    recent_label: &'static str,
) -> impl Iterator<Item = (Option<emojis::Group>, &'static str, &'static str)> {
    CATEGORIES
        .iter()
        .copied()
        .filter(move |(group, _, _)| group.is_some() || has_recent)
        .map(move |(group, glyph, label)| {
            (
                group,
                glyph,
                if group.is_none() { recent_label } else { label },
            )
        })
}

fn header_row(rows: &[Row], label: &str) -> Option<usize> {
    rows.iter().position(|row| match row {
        Row::Header(found) => *found == label,
        Row::Emoji { .. } => false,
    })
}

/// Scroll target for a category tab. A stale Recent / Frequently Used jump
/// falls back to the first Unicode group when that header is absent.
fn resolve_jump(jump: Option<&'static str>, rows: &[Row]) -> Option<&'static str> {
    let label = jump?;
    if header_row(rows, label).is_some() {
        return Some(label);
    }
    emojis::Group::iter()
        .map(group_name)
        .find(|name| header_row(rows, name).is_some())
}

fn take_plain_key(ui: &mut egui::Ui, key: Key) -> bool {
    ui.input_mut(|input| {
        let mut taken = false;
        input.events.retain(|event| {
            if taken {
                return true;
            }
            let matches = matches!(
                event,
                egui::Event::Key {
                    key: found,
                    pressed: true,
                    modifiers,
                    ..
                } if *found == key && *modifiers == Modifiers::NONE
            );
            taken |= matches;
            !matches
        });
        taken
    })
}

fn move_emoji_selection(selected: usize, count: usize, columns: usize, key: Key) -> usize {
    if count == 0 {
        return 0;
    }
    let selected = selected.min(count - 1);
    match key {
        Key::ArrowLeft => selected.saturating_sub(1),
        Key::ArrowRight => (selected + 1).min(count - 1),
        Key::ArrowUp if selected >= columns => selected - columns,
        Key::ArrowDown if selected + columns < count => selected + columns,
        _ => selected,
    }
}

fn emoji_tab(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    let has_recent = app
        .picker_recent
        .as_ref()
        .unwrap_or(&app.settings.recent_emoji)
        .iter()
        .any(|emoji| emoji::lookup(emoji).is_some());
    // WhatsApp Web places the monochrome line-icon category bar at the top,
    // right above the green-outlined search input and emoji grid.
    category_tabs(app, ui, palette, "emoji-grid", "Recent", has_recent);
    let width = ui.available_width();
    let grid_height = ui.available_height().max(0.0);
    ui.allocate_ui_with_layout(
        vec2(width, grid_height),
        Layout::top_down(Align::Min),
        |ui| {
            if let Some(emoji) =
                emoji_grid(app, ui, palette, "emoji-search", "emoji-grid", "Recent")
            {
                app.actions.push(Action::InsertEmoji(emoji));
            }
        },
    );
}

fn reaction_picker(app: &mut App, ctx: &egui::Context) {
    let Some((chat, message)) = app.reaction_target.clone() else {
        return;
    };
    let palette = app.palette;
    let screen = ctx.content_rect();
    let menu = if app.reaction_beside_menu {
        ctx.data(|data| {
            data.get_temp::<Rect>(conversation::bubble_id(&chat, &message).with("menu-rect"))
        })
        .or(app.reaction_anchor)
    } else {
        app.reaction_anchor
    };
    let width = menu.map_or(WIDTH, |menu| {
        (screen.right() - menu.right() - 32.0).clamp(260.0, WIDTH)
    });
    let outer_width = width + f32::from(FRAME_MARGIN) * 2.0;
    let outer_height = HEIGHT + f32::from(FRAME_MARGIN) * 2.0;
    let pos = if let Some(menu) = menu
        && menu.right() + outer_width + 16.0 <= screen.right()
    {
        pos2(
            menu.right() + 8.0,
            menu.top()
                .min((screen.bottom() - outer_height - 8.0).max(screen.top() + 8.0)),
        )
    } else {
        place_picker(screen, menu, outer_width, outer_height)
    };
    let preview = app
        .conversations
        .get(&chat)
        .and_then(|conversation| conversation.message(&message))
        .map(|message| {
            (
                app.display_name(&message.sender),
                message.content.summary_in(app.locale),
            )
        });
    let area = egui::Area::new(reaction_area_id())
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            // Picker chrome stays LTR even in RTL chats, matching WhatsApp.
            ui.allocate_ui_with_layout(
                vec2(outer_width, outer_height),
                Layout::top_down(Align::Min),
                |ui| {
                    Frame::new()
                        .fill(palette.overlay)
                        .stroke(Stroke::new(1.0, palette.outline))
                        .corner_radius(CornerRadius::same(16))
                        .inner_margin(Margin::same(FRAME_MARGIN))
                        .shadow(palette.float_shadow())
                        .show(ui, |ui| {
                            ui.set_width(width);
                            ui.set_height(HEIGHT);
                            ui.spacing_mut().item_spacing.y = 6.0;
                            ui.horizontal(|ui| {
                                theme::text(
                                    ui,
                                    gettext(app.locale, "React to message"),
                                    theme::semibold(13.0),
                                    palette.text,
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if theme::icon_button(
                                        ui,
                                        Icon::X,
                                        14.0,
                                        palette.secondary,
                                        palette.text,
                                        &gettext(app.locale, "Close reactions"),
                                    )
                                    .clicked()
                                    {
                                        app.actions.push(Action::ClosePicker);
                                    }
                                });
                            });
                            if let Some((name, summary)) = &preview {
                                let line = widgets::line(
                                    ui,
                                    &format!("{name}: {summary}"),
                                    theme::regular(12.0),
                                    palette.secondary,
                                    width,
                                    1,
                                );
                                let (rect, _) = ui.allocate_exact_size(
                                    vec2(width, line.size().y),
                                    Sense::hover(),
                                );
                                line.paint(ui, rect.min, palette.secondary);
                            }
                            let has_recent = app
                                .settings
                                .reaction_emoji
                                .iter()
                                .any(|(emoji, _)| emoji::lookup(emoji).is_some());
                            category_tabs(
                                app,
                                ui,
                                &palette,
                                "reaction-emoji-grid",
                                "Frequently Used",
                                has_recent,
                            );
                            let body_height = ui.available_height().max(0.0);
                            ui.allocate_ui_with_layout(
                                vec2(width, body_height),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    if let Some(emoji) = emoji_grid(
                                        app,
                                        ui,
                                        &palette,
                                        "reaction-emoji-search",
                                        "reaction-emoji-grid",
                                        "Frequently Used",
                                    ) {
                                        let current = app
                                            .conversations
                                            .get(&chat)
                                            .and_then(|conversation| conversation.message(&message))
                                            .and_then(conversation::own_reaction);
                                        app.actions.push(Action::React {
                                            chat: chat.clone(),
                                            message: message.clone(),
                                            emoji: conversation::reaction_choice(current, &emoji),
                                        });
                                    }
                                },
                            );
                        });
                },
            );
        });
    let rect = area.response.rect;
    ctx.data_mut(|data| data.insert_temp(egui::Id::new("reaction-picker-rect"), rect));
    let clicked_outside = ctx.input(|input| {
        input.pointer.any_pressed()
            && input.pointer.interact_pos().is_some_and(|pos| {
                !rect.contains(pos) && !menu.is_some_and(|menu| menu.contains(pos))
            })
    });
    if clicked_outside {
        app.actions.push(Action::ClosePicker);
    }
}

fn category_icon(group: Option<emojis::Group>) -> Icon {
    match group {
        None => Icon::Clock,
        Some(emojis::Group::SmileysAndEmotion) => Icon::Smile,
        Some(emojis::Group::PeopleAndBody) => Icon::CatPeople,
        Some(emojis::Group::AnimalsAndNature) => Icon::CatNature,
        Some(emojis::Group::FoodAndDrink) => Icon::CatFood,
        Some(emojis::Group::TravelAndPlaces) => Icon::CatTravel,
        Some(emojis::Group::Activities) => Icon::CatActivity,
        Some(emojis::Group::Objects) => Icon::CatObjects,
        Some(emojis::Group::Symbols) => Icon::CatSymbols,
        Some(emojis::Group::Flags) => Icon::CatFlags,
    }
}

fn category_tabs(
    app: &mut App,
    ui: &mut egui::Ui,
    palette: &Palette,
    grid_salt: &str,
    recent_label: &'static str,
    has_recent: bool,
) {
    let tabs: Vec<_> = category_entries(has_recent, recent_label).collect();
    let default = tabs.first().map(|(_, _, label)| *label);
    let current = visible_category(ui, grid_salt, &app.picker_search)
        .filter(|label| tabs.iter().any(|&(_, _, tab)| tab == *label));
    let bar_h = 36.0;
    let total_w = ui.available_width();
    let cell = (total_w / tabs.len().max(1) as f32).clamp(24.0, 48.0);
    let bar_resp = ui.allocate_ui_with_layout(
        vec2(total_w, bar_h),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let extra = (ui.available_width() - cell * tabs.len() as f32).max(0.0) / 2.0;
            ui.add_space(extra);
            for &(group, _, label) in &tabs {
                let selected = current == Some(label)
                    || (current.is_none()
                        && app.picker_search.is_empty()
                        && Some(label) == default);
                let (rect, response) = ui.allocate_exact_size(vec2(cell, bar_h), Sense::click());
                if ui.is_rect_visible(rect) {
                    let hover_t =
                        crate::motion::hover(ui.ctx(), response.id.with("hover"), response.hovered());
                    if hover_t > 0.001 && !selected {
                        ui.painter().circle_filled(
                            rect.center(),
                            15.0,
                            palette.surface_hover.gamma_multiply(hover_t),
                        );
                    }
                    let tint = if selected {
                        palette.text
                    } else {
                        theme::blend(palette.secondary, palette.text, hover_t)
                    };
                    theme::paint_icon(ui, category_icon(group), rect, 19.0, tint);
                    if selected {
                        let bar = Rect::from_min_max(
                            pos2(rect.left() + 8.0, rect.bottom() - 3.0),
                            pos2(rect.right() - 8.0, rect.bottom()),
                        );
                        ui.painter().rect_filled(bar, 1.5, palette.wa_brand());
                    }
                }
                if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(label)
                    .clicked()
                {
                    app.picker_search.clear();
                    app.emoji_selected = 0;
                    app.emoji_jump = Some(label);
                }
            }
        },
    );
    let bottom_y = bar_resp.response.rect.bottom();
    ui.painter().hline(
        bar_resp.response.rect.x_range(),
        bottom_y,
        Stroke::new(1.0, palette.outline),
    );
}

fn visible_category(ui: &egui::Ui, scroll_salt: &str, query: &str) -> Option<&'static str> {
    if !query.trim().is_empty() {
        return None;
    }
    ui.ctx()
        .data(|data| {
            data.get_temp::<Option<&'static str>>(egui::Id::new(("emoji-visible", scroll_salt)))
        })
        .flatten()
}

fn emoji_grid(
    app: &mut App,
    ui: &mut egui::Ui,
    palette: &Palette,
    search_id: &'static str,
    scroll_salt: &'static str,
    recent_label: &'static str,
) -> Option<String> {
    let newly_opened = app.picker_focus;
    let search_active =
        app.picker_focus || ui.memory(|memory| memory.has_focus(egui::Id::new(search_id)));
    let movement = search_active
        .then(|| {
            [
                Key::ArrowLeft,
                Key::ArrowRight,
                Key::ArrowUp,
                Key::ArrowDown,
            ]
            .into_iter()
            .find(|key| take_plain_key(ui, *key))
        })
        .flatten();
    let submit = search_active && take_plain_key(ui, Key::Enter);
    let mut search = app.picker_search.clone();
    let search_hint = gettext(app.locale, "Search emoji");
    let response = search_box(ui, palette, search_id, &mut search, &search_hint);
    let query_changed = search != app.picker_search;
    if query_changed {
        app.picker_search = search;
        app.emoji_selected = 0;
    }
    if app.picker_focus {
        app.picker_focus = false;
        response.request_focus();
    }
    // Reserve scrollbar space and fill the remaining width with whole columns.
    let width = ui.available_width() - 6.0;
    let columns = ((width / CELL).floor() as usize).max(1);
    let cell = width / columns as f32;
    let frequent: Vec<_> = app
        .settings
        .reaction_emoji
        .iter()
        .map(|(emoji, _)| emoji.clone())
        .collect();
    let recent = if app.reaction_target.is_some() {
        &frequent
    } else {
        app.picker_recent
            .as_ref()
            .unwrap_or(&app.settings.recent_emoji)
    };
    let rows = rows_for(&app.picker_search, recent, columns, recent_label);
    let emoji_count = rows
        .iter()
        .map(|row| match row {
            Row::Header(_) => 0,
            Row::Emoji { values, .. } => values.len(),
        })
        .sum();
    if let Some(key) = movement {
        app.emoji_selected = move_emoji_selection(app.emoji_selected, emoji_count, columns, key);
    } else if emoji_count == 0 {
        app.emoji_selected = 0;
    } else {
        app.emoji_selected = app.emoji_selected.min(emoji_count - 1);
    }
    let row_height = CELL;
    let mut picked = (submit && emoji_count > 0).then(|| {
        rows.iter()
            .filter_map(|row| match row {
                Row::Header(_) => None,
                Row::Emoji { values, .. } => Some(values.as_slice()),
            })
            .flatten()
            .nth(app.emoji_selected)
            .copied()
            .expect("emoji selection is in range")
            .to_owned()
    });
    // `show_rows` must use the same zero spacing as the grid.
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    let scroll_id = ui.make_persistent_id(scroll_salt);
    let mut grid = egui::ScrollArea::vertical()
        .id_salt(scroll_salt)
        .auto_shrink([false, false]);
    let jump = resolve_jump(app.emoji_jump.take(), &rows);
    if let Some(label) = jump
        && let Some(row) = header_row(&rows, label)
    {
        grid = grid.vertical_scroll_offset(row as f32 * row_height);
    } else if newly_opened || query_changed {
        grid = grid.vertical_scroll_offset(0.0);
    } else if movement.is_some()
        && let Some(row) = rows.iter().position(|row| match row {
            Row::Header(_) => false,
            Row::Emoji { first, values } => {
                (*first..*first + values.len()).contains(&app.emoji_selected)
            }
        })
    {
        let current =
            egui::scroll_area::State::load(ui.ctx(), scroll_id).map_or(0.0, |state| state.offset.y);
        let visible = ui.available_height();
        let top = row as f32 * row_height;
        let bottom = top + row_height;
        let target = if top < current {
            top
        } else if bottom > current + visible {
            bottom - visible
        } else {
            current
        };
        grid = grid.vertical_scroll_offset(target.max(0.0));
    }
    let offset =
        egui::scroll_area::State::load(ui.ctx(), scroll_id).map_or(0.0, |state| state.offset.y);
    let visible_index = (offset / row_height).floor() as usize;
    let visible_label = rows
        .iter()
        .take(visible_index.saturating_add(1).min(rows.len()))
        .rev()
        .find_map(|row| match row {
            Row::Header(label) => Some(*label),
            Row::Emoji { .. } => None,
        });
    ui.ctx().data_mut(|data| {
        data.insert_temp(egui::Id::new(("emoji-visible", scroll_salt)), visible_label);
    });
    grid.show_rows(ui, row_height, rows.len(), |ui, range| {
        for row in &rows[range] {
            match row {
                Row::Header(label) => {
                    let (rect, _) = ui.allocate_exact_size(
                        vec2(ui.available_width(), row_height),
                        Sense::hover(),
                    );
                    ui.painter().text(
                        pos2(rect.left() + 4.0, rect.bottom() - 8.0),
                        Align2::LEFT_BOTTOM,
                        *label,
                        theme::semibold(12.5),
                        palette.secondary,
                    );
                }
                Row::Emoji { first, values } => {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        for (offset, emoji) in values.iter().enumerate() {
                            let selected = *first + offset == app.emoji_selected;
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(cell, row_height), Sense::click());
                            if ui.is_rect_visible(rect) {
                                if selected {
                                    ui.painter().rect_filled(
                                        rect.shrink(2.0),
                                        6.0,
                                        palette.accent.gamma_multiply(0.22),
                                    );
                                    ui.painter().rect_stroke(
                                        rect.shrink(2.0),
                                        6.0,
                                        Stroke::new(1.0, palette.accent),
                                        egui::StrokeKind::Inside,
                                    );
                                } else if response.hovered() {
                                    ui.painter().rect_filled(
                                        rect.shrink(2.0),
                                        6.0,
                                        palette.surface_hover,
                                    );
                                }
                                let line = widgets::line(
                                    ui,
                                    emoji,
                                    theme::regular(24.0),
                                    palette.text,
                                    cell,
                                    1,
                                );
                                line.paint(ui, rect.center() - line.size() / 2.0, palette.text);
                            }
                            if response
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                app.emoji_selected = *first + offset;
                                picked = Some((*emoji).to_owned());
                            }
                        }
                    });
                }
            }
        }
    });
    picked
}

mod stickers;
use stickers::*;
pub use stickers::{first_tile_id, shelf_tab_id, sticker_preview_grid};
pub(crate) use stickers::moves;

#[cfg(test)]
mod tests;
