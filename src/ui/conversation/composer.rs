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
use super::uploads::{strip_frame, strip_gap, suggestion_frame, STRIP_GAP, SUGGESTION_INSET, SUGGESTION_ROW_RADIUS};

pub(super) fn standalone_trigger(text: &str, cursor: usize, trigger: char) -> Option<usize> {
    let cursor = text
        .char_indices()
        .nth(cursor)
        .map_or(text.len(), |(at, _)| at);
    let (at, found) = text[..cursor].char_indices().next_back()?;
    if found != trigger {
        return None;
    }
    (at == 0
        || text[..at]
            .chars()
            .next_back()
            .is_some_and(|character| !character.is_alphanumeric()))
    .then_some(at)
}

/// Active mention query from its `@` through the current text cursor.
pub(super) fn active_mention(text: &str, start: Option<usize>, cursor: usize) -> Option<(usize, &str)> {
    let start = start?;
    let end = text
        .char_indices()
        .nth(cursor)
        .map_or(text.len(), |(at, _)| at);
    let query = text.get(start.checked_add(1)?..end)?;
    (!query.contains(['@', '\n'])).then_some((end, query))
}

/// Active emoji query from its `:` through the current text cursor. Spaces
/// and punctuation end autocomplete without changing what the user typed.
pub(super) fn active_emoji(text: &str, start: Option<usize>, cursor: usize) -> Option<(usize, &str)> {
    let start = start?;
    let after = start.checked_add(1)?;
    if text.get(start..after) != Some(":") {
        return None;
    }
    let end = text
        .char_indices()
        .nth(cursor)
        .map_or(text.len(), |(at, _)| at);
    let query = text.get(after..end)?;
    query
        .chars()
        .all(|character| character.is_alphanumeric() || matches!(character, '_' | '-' | '+'))
        .then_some((end, query))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EmojiSuggestion {
    pub(super) emoji: &'static str,
    pub(super) shortcode: String,
    pub(super) name: &'static str,
}

pub(super) fn emoji_match_score(emoji: &emojis::Emoji, query: &str) -> Option<u8> {
    let name = emoji.name();
    let shortcodes = emoji.shortcodes();
    if shortcodes.clone().any(|code| code == query) {
        Some(0)
    } else if shortcodes.clone().any(|code| code.starts_with(query)) {
        Some(1)
    } else if name == query {
        Some(2)
    } else if name.starts_with(query)
        || name
            .split([' ', '-', '_'])
            .any(|word| word.starts_with(query))
    {
        Some(3)
    } else if shortcodes.clone().any(|code| code.contains(query)) {
        Some(4)
    } else if name.contains(query) {
        Some(5)
    } else {
        None
    }
}

pub(super) fn emoji_suggestion(emoji: &'static emojis::Emoji) -> EmojiSuggestion {
    let shortcode = emoji
        .shortcode()
        .map_or_else(|| emoji.name().replace([' ', '-'], "_"), str::to_owned);
    EmojiSuggestion {
        emoji: emoji.as_str(),
        shortcode: format!(":{shortcode}:"),
        name: emoji.name(),
    }
}

/// Completions for `:query`. `emojis::iter` yields each emoji once, and a
/// skin-tone-capable one such as 👍 reports `Some(SkinTone::Default)`.
pub(super) fn emoji_candidates(app: &App, query: &str) -> Vec<EmojiSuggestion> {
    const LIMIT: usize = 6;
    let query = query.to_lowercase();
    let mut seen = HashSet::new();
    if query.is_empty() {
        let recent = app
            .settings
            .recent_emoji
            .iter()
            .filter_map(|emoji| crate::emoji::lookup(emoji))
            .chain(crate::emoji::catalogue())
            .filter(|emoji| seen.insert(emoji.as_str()))
            .take(LIMIT)
            .map(emoji_suggestion)
            .collect();
        return recent;
    }

    let mut found: Vec<_> = crate::emoji::catalogue()
        .enumerate()
        .filter_map(|(order, emoji)| {
            emoji_match_score(emoji, &query).map(|score| (score, order, emoji))
        })
        .collect();
    found.sort_by_key(|(score, order, _)| (*score, *order));
    found
        .into_iter()
        .filter(|(_, _, emoji)| seen.insert(emoji.as_str()))
        .take(LIMIT)
        .map(|(_, _, emoji)| emoji_suggestion(emoji))
        .collect()
}

pub(super) fn take_plain_key(ui: &mut egui::Ui, key: Key) -> bool {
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

/// Slack-style emoji suggestions above the composer. The composer keeps
/// focus, so ordinary typing continues refining the query.
pub(super) fn emoji_suggestions(app: &mut App, ui: &mut egui::Ui, field: egui::Id) {
    let cursor = egui::TextEdit::load_state(ui.ctx(), field)
        .and_then(|state| state.cursor.char_range())
        .map(|range| range.primary.index.0)
        .unwrap_or_else(|| app.composer.chars().count());
    let Some((end, query)) = active_emoji(&app.composer, app.emoji_start, cursor) else {
        app.emoji_start = None;
        return;
    };
    let start = app.emoji_start.expect("checked above");
    let candidates = emoji_candidates(app, query);
    if candidates.is_empty() {
        return;
    }

    let down = take_plain_key(ui, Key::ArrowDown);
    let up = take_plain_key(ui, Key::ArrowUp);
    if down {
        app.emoji_selected = (app.emoji_selected + 1) % candidates.len();
    }
    if up {
        app.emoji_selected = (app.emoji_selected + candidates.len() - 1) % candidates.len();
    }
    app.emoji_selected = app.emoji_selected.min(candidates.len() - 1);
    let submit = take_plain_key(ui, Key::Enter) || take_plain_key(ui, Key::Tab);
    let mut picked = submit.then(|| candidates[app.emoji_selected].clone());
    let palette = app.palette;

    let list = widgets::raised(ui, &palette, suggestion_frame(&palette), |ui| {
        let row_height = 36.0;
        ui.spacing_mut().item_spacing.y = 0.0;
        for (index, candidate) in candidates.iter().enumerate() {
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
            if index == app.emoji_selected {
                ui.painter().rect_filled(
                    rect,
                    SUGGESTION_ROW_RADIUS,
                    palette.accent.gamma_multiply(0.18),
                );
                ui.painter().rect_stroke(
                    rect,
                    SUGGESTION_ROW_RADIUS,
                    Stroke::new(1.0, palette.accent),
                    egui::StrokeKind::Inside,
                );
            } else if response.hovered() {
                ui.painter()
                    .rect_filled(rect, SUGGESTION_ROW_RADIUS, palette.surface_hover);
            }

            let emoji = widgets::line(
                ui,
                candidate.emoji,
                theme::regular(22.0),
                palette.text,
                30.0,
                1,
            );
            emoji.paint(
                ui,
                pos2(rect.left() + 6.0, rect.center().y - emoji.size().y / 2.0),
                palette.text,
            );
            let shortcode = widgets::line(
                ui,
                &candidate.shortcode,
                theme::medium(13.0),
                palette.text,
                (rect.width() * 0.4).max(100.0),
                1,
            );
            let text_x = rect.left() + 42.0;
            shortcode.paint(
                ui,
                pos2(text_x, rect.center().y - shortcode.size().y / 2.0),
                palette.text,
            );
            let name_x = text_x + shortcode.size().x + 12.0;
            let name = widgets::line(
                ui,
                candidate.name,
                theme::regular(12.5),
                palette.secondary,
                (rect.right() - name_x - 8.0).max(0.0),
                1,
            );
            name.paint(
                ui,
                pos2(name_x, rect.center().y - name.size().y / 2.0),
                palette.secondary,
            );
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                app.emoji_selected = index;
                picked = Some(candidate.clone());
            }
        }
    });
    ui.ctx()
        .data_mut(|data| data.insert_temp(suggestion_list_id(), list.response.rect));
    strip_gap(ui);
    if let Some(candidate) = picked {
        app.actions.push(Action::InsertEmojiCompletion {
            emoji: candidate.emoji.to_owned(),
            start,
            end,
        });
    }
}

/// Group-member suggestions above the composer.
pub(super) fn mention_picker(app: &mut App, ui: &mut egui::Ui, chat: &Chat, field: egui::Id) {
    let cursor = egui::TextEdit::load_state(ui.ctx(), field)
        .and_then(|state| state.cursor.char_range())
        .map(|range| range.primary.index.0)
        .unwrap_or_else(|| app.composer.chars().count());
    let Some((end, query)) = active_mention(&app.composer, app.mention_start, cursor) else {
        app.mention_start = None;
        return;
    };
    let start = app.mention_start.expect("checked above");
    let candidates = app.mention_candidates(chat, query);
    if candidates.is_empty() {
        return;
    }
    let down = take_plain_key(ui, Key::ArrowDown);
    let up = take_plain_key(ui, Key::ArrowUp);
    if down {
        app.mention_selected = (app.mention_selected + 1) % candidates.len();
    }
    if up {
        app.mention_selected = (app.mention_selected + candidates.len() - 1) % candidates.len();
    }
    app.mention_selected = app.mention_selected.min(candidates.len() - 1);
    let submit = take_plain_key(ui, Key::Enter) || take_plain_key(ui, Key::Tab);
    let mut picked = submit.then(|| candidates[app.mention_selected].clone());
    let palette = app.palette;
    let everyone_alias = crate::mentions::everyone_alias(app.locale);

    let list = widgets::raised(ui, &palette, suggestion_frame(&palette), |ui| {
        let row_height = 38.0;
        egui::ScrollArea::vertical()
            .id_salt("mention-members")
            .max_height(row_height * candidates.len().min(5) as f32)
            .auto_shrink([false, true])
            .show_rows(ui, row_height, candidates.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    let (id, label) = &candidates[index];
                    let (rect, response) = ui.allocate_exact_size(
                        vec2(ui.available_width(), row_height),
                        Sense::click(),
                    );
                    if index == app.mention_selected || response.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            SUGGESTION_ROW_RADIUS,
                            palette.surface_hover,
                        );
                    }
                    let avatar = Rect::from_center_size(
                        pos2(rect.left() + 19.0, rect.center().y),
                        Vec2::splat(28.0),
                    );
                    let everyone = id == crate::mentions::ALL_ID;
                    if everyone {
                        ui.painter().circle_filled(
                            avatar.center(),
                            avatar.width() / 2.0,
                            palette.avatar(crate::util::hue(id)),
                        );
                        theme::paint_icon(
                            ui,
                            Icon::Users,
                            avatar,
                            avatar.width() * 0.5,
                            Color32::WHITE,
                        );
                    } else {
                        let picture = app.avatar(id);
                        widgets::paint_avatar(
                            ui,
                            &palette,
                            avatar,
                            label.trim_start_matches('~'),
                            id,
                            picture.as_deref(),
                        );
                    }
                    let detail = if everyone
                        && !everyone_alias.eq_ignore_ascii_case(crate::mentions::ALL_USER)
                    {
                        everyone_alias.clone()
                    } else {
                        crate::model::phone_of(id)
                            .map(crate::util::phone)
                            .unwrap_or_default()
                    };
                    let detail = widgets::line(
                        ui,
                        &detail,
                        theme::regular(11.5),
                        palette.secondary,
                        (rect.width() * 0.36).min(150.0),
                        1,
                    );
                    let name = widgets::line(
                        ui,
                        label,
                        theme::medium(13.5),
                        palette.text,
                        rect.width() - detail.size().x - 62.0,
                        1,
                    );
                    name.paint(
                        ui,
                        pos2(rect.left() + 40.0, rect.center().y - name.size().y / 2.0),
                        palette.text,
                    );
                    detail.paint(
                        ui,
                        pos2(
                            rect.right() - detail.size().x - 8.0,
                            rect.center().y - detail.size().y / 2.0,
                        ),
                        palette.secondary,
                    );
                    if response.hovered() {
                        app.mention_selected = index;
                    }
                    if (down || up) && index == app.mention_selected {
                        response.scroll_to_me(Some(Align::Center));
                    }
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        picked = Some((id.clone(), label.clone()));
                    }
                }
            });
    });
    ui.ctx()
        .data_mut(|data| data.insert_temp(suggestion_list_id(), list.response.rect));
    strip_gap(ui);
    if let Some((id, name)) = picked {
        app.actions.push(Action::InsertMention {
            id,
            name,
            start,
            end,
        });
    }
}

/// Review only while the composer can send its staged files.
pub(super) fn reviewing_attachments(app: &App, chat: &Chat) -> bool {
    !app.pending.is_empty()
        && chat.can_send()
        && app.selection.is_none()
        && app.editing.is_none()
        && app.recording.is_none()
}

pub(super) fn attachment_review(app: &mut App, ui: &mut egui::Ui, chat: &Chat) -> Option<bool> {
    reviewing_attachments(app, chat).then(|| super::attachment_preview::bar(app, ui))
}

pub(super) fn composer_floating(app: &mut App, ui: &mut egui::Ui, chat: &Chat) -> Rect {
    let palette = app.palette;
    let vignette_slot = ui.painter().add(egui::Shape::Noop);
    let shown = Frame::new()
        .fill(Color32::TRANSPARENT)
        .inner_margin(Margin {
            left: 10,
            right: 10,
            top: 4,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            composer_inner(app, ui, chat, None);
        });
    let panel_rect = shown.response.rect;
    if panel_rect.is_positive() {
        let mut mesh = egui::Mesh::default();
        let top_col = Color32::TRANSPARENT;
        let bot_col = palette
            .chat
            .gamma_multiply(if palette.dark { 0.52 } else { 0.44 });
        mesh.colored_vertex(panel_rect.left_top(), top_col);
        mesh.colored_vertex(panel_rect.right_top(), top_col);
        mesh.colored_vertex(panel_rect.right_bottom(), bot_col);
        mesh.colored_vertex(panel_rect.left_bottom(), bot_col);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().set(vignette_slot, egui::Shape::mesh(mesh));
    }
    ui.ctx()
        .data_mut(|data| data.insert_temp(super::composer_rect_id(), panel_rect));
    panel_rect
}

/// Draws the composer and queues sends with the originating account and selected mentions.
/// Returns the rectangle occupied by the bottom composer panel.
pub(super) fn composer(app: &mut App, ui: &mut egui::Ui, chat: &Chat, review_send: Option<bool>) -> Rect {
    let palette = app.palette;
    let vignette_slot = ui.painter().add(egui::Shape::Noop);
    let shown = egui::Panel::bottom("composer")
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(Color32::TRANSPARENT)
                .inner_margin(Margin {
                    left: 10,
                    right: 10,
                    top: 4,
                    bottom: 10,
                }),
        )
        .show(ui, |ui| composer_inner(app, ui, chat, review_send));
    // Soft bottom vignette behind the floating composer controls so hints stay legible.
    let panel_rect = shown.response.rect;
    if review_send.is_none() && panel_rect.is_positive() {
        let mut mesh = egui::Mesh::default();
        let top_col = Color32::TRANSPARENT;
        let bot_col = palette
            .chat
            .gamma_multiply(if palette.dark { 0.52 } else { 0.44 });
        mesh.colored_vertex(panel_rect.left_top(), top_col);
        mesh.colored_vertex(panel_rect.right_top(), top_col);
        mesh.colored_vertex(panel_rect.right_bottom(), bot_col);
        mesh.colored_vertex(panel_rect.left_bottom(), bot_col);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().set(vignette_slot, egui::Shape::mesh(mesh));
    }
    // A bottom panel is placed from last frame's height. When the composer
    // grows or shrinks, lay the frame out again so it never shows the field
    // hanging below the window or a gap above it for a frame.
    let height = panel_rect.height();
    let height_id = egui::Id::new("composer-panel-height");
    let previous = ui.ctx().data_mut(|data| {
        let previous = data.get_temp::<f32>(height_id);
        data.insert_temp(height_id, height);
        previous
    });
    if previous.is_some_and(|previous| (previous - height).abs() > 0.5) {
        ui.ctx().request_discard("composer height changed");
    }
    // Toasts sit above the composer so they never cover its buttons.
    ui.ctx()
        .data_mut(|data| data.insert_temp(super::composer_rect_id(), panel_rect));
    panel_rect
}

pub(super) fn composer_inner(app: &mut App, ui: &mut egui::Ui, chat: &Chat, review_send: Option<bool>) {
    let palette = app.palette;
    if let Some((selected_chat, selected)) = app.selection.clone()
        && selected_chat == chat.id
    {
        selection_bar(app, ui, &chat.id, &selected);
        return;
    }
    if app.blocklist.contains(&chat.id) {
        if app.recording.is_some() {
            widgets::raised(ui, &palette, composer_pill(&palette), |ui| {
                recording_strip(app, ui)
            });
        }
        ui.vertical_centered(|ui| {
            theme::text(
                ui,
                crate::i18n::gettext(app.locale, "You blocked this contact"),
                theme::regular(13.5),
                palette.secondary,
            );
            super::blocking::button(app, ui, &chat.id, Stop::Composer);
        });
        return;
    }
    if !chat.can_send() {
        if chat.kind == crate::model::ChatKind::Broadcast {
            // A channel we left says so; the rest are only read-only.
            ui.vertical_centered(|ui| {
                theme::text(
                    ui,
                    if chat.left {
                        crate::i18n::gettext(app.locale, "You left this channel")
                    } else {
                        crate::i18n::gettext(app.locale, "Channels are read-only in WhatsappBro")
                            .replace("WhatsappBro", "WhatsappBro")
                            .into()
                    }
                    .as_ref(),
                    theme::regular(13.5),
                    palette.secondary,
                );
            });
            return;
        }
        ui.vertical_centered(|ui| {
            ui.add_space(8.0);
            // A group we left says so instead of blaming the admins:
            // either we left it here, or the phone says we are no
            // longer a member.
            let ours = app.our_ids();
            let left = chat.left
                || (!ours.is_empty() && !chat.participants.is_empty() && !chat.lists_any(&ours));
            if left {
                theme::text(
                    ui,
                    crate::i18n::gettext(app.locale, "You left this group"),
                    theme::regular(13.5),
                    palette.secondary,
                );
            } else {
                ui.horizontal(|ui| {
                    let width = 230.0;
                    ui.add_space((ui.available_width() - width).max(0.0) / 2.0);
                    theme::text(ui, "Only", theme::regular(13.5), palette.secondary);
                    theme::text(ui, "admins", theme::semibold(13.5), palette.accent);
                    theme::text(
                        ui,
                        "can send messages",
                        theme::regular(13.5),
                        palette.secondary,
                    );
                });
            }
            ui.add_space(8.0);
        });
        return;
    }
    // A refused voice message waits in its own chat only.
    let unsent_voice = app
        .unsent_voice
        .as_ref()
        .filter(|(unsent, _)| *unsent == chat.id)
        .map(|(_, samples)| samples.len());
    if let Some(samples) = unsent_voice
        && app.editing.is_none()
    {
        unsent_voice_strip(app, ui, samples);
    }
    if app.editing.is_some() {
        edit_strip(app, ui);
    } else if let Some(reply_id) = app.reply_to.clone() {
        let quoted = app.reply_preview(&reply_id, &chat.id).cloned();
        match quoted {
            Some(quoted) => reply_strip(app, ui, &quoted),
            None if reply_id.chat.is_some() => {
                // Losing the source page must never silently turn a
                // private reply into an unquoted send. The worker
                // resolves the original from the archive on Send.
                let palette = app.palette;
                let strip = widgets::raised(ui, &palette, strip_frame(&palette), |ui| {
                    ui.set_width(ui.available_width().max(0.0));
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_max_width((ui.available_width() - 40.0).max(0.0));
                            widgets::rich_text(
                                ui,
                                &crate::i18n::gettext(
                                    app.locale,
                                    "Original group message unavailable",
                                ),
                                theme::regular(12.5),
                                palette.secondary,
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::icon_button(
                                ui,
                                Icon::X,
                                16.0,
                                palette.secondary,
                                palette.text,
                                "Cancel reply (Esc)",
                            )
                            .clicked()
                            {
                                app.actions.push(Action::CancelReply);
                            }
                        });
                    });
                });
                ui.ctx()
                    .data_mut(|data| data.insert_temp(reply_strip_id(), strip.response.rect));
                strip_gap(ui);
            }
            None => app.reply_to = None,
        }
    }
    // Nearest the pill, under a reply. A caption goes without one.
    if app.pending.is_empty() && app.recording.is_none() {
        link_preview_strip(app, ui);
    }
    app.prepare_composer_undo(ui.ctx());
    let id = composer_id();
    let has_focus = ui.memory(|memory| memory.has_focus(id));
    let enter_sends = app.settings.enter_sends;
    let (typed_colon, typed_at) = ui.input(|input| {
        let typed = |needle: &str| {
            input
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::Text(text) if text == needle))
        };
        (has_focus && typed(":"), has_focus && typed("@"))
    });
    if app.recording.is_some() {
        widgets::raised(ui, &palette, composer_pill(&palette), |ui| {
            recording_strip(app, ui)
        });
        return;
    }
    emoji_suggestions(app, ui, id);
    mention_picker(app, ui, chat, id);
    // `consume_key(NONE, Enter)` also matches Shift+Enter. Check the
    // event modifiers directly. An active suggestion list consumes
    // plain Enter first when it has a selection.
    let send_key = has_focus
                && ui.input_mut(|input| {
                    let mut sent = false;
                    input.events.retain(|event| {
                        if sent {
                            return true;
                        }
                        let is_send = matches!(
                            event,
                            egui::Event::Key {
                                key: Key::Enter,
                                pressed: true,
                                modifiers,
                                ..
                            } if !modifiers.shift && !modifiers.alt
                                && (if enter_sends { !modifiers.command && !modifiers.ctrl } else { modifiers.command })
                        );
                        sent |= is_send;
                        !is_send
                    });
                    sent
                });
    let mut send_click = review_send.unwrap_or(false);
    let line_height = ui
        .painter()
        .layout_no_wrap("x".to_owned(), theme::regular(BODY_SIZE), palette.text)
        .size()
        .y;
    // Every control sits in a band as tall as a one-line field at the
    // bottom of the row, centred on it. The field grows to six lines
    // above that band, so the buttons stay beside its last line.
    // A one-line field, like the composer before the rounded field:
    // the text line with padding, the send button as tall as that.
    let line = (line_height + COMPOSER_PADDING)
        .round()
        .max(COMPOSER_CONTROL);
    let button_width = if review_send.is_some() { 0.0 } else { line };
    let view_once =
        app.editing.is_none() && (app.pending_supports_view_once() || app.pending_view_once);
    let view_once_width = if view_once {
        COMPOSER_CONTROL + ui.spacing().item_spacing.x
    } else {
        0.0
    };
    let field_margin = ((line - line_height) / 2.0).round().max(0.0);
    // Measure this frame's draft at the text column's width, so the
    // field and the panel holding it grow on the keystroke that wraps
    // a line rather than a frame later, which made them jump.
    let wrap_id = id.with("wrap");
    let text_height = ui
        .ctx()
        .data(|data| data.get_temp::<f32>(wrap_id))
        .map(|wrap| {
            let format = egui::TextFormat::simple(theme::regular(BODY_SIZE), palette.text);
            crate::bidi::layout_editor(ui, &app.composer, &format, wrap, true)
                .0
                .size()
                .y
        })
        .or_else(|| {
            ui.ctx()
                .read_response(id)
                .map(|previous| previous.rect.height())
        })
        .unwrap_or(line_height)
        .clamp(line_height, line_height * 6.0);
    let row_height = (text_height + 2.0 * field_margin).max(line);
    // Apple iOS/macOS WhatsApp bottom composer bar:
    // [ (+) glass circle ]  [ Type a message ...   (😊) ]  [ (🎤/➤) green circle ]
    let bar_frame = Frame::new()
        .fill(Color32::TRANSPARENT)
        .inner_margin(Margin {
            left: COMPOSER_INSET,
            right: COMPOSER_INSET,
            top: COMPOSER_INSET,
            bottom: COMPOSER_INSET,
        });
    let pill = bar_frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), row_height),
            Layout::left_to_right(Align::Max),
            |ui| {
                // 1. Standalone frosted-glass `+` attach button (rotates 45° to `×` when open)
                if app.editing.is_none() {
                    let tools = last_line(ui, line, |ui| {
                        composer_plus_button(
                            ui,
                            &palette,
                            line,
                            app.composer_tools_open,
                            &crate::i18n::gettext(app.locale, "Attach"),
                        )
                    })
                    .tab_stop(Stop::Attach);
                    composer_tools_menu(app, chat, &tools);
                }

                // 2. Center rounded frosted-glass capsule input `[ text ... 😊 ]`
                let right_btn_space = if review_send.is_some() {
                    0.0
                } else {
                    button_width + ui.spacing().item_spacing.x
                };
                let pill_width =
                    (ui.available_width() - right_btn_space - view_once_width).max(0.0);
                let emoji_slot_w = if app.editing.is_none() { 36.0 } else { 0.0 };
                let text_col_w = (pill_width - 16.0 - emoji_slot_w).max(0.0);
                let ink_middle = ink_middle(ui, line_height);
                let top = fastframe_text::snap_to_pixels(
                    row_height - line / 2.0 - (text_height - line_height) - ink_middle,
                    ui.ctx().pixels_per_point(),
                )
                .max(0.0);
                let bottom = (row_height - text_height - top).max(0.0);

                let input_bg_slot = ui.painter().add(egui::Shape::Noop);
                let input_inner = ui.allocate_ui_with_layout(
                    vec2(pill_width, row_height),
                    Layout::left_to_right(Align::Max),
                    |ui| {
                        ui.set_min_width(pill_width);
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(14.0);
                        ui.allocate_ui_with_layout(
                            vec2(text_col_w, row_height),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.add_space(top);
                                egui::ScrollArea::vertical()
                                    .id_salt("composer-scroll")
                                    .max_height(text_height)
                                    .min_scrolled_height(text_height)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        let mut clusters: Vec<(usize, usize, String)> = Vec::new();
                                        let format = egui::TextFormat::simple(
                                            theme::regular(BODY_SIZE),
                                            palette.text,
                                        );
                                        let composer_rtl = crate::bidi::base_rtl(&app.composer);
                                        let mut layouter =
                                                    |ui: &egui::Ui,
                                                     text: &dyn egui::TextBuffer,
                                                     wrap: f32| {
                                                        let (galley, found) =
                                                            crate::bidi::layout_editor(
                                                                ui,
                                                                text.as_str(),
                                                                &format,
                                                                wrap,
                                                                true,
                                                            );
                                                        clusters = found;
                                                        galley
                                                    };
                                        let wrap = ui.available_width();
                                        ui.ctx().data_mut(|data| data.insert_temp(wrap_id, wrap));
                                        let selection_before =
                                            egui::TextEdit::load_state(ui.ctx(), id)
                                                .and_then(|state| state.cursor.char_range())
                                                .filter(|range| !range.is_empty());
                                        let mut output =
                                            egui::TextEdit::multiline(&mut app.composer)
                                                .id(id)
                                                .frame(Frame::NONE)
                                                .margin(Margin::ZERO)
                                                .hint_text(
                                                    egui::RichText::new(
                                                        if app.pending.is_empty() {
                                                            crate::i18n::gettext(
                                                                app.locale,
                                                                "Type a message",
                                                            )
                                                            .into_owned()
                                                        } else {
                                                            crate::i18n::gettext(
                                                                app.locale,
                                                                "Add a caption",
                                                            )
                                                            .into_owned()
                                                        },
                                                    )
                                                    .color(palette.dim)
                                                    .font(theme::regular(BODY_SIZE)),
                                                )
                                                .font(theme::regular(BODY_SIZE))
                                                .text_color(palette.text)
                                                .desired_rows(1)
                                                .desired_width(f32::INFINITY)
                                                .horizontal_align(if composer_rtl {
                                                    Align::RIGHT
                                                } else {
                                                    Align::LEFT
                                                })
                                                .return_key(if enter_sends {
                                                    Some(KeyboardShortcut::new(
                                                        Modifiers::SHIFT,
                                                        Key::Enter,
                                                    ))
                                                } else {
                                                    Some(KeyboardShortcut::new(
                                                        Modifiers::NONE,
                                                        Key::Enter,
                                                    ))
                                                })
                                                .layouter(&mut layouter)
                                                .show(ui);
                                        if (egui::Popup::is_id_open(ui.ctx(), id.with("popup"))
                                            || (ui.input(|input| {
                                                input
                                                    .pointer
                                                    .button_pressed(egui::PointerButton::Secondary)
                                            }) && output.response.response.contains_pointer()))
                                            && let Some(range) = selection_before
                                        {
                                            output.state.cursor.set_char_range(Some(range));
                                            output.cursor_range = Some(range);
                                            egui::TextEdit::store_state(
                                                ui.ctx(),
                                                id,
                                                output.state.clone(),
                                            );
                                        }
                                        for (start, length, cluster) in &clusters {
                                            let Some(bounds) = crate::bidi::char_bounds(
                                                &output.galley,
                                                *start,
                                                start + length,
                                            ) else {
                                                continue;
                                            };
                                            if bounds.height() > line_height * 1.5 {
                                                continue;
                                            }
                                            let rect =
                                                bounds.translate(output.galley_pos.to_vec2());
                                            crate::emoji::paint_cluster(ui, cluster, rect);
                                        }
                                        let painted = Rect::from_min_size(
                                            output.galley_pos,
                                            output.galley.size(),
                                        );
                                        let measured = crate::bidi::layout_editor(
                                            ui,
                                            &app.composer,
                                            &format,
                                            wrap,
                                            true,
                                        )
                                        .0
                                        .size()
                                        .y
                                        .clamp(line_height, line_height * 6.0);
                                        ui.ctx().data_mut(|data| {
                                            data.insert_temp(composer_text_id(), painted);
                                        });
                                        if (measured - text_height).abs() > 0.5 {
                                            ui.ctx().request_discard("composer height changed");
                                        }
                                        let response = output
                                            .response
                                            .response
                                            .clone()
                                            .tab_stop(Stop::Composer);
                                        ui.ctx().accesskit_node_builder(response.id, |node| {
                                            node.set_label("Message")
                                        });
                                        let keyboard_menu = response.has_focus()
                                            && ui.input_mut(|input| {
                                                super::keys::take_exact(
                                                    input,
                                                    Modifiers::SHIFT,
                                                    Key::F10,
                                                )
                                            });
                                        let menu_id = egui::Popup::default_response_id(&response);
                                        let focus_pending_id = menu_id.with("focus-pending");
                                        if keyboard_menu {
                                            egui::Popup::open_id(ui.ctx(), menu_id);
                                            ui.ctx().data_mut(|data| {
                                                data.insert_temp(focus_pending_id, true)
                                            });
                                        }
                                        let mut menu = egui::Popup::context_menu(&response);
                                        if !response.secondary_clicked()
                                            && egui::Popup::position_of_id(ui.ctx(), menu_id)
                                                .is_none()
                                        {
                                            menu = menu.at_position(response.rect.left_bottom());
                                        }
                                        let mut first_item = None;
                                        let shown_menu = menu.show(|ui| {
                                            use crate::model::ComposerFormat;
                                            let range = output
                                                .state
                                                .cursor
                                                .char_range()
                                                .map(|range| range.as_sorted_char_range());
                                            let selected = range
                                                .as_ref()
                                                .is_some_and(|range| !range.is_empty());
                                            ui.add_enabled_ui(selected, |ui| {
                                                for (format, label) in [
                                                    (
                                                        ComposerFormat::Bold,
                                                        crate::i18n::gettext(app.locale, "Bold"),
                                                    ),
                                                    (
                                                        ComposerFormat::Italic,
                                                        crate::i18n::gettext(app.locale, "Italic"),
                                                    ),
                                                    (
                                                        ComposerFormat::Strikethrough,
                                                        crate::i18n::gettext(
                                                            app.locale,
                                                            "Strikethrough",
                                                        ),
                                                    ),
                                                    (
                                                        ComposerFormat::Monospace,
                                                        crate::i18n::gettext(
                                                            app.locale,
                                                            "Monospace",
                                                        ),
                                                    ),
                                                ] {
                                                    let button = ui.button(label);
                                                    if format == ComposerFormat::Bold
                                                        && ui.is_visible()
                                                    {
                                                        first_item = Some(button.id);
                                                    }
                                                    if button.clicked() {
                                                        if let Some(range) = &range {
                                                            app.actions.push(
                                                                Action::FormatComposer {
                                                                    format,
                                                                    start: range.start.0,
                                                                    end: range.end.0,
                                                                },
                                                            );
                                                        }
                                                        ui.close();
                                                    }
                                                }
                                            });
                                        });
                                        let focus_pending = ui
                                            .ctx()
                                            .data(|data| data.get_temp::<bool>(focus_pending_id));
                                        if let Some(menu) = shown_menu {
                                            if focus_pending.is_some() {
                                                ui.memory_mut(|memory| {
                                                    memory.set_modal_layer(menu.response.layer_id)
                                                });
                                            }
                                            if focus_pending == Some(true)
                                                && let Some(first) = first_item
                                            {
                                                ui.memory_mut(|memory| memory.request_focus(first));
                                                ui.ctx().data_mut(|data| {
                                                    data.insert_temp(focus_pending_id, false)
                                                });
                                            }
                                        }
                                        if !egui::Popup::is_id_open(ui.ctx(), menu_id)
                                            && focus_pending.is_some()
                                        {
                                            ui.ctx().data_mut(|data| {
                                                data.remove::<bool>(focus_pending_id)
                                            });
                                            if !ui.input(|input| {
                                                input.pointer.any_pressed()
                                                    || input.pointer.any_click()
                                            }) {
                                                response.request_focus();
                                            }
                                        }
                                        if response.changed() {
                                            app.actions.push(Action::Composing {
                                                chat: chat.id.clone(),
                                                composing: true,
                                            });
                                            let cursor = output
                                                .cursor_range
                                                .map(|range| range.primary.index.0)
                                                .unwrap_or_else(|| app.composer.chars().count());
                                            if typed_colon
                                                && let Some(at) =
                                                    standalone_trigger(&app.composer, cursor, ':')
                                            {
                                                app.picker = None;
                                                app.emoji_start = Some(at);
                                                app.emoji_selected = 0;
                                                app.mention_start = None;
                                            } else if typed_at
                                                && chat.is_group()
                                                && !chat.participants.is_empty()
                                                && let Some(at) =
                                                    standalone_trigger(&app.composer, cursor, '@')
                                            {
                                                app.emoji_start = None;
                                                app.mention_start = Some(at);
                                                app.mention_selected = 0;
                                            } else if app.emoji_start.is_some() {
                                                app.emoji_selected = 0;
                                            }
                                        }
                                        let cursor = output
                                            .cursor_range
                                            .map(|range| range.primary.index.0)
                                            .unwrap_or_else(|| app.composer.chars().count());
                                        if app.emoji_start.is_some()
                                            && active_emoji(&app.composer, app.emoji_start, cursor)
                                                .is_none()
                                        {
                                            app.emoji_start = None;
                                        }
                                        if app.mention_start.is_some()
                                            && active_mention(
                                                &app.composer,
                                                app.mention_start,
                                                cursor,
                                            )
                                            .is_none()
                                        {
                                            app.mention_start = None;
                                        }
                                        if ui.is_visible()
                                            && app.focus_composer
                                            && app.image_preview.is_none()
                                            && app.sticker_view.is_none()
                                        {
                                            app.focus_composer = false;
                                            response.request_focus();
                                        }
                                    });
                                ui.add_space(bottom);
                            },
                        );
                        // Emoji button tucked inside the right end of the input pill
                        if app.editing.is_none() {
                            ui.add_space(2.0);
                            let smile = last_line(ui, line, |ui| {
                                theme::icon_button(
                                    ui,
                                    Icon::Smile,
                                    20.0,
                                    if app.picker.is_some() {
                                        palette.accent
                                    } else {
                                        palette.secondary
                                    },
                                    palette.text,
                                    "Emoji, GIFs, and stickers",
                                )
                            })
                            .tab_stop(Stop::Emoji);
                            app.picker_anchor = Some(smile.rect);
                            if smile.clicked() {
                                if app.composer_tools_open {
                                    app.actions.push(Action::SetComposerTools(false));
                                }
                                app.actions.push(Action::TogglePicker(PickerTab::Emoji));
                            }
                        }
                    },
                );
                let input_rect = input_inner.response.rect;
                let radius_f = f32::from(COMPOSER_RADIUS);
                theme::focus_outline(ui, id, input_rect, radius_f);
                ui.painter().set(
                    input_bg_slot,
                    super::glass::surface(&palette, input_rect, radius_f, palette.glass_control()),
                );

                if view_once
                    && last_line(ui, line, |ui| view_once_button(app, ui))
                        .tab_stop(Stop::ViewOnce)
                        .clicked()
                {
                    app.actions
                        .push(Action::SetPendingViewOnce(!app.pending_view_once));
                }

                // 3. Standalone vibrant green circular Mic / Send button on the right
                let ready = !app.composer.trim().is_empty()
                    || !app.pending.is_empty()
                    || (unsent_voice.is_some() && app.editing.is_none());
                if review_send.is_none() {
                    last_line(ui, line, |ui| {
                        if !ready && app.editing.is_none() {
                            if theme::circle_button(
                                ui,
                                Icon::Mic,
                                button_width,
                                palette.accent,
                                palette.accent_hover,
                                palette.on_accent,
                                "Record a voice message",
                            )
                            .tab_stop(Stop::Send)
                            .clicked()
                            {
                                app.actions.push(Action::StartRecording);
                            }
                        } else {
                            let icon_kind = if app.editing.is_some() {
                                Icon::Check
                            } else {
                                Icon::Send
                            };
                            if theme::circle_button(
                                ui,
                                icon_kind,
                                button_width,
                                palette.accent,
                                palette.accent_hover,
                                palette.on_accent,
                                "Send",
                            )
                            .tab_stop(Stop::Send)
                            .clicked()
                            {
                                send_click = true;
                            }
                        }
                    });
                }
            },
        );
    });
    ui.ctx()
        .data_mut(|data| data.insert_temp(composer_pill_id(), pill.response.rect));
    if (send_key || send_click) && (!app.composer.trim().is_empty() || !app.pending.is_empty()) {
        let text = std::mem::take(&mut app.composer);
        if app.pending.is_empty() {
            app.actions.push(Action::SendText {
                chat: chat.id.clone(),
                text,
                quoting: app.reply_to.clone(),
            });
        } else {
            app.actions.push(Action::SendPending {
                account: app.account().id.clone(),
                mentions: app.composer_mentions(),
                chat: chat.id.clone(),
                caption: text,
            });
        }
        app.focus_composer = true;
    } else if (send_key || send_click) && unsent_voice.is_some() && app.editing.is_none() {
        // An empty composer with a refused voice message: Send tries
        // that message again.
        app.actions.push(Action::SendRecording);
        app.focus_composer = true;
    }
}

/// Frosted-glass circular `+` attach button whose cross smoothly rotates 45°
/// into `×` with an Apple spring curve while the attach popover is open.
pub(super) fn composer_plus_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    diameter: f32,
    open: bool,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::click());
    theme::reveal_focus(&response);
    theme::focus_outline(ui, response.id, rect, diameter / 2.0);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
    });
    if ui.is_rect_visible(rect) {
        let hover_t = crate::motion::hover(ui.ctx(), response.id.with("hover"), response.hovered());
        let open_t = crate::motion::spring(ui.ctx(), response.id.with("open"), open, 0.22);
        let press = if response.is_pointer_button_down_on() {
            0.91
        } else {
            1.0 + 0.04 * hover_t
        };
        let draw_rect = Rect::from_center_size(rect.center(), Vec2::splat(diameter * press));
        let base_fill = theme::blend(
            palette.glass_control(),
            palette.glass_control_hover(),
            hover_t.max(open_t * 0.7),
        );
        ui.painter().add(super::glass::surface(
            palette,
            draw_rect,
            draw_rect.width() / 2.0,
            base_fill,
        ));

        let angle = open_t * std::f32::consts::FRAC_PI_4;
        let arm = diameter * 0.20 * press;
        let (sin, cos) = angle.sin_cos();
        let center = rect.center();
        let fg = theme::blend(palette.text, palette.accent, open_t);
        let stroke = Stroke::new(1.85, fg);
        let dir_h = vec2(cos * arm, sin * arm);
        let dir_v = vec2(-sin * arm, cos * arm);
        ui.painter()
            .line_segment([center - dir_h, center + dir_h], stroke);
        ui.painter()
            .line_segment([center - dir_v, center + dir_v], stroke);
    }
    #[cfg(any(test, feature = "demo"))]
    super::focus::name_button(ui.ctx(), tooltip, response.id);
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// Corner radius of the composer's rounded field.
pub(super) const COMPOSER_RADIUS: u8 = 21;
/// Padding around the text of a one-line composer row. The row, and the send
/// and record button, are one text line plus this; the controls are centred
/// on it.
pub(super) const COMPOSER_PADDING: f32 = 16.0;
/// Height of the plus and emoji buttons: a row is never shorter, or they
/// would stretch it and pull the text off its centre.
pub(super) const COMPOSER_CONTROL: f32 = 42.0;
/// Space between the composer's rounded field and the buttons at its ends.
pub(super) const COMPOSER_INSET: i8 = 2;

/// The message field.
pub fn composer_id() -> egui::Id {
    egui::Id::new("composer-text")
}

/// Where the composer's text was painted in the frame's last pass, for
/// layout tests.
pub fn composer_text_id() -> egui::Id {
    egui::Id::new("composer-text-rect")
}

/// Where the composer's rounded field was drawn, for layout tests.
pub fn composer_pill_id() -> egui::Id {
    egui::Id::new("composer-pill")
}

/// The open chat's message list scroll offset and viewport height, as
/// `(offset.y, height)`, as of its last frame: for tests that need them
/// precisely. `App::at_bottom` covers ordinary UI checks.
pub fn scroll_metrics_id(chat: &ChatId) -> egui::Id {
    egui::Id::new(("message-scroll-metrics", chat))
}

/// How far below the top of a composer text row the middle of its ink sits,
/// at this scale: halfway from a capital's top to a descender's bottom.
pub(super) fn ink_middle(ui: &egui::Ui, line_height: f32) -> f32 {
    let format = egui::TextFormat::simple(theme::regular(BODY_SIZE), Color32::WHITE);
    let (galley, _) = crate::bidi::layout_editor(ui, "Hy", &format, f32::INFINITY, true);
    widgets::ink_middle(&galley).unwrap_or(line_height / 2.0)
}

/// Lays out a control centred in the composer's last-line band, however
/// tall the draft has grown, so every control shares one vertical centre.
pub(super) fn last_line<R>(ui: &mut egui::Ui, line: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.allocate_ui_with_layout(vec2(0.0, line), Layout::left_to_right(Align::Center), add)
        .inner
}

/// The rounded field that holds the composer's controls, or the recorder.
pub(super) fn composer_pill(palette: &Palette) -> Frame {
    // Glass over a vibrant conversation, as the header's.
    let (fill, edge) = if palette.vibrant() {
        (palette.glass(), palette.glass_edge())
    } else {
        (palette.bubble_in, Stroke::NONE)
    };
    Frame::new()
        .fill(fill)
        .stroke(edge)
        .corner_radius(CornerRadius::same(COMPOSER_RADIUS))
        // The end buttons are inset by as much at the sides as above and
        // below, so they sit evenly in the rounded ends.
        .inner_margin(Margin {
            left: COMPOSER_INSET,
            right: COMPOSER_INSET,
            top: COMPOSER_INSET,
            bottom: COMPOSER_INSET,
        })
}

/// The plus menu beside the composer: send files, documents or a location,
/// Apple iOS/macOS WhatsApp attach popover floating directly above the `+`/`×`
/// button: dark Liquid Glass card with downward pointer caret, colorful circular
/// icon badges, and smooth bidirectional fade + upward glide animation.
pub(super) fn composer_tools_menu(app: &mut App, chat: &Chat, plus: &egui::Response) {
    let ctx = plus.ctx.clone();
    let id = plus.id.with("composer-tools");
    let mut open = app.composer_tools_open;
    let picker_open = app.picker.is_some();
    if plus.clicked() {
        open = !open;
        if open && picker_open {
            app.actions.push(Action::ClosePicker);
        }
    }
    let active = open && !picker_open;
    let fade = crate::motion::fade(&ctx, id.with("fade"), active, 0.18, 0.14);
    if fade > 0.01 {
        let palette = app.palette;
        let menu_w = 232.0;
        let inner_pad = 8.0_f32;
        let row_h = 44.0;
        let row_gap = 2.0;
        let rows_count = 4.0;
        let card_h = inner_pad * 2.0 + rows_count * row_h + (rows_count - 1.0) * row_gap;
        let caret_h = 8.0;
        let screen = ctx.content_rect();
        let glide = (1.0 - fade) * 10.0;
        let x = (plus.rect.left() - 2.0)
            .clamp(screen.left() + 8.0, (screen.right() - menu_w - 8.0).max(8.0));
        let y = (plus.rect.top() - card_h - caret_h - 8.0 + glide).max(screen.top() + 8.0);
        let area = egui::Area::new(id)
            .fixed_pos(pos2(x, y))
            .order(egui::Order::Foreground)
            .interactable(active)
            .show(&ctx, |ui| {
                ui.multiply_opacity(fade);
                let bg_slot = ui.painter().add(egui::Shape::Noop);
                let caret_slot = ui.painter().add(egui::Shape::Noop);
                let inner = Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(Margin::same(inner_pad as i8))
                    .show(ui, |ui| {
                        ui.set_width(menu_w - inner_pad * 2.0);
                        ui.spacing_mut().item_spacing.y = row_gap;
                        let photos_label =
                            crate::i18n::gettext(app.locale, "Photos & Videos");
                        if widgets::attach_badge_item(
                            ui,
                            &palette,
                            Icon::Image,
                            Color32::from_rgb(0xaf, 0x52, 0xde),
                            &photos_label,
                        ) {
                            app.actions.push(Action::Attach { documents: false });
                            open = false;
                        }
                        let doc_label = crate::i18n::gettext(app.locale, "Document");
                        if widgets::attach_badge_item(
                            ui,
                            &palette,
                            Icon::FileText,
                            Color32::from_rgb(0x4f, 0x6e, 0xf7),
                            &doc_label,
                        ) {
                            app.actions.push(Action::Attach { documents: true });
                            open = false;
                        }
                        let loc_label = crate::i18n::gettext(app.locale, "Location");
                        if widgets::attach_badge_item(
                            ui,
                            &palette,
                            Icon::MapPin,
                            Color32::from_rgb(0x28, 0xb8, 0xd8),
                            &loc_label,
                        ) {
                            app.actions
                                .push(Action::ShowDialog(Dialog::SendLocation(chat.id.clone())));
                            open = false;
                        }
                        let poll_label = crate::i18n::gettext(app.locale, "Poll");
                        if widgets::attach_badge_item(
                            ui,
                            &palette,
                            Icon::ListChecks,
                            Color32::from_rgb(0xf7, 0xb5, 0x00),
                            &poll_label,
                        ) {
                            app.actions
                                .push(Action::ShowDialog(Dialog::CreatePoll(chat.id.clone())));
                            open = false;
                        }
                    });
                let card_rect = inner.response.rect;
                if card_rect.is_positive() {
                    ui.painter().set(
                        bg_slot,
                        super::glass::surface_faded(
                            &palette,
                            card_rect,
                            16.0,
                            palette.glass_popup(),
                            fade,
                        ),
                    );
                    // Crisp downward speech-bubble caret aligned to the `+`/`×` button center.
                    let tip_x = plus
                        .rect
                        .center()
                        .x
                        .clamp(card_rect.left() + 20.0, card_rect.right() - 20.0);
                    let base_y = card_rect.bottom() - 1.0;
                    let tip = pos2(tip_x, base_y + caret_h);
                    let left = pos2(tip_x - 8.5, base_y);
                    let right = pos2(tip_x + 8.5, base_y);
                    let rim_col = if palette.dark {
                        Color32::from_white_alpha((44.0 * fade).round() as u8)
                    } else {
                        Color32::from_black_alpha((22.0 * fade).round() as u8)
                    };
                    ui.painter().set(
                        caret_slot,
                        egui::Shape::Vec(vec![
                            egui::Shape::convex_polygon(
                                vec![left, right, tip],
                                palette.glass_popup().gamma_multiply(fade),
                                Stroke::NONE,
                            ),
                            egui::Shape::line_segment([left, tip], Stroke::new(1.0, rim_col)),
                            egui::Shape::line_segment([tip, right], Stroke::new(1.0, rim_col)),
                        ]),
                    );
                }
            });
        if active {
            let rect = area.response.rect;
            let close_key = ctx.input(|i| i.key_pressed(Key::Escape));
            let clicked_outside = ctx.input(|input| {
                input.pointer.any_pressed()
                    && input.pointer.interact_pos().is_some_and(|pos| {
                        !rect.contains(pos) && !plus.rect.contains(pos)
                    })
            });
            if close_key || clicked_outside {
                open = false;
            }
        }
    }
    if open != app.composer_tools_open {
        app.actions.push(Action::SetComposerTools(open));
    }
}

/// Offers a refused voice message for another try, or to discard it.
/// From a strip above the composer (reply, edit, unsent voice) to the field
/// it belongs to: close enough to read as one piece.
pub(super) fn edit_strip(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    widgets::raised(ui, &palette, strip_frame(&palette), |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            theme::icon(ui, Icon::Pencil, 16.0, palette.accent);
            theme::text(ui, "Editing message", theme::semibold(12.5), palette.accent);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::icon_button(
                    ui,
                    Icon::X,
                    16.0,
                    palette.secondary,
                    palette.text,
                    "Stop editing (Esc)",
                )
                .clicked()
                {
                    app.actions.push(Action::CancelEdit);
                }
            });
        });
    });
    strip_gap(ui);
}

pub(super) fn reply_strip(app: &mut App, ui: &mut egui::Ui, quoted: &Message) {
    let palette = app.palette;
    let who = if quoted.from_me {
        "You".to_owned()
    } else {
        app.display_name_or(&quoted.sender, quoted.sender_name.as_deref())
    };
    let summary = markup::plain(&quoted.summary_in(app.locale), &app.mention_list(quoted));
    let strip = widgets::raised(ui, &palette, strip_frame(&palette), |ui| {
        ui.set_width(ui.available_width().max(0.0));
        ui.horizontal(|ui| {
            let (bar, _) = ui.allocate_exact_size(vec2(3.0, 34.0), Sense::hover());
            ui.painter().rect_filled(bar, 2.0, palette.accent);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.set_max_width((ui.available_width() - 40.0).max(0.0));
                widgets::rich_text(
                    ui,
                    &format!("Replying to {who}"),
                    theme::semibold(12.5),
                    palette.accent,
                );
                widgets::rich_text(ui, &summary, theme::regular(12.5), palette.secondary);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::icon_button(
                    ui,
                    Icon::X,
                    16.0,
                    palette.secondary,
                    palette.text,
                    "Cancel reply (Esc)",
                )
                .clicked()
                {
                    app.actions.push(Action::CancelReply);
                }
            });
        });
    });
    ui.ctx()
        .data_mut(|data| data.insert_temp(reply_strip_id(), strip.response.rect));
    strip_gap(ui);
}

/// The link preview that goes with the message being written: "Loading
/// preview…" while it is fetched, then the card with an X that sends the
/// message without it. Nothing once dismissed.
pub(super) fn link_preview_strip(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let Some(shown) = app.shown_preview() else {
        return;
    };
    let mut dismiss = false;
    let strip = match &shown.state {
        LinkPreviewState::Dismissed => return,
        LinkPreviewState::Loading => {
            let loading = crate::i18n::gettext(app.locale, "Loading preview…");
            widgets::raised(ui, &palette, strip_frame(&palette), |ui| {
                ui.set_width(ui.available_width().max(0.0));
                ui.horizontal(|ui| {
                    let (bar, _) = ui.allocate_exact_size(vec2(3.0, 18.0), Sense::hover());
                    ui.painter().rect_filled(bar, 2.0, palette.accent);
                    theme::text(ui, loading, theme::regular(12.5), palette.secondary);
                });
            })
        }
        LinkPreviewState::Ready(composed) => {
            let remove = crate::i18n::gettext(app.locale, "Remove link preview");
            // The card has no message: its picture is named by its chat and
            // link instead, the same each frame.
            let image = composer_thumbnail_id(&composed.preview.url);
            let thumbnail = composed
                .thumbnail
                .as_deref()
                .map(|bytes| (shown.chat.as_str(), image.as_str(), bytes));
            let frame = strip_frame(&palette).inner_margin(Margin::same(10));
            widgets::raised(ui, &palette, frame, |ui| {
                ui.set_width(ui.available_width().max(0.0));
                // Top-aligned: a centred row would start the card partway down
                // its own first line and leave the margin above it too deep.
                ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let right = ui.max_rect().right();
                    let (bar, _) = ui.allocate_exact_size(vec2(3.0, 0.0), Sense::hover());
                    let width = (ui.available_width() - 46.0).max(0.0);
                    let card = preview_layout(ui, &palette, &composed.preview, thumbnail, width);
                    ui.painter().rect_filled(
                        Rect::from_x_y_ranges(bar.x_range(), card.y_range()),
                        2.0,
                        palette.accent,
                    );
                    let room = Rect::from_x_y_ranges(card.right()..=right, card.y_range());
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(room)
                            .layout(Layout::right_to_left(Align::Center)),
                        |ui| {
                            let button = theme::icon_button(
                                ui,
                                Icon::X,
                                16.0,
                                palette.secondary,
                                palette.text,
                                remove.as_ref(),
                            );
                            #[cfg(test)]
                            ui.ctx().data_mut(|data| {
                                data.insert_temp(egui::Id::new("link-preview-dismiss"), button.rect)
                            });
                            dismiss = button.clicked();
                        },
                    );
                });
            })
        }
    };
    ui.ctx()
        .data_mut(|data| data.insert_temp(link_preview_strip_id(), strip.response.rect));
    if dismiss {
        app.actions.push(Action::DismissLinkPreview);
    }
    strip_gap(ui);
}

/// The image id of the composer card's thumbnail for `url`.
pub(super) fn composer_thumbnail_id(url: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hasher);
    format!("composer-preview-{:016x}", hasher.finish())
}

/// Where the composer's link preview was drawn, for layout tests.
pub fn link_preview_strip_id() -> egui::Id {
    egui::Id::new("link-preview-strip")
}

/// Where the emoji or @mention suggestion list was drawn, for layout tests.
pub fn suggestion_list_id() -> egui::Id {
    egui::Id::new("suggestion-list")
}

/// Where the reply strip was drawn, for layout tests.
pub fn reply_strip_id() -> egui::Id {
    egui::Id::new("reply-strip")
}

/// App data needed while drawing a checked-out conversation.
pub(super) fn recording_strip(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let (elapsed, levels, listening) = match app.recording.as_ref() {
        Some(recorder) => (recorder.elapsed(), recorder.levels(), recorder.listening()),
        None => return,
    };
    // As tall as the one-line composer it replaces, so the field keeps its
    // height while recording.
    let line_height = ui
        .painter()
        .layout_no_wrap("x".to_owned(), theme::regular(BODY_SIZE), palette.text)
        .size()
        .y;
    let row_height = (line_height + COMPOSER_PADDING)
        .round()
        .max(COMPOSER_CONTROL);
    let button = row_height;
    // As in WhatsApp: discard at the start, the light and the time, the
    // waveform across the rest, and send at the end.
    ui.allocate_ui_with_layout(
        vec2(ui.available_width().max(0.0), row_height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if theme::circle_button(
                ui,
                Icon::Trash,
                button,
                palette.surface,
                palette.surface_hover,
                palette.secondary,
                "Discard",
            )
            .clicked()
            {
                app.actions.push(Action::CancelRecording);
            }
            // The light pulses red once sound arrives; while the microphone
            // wakes it stays dim, and the time at zero.
            let (dot, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
            let light = if listening {
                let pulse = 0.55 + 0.45 * (elapsed.as_secs_f32() * 3.0).sin().abs();
                palette.danger.gamma_multiply(pulse)
            } else {
                palette.secondary.gamma_multiply(0.5)
            };
            ui.painter().circle_filled(dot.center(), 5.0, light);
            theme::text(
                ui,
                crate::util::duration(elapsed.as_secs() as u32),
                theme::tabular(fastframe_fonts::Weight::Medium, 14.0),
                palette.text,
            );
            // Recent audio levels, newest on the right against send.
            let spacing = ui.spacing().item_spacing.x;
            let wave_width = (ui.available_width() - button - spacing).max(0.0);
            let (rect, _) = ui.allocate_exact_size(vec2(wave_width, 28.0), Sense::hover());
            ui.ctx()
                .data_mut(|data| data.insert_temp(recording_wave_id(), rect));
            let pitch = 3.0;
            let count = (rect.width() / pitch).floor() as usize;
            let shown = &levels[levels.len().saturating_sub(count)..];
            for (index, level) in shown.iter().enumerate() {
                let height = 2.0_f32 + (level * 4.0).min(1.0) * 24.0;
                let x = rect.right() - (shown.len() - index) as f32 * pitch + 1.0;
                ui.painter().rect_filled(
                    Rect::from_center_size(egui::pos2(x, rect.center().y), vec2(2.0, height)),
                    1.0,
                    palette.accent,
                );
            }
            if theme::circle_button(
                ui,
                Icon::Send,
                button,
                palette.accent,
                palette.accent_hover,
                palette.on_accent,
                "Send",
            )
            .clicked()
            {
                app.actions.push(Action::SendRecording);
            }
        },
    );
}
