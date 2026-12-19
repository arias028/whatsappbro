use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use egui::{
    Align, Align2, Color32, CornerRadius, Frame, Key, KeyboardShortcut, Layout, Margin, Modifiers,
    Rect, Sense, Stroke, Vec2, pos2, vec2,
};

use super::*;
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

use super::super::focus::{self, Stop, TabStop};
use super::super::widgets;
use super::bubbles::bubble_id;
use super::bubble_parts::{CARD_WIDTH, LOCATION_CARD_WIDTH};
use super::transcript::{interact_visible, View};

pub(super) fn interactive_enabled(
    view: &View<'_>,
    message: &Message,
    button: &crate::model::InteractiveButton,
) -> bool {
    use crate::model::InteractiveAction;
    button.url.is_some()
        || match &button.action {
            InteractiveAction::Copy(_) => true,
            InteractiveAction::Reply | InteractiveAction::Select(_) => {
                view.connected
                    && view.chat.can_send()
                    && !message.from_me
                    && !message.edited
                    && !view
                        .interactive_pending
                        .contains(&(message.chat.clone(), message.id.clone()))
            }
            InteractiveAction::Unavailable => false,
        }
}

/// Why [`interactive_enabled`] refuses a button.
pub(super) fn interactive_reason(
    view: &View<'_>,
    message: &Message,
    button: &crate::model::InteractiveButton,
) -> ButtonBlocker {
    use crate::model::InteractiveAction;
    let sends = matches!(
        button.action,
        InteractiveAction::Reply | InteractiveAction::Select(_)
    );
    if sends
        && view
            .interactive_pending
            .contains(&(message.chat.clone(), message.id.clone()))
    {
        ButtonBlocker::Sending
    } else if sends && !view.connected {
        ButtonBlocker::Offline
    } else if sends && !view.chat.can_send() {
        ButtonBlocker::ReadOnly
    } else if sends && message.from_me {
        ButtonBlocker::OwnMessage
    } else {
        ButtonBlocker::Elsewhere
    }
}

/// Why a card's button is unavailable. Each reason has its hover text and,
/// in its own match arm, its translated words for a screen reader, so a new
/// reason cannot go unspoken or untranslated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ButtonBlocker {
    Sending,
    Offline,
    ReadOnly,
    OwnMessage,
    Elsewhere,
}

impl ButtonBlocker {
    #[cfg(test)]
    pub(super) const ALL: [Self; 5] = [
        Self::Sending,
        Self::Offline,
        Self::ReadOnly,
        Self::OwnMessage,
        Self::Elsewhere,
    ];

    /// As the bubble's hover text shows it.
    pub(super) fn shown(self) -> &'static str {
        match self {
            Self::Sending => "Sending reply…",
            Self::Offline => "Connect to WhatsApp to reply",
            Self::ReadOnly => "This conversation is read-only",
            Self::OwnMessage => "Reply options are for the recipient",
            Self::Elsewhere => "Open this option in WhatsApp Web or on your phone",
        }
    }

    /// As the keyboard menu speaks it, translated.
    pub(super) fn said(self, locale: crate::i18n::Locale) -> String {
        use crate::i18n::gettext;
        match self {
            Self::Sending => gettext(locale, "Sending reply…"),
            Self::Offline => gettext(locale, "Connect to WhatsApp to reply"),
            Self::ReadOnly => gettext(locale, "This conversation is read-only"),
            Self::OwnMessage => gettext(locale, "Reply options are for the recipient"),
            Self::Elsewhere => gettext(locale, "Open this option in WhatsApp Web or on your phone"),
        }
        .into_owned()
    }
}

/// What using an interactive button does, for a click and for the message
/// menu alike. `None` for a button with nothing to do here.
pub(super) fn interactive_action(
    message: &Message,
    index: usize,
    button: &crate::model::InteractiveButton,
) -> Option<Action> {
    use crate::model::InteractiveAction;
    if let Some(url) = &button.url {
        return Some(Action::OpenUrl(url.clone()));
    }
    match &button.action {
        InteractiveAction::Reply => Some(Action::ReplyInteractive {
            chat: message.chat.clone(),
            message: message.id.clone(),
            button: index,
            choice: None,
        }),
        InteractiveAction::Copy(code) => Some(Action::CopyText(code.clone())),
        InteractiveAction::Select(_) => {
            Some(Action::ShowDialog(crate::model::Dialog::InteractiveList {
                chat: message.chat.clone(),
                message: message.id.clone(),
                button: index,
            }))
        }
        InteractiveAction::Unavailable => None,
    }
}

/// Full-width action rows below the message timestamp, matching business cards.
/// Show only executable actions as active, with the same keyboard path as clicks.
pub(super) fn interactive_buttons(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    card: &crate::model::InteractiveCard,
    width: f32,
    actions: &mut Vec<Action>,
) {
    use crate::model::InteractiveAction;
    let palette = &view.palette;
    let spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.0;
    for (index, button) in card.buttons.iter().enumerate() {
        let enabled = interactive_enabled(view, message, button);
        // Muted/link colours target incoming surfaces; outgoing tinted bubbles
        // need the main foreground to keep small labels readable in both themes.
        let color = if message.from_me {
            palette.text
        } else if enabled {
            palette.link
        } else {
            palette.secondary
        };
        let icon = if button.url.is_some() {
            Some(Icon::ExternalLink)
        } else {
            match button.action {
                InteractiveAction::Reply => None,
                InteractiveAction::Select(_) => Some(Icon::ListChecks),
                InteractiveAction::Copy(_) => Some(Icon::Copy),
                InteractiveAction::Unavailable => Some(Icon::Smartphone),
            }
        };
        let line = widgets::line(
            ui,
            &button.label,
            theme::medium(14.0),
            color,
            (width - 48.0).max(1.0),
            2,
        );
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, _) = ui.allocate_exact_size(
            vec2(width, (line.size().y + 22.0).max(44.0)),
            Sense::hover(),
        );
        // Action rows belong to the card itself, including its side padding.
        // The final row follows the bubble's bottom corners and margin.
        let last = index + 1 == card.buttons.len() && !card.needs_phone;
        let row_rect = Rect::from_min_max(
            rect.min - vec2(10.0, 0.0),
            rect.max + vec2(10.0, if last { 5.0 } else { 0.0 }),
        );
        let corners = CornerRadius {
            sw: if last { 10 } else { 0 },
            se: if last { 10 } else { 0 },
            ..CornerRadius::ZERO
        };
        let response = interact_visible(
            ui,
            row_rect,
            bubble_id(&message.chat, &message.id).with(("interactive-action", index)),
            sense,
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &button.label)
        });
        theme::reveal_focus(&response);
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                bubble_id(&message.chat, &message.id).with(("interactive-button", index)),
                row_rect,
            )
        });
        if ui.is_rect_visible(rect) {
            if enabled && (response.hovered() || response.has_focus()) {
                ui.painter().rect_filled(
                    row_rect,
                    corners,
                    palette
                        .text
                        .gamma_multiply(if response.is_pointer_button_down_on() {
                            0.08
                        } else {
                            0.04
                        }),
                );
            }
            ui.painter().hline(
                row_rect.x_range(),
                rect.top(),
                Stroke::new(1.0, palette.secondary.gamma_multiply(0.2)),
            );
            if response.has_focus() {
                ui.painter().rect_stroke(
                    rect.shrink(2.0),
                    4.0,
                    Stroke::new(1.0, palette.link),
                    egui::StrokeKind::Inside,
                );
            }
            let inset = if icon.is_some() { 22.0 } else { 0.0 };
            let content_width = line.size().x + inset;
            let left = rect.center().x - content_width / 2.0;
            if let Some(icon) = icon {
                theme::paint_icon(
                    ui,
                    icon,
                    Rect::from_center_size(
                        egui::pos2(left + 7.0, rect.center().y),
                        Vec2::splat(14.0),
                    ),
                    14.0,
                    color,
                );
            }
            line.paint(
                ui,
                egui::pos2(left + inset, rect.center().y - line.size().y / 2.0),
                color,
            );
        }
        if !enabled {
            let reason = interactive_reason(view, message, button).shown();
            response.on_hover_text(format!("{}\n{reason}", button.label));
        } else if let Some(url) = &button.url {
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("{}\n{url}", button.label))
                .clicked()
                && let Some(action) = interactive_action(message, index, button)
            {
                actions.push(action);
            }
        } else {
            let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            let response = match &button.action {
                InteractiveAction::Reply => response.on_hover_text(
                    crate::i18n::gettext(view.locale, "Send reply: {label}")
                        .replace("{label}", &button.label),
                ),
                InteractiveAction::Copy(_) => {
                    response.on_hover_text(crate::i18n::gettext(view.locale, "Copy code"))
                }
                InteractiveAction::Select(_) | InteractiveAction::Unavailable => response,
            };
            if response.clicked()
                && let Some(action) = interactive_action(message, index, button)
            {
                actions.push(action);
            }
        }
    }
    if card.needs_phone {
        ui.add_space(6.0);
        widgets::rich_text(
            ui,
            "More content in WhatsApp Web or on your phone",
            theme::regular(12.0),
            palette.secondary,
        );
    }
    ui.spacing_mut().item_spacing.y = spacing;
}

/// Draws formatted message text. `reserve` leaves footer space on the last
/// line. `span` sets a minimum left-aligned row width for text below cards.
#[allow(clippy::too_many_arguments)]
pub(super) fn rich_body(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    text: &str,
    width: f32,
    reserve: Option<f32>,
    span: Option<f32>,
    actions: &mut Vec<Action>,
) -> Option<Rect> {
    let palette = view.palette;
    let mentions = mentions_of(view, message);
    let style = markup::Style {
        size: BODY_SIZE,
        color: palette.text,
        secondary: palette.secondary,
        link: palette.link,
        mention: palette.accent,
    };
    let laid = markup::layout(ui, text, &mentions, &style, width);
    let rtl = crate::bidi::message_rtl(text);
    let last_row = laid.galley.rows.last().map_or(0.0, |row| row.row.size.x);
    // Right-aligned text ends at the block's edge. Like official WhatsApp,
    // only a single line keeps the time beside it; otherwise it gets a row.
    let single = laid.galley.rows.len() == 1 && span.is_none();
    let inline = reserve.filter(|reserve| last_row + 8.0 + reserve <= width && (!rtl || single));
    let size = laid.galley.size();
    let mut allocation = match inline {
        Some(reserve) => vec2(size.x.max(last_row + 8.0 + reserve), size.y),
        None => size,
    };
    if let Some(span) = span {
        // Span the card width and keep the text left-aligned in own bubbles.
        allocation.x = allocation.x.max(span);
    }
    // Register the body for transcript formatting when copying across messages.
    if let Some(copy_rows) = view.copy_rows {
        copy_rows
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(transcript_row(
                view,
                message,
                laid.galley.text().to_owned(),
                laid.placements().to_vec(),
            ));
    }
    // Click links and drag to select text.
    // Text selection and web links do not need a sequential Tab stop.
    // The surrounding transcript remains available to accessibility readers.
    let (_, rect) = ui.allocate_space(allocation);
    // egui matches selection endpoints to widgets by id every frame and drops
    // the selection when one is missed. A positional auto id shifts whenever
    // a sibling allocates differently (virtualized rows), killing the
    // selection mid-drag; an explicit id keeps the anchor alive.
    let id = bubble_id(&view.chat.id, &message.id);
    // Starting a browser-style sweep on a plain text message should work from
    // anywhere in its bubble, including the footer and generous side padding.
    // Captioned media keeps the narrower expansion so this response cannot
    // cover the picture or another control inside the same bubble.
    let selection_rect = ui
        .ctx()
        .data(|data| data.get_temp::<Rect>(id.with("rect")))
        .map(|bubble| {
            // Virtualized rows can move between frames. Align the cached bubble
            // to this frame's body before expanding its input target, so it
            // cannot cover a neighboring message after a layout change.
            let bubble = ui
                .ctx()
                .data(|data| data.get_temp::<Rect>(id.with("body")))
                .map(|previous| {
                    let mut bubble = bubble.translate(rect.min - previous.min);
                    bubble.max += rect.size() - previous.size();
                    bubble
                })
                .unwrap_or(bubble);
            if matches!(message.content, Content::Text { .. }) {
                let mut target = bubble.union(rect);
                // Quote and preview cards have their own click actions and
                // were registered before the text. Keep their current-frame
                // rectangles outside this later, enlarged input target.
                for kind in ["quote", "preview"] {
                    let present = if kind == "quote" {
                        message.quoted.is_some()
                    } else {
                        matches!(
                            message.content,
                            Content::Text {
                                preview: Some(_),
                                ..
                            }
                        )
                    };
                    if !present {
                        continue;
                    }
                    if let Some(card) = ui.ctx().data(|data| data.get_temp::<Rect>(id.with(kind))) {
                        target.min.y = target.min.y.max(card.bottom());
                    }
                }
                // A group sender's name, drawn above the text this frame,
                // opens their info on a click: keep it outside as well.
                if let Some(name) = ui
                    .ctx()
                    .data(|data| data.get_temp::<Rect>(id.with("sender")))
                {
                    target.min.y = target.min.y.max(name.bottom());
                }
                target
            } else {
                rect.expand2(vec2(10.0, 6.0)).intersect(bubble).union(rect)
            }
        })
        .unwrap_or(rect);
    let response = interact_visible(
        ui,
        selection_rect,
        id.with("body-text"),
        Sense::CLICK | Sense::DRAG,
    );
    // The expanded target owns pointer input in the padding. Preserve the
    // bubble gestures that lived there before, while double-clicks on actual
    // text still select a word.
    let padding = response
        .interact_pointer_pos()
        .is_some_and(|pointer| !rect.contains(pointer));
    if padding {
        reply_on_double_click(&response, message, actions);
        if response.clicked() && !response.double_clicked() {
            let modifiers = ui.input(|input| input.modifiers);
            if view.selecting {
                actions.push(if modifiers.shift {
                    Action::SelectRange(message.id.clone())
                } else {
                    Action::ToggleSelected(message.id.clone())
                });
            } else if modifiers.command {
                actions.push(Action::SelectMessage(message.id.clone()));
            }
        }
    }
    // Store the body rect for selection tests.
    ui.ctx().data_mut(|data| {
        data.insert_temp(id.with("body"), rect);
    });
    // Keep off-screen selected bodies registered so scrolling does not lose
    // the selection anchor or omit copied text.
    let visible = ui.is_rect_visible(rect);
    let selection_alive = ui.input(|input| input.pointer.primary_down())
        || ui
            .ctx()
            .plugin_opt::<egui::text_selection::LabelSelectionState>()
            .is_some_and(|plugin| plugin.lock().has_selection());
    let origin = if rtl && inline.is_none() {
        pos2(rect.right() - size.x, rect.top())
    } else {
        rect.min
    };
    if visible || selection_alive {
        markup::paint_selectable(ui, &laid, &response, origin, palette.text, visible);
    }
    let message_number = crate::i18n::gettext(view.locale, "Message");
    let copy_number = crate::i18n::gettext(view.locale, "Copy number");
    let menu_labels = [message_number.as_ref(), copy_number.as_ref()];
    for (range, url) in &laid.links {
        let Some(phone) = url.strip_prefix("tel:") else {
            continue;
        };
        let number = phone.strip_prefix('+').unwrap_or(phone);
        let copy_text: String = laid
            .galley
            .text()
            .chars()
            .skip(range.start)
            .take(range.len())
            .collect();
        for (row, bounds) in crate::bidi::char_bounds_by_row(&laid.galley, range.start, range.end) {
            let link = interact_visible(
                ui,
                bounds.translate(origin.to_vec2()).expand(2.0),
                bubble_id(&view.chat.id, &message.id).with((
                    "phone-link",
                    range.start,
                    range.end,
                    row,
                )),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
            link.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), number)
            });
            theme::reveal_focus(&link);
            let link = focus::phone_link(link);
            egui::Popup::menu(&link)
                .id(link.id.with("popup"))
                .width(widgets::menu_width(ui, &menu_labels, true))
                .frame(widgets::menu_frame(&view.palette))
                .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
                .show(|ui| {
                    #[cfg(test)]
                    let message_rect =
                        Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 28.0));
                    let message_clicked =
                        widgets::menu_item(ui, &view.palette, None, message_number.as_ref());
                    #[cfg(test)]
                    ui.ctx().data_mut(|data| {
                        data.insert_temp(link.id.with("test-message-action"), message_rect);
                    });
                    if message_clicked {
                        actions.push(Action::NewContact {
                            phone: number.to_owned(),
                            first: String::new(),
                            last: String::new(),
                            to_phone: None,
                        });
                    }
                    #[cfg(test)]
                    let copy_rect =
                        Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 28.0));
                    let copy_clicked = widgets::menu_item(
                        ui,
                        &view.palette,
                        Some(Icon::Copy),
                        copy_number.as_ref(),
                    );
                    #[cfg(test)]
                    ui.ctx().data_mut(|data| {
                        data.insert_temp(link.id.with("test-copy-action"), copy_rect);
                    });
                    if copy_clicked {
                        actions.push(Action::CopyText(copy_text.clone()));
                    }
                });
        }
    }
    if !laid.links.is_empty()
        && let Some(pos) = response.hover_pos()
        && laid
            .galley
            .rows
            .iter()
            .any(|row| Rect::from_min_size(origin + row.pos.to_vec2(), row.row.size).contains(pos))
    {
        let cursor = laid.galley.cursor_from_pos(pos - origin);
        if let Some(url) = laid.link_at(cursor.index.0) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if !url.starts_with("tel:") && response.clicked() {
                actions.push(Action::OpenUrl(url.to_owned()));
            }
        }
    }
    inline.map(|reserve| {
        Rect::from_min_max(
            pos2(rect.right() - reserve, rect.bottom() - 15.0),
            rect.right_bottom(),
        )
    })
}

/// Link preview with image, title, and description.
pub(super) fn preview_card(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    preview: &LinkPreview,
    width: f32,
    actions: &mut Vec<Action>,
) {
    let palette = view.palette;
    let thumbnail = message
        .thumbnail
        .as_deref()
        .map(|bytes| (message.chat.as_str(), message.id.as_str(), bytes));
    let response = Frame::new()
        .fill(palette.window.gamma_multiply(0.35))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            // Include margins in the settled card width.
            let card_width = (width - 16.0).max(0.0);
            ui.set_width(card_width);
            preview_layout(ui, &palette, preview, thumbnail, card_width);
        })
        .response;
    ui.ctx().data_mut(|data| {
        data.insert_temp(
            bubble_id(&view.chat.id, &message.id).with("preview"),
            response.rect,
        );
    });
    let response = interact_visible(
        ui,
        response.rect,
        ui.id().with(("preview", &message.id)),
        Sense::click(),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        actions.push(Action::OpenUrl(preview.url.clone()));
    }
}

/// The inside of a link preview card, a bubble's or the composer's: a
/// 64-point thumbnail (from `thumbnail`'s chat, image id and JPEG), then the
/// title, up to two lines of description and the domain, `card_width` wide.
/// Returns where it was laid out.
pub(super) fn preview_layout(
    ui: &mut egui::Ui,
    palette: &Palette,
    preview: &LinkPreview,
    thumbnail: Option<(&str, &str, &[u8])>,
    card_width: f32,
) -> Rect {
    let domain = preview
        .url
        .split("://")
        .nth(1)
        .unwrap_or(&preview.url)
        .split('/')
        .next()
        .unwrap_or_default()
        .to_owned();
    // Limit text to the space beside the thumbnail and keep it
    // left-aligned in own bubbles.
    let column = (card_width - if thumbnail.is_some() { 72.0 } else { 0.0 }).max(0.0);
    ui.allocate_ui_with_layout(vec2(card_width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(card_width);
        ui.horizontal(|ui| {
            if let Some((chat, id, bytes)) = thumbnail {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                // Off-screen cards are laid out too; only a visible
                // one keeps its thumbnail resident.
                if ui.is_rect_visible(rect) {
                    let uri = thumbnail_uri(ui.ctx(), chat, id, bytes);
                    egui::Image::new(uri)
                        .fit_to_exact_size(rect.size())
                        .corner_radius(4.0)
                        .paint_at(ui, rect);
                }
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.set_width(column);
                if let Some(title) = &preview.title {
                    widgets::rich_text(ui, title, theme::semibold(13.5), palette.text);
                }
                if let Some(description) = &preview.description {
                    let line = widgets::line(
                        ui,
                        description,
                        theme::regular(12.5),
                        palette.secondary,
                        ui.available_width(),
                        2,
                    );
                    let (rect, _) = ui.allocate_exact_size(line.size(), Sense::hover());
                    line.paint(ui, rect.min, palette.secondary);
                }
                theme::text(ui, &domain, theme::regular(12.0), palette.dim);
            });
        });
    })
    .response
    .rect
}

/// A location as a card: the map preview WhatsApp sent across the top, then
/// a pinned title, an optional detail line, and a link to open the spot.
#[expect(clippy::too_many_arguments)]
pub(super) fn location_card(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    preview_key: &str,
    title: &str,
    detail: Option<String>,
    note: Option<String>,
    (latitude, longitude): (f64, f64),
    actions: &mut Vec<Action>,
) {
    let palette = view.palette;
    // A bounded, left-aligned layout: own bubbles inherit right-to-left flow,
    // which would otherwise stretch the card and make its width oscillate.
    let card = ui.available_width().min(LOCATION_CARD_WIDTH);
    ui.allocate_ui_with_layout(vec2(card, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(card);
        ui.spacing_mut().item_spacing.y = 2.0;
        // The preview already marks the spot. Crop the square preview to the
        // card's shape.
        if let Some(bytes) = message.thumbnail.as_deref()
            && !bytes.is_empty()
        {
            let uri = thumbnail_uri(ui.ctx(), &message.chat, preview_key, bytes);
            let height = (card * 0.56).round();
            let crop = (1.0 - height / card) / 2.0;
            ui.add(
                egui::Image::new(uri)
                    .maintain_aspect_ratio(false)
                    .uv(Rect::from_min_max(pos2(0.0, crop), pos2(1.0, 1.0 - crop)))
                    .fit_to_exact_size(Vec2::new(card, height))
                    .corner_radius(8.0),
            );
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            theme::icon(ui, Icon::MapPin, 16.0, palette.accent);
            widgets::rich_text(ui, title, theme::medium(14.0), palette.text);
        });
        if let Some(detail) = detail {
            widgets::rich_text(ui, &detail, theme::regular(12.5), palette.secondary);
        }
        if let Some(note) = note {
            widgets::rich_text(ui, &note, theme::regular(12.5), palette.secondary);
        }
        if theme::link(
            ui,
            crate::i18n::gettext(view.locale, "Open in a map").as_ref(),
            theme::regular(12.5),
            palette.link,
        )
        .clicked()
        {
            let spot = Spot {
                latitude,
                longitude,
            };
            actions.push(Action::OpenUrl(crate::geo::map_url(spot)));
        }
    });
}

pub fn thumbnail_uri(ctx: &egui::Context, chat: &str, id: &str, bytes: &[u8]) -> String {
    let uri = format!(
        "bytes://thumb-{}-{}",
        chat.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>(),
        id
    );
    crate::image_cache::include(ctx, &uri, bytes);
    uri
}
