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
use super::bubble_parts::*;
use super::content::content;
use super::interactive::{preview_card, rich_body};
use super::menus::{context_menu, list_menu, selection_menu, viewer_file, MenuOrigin};
use super::transcript::{allocate_visible, interact_visible, loose_picture, shows_sender_pictures, View};

pub(super) fn typing_bubble(ui: &mut egui::Ui, view: &View<'_>, typers: &[(String, String, ChatActivity)]) {
    let palette = view.palette;
    ui.horizontal(|ui| {
        if shows_sender_pictures(view.chat) {
            let count = typers.len().min(3);
            let step = SENDER_AVATAR * 0.6;
            let width = SENDER_AVATAR + step * (count.saturating_sub(1)) as f32;
            let (rect, _) = ui.allocate_exact_size(vec2(width, SENDER_AVATAR), Sense::hover());
            if ui.is_rect_visible(rect) {
                for (index, (id, name, _)) in typers.iter().take(count).enumerate() {
                    let avatar = Rect::from_min_size(
                        rect.min + vec2(step * index as f32, 0.0),
                        Vec2::splat(SENDER_AVATAR),
                    );
                    if index > 0 {
                        // Outline overlapping avatars with the chat background.
                        ui.painter().circle_filled(
                            avatar.center(),
                            SENDER_AVATAR / 2.0 + 1.5,
                            palette.chat,
                        );
                    }
                    widgets::paint_avatar(
                        ui,
                        &palette,
                        avatar,
                        name.trim_start_matches('~'),
                        id,
                        view.avatars.get(id).and_then(|picture| picture.as_deref()),
                    );
                }
            }
            ui.add_space(2.0);
        }
        let backdrop = ui.painter().add(egui::Shape::Noop);
        let rect = Frame::new()
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                let recording = typers
                    .iter()
                    .any(|(_, _, activity)| *activity == ChatActivity::RecordingAudio);
                let typing = typers
                    .iter()
                    .any(|(_, _, activity)| *activity == ChatActivity::Typing);
                ui.horizontal(|ui| {
                    if recording {
                        theme::icon(ui, Icon::Mic, 18.0, palette.secondary);
                    }
                    if typing {
                        typing_dots(ui, &palette);
                    }
                });
            })
            .response
            .rect;
        ui.painter().set(
            backdrop,
            widgets::bubble_shape(
                &palette,
                rect,
                palette.bubble_in,
                Some(widgets::Side::Left),
                ui.ctx().pixels_per_point(),
                ui.clip_rect().y_range(),
            ),
        );
    });
}

pub(super) fn typing_dots(ui: &mut egui::Ui, palette: &Palette) {
    let radius = 3.0;
    let gap = 5.0;
    let lift = 3.0;
    let (rect, _) = ui.allocate_exact_size(
        vec2(radius * 6.0 + gap * 2.0, radius * 2.0 + lift),
        Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return;
    }
    // Every frame, paced by vsync like egui's own animations; drawn only
    // while visible, and a hidden window gets no frames at all. Stepped
    // while a screen reader is attached: see `motion`.
    crate::motion::request_frame(ui.ctx());
    let time = ui.input(|input| input.time);
    for index in 0..3 {
        let wave = ((time * std::f64::consts::TAU / 1.2) - f64::from(index) * 0.9).sin() as f32;
        let rise = wave.max(0.0);
        let center = pos2(
            rect.left() + radius + (radius * 2.0 + gap) * index as f32,
            rect.bottom() - radius - rise * lift,
        );
        ui.painter().circle_filled(
            center,
            radius,
            palette.secondary.gamma_multiply(0.45 + 0.55 * rise),
        );
    }
}

pub(super) const REACTION_AFFORDANCE_SIZE: f32 = 26.0;
pub(super) const REACTION_AFFORDANCE_GAP: f32 = 6.0;

/// Places the hover reaction control beside the bubble, swapping sides near an edge.
pub fn reaction_affordance_rect(bubble: Rect, bounds: Rect, own: bool) -> Rect {
    let size = Vec2::splat(REACTION_AFFORDANCE_SIZE);
    let before = bubble.left() - REACTION_AFFORDANCE_GAP - size.x;
    let after = bubble.right() + REACTION_AFFORDANCE_GAP;
    let (preferred, fallback) = if own {
        (before, after)
    } else {
        (after, before)
    };
    let fits = |x: f32| x >= bounds.left() && x + size.x <= bounds.right();
    let x = if fits(preferred) {
        preferred
    } else if fits(fallback) {
        fallback
    } else {
        preferred.clamp(bounds.left(), (bounds.right() - size.x).max(bounds.left()))
    };
    // Centred on the whole bubble, quote and footer included.
    let y = (bubble.center().y - size.y / 2.0)
        .clamp(bounds.top(), (bounds.bottom() - size.y).max(bounds.top()));
    Rect::from_min_size(pos2(x, y), size)
}

/// Includes the small gap so moving from the bubble to the control does not hide it.
pub(super) fn reaction_affordance_visible(pointer: Option<egui::Pos2>, bubble: Rect, button: Rect) -> bool {
    pointer.is_some_and(|pointer| bubble.union(button).contains(pointer))
}

/// Opens the reaction picker beside the message, as its hover control and
/// the message list's E (`from_list`) do.
pub fn open_reaction_picker_action(chat: &str, message: &str, from_list: bool) -> Action {
    Action::OpenReactionPicker {
        chat: chat.to_owned(),
        message: message.to_owned(),
        beside_menu: false,
        from_list,
    }
}

/// Draws the Smile, Reply and Forward controls beside a hovered message; the
/// Smile opens the existing picker.
/// These hover controls are for the pointer only. They use `Sense::CLICK`, which
/// is not focusable and adds no accessibility node; the message menu and the
/// message keys give keyboard and screen-reader users the same actions.
pub(super) fn reaction_affordance(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    bubble: &egui::Response,
    tiles: &[(Rect, String)],
    actions: &mut Vec<Action>,
) {
    let bounds = ui.clip_rect().shrink(2.0);
    if bounds.width() < REACTION_AFFORDANCE_SIZE || bounds.height() < REACTION_AFFORDANCE_SIZE {
        return;
    }
    // Only the part of the bubble on screen can be hovered. Anchoring to it
    // keeps a bubble scrolled mostly out of view from parking its controls,
    // and catching the pointer, at the edge of the transcript.
    let shown = bubble.rect.intersect(bounds);
    if shown.height() < REACTION_AFFORDANCE_SIZE || shown.width() <= 0.0 {
        return;
    }
    // A call in the chat is a record, as in WhatsApp: no reactions, no replies.
    if matches!(message.content, Content::Call { .. }) {
        return;
    }
    let rect = reaction_affordance_rect(shown, bounds, message.from_me);
    let pointer = ui.input(|input| input.pointer.interact_pos());
    // Stay hidden under any floating layer, as the context menu does. The
    // affordance sits beside the bubble, so test the bubble itself rather than
    // the pointer, which may already be over the button, outside the bubble's
    // layer.
    let uncovered = ui
        .ctx()
        .layer_id_at(bubble.rect.center())
        .is_none_or(|layer| layer == bubble.layer_id);

    // Publish where the control actually landed, the same way the bubble rect is
    // published, so tests can act on the real rect instead of guessing it.
    ui.ctx()
        .data_mut(|data| data.insert_temp(bubble.id.with("react-rect"), rect));

    // Acquire under the same layer as the bubble so the row strip keeps clicks.
    let response = ui.interact(rect, bubble.id.with("react"), Sense::CLICK);
    // Reply sits one step further out, where the chat accepts messages.
    let can_reply = view.chat.can_send()
        && !matches!(
            message.content,
            Content::Revoked | Content::PhoneOnly { .. }
        );
    let step = REACTION_AFFORDANCE_SIZE + 4.0;
    let outward = if rect.center().x < bubble.rect.center().x {
        -step
    } else {
        step
    };
    let reply_rect = rect.translate(vec2(outward, 0.0));
    let reply_fits = can_reply && bounds.contains_rect(reply_rect);
    // Forward takes the next free slot outwards: past reply where the chat can
    // reply, and reply's own place where it cannot, so every message the
    // forward dialog accepts offers the control.
    let forward_rect = rect.translate(vec2(outward * if reply_fits { 2.0 } else { 1.0 }, 0.0));
    let forward_fits =
        crate::app::can_select(&message.content) && bounds.contains_rect(forward_rect);
    let reach = if forward_fits {
        rect.union(forward_rect)
    } else if reply_fits {
        rect.union(reply_rect)
    } else {
        rect
    };
    ui.ctx().data_mut(|data| {
        data.insert_temp(bubble.id.with("forward-rect"), forward_rect);
    });
    let revealed = reaction_affordance_visible(pointer, shown, reach);
    // In an album the control acts on the item under the pointer, as the
    // context menu does. Remember that item: by the time the click lands, the
    // pointer has already left it for the control. It is dropped over anything
    // else in the bubble, such as a caption, and once the controls are hidden,
    // so Forward falls back to the message the row draws instead of forwarding
    // an item from an earlier hover.
    let album_target = bubble.id.with("album-hover-target");
    if !revealed {
        ui.ctx()
            .data_mut(|data| data.remove::<String>(album_target));
    } else if let Some(pos) = pointer {
        if let Some((_, id)) = tiles.iter().find(|(rect, _)| rect.contains(pos)) {
            ui.ctx()
                .data_mut(|data| data.insert_temp(album_target, id.clone()));
        } else if shown.contains(pos) {
            ui.ctx()
                .data_mut(|data| data.remove::<String>(album_target));
        }
    }
    if ui.is_rect_visible(rect) && uncovered && revealed {
        floating_circle(ui, &view.palette, rect, response.hovered());
        theme::paint_icon(
            ui,
            Icon::Smile,
            rect.shrink(5.0),
            15.0,
            if response.hovered() {
                view.palette.text
            } else {
                view.palette.secondary
            },
        );
    }
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(crate::i18n::gettext(view.locale, "React"))
        .clicked()
    {
        actions.push(open_reaction_picker_action(
            &view.chat.id,
            &message.id,
            false,
        ));
    }
    if reply_fits {
        let reply = ui.interact(reply_rect, bubble.id.with("reply"), Sense::CLICK);
        if ui.is_rect_visible(reply_rect) && uncovered && revealed {
            floating_circle(ui, &view.palette, reply_rect, reply.hovered());
            theme::paint_icon(
                ui,
                Icon::Reply,
                reply_rect.shrink(5.0),
                15.0,
                if reply.hovered() {
                    view.palette.text
                } else {
                    view.palette.secondary
                },
            );
        }
        if reply
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(crate::i18n::gettext(view.locale, "Reply"))
            .clicked()
        {
            actions.push(Action::Reply(message.id.clone()));
        }
    }
    if forward_fits {
        let forward = ui.interact(forward_rect, bubble.id.with("forward"), Sense::CLICK);
        if ui.is_rect_visible(forward_rect) && uncovered && revealed {
            floating_circle(ui, &view.palette, forward_rect, forward.hovered());
            theme::paint_icon(
                ui,
                Icon::Forward,
                forward_rect.shrink(5.0),
                15.0,
                if forward.hovered() {
                    view.palette.text
                } else {
                    view.palette.secondary
                },
            );
        }
        if forward
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(crate::i18n::gettext(view.locale, "Forward").as_ref())
            .clicked()
        {
            // An album forwards the item the control is beside, not always
            // its first member.
            let target = ui
                .ctx()
                .data(|data| data.get_temp::<String>(album_target))
                .unwrap_or_else(|| message.id.clone());
            actions.push(Action::ShowDialog(Dialog::Forward {
                chat: view.chat.id.clone(),
                messages: vec![target],
            }));
        }
    }
}

/// Where a message sits in its sender's run: whether it names the sender,
/// shows their picture, and carries the bubble's tail.
#[derive(Clone, Copy)]
pub(super) struct RunPlace {
    pub(super) show_sender: bool,
    pub(super) show_avatar: bool,
    pub(super) tailed: bool,
}

/// The message the unread divider sits before: the `count`-th incoming row
/// from the end. Rows WhatsappBro filed for itself (a call entry, a timer notice)
/// are never counted as unread, so counting one here would put the divider on
/// the wrong row.
pub(super) fn unread_divider_message(messages: &[Message], count: u32) -> Option<&Message> {
    messages
        .iter()
        .rev()
        .filter(|message| !message.from_me && !crate::model::local_message_id(&message.id))
        .nth(count.saturating_sub(1) as usize)
}

/// The system row a disappearing-message timer change leaves in the
/// transcript: a centred chip naming who changed it and to what, as the
/// phone shows it. It is not a message, so nothing selects or copies it.
pub(super) fn timer_notice(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    seconds: u32,
) -> egui::Response {
    let name = if message.from_me {
        crate::i18n::gettext(view.locale, "You").into_owned()
    } else {
        (view.names_or)(&message.sender, message.sender_name.as_deref())
    };
    let text = crate::util::disappearing_change(view.locale, &name, seconds);
    ui.vertical_centered(|ui| widgets::chip(ui, &view.palette, &text))
        .inner
}

/// Draws a message row and returns its bubble response for scrolling.
pub(super) fn bubble(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    album: Option<&[Message]>,
    place: RunPlace,
    actions: &mut Vec<Action>,
) -> Option<egui::Response> {
    // A timer change is a system row, not a message: a centred chip naming
    // who changed it and to what, with no bubble, avatar, or selection.
    if let Content::DisappearingTimer { seconds } = &message.content {
        return Some(timer_notice(ui, view, message, *seconds));
    }
    let RunPlace {
        show_sender,
        show_avatar,
        tailed,
    } = place;
    let own = message.from_me;
    // Greys that read on the panel can vanish on the bubble; use its own.
    let view = &View {
        palette: view.palette.on_bubble(own),
        ..*view
    };
    let with_avatar = !own && shows_sender_pictures(view.chat);
    let carousel = matches!(&message.content, Content::Interactive { card: Some(card), .. } if !card.carousel.is_empty());
    let share = if carousel {
        0.95
    } else if view.palette.bubbles == theme::BubbleStyle::Messages {
        MESSAGES_WIDTH_SHARE
    } else {
        WHATSAPP_WIDTH_SHARE
    };
    let max_width = ((ui.available_width() * share).min(if carousel { 920.0 } else { 560.0 })
        - if with_avatar {
            SENDER_AVATAR + 8.0
        } else {
            0.0
        })
    .max(0.0);
    // Register the empty strip beside the bubble from its previous rect, before
    // the row, so the avatar, the bubble, and the reactions win clicks, and the
    // text wins drags. A drag that starts here, off the text, sweeps messages
    // into a selection (#246).
    let id = bubble_id(&view.chat.id, &message.id);
    let viewport = ui
        .ctx()
        .data(|data| data.get_temp::<Rect>(transcript_band_id()))
        .unwrap_or_else(|| ui.clip_rect());
    let previous = ui.ctx().data(|data| data.get_temp::<Rect>(id.with("rect")));
    if let Some(rect) = previous {
        let strip =
            Rect::from_x_y_ranges(ui.max_rect().x_range(), rect.y_range()).intersect(viewport);
        if strip.is_positive() {
            let strip = ui.interact(strip, id.with("row"), Sense::click_and_drag());
            if strip.clicked() {
                actions.push(Action::FocusComposer);
            }
            if strip.drag_started() {
                actions.push(Action::SweepMessages {
                    anchor: message.id.clone(),
                    to: message.id.clone(),
                });
            }
            reply_on_double_click(&strip, message, actions);
        }
    }
    let mut response = None;
    ui.with_layout(
        Layout::top_down(if own { Align::Max } else { Align::Min }),
        |ui| {
            if with_avatar {
                ui.horizontal_top(|ui| {
                    let (space, _) =
                        ui.allocate_exact_size(Vec2::splat(SENDER_AVATAR), Sense::hover());
                    // Keep bubble content vertically laid out inside the row.
                    ui.vertical(|ui| {
                        response = Some(bubble_frame(
                            ui,
                            view,
                            message,
                            album,
                            show_sender,
                            tailed,
                            max_width,
                            actions,
                        ));
                    });
                    if !show_avatar {
                        return;
                    }
                    // Messages puts the avatar beside the run's last message,
                    // level with its bottom; WhatsApp beside the first, at
                    // its top.
                    let rect = match &response {
                        Some(bubble) => Rect::from_min_size(
                            pos2(
                                space.left(),
                                (bubble.rect.bottom() - SENDER_AVATAR).max(space.top()),
                            ),
                            Vec2::splat(SENDER_AVATAR),
                        ),
                        None => space,
                    };
                    let avatar = interact_visible(ui, rect, id.with("avatar"), Sense::CLICK);
                    theme::focus_outline(ui, avatar.id, rect, SENDER_AVATAR / 2.0);
                    if avatar
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        actions.push(sender_info_action(message));
                    }
                    if ui.is_rect_visible(rect) {
                        let name = (view.names_or)(&message.sender, message.sender_name.as_deref());
                        widgets::paint_avatar(
                            ui,
                            &view.palette,
                            rect,
                            name.trim_start_matches('~'),
                            &message.sender,
                            view.avatars
                                .get(&message.sender)
                                .and_then(|picture| picture.as_deref()),
                        );
                    }
                });
            } else {
                response = Some(bubble_frame(
                    ui,
                    view,
                    message,
                    album,
                    show_sender,
                    tailed,
                    max_width,
                    actions,
                ));
            }
            // An album row carries every member's reactions, each set
            // reacting to its own item.
            let members = album.unwrap_or(std::slice::from_ref(message));
            if members.iter().any(|member| !member.reactions.is_empty()) {
                ui.add_space(-7.0);
                ui.horizontal(|ui| {
                    if with_avatar {
                        ui.add_space(SENDER_AVATAR + 8.0);
                    }
                    for member in members.iter().filter(|member| !member.reactions.is_empty()) {
                        reactions(ui, view, member, actions);
                    }
                });
                ui.add_space(2.0);
            }
        },
    );
    response
}

/// Clamps message-selection drags to the view while the pointer is outside it.
/// This keeps a row under the pointer during edge scrolling. The input hook
/// adjusts positions before egui processes them, using the previous frame's
/// view rectangle.
pub struct SelectionLeash {
    pub view: std::sync::Arc<std::sync::Mutex<Option<Rect>>>,
    pub(super) holding: bool,
}

impl SelectionLeash {
    pub fn new(view: std::sync::Arc<std::sync::Mutex<Option<Rect>>>) -> Self {
        Self {
            view,
            holding: false,
        }
    }
}

impl egui::plugin::Plugin for SelectionLeash {
    fn debug_name(&self) -> &'static str {
        "whatsappbro-selection-leash"
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let Some(view) = *self.view.lock().unwrap_or_else(|p| p.into_inner()) else {
            self.holding = false;
            return;
        };
        // The chat list's resize handle reaches into the view from its left
        // edge, as the scroll bar does on the right. Leashing a drag of the
        // handle pinned the pointer, and the list's edge, just inside the
        // view: stuck at its widest, or growing while dragged left (#239).
        let handle = ctx.global_style().interaction.resize_grab_radius_side;
        let inside = |pos: &egui::Pos2| {
            view.contains(*pos) && pos.x >= view.left() + handle && pos.x < view.right() - 16.0
        };
        let mut gone = Vec::new();
        for (index, event) in input.events.iter_mut().enumerate() {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    ..
                } => {
                    if *pressed {
                        self.holding = inside(pos);
                    } else {
                        if self.holding && !view.contains(*pos) {
                            *pos = clamp_into(*pos, view);
                        }
                        self.holding = false;
                    }
                }
                egui::Event::PointerMoved(pos) if self.holding && !view.contains(*pos) => {
                    *pos = clamp_into(*pos, view);
                }
                // Ignore PointerGone during a drag so selection continues.
                egui::Event::PointerGone if self.holding => gone.push(index),
                _ => {}
            }
        }
        for index in gone.into_iter().rev() {
            input.events.remove(index);
        }
    }
}

pub(super) fn clamp_into(pos: egui::Pos2, view: Rect) -> egui::Pos2 {
    egui::pos2(
        pos.x.clamp(view.left() + 2.0, view.right() - 18.0),
        pos.y.clamp(view.top() + 2.0, view.bottom() - 2.0),
    )
}

/// Builds the transcript row used when copying across messages.
pub(super) fn transcript_row(
    view: &View<'_>,
    message: &Message,
    body: String,
    placements: Vec<String>,
) -> crate::transcript::Row {
    message_copy_row(message, body, placements, view.names_or, view.mention_names)
}

/// Copies whole selected messages, including rows outside the viewport, in
/// conversation order rather than the order in which they were selected.
pub fn selected_text(app: &App) -> Option<String> {
    let (chat, selected) = app.selection.as_ref()?;
    if app.open_chat.as_ref() != Some(chat) {
        return None;
    }
    let conversation = app.conversations.get(chat)?;
    let selected: HashSet<&str> = selected.iter().map(String::as_str).collect();
    let names_or = |id: &str, hint: Option<&str>| app.display_name_or(id, hint);
    let mention_names = |id: &str| app.mention_name(id);
    let lines: Vec<String> = conversation
        .messages
        .iter()
        .filter(|message| selected.contains(message.id.as_str()))
        .map(|message| {
            let text = match &message.content {
                Content::Text { text, .. } | Content::Interactive { text, .. } => text.as_str(),
                Content::Image { caption, .. }
                | Content::Video { caption, .. }
                | Content::Document { caption, .. }
                | Content::StickerPack { caption, .. } => caption.as_deref().unwrap_or_default(),
                _ => "",
            };
            let mentions: Vec<markup::Mention> = message
                .mentions
                .iter()
                .map(|mention| markup::Mention {
                    user: mention.user.clone(),
                    name: mention_names(&mention.id),
                })
                .collect();
            let body = markup::plain(text, &mentions);
            let mut row = message_copy_row(message, body, Vec::new(), &names_or, &mention_names);
            // Content without a transcript marker still needs a useful label.
            if row.body.is_empty() && row.marker.is_none() {
                row.body = message.content.full_summary();
            }
            row.line(&row.body)
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Builds shared transcript metadata for drawn text and whole-message exports.
pub(super) fn message_copy_row(
    message: &Message,
    body: String,
    placements: Vec<String>,
    names_or: &dyn Fn(&str, Option<&str>) -> String,
    mention_names: &dyn Fn(&str) -> String,
) -> crate::transcript::Row {
    let who = if message.from_me {
        mention_names(&message.sender)
    } else {
        names_or(&message.sender, message.sender_name.as_deref())
    };
    let marker = match &message.content {
        Content::Image { .. } => Some("[photo]".to_owned()),
        Content::Video { gif: true, .. } => Some("[GIF]".to_owned()),
        Content::Video { .. } => Some("[video]".to_owned()),
        Content::Audio {
            voice_note: true,
            seconds,
            ..
        } => Some(match seconds {
            Some(seconds) => format!("[voice message, {}]", crate::util::duration(*seconds)),
            None => "[voice message]".to_owned(),
        }),
        Content::Audio { .. } => Some("[audio]".to_owned()),
        Content::Document { file_name, .. } => Some(format!("[document: {file_name}]")),
        Content::Sticker { .. } => Some("[sticker]".to_owned()),
        Content::Location { .. } => Some("[location]".to_owned()),
        Content::LiveLocation { ended, .. } => Some(
            if *ended {
                "[live location ended]"
            } else {
                "[live location]"
            }
            .to_owned(),
        ),
        Content::Contact { display_name, .. } => Some(format!("[contact: {display_name}]")),
        Content::StickerPack { name, .. } => Some(format!("[sticker pack: {name}]")),
        Content::Poll { question, .. } => Some(format!("[poll: {question}]")),
        Content::Interactive {
            card: Some(card), ..
        } if card.image.is_some() || card.carousel.iter().any(|card| card.image.is_some()) => {
            Some("[photo]".to_owned())
        }
        _ => None,
    };
    let reactions = if message.reactions.is_empty() {
        String::new()
    } else {
        let listed: Vec<String> = message
            .reactions
            .iter()
            .map(|reaction| format!("{} {}", reaction.emoji, names_or(&reaction.sender, None)))
            .collect();
        format!(" ({})", listed.join(", "))
    };
    let quote = message.quoted.as_ref().map(|quoted| {
        let name = quoted
            .sender_name
            .clone()
            .unwrap_or_else(|| names_or(&quoted.sender, None));
        let mentions: Vec<markup::Mention> = quoted
            .mentions
            .iter()
            .map(|mention| markup::Mention {
                user: mention.user.clone(),
                name: mention_names(&mention.id),
            })
            .collect();
        let summary = markup::plain(&quoted.summary, &mentions);
        let short: String = summary.chars().take(48).collect();
        let cut = if summary.chars().count() > 48 {
            "…"
        } else {
            ""
        };
        format!("(replying to {name}: \"{short}{cut}\")")
    });
    crate::transcript::Row {
        header: format!("[{}] {}: ", crate::util::copy_stamp(message.timestamp), who),
        body,
        placements,
        marker,
        reactions,
        quote,
    }
}

/// Selection-scroll distance based on pointer proximity to the view edge.
pub fn edge_scroll(pointer: f32, top: f32, bottom: f32) -> f32 {
    const EDGE: f32 = 36.0;
    const PACE: f32 = 0.3;
    if pointer < top + EDGE {
        -(top + EDGE - pointer).min(EDGE * 1.5) * PACE
    } else if pointer > bottom - EDGE {
        (pointer - (bottom - EDGE)).min(EDGE * 1.5) * PACE
    } else {
        0.0
    }
}

/// Whether a chat's header offers to call it: a person's chat calls them, a
/// group's starts a call in the group while group calls are on
/// (`calls::GROUP_CALLS_ENABLED`). Never the chat with ourselves, a channel or
/// a broadcast list.
pub fn callable(chat: &crate::model::Chat, me: Option<&str>) -> bool {
    if chat.is_bot() {
        return false;
    }
    match chat.kind {
        crate::model::ChatKind::Direct => me != Some(chat.id.as_str()),
        crate::model::ChatKind::Group => crate::calls::group_calls_enabled(),
        _ => false,
    }
}

/// A call's menu: calling back, in a chat that can take a call. A group's
/// call is called back in its group while group calls are on; a call among
/// several people with no group behind it cannot be started here.
pub(super) fn call_menu(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &str,
    group: bool,
    actions: &mut Vec<Action>,
) {
    let palette = view.palette;
    let chat = &view.chat.id;
    let back = match view.chat.kind {
        crate::model::ChatKind::Group => crate::calls::group_calls_enabled(),
        crate::model::ChatKind::Direct => !group,
        _ => false,
    };
    if !back {
        let label = crate::i18n::gettext(view.locale, "Group calls happen on the phone");
        let keys_menu = ui
            .ctx()
            .data(|data| data.get_temp::<bool>(keys_menu_id(ui.layer_id().id)))
            .unwrap_or(false);
        if keys_menu {
            // Opened from the keys, the menu's one row takes focus, unavailable,
            // so the reader hears why there is nothing to choose.
            let row = widgets::menu_item_focusable(
                ui,
                &palette,
                Some(Icon::Phone),
                &label,
                &label,
                false,
                true,
            );
            if !ui.is_sizing_pass() {
                ui.ctx().data_mut(|data| {
                    data.insert_temp(menu_first_item_id(chat, message), Some(row.id));
                });
            }
        } else {
            ui.add_enabled_ui(false, |ui| {
                widgets::menu_item(ui, &palette, Some(Icon::Phone), &label);
            });
        }
        return;
    }
    let voice = widgets::menu_item_response(
        ui,
        &palette,
        Some(Icon::Phone),
        &crate::i18n::gettext(view.locale, "Voice call"),
        true,
    );
    // The item a menu opened from the keyboard focuses, as the message
    // menu's Reply; only a pass that draws the menu names it.
    if !ui.is_sizing_pass() {
        ui.ctx().data_mut(|data| {
            data.insert_temp(menu_first_item_id(chat, message), Some(voice.id));
        });
    }
    if voice.clicked() {
        actions.push(Action::StartCall(chat.clone()));
    }
    if widgets::menu_item(
        ui,
        &palette,
        Some(Icon::Video),
        &crate::i18n::gettext(view.locale, "Video call"),
    ) {
        actions.push(Action::StartVideoCall(chat.clone()));
    }
}

/// Starts a reply when the response was double-clicked, as the menu's "Reply".
pub(super) fn reply_on_double_click(response: &egui::Response, message: &Message, actions: &mut Vec<Action>) {
    if response.double_clicked()
        && !matches!(message.content, Content::Revoked | Content::Call { .. })
    {
        actions.push(Action::Reply(message.id.clone()));
    }
}

/// What an album row holds, in words: its photos and videos counted, then
/// the captions drawn under them.
pub(super) fn album_label(view: &View<'_>, members: &[Message]) -> String {
    let videos = members
        .iter()
        .filter(|member| matches!(member.content, Content::Video { .. }))
        .count() as u32;
    let photos = members.len() as u32 - videos;
    let captions: Vec<String> = members
        .iter()
        .filter_map(|member| match &member.content {
            Content::Image { caption, .. } | Content::Video { caption, .. } => caption
                .as_ref()
                .map(|caption| markup::plain(caption, &mentions_of(view, member))),
            _ => None,
        })
        .collect();
    crate::a11y::album_description(view.locale, photos, videos, &captions)
}

/// The id salt of a message row's scope; the scope `Ui`'s unique id is the
/// row's accessibility node.
pub fn message_row_id(chat: &str, message: &str) -> egui::Id {
    egui::Id::new(("message-row", chat, message))
}

/// The open chat's message list: its one Tab stop and its ListBox node.
pub fn messages_list_id(chat: &str) -> egui::Id {
    egui::Id::new(("messages-list", chat))
}

/// Stable message-bubble id used by interaction tests.
pub fn bubble_id(chat: &str, message: &str) -> egui::Id {
    egui::Id::new(("bubble", chat, message))
}

/// Where a voice message's speed chip was drawn, for interaction tests.
pub fn speed_chip_id(chat: &str, message: &str) -> egui::Id {
    egui::Id::new(("speed-chip", chat, message))
}

/// Where a speed choice in a voice message's menu was drawn, for
/// interaction tests.
pub fn speed_button_id(chat: &str, message: &str, speed: f32) -> egui::Id {
    egui::Id::new(("speed", chat, message, speed.to_bits()))
}

/// Draws a playback speed pill labelled with `speed`, highlighted when
/// `active` and faded while that speed is still `preparing`.
pub(super) fn speed_pill(
    ui: &mut egui::Ui,
    view: &View<'_>,
    size: Vec2,
    speed: f32,
    active: bool,
    preparing: bool,
) -> egui::Response {
    let palette = view.palette;
    let label = crate::audio::speed_label(speed);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled(),
            active,
            format!("Playback speed {label}"),
        )
    });
    theme::reveal_focus(&response);
    theme::focus_outline(ui, response.id, rect, rect.height() / 2.0);
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        // The resting fill uses the hover step because incoming bubbles
        // share the resting surface colour.
        let fill = if active {
            palette
                .accent
                .gamma_multiply(if hovered { 0.42 } else { 0.30 })
        } else if hovered {
            palette.surface_active
        } else {
            palette.surface_hover
        };
        ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
        let colour = if active {
            palette.accent
        } else {
            palette.secondary
        };
        let colour = if preparing {
            colour.gamma_multiply(0.5)
        } else {
            colour
        };
        let galley = ui
            .painter()
            .layout_no_wrap(label, theme::medium(11.0), colour);
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, colour);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The message menu's row of every playback speed for a playable voice
/// message, so 1.25x and 1.75x are reachable without cycling.
/// Choosing `speed` for a voice message of `chat`: a chat with its own speed
/// changes that, and any other changes the speed in Settings.
pub(super) fn speed_action(chat: &Chat, speed: f32) -> Action {
    if chat.voice_speed.is_some() {
        Action::SetChatVoiceSpeed {
            chat: chat.id.clone(),
            speed: Some(speed),
        }
    } else {
        Action::SetVoiceSpeed(speed)
    }
}

pub(super) fn speed_menu_row(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    actions: &mut Vec<Action>,
) {
    let speed = view.voice_speed;
    let preparing = view.player.preparing_speed(&message.id);
    widgets::menu_separator(ui, &view.palette);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 28.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(6.0);
            for option in crate::audio::SPEEDS {
                let selected = option == speed;
                let response = speed_pill(
                    ui,
                    view,
                    vec2(44.0, 24.0),
                    option,
                    selected,
                    preparing && selected,
                );
                ui.ctx().data_mut(|data| {
                    data.insert_temp(
                        speed_button_id(&view.chat.id, &message.id, option),
                        response.rect,
                    );
                });
                if response.clicked() {
                    actions.push(speed_action(view.chat, option));
                    ui.close();
                }
            }
        },
    );
}

/// Whether `message` draws without a bubble around it: stickers, round video
/// messages, carousels, and in the Messages style a lone picture.
pub(super) fn bubbleless(palette: &Palette, message: &Message) -> bool {
    matches!(
        &message.content,
        Content::Sticker { .. } | Content::Video { note: true, .. }
    ) || matches!(&message.content, Content::Interactive { card: Some(card), .. } if !card.carousel.is_empty())
        || bare_picture(palette, message)
}

/// Whether `messages[index]` ends its run: the next message is from the other
/// side, another sender, or another day.
pub(super) fn last_of_run(messages: &[Message], index: usize) -> bool {
    let message = &messages[index];
    messages.get(index + 1).is_none_or(|next| {
        !same_run(message, next)
            || crate::util::day_key(message.timestamp) != crate::util::day_key(next.timestamp)
    })
}

/// Whether `messages[index]` is the last bubble of its run, which Messages
/// tails: messages drawn without one after it, a lone photo or a sticker,
/// leave the tail to it.
pub(super) fn last_bubble_of_run(palette: &Palette, messages: &[Message], index: usize) -> bool {
    let message = &messages[index];
    !messages[index + 1..]
        .iter()
        .take_while(|next| {
            same_run(message, next)
                && crate::util::day_key(message.timestamp) == crate::util::day_key(next.timestamp)
        })
        .any(|next| !bubbleless(palette, next))
}

/// Whether `next` continues the run `message` belongs to: the same side,
/// and in a group the same sender.
pub(super) fn same_run(message: &Message, next: &Message) -> bool {
    !matches!(message.content, Content::DisappearingTimer { .. })
        && !matches!(next.content, Content::DisappearingTimer { .. })
        && message.from_me == next.from_me
        && (message.from_me || message.sender == next.sender)
}

/// Room around a bubble's contents: none around a bare or full-bleed media
/// bubble, and macOS balloon insets everywhere else.
pub(super) fn bubble_margin(
    palette: &Palette,
    message: &Message,
    over_picture: bool,
    album: Option<&[Message]>,
) -> Margin {
    let _ = over_picture;
    if bare_picture(palette, message) || (album.is_none() && full_bleed_media(message)) {
        Margin::ZERO
    } else {
        MESSAGES_BUBBLE_MARGIN
    }
}

#[derive(Clone, Copy)]
pub(super) struct ChatAnimBaseline {
    pub(super) primed_pass: u64,
    pub(super) last_drawn_pass: u64,
    pub(super) newest_seen_ts: i64,
}

pub(super) fn chat_message_is_fresh(
    ctx: &egui::Context,
    chat: &str,
    timestamp: i64,
    own: bool,
    status: crate::model::Delivery,
) -> bool {
    if own && status == crate::model::Delivery::Pending {
        return true;
    }
    if crate::motion::screen_reader_attached(ctx) {
        return false;
    }
    let now = ctx.input(|input| input.time);
    let pass = ctx.cumulative_pass_nr();
    let key = egui::Id::new(("chat-bubble-baseline", chat));
    ctx.data_mut(|data| {
        let mut baseline = data
            .get_temp::<ChatAnimBaseline>(key)
            .unwrap_or(ChatAnimBaseline {
                primed_pass: pass,
                last_drawn_pass: pass,
                newest_seen_ts: timestamp,
            });
        if baseline.last_drawn_pass + 4 < pass {
            baseline = ChatAnimBaseline {
                primed_pass: pass,
                last_drawn_pass: pass,
                newest_seen_ts: timestamp,
            };
        }
        let fresh =
            now > 0.0 && pass > baseline.primed_pass && timestamp >= baseline.newest_seen_ts;
        baseline.last_drawn_pass = pass;
        baseline.newest_seen_ts = baseline.newest_seen_ts.max(timestamp);
        data.insert_temp(key, baseline);
        fresh
    })
}

#[derive(Clone, Copy)]
pub(super) struct BubblePopState {
    pub(super) start: Option<f64>,
    pub(super) settled: bool,
}

pub(super) fn bubble_send_pop(ctx: &egui::Context, id: egui::Id, fresh: bool) -> (f32, f32) {
    if crate::motion::screen_reader_attached(ctx) {
        return (1.0, 1.0);
    }
    let now = ctx.input(|input| input.time);
    let state = ctx.data_mut(|data| {
        if let Some(existing) = data.get_temp::<BubblePopState>(id) {
            existing
        } else {
            let initial = BubblePopState {
                start: fresh.then_some(now),
                settled: !fresh,
            };
            data.insert_temp(id, initial);
            initial
        }
    });
    if state.settled {
        return (1.0, 1.0);
    }
    let Some(start) = state.start else {
        return (1.0, 1.0);
    };
    let raw = ((now - start) / 0.26).clamp(0.0, 1.0) as f32;
    if raw >= 1.0 {
        ctx.data_mut(|data| {
            data.insert_temp(
                id,
                BubblePopState {
                    start: None,
                    settled: true,
                },
            )
        });
        (1.0, 1.0)
    } else {
        crate::motion::request_frame(ctx);
        (
            crate::motion::ease_out_cubic(raw),
            crate::motion::ease_spring(raw),
        )
    }
}

pub(super) fn pop_bubble_rect(rect: Rect, own: bool, pop: f32) -> Rect {
    if pop >= 0.999 {
        return rect;
    }
    let scale = 0.82 + 0.18 * pop;
    let anchor_x = if own { rect.right() } else { rect.left() };
    let anchor_y = rect.bottom();
    Rect::from_min_max(
        pos2(
            anchor_x + (rect.left() - anchor_x) * scale,
            anchor_y + (rect.top() - anchor_y) * scale,
        ),
        pos2(
            anchor_x + (rect.right() - anchor_x) * scale,
            anchor_y + (rect.bottom() - anchor_y) * scale,
        ),
    )
}

/// Draws a message bubble and its menu.
#[allow(clippy::too_many_arguments)]
pub(super) fn bubble_frame(
    ui: &mut egui::Ui,
    view: &View<'_>,
    message: &Message,
    album: Option<&[Message]>,
    show_sender: bool,
    tailed: bool,
    max_width: f32,
    actions: &mut Vec<Action>,
) -> egui::Response {
    let palette = view.palette;
    let own = message.from_me;
    let fill = if bubbleless(&palette, message) {
        Color32::TRANSPARENT
    } else if own {
        palette.bubble_out
    } else {
        palette.bubble_in
    };
    // Register the bubble from its previous rect before its contents so inner
    // links, quotes, and attachments win clicks. The bubble handles right-click.
    let bubble_id = bubble_id(&view.chat.id, &message.id);
    // Store the final rect separately. Reusing the early response would keep
    // the first frame's rect.
    let viewport = ui
        .ctx()
        .data(|data| data.get_temp::<Rect>(transcript_band_id()))
        .unwrap_or_else(|| ui.clip_rect());
    let rect_id = bubble_id.with("rect");
    let previous = ui.ctx().data(|data| data.get_temp::<Rect>(rect_id));
    let early = previous.and_then(|rect| {
        let shown = rect.intersect(viewport);
        shown
            .is_positive()
            .then(|| ui.interact(shown, bubble_id, Sense::CLICK))
    });
    // Painted once the contents are measured, beneath them.
    let backdrop = ui.painter().add(egui::Shape::Noop);
    let tail = (tailed && fill != Color32::TRANSPARENT).then_some(if own {
        widgets::Side::Right
    } else {
        widgets::Side::Left
    });
    // A picture without a caption carries its time over its corner, so
    // the bubble closes under it as evenly as it opens above it.
    let over_picture = album.is_none() && time_over_picture(message);
    let full_bleed = album.is_none() && full_bleed_media(message);
    let has_top_chrome =
        (show_sender && view.chat.is_group()) || message.forwarded || message.quoted.is_some();
    let has_bottom_chrome = !over_picture
        || matches!(
            message.content,
            Content::Image {
                caption: Some(_),
                ..
            } | Content::Video {
                caption: Some(_),
                ..
            } | Content::Poll { .. }
                | Content::Interactive { card: Some(_), .. }
        );
    let corners = if full_bleed {
        media_corners(&palette, message, has_top_chrome, has_bottom_chrome)
    } else {
        CornerRadius::same(picture_radius(&palette, message).round() as u8)
    };
    let is_fresh_bubble = chat_message_is_fresh(
        ui.ctx(),
        &view.chat.id,
        message.timestamp,
        own,
        message.status,
    );
    let (fade, pop) = bubble_send_pop(ui.ctx(), bubble_id.with("send-pop"), is_fresh_bubble);
    let alpha = fade;
    let mut tiles: Vec<(Rect, String)> = Vec::new();
    let mut media_top_y: Option<f32> = None;
    let inner = ui
        .scope(|ui| {
            if alpha < 0.999 {
                ui.multiply_opacity(alpha);
            }
            Frame::new()
                .inner_margin(bubble_margin(&palette, message, over_picture, album))
                .show(ui, |ui| {
                    ui.set_max_width(max_width);
                    ui.spacing_mut().item_spacing.y = if full_bleed { 0.0 } else { 4.0 };
                    let mut forwarded = None;
                    let inset = if full_bleed || bare_picture(&palette, message) {
                        if full_bleed { 0.0 } else { 20.0 }
                    } else {
                        MESSAGES_BUBBLE_MARGIN.sum().x
                    };
                    let cap = ((max_width - inset).min(ui.available_width())).max(0.0);
                    let last = album
                        .and_then(|messages| messages.last())
                        .unwrap_or(message);
                    // An album's footer is its last member's, marks included.
                    let starred = view.starred.is_some_and(|ids| ids.contains(&last.id));
                    let pinned = view.pins.is_some_and(|ids| ids.contains(&last.id));
                    let reserve = footer_width(ui, last, starred, pinned);
                    let settled = album
                        .map(|_| CARD_WIDTH.min(cap))
                        .or_else(|| settled_width(ui, view, message, cap));
                    let draw_top_header = |ui: &mut egui::Ui,
                                           actions: &mut Vec<Action>,
                                           forwarded: &mut Option<(
                        Rect,
                        std::sync::Arc<egui::Galley>,
                    )>| {
                        if show_sender && view.chat.is_group() {
                            let name =
                                (view.names_or)(&message.sender, message.sender_name.as_deref());
                            let response = widgets::rich_text(
                                ui,
                                &name,
                                theme::semibold(13.0),
                                palette.sender(crate::util::hue(&message.sender)),
                            );
                            let response = interact_visible(
                                ui,
                                response.rect,
                                ui.id().with(("sender", &message.id)),
                                Sense::CLICK,
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                            ui.ctx().data_mut(|data| {
                                data.insert_temp(bubble_id.with("sender"), response.rect)
                            });
                            if response.clicked() {
                                actions.push(sender_info_action(message));
                            }
                        } else {
                            // A name from an earlier frame must not trim the text's
                            // click target below.
                            ui.ctx()
                                .data_mut(|data| data.remove::<Rect>(bubble_id.with("sender")));
                        }
                        // Reserve the label's line now and paint it once the contents
                        // are measured, at their start: an own bubble lays out from the
                        // right, and its width is known only then.
                        *forwarded = message.forwarded.then(|| forwarded_label(ui, &palette));
                    };
                    if full_bleed && has_top_chrome {
                        let top_pad = Margin {
                            left: MESSAGES_BUBBLE_MARGIN.left,
                            right: MESSAGES_BUBBLE_MARGIN.right,
                            top: MESSAGES_BUBBLE_MARGIN.top,
                            bottom: 4,
                        };
                        Frame::new().inner_margin(top_pad).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            draw_top_header(ui, actions, &mut forwarded);
                            if let Some(quoted) = &message.quoted {
                                let q_width = (settled.unwrap_or(CARD_WIDTH.min(cap))
                                    - top_pad.sum().x)
                                    .max(0.0);
                                quote_block(ui, view, message, quoted, q_width, actions);
                            }
                        });
                        media_top_y = Some(ui.cursor().top());
                    } else {
                        draw_top_header(ui, actions, &mut forwarded);
                    }
                    let slot = if let Some(messages) = album {
                        let mut quoted_targets = HashMap::new();
                        let mut quotes: Vec<(&Message, &crate::model::Quoted)> = Vec::new();
                        for member in messages {
                            if let Some(quoted) = &member.quoted {
                                // WhatsApp can repeat the same reply on every album
                                // item. Show each target once, keeping distinct replies.
                                let target = (
                                    quoted.chat.as_deref().unwrap_or(&view.chat.id),
                                    quoted.id.as_str(),
                                    quoted.sender.as_str(),
                                );
                                let index = *quoted_targets.entry(target).or_insert_with(|| {
                                    quotes.push((member, quoted));
                                    quotes.len() - 1
                                });
                                // Keep targets in their first-seen order, but let a
                                // later copy supply text missing from the first one.
                                if quotes[index].1.summary.trim().is_empty()
                                    && !quoted.summary.trim().is_empty()
                                {
                                    quotes[index] = (member, quoted);
                                }
                            }
                        }
                        for (member, quoted) in quotes {
                            quote_block(ui, view, member, quoted, settled.unwrap_or(cap), actions);
                        }
                        tiles = album_content(ui, view, messages, settled.unwrap_or(cap), actions);
                        None
                    } else {
                        match settled {
                            Some(width) => {
                                if !full_bleed && let Some(quoted) = &message.quoted {
                                    quote_block(ui, view, message, quoted, width, actions);
                                }
                                content(
                                    ui, view, message, width, reserve, corners, full_bleed, actions,
                                )
                            }
                            None => content(
                                ui, view, message, cap, reserve, corners, full_bleed, actions,
                            ),
                        }
                    };
                    if over_picture && let Some(picture) = slot {
                        let footer_rect = if video_controls_visible(ui, view, message, picture) {
                            picture.with_max_y((picture.bottom() - 32.0).max(picture.top()))
                        } else {
                            picture
                        };
                        footer_over_picture(
                            ui,
                            view,
                            message,
                            footer_rect,
                            starred,
                            pinned,
                            actions,
                        );
                    } else if full_bleed && slot.is_none() {
                        Frame::new()
                            .inner_margin(Margin {
                                left: MESSAGES_BUBBLE_MARGIN.left,
                                right: MESSAGES_BUBBLE_MARGIN.right,
                                top: 2,
                                bottom: MESSAGES_BUBBLE_MARGIN.bottom,
                            })
                            .show(ui, |ui| {
                                footer(ui, view, last, None, starred, pinned, actions);
                            });
                    } else {
                        footer(ui, view, last, slot, starred, pinned, actions);
                    }
                    if matches!(message.content, Content::Poll { .. }) {
                        super::polls::results_button(
                            ui,
                            &palette,
                            view.locale,
                            message,
                            settled.unwrap_or(cap),
                            actions,
                        );
                    }
                    if let Content::Interactive {
                        card: Some(card), ..
                    } = &message.content
                    {
                        interactive_buttons(
                            ui,
                            view,
                            message,
                            card,
                            settled.unwrap_or(cap),
                            actions,
                        );
                    }
                    if let Some((reserved, galley)) = forwarded {
                        let left = ui.min_rect().left()
                            + if full_bleed && has_top_chrome {
                                f32::from(MESSAGES_BUBBLE_MARGIN.left)
                            } else {
                                0.0
                            };
                        let at = pos2(left, reserved.top());
                        let painted = paint_forwarded_label(ui, &palette, at, galley);
                        ui.ctx().data_mut(|data| {
                            data.insert_temp(bubble_id.with("forwarded"), painted);
                        });
                    }
                })
        })
        .inner;
    if fill != Color32::TRANSPARENT && ui.is_rect_visible(inner.response.rect) {
        let pop_rect = pop_bubble_rect(inner.response.rect, own, pop);
        let media_edges = if full_bleed && !has_bottom_chrome {
            match &message.content {
                Content::Image { media, .. } => media
                    .path
                    .as_deref()
                    .and_then(|path| image_edge_colors(ui.ctx(), path)),
                _ => None,
            }
        } else {
            None
        };
        let shape = if let Some(edges) = media_edges {
            let header_cap = if has_top_chrome {
                let scale = if pop >= 0.999 { 1.0 } else { 0.82 + 0.18 * pop };
                let top_offset = media_top_y
                    .map(|y| (y - inner.response.rect.top()).max(0.0))
                    .unwrap_or(0.0);
                let split_y = pop_rect.top()
                    + (top_offset + f32::from(widgets::MESSAGES_BUBBLE_RADIUS) + 2.0) * scale;
                Some((split_y, fill))
            } else {
                None
            };
            widgets::media_bubble_shape(
                pop_rect,
                header_cap,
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
                fill,
                tail,
                ui.ctx().pixels_per_point(),
                // The transcript's viewport: own balloons shade down it.
                ui.clip_rect().y_range(),
            )
        };
        ui.painter().set(backdrop, shape);
    }
    ui.ctx()
        .data_mut(|data| data.insert_temp(rect_id, inner.response.rect));
    let bubble = early.unwrap_or_else(|| {
        let shown = inner.response.rect.intersect(viewport);
        if shown.is_positive() {
            ui.interact(shown, bubble_id, Sense::CLICK)
        } else {
            ui.interact(inner.response.rect, bubble_id, Sense::hover())
        }
    });
    if view.selecting {
        return bubble;
    }
    theme::reveal_focus(&bubble);
    theme::focus_outline(ui, bubble.id, inner.response.rect, 10.0);
    if ui.ctx().data(|data| {
        data.get_temp::<bool>(theme::keyboard_focus_id())
            .unwrap_or(false)
    }) && let Some(focused) = ui
        .memory(|memory| memory.focused())
        .and_then(|id| ui.ctx().read_response(id))
        && (focused.id == bubble.id || inner.response.rect.contains(focused.rect.center()))
    {
        view.keyboard_navigation.set(true);
        if focused.gained_focus() && !ui.clip_rect().contains_rect(focused.rect) {
            ui.scroll_to_rect_animation(
                inner.response.rect.expand(4.0),
                None,
                egui::style::ScrollAnimation::none(),
            );
        }
    }
    // The context menu stays open beside the picker only when the picker came
    // from the menu itself.
    let reacting = view.reaction_menu && view.reaction == Some(message.id.as_str());
    // Inner widgets own their clicks, so this fires only on the bubble's padding
    // and footer. Double-click on the body keeps selecting the word.
    reply_on_double_click(&bubble, message, actions);

    reaction_affordance(ui, view, message, &bubble, &tiles, actions);
    // Read right-click from input because inner widgets own their responses.
    // The whole row counts, the empty strip beside the bubble included, as in
    // other messaging apps (#240). Count only the part inside the transcript's
    // viewport: the chat header shares this layer, and a bubble scrolled under
    // it is hidden there. Open only when no floating layer covers the chat
    // panel.
    let viewport = ui
        .ctx()
        .data(|data| data.get_temp::<Rect>(transcript_band_id()))
        .unwrap_or_else(|| ui.clip_rect());
    let shown =
        Rect::from_x_y_ranges(viewport.x_range(), bubble.rect.y_range()).intersect(viewport);
    let right_clicked = ui.input(|input| {
        input.pointer.secondary_clicked()
            && input
                .pointer
                .interact_pos()
                .is_some_and(|pos| shown.contains(pos))
    }) && ui
        .input(|input| input.pointer.interact_pos())
        .is_some_and(|pos| {
            ui.ctx()
                .layer_id_at(pos)
                .is_none_or(|layer| layer == bubble.layer_id)
        });
    // In an album the menu belongs to the member under the pointer, so a
    // reply, reaction, forward or deletion reaches that item, not the first.
    let target_id = bubble_id.with("album-target");
    if album.is_some() && right_clicked {
        let pointer = ui.input(|input| input.pointer.interact_pos());
        let hit = tiles
            .iter()
            .find(|(rect, _)| pointer.is_some_and(|pos| rect.contains(pos)))
            .map(|(_, id)| id.clone());
        ui.ctx().data_mut(|data| {
            if let Some(id) = hit {
                data.insert_temp(target_id, id);
            } else {
                data.remove::<String>(target_id);
            }
        });
    }
    if let Some(members) = album
        && let Some(opened) = view.open_menu
        && members.iter().any(|member| member.id == opened)
    {
        ui.ctx()
            .data_mut(|data| data.insert_temp(target_id, opened.to_owned()));
    }
    let menu_target = album
        .and_then(|members| {
            let id = ui.ctx().data(|data| data.get_temp::<String>(target_id))?;
            members.iter().find(|member| member.id == id)
        })
        .unwrap_or(message);
    let force_menu = match album {
        Some(members) => view
            .open_menu
            .is_some_and(|opened| members.iter().any(|member| member.id == opened)),
        None => view.open_menu == Some(message.id.as_str()),
    };
    let reacting = reacting
        || (album.is_some()
            && view.reaction_menu
            && view.reaction == Some(menu_target.id.as_str()));
    let width = menu_width(ui, view.locale, view.reaction_emoji, menu_target);
    let keyboard_clicked =
        bubble.clicked() && bubble.has_focus() && !ui.input(|input| input.pointer.any_click());
    let popup_id = bubble_id.with("popup");
    let was_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    // A menu opened without the pointer stays beside its message for as
    // long as it is open, not only in the frame that opened it: the
    // pointer-anchored placement has no position to go to.
    let at_message_id = bubble_id.with("menu-at-message");
    let at_message = force_menu
        || keyboard_clicked
        || (was_open
            && !right_clicked
            && ui
                .ctx()
                .data(|data| data.get_temp::<bool>(at_message_id))
                .unwrap_or(false));
    // Opened by the message list's keys: focus goes into the menu, stays in
    // it, and returns to the list when it closes. True while the first item
    // is still to be focused.
    let from_keys_id = bubble_id.with("menu-from-keys");
    if force_menu {
        // Opened once: from here on the menu closes as any menu does.
        actions.push(Action::MessageMenuOpened);
        let keyboard = ui.ctx().data(|data| {
            data.get_temp::<bool>(theme::keyboard_focus_id())
                .unwrap_or(false)
        });
        if keyboard {
            ui.ctx()
                .data_mut(|data| data.insert_temp(from_keys_id, true));
        }
    }
    let from_keys = ui.ctx().data(|data| data.get_temp::<bool>(from_keys_id));
    // Whether keyboard focus is on one of the menu's items (true), on a
    // widget elsewhere (false), or on nothing drawn (None, as between two
    // items while Tab moves on).
    let focus_in_menu = |ctx: &egui::Context| {
        ctx.memory(|memory| memory.focused())
            .and_then(|id| ctx.read_response(id))
            .map(|response| response.layer_id.id == popup_id)
    };
    if from_keys == Some(false) && was_open && !reacting && focus_in_menu(ui.ctx()) == Some(true) {
        // Up and Down walk the items in order and wrap, as Tab does, as in
        // any desktop menu. egui's own arrow moves go to the nearest widget
        // on screen, which can be one under the menu.
        let step = ui.ctx().input_mut(|input| {
            if super::keys::take_plain(input, egui::Key::ArrowDown) {
                Some(egui::FocusDirection::Next)
            } else if super::keys::take_plain(input, egui::Key::ArrowUp) {
                Some(egui::FocusDirection::Previous)
            } else {
                None
            }
        });
        if let Some(step) = step {
            ui.memory_mut(|memory| memory.move_focus(step));
        }
    }
    // Opened from the keys, the menu also lists what only a click reaches
    // in the bubble (`inner_entries`), and is wide enough for it. A menu
    // opened with the pointer is as it was.
    let keys_menu = from_keys.is_some();
    ui.ctx()
        .data_mut(|data| data.insert_temp(keys_menu_id(popup_id), keys_menu));
    let width = if keys_menu {
        let labels: Vec<String> = inner_entries(view, menu_target)
            .into_iter()
            .map(|entry| entry.label)
            .collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        width.max(widgets::menu_width(ui, &labels, true))
    } else {
        width
    };
    let open = if right_clicked || force_menu || reacting || keyboard_clicked {
        Some(egui::SetOpenCommand::Bool(true))
    } else if bubble.clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    // egui gives a popup's background a focusable sense, a nameless Tab
    // stop; it only needs the clicks.
    let popup = egui::Popup::menu(&bubble)
        .sense(Sense::CLICK)
        .open_memory(open)
        .close_behavior(if reacting {
            egui::PopupCloseBehavior::IgnoreClicks
        } else {
            egui::PopupCloseBehavior::CloseOnClickOutside
        })
        .width(width)
        .frame(widgets::glass_menu_frame(&palette, 6, 13));
    let popup = if reacting {
        // Keep the menu next to the picker, anchored to this message rather
        // than whichever pointer position happened to open the emoji grid.
        let screen = ui.ctx().content_rect();
        let menu = ui
            .ctx()
            .data(|data| data.get_temp::<Rect>(bubble_id.with("menu-rect")))
            .unwrap_or(bubble.rect);
        let x = menu.left().clamp(
            screen.left() + 8.0,
            (screen.right() - width - 468.0).max(screen.left() + 8.0),
        );
        popup.at_position(pos2(x, menu.top()))
    } else if at_message {
        popup.at_position(bubble.rect.left_top() + vec2(12.0, 8.0))
    } else {
        popup.at_pointer_fixed()
    };
    let menu = popup.show(|ui| {
        widgets::with_glass_popup(ui, &palette, 6.0, 13.0, |ui| {
            context_menu(ui, view, menu_target, MenuOrigin::Chat, actions);
        });
    });
    if let Some(menu) = &menu {
        ui.ctx()
            .data_mut(|data| data.insert_temp(bubble_id.with("menu-rect"), menu.response.rect));
    }
    let mut open_now = egui::Popup::is_id_open(ui.ctx(), popup_id);
    if let Some(focus_pending) = from_keys {
        if open_now && !focus_pending && !reacting && focus_in_menu(ui.ctx()) == Some(false) {
            // A shortcut (Ctrl+L, Ctrl+K, Alt+2) took focus out of the menu:
            // it closes, as a desktop menu does when focus leaves, rather
            // than staying open unseen and holding on to the arrows, Tab and
            // the next Escape. Focus stays where the shortcut put it.
            egui::Popup::close_id(ui.ctx(), popup_id);
            open_now = false;
            ui.ctx().data_mut(|data| data.remove::<bool>(from_keys_id));
        } else if !open_now {
            ui.ctx().data_mut(|data| data.remove::<bool>(from_keys_id));
            // Closed in this pass by Escape or a chosen item: back to the
            // message list, drawn earlier in this pass. A click elsewhere
            // keeps the focus it gave. A menu that went away unseen, its
            // message not drawn (another chat, Settings), returns nothing:
            // focus has moved on since.
            if was_open
                && !ui.input(|input| input.pointer.any_pressed() || input.pointer.any_click())
            {
                let item = ui.memory(|memory| memory.focused());
                super::overlay::hand_back(ui.ctx(), messages_list_id(&view.chat.id), item);
            }
        } else if let Some(menu) = &menu
            && !reacting
        {
            // Tab stays among the menu's items. Not beside the reaction
            // picker, whose own layer must keep its focus.
            ui.memory_mut(|memory| memory.set_modal_layer(menu.response.layer_id));
            // The first item, drawn in this pass, takes focus once.
            if focus_pending
                && let Some(first) = ui
                    .ctx()
                    .data(|data| {
                        data.get_temp::<Option<egui::Id>>(menu_first_item_id(
                            &view.chat.id,
                            &menu_target.id,
                        ))
                    })
                    .flatten()
            {
                ui.memory_mut(|memory| memory.request_focus(first));
                ui.ctx()
                    .data_mut(|data| data.insert_temp(from_keys_id, false));
            }
        }
    }
    if at_message || was_open {
        ui.ctx().data_mut(|data| {
            if at_message && open_now {
                data.insert_temp(at_message_id, true);
            } else {
                data.remove::<bool>(at_message_id);
            }
        });
    }
    // Keep the target explicit for every menu action, not just the emoji
    // picker. Paint in the message layer so the menu itself remains above it.
    if open_now {
        ui.painter().rect_stroke(
            inner.response.rect.expand(2.0),
            12.0,
            Stroke::new(theme::FOCUS_STROKE_WIDTH, palette.accent),
            egui::StrokeKind::Outside,
        );
    }
    if reacting && !egui::Popup::is_id_open(ui.ctx(), bubble_id.with("popup")) {
        actions.push(Action::ClosePicker);
    }
    // This frame's final rect, for later scrolling, with the bubble's own
    // clicks: the frame alone only senses hover, so a Ctrl-click to select
    // or a click to add to a selection would never register.
    inner.response.union(bubble)
}
