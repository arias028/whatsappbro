use super::*;

pub(super) fn selected_message_count(locale: crate::i18n::Locale, count: usize) -> String {
    crate::i18n::ngettext(
        locale,
        "{count} selected message",
        "{count} selected messages",
        count as u32,
    )
    .replace("{count}", &count.to_string())
}

pub(super) fn confirm_delete_chat(app: &mut App, ui: &mut egui::Ui, id: &str) {
    let locale = app.locale;
    let name = app.chat(id).map_or_else(
        || crate::i18n::gettext(locale, "this chat").into_owned(),
        |chat| chat.name.clone(),
    );
    let body = crate::i18n::gettext(
        locale,
        "This deletes your chat with {name}, including all messages, on this computer and on your phone. It cannot be undone.",
    )
    .replace("{name}", &name);
    confirm_destructive(
        app,
        ui,
        &crate::i18n::gettext(locale, "Delete chat?"),
        &[&body],
        &crate::i18n::gettext(locale, "Delete"),
        [Action::DeleteChat(id.to_owned())],
    );
}

pub(super) fn confirm_clear_chat(app: &mut App, ui: &mut egui::Ui, id: &str) {
    let locale = app.locale;
    let name = app.chat(id).map_or_else(
        || crate::i18n::gettext(locale, "this chat").into_owned(),
        |chat| chat.name.clone(),
    );
    let body = crate::i18n::gettext(
        locale,
        "This clears every message in your chat with {name}, including downloaded media, on this computer and on your phone. The chat itself stays. It cannot be undone.",
    )
    .replace("{name}", &name);
    confirm_destructive(
        app,
        ui,
        &crate::i18n::gettext(locale, "Clear chat?"),
        &[&body],
        &crate::i18n::gettext(locale, "Clear chat"),
        [Action::ClearChat(id.to_owned())],
    );
}

pub(super) fn join_group(app: &mut App, ui: &mut egui::Ui) {
    use crate::model::InviteState;
    let palette = app.palette;
    let Some(invite) = app.invite.clone() else {
        app.actions.push(Action::CloseDialog);
        return;
    };
    let (info, joining) = match &invite.state {
        InviteState::Loading => {
            title(ui, app, &crate::i18n::gettext(app.locale, "Group invite"));
            ui.horizontal(|ui| {
                crate::motion::egui_spinner(ui);
                ui.label(
                    egui::RichText::new(crate::i18n::gettext(app.locale, "Looking up the group…"))
                        .color(palette.secondary),
                );
            });
            cancel_row(app, ui);
            return;
        }
        InviteState::Failed(error) => {
            title(ui, app, &crate::i18n::gettext(app.locale, "Group invite"));
            theme::paragraph(ui, error, theme::regular(13.5), palette.text);
            cancel_row(app, ui);
            return;
        }
        InviteState::Ready(info) => (info, false),
        InviteState::Joining(info) => (info, true),
    };
    crate::ui::widgets::rich_text(ui, &info.subject, theme::semibold(17.0), palette.text);
    let members = crate::i18n::ngettext(app.locale, "{} member", "{} members", info.members as u32)
        .replace("{}", &info.members.to_string());
    ui.label(egui::RichText::new(members).color(palette.secondary));
    if let Some(description) = &info.description {
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .max_height(140.0)
            .show(ui, |ui| {
                crate::ui::widgets::rich_text(ui, description, theme::regular(13.5), palette.text);
            });
    }
    let member = app.chats.iter().any(|chat| chat.id == info.id);
    if info.approval && !member {
        ui.add_space(4.0);
        theme::paragraph(
            ui,
            crate::i18n::gettext(
                app.locale,
                "An admin must approve your request before you join.",
            ),
            theme::regular(13.0),
            palette.secondary,
        );
    }
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = match (member, info.approval) {
                (true, _) => crate::i18n::gettext(app.locale, "Open chat"),
                (false, true) => crate::i18n::gettext(app.locale, "Request to join"),
                (false, false) => crate::i18n::gettext(app.locale, "Join group"),
            };
            let button_text = if joining {
                crate::i18n::gettext(app.locale, "Joining…")
            } else {
                label
            };
            let join = ui.add_enabled_ui(!joining, |ui| {
                theme::pill_button(ui, &palette, &button_text, true)
            });
            if join.inner.clicked() {
                app.actions.push(Action::JoinGroup);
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
    });
}

pub(super) fn cancel_row(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::pill_button(
                ui,
                &palette,
                &crate::i18n::gettext(app.locale, "Close"),
                false,
            )
            .clicked()
            {
                app.actions.push(Action::CloseDialog);
            }
        });
    });
}

/// A sticker pack shared in a chat: its stickers, and a button to add it.
pub(super) fn sticker_pack(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let Some((pack, publisher)) = app.sticker_preview.clone() else {
        title(ui, app, &crate::i18n::gettext(locale, "Sticker pack"));
        ui.horizontal(|ui| {
            theme::spinner(ui, 16.0, palette.accent);
            theme::text(
                ui,
                crate::i18n::gettext(locale, "Downloading the pack…"),
                theme::regular(13.0),
                palette.secondary,
            );
        });
        cancel_row(app, ui);
        return;
    };
    title(ui, app, &pack.name);
    if !publisher.trim().is_empty() {
        theme::text(ui, &publisher, theme::regular(13.0), palette.secondary);
    }
    egui::ScrollArea::vertical()
        .max_height(320.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            crate::ui::picker::sticker_preview_grid(ui, &palette, &pack.stickers, app.window_focused);
        });
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::pill_button(
                ui,
                &palette,
                &crate::i18n::gettext(locale, "Add to my stickers"),
                true,
            )
            .clicked()
            {
                app.actions.push(Action::AddStickerPack);
            }
            if theme::pill_button(ui, &palette, &crate::i18n::gettext(locale, "Close"), false)
                .clicked()
            {
                app.actions.push(Action::CloseDialog);
            }
        });
    });
}

/// Height of the sticker maker's picture area.
const MAKER_VIEW: f32 = 300.0;

/// Crops a chosen picture into a sticker: drag the square to move it, use the
/// slider to size it, and tag it with emojis before adding or sending it.
pub(super) fn sticker_maker(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    title(ui, app, &crate::i18n::gettext(locale, "Make a sticker"));
    let Some(mut draft) = app.sticker_draft.clone() else {
        cancel_row(app, ui);
        return;
    };
    let (area, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), MAKER_VIEW), Sense::drag());
    let scale = (area.width() / draft.width as f32).min(area.height() / draft.height as f32);
    let picture = egui::Rect::from_center_size(
        area.center(),
        vec2(draft.width as f32 * scale, draft.height as f32 * scale),
    );
    if response.dragged() && scale > 0.0 {
        let delta = response.drag_delta() / scale;
        draft.crop = draft.crop.moved(
            delta.x.round() as i64,
            delta.y.round() as i64,
            draft.width,
            draft.height,
        );
    }
    if ui.is_rect_visible(area) {
        ui.painter()
            .rect_filled(area, CornerRadius::same(theme::RADIUS), palette.surface);
        crate::ui::widgets::file_image(ui, &draft.source)
            .fit_to_exact_size(picture.size())
            .paint_at(ui, picture);
        let crop = egui::Rect::from_min_size(
            picture.min + vec2(draft.crop.x as f32, draft.crop.y as f32) * scale,
            egui::Vec2::splat(draft.crop.side as f32 * scale),
        );
        // Dim what the sticker leaves out.
        let shade = palette.shadow.gamma_multiply(1.6);
        for outside in [
            egui::Rect::from_min_max(picture.min, pos2(picture.max.x, crop.min.y)),
            egui::Rect::from_min_max(pos2(picture.min.x, crop.max.y), picture.max),
            egui::Rect::from_min_max(
                pos2(picture.min.x, crop.min.y),
                pos2(crop.min.x, crop.max.y),
            ),
            egui::Rect::from_min_max(
                pos2(crop.max.x, crop.min.y),
                pos2(picture.max.x, crop.max.y),
            ),
        ] {
            if outside.is_positive() {
                ui.painter().rect_filled(outside, 0.0, shade);
            }
        }
        ui.painter().rect_stroke(
            crop,
            0.0,
            Stroke::new(2.0, egui::Color32::WHITE),
            egui::StrokeKind::Inside,
        );
    }
    let response = response.on_hover_cursor(egui::CursorIcon::Grab);
    let _ = response;
    let largest = draft.width.min(draft.height).max(1);
    let smallest = (largest / 8).max(1);
    let mut side = draft.crop.side;
    ui.horizontal(|ui| {
        theme::text(
            ui,
            crate::i18n::gettext(locale, "Size"),
            theme::regular(13.0),
            palette.secondary,
        );
        ui.spacing_mut().slider_width = ui.available_width() - 8.0;
        ui.add(egui::Slider::new(&mut side, smallest..=largest).show_value(false));
    });
    if side != draft.crop.side {
        draft.crop = draft.crop.resized(side, draft.width, draft.height);
    }
    if draft.transparent {
        ui.horizontal(|ui| {
            crate::ui::widgets::switch(ui, &palette, &mut draft.keep_transparent);
            theme::text(
                ui,
                crate::i18n::gettext(locale, "Keep the transparent background"),
                theme::regular(13.0),
                palette.text,
            );
        });
    }
    Frame::new()
        .fill(palette.surface)
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut draft.emojis)
                    .id(egui::Id::new("sticker-maker-emojis"))
                    .hint_text(
                        egui::RichText::new(crate::i18n::gettext(
                            locale,
                            "Emojis that describe it, like 😂 or ❤️",
                        ))
                        .color(palette.dim)
                        .font(theme::regular(13.0)),
                    )
                    .font(theme::regular(13.0))
                    .text_color(palette.text)
                    .frame(Frame::NONE)
                    .desired_width(f32::INFINITY),
            );
        });
    app.sticker_draft = Some(draft);
    ui.add_space(10.0);
    let can_send = app.open_chat.is_some();
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if can_send
                && theme::pill_button(ui, &palette, &crate::i18n::gettext(locale, "Send"), true)
                    .clicked()
            {
                app.actions.push(Action::MakeSticker { send: true });
            }
            if theme::pill_button(
                ui,
                &palette,
                &crate::i18n::gettext(locale, "Add to favorites"),
                !can_send,
            )
            .clicked()
            {
                app.actions.push(Action::MakeSticker { send: false });
            }
            if theme::pill_button(ui, &palette, &crate::i18n::gettext(locale, "Cancel"), false)
                .clicked()
            {
                app.actions.push(Action::CloseDialog);
            }
        });
    });
}

pub(super) fn confirm_start_over(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    confirm_destructive(
        app,
        ui,
        &crate::i18n::gettext(locale, "Start over?"),
        &[
            &crate::i18n::gettext(
                locale,
                "WhatsappBro keeps your unreadable archive as a separate file, creates a new one, and asks you to link again. Linking again brings back recent history from your phone. Afterwards, remove the old WhatsappBro entry under Linked devices on your phone.",
            ),
            &crate::i18n::gettext(
                locale,
                "If you can restore the original keyring instead, choose Cancel and Try again: nothing is lost that way.",
            ),
        ],
        &crate::i18n::gettext(locale, "Start over"),
        [Action::StartOverArchive],
    );
}

/// Formats localized deletion guidance for direct or selected messages and the chosen scope.
pub(super) fn deletion_body(locale: crate::i18n::Locale, for_everyone: bool, count: Option<usize>) -> String {
    match (for_everyone, count) {
        (false, None) => crate::i18n::gettext(locale, "This removes the message from your phone and linked devices. Other people keep their copy. Connect to WhatsApp to delete it. This cannot be undone.").into_owned(),
        (true, None) => crate::i18n::gettext(locale, "Everyone in this chat will see \"This message was deleted\" instead. It cannot be undone.").into_owned(),
        (false, Some(_)) => crate::i18n::gettext(locale, "This removes these messages from your phone and linked devices. Other people keep their copy. Connect to WhatsApp to delete them. This cannot be undone.").into_owned(),
        (true, Some(count)) => crate::i18n::ngettext(locale, "Everyone in this chat will see \"This message was deleted\" in place of the selected message. This cannot be undone.", "Everyone in this chat will see \"This message was deleted\" in place of the selected messages. This cannot be undone.", count as u32).into_owned(),
    }
}

/// Confirms deleting one message. Enter is deliberately not bound here: a
/// stray keypress must not destroy a message.
pub(super) fn confirm_delete_message(
    app: &mut App,
    ui: &mut egui::Ui,
    chat: &str,
    id: &str,
    for_everyone: bool,
) {
    confirm_delete_messages(app, ui, chat, &[id.to_owned()], for_everyone, false);
}

/// Confirms deleting messages, one or the whole selection, and queues one
/// deletion per message in the chosen scope. A confirmed selection ends.
pub(super) fn confirm_delete_messages(
    app: &mut App,
    ui: &mut egui::Ui,
    chat: &str,
    ids: &[String],
    for_everyone: bool,
    selection: bool,
) {
    let locale = app.locale;
    let heading = if for_everyone {
        crate::i18n::gettext(locale, "Delete for everyone?")
    } else {
        crate::i18n::gettext(locale, "Delete for me?")
    };
    let body = deletion_body(locale, for_everyone, selection.then_some(ids.len()));
    let count = selected_message_count(locale, ids.len());
    let paragraphs: Vec<&str> = if selection && !ids.is_empty() {
        vec![&count, &body]
    } else {
        vec![&body]
    };
    let mut actions: Vec<Action> = ids
        .iter()
        .map(|id| {
            let (chat, id) = (chat.to_owned(), id.clone());
            if for_everyone {
                Action::DeleteForEveryone { chat, id }
            } else {
                Action::DeleteForMe { chat, id }
            }
        })
        .collect();
    if selection {
        actions.push(Action::CancelSelection);
    }
    confirm_destructive(
        app,
        ui,
        &heading,
        &paragraphs,
        &crate::i18n::gettext(locale, "Delete"),
        actions,
    );
}

pub(super) fn confirm_remove_sticker_pack(
    app: &mut App,
    ui: &mut egui::Ui,
    name: &str,
    dir: std::path::PathBuf,
) {
    let locale = app.locale;
    let body = crate::i18n::gettext(
        locale,
        "This deletes \"{name}\" and its stickers from this computer. To use it again, import it again.",
    )
    .replace("{name}", name);
    confirm_destructive(
        app,
        ui,
        &crate::i18n::gettext(locale, "Remove sticker pack?"),
        &[&body],
        &crate::i18n::gettext(locale, "Remove"),
        [Action::DeleteStickerPack(dir)],
    );
}

pub(super) fn confirm_unlink(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    confirm_destructive(
        app,
        ui,
        &crate::i18n::gettext(locale, "Unlink this computer?"),
        &[&crate::i18n::gettext(
            locale,
            "This removes the device from WhatsApp and deletes the chats stored here. You can link again with a new code.",
        )],
        &crate::i18n::gettext(locale, "Unlink"),
        [Action::Unlink],
    );
}

pub(super) fn confirm_clear_media(app: &mut App, ui: &mut egui::Ui, id: crate::model::AccountId) {
    let locale = app.locale;
    let account = app
        .accounts
        .iter()
        .find(|account| account.id == id)
        .map(|account| account.display_label(locale))
        .unwrap_or_default();
    confirm_destructive(
        app,
        ui,
        &crate::i18n::gettext(locale, "Clear the media cache?"),
        &[
            &crate::i18n::gettext(
                locale,
                "This deletes the photos, videos, stickers and files {account} downloaded to this computer. Messages stay, and attachments download again when you open them, while WhatsApp still has them.",
            )
            .replace("{account}", &account),
            &crate::i18n::gettext(
                locale,
                "Files in a download folder you chose are kept.",
            ),
        ],
        &crate::i18n::gettext(locale, "Clear"),
        [Action::ClearMediaCache(id)],
    );
}

pub(super) fn confirm_remove(app: &mut App, ui: &mut egui::Ui, id: crate::model::AccountId) {
    let locale = app.locale;
    confirm_destructive(
        app,
        ui,
        &crate::i18n::gettext(locale, "Remove this account?"),
        &[&crate::i18n::gettext(
            locale,
            "This unlinks the number on this computer and deletes its local chats. Other accounts stay.",
        )],
        &crate::i18n::gettext(locale, "Remove"),
        [Action::RemoveAccount(id)],
    );
}

/// A confirmation for a destructive or sensitive action: the question, its
/// consequences (the first paragraph in the text colour, any after it as a smaller
/// note), then Cancel and a red button that queues `action` and closes the
/// dialog. Callers pass translated text. Enter is deliberately not bound: a
/// stray keypress must not destroy anything.
pub(in crate::ui) fn confirm_destructive(
    app: &mut App,
    ui: &mut egui::Ui,
    heading: &str,
    body: &[&str],
    button: &str,
    actions: impl IntoIterator<Item = Action>,
) {
    let palette = app.palette;
    title(ui, app, heading);
    for (index, paragraph) in body.iter().enumerate() {
        let (font, colour) = if index == 0 {
            (theme::regular(13.5), palette.text)
        } else {
            (theme::regular(13.0), palette.secondary)
        };
        theme::paragraph(ui, *paragraph, font, colour);
    }
    ui.add_space(10.0);
    let cancel = crate::i18n::gettext(app.locale, "Cancel");
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let enabled = !matches!(app.dialog, Some(Dialog::ConfirmBlock { .. }))
                || (app.is_connected() && app.blocklist.editable());
            if ui
                .add_enabled_ui(enabled, |ui| danger_button(ui, app, button))
                .inner
                .clicked()
            {
                app.actions.extend(actions);
                app.actions.push(Action::CloseDialog);
            }
            if theme::pill_button(ui, &palette, &cancel, false).clicked() {
                app.actions.push(Action::CloseDialog);
            }
        });
    });
}

/// Asks before revoking a group's invite link: everyone holding the old
/// one loses the way in.
pub(super) fn confirm_reset_invite_link(app: &mut App, ui: &mut egui::Ui, chat: &str) {
    let palette = app.palette;
    let locale = app.locale;
    title(
        ui,
        app,
        crate::i18n::gettext(locale, "Reset the invite link?").as_ref(),
    );
    theme::paragraph(
        ui,
        crate::i18n::gettext(
            locale,
            "The current link will stop working, and nobody can join with it any more. A new link replaces it.",
        ),
        theme::regular(13.5),
        palette.text,
    );
    ui.add_space(10.0);
    confirm_buttons(
        app,
        ui,
        crate::i18n::gettext(locale, "Reset link").as_ref(),
        Action::ResetInviteLink(chat.to_owned()),
    );
}

/// Asks before removing someone from a group.
pub(super) fn confirm_remove_member(app: &mut App, ui: &mut egui::Ui, chat: &str, member: &str) {
    let palette = app.palette;
    let locale = app.locale;
    let name = app.display_name(member);
    let group = app
        .chat(chat)
        .map(|chat| app.chat_title(chat))
        .unwrap_or_default();
    title(
        ui,
        app,
        crate::i18n::gettext(locale, "Remove from the group?").as_ref(),
    );
    theme::paragraph(
        ui,
        crate::i18n::gettext(
            locale,
            "{name} will no longer receive messages from {group}. You can add them again later.",
        )
        .replace("{name}", &name)
        .replace("{group}", &group),
        theme::regular(13.5),
        palette.text,
    );
    ui.add_space(10.0);
    confirm_buttons(
        app,
        ui,
        crate::i18n::gettext(locale, "Remove").as_ref(),
        Action::ChangeGroupMember {
            chat: chat.to_owned(),
            member: member.to_owned(),
            change: crate::group_admin::MemberChange::Remove,
        },
    );
}

/// A destructive button and Cancel, at the right.
pub(super) fn confirm_buttons(app: &mut App, ui: &mut egui::Ui, label: &str, action: Action) {
    let palette = app.palette;
    let cancel = crate::i18n::gettext(app.locale, "Cancel");
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if danger_button(ui, app, label).clicked() {
                app.actions.push(action);
            }
            if theme::pill_button(ui, &palette, cancel.as_ref(), false).clicked() {
                app.actions.push(Action::CloseDialog);
            }
        });
    });
}

pub(super) fn confirm_leave_group(app: &mut App, ui: &mut egui::Ui, id: &str) {
    let palette = app.palette;
    let chat = app.chat(id);
    let archived = chat.is_some_and(|chat| chat.archived);
    let channel = chat.is_some_and(crate::model::Chat::is_channel);
    let locale = app.locale;
    let question = if channel {
        crate::i18n::gettext(locale, "Leave this channel?")
    } else {
        crate::i18n::gettext(locale, "Leave this group?")
    };
    title(ui, app, question.as_ref());
    theme::paragraph(
        ui,
        crate::i18n::gettext(
            locale,
            "You will not receive new messages. The local history stays on this computer.",
        ),
        theme::regular(13.5),
        palette.text,
    );
    ui.add_space(10.0);
    let leave_label = if channel {
        crate::i18n::gettext(locale, "Leave channel")
    } else {
        crate::i18n::gettext(locale, "Leave group")
    };
    if danger_button(ui, app, leave_label.as_ref()).clicked() {
        app.actions.push(Action::LeaveGroup {
            chat: id.to_owned(),
            archive: false,
        });
    }
    if !archived {
        ui.add_space(4.0);
        let archive_label = if channel {
            crate::i18n::gettext(locale, "Leave channel and archive")
        } else {
            crate::i18n::gettext(locale, "Leave group and archive")
        };
        if theme::pill_button(ui, &palette, archive_label.as_ref(), false).clicked() {
            app.actions.push(Action::LeaveGroup {
                chat: id.to_owned(),
                archive: true,
            });
        }
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::pill_button(
                ui,
                &palette,
                crate::i18n::gettext(locale, "Cancel").as_ref(),
                false,
            )
            .clicked()
            {
                app.actions.push(Action::CloseDialog);
            }
        });
    });
}

pub(super) fn pair_with_phone(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    title(
        ui,
        app,
        &crate::i18n::gettext(app.locale, "Link with a phone number"),
    );
    theme::paragraph(
        ui,
        crate::i18n::gettext(
            app.locale,
            "Enter the WhatsApp phone number with its country code. Do not include a plus sign or leading zero. You will get a code to enter on the phone.",
        ),
        theme::regular(13.0),
        palette.secondary,
    );
    ui.add_space(4.0);
    let id = egui::Id::new("pair-phone");
    let submit = ui.memory(|memory| memory.has_focus(id))
        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    let field = Frame::new()
        .fill(palette.surface)
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                // Set the row height from the field instead of the shorter label.
                ui.set_min_height(
                    ui.ctx()
                        .fonts_mut(|fonts| fonts.row_height(&theme::regular(16.0)))
                        + 4.0,
                );
                theme::text(ui, "+", theme::semibold(16.0), palette.secondary);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut app.pair_phone)
                        .id(id)
                        .hint_text(
                            egui::RichText::new("15551234567")
                                .color(palette.dim)
                                .font(theme::regular(16.0)),
                        )
                        .font(theme::regular(16.0))
                        .text_color(palette.text)
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY),
                );
                if !response.has_focus() && app.pair_phone.is_empty() {
                    response.request_focus();
                }
            });
        });
    theme::focus_outline(ui, id, field.response.rect, f32::from(theme::RADIUS));
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let ready = app.pair_phone.chars().filter(char::is_ascii_digit).count() >= 7;
            // Stay the main action, but look and read as unavailable until
            // the number is long enough.
            let hint = crate::i18n::gettext(
                app.locale,
                "Enter the whole number, starting with the country code",
            );
            let get_code = ui
                .add_enabled_ui(ready, |ui| {
                    theme::pill_button(
                        ui,
                        &palette,
                        &crate::i18n::gettext(app.locale, "Get a code"),
                        true,
                    )
                    .on_disabled_hover_text(hint)
                })
                .inner;
            if (get_code.clicked() || submit) && ready {
                app.actions
                    .push(Action::PairWithPhone(app.pair_phone.clone()));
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
    });
}

pub(super) fn new_contact(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    title(ui, app, &crate::i18n::gettext(app.locale, "New contact"));
    theme::paragraph(
        ui,
        crate::i18n::gettext(
            app.locale,
            "Enter a phone number with its country code. Add a name to save the contact, or leave it blank to message the number without saving it. WhatsApp uses the first name as the display name.",
        ),
        theme::regular(13.0),
        palette.secondary,
    );
    ui.add_space(4.0);
    let boxed = |ui: &mut egui::Ui, inner: &mut dyn FnMut(&mut egui::Ui) -> egui::Response| {
        let field = Frame::new()
            .fill(palette.surface)
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(
                        ui.ctx()
                            .fonts_mut(|fonts| fonts.row_height(&theme::regular(16.0)))
                            + 4.0,
                    );
                    inner(ui)
                })
                .inner
            });
        theme::focus_outline(
            ui,
            field.inner.id,
            field.response.rect,
            f32::from(theme::RADIUS),
        );
        field.inner
    };
    macro_rules! edit {
        ($buffer:expr, $salt:literal, $hint:expr, $width:expr) => {
            egui::TextEdit::singleline($buffer)
                .id(egui::Id::new($salt))
                .hint_text(
                    egui::RichText::new($hint)
                        .color(palette.dim)
                        .font(theme::regular(16.0)),
                )
                .font(theme::regular(16.0))
                .text_color(palette.text)
                .frame(egui::Frame::NONE)
                .desired_width($width)
        };
    }
    let phone_empty = app.new_contact_phone.is_empty();
    let phone_field = boxed(ui, &mut |ui| {
        let response = ui.add(edit!(
            &mut app.new_contact_phone,
            "new-contact-phone",
            "+1 555 123 4567",
            f32::INFINITY
        ));
        if !response.has_focus() && phone_empty {
            response.request_focus();
        }
        response
    });
    ui.add_space(4.0);
    let first_name_hint = crate::i18n::gettext(app.locale, "First name");
    let surname_hint = crate::i18n::gettext(app.locale, "Surname");
    let (first_field, last_field) = ui
        .horizontal(|ui| {
            let half = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0 - 24.0;
            let format = egui::TextFormat::simple(theme::regular(16.0), palette.text);
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
                crate::bidi::layout_field(ui, text.as_str(), &format, wrap)
            };
            let first_align = if crate::bidi::base_rtl(&app.new_contact_name) {
                Align::RIGHT
            } else {
                Align::LEFT
            };
            let last_align = if crate::bidi::base_rtl(&app.new_contact_last) {
                Align::RIGHT
            } else {
                Align::LEFT
            };
            let first = boxed(ui, &mut |ui| {
                ui.add(
                    edit!(
                        &mut app.new_contact_name,
                        "new-contact-first",
                        first_name_hint.as_ref(),
                        half
                    )
                    .horizontal_align(first_align)
                    .layouter(&mut layouter),
                )
            });
            let last = boxed(ui, &mut |ui| {
                ui.add(
                    edit!(
                        &mut app.new_contact_last,
                        "new-contact-last",
                        surname_hint.as_ref(),
                        half
                    )
                    .horizontal_align(last_align)
                    .layouter(&mut layouter),
                )
            });
            (first, last)
        })
        .inner;
    // A leading plus, spaces, hyphens and brackets are formatting; anything
    // else (an extension, a letter) would change the number, so it is refused.
    let digits = crate::util::international_phone(&app.new_contact_phone).unwrap_or_default();
    let ready = !digits.is_empty() && !app.new_contact_pending;
    let named = !app.new_contact_name.trim().is_empty() || !app.new_contact_last.trim().is_empty();
    let submitted =
        (phone_field.lost_focus() || first_field.lost_focus() || last_field.lost_focus())
            && ui.input(|input| input.key_pressed(egui::Key::Enter));
    ui.add_space(4.0);
    // As on the phone, each contact chooses; the choice starts the next one.
    ui.add_enabled(
        named,
        egui::Checkbox::new(
            &mut app.new_contact_to_phone,
            crate::i18n::gettext(app.locale, "Also save to your phone's contacts"),
        ),
    );
    let to_phone = Some(app.new_contact_to_phone);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if app.new_contact_pending {
            theme::spinner(ui, 16.0, palette.accent);
            theme::text(
                ui,
                crate::i18n::gettext(app.locale, "Checking the number…"),
                theme::regular(12.5),
                palette.secondary,
            );
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (save, message) = ui
                .add_enabled_ui(ready, |ui| {
                    let hint = if app.new_contact_pending {
                        crate::i18n::gettext(app.locale, "Checking the number…")
                    } else {
                        crate::i18n::gettext(
                            app.locale,
                            "Enter a phone number with its country code, using only digits, spaces, hyphens and brackets",
                        )
                    };
                    let save = theme::pill_button(
                        ui,
                        &palette,
                        &crate::i18n::gettext(app.locale, "Save contact"),
                        named,
                    )
                    .on_disabled_hover_text(hint.as_ref())
                    .clicked();
                    let message = theme::pill_button(
                        ui,
                        &palette,
                        &crate::i18n::gettext(app.locale, "Message"),
                        !named,
                    )
                    .on_disabled_hover_text(hint.as_ref())
                    .clicked();
                    (save, message)
                })
                .inner;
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
            // Enter saves a named contact or opens an unnamed chat.
            if ready && (save || (submitted && named)) {
                app.actions.push(Action::NewContact {
                    phone: digits.clone(),
                    first: app.new_contact_name.trim().to_owned(),
                    last: app.new_contact_last.trim().to_owned(),
                    to_phone,
                });
            } else if ready && (message || submitted) {
                app.actions.push(Action::NewContact {
                    phone: digits.clone(),
                    first: String::new(),
                    last: String::new(),
                    to_phone: None,
                });
            }
        });
    });
}

/// The disappearing-message timer line, centred under a chat's photo with the
/// same timer icon as the chat list badge, and what it drew.
///
/// The row is measured and centred by hand: a nested centred container claims
/// the column's whole height in egui. The text is cut to what is left beside
/// the icon, so a long translation cannot widen the dialog, and the horizontal
/// item spacing is cleared because egui adds it on top of `gap`, which would
/// otherwise make the row wider than the budget it was measured against.
pub(in crate::ui) fn disappearing_timer_row(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    text: &str,
) -> TimerRow {
    const ICON: f32 = 12.0;
    const GAP: f32 = 5.0;
    let font = theme::regular(12.5);
    let line = crate::ui::widgets::line(
        ui,
        text,
        font,
        palette.secondary,
        (ui.available_width() - ICON - GAP).max(0.0),
        1,
    );
    let height = line.size().y;
    let mut drawn = TimerRow {
        text: text.to_owned(),
        rect: Rect::NOTHING,
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(((ui.available_width() - ICON - GAP - line.size().x) / 2.0).max(0.0));
        let (slot, _) = ui.allocate_exact_size(vec2(ICON, height), Sense::hover());
        let icon = Rect::from_center_size(slot.center(), vec2(ICON, ICON));
        theme::paint_icon(ui, Icon::Timer, icon, ICON, palette.secondary);
        ui.add_space(GAP);
        let (slot, _) = ui.allocate_exact_size(line.size(), Sense::hover());
        line.paint(ui, slot.min, palette.secondary);
        drawn.rect = icon.union(slot);
    });
    drawn
}

/// Where the disappearing-message timer row was drawn, for tests: what it
/// said and where it landed, and nothing at all when no row was drawn.
pub fn disappearing_timer_id() -> egui::Id {
    egui::Id::new("disappearing-timer")
}

/// The timer row as drawn, for tests.
#[derive(Clone, Debug)]
pub struct TimerRow {
    pub text: String,
    pub rect: egui::Rect,
}

/// A filled button for a destructive action.
pub(in crate::ui) fn danger_button(ui: &mut egui::Ui, app: &mut App, label: &str) -> egui::Response {
    let palette = app.palette;
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        theme::semibold(13.0),
        egui::Color32::WHITE,
    );
    let size = galley.size() + egui::vec2(36.0, 16.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    // Announced like every other button: AccessKit reads its label. In a
    // dialog egui's own Tab order reaches it; in the info panel the caller
    // puts it in the main cycle.
    theme::reveal_focus(&response);
    theme::focus_outline(ui, response.id, rect, rect.height() / 2.0);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let fill = if response.hovered() {
            palette.danger.gamma_multiply(0.85)
        } else {
            palette.danger
        };
        ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
        ui.painter().galley(
            rect.center() - galley.size() / 2.0,
            galley,
            egui::Color32::WHITE,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

