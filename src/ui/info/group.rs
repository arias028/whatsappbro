use super::*;

pub(super) fn invite_link(app: &mut App, ui: &mut egui::Ui, id: &str, can_reset: bool) {
    use crate::group_admin::LinkState;
    let palette = app.palette;
    let locale = app.locale;
    let state = app
        .info_invite
        .as_ref()
        .filter(|(chat, _)| chat == id)
        .map(|(_, state)| state.clone());
    if state.is_none() {
        app.actions.push(Action::FetchInviteLink(id.to_owned()));
    }
    let state = state.unwrap_or(LinkState::Loading);
    let response = ui.horizontal(|ui| {
        let (tile, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
        ui.painter()
            .circle_filled(tile.center(), 16.0, palette.accent.gamma_multiply(0.16));
        theme::paint_icon(ui, Icon::Link, tile, 17.0, palette.accent);
        ui.add_space(2.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            theme::text(
                ui,
                crate::i18n::gettext(locale, "Invite via link"),
                theme::medium(13.5),
                palette.text,
            );
            match &state {
                LinkState::Loading => {
                    ui.horizontal(|ui| {
                        theme::spinner(ui, 12.0, palette.secondary);
                        theme::text(
                            ui,
                            crate::i18n::gettext(locale, "Getting the link…"),
                            theme::regular(12.5),
                            palette.dim,
                        );
                    });
                }
                LinkState::Known(link) => {
                    theme::selectable_text(
                        ui,
                        link.as_str(),
                        theme::regular(12.5),
                        palette.secondary,
                    );
                }
                LinkState::Failed(failure) => {
                    theme::paragraph(
                        ui,
                        failure.link_message(locale),
                        theme::regular(12.5),
                        palette.dim,
                    );
                }
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                match &state {
                    LinkState::Failed(_) => {
                        let retry = crate::i18n::gettext(locale, "Try again");
                        if theme::soft_button(ui, &palette, Some(Icon::Refresh), &retry, false)
                            .tab_stop(Stop::InfoControl(COPY_LINK_STOP))
                            .clicked()
                        {
                            app.actions.push(Action::FetchInviteLink(id.to_owned()));
                        }
                    }
                    _ => {
                        let known = matches!(state, LinkState::Known(_));
                        let copy = crate::i18n::gettext(locale, "Copy link");
                        let copied = ui
                            .add_enabled_ui(known, |ui| {
                                theme::soft_button(ui, &palette, Some(Icon::Copy), &copy, false)
                                    .tab_stop(Stop::InfoControl(COPY_LINK_STOP))
                            })
                            .inner;
                        ui.ctx()
                            .data_mut(|data| data.insert_temp(copy_link_id(), copied.rect));
                        if copied.clicked() {
                            app.actions.push(Action::CopyInviteLink(id.to_owned()));
                        }
                    }
                }
                if can_reset {
                    let reset = crate::i18n::gettext(locale, "Reset link");
                    let loading = matches!(state, LinkState::Loading);
                    let button = ui
                        .add_enabled_ui(!loading, |ui| {
                            theme::soft_button(ui, &palette, Some(Icon::RotateLeft), &reset, false)
                                .tab_stop(Stop::InfoControl(RESET_LINK_STOP))
                        })
                        .inner;
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(reset_link_id(), button.rect));
                    if button.clicked() {
                        app.actions
                            .push(Action::ShowDialog(Dialog::ConfirmResetInviteLink(
                                id.to_owned(),
                            )));
                    }
                }
            });
        });
    });
    ui.ctx()
        .data_mut(|data| data.insert_temp(invite_link_id(), response.response.rect));
}

/// The member menu's items for `changes`, returning the one picked.
pub(super) fn member_menu(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    locale: crate::i18n::Locale,
    changes: &[crate::group_admin::MemberChange],
) -> Option<crate::group_admin::MemberChange> {
    let mut picked = None;
    for change in changes {
        let (icon, label) = member_menu_item(locale, *change);
        if widgets::menu_item(ui, palette, Some(icon), &label) {
            picked = Some(*change);
        }
    }
    picked
}

pub(super) fn member_menu_item(
    locale: crate::i18n::Locale,
    change: crate::group_admin::MemberChange,
) -> (Icon, String) {
    use crate::group_admin::MemberChange;
    match change {
        MemberChange::Promote => (
            Icon::Shield,
            crate::i18n::gettext(locale, "Make group admin").into_owned(),
        ),
        MemberChange::Demote => (
            Icon::ShieldOff,
            crate::i18n::gettext(locale, "Dismiss as admin").into_owned(),
        ),
        MemberChange::Remove => (
            Icon::UserMinus,
            crate::i18n::gettext(locale, "Remove from group").into_owned(),
        ),
    }
}

pub(super) fn member_menu_width(
    ui: &egui::Ui,
    locale: crate::i18n::Locale,
    changes: &[crate::group_admin::MemberChange],
) -> f32 {
    let labels: Vec<String> = changes
        .iter()
        .map(|change| member_menu_item(locale, *change).1)
        .collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    widgets::menu_width(ui, &labels, true)
}

/// The group's permissions, for its admins: what members may do, as
/// WhatsApp's own "Group permissions" lists it. A switch moves once
/// WhatsApp accepts the change.
pub(super) fn permissions_view(app: &mut App, ui: &mut egui::Ui, chat: &str) {
    use crate::group_admin::Permission;
    let palette = app.palette;
    let locale = app.locale;
    let back = crate::i18n::gettext(locale, "Back");
    let title = crate::i18n::gettext(locale, "Group permissions");
    let focus_back = app.info_focus == Some(InfoFocus::Back);
    if focus_back {
        app.info_focus = None;
    }
    header(
        app,
        ui,
        Icon::ChevronLeft,
        &back,
        &title,
        Action::ShowInfo(InfoView::Overview),
        focus_back,
    );
    let values: Vec<(Permission, Option<bool>)> = app
        .chat(chat)
        .map(|row| {
            Permission::ALL
                .iter()
                .map(|permission| (*permission, permission.value(row)))
                .collect()
        })
        .unwrap_or_default();
    let saving = app.group_saving.contains(chat);
    let mut changed = None;
    egui::ScrollArea::vertical()
        .id_salt(("group-permissions", chat))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new()
                .inner_margin(Margin::symmetric(MARGIN as i8, 12))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for (index, (permission, value)) in values.iter().enumerate() {
                        if index == 0 || *permission == Permission::ApproveMembers {
                            if index > 0 {
                                ui.add_space(8.0);
                            }
                            let heading = if *permission == Permission::ApproveMembers {
                                crate::i18n::gettext(locale, "Admins can:")
                            } else {
                                crate::i18n::gettext(locale, "Members can:")
                            };
                            theme::text(ui, heading, theme::medium(12.5), palette.secondary);
                        }
                        let stop = TAB_STOP + index as u8;
                        if let Some(members) =
                            permission_row(app, ui, *permission, *value, !saving, stop)
                        {
                            changed = Some((*permission, members));
                        }
                    }
                    if saving {
                        theme::text(
                            ui,
                            crate::i18n::gettext(locale, "Saving…"),
                            theme::regular(12.5),
                            palette.dim,
                        );
                    }
                });
        });
    if let Some((permission, members)) = changed {
        app.actions.push(Action::SetGroupPermission {
            chat: chat.to_owned(),
            permission,
            members,
        });
    }
}

/// One permission: its label and line, and a switch. Returns the value
/// asked for when the switch is turned.
pub(super) fn permission_row(
    app: &App,
    ui: &mut egui::Ui,
    permission: crate::group_admin::Permission,
    value: Option<bool>,
    enabled: bool,
    stop: u8,
) -> Option<bool> {
    let palette = app.palette;
    let label = permission.label(app.locale);
    let description = permission.description(app.locale);
    let mut turned = None;
    let row = ui.horizontal(|ui| {
        let switch_room = 52.0;
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - switch_room).max(80.0));
            ui.spacing_mut().item_spacing.y = 2.0;
            let width = ui.available_width();
            let title = widgets::line(ui, &label, theme::medium(14.0), palette.text, width, 2);
            let (spot, _) = ui.allocate_exact_size(title.size(), Sense::hover());
            title.paint(ui, spot.min, palette.text);
            let line = widgets::line(
                ui,
                &description,
                theme::regular(12.5),
                palette.secondary,
                width,
                usize::MAX,
            );
            let (spot, _) = ui.allocate_exact_size(line.size(), Sense::hover());
            line.paint(ui, spot.min, palette.secondary);
        });
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let mut on = value.unwrap_or(false);
            let response = ui
                .add_enabled_ui(enabled && value.is_some(), |ui| {
                    widgets::switch(ui, &palette, &mut on).tab_stop(Stop::InfoControl(stop))
                })
                .inner;
            theme::reveal_focus(&response);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), on, &label)
            });
            ui.ctx()
                .data_mut(|data| data.insert_temp(permission_switch_id(permission), response.rect));
            if response.changed() {
                turned = Some(on);
            }
        });
    });
    let _ = row;
    ui.add_space(4.0);
    turned
}

/// Where the "Group permissions" row was drawn, for interaction tests.
pub fn permissions_row_id() -> egui::Id {
    egui::Id::new("group-permissions-row")
}

/// Where the "Add members" row was drawn, for interaction tests.
pub fn add_members_row_id() -> egui::Id {
    egui::Id::new("group-add-members-row")
}

/// Where the invite link block was drawn, for interaction tests.
pub fn invite_link_id() -> egui::Id {
    egui::Id::new("group-invite-link")
}

/// Where Copy link was drawn, for interaction tests.
pub fn copy_link_id() -> egui::Id {
    egui::Id::new("group-copy-link")
}

/// Where Reset link was drawn, for interaction tests.
pub fn reset_link_id() -> egui::Id {
    egui::Id::new("group-reset-link")
}

/// Where a permission's switch was drawn, for interaction tests.
pub fn permission_switch_id(permission: crate::group_admin::Permission) -> egui::Id {
    egui::Id::new(("group-permission", permission))
}

/// Where a member's menu button was drawn, for interaction tests.
#[cfg(any(test, feature = "demo"))]
pub fn member_menu_id(member: &str) -> egui::Id {
    egui::Id::new(("group-member-menu", member))
}

/// Where the pencil that renames a group was drawn, for interaction tests.
pub fn group_name_button_id() -> egui::Id {
    egui::Id::new("group-name-edit")
}

/// Where the group photo that opens its menu was drawn, for interaction tests.
pub fn group_photo_id() -> egui::Id {
    egui::Id::new("group-photo")
}

/// The group's big photo, which opens a menu to change or remove it.
pub(super) fn group_photo(
    app: &App,
    ui: &mut egui::Ui,
    name: &str,
    id: &str,
    size: f32,
    picture: Option<&std::path::Path>,
) -> Option<Action> {
    let palette = app.palette;
    let label = crate::i18n::gettext(app.locale, "Change group photo");
    let response = widgets::clickable_avatar(ui, &palette, name, id, size, picture, &label)
        .tab_stop(Stop::InfoControl(PHOTO_STOP))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label.as_ref());
    ui.ctx()
        .data_mut(|data| data.insert_temp(group_photo_id(), response.rect));
    let change = crate::i18n::gettext(app.locale, "Change photo");
    let remove = crate::i18n::gettext(app.locale, "Remove photo");
    let width = widgets::menu_width(ui, &[change.as_ref(), remove.as_ref()], true);
    let mut chosen = None;
    egui::Popup::menu(&response)
        .width(width)
        .frame(widgets::menu_frame(&palette))
        .show(|ui| {
            if widgets::menu_item(ui, &palette, Some(Icon::Image), &change) {
                chosen = Some(Action::PickGroupPicture(id.to_owned()));
                ui.close();
            }
            // Only a photo that is there can be removed.
            if picture.is_some() && widgets::menu_item(ui, &palette, Some(Icon::Trash), &remove) {
                chosen = Some(Action::RemoveGroupPicture(id.to_owned()));
                ui.close();
            }
        });
    chosen
}

/// The group name being typed. Returns `Some(true)` when Enter or the check
/// submits it, `Some(false)` when the cross cancels it.
/// The description's editor: `Some(true)` to save and `Some(false)` to cancel.
/// Enter starts a new line, as a description may have several.
pub(super) fn group_description_field(app: &App, ui: &mut egui::Ui, draft: &mut String) -> Option<bool> {
    let palette = app.palette;
    let hint = crate::i18n::gettext(app.locale, "Group description");
    let field = Frame::new()
        .fill(palette.surface)
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(draft)
                    .id(group_description_field_id())
                    .hint_text(
                        egui::RichText::new(hint.as_ref())
                            .color(palette.dim)
                            .font(theme::regular(13.5)),
                    )
                    .font(theme::regular(13.5))
                    .text_color(palette.text)
                    .frame(Frame::NONE)
                    .char_limit(crate::model::GROUP_DESCRIPTION_LIMIT)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            )
        });
    theme::focus_outline(
        ui,
        field.inner.id,
        field.response.rect,
        f32::from(theme::RADIUS),
    );
    if ui.memory(|memory| memory.focused().is_none()) {
        field.inner.request_focus();
    }
    let mut outcome = None;
    ui.horizontal(|ui| {
        if theme::icon_button(
            ui,
            Icon::Check,
            18.0,
            palette.secondary,
            palette.accent,
            &crate::i18n::gettext(app.locale, "Save description"),
        )
        .clicked()
        {
            outcome = Some(true);
        }
        if theme::icon_button(
            ui,
            Icon::X,
            18.0,
            palette.secondary,
            palette.text,
            &crate::i18n::gettext(app.locale, "Cancel"),
        )
        .clicked()
        {
            outcome = Some(false);
        }
    });
    outcome
}

pub(super) fn group_description_field_id() -> egui::Id {
    egui::Id::new("group-description-field")
}

pub(super) fn group_name_field(app: &App, ui: &mut egui::Ui, draft: &mut String) -> Option<bool> {
    let palette = app.palette;
    let mut outcome = None;
    ui.horizontal(|ui| {
        let buttons = 2.0 * (18.0 + 12.0) + 2.0 * ui.spacing().item_spacing.x;
        let width = 240.0_f32.min(ui.available_width() - buttons);
        ui.add_space(((ui.available_width() - width - buttons) / 2.0).max(0.0));
        let format = egui::TextFormat::simple(theme::semibold(15.0), palette.text);
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
            crate::bidi::layout_field(ui, text.as_str(), &format, wrap)
        };
        let align = if crate::bidi::base_rtl(draft) {
            Align::RIGHT
        } else {
            Align::LEFT
        };
        let hint = crate::i18n::gettext(app.locale, "Group name");
        let field = Frame::new()
            .fill(palette.surface)
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(Margin::symmetric(10, 5))
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(draft)
                        .id(group_name_field_id())
                        .hint_text(
                            egui::RichText::new(hint.as_ref())
                                .color(palette.dim)
                                .font(theme::semibold(15.0)),
                        )
                        .font(theme::semibold(15.0))
                        .text_color(palette.text)
                        .frame(Frame::NONE)
                        // WhatsApp refuses longer names.
                        .char_limit(crate::model::GROUP_NAME_LIMIT)
                        .desired_width(width - 20.0)
                        .horizontal_align(align)
                        .layouter(&mut layouter),
                )
            });
        theme::focus_outline(
            ui,
            field.inner.id,
            field.response.rect,
            f32::from(theme::RADIUS),
        );
        // Read before focus is requested again below: egui answers
        // `lost_focus` from the current focus, not from this frame's input.
        if field.inner.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
            outcome = Some(true);
        } else if ui.memory(|memory| memory.focused().is_none()) {
            field.inner.request_focus();
        }
        if theme::icon_button(
            ui,
            Icon::Check,
            18.0,
            palette.secondary,
            palette.accent,
            &crate::i18n::gettext(app.locale, "Save name (Enter)"),
        )
        .clicked()
        {
            outcome = Some(true);
        }
        if theme::icon_button(
            ui,
            Icon::X,
            18.0,
            palette.secondary,
            palette.text,
            &crate::i18n::gettext(app.locale, "Cancel (Escape)"),
        )
        .clicked()
        {
            outcome = Some(false);
        }
    });
    outcome
}

/// The group name editor's text field.
pub fn group_name_field_id() -> egui::Id {
    egui::Id::new("group-name-field")
}

