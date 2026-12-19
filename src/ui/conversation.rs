//! The open chat: its header, the messages, and the composer.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use egui::{
    Align, Align2, Color32, CornerRadius, Frame, Key, KeyboardShortcut, Layout, Margin, Modifiers,
    Rect, Sense, Stroke, Vec2, pos2, vec2,
};

use crate::animation;
use crate::app::{App, Conversation, JumpHighlight, KeyScroll, LinkPreviewState, RowHeight};
use crate::geo::Spot;
use crate::markup;
use crate::model::{
    Action, Chat, ChatActivity, ChatId, Content, Delivery, Dialog, LinkPreview, Media, MediaState,
    Message, PickerTab, Scroll,
};
use crate::theme::{self, Icon, Palette};
use crate::wallpaper;

use super::focus::{self, Stop, TabStop};
use super::{
    attachment_preview, blocking, calls, caption_room, composer_rect_id, glass, keys, list_nav,
    macos_title_strip, narrow, overlay, polls, rail, titlebar_drag, widgets,
};

mod bubble_parts;
mod bubbles;
mod composer;
mod content;
mod header;
mod interactive;
mod media_cards;
mod menus;
mod transcript;
mod uploads;

use bubble_parts::*;
use bubbles::*;
use composer::*;
use content::*;
use header::*;
use interactive::*;
use media_cards::*;
use menus::*;
use transcript::*;
use uploads::*;

pub use bubbles::{
    bubble_id, edge_scroll, message_row_id, messages_list_id, reaction_affordance_rect,
    speed_button_id, speed_chip_id,
};
pub(crate) use bubbles::{
    callable, open_reaction_picker_action, selected_text, SelectionLeash,
};
pub use bubble_parts::footer_id;
pub(crate) use bubble_parts::{display_delivery, own_reaction, reaction_choice};
pub use composer::{composer_id, composer_pill_id, composer_text_id, scroll_metrics_id};
pub(crate) use composer::{link_preview_strip_id, reply_strip_id, suggestion_list_id};
pub use content::album_tile_id;
pub(crate) use header::{back_button_id, header_rect_id, header_row_id};
pub(crate) use interactive::thumbnail_uri;
pub(crate) use media_cards::{sticker_audio_key, video_controls, HEADER_ROW, VideoControls};
pub(crate) use menus::{
    can_reply, copy_key_action, delete_for_everyone_action, delete_for_me_action,
    forward_action, list_menu, menu_width, quote_jump_action, quote_key_action, revoke_blocker,
    revoke_refusal_said, Marks, MenuOrigin, RevokeBlocker,
};
pub use transcript::{row_of, row_starts};
pub(crate) use uploads::STRIP_GAP;


/// Group-message avatar size.
pub(super) const SENDER_AVATAR: f32 = 28.0;
pub(super) const BODY_SIZE: f32 = widgets::MESSAGE_TEXT_SIZE;
/// Extra space above the first message of a run from one side. With the
/// list's 3 points between rows, runs stand 8 points apart and a run's
/// bubbles 3, Messages' own spacing on the Mac
/// (`CKUIBehaviorMac.balloonNonContiguousSpace` and
/// `balloonContiguousSpace`).
pub(super) const RUN_GAP: f32 = 5.0;
/// How much of the transcript's width a bubble may take in the Messages
/// style (`CKUIBehaviorMac.balloonMaxWidthPercent`), and in WhatsApp's.
pub(super) const MESSAGES_WIDTH_SHARE: f32 = 0.65;
pub(super) const WHATSAPP_WIDTH_SHARE: f32 = 0.72;
/// The transcript's side margin in the Messages style: Messages' 11 points
/// (`CKUIBehaviorMac.minTranscriptMarginInsets`) plus the 5 points beside
/// each balloon's body that its tail curls into, at WhatsappBro's text size.
pub(super) const MESSAGES_SIDE_MARGIN: i8 = 17;
/// Room around a Messages bubble's contents: Messages' 12 points beside its
/// text and 7 above and below (`CKUIBehaviorMac.textBalloonPillContentInsets`)
/// at WhatsappBro's text size, 13.4 and 7.8, rounded.
pub(super) const MESSAGES_BUBBLE_MARGIN: Margin = Margin {
    left: 10,
    right: 10,
    top: 6,
    bottom: 6,
};
/// The side of a selecting row's check box, and the column that holds it.
pub(super) const SELECT_BOX: f32 = 18.0;
pub(super) const SELECT_GUTTER: f32 = SELECT_BOX + 14.0;
/// Footer label on an outgoing message that failed to send.
pub(super) const NOT_SENT: &str = "Not sent";
pub(super) const NOT_SENT_HINT: &str =
    "This message could not be sent, and WhatsappBro will not retry it. Send it again yourself.";

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let Some(chat) = app.current_chat().cloned() else {
        super::banner(app, ui);
        super::voice_bar::show(app, ui);
        empty(app, ui);
        return;
    };
    if reviewing_attachments(app, &chat) {
        ui.painter()
            .rect_filled(ui.available_rect_before_wrap(), 0.0, app.palette.surface);
        let header = header(app, ui, &chat);
        super::banner(app, ui);
        super::voice_bar::show(app, ui);
        pin_banner(app, ui, &chat);
        let review = attachment_review(app, ui, &chat);
        composer(app, ui, &chat, review);
        super::attachment_preview::show(app, ui);
        ui.painter().rect_filled(
            Rect::from_min_max(
                pos2(header.left(), header.bottom() - 1.0),
                pos2(header.right(), header.bottom()),
            ),
            0.0,
            app.palette.outline,
        );
        return;
    }

    wallpaper::paint(ui, &app.wallpaper());
    let full_rect = ui.available_rect_before_wrap();
    let had_focus_composer = app.focus_composer;

    // Floating macOS frosted-glass header in its own Order::Middle Area so its
    // layer bounds match the header strip only (never the transcript below)
    // while compositing over scrolling messages.
    let header_area_id = ui.id().with("chat-header-area");
    let bar = egui::Area::new(header_area_id)
        .order(egui::Order::Middle)
        .movable(false)
        .sense(Sense::hover())
        .fixed_pos(full_rect.left_top())
        .constrain(false)
        .show(ui.ctx(), |ui| {
            ui.set_width(full_rect.width());
            let glass_slot = ui.painter().add(egui::Shape::Noop);
            let tint_slot = ui.painter().add(egui::Shape::Noop);
            let line_slot = ui.painter().add(egui::Shape::Noop);
            ui.set_min_width(full_rect.width());
            header_frame(app, ui, &chat);
            super::banner_floating(app, ui);
            super::voice_bar::show(app, ui);
            pin_banner(app, ui, &chat);
            let bar = ui
                .min_rect()
                .with_min_x(full_rect.left())
                .with_max_x(full_rect.right());
            if bar.is_positive() {
                ui.painter().set(glass_slot, super::glass::shape(bar, 20.0));
                let mut mesh = egui::Mesh::default();
                let top_col = app
                    .palette
                    .chat
                    .gamma_multiply(if app.palette.dark { 0.80 } else { 0.84 });
                let bot_col = app
                    .palette
                    .chat
                    .gamma_multiply(if app.palette.dark { 0.14 } else { 0.22 });
                mesh.colored_vertex(bar.left_top(), top_col);
                mesh.colored_vertex(bar.right_top(), top_col);
                mesh.colored_vertex(bar.right_bottom(), bot_col);
                mesh.colored_vertex(bar.left_bottom(), bot_col);
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                ui.painter().set(tint_slot, egui::Shape::mesh(mesh));
                ui.painter().set(line_slot, egui::Shape::Noop);
            }
            bar
        })
        .inner;

    // Floating macOS frosted-glass composer in its own Order::Middle Area so its
    // layer bounds fit strictly over the bottom composer while consuming
    // focus/shortcuts before `messages()` runs.
    let comp_area_id = ui.id().with("chat-composer-area");
    let comp_h_id = comp_area_id.with("height");
    let prev_comp_h = ui
        .ctx()
        .data(|data| data.get_temp::<f32>(comp_h_id))
        .unwrap_or(54.0);
    let comp_pos = pos2(
        full_rect.left(),
        (full_rect.bottom() - prev_comp_h).max(full_rect.top()),
    );
    let composer_rect = egui::Area::new(comp_area_id)
        .order(egui::Order::Middle)
        .movable(false)
        .sense(Sense::hover())
        .fixed_pos(comp_pos)
        .constrain(false)
        .show(ui.ctx(), |ui| {
            ui.set_width(full_rect.width());
            ui.set_min_width(full_rect.width());
            composer_floating(app, ui, &chat)
        })
        .inner;
    let measured_comp_h = composer_rect.height();
    ui.ctx()
        .data_mut(|data| data.insert_temp(comp_h_id, measured_comp_h));
    if (measured_comp_h - prev_comp_h).abs() > 0.5 {
        if had_focus_composer {
            app.focus_composer = true;
        }
        ui.ctx().request_discard("composer area height changed");
    }

    let under_top = (bar.bottom() - full_rect.top()).max(0.0);
    let under_bottom = (full_rect.bottom() - composer_rect.top()).max(0.0);
    let uncovered = full_rect
        .with_min_y((full_rect.top() + under_top).min(full_rect.bottom()))
        .with_max_y((full_rect.bottom() - under_bottom).max(full_rect.top() + under_top));
    ui.ctx()
        .data_mut(|data| data.insert_temp(transcript_band_id(), uncovered));
    ui.ctx()
        .data_mut(|data| data.remove::<(egui::Id, f32)>(transcript_scroll_id()));

    ui.scope_builder(egui::UiBuilder::new().max_rect(full_rect), |ui| {
        messages(app, ui, &chat, under_top, under_bottom);
    });

    if let Some((scroll_id, content_height)) = ui
        .ctx()
        .data(|data| data.get_temp::<(egui::Id, f32)>(transcript_scroll_id()))
    {
        widgets::floating_scrollbar(ui, &app.palette, scroll_id, uncovered, content_height);
    }

    if !super::narrow(ui.ctx()) && !app.palette.vibrant() {
        ui.painter().rect_filled(
            Rect::from_min_max(
                pos2(full_rect.left(), full_rect.top()),
                pos2(full_rect.left() + 1.0, full_rect.bottom()),
            ),
            0.0,
            app.palette.outline,
        );
    }
}

/// Height of the pinned-message line under the header. It is one line
/// whatever the number of pins, as on WhatsApp: it shows one pin at a time.
pub(super) const PIN_ROW_HEIGHT: f32 = 44.0;
/// Gap between the banner edge and the pin count bar, and the icon's own box.
pub(super) const PIN_ROW_INSET: f32 = 12.0;
pub(super) const PIN_ICON: f32 = 16.0;
/// The bar at the line's left edge: one segment per pin, the shown one lit.
pub(super) const PIN_BAR_WIDTH: f32 = 3.0;
pub(super) const PIN_BAR_GAP: f32 = 2.0;

/// Which pin the line shows: the one it showed last, or the newest pin when
/// that one is gone. `rows` is newest first.
pub(super) fn shown_pin(rows: &[crate::archive::Pinned], cursor: Option<&str>) -> usize {
    cursor
        .and_then(|id| rows.iter().position(|row| row.id == id))
        .unwrap_or(0)
}

/// The pin a click leaves on the line: the next older one, back to the
/// newest after the oldest, so repeated clicks walk every pin.
pub(super) fn next_pin(rows: usize, shown: usize) -> usize {
    if rows == 0 { 0 } else { (shown + 1) % rows }
}

/// Where each segment of the pin count bar goes, top to bottom, for `count`
/// pins in a bar `height` tall. The newest pin is the bottom segment, as on
/// WhatsApp.
pub(super) fn pin_bar_segments(top: f32, height: f32, count: usize) -> Vec<(f32, f32)> {
    let count = count.max(1);
    let gaps = PIN_BAR_GAP * (count - 1) as f32;
    let segment = ((height - gaps) / count as f32).max(1.0);
    (0..count)
        .map(|index| {
            let start = top + (segment + PIN_BAR_GAP) * index as f32;
            (start, start + segment)
        })
        .collect()
}

/// The chat's pinned messages under its header, one line like WhatsApp's: it
/// shows one pin, the newest first, with the message's own words cut off with
/// an ellipsis when they do not fit. Clicking it opens that message and moves
/// the line on to the next pin, so repeated clicks walk the chat's pins. A bar
/// at its left has a segment per pin and lights the one shown.
pub(super) fn pin_banner(app: &mut App, ui: &mut egui::Ui, chat: &Chat) {
    let now = crate::util::now();
    if let Some(wait) = app.chat_pins.get(&chat.id).and_then(|rows| {
        rows.iter()
            .filter(|row| row.expires_at > now)
            .map(|row| row.expires_at)
            .min()
    }) {
        let left = wait.saturating_sub(now).clamp(0, 86_400) as u64;
        ui.ctx()
            .request_repaint_after(Duration::from_secs(left.saturating_add(1)));
    }
    let rows = live_pins(
        app.chat_pins.get(&chat.id).map_or(&[][..], Vec::as_slice),
        now,
    );
    if rows.is_empty() {
        return;
    }
    // Which pin is shown is the view's own state, kept per chat.
    let cursor_id = pin_cursor_id(&chat.id);
    let cursor = ui.ctx().data(|data| data.get_temp::<String>(cursor_id));
    let shown = shown_pin(&rows, cursor.as_deref());
    let row = &rows[shown];
    let palette = app.palette;
    let (bar, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), PIN_ROW_HEIGHT), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter().rect_filled(
        bar,
        0.0,
        if response.hovered() {
            palette.surface_hover
        } else {
            palette.panel
        },
    );
    // Newest pin at the bottom, so the bar fills upward as pins are added.
    let segments = pin_bar_segments(bar.top() + 8.0, bar.height() - 16.0, rows.len());
    let left = bar.left() + PIN_ROW_INSET;
    for (index, (top, bottom)) in segments.iter().enumerate() {
        let pin = rows.len() - 1 - index;
        let colour = if pin == shown {
            palette.accent
        } else {
            palette.dim
        };
        ui.painter().rect_filled(
            Rect::from_x_y_ranges(left..=left + PIN_BAR_WIDTH, *top..=*bottom),
            PIN_BAR_WIDTH / 2.0,
            colour,
        );
    }
    let icon_left = left + PIN_BAR_WIDTH + 10.0;
    let icon = Rect::from_center_size(
        pos2(icon_left + PIN_ICON / 2.0, bar.center().y),
        Vec2::splat(PIN_ICON),
    );
    theme::paint_icon(ui, Icon::Pin, icon, 14.0, palette.accent);
    let text_left = icon_left + PIN_ICON + 8.0;
    let text_width = (bar.right() - PIN_ROW_INSET - text_left).max(1.0);
    let label = widgets::line(
        ui,
        &crate::markup::plain(&app.resolve_mention_tokens(&row.text), &[]),
        theme::regular(13.0),
        palette.text,
        text_width,
        1,
    );
    label.paint(
        ui,
        pos2(text_left, bar.center().y - label.size().y / 2.0),
        palette.text,
    );
    theme::reveal_focus(&response);
    let described = crate::i18n::gettext(app.locale, "Pinned message {index} of {count}: {text}")
        .replace("{index}", &(shown + 1).to_string())
        .replace("{count}", &rows.len().to_string())
        .replace("{text}", &row.text);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &described)
    });
    if response.clicked() {
        app.actions.push(Action::OpenMessage {
            chat: chat.id.clone(),
            message: row.id.clone(),
        });
        let next = rows[next_pin(rows.len(), shown)].id.clone();
        ui.ctx().data_mut(|data| data.insert_temp(cursor_id, next));
    }
}

/// Where the pin line keeps the id of the pin it shows, per chat.
pub(super) fn pin_cursor_id(chat: &str) -> egui::Id {
    egui::Id::new(("pin-cursor", chat))
}

pub(super) fn empty(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let rect = ui.max_rect();
    let center = rect.center() - vec2(0.0, 30.0);
    theme::mark(ui, center - vec2(0.0, 62.0), 76.0);
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        "WhatsappBro",
        theme::bold(24.0),
        palette.text,
    );
    ui.painter().text(
        center + vec2(0.0, 30.0),
        Align2::CENTER_CENTER,
        if app.chats.is_empty() {
            crate::i18n::gettext(app.locale, "Your chats appear on the left as they load.")
        } else {
            crate::i18n::gettext(app.locale, "Select a chat on the left.")
        },
        theme::regular(14.0),
        palette.secondary,
    );
}

/// How wide the round glass under each of a vibrant header's buttons is.

pub(crate) fn recording_wave_id() -> egui::Id {
    egui::Id::new("recording-wave")
}

/// A selecting row's check box: an outline, or ticked in the accent.
pub(super) fn select_box(ui: &egui::Ui, palette: &Palette, rect: Rect, checked: bool) {
    if checked {
        ui.painter().rect_filled(rect, 4.0, palette.accent);
        theme::paint_icon(ui, Icon::Check, rect, 14.0, palette.on_accent);
    } else {
        ui.painter().rect_stroke(
            rect,
            4.0,
            Stroke::new(1.5, palette.secondary),
            egui::StrokeKind::Inside,
        );
    }
}

/// Replaces the composer while messages are selected.
pub(super) fn selection_bar(app: &mut App, ui: &mut egui::Ui, chat: &str, selected: &[String]) {
    let palette = app.palette;
    let locale = app.locale;
    ui.horizontal(|ui| {
        if theme::icon_button(
            ui,
            Icon::X,
            18.0,
            palette.secondary,
            palette.text,
            &crate::i18n::gettext(locale, "Cancel selection"),
        )
        .clicked()
            || ui.input(|input| input.key_pressed(Key::Escape))
        {
            app.actions.push(Action::CancelSelection);
        }
        let count = crate::i18n::ngettext(
            locale,
            "{count} selected",
            "{count} selected",
            selected.len() as u32,
        )
        .replace("{count}", &selected.len().to_string());
        theme::text(ui, &count, theme::medium(14.5), palette.text);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // The selection stays open with nothing in it, as its check
            // boxes do; there is nothing to forward until one is ticked.
            let forward = ui
                .add_enabled_ui(!selected.is_empty(), |ui| {
                    theme::pill_button(
                        ui,
                        &palette,
                        &crate::i18n::gettext(locale, "Forward…"),
                        true,
                    )
                })
                .inner;
            if forward.clicked() {
                app.actions.push(Action::ShowDialog(Dialog::Forward {
                    chat: chat.to_owned(),
                    messages: selected.to_vec(),
                }));
            }
            let delete = ui
                .add_enabled_ui(!selected.is_empty(), |ui| {
                    theme::pill_button(
                        ui,
                        &palette,
                        &crate::i18n::gettext(locale, "Delete…"),
                        false,
                    )
                })
                .inner;
            // Demo/test: hold this menu open for a screenshot.
            #[cfg(any(test, feature = "demo"))]
            if app.open_selection_delete_menu {
                egui::Popup::open_id(ui.ctx(), delete.id.with("popup"));
            }
            let can_revoke = app.conversations.get(chat).is_some_and(|conversation| {
                selection_can_revoke(&conversation.messages, selected, crate::util::now())
            });
            let labels = [
                crate::i18n::gettext(app.locale, "Delete for everyone"),
                crate::i18n::gettext(app.locale, "Delete for me"),
            ];
            let width = widgets::menu_width(ui, &[&*labels[0], &*labels[1]], true);
            let mut actions = Vec::new();
            egui::Popup::menu(&delete)
                .width(width)
                .frame(widgets::menu_frame(&palette))
                .show(|ui| {
                    selection_delete_items(
                        ui,
                        &palette,
                        app.locale,
                        chat,
                        can_revoke,
                        selected,
                        &mut actions,
                    );
                });
            app.actions.extend(actions);
        });
    });
}

/// The file name to suggest when saving an attachment: the sender's name for
/// documents, the cached file's name otherwise. Path separators are dropped so
/// a crafted name cannot point the dialog somewhere else.
pub(super) fn attachment_name(content: &Content, path: &Path) -> String {
    let name = match content {
        Content::Document { file_name, .. } if !file_name.trim().is_empty() => file_name.clone(),
        _ => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "attachment".to_owned()),
    };
    name.replace(['/', '\\'], "_")
}

/// Whether a conversation has visible content. Used by tests.
#[allow(dead_code)]
pub fn has_messages(conversation: &Conversation) -> bool {
    !conversation.messages.is_empty()
}

#[allow(dead_code)]
pub(super) fn status_label(status: Delivery) -> &'static str {
    match status {
        Delivery::None => "",
        Delivery::Pending => "sending",
        Delivery::Sent => "sent",
        Delivery::Delivered => "delivered",
        Delivery::Read => "read",
        Delivery::Played => "played",
        Delivery::Failed => "failed",
    }
}

#[allow(dead_code)]
pub(super) fn chat_of(chat: &ChatId) -> &str {
    chat
}

/// A photo's view-once choice stays beside its caption and Send, with the
/// same dashed-circle mark as on the phone. Its state is exposed to readers
/// and keyboard users as a checkbox, even though it is drawn as an icon.
pub(super) fn view_once_button(app: &App, ui: &mut egui::Ui) -> egui::Response {
    let palette = app.palette;
    let selected = app.pending_view_once;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(COMPOSER_CONTROL), Sense::click());
    theme::reveal_focus(&response);
    theme::focus_outline(ui, response.id, rect, COMPOSER_CONTROL / 2.0);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            selected,
            crate::i18n::gettext(app.locale, "View once"),
        )
    });
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() || response.has_focus();
        let fill = if selected {
            if hovered {
                palette.accent_hover
            } else {
                palette.accent
            }
        } else if hovered {
            palette.surface_hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter()
            .circle_filled(rect.center(), COMPOSER_CONTROL / 2.0, fill);
        let color = if selected {
            palette.on_accent
        } else {
            palette.secondary
        };
        theme::paint_icon(ui, Icon::ViewOnce, rect, 24.0, color);
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(crate::i18n::gettext(
            app.locale,
            "The recipient can open this photo only once, on their phone.",
        ))
}

#[cfg(test)]
mod tests;
