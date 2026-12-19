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

pub(super) const BUTTON_GLASS: f32 = 36.0;
/// How wide `buttons` of the chat header are together.
pub(super) fn controls_width(buttons: f32, vibrant: bool) -> f32 {
    if vibrant {
        buttons * 36.0 + (buttons - 0.5) * BUTTON_GAP + (BUTTON_GLASS - 30.0)
    } else {
        // Each button and the spacing beside it.
        buttons * 44.0
    }
}

/// Whether a header `width` wide holds the avatar, a readable name and
/// `buttons` and `extra` more on their right.
pub(super) fn header_fits(width: f32, buttons: f32, extra: f32, vibrant: bool) -> bool {
    const AVATAR: f32 = 40.0 + 14.0;
    const NAME: f32 = 140.0;
    width >= AVATAR + NAME + controls_width(buttons, vibrant) + extra
}

/// Space between the header's last button and caption buttons `room` wide.
pub(super) fn caption_gap(room: f32) -> f32 {
    if room > 0.0 { 8.0 } else { 0.0 }
}

/// The space between two of a vibrant header's buttons, beyond their glass.
pub(super) const BUTTON_GAP: f32 = 10.0;
/// What the chat header needs beside the caption buttons WhatsappBro draws: its
/// most buttons (Back, two calls, Search and More), the avatar, and a name.
pub(super) const HEADER_MIN_CONTENT: f32 = 320.0;

pub(super) fn header_frame(app: &mut App, ui: &mut egui::Ui, chat: &Chat) -> Rect {
    let rect = Frame::new()
        .fill(Color32::TRANSPARENT)
        .inner_margin(Margin::symmetric(14, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            header_inner(app, ui, chat);
        })
        .response
        .rect;
    ui.ctx()
        .data_mut(|data| data.insert_temp(header_rect_id(), rect));
    rect
}

pub(super) fn header(app: &mut App, ui: &mut egui::Ui, chat: &Chat) -> Rect {
    let rect = egui::Panel::top("chat-header")
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(Color32::TRANSPARENT)
                .inner_margin(Margin::symmetric(14, 8)),
        )
        .show(ui, |ui| header_inner(app, ui, chat))
        .response
        .rect;
    ui.ctx()
        .data_mut(|data| data.insert_temp(header_rect_id(), rect));
    rect
}

pub(super) fn header_inner(app: &mut App, ui: &mut egui::Ui, chat: &Chat) {
    let palette = app.palette;
    let title = app.chat_title(chat);
    if theme::chrome_in_headers(ui.ctx()) {
        super::titlebar_drag(ui, ui.max_rect());
    }
    let room = super::caption_room(ui.ctx(), ui.max_rect(), HEADER_MIN_CONTENT);
    let footprint = theme::caption_footprint(ui.ctx());
    let top_space =
        if room.top > 0.0 && footprint.height > 0.0 && footprint.height < theme::TOP_BAR_HEIGHT {
            let below = ui.cursor().top() - ui.ctx().content_rect().top();
            room.top.max((42.0 - below).max(0.0))
        } else {
            room.top
        };
    ui.add_space(top_space);
    let narrow = super::narrow(ui.ctx());
    let row = ui.horizontal(|ui| {
        ui.set_min_height(HEADER_ROW);
        if narrow && theme::macos_chrome(ui.ctx()) {
            ui.add_space(theme::traffic_light_inset(ui.ctx()));
        } else if app.sidebar_mode() == crate::model::SidebarDisplayMode::CollapsedIconsOnly
            && app.page == crate::model::Page::Chats
            && !super::macos_title_strip(app, ui.ctx())
        {
            ui.add_space(super::rail::lights_overhang(ui.ctx()));
        }
        ui.add_space(room.left);
        let picture = app.avatar(&chat.id);
        let (subtitle, color) = subtitle(app, chat);
        let call_here = app.call_live_here(&chat.id);
        let call_buttons = if callable(chat, app.me.as_deref())
            && (call_here || !app.blocklist.contains(&chat.id))
        {
            if call_here { 1.0 } else { 2.0 }
        } else {
            0.0
        };
        let extra = room.right + caption_gap(room.right);
        let buttons = if narrow { 2.0 } else { 1.0 } + call_buttons;
        let folded = !header_fits(ui.available_width(), buttons, extra, false) && !call_here;
        let (buttons, call_buttons) = if folded {
            (buttons - call_buttons, 0.0)
        } else {
            (buttons, call_buttons)
        };
        let right_controls = controls_width(buttons, false) + extra;

        let info_hover_slot = ui.painter().add(egui::Shape::Noop);
        let mut text = Rect::NOTHING;
        let mut avatar = Rect::NOTHING;
        // Avatar, name, and status form one unified macOS contact button.
        let block = ui
            .scope(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(
                        (ui.available_width() - right_controls).max(80.0),
                        HEADER_ROW,
                    ),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let avatar_response = widgets::avatar(
                            ui,
                            &palette,
                            &title,
                            &chat.id,
                            42.0,
                            picture.as_deref(),
                        );
                        avatar = avatar_response.rect;
                        if chat.disappearing_timer().is_some() {
                            widgets::paint_disappearing_badge(ui, &palette, avatar_response.rect);
                        }
                        ui.add_space(11.0);
                        ui.vertical(|ui| {
                            let width = ui.available_width().max(80.0);
                            ui.set_max_width(width);
                            if subtitle.is_empty() {
                                ui.allocate_ui_with_layout(
                                    vec2(width, 42.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        text = widgets::rich_text(
                                            ui,
                                            &title,
                                            theme::semibold(16.0),
                                            palette.text,
                                        )
                                        .rect;
                                    },
                                );
                            } else {
                                let column_h = 38.0;
                                let top_pad =
                                    (avatar.center().y - column_h / 2.0 - ui.cursor().top())
                                        .max(0.0);
                                ui.add_space(top_pad);
                                ui.allocate_ui_with_layout(
                                    vec2(width, column_h),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        text = widgets::rich_text(
                                            ui,
                                            &title,
                                            theme::semibold(16.0),
                                            palette.text,
                                        )
                                        .rect;
                                        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                                            text = text.union(
                                                widgets::rich_text(
                                                    ui,
                                                    &subtitle,
                                                    theme::regular(13.0),
                                                    color,
                                                )
                                                .rect,
                                            );
                                        });
                                    },
                                );
                            }
                        });
                    },
                );
            })
            .response;
        let info_id = ui.id().with("chat-header-info");
        let hit_rect = if text.is_positive() {
            avatar.union(text).expand2(vec2(6.0, 3.0))
        } else {
            block.rect
        };
        let block_resp = ui
            .interact(block.rect, info_id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let hover_t = crate::motion::hover(ui.ctx(), info_id.with("hover"), block_resp.hovered());
        if hover_t > 0.001 && hit_rect.is_positive() {
            ui.painter().set(
                info_hover_slot,
                egui::Shape::rect_filled(
                    hit_rect,
                    CornerRadius::same(12),
                    palette.tint(0.07 * hover_t),
                ),
            );
        }
        if block_resp.clicked() {
            app.actions.push(Action::OpenInfo(chat.id.clone()));
        }

        let leave_label = if chat.is_channel() {
            crate::i18n::gettext(app.locale, "Leave channel")
        } else {
            crate::i18n::gettext(app.locale, "Leave group")
        };
        let select_messages_label = crate::i18n::gettext(app.locale, "Select messages");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(room.right + caption_gap(room.right));
            // Apple macOS/iOS WhatsApp unified Liquid Glass capsule: [ Video  Phone  ••• ]
            let capsule_slot = ui.painter().add(egui::Shape::Noop);
            let mut capsule_union = Rect::NOTHING;
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(4.0);

            let more_active_slot = ui.painter().add(egui::Shape::Noop);
            let more = header_capsule_icon(
                ui,
                &palette,
                Icon::Ellipsis,
                palette.text,
                &crate::i18n::gettext(app.locale, "More"),
            )
            .tab_stop(Stop::ChatSearch);
            capsule_union = capsule_union.union(more.rect);
            let more_popup_id = more.id.with("popup");
            if egui::Popup::is_id_open(ui.ctx(), more_popup_id) {
                let active_disc =
                    Rect::from_center_size(more.rect.center(), Vec2::splat(36.0));
                let active_fill = if palette.dark {
                    Color32::from_white_alpha(38)
                } else {
                    Color32::from_black_alpha(18)
                };
                ui.painter().set(
                    more_active_slot,
                    egui::Shape::rect_filled(active_disc, CornerRadius::same(18), active_fill),
                );
            }

            let info_label = if chat.is_channel() {
                crate::i18n::gettext(app.locale, "Channel info")
            } else if chat.is_group() {
                crate::i18n::gettext(app.locale, "Group info")
            } else {
                crate::i18n::gettext(app.locale, "Contact info")
            };
            let mute_label = if chat.muted(crate::util::now()) {
                crate::i18n::gettext(app.locale, "Unmute")
            } else {
                crate::i18n::gettext(app.locale, "Mute notifications")
            };
            let disappearing_label = crate::i18n::gettext(app.locale, "Disappearing messages");
            let pin_label = if chat.pinned {
                crate::i18n::gettext(app.locale, "Unpin")
            } else {
                crate::i18n::gettext(app.locale, "Pin to top")
            };
            let archive_label = if chat.archived {
                crate::i18n::gettext(app.locale, "Unarchive")
            } else {
                crate::i18n::gettext(app.locale, "Archive")
            };
            let export_label = crate::i18n::gettext(app.locale, "Export chat…");
            let clear_label = crate::i18n::gettext(app.locale, "Clear chat");
            let delete_label = crate::i18n::gettext(app.locale, "Delete chat");
            let copy_number_label = crate::i18n::gettext(app.locale, "Copy number");
            let close_label = crate::i18n::gettext(app.locale, "Close chat");
            let search_label = crate::i18n::gettext(app.locale, "Search messages");
            let voice_call_label = crate::i18n::gettext(app.locale, "Voice call");
            let video_call_label = crate::i18n::gettext(app.locale, "Video call");
            let width = widgets::menu_width(
                ui,
                &[
                    info_label.as_ref(),
                    search_label.as_ref(),
                    voice_call_label.as_ref(),
                    video_call_label.as_ref(),
                    select_messages_label.as_ref(),
                    mute_label.as_ref(),
                    disappearing_label.as_ref(),
                    pin_label.as_ref(),
                    archive_label.as_ref(),
                    export_label.as_ref(),
                    clear_label.as_ref(),
                    delete_label.as_ref(),
                    leave_label.as_ref(),
                    copy_number_label.as_ref(),
                    close_label.as_ref(),
                    &super::blocking::label(app, &chat.id),
                ],
                true,
            )
            .max(230.0);
            #[cfg(any(test, feature = "demo"))]
            if app.open_header_menu.as_deref() == Some(chat.id.as_str()) {
                egui::Popup::open_id(ui.ctx(), more_popup_id);
            }
            let now = crate::util::now();
            let connected = app.is_connected();
            let timer_eligible = !chat.is_channel()
                && !chat.left
                && (!chat.is_group() || chat.can_edit_info())
                && !app.timer_saving.contains(&chat.id);
            egui::Popup::menu(&more)
                .align(egui::RectAlign::BOTTOM_END)
                .gap(8.0)
                .width(width)
                .frame(widgets::glass_menu_frame(&palette, 8, 16))
                .show(|ui| {
                    widgets::with_glass_popup(ui, &palette, 8.0, 16.0, |ui| {
                        if widgets::menu_item(
                            ui,
                            &palette,
                            Some(Icon::UserCircle),
                            info_label.as_ref(),
                        ) {
                            app.actions.push(Action::OpenInfo(chat.id.clone()));
                        }
                        if widgets::menu_item(
                            ui,
                            &palette,
                            Some(Icon::Search),
                            search_label.as_ref(),
                        ) {
                            app.actions.push(if app.chat_search_open {
                                Action::CloseChatSearch
                            } else {
                                Action::OpenChatSearch
                            });
                        }
                        if widgets::menu_item(
                            ui,
                            &palette,
                            Some(Icon::CheckSquare),
                            select_messages_label.as_ref(),
                        ) {
                            app.actions.push(Action::StartSelection);
                        }
                        if chat.muted(now) {
                            if widgets::menu_item(
                                ui,
                                &palette,
                                Some(Icon::Bell),
                                mute_label.as_ref(),
                            ) {
                                app.actions.push(Action::SetMuted(chat.id.clone(), None));
                            }
                        } else {
                            let options = [
                                (
                                    crate::i18n::gettext(app.locale, "8 hours"),
                                    Some(now + 8 * 3600),
                                ),
                                (
                                    crate::i18n::gettext(app.locale, "1 week"),
                                    Some(now + 7 * 86_400),
                                ),
                                (crate::i18n::gettext(app.locale, "Always"), Some(0)),
                            ];
                            let items: Vec<&str> =
                                options.iter().map(|(label, _)| label.as_ref()).collect();
                            widgets::submenu(
                                ui,
                                &palette,
                                Icon::BellOff,
                                mute_label.as_ref(),
                                &items,
                                |ui| {
                                    for (label, until) in &options {
                                        if widgets::menu_item(ui, &palette, None, label.as_ref()) {
                                            app.actions
                                                .push(Action::SetMuted(chat.id.clone(), *until));
                                            ui.close();
                                        }
                                    }
                                },
                            );
                        }
                        if timer_eligible {
                            let choices = [
                                (0u32, crate::i18n::gettext(app.locale, "Off")),
                                (86_400, crate::i18n::gettext(app.locale, "24 hours")),
                                (604_800, crate::i18n::gettext(app.locale, "7 days")),
                                (7_776_000, crate::i18n::gettext(app.locale, "90 days")),
                            ];
                            let items: Vec<&str> =
                                choices.iter().map(|(_, label)| label.as_ref()).collect();
                            let current_timer = chat.ephemeral_expiration.unwrap_or(0);
                            widgets::submenu(
                                ui,
                                &palette,
                                Icon::Timer,
                                disappearing_label.as_ref(),
                                &items,
                                |ui| {
                                    for (seconds, label) in &choices {
                                        let checked = current_timer == *seconds;
                                        if widgets::menu_item(
                                            ui,
                                            &palette,
                                            checked.then_some(Icon::Check),
                                            label.as_ref(),
                                        ) {
                                            app.actions.push(Action::SetDisappearingTimer {
                                                chat: chat.id.clone(),
                                                seconds: *seconds,
                                            });
                                            ui.close();
                                        }
                                    }
                                },
                            );
                        }
                        if folded && callable(chat, app.me.as_deref()) {
                            if widgets::menu_item(
                                ui,
                                &palette,
                                Some(Icon::Phone),
                                voice_call_label.as_ref(),
                            ) {
                                app.actions.push(Action::StartCall(chat.id.clone()));
                            }
                            if widgets::menu_item(
                                ui,
                                &palette,
                                Some(Icon::Video),
                                video_call_label.as_ref(),
                            ) {
                                app.actions.push(Action::StartVideoCall(chat.id.clone()));
                            }
                        }
                        if widgets::menu_item(
                            ui,
                            &palette,
                            Some(if chat.pinned { Icon::PinOff } else { Icon::Pin }),
                            pin_label.as_ref(),
                        ) {
                            app.actions
                                .push(Action::SetPinned(chat.id.clone(), !chat.pinned));
                        }
                        if widgets::menu_item(
                            ui,
                            &palette,
                            Some(Icon::Archive),
                            archive_label.as_ref(),
                        ) {
                            app.actions
                                .push(Action::SetArchived(chat.id.clone(), !chat.archived));
                        }
                        if widgets::menu_item_enabled(
                            ui,
                            &palette,
                            Some(Icon::Download),
                            export_label.as_ref(),
                            !chat.locked && app.chat_export.is_none(),
                        ) {
                            app.actions.push(Action::ShowDialog(Dialog::ExportChat {
                                chat: chat.id.clone(),
                                include_media: false,
                            }));
                        }
                        widgets::menu_separator(ui, &palette);
                        if widgets::menu_item_enabled(
                            ui,
                            &palette,
                            Some(Icon::Eraser),
                            clear_label.as_ref(),
                            connected,
                        ) {
                            app.actions
                                .push(Action::ShowDialog(Dialog::ConfirmClearChat(
                                    chat.id.clone(),
                                )));
                        }
                        if widgets::menu_item_danger_enabled(
                            ui,
                            &palette,
                            Some(Icon::Trash),
                            delete_label.as_ref(),
                            connected,
                        ) {
                            app.actions
                                .push(Action::ShowDialog(Dialog::ConfirmDeleteChat(
                                    chat.id.clone(),
                                )));
                        }
                        super::blocking::menu(app, ui, &chat.id);
                        if chat.can_leave(&app.our_ids())
                            && widgets::menu_item_danger(
                                ui,
                                &palette,
                                Some(Icon::LogOut),
                                leave_label.as_ref(),
                            )
                        {
                            app.actions
                                .push(Action::ShowDialog(Dialog::ConfirmLeaveGroup(
                                    chat.id.clone(),
                                )));
                        }
                        if let Some(phone) = chat.phone()
                            && widgets::menu_item(
                                ui,
                                &palette,
                                Some(Icon::Copy),
                                copy_number_label.as_ref(),
                            )
                        {
                            app.actions.push(Action::CopyText(format!("+{phone}")));
                        }
                        if widgets::menu_item(ui, &palette, Some(Icon::X), close_label.as_ref()) {
                            app.actions.push(Action::CloseChat);
                        }
                    });
                });

            if call_buttons > 0.0 {
                let (call_tooltip, call_icon, call_fill, call) = if call_here {
                    (
                        crate::i18n::gettext(app.locale, "Hang up").into_owned(),
                        Icon::PhoneOff,
                        palette.danger,
                        Action::HangupCall,
                    )
                } else {
                    (
                        crate::i18n::gettext(app.locale, "Voice call").into_owned(),
                        Icon::Phone,
                        palette.text,
                        Action::StartCall(chat.id.clone()),
                    )
                };
                let call_button =
                    header_capsule_icon(ui, &palette, call_icon, call_fill, &call_tooltip);
                capsule_union = capsule_union.union(call_button.rect);
                if call_button.clicked() {
                    app.actions.push(call);
                }
                if !call_here {
                    let tip = crate::i18n::gettext(app.locale, "Video call");
                    let video = header_capsule_icon(ui, &palette, Icon::Video, palette.text, &tip);
                    capsule_union = capsule_union.union(video.rect);
                    if video.clicked() {
                        app.actions.push(Action::StartVideoCall(chat.id.clone()));
                    }
                }
            }

            // Frosted macOS 26 Liquid Glass capsule around [ Video  Phone  ••• ]
            if capsule_union.is_positive() {
                let center_y = more.rect.center().y;
                let pill_rect = Rect::from_min_max(
                    pos2(capsule_union.left() - 8.0, center_y - 21.0),
                    pos2(capsule_union.right() + 8.0, center_y + 21.0),
                );
                ui.painter().set(
                    capsule_slot,
                    super::glass::surface(&palette, pill_rect, 21.0, palette.glass_control()),
                );
                ui.add_space(8.0);
            }

            // Narrow window Back button in its own circular glass pill.
            if narrow {
                let back_glass = ui.painter().add(egui::Shape::Noop);
                let back_label = if app.page == crate::model::Page::Calls {
                    crate::i18n::gettext(app.locale, "Back to the calls").into_owned()
                } else {
                    "Back to chats".to_owned()
                };
                let back =
                    header_capsule_icon(ui, &palette, Icon::ArrowLeft, palette.text, &back_label)
                        .tab_stop(Stop::Back);
                let disc = Rect::from_center_size(back.rect.center(), Vec2::splat(40.0));
                ui.painter().set(
                    back_glass,
                    super::glass::surface(&palette, disc, 20.0, palette.glass_control()),
                );
                ui.ctx()
                    .data_mut(|data| data.insert_temp(back_button_id(), back.rect));
                if back.clicked() {
                    app.actions.push(Action::CloseChat);
                }
            }
        });
    });
    ui.ctx()
        .data_mut(|data| data.insert_temp(header_row_id(), row.response.rect));
}

/// Interactive icon inside the macOS/iOS header Liquid Glass capsule with smooth
/// hover illumination and tactile press scaling.
pub(super) fn header_capsule_icon(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    color: Color32,
    tooltip: &str,
) -> egui::Response {
    let size = 21.0;
    let edge = 38.0;
    let (rect, response) = ui.allocate_exact_size(vec2(edge + 2.0, edge), Sense::click());
    theme::reveal_focus(&response);
    theme::focus_outline(ui, response.id, rect, 14.0);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
    });
    if ui.is_rect_visible(rect) {
        let hover_t = crate::motion::hover(
            ui.ctx(),
            response.id.with("hover"),
            response.hovered() || response.has_focus(),
        );
        if hover_t > 0.001 {
            ui.painter().rect_filled(
                rect.shrink2(vec2(2.0, 2.0)),
                CornerRadius::same(14),
                palette.tint(0.10 * hover_t),
            );
        }
        let press = if response.is_pointer_button_down_on() {
            0.90
        } else {
            1.0 + 0.04 * hover_t
        };
        let fg = theme::blend(color, palette.accent, hover_t * 0.35);
        theme::paint_icon(ui, icon, rect, size * press, fg);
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

/// Where the chat header was last laid out, for the panes beside it.
pub fn header_rect_id() -> egui::Id {
    egui::Id::new("conversation-header")
}

/// Where a narrow window's Back was laid out, for interaction tests.
pub fn back_button_id() -> egui::Id {
    egui::Id::new("conversation-back")
}

/// Where the conversation header's row was laid out, for layout tests.
pub fn header_row_id() -> egui::Id {
    egui::Id::new("conversation-header-row")
}

/// Chat-header subtitle.
pub(super) fn subtitle(app: &App, chat: &Chat) -> (String, Color32) {
    let palette = app.palette;
    let typing = app.typing_in(&chat.id);
    if !typing.is_empty() {
        let activity = typing[0].2;
        let text = if chat.is_group() {
            let describe = |activity| {
                let names: Vec<&str> = typing
                    .iter()
                    .filter(|(_, _, other)| *other == activity)
                    .map(|(_, name, _)| name.as_str())
                    .collect();
                match (activity, names.as_slice()) {
                    (_, []) => None,
                    (ChatActivity::RecordingAudio, [one]) => Some(
                        crate::i18n::gettext(app.locale, "{name} is recording audio…")
                            .replace("{name}", one),
                    ),
                    (ChatActivity::RecordingAudio, [rest @ .., last]) => Some(
                        crate::i18n::gettext(app.locale, "{names} and {last} are recording audio…")
                            .replace("{names}", &rest.join(", "))
                            .replace("{last}", last),
                    ),
                    (_, [one]) => Some(format!("{one} is typing…")),
                    (_, [rest @ .., last]) => {
                        Some(format!("{} and {last} are typing…", rest.join(", ")))
                    }
                }
            };
            [ChatActivity::Typing, ChatActivity::RecordingAudio]
                .into_iter()
                .filter_map(describe)
                .collect::<Vec<_>>()
                .join(" · ")
        } else if activity == ChatActivity::RecordingAudio {
            crate::i18n::gettext(app.locale, "recording audio…").into_owned()
        } else {
            "typing…".to_owned()
        };
        return (text, palette.accent);
    }
    if chat.is_group() {
        let names = app.participant_names(chat);
        return (
            if names.is_empty() {
                "Group".to_owned()
            } else {
                names
            },
            palette.secondary,
        );
    }
    if let Some(presence) = app.presence.get(&chat.id) {
        if presence.online {
            return ("online".to_owned(), palette.accent);
        }
        if let Some(seen) = presence.last_seen {
            return (crate::util::last_seen(app.locale, seen), palette.secondary);
        }
    }
    match chat.phone() {
        Some(phone) if !app.is_saved_contact(&chat.id) => {
            (crate::util::phone(phone), palette.secondary)
        }
        _ => (String::new(), palette.secondary),
    }
}
