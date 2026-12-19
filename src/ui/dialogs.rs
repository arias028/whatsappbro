//! Shortcuts, account, linking, contact, and chat dialogs.

use egui::{Align, CornerRadius, Frame, Layout, Margin, Rect, Sense, Stroke, Vec2, pos2, vec2};

use crate::app::App;
use crate::model::{Action, Dialog};
use crate::theme::{self, Icon};

/// The dialogs' `Modal`, the layer they are drawn on.
pub(crate) fn modal_id() -> egui::Id {
    egui::Id::new("dialog")
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let fade_id = modal_id().with("apple-fade");
    let Some(dialog) = app.dialog.clone() else {
        let fade = crate::motion::fade(ctx, fade_id, false, 0.18, 0.14);
        if fade > 0.01 {
            let screen = ctx.content_rect();
            egui::Area::new(fade_id.with("backdrop"))
                .order(egui::Order::Foreground)
                .fixed_pos(screen.min)
                .interactable(false)
                .show(ctx, |ui| {
                    ui.painter().rect_filled(
                        screen,
                        0.0,
                        app.palette.shadow.gamma_multiply(0.72 * fade),
                    );
                });
        }
        return;
    };
    let palette = app.palette;
    let margin = if matches!(dialog, Dialog::Forward { .. } | Dialog::NewChat) {
        14_i8
    } else {
        18_i8
    };
    let fade = crate::motion::fade(ctx, fade_id, true, 0.20, 0.14);
    let frame = Frame::new()
        .fill(egui::Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::same(margin));
    let response = egui::Modal::new(modal_id())
        .frame(frame)
        .backdrop_color(palette.shadow.gamma_multiply(0.72 * fade))
        .show(ctx, |ui| {
            ui.multiply_opacity(fade);
            draw_dialog_body(app, ui, dialog, margin, fade);
        });
    #[cfg(any(test, feature = "demo"))]
    if matches!(app.dialog, Some(Dialog::Forward { .. })) {
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new(("forward-layout", "modal")),
                response.response.rect,
            )
        });
    }
    if response.should_close() {
        app.actions.push(Action::CloseDialog);
    }
}

pub(super) fn draw_dialog_body(app: &mut App, ui: &mut egui::Ui, dialog: Dialog, margin: i8, fade: f32) {
    let palette = app.palette;
    let glass_bg = ui.painter().add(egui::Shape::Noop);
    ui.set_width(match dialog {
        Dialog::Shortcuts => shortcuts_width(ui.ctx().content_rect().width()),
        Dialog::About => 380.0,
        Dialog::ConfirmUnlink => 380.0,
        Dialog::ConfirmRemoveAccount(_) => 380.0,
        Dialog::ConfirmClearMediaCache(_) => 380.0,
        Dialog::ConfirmLeaveGroup(_) => 380.0,
        Dialog::PairWithPhone => 380.0,
        Dialog::NewContact => 380.0,
        Dialog::NewChat => 430.0,
        Dialog::UnlockLockedChats | Dialog::ConfirmLockChat(_) => 380.0,
        Dialog::ConfirmDeleteChat(_) | Dialog::JoinGroup | Dialog::ConfirmStartOver => 380.0,
        Dialog::ConfirmClearChat(_) => 380.0,
        Dialog::ExportChat { .. } => {
            380.0_f32.min((ui.ctx().content_rect().width() - 48.0).max(180.0))
        }
        Dialog::ConfirmBlock { .. } => 380.0,
        Dialog::BlockedContacts => {
            420.0_f32.min((ui.ctx().content_rect().width() - 48.0).max(180.0))
        }
        Dialog::ConfirmDeleteMessage { .. } | Dialog::ConfirmDeleteSelection { .. } => 380.0,
        Dialog::ConfirmRemoveStickerPack { .. } => 380.0,
        Dialog::StickerPack => 420.0,
        Dialog::StickerMaker => 400.0,
        Dialog::Forward { .. } => {
            let width = ui.ctx().content_rect().width();
            (width * 0.6)
                .clamp(420.0, 760.0)
                .min((width - 48.0).max(1.0))
        }
        Dialog::CreatePoll(_) => 420.0,
        Dialog::SendLocation(_) => 420.0,
        Dialog::PollResults { .. }
        | Dialog::InteractiveList { .. }
        | Dialog::MessageInfo { .. } => {
            420.0_f32.min((ui.ctx().content_rect().width() - 64.0).max(180.0))
        }
        Dialog::Labels => 460.0,
        Dialog::AddGroupMembers(_) => 420.0,
        Dialog::ConfirmResetInviteLink(_) | Dialog::ConfirmRemoveMember { .. } => 380.0,
    });
    ui.spacing_mut().item_spacing.y = 8.0;
    match dialog {
        Dialog::CreatePoll(chat) => super::polls::create(app, ui, &chat),
        Dialog::SendLocation(chat) => super::locations::send(app, ui, &chat),
        Dialog::PollResults { chat, message } => super::polls::results(app, ui, &chat, &message),
        Dialog::InteractiveList {
            chat,
            message,
            button,
        } => interactive_list(app, ui, &chat, &message, button),
        Dialog::Labels => super::labels::manager(app, ui, &palette),
        Dialog::Shortcuts => shortcuts(app, ui),
        Dialog::About => about(app, ui),
        Dialog::ConfirmUnlink => confirm_unlink(app, ui),
        Dialog::ConfirmRemoveAccount(id) => confirm_remove(app, ui, id),
        Dialog::ConfirmClearMediaCache(id) => confirm_clear_media(app, ui, id),
        Dialog::ConfirmLeaveGroup(id) => confirm_leave_group(app, ui, &id),
        Dialog::PairWithPhone => pair_with_phone(app, ui),
        Dialog::NewContact => new_contact(app, ui),
        Dialog::NewChat => new_chat(app, ui),
        Dialog::UnlockLockedChats => unlock_locked_chats(app, ui),
        Dialog::ConfirmLockChat(id) => confirm_lock_chat(app, ui, &id),
        Dialog::ConfirmDeleteChat(id) => confirm_delete_chat(app, ui, &id),
        Dialog::ConfirmClearChat(id) => confirm_clear_chat(app, ui, &id),
        Dialog::ExportChat {
            chat,
            include_media,
        } => super::chat_export::show(app, ui, &chat, include_media),
        Dialog::BlockedContacts => super::blocking::list(app, ui),
        Dialog::ConfirmBlock { chat, blocked, .. } => {
            super::blocking::confirmation(app, ui, &chat, blocked)
        }
        Dialog::ConfirmDeleteMessage {
            chat,
            message,
            for_everyone,
        } => confirm_delete_message(app, ui, &chat, &message, for_everyone),
        Dialog::ConfirmRemoveStickerPack { name, dir } => {
            confirm_remove_sticker_pack(app, ui, &name, dir)
        }
        Dialog::ConfirmDeleteSelection {
            chat,
            messages,
            for_everyone,
        } => {
            confirm_delete_messages(app, ui, &chat, &messages, for_everyone, true);
        }
        Dialog::Forward { messages, .. } => forward(app, ui, &messages),
        Dialog::JoinGroup => join_group(app, ui),
        Dialog::ConfirmStartOver => confirm_start_over(app, ui),
        Dialog::StickerPack => sticker_pack(app, ui),
        Dialog::StickerMaker => sticker_maker(app, ui),
        Dialog::MessageInfo { chat, message } => {
            super::message_info::show(app, ui, &chat, &message)
        }
        Dialog::AddGroupMembers(_) => {
            if app.new_group.is_some() {
                super::new_group::show(app, ui);
            } else {
                app.actions.push(Action::CloseDialog);
            }
        }
        Dialog::ConfirmResetInviteLink(chat) => confirm_reset_invite_link(app, ui, &chat),
        Dialog::ConfirmRemoveMember { chat, member } => {
            confirm_remove_member(app, ui, &chat, &member)
        }
    }
    let outer = ui.min_rect().expand(f32::from(margin));
    if outer.is_positive() {
        ui.painter().set(
            glass_bg,
            super::glass::surface_faded(&palette, outer, 20.0, palette.glass_popup(), fade),
        );
    }
}

pub(super) fn interactive_list(app: &mut App, ui: &mut egui::Ui, chat: &str, message: &str, button: usize) {
    use super::widgets;
    use crate::model::{Content, InteractiveAction};

    let palette = app.palette;
    let row = app
        .conversations
        .get(chat)
        .and_then(|c| c.message(message))
        .cloned();
    let selected = row.as_ref().and_then(|row| match &row.content {
        Content::Interactive {
            card: Some(card), ..
        } => card.buttons.get(button),
        _ => None,
    });
    ui.horizontal(|ui| {
        let default_label = crate::i18n::gettext(app.locale, "Choose an option");
        let label = selected.map_or(default_label.as_ref(), |button| button.label.as_str());
        let heading = widgets::line(
            ui,
            label,
            theme::semibold(18.0),
            palette.text,
            (ui.available_width() - 36.0).max(1.0),
            2,
        );
        let (rect, _) = ui.allocate_exact_size(heading.size(), Sense::hover());
        heading.paint(ui, rect.min, palette.text);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::icon_button(
                ui,
                Icon::X,
                16.0,
                palette.secondary,
                palette.text,
                &crate::i18n::gettext(app.locale, "Close"),
            )
            .clicked()
            {
                app.actions.push(Action::CloseDialog);
            }
        });
    });
    let Some(InteractiveAction::Select(options)) = selected.map(|button| &button.action) else {
        widgets::rich_text(
            ui,
            &crate::i18n::gettext(app.locale, "This list is no longer available."),
            theme::regular(14.0),
            palette.secondary,
        );
        return;
    };
    let available = row.as_ref().is_some_and(|row| !row.from_me && !row.edited)
        && app.chat(chat).is_some_and(|chat| chat.can_send());
    let pending = app
        .interactive_sending
        .contains(&(chat.to_owned(), message.to_owned()));
    let enabled = available && app.link.is_connected() && !pending;
    if !enabled {
        let reason = if !available {
            crate::i18n::gettext(app.locale, "This list can no longer receive replies.")
        } else if pending {
            crate::i18n::gettext(app.locale, "Sending reply…")
        } else {
            crate::i18n::gettext(app.locale, "Connect to WhatsApp to reply")
        };
        widgets::rich_text(ui, &reason, theme::regular(13.0), palette.secondary);
    }
    ui.add_space(8.0);
    let height = (ui.ctx().content_rect().height() - 200.0).clamp(100.0, 420.0);
    egui::ScrollArea::vertical()
        .id_salt(("interactive-list", chat, message, button))
        .max_height(height)
        .min_scrolled_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let mut section = "";
                for (choice, option) in options.iter().enumerate() {
                    if section != option.section {
                        section = &option.section;
                        if !section.is_empty() {
                            ui.add_space(8.0);
                            widgets::rich_text(
                                ui,
                                section,
                                theme::semibold(12.5),
                                palette.secondary,
                            );
                            ui.add_space(4.0);
                        }
                    }
                    let id = super::conversation::bubble_id(chat, message).with((
                        "interactive-option",
                        button,
                        choice,
                    ));
                    if interactive_option(ui, &palette, option, id).clicked() {
                        app.actions.push(Action::ReplyInteractive {
                            chat: chat.to_owned(),
                            message: message.to_owned(),
                            button,
                            choice: Some(choice),
                        });
                        app.actions.push(Action::CloseDialog);
                    }
                }
            });
        });
}

/// List choices preserve emoji and wrap their descriptions without clipping.
pub(super) fn interactive_option(
    ui: &mut egui::Ui,
    palette: &crate::theme::Palette,
    option: &crate::model::InteractiveOption,
    id: egui::Id,
) -> egui::Response {
    let width = ui.available_width().max(1.0);
    let title = super::widgets::line(
        ui,
        &option.title,
        theme::medium(14.0),
        palette.text,
        (width - 52.0).max(1.0),
        2,
    );
    let description = (!option.description.is_empty()).then(|| {
        super::widgets::line(
            ui,
            &option.description,
            theme::regular(12.5),
            palette.secondary,
            (width - 52.0).max(1.0),
            3,
        )
    });
    let height =
        (title.size().y + description.as_ref().map_or(0.0, |line| line.size().y + 4.0) + 20.0)
            .max(60.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let sense = if ui.is_enabled() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &option.title)
    });
    ui.ctx().data_mut(|data| data.insert_temp(id, rect));
    if ui.is_enabled() && (response.hovered() || response.has_focus()) {
        ui.painter().rect_filled(
            rect,
            8.0,
            palette
                .text
                .gamma_multiply(if response.is_pointer_button_down_on() {
                    0.10
                } else {
                    0.06
                }),
        );
    }
    ui.painter().circle_stroke(
        egui::pos2(rect.right() - 18.0, rect.center().y),
        7.0,
        Stroke::new(1.5, palette.secondary),
    );
    theme::reveal_focus(&response);
    let pos = rect.min + vec2(10.0, 10.0);
    title.paint(ui, pos, palette.text);
    if let Some(description) = description {
        description.paint(ui, pos + vec2(0.0, title.size().y + 4.0), palette.secondary);
    }
    if ui.is_enabled() {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

pub(super) fn unlock_locked_chats(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let setup = app.settings.chat_lock_code_hash.is_none();
    let title_text = if setup {
        crate::i18n::gettext(app.locale, "Set up locked chats")
    } else {
        crate::i18n::gettext(app.locale, "Locked chats")
    };
    title(ui, app, &title_text);
    let desc_text = if setup {
        crate::i18n::gettext(
            app.locale,
            "Choose a local code to open the Locked tab. It is separate from your phone's code. This hides chats in WhatsappBro, it does not add another encryption layer.",
        )
    } else {
        crate::i18n::gettext(
            app.locale,
            "Enter your local WhatsappBro code. Leaving the Locked tab or closing the window locks it again.",
        )
    };
    theme::paragraph(ui, desc_text, theme::regular(13.0), palette.secondary);
    let entry_id = ui.make_persistent_id("locked-code");
    let confirm_id = ui.make_persistent_id("locked-code-confirm");
    // TextEdit consumes Enter while surrendering focus. Capture and consume
    // it before drawing either editor instead of looking for it afterwards.
    let mut submit = ui
        .memory(|memory| memory.has_focus(entry_id) || (setup && memory.has_focus(confirm_id)))
        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    let local_code_hint = crate::i18n::gettext(app.locale, "Local code");
    let entry = ui.add(
        egui::TextEdit::singleline(&mut app.chat_lock_entry)
            .id(entry_id)
            .password(true)
            .hint_text(local_code_hint)
            .desired_width(f32::INFINITY),
    );
    if ui.memory(|memory| memory.focused().is_none()) {
        entry.request_focus();
    }
    if setup {
        let confirm_code_hint = crate::i18n::gettext(app.locale, "Confirm code");
        ui.add(
            egui::TextEdit::singleline(&mut app.chat_lock_confirm)
                .id(confirm_id)
                .password(true)
                .hint_text(confirm_code_hint)
                .desired_width(f32::INFINITY),
        );
    }
    if app.chat_lock_error {
        theme::paragraph(
            ui,
            crate::i18n::gettext(app.locale, "That code did not match. Try again."),
            theme::regular(13.0),
            palette.danger,
        );
    }
    let ready = !app.chat_lock_entry.trim().is_empty()
        && (!setup || app.chat_lock_entry.trim() == app.chat_lock_confirm.trim());
    ui.horizontal(|ui| {
        let button_label = if setup {
            crate::i18n::gettext(app.locale, "Set code and open")
        } else {
            crate::i18n::gettext(app.locale, "Open locked chats")
        };
        submit |= ui
            .add_enabled_ui(ready, |ui| {
                theme::pill_button(ui, &palette, &button_label, true)
            })
            .inner
            .clicked();
        if theme::pill_button(
            ui,
            &palette,
            &crate::i18n::gettext(app.locale, "Cancel"),
            false,
        )
        .clicked()
        {
            app.actions.push(Action::CloseDialog);
        }
    });
    if submit && ready {
        let code = std::mem::take(&mut app.chat_lock_entry);
        app.actions.push(if setup {
            Action::CreateChatLockCode(code)
        } else {
            Action::UnlockLockedFolder(code)
        });
    }
}

pub(super) fn confirm_lock_chat(app: &mut App, ui: &mut egui::Ui, id: &str) {
    let palette = app.palette;
    title(
        ui,
        app,
        &crate::i18n::gettext(app.locale, "Lock this chat?"),
    );
    theme::paragraph(
        ui,
        crate::i18n::gettext(
            app.locale,
            "This moves the chat to the Locked tab, hiding it from the normal chat list, search, unread badges, and notifications. The lock status also syncs to your phone. Open Locked with a separate local WhatsappBro code to read it.",
        ),
        theme::regular(13.0),
        palette.secondary,
    );
    ui.horizontal(|ui| {
        if theme::pill_button(
            ui,
            &palette,
            &crate::i18n::gettext(app.locale, "Lock chat"),
            true,
        )
        .clicked()
        {
            app.actions.push(Action::SetLocked(id.to_owned(), true));
            app.actions.push(Action::CloseDialog);
            if app.settings.chat_lock_code_hash.is_none() {
                app.actions.push(Action::OpenLockedFolder);
            }
        }
        if theme::pill_button(
            ui,
            &palette,
            &crate::i18n::gettext(app.locale, "Cancel"),
            false,
        )
        .clicked()
        {
            app.actions.push(Action::CloseDialog);
        }
    });
}

pub(super) const CONTACT_ROW_HEIGHT: f32 = 54.0;

pub(super) fn new_chat(app: &mut App, ui: &mut egui::Ui) {
    // Making a group turns the same dialog into its steps.
    if app.new_group.is_some() {
        super::new_group::show(app, ui);
        return;
    }
    let palette = app.palette;
    title(ui, app, &crate::i18n::gettext(app.locale, "New chat"));
    ui.add_space(2.0);
    let width = ui.available_width();
    let field = egui::Id::new("new-chat-search");
    let open_first = !app.new_chat_search.trim().is_empty()
        && ui.memory(|memory| memory.has_focus(field))
        && ui.input_mut(|input| super::keys::take_plain(input, egui::Key::Enter));

    // Apple Liquid Glass pill search input (no green focus border)
    let search_hint = "Name, number, @username";
    let search = super::widgets::search_field(
        ui,
        &palette,
        field,
        &mut app.new_chat_search,
        search_hint,
        width,
    );
    if ui.memory(|memory| memory.focused().is_none()) {
        search.request_focus();
    }
    ui.add_space(4.0);

    let needle = crate::util::search_key(app.new_chat_search.trim());
    let contacts = prepared_contacts(ui.ctx(), app, &needle);
    let offer_self = app.offers_self(&needle);
    if let Some(first) = contacts
        .first()
        .filter(|_| open_first && !needle.is_empty())
    {
        app.actions.push(Action::StartChat {
            id: first.contact.id.clone(),
            name: first.name.clone(),
            dismiss_dialog: true,
        });
    }

    // Frequent chats cached by chat count & top activity when not filtering
    let frequent: Vec<crate::model::Chat> = if needle.is_empty() {
        frequent_chats_cached(ui.ctx(), app)
    } else {
        Vec::new()
    };

    let room = (ui.ctx().content_rect().height() - 220.0).clamp(220.0, 520.0);
    let show_scrubber = needle.is_empty() && contacts.len() > 6;
    let list_width = if show_scrubber {
        (width - 22.0).max(160.0)
    } else {
        width
    };
    let jump_letter_id = egui::Id::new("new-chat-jump-letter");
    let jump_letter = ui.ctx().data_mut(|data| {
        let ch = data.get_temp::<char>(jump_letter_id);
        data.remove::<char>(jump_letter_id);
        ch
    });

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.allocate_ui_with_layout(vec2(list_width, room), Layout::top_down(Align::Min), |ui| {
            let scroll = egui::ScrollArea::vertical()
                .id_salt("new-chat-contacts")
                .max_height(room)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(list_width);
                    // 1. Grouped Apple Inset Card: New group & New contact
                    if needle.is_empty() {
                        apple_group_card(ui, &palette, |ui| {
                            let new_group = crate::i18n::gettext(app.locale, "New group");
                            if apple_action_row(ui, &palette, Icon::Users, &new_group, true)
                                .clicked()
                            {
                                app.actions.push(Action::StartNewGroup);
                            }
                            let add_contact = crate::i18n::gettext(app.locale, "Add contact");
                            if apple_action_row(ui, &palette, Icon::UserPlus, &add_contact, false)
                                .clicked()
                            {
                                app.actions.push(Action::ShowDialog(Dialog::NewContact));
                            }
                        });
                        ui.add_space(8.0);
                    }

                    // 2. "Frequently contacted" Apple Grouped Card
                    if !frequent.is_empty() {
                        apple_section_heading(ui, &palette, "Frequently contacted", None);
                        apple_group_card(ui, &palette, |ui| {
                            let last_idx = frequent.len().saturating_sub(1);
                            for (idx, chat) in frequent.iter().enumerate() {
                                let title = app.chat_title(chat);
                                let pic = app.avatar(&chat.id);
                                if apple_person_row(
                                    ui,
                                    &palette,
                                    &chat.id,
                                    &title,
                                    None,
                                    pic.as_deref(),
                                    false,
                                    idx < last_idx,
                                )
                                .clicked()
                                {
                                    app.actions.push(Action::OpenChat(chat.id.clone()));
                                    app.actions.push(Action::CloseDialog);
                                }
                            }
                        });
                        ui.add_space(8.0);
                    }

                    // 3. "Contacts on WhatsApp" Virtualized Apple Grouped Card
                    let count_badge = (!contacts.is_empty()).then_some(contacts.len());
                    apple_section_heading(ui, &palette, "Contacts on WhatsApp", count_badge);
                    if contacts.is_empty() && !offer_self {
                        ui.ctx().data_mut(|data| {
                            data.remove::<String>(super::chats::revealed_row_id())
                        });
                        theme::text(
                            ui,
                            crate::i18n::gettext(app.locale, "No matching contacts"),
                            theme::regular(13.0),
                            palette.secondary,
                        );
                    } else {
                        apple_group_card(ui, &palette, |ui| {
                            if offer_self && let Some(me) = app.me.clone() {
                                let self_name = app.self_title();
                                let self_detail =
                                    crate::i18n::gettext(app.locale, "Message yourself");
                                let pic = app.avatar(&me);
                                if apple_person_row(
                                    ui,
                                    &palette,
                                    &me,
                                    &self_name,
                                    Some(self_detail.as_ref()),
                                    pic.as_deref(),
                                    false,
                                    !contacts.is_empty(),
                                )
                                .clicked()
                                {
                                    app.actions.push(Action::MessageYourself);
                                }
                            }

                            let total = contacts.len();
                            if total == 0 {
                                return;
                            }
                            let start_y = ui.cursor().min.y;
                            let left_x = ui.min_rect().left();

                            // Instant O(N) initial lookup + direct scroll jump (works even across 10k+ offscreen rows!)
                            if let Some(target_ch) = jump_letter {
                                let target_idx = contacts
                                    .iter()
                                    .position(|entry| {
                                        entry.initial.is_some_and(|ch| ch >= target_ch)
                                    })
                                    .unwrap_or_else(|| total.saturating_sub(1));
                                let target_rect = Rect::from_min_size(
                                    pos2(left_x, start_y + target_idx as f32 * CONTACT_ROW_HEIGHT),
                                    vec2(list_width, CONTACT_ROW_HEIGHT),
                                );
                                ui.scroll_to_rect_animation(
                                    target_rect,
                                    Some(Align::TOP),
                                    egui::style::ScrollAnimation::none(),
                                );
                            }

                            // Auto-scroll to first search match once per distinct match id
                            let revealed = super::chats::revealed_row_id();
                            if !needle.is_empty() {
                                let first_id = &contacts[0].contact.id;
                                if ui
                                    .ctx()
                                    .data(|data| data.get_temp::<String>(revealed))
                                    .as_deref()
                                    != Some(first_id.as_str())
                                {
                                    let top_rect = Rect::from_min_size(
                                        pos2(left_x, start_y),
                                        vec2(list_width, CONTACT_ROW_HEIGHT),
                                    );
                                    ui.scroll_to_rect(top_rect, Some(Align::Center));
                                    ui.ctx().data_mut(|data| {
                                        data.insert_temp(revealed, first_id.clone())
                                    });
                                }
                            } else {
                                ui.ctx().data_mut(|data| data.remove::<String>(revealed));
                            }

                            // Viewport row virtualization: only allocate & paint visible rows (+3 buffer rows)
                            let clip = ui.clip_rect();
                            let first = (((clip.top() - start_y) / CONTACT_ROW_HEIGHT).floor()
                                as isize
                                - 3)
                            .clamp(0, total as isize)
                                as usize;
                            let last =
                                (((clip.bottom() - start_y) / CONTACT_ROW_HEIGHT).ceil() as isize
                                    + 3)
                                .clamp(0, total as isize) as usize;
                            let first = first.min(last);

                            if first > 0 {
                                ui.add_space(first as f32 * CONTACT_ROW_HEIGHT);
                            }
                            let last_idx = total.saturating_sub(1);
                            for index in first..last {
                                let entry = &contacts[index];
                                let selected = index == 0 && !needle.is_empty();
                                let pic = app.avatar(&entry.contact.id);
                                let resp = ui
                                    .push_id(&entry.contact.id, |ui| {
                                        apple_person_row(
                                            ui,
                                            &palette,
                                            &entry.contact.id,
                                            &entry.name,
                                            entry.detail.as_deref(),
                                            pic.as_deref(),
                                            selected,
                                            index < last_idx,
                                        )
                                    })
                                    .inner;
                                if resp.clicked() {
                                    app.actions.push(Action::StartChat {
                                        id: entry.contact.id.clone(),
                                        name: entry.name.clone(),
                                        dismiss_dialog: true,
                                    });
                                }
                            }
                            if last < total {
                                ui.add_space((total - last) as f32 * CONTACT_ROW_HEIGHT);
                            }
                        });
                    }
                });

            // Soft top and bottom scroll edge-fade gradients so cards dissolve
            // smoothly instead of hard-clipping against the modal viewport.
            let vp = scroll.inner_rect;
            let offset_y = scroll.state.offset.y;
            let content_h = scroll.content_size.y;
            let fade_h = 28.0_f32.min(vp.height() * 0.22);
            if fade_h > 1.0 && vp.is_positive() {
                let painter = ui.painter().with_clip_rect(vp);
                let edge_base = palette.overlay;
                if offset_y > 1.0 {
                    let strength = (offset_y / 18.0).clamp(0.0, 1.0);
                    let edge_col = edge_base.gamma_multiply(0.95 * strength);
                    let top_rect = Rect::from_min_max(
                        vp.left_top(),
                        pos2(vp.right(), vp.top() + fade_h),
                    );
                    let mut mesh = egui::Mesh::default();
                    mesh.colored_vertex(top_rect.left_top(), edge_col);
                    mesh.colored_vertex(top_rect.right_top(), edge_col);
                    mesh.colored_vertex(top_rect.right_bottom(), egui::Color32::TRANSPARENT);
                    mesh.colored_vertex(top_rect.left_bottom(), egui::Color32::TRANSPARENT);
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(0, 2, 3);
                    painter.add(egui::Shape::mesh(mesh));
                }
                let remaining = content_h - (vp.height() + offset_y);
                if remaining > 1.0 {
                    let strength = (remaining / 18.0).clamp(0.0, 1.0);
                    let edge_col = edge_base.gamma_multiply(0.95 * strength);
                    let bot_rect = Rect::from_min_max(
                        pos2(vp.left(), vp.bottom() - fade_h),
                        vp.right_bottom(),
                    );
                    let mut mesh = egui::Mesh::default();
                    mesh.colored_vertex(bot_rect.left_top(), egui::Color32::TRANSPARENT);
                    mesh.colored_vertex(bot_rect.right_top(), egui::Color32::TRANSPARENT);
                    mesh.colored_vertex(bot_rect.right_bottom(), edge_col);
                    mesh.colored_vertex(bot_rect.left_bottom(), edge_col);
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(0, 2, 3);
                    painter.add(egui::Shape::mesh(mesh));
                }
            }
        });

        // Right-hand Apple green A–Z scrubber rail with live scrub badge
        if show_scrubber {
            const INDEX_ITEMS: &[&str] = &[
                "A", "•", "C", "•", "E", "•", "G", "•", "I", "•", "K", "•", "M", "•", "P", "•",
                "R", "•", "T", "•", "V", "•", "Z",
            ];
            let (rail_rect, rail_resp) =
                ui.allocate_exact_size(vec2(16.0, room), Sense::click_and_drag());
            let step_h = rail_rect.height() / INDEX_ITEMS.len() as f32;
            let active_pos = rail_resp
                .interact_pointer_pos()
                .or_else(|| rail_resp.hover_pos());
            let scrubbing =
                rail_resp.clicked() || rail_resp.dragged() || rail_resp.is_pointer_button_down_on();
            let active_letter = active_pos.map(|pos| {
                let ratio = ((pos.y - rail_rect.top()) / rail_rect.height()).clamp(0.0, 0.999);
                (
                    (b'A' + (ratio * 26.0) as u8) as char,
                    pos.y
                        .clamp(rail_rect.top() + 14.0, rail_rect.bottom() - 14.0),
                )
            });

            if ui.is_rect_visible(rail_rect) {
                for (i, mark) in INDEX_ITEMS.iter().enumerate() {
                    let y = rail_rect.top() + (i as f32 + 0.5) * step_h;
                    let near = active_pos.is_some_and(|p| (p.y - y).abs() < step_h * 1.1);
                    let font = if near {
                        theme::bold(11.5)
                    } else {
                        theme::semibold(10.5)
                    };
                    let col = if near {
                        palette.accent_hover
                    } else {
                        palette.accent
                    };
                    ui.painter().text(
                        pos2(rail_rect.center().x, y),
                        egui::Align2::CENTER_CENTER,
                        *mark,
                        font,
                        col,
                    );
                }
                if scrubbing && let Some((ch, py)) = active_letter {
                    let pill = Rect::from_center_size(
                        pos2(rail_rect.left() - 22.0, py),
                        Vec2::splat(30.0),
                    );
                    ui.painter().add(super::glass::surface(
                        &palette,
                        pill,
                        15.0,
                        palette.glass_control_hover(),
                    ));
                    ui.painter().text(
                        pill.center(),
                        egui::Align2::CENTER_CENTER,
                        ch.to_string(),
                        theme::bold(14.0),
                        palette.accent,
                    );
                }
            }
            if (rail_resp.clicked() || rail_resp.dragged())
                && let Some((ch, _)) = active_letter
            {
                ui.ctx()
                    .data_mut(|data| data.insert_temp(jump_letter_id, ch));
                ui.ctx().request_repaint();
            }
            rail_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
    });
}

pub(super) fn apple_section_heading(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    text: &str,
    count: Option<usize>,
) {
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        theme::text(ui, text, theme::semibold(12.5), palette.secondary);
        if let Some(count) = count {
            theme::text(ui, format!("· {count}"), theme::regular(12.0), palette.dim);
        }
    });
    ui.add_space(2.0);
}

pub(super) fn apple_group_card(ui: &mut egui::Ui, palette: &theme::Palette, add: impl FnOnce(&mut egui::Ui)) {
    let fill = if palette.dark {
        palette.tint(0.06)
    } else {
        palette.tint(0.045)
    };
    Frame::new()
        .fill(fill)
        .stroke(palette.glass_border())
        .corner_radius(CornerRadius::same(13))
        .inner_margin(Margin::ZERO)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.set_width(ui.available_width());
            add(ui);
        });
}

pub(super) fn apple_action_row(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    icon: Icon,
    label: &str,
    divider: bool,
) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 42.0), Sense::click());
    theme::reveal_focus(&response);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    if ui.is_rect_visible(rect) {
        let hover_t = crate::motion::hover(
            ui.ctx(),
            response.id.with("hover"),
            response.hovered() || response.has_focus(),
        );
        if hover_t > 0.001 {
            ui.painter().rect_filled(
                rect.shrink2(vec2(3.0, 2.0)),
                CornerRadius::same(10),
                palette.tint(0.08 * hover_t),
            );
        }
        let icon_disc =
            Rect::from_center_size(pos2(rect.left() + 28.0, rect.center().y), Vec2::splat(30.0));
        ui.painter().circle_filled(
            icon_disc.center(),
            15.0,
            palette
                .accent
                .gamma_multiply(if palette.dark { 0.20 } else { 0.14 }),
        );
        theme::paint_icon(ui, icon, icon_disc, 17.0, palette.accent);
        let left = rect.left() + 54.0;
        let line = super::widgets::line(
            ui,
            label,
            theme::medium(14.0),
            palette.text,
            (rect.right() - 14.0 - left).max(0.0),
            1,
        );
        line.paint(
            ui,
            pos2(left, rect.center().y - line.size().y / 2.0),
            palette.text,
        );
        if divider {
            ui.painter().hline(
                left..=rect.right() - 12.0,
                rect.bottom() - 0.5,
                Stroke::new(1.0, palette.glass_border().color),
            );
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[expect(clippy::too_many_arguments)]
pub(super) fn apple_person_row(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    id: &str,
    name: &str,
    detail: Option<&str>,
    picture: Option<&std::path::Path>,
    selected: bool,
    divider: bool,
) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, CONTACT_ROW_HEIGHT), Sense::click());
    theme::reveal_focus(&response);
    if ui.is_rect_visible(rect) {
        let hover_t = crate::motion::hover(
            ui.ctx(),
            response.id.with("hover"),
            response.hovered() || response.has_focus(),
        );
        if selected {
            ui.painter().rect_filled(
                rect.shrink2(vec2(3.0, 2.0)),
                CornerRadius::same(10),
                palette
                    .accent
                    .gamma_multiply(if palette.dark { 0.20 } else { 0.14 }),
            );
        } else if hover_t > 0.001 {
            ui.painter().rect_filled(
                rect.shrink2(vec2(3.0, 2.0)),
                CornerRadius::same(10),
                palette.tint(0.08 * hover_t),
            );
        }
        let av_rect =
            Rect::from_center_size(pos2(rect.left() + 28.0, rect.center().y), Vec2::splat(36.0));
        super::widgets::paint_avatar(ui, palette, av_rect, name, id, picture);
        let left = rect.left() + 56.0;
        let max_w = (rect.right() - 14.0 - left).max(0.0);
        let name_line = super::widgets::line(ui, name, theme::medium(14.0), palette.text, max_w, 1);
        if let Some(sub) = detail {
            let sub_line =
                super::widgets::line(ui, sub, theme::regular(12.5), palette.secondary, max_w, 1);
            let total_h = name_line.size().y + 2.0 + sub_line.size().y;
            let top_y = rect.center().y - total_h / 2.0;
            name_line.paint(ui, pos2(left, top_y), palette.text);
            sub_line.paint(
                ui,
                pos2(left, top_y + name_line.size().y + 2.0),
                palette.secondary,
            );
        } else {
            name_line.paint(
                ui,
                pos2(left, rect.center().y - name_line.size().y / 2.0),
                palette.text,
            );
        }
        if divider {
            ui.painter().hline(
                left..=rect.right() - 12.0,
                rect.bottom() - 0.5,
                Stroke::new(1.0, palette.glass_border().color),
            );
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Precomputed contact entry so large contact directories (1,000+ entries)
/// never clone, format phone numbers, fold search keys, or re-sort per frame.
#[derive(Clone)]
pub(super) struct PreparedContact {
    pub contact: crate::model::Contact,
    pub name: String,
    pub sort_key: String,
    pub phone_raw: Option<String>,
    pub detail: Option<String>,
    pub initial: Option<char>,
}

#[derive(Clone, PartialEq, Eq)]
struct ContactCacheStamp {
    account: crate::model::AccountId,
    contacts_len: usize,
    chats_len: usize,
    me: Option<String>,
    locked_count: usize,
}

#[derive(Clone)]
struct ContactIndexCache {
    stamp: ContactCacheStamp,
    all: std::sync::Arc<[PreparedContact]>,
    filtered: Option<(String, std::sync::Arc<[PreparedContact]>)>,
}

pub(super) fn build_prepared_contacts(app: &App) -> std::sync::Arc<[PreparedContact]> {
    let mut merged = std::collections::HashMap::with_capacity(app.contacts.len() + 64);
    for (id, contact) in &app.contacts {
        if crate::model::phone_of(id).is_some()
            && app.me.as_deref() != Some(id.as_str())
            && !app.chat(id).is_some_and(|chat| chat.locked)
        {
            merged.insert(id.clone(), contact.clone());
        }
    }
    for chat in &app.chats {
        if chat.kind == crate::model::ChatKind::Direct
            && !chat.locked
            && crate::model::phone_of(&chat.id).is_some()
            && app.me.as_deref() != Some(chat.id.as_str())
            && !merged.contains_key(&chat.id)
        {
            merged.insert(
                chat.id.clone(),
                crate::model::Contact {
                    id: chat.id.clone(),
                    full_name: Some(app.chat_title(chat)),
                    ..Default::default()
                },
            );
        }
    }
    let mut prepared: Vec<PreparedContact> = merged
        .into_values()
        .map(|contact| {
            let name = app.display_name(&contact.id);
            let sort_key = crate::util::search_key(&name);
            let phone_raw = crate::model::phone_of(&contact.id).map(str::to_owned);
            let detail = phone_raw.as_deref().map(crate::util::phone);
            let initial = name
                .chars()
                .find(|c| c.is_ascii_alphabetic())
                .map(|c| c.to_ascii_uppercase())
                .or_else(|| {
                    name.chars()
                        .find(|c| c.is_alphabetic())
                        .and_then(|c| c.to_uppercase().next())
                });
            PreparedContact {
                contact,
                name,
                sort_key,
                phone_raw,
                detail,
                initial,
            }
        })
        .collect();
    prepared.sort_unstable_by(|a, b| a.sort_key.cmp(&b.sort_key));
    prepared.into()
}

pub(super) fn prepared_contacts(
    ctx: &egui::Context,
    app: &App,
    needle: &str,
) -> std::sync::Arc<[PreparedContact]> {
    let needle = crate::util::search_key(needle.trim());
    let stamp = ContactCacheStamp {
        account: app.account().id.clone(),
        contacts_len: app.contacts.len(),
        chats_len: app.chats.len(),
        me: app.me.clone(),
        locked_count: app.locked_count(),
    };
    let cache_id = egui::Id::new("prepared-contacts-cache");
    let existing = ctx.data(|data| data.get_temp::<ContactIndexCache>(cache_id));
    let mut cache = match existing {
        Some(cache) if cache.stamp == stamp => cache,
        _ => ContactIndexCache {
            stamp,
            all: build_prepared_contacts(app),
            filtered: None,
        },
    };
    let result = if needle.is_empty() {
        std::sync::Arc::clone(&cache.all)
    } else if let Some((cached_needle, list)) = &cache.filtered
        && *cached_needle == needle
    {
        std::sync::Arc::clone(list)
    } else {
        let matches: Vec<PreparedContact> = cache
            .all
            .iter()
            .filter(|entry| {
                crate::util::search_matches(&entry.sort_key, &needle)
                    || entry
                        .phone_raw
                        .as_deref()
                        .is_some_and(|phone| phone.contains(&needle))
            })
            .cloned()
            .collect();
        let arc: std::sync::Arc<[PreparedContact]> = matches.into();
        cache.filtered = Some((needle, std::sync::Arc::clone(&arc)));
        arc
    };
    ctx.data_mut(|data| data.insert_temp(cache_id, cache));
    result
}

pub(super) fn frequent_chats_cached(ctx: &egui::Context, app: &App) -> Vec<crate::model::Chat> {
    let top_ts = app.chats.first().map_or(0, |c| c.last_activity);
    let key = (
        app.account().id.clone(),
        app.chats.len(),
        top_ts,
        app.locked_count(),
    );
    let id = egui::Id::new("frequent-chats-cache");
    type Stamp = (crate::model::AccountId, usize, i64, usize);
    if let Some((saved_key, saved)) =
        ctx.data(|data| data.get_temp::<(Stamp, Vec<crate::model::Chat>)>(id))
        && saved_key == key
    {
        return saved;
    }
    let mut recent: Vec<_> = app
        .chats
        .iter()
        .filter(|chat| {
            !chat.locked && !chat.is_channel() && app.me.as_deref() != Some(chat.id.as_str())
        })
        .cloned()
        .collect();
    recent.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
    recent.truncate(5);
    ctx.data_mut(|data| data.insert_temp(id, (key, recent.clone())));
    recent
}

/// Cached contact choices for dialogs and drawers (`New group`, `New call`).
pub(super) fn contact_choices_cached(
    ctx: &egui::Context,
    app: &App,
    needle: &str,
) -> Vec<crate::model::Contact> {
    prepared_contacts(ctx, app, needle)
        .iter()
        .map(|entry| entry.contact.clone())
        .collect()
}

/// The people New chat and New call offer, by name: the contacts and the
/// one-to-one chats, without ourselves or a locked chat, matching `needle`
/// (a `search_key`) by name or number.
#[allow(dead_code)]
pub(super) fn contact_choices(app: &App, needle: &str) -> Vec<crate::model::Contact> {
    build_prepared_contacts(app)
        .iter()
        .filter(|entry| {
            needle.is_empty()
                || crate::util::search_matches(&entry.sort_key, needle)
                || entry
                    .phone_raw
                    .as_deref()
                    .is_some_and(|phone| phone.contains(needle))
        })
        .map(|entry| entry.contact.clone())
        .collect()
}

/// Draws recipient selection or, for two or more recipients, their
/// confirmation. A single recipient is forwarded to without one.
pub(super) fn forward(app: &mut App, ui: &mut egui::Ui, messages: &[String]) {
    let palette = app.palette;
    ui.spacing_mut().item_spacing.y = 4.0;
    let height = ui.ctx().content_rect().height();
    ui.set_height(
        (height * 0.8)
            .clamp(300.0, 800.0)
            .min((height - 48.0).max(1.0)),
    );
    let heading = if messages.len() == 1 {
        crate::i18n::gettext(app.locale, "Forward message").into_owned()
    } else {
        crate::i18n::ngettext(
            app.locale,
            "Forward {count} message",
            "Forward {count} messages",
            messages.len() as u32,
        )
        .replace("{count}", &messages.len().to_string())
    };
    title(ui, app, &heading);
    // Lay out the real footer first, upwards from the bottom. Wrapped notes
    // and translated buttons then leave exactly their measured room for the
    // list, rather than relying on a guessed header/footer height.
    let mut footer = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("forward-footer")
            .max_rect(ui.available_rect_before_wrap())
            .layout(Layout::bottom_up(Align::Min)),
    );
    forward_footer(app, &mut footer);
    let footer_rect = footer.min_rect();
    #[cfg(any(test, feature = "demo"))]
    ui.ctx().data_mut(|data| {
        data.insert_temp(egui::Id::new(("forward-layout", "footer")), footer_rect)
    });
    if app.forward_reviewing {
        theme::text(
            ui,
            crate::i18n::gettext(app.locale, "Forward to these chats?"),
            theme::medium(14.5),
            palette.text,
        );
        ui.add_space(8.0);
        let list = egui::ScrollArea::vertical()
            .id_salt("forward-review")
            .max_height((footer_rect.top() - ui.cursor().top() - 8.0).max(1.0))
            .min_scrolled_height(0.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for id in &app.forward_recipients {
                    if let Some(chat) = app.chat(id) {
                        theme::text(ui, app.chat_title(chat), theme::regular(14.0), palette.text);
                    }
                }
            });
        #[cfg(any(test, feature = "demo"))]
        ui.ctx().data_mut(|data| {
            data.insert_temp(egui::Id::new(("forward-layout", "list")), list.inner_rect)
        });
        #[cfg(not(any(test, feature = "demo")))]
        let _ = list;
        return;
    }
    let width = ui.available_width();
    let search = super::widgets::search_field(
        ui,
        &palette,
        egui::Id::new("forward-search"),
        &mut app.forward_search,
        "Search chats",
        width,
    );
    if ui.memory(|memory| memory.focused().is_none()) {
        search.request_focus();
    }
    ui.add_space(4.0);

    let needle = app.forward_search.trim().to_lowercase();
    let mut chats: Vec<_> = app
        .chats
        .iter()
        .filter(|chat| forwardable(chat) && !app.blocklist.contains(&chat.id))
        .filter(|chat| {
            needle.is_empty()
                || app.chat_title(chat).to_lowercase().contains(&needle)
                || chat.phone().is_some_and(|phone| phone.contains(&needle))
        })
        .cloned()
        .collect();
    chats.sort_by_key(|chat| std::cmp::Reverse(chat.last_activity));

    let row_height = 52.0;
    let max_height = (footer_rect.top() - ui.cursor().top() - 8.0).max(1.0);
    // With room for one recipient a click swaps it; otherwise a full list
    // takes no more.
    let full = app.forward_limit > 1 && app.forward_recipients.len() >= app.forward_limit;

    let list = egui::ScrollArea::vertical()
        .id_salt("forward-chats")
        .max_height(max_height)
        .min_scrolled_height(0.0)
        .auto_shrink([false, false])
        .show_rows(ui, row_height, chats.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for chat in &chats[range] {
                let title = app.chat_title(chat);
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
                theme::reveal_focus(&response);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        app.forward_recipients.contains(&chat.id),
                        &title,
                    )
                });
                #[cfg(any(test, feature = "demo"))]
                ui.ctx().data_mut(|data| {
                    data.insert_temp(egui::Id::new(("forward-recipient", &chat.id)), rect)
                });
                let selected = app.forward_recipients.contains(&chat.id);
                let blocked = full && !selected;
                if ui.is_rect_visible(rect) {
                    if (response.hovered() && !blocked) || selected {
                        super::widgets::dialog_row_highlight(ui, rect, palette.surface_hover);
                    }
                    let check = egui::Rect::from_center_size(
                        pos2(rect.right() - 18.0, rect.center().y),
                        egui::Vec2::splat(20.0),
                    );
                    if super::widgets::round_check(
                        ui, &palette, check, &chat.id, selected, !blocked, &title,
                    ) {
                        app.actions
                            .push(Action::ToggleForwardRecipient(chat.id.clone()));
                    }
                    let avatar = egui::Rect::from_center_size(
                        pos2(rect.left() + 23.0, rect.center().y),
                        egui::Vec2::splat(38.0),
                    );
                    let picture = app.avatar(&chat.id);
                    super::widgets::paint_avatar(
                        ui,
                        &palette,
                        avatar,
                        &title,
                        &chat.id,
                        picture.as_deref(),
                    );
                    let line = super::widgets::line(
                        ui,
                        &title,
                        theme::medium(14.5),
                        palette.text,
                        rect.width() - 90.0,
                        1,
                    );
                    let colour = if blocked {
                        palette.secondary
                    } else {
                        palette.text
                    };
                    line.paint(
                        ui,
                        pos2(rect.left() + 50.0, rect.center().y - line.size().y / 2.0),
                        colour,
                    );
                }
                let response = if blocked {
                    response
                } else {
                    response.on_hover_cursor(egui::CursorIcon::PointingHand)
                };
                if response.clicked() && !blocked {
                    app.actions
                        .push(Action::ToggleForwardRecipient(chat.id.clone()));
                }
            }
            if chats.is_empty() {
                theme::text(
                    ui,
                    "No writable chats found",
                    theme::regular(13.5),
                    palette.secondary,
                );
            }
        });
    #[cfg(any(test, feature = "demo"))]
    ui.ctx().data_mut(|data| {
        data.insert_temp(egui::Id::new(("forward-layout", "list")), list.inner_rect)
    });
    #[cfg(not(any(test, feature = "demo")))]
    let _ = list;
}

pub(super) fn forward_footer(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    if app.forward_reviewing {
        ui.horizontal(|ui| {
            if theme::pill_button(
                ui,
                &palette,
                &crate::i18n::gettext(app.locale, "Back"),
                false,
            )
            .clicked()
            {
                app.actions.push(Action::BackToForwardSelection);
            }
            if theme::pill_button(
                ui,
                &palette,
                &crate::i18n::gettext(app.locale, "Forward"),
                true,
            )
            .clicked()
            {
                app.actions.push(Action::ConfirmForward);
            }
        });
        return;
    }
    let count = app.forward_recipients.len();
    // Keep the action visible even when the translated count needs truncation.
    let (label, action) = if count > 1 {
        (
            crate::i18n::gettext(app.locale, "Review recipients"),
            Action::ReviewForward,
        )
    } else {
        (
            crate::i18n::gettext(app.locale, "Forward"),
            Action::ConfirmForward,
        )
    };
    ui.horizontal(|ui| {
        let button_width = ui
            .painter()
            .layout_no_wrap(label.to_string(), theme::semibold(13.0), palette.on_accent)
            .size()
            .x
            + 36.0;
        let count_width =
            (ui.available_width() - button_width - ui.spacing().item_spacing.x).max(1.0);
        ui.allocate_ui(vec2(count_width, 20.0), |ui| {
            theme::text(
                ui,
                crate::i18n::ngettext(
                    app.locale,
                    "{count} recipient selected",
                    "{count} recipients selected",
                    count as u32,
                )
                .replace("{count}", &count.to_string()),
                theme::regular(13.5),
                palette.secondary,
            );
        });
        let button = ui
            .add_enabled_ui(count > 0, |ui| {
                theme::pill_button(ui, &palette, &label, true)
            })
            .inner;
        if button.clicked() {
            app.actions.push(action);
        }
    });
    // This UI lays out bottom-up: the note sits above the action row.
    let full = app.forward_limit > 1 && app.forward_recipients.len() >= app.forward_limit;
    let limit = if app.forward_limit == 1 {
        Some(
            crate::i18n::gettext(
                app.locale,
                "Messages forwarded many times can be sent to one chat at a time",
            )
            .into_owned(),
        )
    } else if full {
        Some(
            crate::i18n::ngettext(
                app.locale,
                "You can forward to up to {count} chat",
                "You can forward to up to {count} chats",
                app.forward_limit as u32,
            )
            .replace("{count}", &app.forward_limit.to_string()),
        )
    } else {
        None
    };
    if let Some(limit) = limit {
        ui.add(
            egui::Label::new(
                egui::RichText::new(limit)
                    .font(theme::regular(13.0))
                    .color(palette.secondary),
            )
            .wrap(),
        );
    }
}

/// Uses the model's send permissions to reject unavailable forwarding
/// destinations. Locked chats stay out of the picker, which would otherwise
/// list them outside the locked folder.
pub(crate) fn forwardable(chat: &crate::model::Chat) -> bool {
    chat.can_send() && !chat.locked
}

pub(super) fn title(ui: &mut egui::Ui, app: &mut App, label: &str) {
    let palette = app.palette;
    let row = ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 32.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            let row_rect = ui.max_rect();
            let galley =
                ui.painter()
                    .layout_no_wrap(label.to_owned(), theme::semibold(16.5), palette.text);
            let max_centered = row_rect.width() - 80.0;
            if galley.size().x <= max_centered {
                let rect = Rect::from_center_size(row_rect.center(), galley.size());
                ui.put(
                    rect,
                    egui::Label::new(
                        egui::RichText::new(label)
                            .font(theme::semibold(16.5))
                            .color(palette.text),
                    )
                    .selectable(false),
                );
            } else {
                theme::text(ui, label, theme::semibold(16.5), palette.text);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let close = theme::circle_button(
                    ui,
                    Icon::X,
                    30.0,
                    palette.surface,
                    palette.surface_hover,
                    palette.text,
                    &crate::i18n::gettext(app.locale, "Close"),
                );
                #[cfg(any(test, feature = "demo"))]
                if matches!(app.dialog, Some(Dialog::Forward { .. })) {
                    ui.ctx().data_mut(|data| {
                        data.insert_temp(egui::Id::new(("forward-layout", "close")), close.rect)
                    });
                }
                if close.clicked() {
                    app.actions.push(Action::CloseDialog);
                }
            });
        },
    );
    let _ = row;
    ui.add_space(4.0);
}

/// The shortcuts dialog's width with its two columns, and with one.
pub(super) const SHORTCUTS_WIDE: f32 = 920.0;
pub(super) const SHORTCUTS_NARROW: f32 = 540.0;
/// The space between the two columns.
pub(super) const SHORTCUTS_GUTTER: f32 = 32.0;

/// How wide the shortcuts dialog is in a window `window` wide: two columns
/// where they fit, one otherwise, and never wider than the window.
pub(super) fn shortcuts_width(window: f32) -> f32 {
    let room = window - 64.0;
    if room >= SHORTCUTS_WIDE {
        SHORTCUTS_WIDE
    } else {
        SHORTCUTS_NARROW.min(room).max(180.0)
    }
}

/// One shortcut: its keys in a column `keys_width` wide, then what it does,
/// wrapped in the room that is left.
pub(super) fn shortcut_row(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    keys_width: f32,
    keys: &str,
    what: &str,
) {
    ui.horizontal_top(|ui| {
        let rest = (ui.available_width() - keys_width - ui.spacing().item_spacing.x).max(60.0);
        ui.allocate_ui_with_layout(vec2(keys_width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(keys_width);
            theme::text(
                ui,
                super::keys::label(keys),
                theme::semibold(13.0),
                palette.text,
            );
        });
        ui.allocate_ui_with_layout(vec2(rest, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(rest);
            theme::paragraph(ui, what, theme::regular(13.0), palette.secondary);
        });
    });
}

pub(super) fn shortcuts(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    title(
        ui,
        app,
        &crate::i18n::gettext(app.locale, "Keyboard shortcuts"),
    );
    // Reserve enough width for the longest shortcut before laying out the rows.
    let keys_width = super::keys::SHORTCUTS
        .iter()
        .map(|(keys, _)| {
            ui.painter()
                .layout_no_wrap(
                    super::keys::label(keys),
                    theme::semibold(13.0),
                    egui::Color32::WHITE,
                )
                .size()
                .x
        })
        .fold(0.0, f32::max)
        .ceil();
    // Two columns in a window wide enough for them; whatever the window
    // still cannot show scrolls, so the title and the close button stay.
    let width = ui.available_width();
    let columns = if width >= SHORTCUTS_WIDE { 2 } else { 1 };
    let column = (width - SHORTCUTS_GUTTER * (columns - 1) as f32) / columns as f32;
    let per_column = super::keys::SHORTCUTS.len().div_ceil(columns);
    let height = (ui.ctx().content_rect().height() - 190.0).max(120.0);
    egui::ScrollArea::vertical()
        .id_salt("shortcuts")
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = SHORTCUTS_GUTTER;
                for rows in super::keys::SHORTCUTS.chunks(per_column) {
                    ui.allocate_ui_with_layout(
                        vec2(column, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(column);
                            ui.spacing_mut().item_spacing = vec2(18.0, 8.0);
                            for (keys, what) in rows {
                                shortcut_row(ui, &palette, keys_width, keys, what);
                            }
                        },
                    );
                }
            });
        });
}

pub(super) fn about(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    title(ui, app, &crate::i18n::gettext(app.locale, "About"));
    ui.horizontal(|ui| {
        let (logo, _) = ui.allocate_exact_size(egui::Vec2::splat(44.0), egui::Sense::hover());
        theme::mark(ui, logo.center(), 44.0);
        ui.vertical(|ui| {
            theme::text(ui, "WhatsappBro", theme::bold(17.0), palette.text);
            let version_label = crate::i18n::gettext(app.locale, "Version {version}")
                .replace("{version}", env!("CARGO_PKG_VERSION"));
            theme::text(ui, version_label, theme::regular(13.0), palette.secondary);
        });
    });
    ui.add_space(6.0);
    theme::paragraph(
        ui,
        crate::i18n::gettext(
            app.locale,
            "A native WhatsApp client written in Rust with egui. It connects through whatsapp-rust. Messages are end-to-end encrypted on this device.",
        ),
        theme::regular(13.0),
        palette.text,
    );
    theme::paragraph(
        ui,
        crate::i18n::gettext(
            app.locale,
            "This is an unofficial client. Using it may be against WhatsApp's terms of service and could get an account suspended.",
        ),
        theme::regular(12.5),
        palette.secondary,
    );
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if theme::link(
            ui,
            crate::i18n::gettext(app.locale, "Source code"),
            theme::medium(13.0),
            palette.link,
        )
        .clicked()
        {
            app.actions
                .push(Action::OpenUrl(env!("CARGO_PKG_REPOSITORY").to_owned()));
        }
        theme::text(ui, "·", theme::regular(13.0), palette.dim);
        if theme::link(ui, "whatsapp-rust", theme::medium(13.0), palette.link).clicked() {
            app.actions.push(Action::OpenUrl(
                "https://github.com/oxidezap/whatsapp-rust".to_owned(),
            ));
        }
    });
    ui.add_space(4.0);
    if super::widgets::credit(ui, &palette, app.locale) {
        app.actions
            .push(Action::OpenUrl(super::widgets::AUTHOR_URL.to_owned()));
    }
}

/// Formats the localized singular or plural selected-message count.
mod confirm;
use confirm::*;
pub(super) use confirm::{confirm_destructive, danger_button, disappearing_timer_row};
pub use confirm::{TimerRow, disappearing_timer_id};

#[cfg(test)]
mod tests;
