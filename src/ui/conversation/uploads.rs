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
use super::media_cards::{fit_picture, frame_size, paint_document_page_icon, PICTURE_WIDTH};
use super::bubble_parts::footer_width;

pub const STRIP_GAP: f32 = 3.0;

/// Leaves [`STRIP_GAP`] below a strip, the layout's own spacing included.
pub(super) fn strip_gap(ui: &mut egui::Ui) {
    ui.add_space(STRIP_GAP - ui.spacing().item_spacing.y);
}

/// Corner radius of the strips above the composer and of its suggestion
/// lists: rounder than a bubble, closer to the composer's own ends.
pub(super) const STRIP_RADIUS: u8 = 16;

/// The frame of a strip above the composer (reply, edit, unsent voice).
/// Like the composer it takes the incoming bubble's colour, which in the
/// light theme is white on the chat rather than the grey interface surface.
/// Its content starts 14 points in, so a reply's accent bar lines up with
/// the composer's plus below it.
pub(super) fn strip_frame(palette: &Palette) -> Frame {
    Frame::new()
        .fill(palette.bubble_in)
        .corner_radius(CornerRadius::same(STRIP_RADIUS))
        .inner_margin(Margin {
            left: 14,
            right: 10,
            top: 6,
            bottom: 6,
        })
}

/// The emoji and @mention suggestion lists, raised above the composer like
/// the strips, with the same fill and corners.
pub(super) fn suggestion_frame(palette: &Palette) -> Frame {
    Frame::new()
        .fill(palette.bubble_in)
        .corner_radius(CornerRadius::same(STRIP_RADIUS))
        .inner_margin(Margin::same(SUGGESTION_INSET))
}

/// Space between a suggestion list's edge and its rows.
pub(super) const SUGGESTION_INSET: i8 = 4;
/// A suggestion row's corners, concentric with the list's.
pub(super) const SUGGESTION_ROW_RADIUS: f32 = (STRIP_RADIUS as i8 - SUGGESTION_INSET) as f32;

pub(super) fn unsent_voice_strip(app: &mut App, ui: &mut egui::Ui, samples: usize) {
    let palette = app.palette;
    let seconds = (samples as f64 / f64::from(crate::voice::RATE))
        .round()
        .max(1.0) as u32;
    let label = crate::i18n::gettext(app.locale, "Voice message ({duration}) not sent")
        .replace("{duration}", &crate::util::duration(seconds));
    let discard = crate::i18n::gettext(app.locale, "Discard voice message");
    widgets::raised(ui, &palette, strip_frame(&palette), |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            theme::icon(ui, Icon::Mic, 16.0, palette.danger);
            theme::text(ui, &label, theme::semibold(12.5), palette.danger);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = theme::icon_button(
                    ui,
                    Icon::X,
                    16.0,
                    palette.secondary,
                    palette.text,
                    discard.as_ref(),
                );
                #[cfg(test)]
                ui.ctx().data_mut(|data| {
                    data.insert_temp(egui::Id::new("unsent-voice-discard"), button.rect)
                });
                if button.clicked() {
                    app.actions.push(Action::DiscardUnsentVoice);
                }
            });
        });
    });
    strip_gap(ui);
}

/// Draws every outgoing file/media upload currently in flight directly inside
/// the chat transcript as an outgoing bubble with a circular upload loader.
pub(super) fn uploading_bubbles(
    ui: &mut egui::Ui,
    view: &View<'_>,
    uploads: &[&crate::model::Upload],
    previous: Option<&Message>,
    selecting: bool,
    actions: &mut Vec<Action>,
) {
    if uploads.is_empty() {
        return;
    }
    let palette = view.palette.on_bubble(true);
    let share = if palette.bubbles == theme::BubbleStyle::Messages {
        MESSAGES_WIDTH_SHARE
    } else {
        WHATSAPP_WIDTH_SHARE
    };
    let max_width = (ui.available_width() * share).clamp(0.0, 560.0);
    let last_idx = uploads.len() - 1;
    let gutter = if selecting { SELECT_GUTTER } else { 0.0 };

    for (index, upload) in uploads.iter().enumerate() {
        let same_side_prev = if index == 0 {
            previous.is_some_and(|prev| {
                prev.from_me
                    && crate::util::day_key(prev.timestamp)
                        == crate::util::day_key(upload.timestamp)
            })
        } else {
            true
        };
        if index == 0 && previous.is_some() && !same_side_prev {
            ui.add_space(RUN_GAP);
        }
        let tailed = index == last_idx;
        let is_media = matches!(
            upload.kind,
            Some(crate::model::UploadKind::Image { .. } | crate::model::UploadKind::Video { .. })
        );
        let (fade, pop) = bubble_send_pop(
            ui.ctx(),
            egui::Id::new(("upload-bubble-pop", upload.id)),
            true,
        );
        let alpha = fade;
        ui.horizontal_top(|ui| {
            if gutter > 0.0 {
                ui.add_space(gutter);
            }
            ui.with_layout(Layout::top_down(Align::Max), |ui| {
                let backdrop = ui.painter().add(egui::Shape::Noop);
                let tail = tailed.then_some(widgets::Side::Right);
                let margin = if is_media {
                    Margin::ZERO
                } else {
                    MESSAGES_BUBBLE_MARGIN
                };
                let inner = ui
                    .scope(|ui| {
                        if alpha < 0.999 {
                            ui.multiply_opacity(alpha);
                        }
                        Frame::new().inner_margin(margin).show(ui, |ui| {
                            ui.set_max_width(max_width);
                            ui.spacing_mut().item_spacing.y = if is_media { 0.0 } else { 4.0 };
                            let cap = if is_media {
                                max_width.min(ui.available_width()).max(0.0)
                            } else {
                                (max_width - MESSAGES_BUBBLE_MARGIN.sum().x)
                                    .min(ui.available_width())
                                    .max(0.0)
                            };
                            draw_upload_bubble_body(ui, view, &palette, upload, cap, actions);
                        })
                    })
                    .inner;
                if ui.is_rect_visible(inner.response.rect) {
                    let pop_rect = pop_bubble_rect(inner.response.rect, true, pop);
                    let upload_edges = match &upload.kind {
                        Some(crate::model::UploadKind::Image {
                            path: Some(path), ..
                        }) if upload.caption.as_ref().is_none_or(|c| c.is_empty()) => {
                            image_edge_colors(ui.ctx(), path)
                        }
                        _ => None,
                    };
                    let shape = if let Some(edges) = upload_edges {
                        widgets::media_bubble_shape(
                            pop_rect,
                            None,
                            [
                                edges.top_left,
                                edges.top_right,
                                edges.bottom_left,
                                edges.bottom_right,
                            ],
                            tail,
                            ui.ctx().pixels_per_point(),
                        )
                    } else {
                        widgets::bubble_shape(
                            &palette,
                            pop_rect,
                            palette.bubble_out,
                            tail,
                            ui.ctx().pixels_per_point(),
                            ui.clip_rect().y_range(),
                        )
                    };
                    ui.painter().set(backdrop, shape);
                }
                ui.ctx().data_mut(|data| {
                    data.insert_temp(
                        egui::Id::new(("upload-strip", upload.id)),
                        inner.response.rect,
                    );
                });
            });
        });
    }
    crate::motion::request_frame(ui.ctx());
}

pub(super) fn draw_upload_bubble_body(
    ui: &mut egui::Ui,
    view: &View<'_>,
    palette: &Palette,
    upload: &crate::model::Upload,
    cap: f32,
    actions: &mut Vec<Action>,
) {
    let fraction = (upload.percent > 0).then(|| f32::from(upload.percent) / 100.0);
    let cancel_tip = crate::i18n::gettext(view.locale, "Cancel sending {name}").replace(
        "{name}",
        if upload.name.is_empty() {
            "Photo"
        } else {
            &upload.name
        },
    );
    let timestamp = if upload.timestamp > 0 {
        upload.timestamp
    } else {
        view.now
    };

    match &upload.kind {
        Some(crate::model::UploadKind::Image {
            path,
            preview,
            width,
            height,
        }) => {
            let limit = cap.min(PICTURE_WIDTH);
            let (w, h) = match (width, height) {
                (Some(w), Some(h)) if *w > 0 && *h > 0 => (*w as f32, *h as f32),
                _ => (4.0, 3.0),
            };
            let size = fit_picture(w, h, limit, PICTURE_HEIGHT);
            let has_caption = upload.caption.as_ref().is_some_and(|c| !c.is_empty());
            let r = widgets::MESSAGES_BUBBLE_RADIUS;
            let corners = CornerRadius {
                nw: r,
                ne: r,
                sw: if has_caption { 0 } else { r },
                se: if has_caption { 0 } else { r },
            };
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            if ui.is_rect_visible(rect) {
                let mut painted = false;
                if let Some(path) = path {
                    let image = widgets::file_image(ui, path);
                    if matches!(
                        image.load_for_size(ui.ctx(), vec2(limit, PICTURE_HEIGHT)),
                        Ok(egui::load::TexturePoll::Ready { .. })
                    ) {
                        image
                            .fit_to_exact_size(size)
                            .corner_radius(corners)
                            .paint_at(ui, rect);
                        painted = true;
                    }
                } else if let Some(bytes) = preview {
                    let uri = thumbnail_uri(
                        ui.ctx(),
                        &upload.chat,
                        &format!("upload-{}", upload.id),
                        bytes,
                    );
                    egui::Image::new(uri)
                        .fit_to_exact_size(size)
                        .corner_radius(corners)
                        .paint_at(ui, rect);
                    painted = true;
                }
                if !painted {
                    ui.painter().rect_filled(rect, corners, palette.surface);
                }
                paint_upload_media_overlay(
                    ui,
                    palette,
                    upload,
                    rect,
                    corners,
                    fraction,
                    None,
                    &cancel_tip,
                    actions,
                );
                if !has_caption {
                    paint_upload_over_picture_footer(ui, palette, timestamp, rect);
                }
            }
            if let Some(caption) = upload.caption.as_deref().filter(|c| !c.is_empty()) {
                draw_upload_caption_and_footer(ui, view, palette, caption, timestamp, rect.width());
            }
        }
        Some(crate::model::UploadKind::Video {
            path,
            width,
            height,
            seconds,
            gif,
            size: file_size,
        }) => {
            let limit = cap.min(PICTURE_WIDTH);
            let (w, h) = match (width, height) {
                (Some(w), Some(h)) if *w > 0 && *h > 0 => (*w as f32, *h as f32),
                _ => (16.0, 9.0),
            };
            let size = fit_picture(w, h, limit, PICTURE_HEIGHT.min(limit * 1.3));
            let has_caption = upload.caption.as_ref().is_some_and(|c| !c.is_empty());
            let r = widgets::MESSAGES_BUBBLE_RADIUS;
            let corners = CornerRadius {
                nw: r,
                ne: r,
                sw: if has_caption { 0 } else { r },
                se: if has_caption { 0 } else { r },
            };
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            if ui.is_rect_visible(rect) {
                ui.painter().rect_filled(rect, corners, Color32::BLACK);
                if let animation::Frame::Ready(texture) = animation::frame(ui, path, rect, false) {
                    paint_texture(
                        ui,
                        fit_within(texture.size_vec2(), rect),
                        texture.id(),
                        Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        corners,
                    );
                }
                let mut badge = Vec::new();
                if *gif {
                    badge.push("GIF".to_owned());
                }
                if let Some(secs) = seconds {
                    badge.push(crate::util::duration(*secs));
                }
                badge.push(crate::util::bytes(*file_size));
                paint_upload_media_overlay(
                    ui,
                    palette,
                    upload,
                    rect,
                    corners,
                    fraction,
                    Some(&badge.join(" · ")),
                    &cancel_tip,
                    actions,
                );
                if !has_caption {
                    paint_upload_over_picture_footer(ui, palette, timestamp, rect);
                }
            }
            if let Some(caption) = upload.caption.as_deref().filter(|c| !c.is_empty()) {
                draw_upload_caption_and_footer(ui, view, palette, caption, timestamp, rect.width());
            }
        }
        Some(crate::model::UploadKind::Document {
            file_name, size, ..
        }) => {
            draw_upload_document_card(
                ui,
                view,
                palette,
                upload,
                file_name,
                Some(*size),
                fraction,
                &cancel_tip,
                cap,
                actions,
            );
            if let Some(caption) = upload.caption.as_deref().filter(|c| !c.is_empty()) {
                draw_upload_plain_caption(ui, view, palette, caption, cap);
            }
            paint_upload_bottom_footer(ui, palette, timestamp, cap);
        }
        None => {
            let name = if upload.name.is_empty() {
                crate::i18n::gettext(view.locale, "Photo").into_owned()
            } else {
                upload.name.clone()
            };
            draw_upload_document_card(
                ui,
                view,
                palette,
                upload,
                &name,
                None,
                fraction,
                &cancel_tip,
                cap,
                actions,
            );
            if let Some(caption) = upload.caption.as_deref().filter(|c| !c.is_empty()) {
                draw_upload_plain_caption(ui, view, palette, caption, cap);
            }
            paint_upload_bottom_footer(ui, palette, timestamp, cap);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_upload_media_overlay(
    ui: &mut egui::Ui,
    _palette: &Palette,
    upload: &crate::model::Upload,
    rect: Rect,
    corners: CornerRadius,
    fraction: Option<f32>,
    prefix_chip: Option<&str>,
    cancel_tip: &str,
    actions: &mut Vec<Action>,
) {
    ui.painter()
        .rect_filled(rect, corners, Color32::from_black_alpha(85));
    let disc = Rect::from_center_size(rect.center(), Vec2::splat(48.0));
    ui.painter()
        .circle_filled(disc.center(), 24.0, Color32::from_black_alpha(150));
    theme::paint_progress(ui, disc, 22.0, fraction, Color32::WHITE);
    theme::paint_icon(ui, Icon::X, disc, 14.0, Color32::WHITE);
    let cancel_id = egui::Id::new(("upload-cancel", upload.id));
    let cancel_resp = ui
        .interact(disc, cancel_id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(cancel_tip);
    ui.ctx()
        .data_mut(|data| data.insert_temp(cancel_id, cancel_resp.rect));
    if cancel_resp.clicked() {
        actions.push(Action::CancelUpload(upload.id));
    }

    let status_text = match (prefix_chip, upload.percent) {
        (Some(prefix), p) if p > 0 => format!("{prefix} · {p}%"),
        (Some(prefix), _) => prefix.to_owned(),
        (None, p) if p > 0 => format!("{p}%"),
        (None, _) => "Sending…".to_owned(),
    };
    let galley = ui
        .painter()
        .layout_no_wrap(status_text, theme::medium(11.5), Color32::WHITE);
    let chip = Rect::from_min_size(
        pos2(rect.left() + 8.0, rect.bottom() - galley.size().y - 14.0),
        galley.size() + vec2(12.0, 6.0),
    );
    ui.painter()
        .rect_filled(chip, chip.height() / 2.0, Color32::from_black_alpha(140));
    ui.painter()
        .galley(chip.min + vec2(6.0, 3.0), galley, Color32::WHITE);
}

pub(super) fn paint_upload_over_picture_footer(
    ui: &mut egui::Ui,
    palette: &Palette,
    timestamp: i64,
    picture: Rect,
) {
    let font = theme::regular(11.0);
    let time = ui
        .painter()
        .layout_no_wrap(crate::util::clock(timestamp), font, Color32::WHITE);
    let width = time.size().x + 19.0;
    let row = Rect::from_min_max(
        pos2(
            picture.right() - OVER_PICTURE_INSET.x - width,
            picture.bottom() - OVER_PICTURE_INSET.y - 15.0,
        ),
        picture.right_bottom() - OVER_PICTURE_INSET,
    );
    let scrim = row.expand2(vec2(6.0, 2.0)).intersect(picture);
    ui.painter()
        .rect_filled(scrim, scrim.height() / 2.0, Color32::from_black_alpha(110));
    let ticks = Rect::from_center_size(pos2(row.right() - 7.5, row.center().y), Vec2::splat(15.0));
    widgets::ticks_in(ui, palette, ticks, Delivery::Pending, Color32::WHITE);
    ui.painter().galley(
        pos2(
            row.right() - 19.0 - time.size().x,
            row.center().y - time.size().y / 2.0,
        ),
        time,
        Color32::WHITE,
    );
}

pub(super) fn draw_upload_caption_and_footer(
    ui: &mut egui::Ui,
    view: &View<'_>,
    palette: &Palette,
    caption: &str,
    timestamp: i64,
    media_width: f32,
) {
    let wrap = (media_width - MESSAGES_BUBBLE_MARGIN.sum().x).max(0.0);
    Frame::new()
        .inner_margin(Margin {
            left: MESSAGES_BUBBLE_MARGIN.left,
            right: MESSAGES_BUBBLE_MARGIN.right,
            top: 5,
            bottom: MESSAGES_BUBBLE_MARGIN.bottom,
        })
        .show(ui, |ui| {
            draw_upload_plain_caption(ui, view, palette, caption, wrap);
            paint_upload_bottom_footer(ui, palette, timestamp, wrap);
        });
}

pub(super) fn draw_upload_plain_caption(
    ui: &mut egui::Ui,
    _view: &View<'_>,
    palette: &Palette,
    caption: &str,
    wrap: f32,
) {
    let style = markup::Style {
        size: BODY_SIZE,
        color: palette.text,
        secondary: palette.secondary,
        link: palette.link,
        mention: palette.accent,
    };
    let laid = markup::layout(ui, caption, &[], &style, wrap);
    let (rect, _) = ui.allocate_exact_size(
        vec2(wrap.max(laid.galley.size().x), laid.galley.size().y),
        Sense::hover(),
    );
    ui.painter().galley(rect.min, laid.galley, palette.text);
}

pub(super) fn paint_upload_bottom_footer(ui: &mut egui::Ui, palette: &Palette, timestamp: i64, width: f32) {
    let time = ui.painter().layout_no_wrap(
        crate::util::clock(timestamp),
        theme::regular(11.0),
        palette.secondary,
    );
    let row_w = width.max(time.size().x + 19.0);
    let (rect, _) = ui.allocate_exact_size(vec2(row_w, 15.0), Sense::hover());
    let ticks =
        Rect::from_center_size(pos2(rect.right() - 7.5, rect.center().y), Vec2::splat(15.0));
    widgets::ticks(ui, palette, ticks, Delivery::Pending);
    ui.painter().galley(
        pos2(
            rect.right() - 19.0 - time.size().x,
            rect.center().y - time.size().y / 2.0,
        ),
        time,
        palette.secondary,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_upload_document_card(
    ui: &mut egui::Ui,
    view: &View<'_>,
    palette: &Palette,
    upload: &crate::model::Upload,
    file_name: &str,
    size: Option<u64>,
    fraction: Option<f32>,
    cancel_tip: &str,
    width: f32,
    actions: &mut Vec<Action>,
) {
    let card_w = width.clamp(CARD_WIDTH.min(width), 360.0_f32.min(width));
    let card_fill = if palette.dark {
        Color32::from_black_alpha(72)
    } else {
        Color32::from_black_alpha(14)
    };
    let ext_badge = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.trim().to_ascii_uppercase())
        .filter(|e| !e.is_empty() && e.len() <= 4);
    let mut detail_parts = Vec::new();
    if let Some(bytes) = size {
        detail_parts.push(crate::util::bytes(bytes));
    }
    if let Some(ext) = &ext_badge {
        detail_parts.push(ext.to_ascii_lowercase());
    }
    let progress_text = match upload.seconds_left {
        Some(seconds) => format!(
            "{}% · {}",
            upload.percent,
            crate::i18n::gettext(view.locale, "{time} left")
                .replace("{time}", &crate::util::duration(seconds))
        ),
        None if upload.percent > 0 => format!("{}%", upload.percent),
        None => "Sending…".to_owned(),
    };
    detail_parts.push(progress_text);
    let detail = detail_parts.join(" · ");

    Frame::new()
        .fill(card_fill)
        .stroke(Stroke::new(1.0, palette.glass_border().color))
        .corner_radius(CornerRadius::same(11))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            let inner_w = (card_w - 24.0).max(0.0);
            ui.set_width(inner_w);
            let text_w = (inner_w - 44.0 - 74.0).max(0.0);
            let title_line =
                widgets::line(ui, file_name, theme::medium(14.0), palette.text, text_w, 2);
            let detail_line = widgets::line(
                ui,
                &detail,
                theme::regular(12.0),
                palette.secondary,
                text_w,
                1,
            );
            let row_h = (title_line.size().y + 3.0 + detail_line.size().y).max(40.0);
            ui.allocate_ui_with_layout(
                vec2(inner_w, row_h),
                Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (badge_rect, _) = ui.allocate_exact_size(vec2(32.0, 38.0), Sense::hover());
                    if ui.is_rect_visible(badge_rect) {
                        paint_document_page_icon(ui, palette, badge_rect, ext_badge.as_deref());
                    }
                    let (col_rect, _) = ui.allocate_exact_size(vec2(text_w, row_h), Sense::hover());
                    if ui.is_rect_visible(col_rect) {
                        let total_h = title_line.size().y + 3.0 + detail_line.size().y;
                        let top_y = col_rect.center().y - total_h / 2.0;
                        title_line.paint(ui, pos2(col_rect.left(), top_y), palette.text);
                        detail_line.paint(
                            ui,
                            pos2(col_rect.left(), top_y + title_line.size().y + 3.0),
                            palette.secondary,
                        );
                    }
                    theme::progress(ui, 18.0, fraction, palette.accent);
                    let cancel_btn = theme::icon_button(
                        ui,
                        Icon::X,
                        15.0,
                        palette.secondary,
                        palette.text,
                        cancel_tip,
                    );
                    ui.ctx().data_mut(|data| {
                        data.insert_temp(
                            egui::Id::new(("upload-cancel", upload.id)),
                            cancel_btn.rect,
                        );
                    });
                    if cancel_btn.clicked() {
                        actions.push(Action::CancelUpload(upload.id));
                    }
                },
            );
        });
}
