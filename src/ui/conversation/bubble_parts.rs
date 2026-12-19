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
use super::media_cards::{attachment, picture, video, video_controls, video_note, HEADER_ROW, PICTURE_WIDTH, STICKER_SIDE};
use super::transcript::{interact_visible, View};

pub(super) const CARD_WIDTH: f32 = 320.0;
pub(super) const CAROUSEL_CARD_WIDTH: f32 = 280.0;
/// Location cards: a map preview across the top, then the details.
pub(super) const LOCATION_CARD_WIDTH: f32 = 300.0;
pub(super) const CAROUSEL_GAP: f32 = 8.0;

/// Returns the shared card width, bounded by [`CARD_WIDTH`] and `cap`.
pub(super) fn settled_width(ui: &egui::Ui, view: &View<'_>, message: &Message, cap: f32) -> Option<f32> {
    if matches!(
        message.content,
        Content::Location { .. } | Content::LiveLocation { .. }
    ) {
        return Some(LOCATION_CARD_WIDTH.min(cap));
    }
    if let Content::Interactive {
        card: Some(card), ..
    } = &message.content
        && !card.carousel.is_empty()
    {
        // Keep short carousels, their heading and their timestamp together.
        // Wider strips still occupy the cap and scroll horizontally.
        let count = card.carousel.len();
        let cards = count as f32 * (CAROUSEL_CARD_WIDTH + 20.0);
        let gaps = count.saturating_sub(1) as f32 * CAROUSEL_GAP;
        return Some((cards + gaps).min(cap));
    }
    if let Content::Interactive {
        card: Some(card), ..
    } = &message.content
        && card.image.is_some()
    {
        return Some(CARD_WIDTH.min(cap));
    }
    if full_bleed_media(message) && message.quoted.is_some() {
        let max_w = PICTURE_WIDTH.min(cap);
        let media = match &message.content {
            Content::Image { media, .. } => Some(media),
            Content::Video { media, note, .. } if !note => Some(media),
            _ => None,
        };
        if let Some(media) = media {
            let drawn_w = ui
                .ctx()
                .data(|data| data.get_temp::<Rect>(bubble_id(&view.chat.id, &message.id).with("picture")))
                .map(|rect| rect.width())
                .filter(|&w| w > 1.0);
            let pic_w = drawn_w.unwrap_or_else(|| frame_size(media, None, max_w, PICTURE_HEIGHT).x);
            let text_w = natural_text_width(ui, view, message, max_w).unwrap_or(0.0);
            return Some(pic_w.max(text_w).clamp(180.0_f32.min(max_w), max_w));
        }
        return Some(max_w);
    }
    let card = message.quoted.is_some()
        || match &message.content {
            Content::Text { preview, .. } => preview.is_some(),
            Content::Document { .. } | Content::Audio { .. } | Content::Poll { .. } => true,
            Content::Interactive { card, .. } => card.is_some(),
            // Videos without a poster use the file-row layout, except the
            // round ones, which always draw as a circle.
            Content::Video { note, .. } => !note && message.thumbnail.is_none(),
            _ => false,
        };
    card.then(|| {
        let floor = CARD_WIDTH.min(cap).max(0.0);
        natural_text_width(ui, view, message, cap).map_or(floor, |width| width.clamp(floor, cap))
    })
}

/// Widest wrapped text row, including footer space on the last line.
pub(super) fn natural_text_width(ui: &egui::Ui, view: &View<'_>, message: &Message, cap: f32) -> Option<f32> {
    let palette = view.palette;
    let text = match &message.content {
        Content::Text { text, .. } | Content::Interactive { text, .. } => text,
        Content::Image {
            caption: Some(caption),
            ..
        }
        | Content::Video {
            caption: Some(caption),
            ..
        }
        | Content::Document {
            caption: Some(caption),
            ..
        } => caption,
        _ => return None,
    };
    let style = markup::Style {
        size: BODY_SIZE,
        color: palette.text,
        secondary: palette.secondary,
        link: palette.link,
        mention: palette.accent,
    };
    let laid = markup::layout(ui, text, &mentions_of(view, message), &style, cap);
    let widest = laid
        .galley
        .rows
        .iter()
        .map(|row| row.row.size.x)
        .fold(0.0, f32::max);
    let last = laid.galley.rows.last().map_or(0.0, |row| row.row.size.x);
    let starred = view.starred.is_some_and(|ids| ids.contains(&message.id));
    let pinned = view.pins.is_some_and(|ids| ids.contains(&message.id));
    let reserve = footer_width(ui, message, starred, pinned);
    Some(if last + 8.0 + reserve <= cap {
        widest.max(last + 8.0 + reserve)
    } else {
        widest
    })
}

/// Width of a quote's accent bar.
pub(super) const QUOTE_BAR: f32 = 4.0;
/// Corner radius of a quote.
pub(super) const QUOTE_RADIUS: u8 = 6;

/// Draws a stored quote and routes navigation to its source conversation.
/// How a quoted reply is coloured inside its bubble.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct QuoteColours {
    pub(super) fill: Color32,
    pub(super) bar: Color32,
    pub(super) name: Color32,
    pub(super) text: Color32,
}

/// The quote's colours. On your own Messages balloon, iMessage blue, it is
/// all white, as Messages draws what sits on that blue: a bold white name,
/// its text at Apple's secondary 60% white
/// (`CKUITheme.blue_balloonTranslationSecondaryTextColor`), the bar at 60%
/// and the fill a 15% white wash over the bubble. Elsewhere the bar and name
/// take `tint`, the quoted sender's colour, over the window's.
pub(super) fn quote_colours(palette: &Palette, own: bool, tint: impl FnOnce() -> Color32) -> QuoteColours {
    if own && palette.bubbles == theme::BubbleStyle::Messages {
        return QuoteColours {
            fill: Color32::WHITE.gamma_multiply(0.15),
            bar: Color32::WHITE.gamma_multiply(0.6),
            name: Color32::WHITE,
            text: Color32::WHITE.gamma_multiply(0.6),
        };
    }
    let tint = tint();
    QuoteColours {
        fill: palette.window.gamma_multiply(0.35),
        bar: tint,
        name: tint,
        text: palette.secondary,
    }
}

/// Whether a quote is of one of our own messages.
pub(super) fn quotes_me(view: &View<'_>, quoted: &crate::model::Quoted) -> bool {
    view.me == Some(quoted.sender.as_str())
}

/// The name a quote's block draws for its sender, and the message label
/// reads: `you` for our own message, otherwise the name `names_or` resolves,
/// which prefers a saved contact name to the one the quote carries.
pub(super) fn quoted_sender_name(view: &View<'_>, quoted: &crate::model::Quoted, you: &str) -> String {
    if quotes_me(view, quoted) {
        you.to_owned()
    } else {
        (view.names_or)(&quoted.sender, quoted.sender_name.as_deref())
    }
}

pub(super) fn quote_block(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    quoted: &crate::model::Quoted,
    width: f32,
    actions: &mut Vec<Action>,
) {
    let palette = view.palette;
    let mine = quotes_me(view, quoted);
    let who = quoted_sender_name(view, quoted, "You");
    let summary = markup::plain(
        &quoted.summary_in(view.locale),
        &quote_mentions(view, quoted),
    );
    // As in WhatsApp, the bar and name take the quoted sender's colour, the
    // one their name has in groups, kept readable on this bubble.
    let bubble = if message.from_me {
        palette.bubble_out
    } else {
        palette.bubble_in
    };
    let colours = quote_colours(&palette, message.from_me, || {
        theme::readable_on(
            bubble,
            if mine {
                palette.accent
            } else {
                palette.sender(crate::util::hue(&quoted.sender))
            },
            palette.text,
            3.0,
        )
    });
    let response = Frame::new()
        .fill(colours.fill)
        .corner_radius(CornerRadius::same(QUOTE_RADIUS))
        .inner_margin(Margin {
            left: QUOTE_BAR as i8 + 7,
            right: 10,
            top: 5,
            bottom: 6,
        })
        .show(ui, |ui| {
            // Include frame margins in the settled width. Use a bounded,
            // left-aligned layout because own bubbles inherit right-to-left flow.
            let inner_width = (width - QUOTE_BAR - 17.0).max(0.0);
            ui.allocate_ui_with_layout(
                vec2(inner_width, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(inner_width);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    widgets::rich_text(ui, &who, theme::semibold(12.5), colours.name);
                    widgets::rich_text(ui, &summary, theme::regular(12.5), colours.text);
                },
            );
        })
        .response;
    // The bar runs the quote's full height along its rounded left edge.
    let bar = Rect::from_min_size(response.rect.min, vec2(QUOTE_BAR, response.rect.height()));
    ui.painter().rect_filled(
        bar,
        CornerRadius {
            nw: QUOTE_RADIUS,
            sw: QUOTE_RADIUS,
            ne: 0,
            se: 0,
        },
        colours.bar,
    );
    ui.ctx().data_mut(|data| {
        data.insert_temp(
            bubble_id(&view.chat.id, &message.id).with("quote"),
            response.rect,
        );
    });
    let response = interact_visible(
        ui,
        response.rect,
        ui.id().with(("quote", &message.id, &quoted.id)),
        Sense::click(),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        actions.push(quote_jump_action(quoted));
    }
}

/// Diameter of the tinted disc behind a call entry's glyph.
pub(super) const CALL_BADGE: f32 = 36.0;
/// Size of the glyph inside it.
pub(super) const CALL_GLYPH: f32 = 18.0;
/// Room between the disc and the words.
pub(super) const CALL_BADGE_GAP: f32 = 10.0;
/// Room between the title and the line under it.
pub(super) const CALL_LINE_GAP: f32 = 2.0;
/// Height of the time's line, as [`footer`] draws it.
pub(super) const FOOTER_HEIGHT: f32 = 15.0;

/// Draws a call entry as WhatsApp does: the glyph in a tinted disc, centred
/// on the title and the detail beside it, and the time at the end of the
/// detail's line when it fits there. Painted at measured positions inside one
/// allocation, so an own bubble's right-to-left layout cannot reorder or
/// stretch it. Returns the time's slot, or `None` when the time needs a line
/// of its own.
pub(super) fn call_entry(
    ui: &mut egui::Ui,
    palette: &Palette,
    entry: &super::calls::Entry,
    locale: crate::i18n::Locale,
    tint: Color32,
    width: f32,
    reserve: f32,
) -> Option<Rect> {
    let title = entry.title(locale);
    let detail = entry.detail(locale);
    let title_galley =
        ui.painter()
            .layout_no_wrap(title.clone(), theme::medium(14.0), palette.text);
    let detail_galley = detail.as_ref().map(|detail| {
        ui.painter()
            .layout_no_wrap(detail.clone(), theme::regular(12.5), palette.secondary)
    });
    let detail_width = detail_galley.as_ref().map_or(0.0, |galley| galley.size().x);
    // The time follows the detail on its line, 8 points after it as after a
    // text's last line; with no detail it has that line to itself.
    let gap = if detail_galley.is_some() { 8.0 } else { 0.0 };
    let lead = CALL_BADGE + CALL_BADGE_GAP;
    let inline = lead + detail_width + gap + reserve <= width;
    let second_width = if inline {
        detail_width + gap + reserve
    } else {
        detail_width
    };
    let second_height = match (&detail_galley, inline) {
        (Some(galley), true) => galley.size().y.max(FOOTER_HEIGHT),
        (Some(galley), false) => galley.size().y,
        (None, true) => FOOTER_HEIGHT,
        (None, false) => 0.0,
    };
    let block_height = title_galley.size().y
        + if second_height > 0.0 {
            CALL_LINE_GAP + second_height
        } else {
            0.0
        };
    let content_width = lead + title_galley.size().x.max(second_width);
    // Span the bubble when a sender's name above made it wider, so the time
    // keeps to the bubble's end as it does under text.
    let row_width = content_width
        .max(ui.min_rect().width())
        .min(width.max(content_width));
    let (rect, response) = ui.allocate_exact_size(
        vec2(row_width, block_height.max(CALL_BADGE)),
        Sense::hover(),
    );
    response.widget_info(|| {
        let label = match &detail {
            Some(detail) => format!("{title}, {detail}"),
            None => title.clone(),
        };
        egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label)
    });
    let badge = Rect::from_center_size(
        pos2(rect.left() + CALL_BADGE / 2.0, rect.center().y),
        Vec2::splat(CALL_BADGE),
    );
    let text_left = badge.right() + CALL_BADGE_GAP;
    let top = rect.center().y - block_height / 2.0;
    let second_top = top + title_galley.size().y + CALL_LINE_GAP;
    let second_middle = second_top + second_height / 2.0;
    if ui.is_rect_visible(rect) {
        ui.painter()
            .circle_filled(badge.center(), CALL_BADGE / 2.0, tint.gamma_multiply(0.16));
        theme::paint_icon(
            ui,
            entry.icon(),
            Rect::from_center_size(badge.center(), Vec2::splat(CALL_GLYPH)),
            CALL_GLYPH,
            tint,
        );
        ui.painter()
            .galley(pos2(text_left, top), title_galley, palette.text);
        if let Some(galley) = detail_galley {
            let at = pos2(text_left, second_middle - galley.size().y / 2.0);
            ui.painter().galley(at, galley, palette.secondary);
        }
    }
    inline.then(|| {
        Rect::from_min_size(
            pos2(rect.right() - reserve, second_middle - FOOTER_HEIGHT / 2.0),
            vec2(reserve, FOOTER_HEIGHT),
        )
    })
}

/// Keeps row contents left-to-right inside right-aligned own bubbles.
pub(super) fn mirrored_row(
    ui: &mut egui::Ui,
    own: bool,
    first: impl FnOnce(&mut egui::Ui),
    second: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        if own {
            second(ui);
            first(ui);
        } else {
            first(ui);
            second(ui);
        }
    });
}

/// Size of the forwarded label's arrow.
pub(super) const FORWARDED_ICON: f32 = 14.0;
/// Gap between the forwarded label's arrow and its word.
pub(super) const FORWARDED_GAP: f32 = 4.0;
/// Height of the forwarded label's line: its word's height, without the
/// taller line an icon and a label in a row would take.
pub(super) const FORWARDED_HEIGHT: f32 = 15.0;

/// Reserves the line for a forwarded message's label at the top of its
/// bubble and returns that space with the laid-out word, for
/// [`paint_forwarded_label`] once the bubble's contents are measured.
pub(super) fn forwarded_label(ui: &mut egui::Ui, palette: &Palette) -> (Rect, std::sync::Arc<egui::Galley>) {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        "Forwarded",
        0.0,
        egui::TextFormat {
            font_id: theme::regular(12.5),
            color: palette.dim,
            italics: true,
            ..Default::default()
        },
    );
    let galley = ui.painter().layout_job(job);
    let width = FORWARDED_ICON + FORWARDED_GAP + galley.size().x;
    let (reserved, response) =
        ui.allocate_exact_size(vec2(width, FORWARDED_HEIGHT), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Forwarded"));
    // Sit closer to what follows than the bubble's usual spacing.
    ui.add_space(-1.0);
    (reserved, galley)
}

/// Paints a forwarded label with its left edge at `at`, as WhatsApp does:
/// at the start of the bubble on either side. Returns where it went.
pub(super) fn paint_forwarded_label(
    ui: &egui::Ui,
    palette: &Palette,
    at: egui::Pos2,
    galley: std::sync::Arc<egui::Galley>,
) -> Rect {
    let rect = Rect::from_min_size(
        at,
        vec2(
            FORWARDED_ICON + FORWARDED_GAP + galley.size().x,
            FORWARDED_HEIGHT,
        ),
    );
    let icon = Rect::from_min_size(
        pos2(rect.left(), rect.center().y - FORWARDED_ICON / 2.0),
        Vec2::splat(FORWARDED_ICON),
    );
    theme::paint_icon(ui, Icon::Forward, icon, FORWARDED_ICON, palette.dim);
    ui.painter().galley(
        pos2(
            icon.right() + FORWARDED_GAP,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        palette.dim,
    );
    rect
}

/// Painted size of the star mark in the bubble footer.
pub(super) const FOOTER_MARK: f32 = 13.0;
/// One gap: time to the mark.
pub(super) const FOOTER_MARK_GAP: f32 = 8.0;
/// Room one visible mark keeps next to the clock.
pub(super) const FOOTER_MARK_SLOT: f32 = FOOTER_MARK + FOOTER_MARK_GAP;
pub(super) const FOOTER_STAR: Color32 = Color32::from_rgb(0xEA, 0xB3, 0x08);

/// The clock's own width at the footer's size: the floor a footer starts from,
/// and the one part of it that depends on the reader's clock format.
pub(super) fn clock_width(ui: &egui::Ui, message: &Message) -> f32 {
    ui.painter()
        .layout_no_wrap(
            crate::util::clock(message.timestamp),
            theme::regular(11.0),
            Color32::WHITE,
        )
        .size()
        .x
}

/// Width of the message footer, including the room its marks take.
pub(super) fn footer_width(ui: &egui::Ui, message: &Message, starred: bool, pinned: bool) -> f32 {
    let font = theme::regular(11.0);
    let time = clock_width(ui, message);
    let edited = if message.edited {
        ui.painter()
            .layout_no_wrap("edited".to_owned(), font, Color32::WHITE)
            .size()
            .x
            + 4.0
    } else {
        0.0
    };
    let not_sent = if not_sent(message) {
        ui.painter()
            .layout_no_wrap(NOT_SENT.to_owned(), theme::medium(11.0), Color32::WHITE)
            .size()
            .x
            + 6.0
    } else {
        0.0
    };
    // Only a message that carries a mark reserves its slot, as WhatsApp does:
    // a plain footer is the clock and the ticks alone. Starring or pinning
    // grows that bubble's footer by one slot each.
    let marks =
        if starred { FOOTER_MARK_SLOT } else { 0.0 } + if pinned { FOOTER_MARK_SLOT } else { 0.0 };
    time + edited + not_sent + if message.from_me { 19.0 } else { 0.0 } + marks
}

/// Whether the message's time and ticks sit over its picture or video rather
/// than on a line of their own: media without a caption, as in WhatsApp.
pub(super) fn time_over_picture(message: &Message) -> bool {
    matches!(message.content, Content::Image { caption: None, .. })
        || matches!(
            &message.content,
            Content::Video {
                caption: None,
                note: false,
                media,
                ..
            } if message.thumbnail.is_some() || media.path.is_some()
        )
}

/// Whether `message` renders edge-to-edge media (no outer bubble padding
/// around the photo or video frame) as on macOS WhatsApp.
pub(super) fn full_bleed_media(message: &Message) -> bool {
    matches!(message.content, Content::Image { .. })
        || matches!(
            &message.content,
            Content::Video {
                note: false,
                media,
                ..
            } if message.thumbnail.is_some() || media.path.is_some()
        )
}

/// Corner radii for an edge-to-edge photo/video inside its bubble: rounded
/// along the top (so a sender header or quote above smoothly fills the upper
/// corner curves behind it) and flush against any caption below.
pub(super) fn media_corners(
    palette: &Palette,
    message: &Message,
    has_top_chrome: bool,
    has_bottom_chrome: bool,
) -> CornerRadius {
    let _ = has_top_chrome;
    if bare_picture(palette, message) {
        return CornerRadius::same(widgets::MESSAGES_BUBBLE_RADIUS);
    }
    let r = widgets::MESSAGES_BUBBLE_RADIUS;
    let bottom = if has_bottom_chrome { 0 } else { r };
    CornerRadius {
        nw: r,
        ne: r,
        sw: bottom,
        se: bottom,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ImageEdgeColors {
    pub(super) top_left: Color32,
    pub(super) top_right: Color32,
    pub(super) bottom_left: Color32,
    pub(super) bottom_right: Color32,
}

/// Samples a small opaque 3x3 pixel patch centered at `(cx, cy)` inside `image`.
/// Returns `None` when the sampled pixels are mostly transparent (e.g. a PNG
/// with cut-out corners), letting the caller fall back to the theme bubble fill.
pub(super) fn sample_corner_color(image: &egui::ColorImage, cx: usize, cy: usize) -> Option<Color32> {
    let [w, h] = image.size;
    if w == 0 || h == 0 {
        return None;
    }
    let mut r = 0u32;
    let mut g = 0u32;
    let mut b = 0u32;
    let mut count = 0u32;
    let x0 = cx.saturating_sub(1);
    let x1 = (cx + 1).min(w - 1);
    let y0 = cy.saturating_sub(1);
    let y1 = (cy + 1).min(h - 1);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let c = image.pixels[y * w + x];
            if c.a() >= 200 {
                r += u32::from(c.r());
                g += u32::from(c.g());
                b += u32::from(c.b());
                count += 1;
            }
        }
    }
    if count == 0 {
        return None;
    }
    Some(Color32::from_rgb(
        (r / count) as u8,
        (g / count) as u8,
        (b / count) as u8,
    ))
}

/// Cached corner colors of a decoded image file, read directly from egui's
/// in-memory `ColorImage` cache without re-reading or re-decoding from disk.
pub(super) fn image_edge_colors(ctx: &egui::Context, path: &Path) -> Option<ImageEdgeColors> {
    let id = egui::Id::new(("image-edge-colors", path));
    if let Some(cached) = ctx.data(|data| data.get_temp::<Option<ImageEdgeColors>>(id)) {
        return cached;
    }
    let uri = crate::util::image_uri(path);
    match ctx.try_load_image(&uri, egui::SizeHint::default()) {
        Ok(egui::load::ImagePoll::Ready { image }) => {
            let [w, h] = image.size;
            let edges = if w >= 4 && h >= 4 {
                let inset_x = (w / 12).clamp(3, 28).min(w / 2);
                let inset_y = (h / 12).clamp(3, 28).min(h / 2);
                let tl = sample_corner_color(&image, inset_x, inset_y);
                let tr = sample_corner_color(&image, w - 1 - inset_x, inset_y);
                let bl = sample_corner_color(&image, inset_x, h - 1 - inset_y);
                let br = sample_corner_color(&image, w - 1 - inset_x, h - 1 - inset_y);
                match (tl, tr, bl, br) {
                    (Some(top_left), Some(top_right), Some(bottom_left), Some(bottom_right)) => {
                        Some(ImageEdgeColors {
                            top_left,
                            top_right,
                            bottom_left,
                            bottom_right,
                        })
                    }
                    _ => None,
                }
            } else {
                None
            };
            ctx.data_mut(|data| data.insert_temp(id, edges));
            edges
        }
        Ok(egui::load::ImagePoll::Pending { .. }) => None,
        Err(_) => {
            ctx.data_mut(|data| data.insert_temp(id, Option::<ImageEdgeColors>::None));
            None
        }
    }
}

pub(super) fn video_controls_visible(ui: &egui::Ui, view: &View<'_>, message: &Message, rect: Rect) -> bool {
    let Content::Video {
        media,
        gif: false,
        note: false,
        ..
    } = &message.content
    else {
        return false;
    };
    media.path.is_some()
        && view.video.status(&message.id).is_some_and(|status| {
            status.state == crate::video::State::Paused
                || (status.state == crate::video::State::Playing && ui.rect_contains_pointer(rect))
        })
}

/// The ticks a message in this view shows (see [`display_delivery`]).
pub(super) fn shown_delivery(view: &View<'_>, message: &Message) -> Delivery {
    display_delivery(
        message.status,
        message.from_me,
        view.chat.kind,
        view.account_receipts_off,
    )
}

/// A DM read receipt is not visible in WhatsApp when our account has read
/// receipts off. Keep the archived status intact, but match that display here.
pub fn display_delivery(
    status: Delivery,
    from_me: bool,
    chat_kind: crate::model::ChatKind,
    account_receipts_off: bool,
) -> Delivery {
    if account_receipts_off
        && chat_kind == crate::model::ChatKind::Direct
        && from_me
        && status == Delivery::Read
    {
        Delivery::Delivered
    } else {
        status
    }
}

/// Whether a picture stands without a bubble, as Messages draws a photo
/// with nothing else in its message: it takes the bubble's round shape
/// itself. A quote or the forwarded label keeps the bubble around it.
pub(super) fn bare_picture(palette: &Palette, message: &Message) -> bool {
    palette.bubbles == theme::BubbleStyle::Messages
        && time_over_picture(message)
        && message.quoted.is_none()
        && !message.forwarded
}

/// How round a picture's corners are: a bubble's, when it has none.
pub(super) fn picture_radius(palette: &Palette, message: &Message) -> f32 {
    if bare_picture(palette, message) {
        f32::from(widgets::MESSAGES_BUBBLE_RADIUS)
    } else {
        6.0
    }
}

/// Space between a picture's edges and the time drawn over it: the scrim
/// around the time keeps a few points clear of the rounded corner.
pub(super) const OVER_PICTURE_INSET: Vec2 = vec2(10.0, 6.0);

/// Paints the time and ticks over the bottom corner of a picture without a
/// caption, in white on a soft dark scrim so they read on any picture.
pub(super) fn footer_over_picture(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    picture: Rect,
    starred: bool,
    pinned: bool,
    actions: &mut Vec<Action>,
) {
    let palette = &view.palette;
    let font = theme::regular(11.0);
    let time =
        ui.painter()
            .layout_no_wrap(crate::util::clock(message.timestamp), font, Color32::WHITE);
    let failed = not_sent(message).then(|| {
        ui.painter()
            .layout_no_wrap(NOT_SENT.to_owned(), theme::medium(11.0), Color32::WHITE)
    });
    let tick_width = if message.from_me { 19.0 } else { 0.0 };
    let marks =
        if starred { FOOTER_MARK_SLOT } else { 0.0 } + if pinned { FOOTER_MARK_SLOT } else { 0.0 };
    let width = time.size().x
        + failed.as_ref().map_or(0.0, |galley| galley.size().x + 6.0)
        + tick_width
        + marks;
    let row = Rect::from_min_max(
        pos2(
            picture.right() - OVER_PICTURE_INSET.x - width,
            picture.bottom() - OVER_PICTURE_INSET.y - 15.0,
        ),
        picture.right_bottom() - OVER_PICTURE_INSET,
    );
    if ui.is_rect_visible(picture) {
        let scrim = row.expand2(vec2(6.0, 2.0)).intersect(picture);
        ui.painter()
            .rect_filled(scrim, scrim.height() / 2.0, Color32::from_black_alpha(110));
    }
    let mut x = row.right();
    if message.from_me {
        let ticks = Rect::from_center_size(pos2(x - 7.5, row.center().y), Vec2::splat(15.0));
        widgets::ticks_in(
            ui,
            palette,
            ticks,
            shown_delivery(view, message),
            Color32::WHITE,
        );
        x -= tick_width;
    }
    x -= time.size().x;
    ui.painter().galley(
        pos2(x, row.center().y - time.size().y / 2.0),
        time,
        Color32::WHITE,
    );
    let status =
        Rect::from_x_y_ranges(x..=row.right(), row.center().y - 7.5..=row.center().y + 7.5);
    status_opens_info(ui, view, message, status, actions);
    if let Some(failed) = failed {
        x -= failed.size().x + 6.0;
        let label = Rect::from_min_size(
            pos2(x, row.center().y - failed.size().y / 2.0),
            failed.size(),
        );
        ui.painter().galley(label.min, failed, Color32::WHITE);
        let status = Rect::from_min_max(label.min, pos2(row.right(), label.max.y));
        let response = ui.interact(
            status,
            ui.id().with(("not-sent", &message.id)),
            Sense::hover(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, true, NOT_SENT_HINT)
        });
        response.on_hover_text(NOT_SENT_HINT);
    }
    if pinned {
        x -= FOOTER_MARK_SLOT;
        theme::paint_icon(
            ui,
            Icon::Pin,
            Rect::from_center_size(
                pos2(x + FOOTER_MARK / 2.0, row.center().y),
                Vec2::splat(FOOTER_MARK),
            ),
            FOOTER_MARK,
            Color32::WHITE,
        );
    }
    if starred {
        x -= FOOTER_MARK_SLOT;
        theme::paint_icon(
            ui,
            Icon::StarFill,
            Rect::from_center_size(
                pos2(x + FOOTER_MARK / 2.0, row.center().y),
                Vec2::splat(FOOTER_MARK),
            ),
            FOOTER_MARK,
            FOOTER_STAR,
        );
    }
    ui.ctx().data_mut(|data| {
        data.insert_temp(footer_id(&message.chat, &message.id), row);
    });
}

/// Where a message's time and ticks were drawn, for layout tests.
pub fn footer_id(chat: &str, message: &str) -> egui::Id {
    bubble_id(chat, message).with("footer")
}

/// Whether "Message info" has receipts to show: our own sent message.
pub(super) fn has_message_info(message: &Message) -> bool {
    message.from_me
        && !matches!(message.content, Content::Revoked)
        && !matches!(
            message.status,
            Delivery::None | Delivery::Pending | Delivery::Failed
        )
}

/// Clicking our time and ticks opens "Message info", as in WhatsApp.
pub(super) fn status_opens_info(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    status: Rect,
    actions: &mut Vec<Action>,
) {
    if !has_message_info(message) {
        return;
    }
    let label = crate::i18n::gettext(view.locale, "Message info");
    let response = interact_visible(
        ui,
        status.expand(2.0),
        ui.id().with(("status", &message.id)),
        Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(&*label);
    if response.clicked() {
        actions.push(Action::ShowDialog(Dialog::MessageInfo {
            chat: message.chat.clone(),
            message: message.id.clone(),
        }));
    }
}

pub(super) fn not_sent(message: &Message) -> bool {
    message.from_me && message.status == Delivery::Failed
}

/// Paints the time and ticks at the bubble's right edge without widening it.
pub(super) fn footer(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    slot: Option<Rect>,
    starred: bool,
    pinned: bool,
    actions: &mut Vec<Action>,
) {
    let palette = &view.palette;
    let font = theme::regular(11.0);
    let time = ui.painter().layout_no_wrap(
        crate::util::clock(message.timestamp),
        font.clone(),
        palette.secondary,
    );
    let edited = message.edited.then(|| {
        ui.painter()
            .layout_no_wrap("edited".to_owned(), font, palette.dim)
    });
    // A red dot alone does not say what went wrong or what to do. The word
    // uses the text colour: the danger red on an outgoing bubble is too faint
    // to read, and the red icon beside it already carries the alarm.
    let failed = not_sent(message).then(|| {
        ui.painter()
            .layout_no_wrap(NOT_SENT.to_owned(), theme::medium(11.0), palette.text)
    });
    let tick_width = if message.from_me { 19.0 } else { 0.0 };
    let width = time.size().x
        + edited.as_ref().map_or(0.0, |galley| galley.size().x + 4.0)
        + failed.as_ref().map_or(0.0, |galley| galley.size().x + 6.0)
        + tick_width;
    let rect = match slot {
        Some(slot) => slot,
        None => {
            let row_width = ui.min_rect().width().max(width);
            let (rect, _) = ui.allocate_exact_size(vec2(row_width, 15.0), Sense::hover());
            rect
        }
    };
    ui.ctx().data_mut(|data| {
        data.insert_temp(
            footer_id(&message.chat, &message.id),
            Rect::from_min_max(pos2(rect.right() - width, rect.top()), rect.max),
        );
    });
    let mut x = rect.right();
    if message.from_me {
        let ticks = Rect::from_center_size(pos2(x - 7.5, rect.center().y), Vec2::splat(15.0));
        widgets::ticks(ui, palette, ticks, shown_delivery(view, message));
        x -= tick_width;
    }
    x -= time.size().x;
    ui.painter().galley(
        pos2(x, rect.center().y - time.size().y / 2.0),
        time,
        palette.secondary,
    );
    let status = Rect::from_x_y_ranges(
        x..=rect.right(),
        rect.center().y - 7.5..=rect.center().y + 7.5,
    );
    status_opens_info(ui, view, message, status, actions);
    if pinned {
        // Left of the clock, in the room `footer_width` counted for it.
        x -= FOOTER_MARK_SLOT;
        theme::paint_icon(
            ui,
            Icon::Pin,
            Rect::from_center_size(
                pos2(x + FOOTER_MARK / 2.0, rect.center().y),
                Vec2::splat(FOOTER_MARK),
            ),
            FOOTER_MARK,
            palette.secondary,
        );
    }
    if let Some(edited) = edited {
        x -= edited.size().x + 4.0;
        ui.painter().galley(
            pos2(x, rect.center().y - edited.size().y / 2.0),
            edited,
            palette.dim,
        );
    }
    if let Some(failed) = failed {
        x -= failed.size().x + 6.0;
        let label = Rect::from_min_size(
            pos2(x, rect.center().y - failed.size().y / 2.0),
            failed.size(),
        );
        ui.painter().galley(label.min, failed, palette.text);
        // Explain on hover and to screen readers; hovering takes no clicks
        // from the bubble.
        let status = Rect::from_min_max(label.min, pos2(rect.right(), label.max.y));
        let response = ui.interact(
            status,
            ui.id().with(("not-sent", &message.id)),
            Sense::hover(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, true, NOT_SENT_HINT)
        });
        response.on_hover_text(NOT_SENT_HINT);
    }
    if starred {
        x -= FOOTER_MARK_SLOT;
        theme::paint_icon(
            ui,
            Icon::StarFill,
            Rect::from_center_size(
                pos2(x + FOOTER_MARK / 2.0, rect.center().y),
                Vec2::splat(FOOTER_MARK),
            ),
            FOOTER_MARK,
            FOOTER_STAR,
        );
    }
}

/// Groups most-used emoji first; stable ties preserve their first-seen order.
pub(super) fn reaction_groups(message: &Message) -> Vec<(&str, Vec<&crate::model::Reaction>)> {
    let mut groups: Vec<(&str, Vec<&crate::model::Reaction>)> = Vec::new();
    for reaction in &message.reactions {
        if let Some((_, people)) = groups
            .iter_mut()
            .find(|(emoji, _)| *emoji == reaction.emoji)
        {
            people.push(reaction);
        } else {
            groups.push((&reaction.emoji, vec![reaction]));
        }
    }
    groups.sort_by_key(|(_, people)| std::cmp::Reverse(people.len()));
    groups
}

pub(super) fn reactions(ui: &mut egui::Ui, view: &View<'_>, message: &Message, actions: &mut Vec<Action>) {
    let palette = view.palette;
    let groups = reaction_groups(message);
    let mine = message.reactions.iter().any(|reaction| reaction.from_me);
    let label = format!(
        "{} {}",
        groups
            .iter()
            .take(3)
            .map(|(emoji, _)| *emoji)
            .collect::<Vec<_>>()
            .join(" "),
        message.reactions.len()
    );
    let line = widgets::line(ui, &label, theme::regular(13.0), palette.text, 200.0, 1);
    let (_, rect) = ui.allocate_space(line.size() + vec2(12.0, 6.0));
    let response = interact_visible(
        ui,
        rect,
        bubble_id(&message.chat, &message.id).with("reactions"),
        Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, rect.height() / 2.0, palette.overlay);
        ui.painter().rect_stroke(
            rect,
            rect.height() / 2.0,
            Stroke::new(
                1.0,
                if mine {
                    palette.accent.gamma_multiply(0.85)
                } else {
                    palette.chat
                },
            ),
            egui::StrokeKind::Inside,
        );
        line.paint(ui, rect.center() - line.size() / 2.0, palette.text);
    }
    let name = |reaction: &crate::model::Reaction| {
        if reaction.from_me {
            crate::i18n::gettext(view.locale, "You").into_owned()
        } else {
            (view.names_or)(&reaction.sender, None)
        }
    };
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(
            groups
                .iter()
                .map(|(emoji, people)| {
                    format!(
                        "{emoji}: {}",
                        people
                            .iter()
                            .map(|reaction| name(reaction))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    egui::Popup::menu(&response)
        .id(bubble_id(&message.chat, &message.id).with("reaction-list"))
        .width(280.0)
        .frame(widgets::menu_frame(&palette))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            egui::ScrollArea::horizontal()
                .id_salt("reaction-summary")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (emoji, people) in &groups {
                            widgets::rich_text(
                                ui,
                                &format!("{emoji} {}", people.len()),
                                theme::regular(13.0),
                                palette.text,
                            );
                        }
                    });
                });
            widgets::menu_separator(ui, &palette);
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    for (emoji, people) in &groups {
                        for reaction in people {
                            ui.horizontal(|ui| {
                                let who = name(reaction);
                                let id = if reaction.from_me {
                                    view.me.unwrap_or(&reaction.sender)
                                } else {
                                    &reaction.sender
                                };
                                widgets::avatar(
                                    ui,
                                    &palette,
                                    &who,
                                    id,
                                    28.0,
                                    view.avatars.get(id).and_then(|path| path.as_deref()),
                                );
                                if reaction.from_me {
                                    if ui
                                        .add_enabled(view.chat.can_send(), egui::Button::new(&who))
                                        .on_hover_text(crate::i18n::gettext(
                                            view.locale,
                                            "Remove reaction",
                                        ))
                                        .clicked()
                                    {
                                        actions.push(Action::React {
                                            chat: view.chat.id.clone(),
                                            message: message.id.clone(),
                                            emoji: String::new(),
                                        });
                                        ui.close();
                                    }
                                } else {
                                    theme::text(ui, who, theme::regular(13.0), palette.text);
                                }
                                widgets::rich_text(ui, emoji, theme::regular(16.0), palette.text);
                            });
                        }
                    }
                });
        });
}

pub(super) const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

/// Our existing reaction to a message.
pub fn own_reaction(message: &Message) -> Option<&str> {
    message
        .reactions
        .iter()
        .find(|reaction| reaction.from_me)
        .map(|reaction| reaction.emoji.as_str())
}

/// Emoji to send for a reaction choice: empty string removes our current one.
pub fn reaction_choice(current: Option<&str>, emoji: &str) -> String {
    if current == Some(emoji) {
        String::new()
    } else {
        emoji.to_owned()
    }
}
