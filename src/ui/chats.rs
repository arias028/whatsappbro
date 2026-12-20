//! The left panel: the chat list.

use egui::{Align, Frame, Key, Layout, Margin, Rect, Sense, Vec2, pos2, vec2};

use crate::app::App;
use crate::model::{Action, Chat, ChatActivity, ChatFilter, Contact, Dialog, Message, Page};
use crate::theme::{self, Icon, Palette};

use super::conversation;
use super::focus::{Stop, TabStop};
use super::labels;
use super::widgets;

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    search_keyboard(app, ui);
    let palette = app.palette;
    let panel = egui::Panel::left("chats")
        .resizable(true)
        .default_size(app.settings.sidebar_width)
        .size_range(260.0..=520.0)
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(palette.sidebar())
                .inner_margin(Margin::ZERO),
        );
    let response = panel.show(ui, |ui| {
        show_with_floating_header(app, ui, false);
    });
    let width = response.response.rect.width();
    if (width - app.settings.sidebar_width).abs() > 1.0 {
        app.settings.sidebar_width = width;
        app.actions.push(Action::SettingsChanged);
    }
    // Separate the panel from the conversation, as the header's line does.
    widgets::paint_edge_beside(ui, &palette, response.response.rect);
}

/// The chat list across the whole window, when the window is too narrow to
/// hold it beside a conversation. Opening a chat replaces it.
pub fn full_show(app: &mut App, ui: &mut egui::Ui) {
    search_keyboard(app, ui);
    let palette = app.palette;
    super::rail::show(app, ui, false);
    egui::CentralPanel::default()
        .frame(Frame::new().fill(palette.panel).inner_margin(Margin::ZERO))
        .show(ui, |ui| {
            show_with_floating_header(app, ui, true);
        });
}

/// Draws the chat list header on top of the scrolling chat rows on the same
/// panel layer so rows glide under frosted macOS glass while preserving hit
/// testing and tour visibility.
pub(super) fn show_with_floating_header(app: &mut App, ui: &mut egui::Ui, with_banner: bool) {
    let palette = app.palette;
    let full = ui.available_rect_before_wrap();
    let header_height_id = ui.id().with("chats-header-height");
    let previous = ui.ctx().data(|data| data.get_temp::<f32>(header_height_id));
    let under = previous.unwrap_or(118.0);
    ui.ctx()
        .data_mut(|data| data.remove::<(egui::Id, f32)>(active_scroll_id()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(full), |ui| {
        body(app, ui, under);
    });
    let hdr = ui
        .scope_builder(egui::UiBuilder::new().max_rect(full), |ui| {
            let glass_slot = ui.painter().add(egui::Shape::Noop);
            let tint_slot = ui.painter().add(egui::Shape::Noop);
            let line_slot = ui.painter().add(egui::Shape::Noop);
            if under > 0.0 {
                let raw_shield = Rect::from_min_max(
                    full.left_top(),
                    pos2(full.right(), (full.top() + under).min(full.bottom())),
                );
                let room = super::caption_room(ui.ctx(), raw_shield, 0.0);
                let footprint = theme::caption_footprint(ui.ctx());
                let top_clear = if room.top > 0.0 {
                    if footprint.height > 0.0 && footprint.height < theme::TOP_BAR_HEIGHT {
                        room.top.max(42.0)
                    } else {
                        room.top
                    }
                } else {
                    0.0
                };
                let shield = Rect::from_min_max(
                    pos2(raw_shield.left() + room.left, raw_shield.top() + top_clear),
                    pos2(raw_shield.right() - room.right, raw_shield.bottom()),
                );
                if shield.is_positive() {
                    ui.interact(
                        shield,
                        ui.id().with("chats-header-bg"),
                        Sense::click_and_drag(),
                    );
                }
            }
            if with_banner {
                egui::Panel::top("narrow-chat-header")
                    .show_separator_line(false)
                    .frame(Frame::NONE)
                    .show(ui, |ui| header(app, ui));
                super::banner(app, ui);
            } else {
                header(app, ui);
            }
            let bar = ui
                .min_rect()
                .with_min_x(full.left())
                .with_max_x(full.right());
            if bar.is_positive() {
                ui.painter().set(glass_slot, super::glass::shape(bar, 10.0));
                let mut mesh = egui::Mesh::default();
                let top_col = palette.panel.gamma_multiply(if palette.dark { 0.86 } else { 0.90 });
                let bot_col = palette.panel.gamma_multiply(if palette.dark { 0.62 } else { 0.70 });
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
    let height = (hdr.bottom() - full.top()).max(0.0);
    let band = full.with_min_y((full.top() + height).min(full.bottom()));
    if let Some((scroll_id, content_height)) = ui
        .ctx()
        .data(|data| data.get_temp::<(egui::Id, f32)>(active_scroll_id()))
    {
        widgets::floating_scrollbar(ui, &palette, scroll_id, band, content_height);
    }
    ui.ctx()
        .data_mut(|data| data.insert_temp(header_height_id, height));
    if previous.is_none_or(|prev| (prev - height).abs() > 0.5) {
        ui.ctx().request_discard("chats header height changed");
    }
}

/// Metrics `(scroll_id, content_height)` recorded by the visible list scroll
/// area so its capsule scrollbar draws below the floating frosted header.
pub(super) fn active_scroll_id() -> egui::Id {
    egui::Id::new("chats-active-scroll")
}

/// What the list pane holds under its header: the chats, or on the Calls
/// tab the call history or the new-call list.
pub(super) fn body(app: &mut App, ui: &mut egui::Ui, under: f32) {
    if app.page == Page::Calls {
        if under > 0.0 {
            ui.add_space(under);
        }
        super::calls::list(app, ui);
    } else if app.page == Page::Status {
        if under > 0.0 {
            ui.add_space(under);
        }
        super::status::list(app, ui);
    } else if app.page == Page::Ai {
        if under > 0.0 {
            ui.add_space(under);
        }
        super::ai::list(app, ui);
    } else {
        list_under(app, ui, under);
    }
}

/// Walks matching chats while the global search field keeps keyboard focus.
/// Enter leaves search and opens the reached chat ready for typing. A
/// disabled list (beneath a narrow window's sliding chat) leaves the keys
/// to the view coming in.
pub(super) fn search_keyboard(app: &mut App, ui: &egui::Ui) {
    let field = egui::Id::new("chat-search");
    if !ui.is_enabled()
        || app.search.trim().is_empty()
        || app.locked_folder_open()
        || app.secret_code_matched()
        || !ui.memory(|memory| memory.has_focus(field))
    {
        return;
    }
    let (down, up, enter) = ui.input_mut(|input| {
        (
            super::keys::take_plain(input, Key::ArrowDown),
            super::keys::take_plain(input, Key::ArrowUp),
            super::keys::take_plain(input, Key::Enter),
        )
    });
    if !down && !up && !enter {
        return;
    }
    let chats: Vec<_> = app
        .visible_chats()
        .into_iter()
        .map(|chat| chat.id.clone())
        .collect();
    if chats.is_empty() {
        app.search_selected = None;
        return;
    }
    let before = app.search_selected.clone();
    let mut index = before
        .as_ref()
        .and_then(|selected| chats.iter().position(|chat| chat == selected));
    if down {
        index = Some(index.map_or(0, |index| (index + 1).min(chats.len() - 1)));
    }
    if up {
        index = index.map(|index| index.saturating_sub(1));
    }
    app.search_selected = index.map(|index| chats[index].clone());
    if app.search_selected != before {
        let selected = app.search_selected.clone();
        app.scroll_chat_into_view = selected;
    }
    if enter {
        let chat = app
            .search_selected
            .clone()
            .unwrap_or_else(|| chats[0].clone());
        ui.memory_mut(|memory| memory.surrender_focus(field));
        app.actions.push(Action::Search(String::new()));
        app.actions.push(Action::OpenChat(chat));
    }
}

pub(super) fn header(app: &mut App, ui: &mut egui::Ui) {
    if theme::macos_chrome(ui.ctx()) {
        macos_header(app, ui);
        return;
    }
    let palette = app.palette;
    Frame::new()
        .inner_margin(Margin {
            left: 14,
            right: 14,
            top: 8,
            bottom: 8,
        })
        .show(ui, |ui| {
            let top = ui.max_rect();
            let room = super::caption_room(ui.ctx(), top, LIST_HEADER_MIN_CONTENT);
            super::caption_drag(
                ui,
                Rect::from_min_size(
                    top.min - vec2(14.0, 8.0),
                    vec2(
                        top.width() + 28.0,
                        8.0 + room.top + super::conversation::HEADER_ROW,
                    ),
                ),
            );
            ui.add_space(room.top);
            let row = ui.allocate_ui_with_layout(
                vec2(ui.available_width(), super::conversation::HEADER_ROW),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.add_space(room.left);
                    apple_list_header_row(app, ui, &palette, room.right, false);
                },
            );
            ui.ctx()
                .data_mut(|data| data.insert_temp(header_row_id(), row.response.rect));

            ui.add_space(6.0);
            search_and_filters(app, ui);
        });
}

/// The header's title beside our avatar: the tab the list shows.
pub(super) fn tab_title(page: &Page) -> &'static str {
    match page {
        Page::Calls => "Calls",
        Page::Status => "Updates",
        Page::Ai => "Meta AI",
        _ => "Chats",
    }
}

/// The new-call list's header, as WhatsApp's drawer has it: Back and "New
/// call" in place of the avatar and the tab's title.
pub(super) fn new_call_header(app: &mut App, ui: &mut egui::Ui, title: f32, buttons: f32) {
    let palette = app.palette;
    if theme::icon_button(
        ui,
        Icon::ArrowLeft,
        18.0,
        palette.secondary,
        palette.text,
        crate::i18n::gettext(app.locale, "Back to the calls").as_ref(),
    )
    .tab_stop(Stop::Back)
    .clicked()
    {
        app.actions.push(Action::ShowNewCall(false));
    }
    header_title(
        ui,
        crate::i18n::gettext(app.locale, "New call").as_ref(),
        theme::bold(title),
        palette.text,
        buttons,
    );
}

/// The search field under the header's first row, and the filter chips
/// under it. The Calls tab searches its own list by name or number, and its
/// chips pick every call or the missed ones.
pub(super) fn search_and_filters(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let width = ui.available_width();
    if app.page == Page::Status {
        return;
    }
    if app.page == Page::Ai {
        let hint = crate::i18n::gettext(app.locale, "Search AI assistants");
        let mut text = app.ai_search.clone();
        widgets::search_field(
            ui,
            &palette,
            egui::Id::new("ai-search"),
            &mut text,
            hint.as_ref(),
            width,
        )
        .tab_stop(Stop::Search);
        app.ai_search = text;
        return;
    }
    if app.page == Page::Calls {
        let hint = crate::i18n::gettext(app.locale, "Search name or number");
        let (id, mut text) = if app.new_call {
            ("new-call-search", app.new_call_search.clone())
        } else {
            ("calls-search", app.calls_search.clone())
        };
        let response = widgets::search_field(
            ui,
            &palette,
            egui::Id::new(id),
            &mut text,
            hint.as_ref(),
            width,
        )
        .tab_stop(Stop::Search);
        if app.new_call {
            // The list opens ready for a name, as New chat does.
            if ui.memory(|memory| memory.focused().is_none()) && ui.is_enabled() {
                response.request_focus();
            }
            app.new_call_search = text;
        } else {
            app.calls_search = text;
            super::calls::filter_chips(app, ui);
        }
        return;
    }
    let mut text = app.search.clone();
    let response = widgets::search_field(
        ui,
        &palette,
        egui::Id::new("chat-search"),
        &mut text,
        crate::i18n::gettext(app.locale, "Search").as_ref(),
        width,
    )
    .tab_stop(Stop::Search);
    if text != app.search {
        app.actions.push(Action::Search(text));
    }
    // A disabled field cannot take the keyboard; the request waits.
    if app.focus_search && ui.is_enabled() {
        app.focus_search = false;
        response.request_focus();
    }
    filter_chips(app, ui);
}

/// A button on the right of the chat list header's first row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum HeaderButton {
    NewChat,
    NewCall,
    HideList,
}

/// The size of the header buttons' icons.
pub(super) const HEADER_ICON: f32 = 18.0;

/// What the list header's first row needs beside the caption buttons
/// WhatsappBro draws: the title and its buttons.
pub(super) const LIST_HEADER_MIN_CONTENT: f32 = 230.0;

/// The buttons on the right of the chat list header, rightmost first, as
/// `header_button_row` draws them: New chat, and Hide the chat list unless
/// the window is narrow. Calls, Starred and Settings are in the rail beside
/// the list. The title before them measures its room from the same list.
///
/// On the Calls tab, as in WhatsApp's Calls pane, New call takes New chat's
/// place and Hide the chat list leaves: the call history needs the list.
pub(super) fn header_buttons(ctx: &egui::Context, calls: bool) -> Vec<HeaderButton> {
    if calls {
        return vec![HeaderButton::NewCall];
    }
    let mut buttons = vec![HeaderButton::NewChat];
    if !super::narrow(ctx) {
        buttons.push(HeaderButton::HideList);
    }
    buttons
}

/// The buttons the list header draws for what it shows: none over the
/// new-call list or the starred messages, whose Back leads out of them.
pub(super) fn list_header_buttons(app: &App, ctx: &egui::Context) -> Vec<HeaderButton> {
    let calls = app.page == Page::Calls;
    if (calls && app.new_call) || (!calls && app.show_starred) {
        return Vec::new();
    }
    header_buttons(ctx, calls)
}

/// How wide `buttons` are drawn, with the spacing between them.
pub(super) fn header_buttons_width(ui: &egui::Ui, buttons: &[HeaderButton]) -> f32 {
    row_width(
        buttons.len(),
        HEADER_ICON + theme::ICON_BUTTON_PAD,
        ui.spacing().item_spacing.x,
    )
}

/// How wide `count` items `edge` points wide are with `spacing` between them.
pub(super) fn row_width(count: usize, edge: f32, spacing: f32) -> f32 {
    if count == 0 {
        return 0.0;
    }
    count as f32 * edge + (count - 1) as f32 * spacing
}

/// Draws the chat list header's title when it fits before the buttons that
/// follow it on the right, `buttons` points wide, and leaves it out
/// otherwise: in a narrow list it ran under them. The avatar or Back before
/// it says where you are.
pub(super) fn header_title(
    ui: &mut egui::Ui,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    buttons: f32,
) {
    let width = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), color)
        .size()
        .x;
    let spacing = ui.spacing().item_spacing.x;
    if title_fits(width, ui.available_width(), buttons, spacing) {
        theme::text(ui, text, font, color);
    }
}

/// Whether a title `width` points wide fits in `available` beside a row of
/// buttons `buttons` points wide, with `spacing` between the two.
pub(super) fn title_fits(width: f32, available: f32, buttons: f32, spacing: f32) -> bool {
    width + spacing + buttons <= available
}

/// Where the chat list header's first row was laid out, for layout tests.
pub(crate) fn header_row_id() -> egui::Id {
    egui::Id::new("chat-list-header-row")
}

pub(super) fn macos_header(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let mut drag = ui.max_rect();
    drag.max.y = drag.min.y + 60.0;
    super::titlebar_drag(ui, drag);
    Frame::new()
        .inner_margin(Margin::symmetric(14, 8))
        .show(ui, |ui| {
            let row = ui.horizontal(|ui| {
                ui.set_min_height(super::conversation::HEADER_ROW);
                apple_list_header_row(app, ui, &palette, 0.0, true);
            });
            ui.ctx()
                .data_mut(|data| data.insert_temp(header_row_id(), row.response.rect));
            ui.add_space(6.0);
            search_and_filters(app, ui);
        });
}

/// Apple macOS/iOS-style list header row: circular `•••` menu button on the left,
/// centered bold `"Chats"` / `"Updates"` / `"Calls"` title, and a vibrant green
/// circular `+` button on the right (with Back arrow when inside a sub-folder).
pub(super) fn apple_list_header_row(
    app: &mut App,
    ui: &mut egui::Ui,
    palette: &Palette,
    right_room: f32,
    macos: bool,
) {
    let row_rect = ui.max_rect();
    let buttons = list_header_buttons(app, ui.ctx());
    let buttons_width = header_buttons_width(ui, &buttons) + right_room;

    if app.page == Page::Calls && app.new_call {
        new_call_header(app, ui, 17.0, buttons_width);
        return;
    }
    if !matches!(app.page, Page::Calls | Page::Status | Page::Ai) && app.show_starred {
        if theme::circle_button(
            ui,
            Icon::ArrowLeft,
            34.0,
            palette.surface,
            palette.surface_hover,
            palette.text,
            "Back to chats",
        )
        .tab_stop(Stop::Back)
        .clicked()
        {
            app.actions.push(Action::ToggleStarred);
        }
        header_title(
            ui,
            crate::i18n::gettext(app.locale, "Starred").as_ref(),
            theme::semibold(17.0),
            palette.text,
            buttons_width,
        );
        return;
    }
    if !matches!(app.page, Page::Calls | Page::Status | Page::Ai)
        && (app.show_archived || app.locked_folder)
    {
        if theme::circle_button(
            ui,
            Icon::ArrowLeft,
            34.0,
            palette.surface,
            palette.surface_hover,
            palette.text,
            "Back to chats",
        )
        .tab_stop(Stop::Back)
        .clicked()
        {
            app.show_archived = false;
            if app.locked_folder {
                app.actions.push(Action::CloseLockedFolder);
            }
        }
        header_title(
            ui,
            &crate::i18n::gettext(
                app.locale,
                if app.locked_folder {
                    "Locked chats"
                } else {
                    "Archived"
                },
            ),
            theme::semibold(17.0),
            palette.text,
            buttons_width,
        );
        return;
    }

    // Left plump Liquid Glass `•••` circle button (38px, matching macOS/iOS WhatsApp)
    let narrow = super::narrow(ui.ctx());
    let more_tip = crate::i18n::gettext(app.locale, "More");
    let (more_rect, more_btn) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::click());
    theme::reveal_focus(&more_btn);
    theme::focus_outline(ui, more_btn.id, more_rect, 19.0);
    if ui.is_rect_visible(more_rect) {
        let hover_t = crate::motion::hover(ui.ctx(), more_btn.id.with("hover"), more_btn.hovered());
        let press = if more_btn.is_pointer_button_down_on() {
            0.93
        } else {
            1.0 + 0.04 * hover_t
        };
        let draw_rect = Rect::from_center_size(more_rect.center(), Vec2::splat(38.0 * press));
        let fill = theme::blend(palette.glass_control(), palette.glass_control_hover(), hover_t);
        ui.painter().add(super::glass::surface(
            palette,
            draw_rect,
            draw_rect.width() / 2.0,
            fill,
        ));
        theme::paint_icon(ui, Icon::Ellipsis, draw_rect, 20.0 * press, palette.text);
    }
    let more_btn = more_btn
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(more_tip.as_ref());
    let more_btn = if !narrow && !matches!(app.page, Page::Calls | Page::Status | Page::Ai) {
        more_btn.tab_stop(Stop::Sidebar)
    } else {
        more_btn
    };
    let hide_label = if macos {
        "Hide the chat list (⌘B)"
    } else {
        "Hide the chat list (Ctrl+B)"
    };
    let new_group_label = crate::i18n::gettext(app.locale, "New group");
    let starred_label = crate::i18n::gettext(app.locale, "Starred messages");
    let settings_label = crate::i18n::gettext(app.locale, "Settings");
    let menu_w = widgets::menu_width(
        ui,
        &[
            hide_label,
            new_group_label.as_ref(),
            starred_label.as_ref(),
            settings_label.as_ref(),
        ],
        true,
    );
    egui::Popup::menu(&more_btn)
        .gap(8.0)
        .width(menu_w)
        .frame(widgets::glass_menu_frame(palette, 8, 16))
        .show(|ui| {
            widgets::with_glass_popup(ui, palette, 8.0, 16.0, |ui| {
                if widgets::menu_item(ui, palette, Some(Icon::Users), new_group_label.as_ref()) {
                    app.actions.push(Action::StartNewGroup);
                }
                if widgets::menu_item(ui, palette, Some(Icon::Star), starred_label.as_ref()) {
                    app.actions.push(Action::ToggleStarred);
                }
                if !narrow
                    && !matches!(app.page, Page::Calls | Page::Status | Page::Ai)
                    && widgets::menu_item(ui, palette, Some(Icon::PanelLeft), hide_label)
                {
                    app.actions.push(Action::ToggleSidebar);
                }
                widgets::menu_separator(ui, palette);
                if widgets::menu_item(ui, palette, Some(Icon::Settings), settings_label.as_ref()) {
                    app.actions.push(Action::ToggleSettings);
                }
            });
        });

    // Centered bold title ("Chats", "Updates", "Calls", "Meta AI")
    let title_str = crate::i18n::gettext(app.locale, tab_title(&app.page));
    let title_font = theme::semibold(18.0);
    let title_galley = ui
        .painter()
        .layout_no_wrap(title_str.to_string(), title_font, palette.text);
    let free_between = row_rect.width() - 38.0 - 38.0 - right_room - 24.0;
    if title_galley.size().x <= free_between {
        let center_x = (row_rect.left() + (row_rect.right() - right_room)) / 2.0;
        ui.painter().galley(
            pos2(
                center_x - title_galley.size().x / 2.0,
                row_rect.center().y - title_galley.size().y / 2.0,
            ),
            title_galley,
            palette.text,
        );
    }

    // Right vibrant green Liquid Glass `+` orb (38px, matching iOS/macOS WhatsApp)
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add_space(right_room);
        if app.page == Page::Status {
            let add_btn = theme::circle_button(
                ui,
                Icon::Plus,
                38.0,
                palette.accent,
                palette.accent_hover,
                palette.on_accent,
                crate::i18n::gettext(app.locale, "Add status").as_ref(),
            )
            .tab_stop(Stop::NewChat);
            super::status::add_status_menu(app, ui, &add_btn);
        } else if app.page == Page::Ai {
            if theme::circle_button(
                ui,
                Icon::Refresh,
                38.0,
                palette.surface,
                palette.surface_hover,
                palette.text,
                crate::i18n::gettext(app.locale, "Refresh AI assistants").as_ref(),
            )
            .tab_stop(Stop::NewChat)
            .clicked()
            {
                app.actions.push(Action::RefreshAiBots);
            }
        } else if app.page == Page::Calls {
            if theme::circle_button(
                ui,
                Icon::Plus,
                38.0,
                palette.accent,
                palette.accent_hover,
                palette.on_accent,
                crate::i18n::gettext(app.locale, "New call").as_ref(),
            )
            .tab_stop(Stop::NewChat)
            .clicked()
            {
                app.actions.push(Action::ShowNewCall(true));
            }
        } else {
            let new_tip = if macos { "New chat (⌘N)" } else { "New chat" };
            if theme::circle_button(
                ui,
                Icon::Plus,
                38.0,
                palette.accent,
                palette.accent_hover,
                palette.on_accent,
                new_tip,
            )
            .tab_stop(Stop::NewChat)
            .clicked()
            {
                app.actions.push(Action::ShowDialog(Dialog::NewChat));
            }
        }
    });
}

/// Stable main-list row id used by interaction tests.
pub fn chat_row_id(chat: &str) -> egui::Id {
    egui::Id::new(("chat-row", chat))
}

/// Stable filter-chip id used by interaction tests.
pub fn filter_chip_id(filter: ChatFilter) -> egui::Id {
    egui::Id::new(("chat-filter", filter as u8))
}

/// Filter chips under the search field. Search lists every match, so the
/// chips hide there.
pub(super) fn filter_chips(app: &mut App, ui: &mut egui::Ui) {
    if app.show_starred {
        // The starred panel replaces the chat list, so its filters go with it.
        return;
    }
    if !app.locked_folder_open() && !app.search.trim().is_empty() {
        return;
    }
    let palette = app.palette;
    ui.add_space(8.0);
    let output = widgets::chip_scroll_row(ui, "chat-filters", |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 6.0);
            for filter in ChatFilter::EVERY {
                let count = match filter {
                    ChatFilter::All => 0,
                    _ => app.unread_chats(filter),
                };
                let selected = !app.locked_folder_open()
                    && !app.show_archived
                    && app.label_filter.is_none()
                    && app.chat_filter == filter;
                let chip = widgets::filter_chip(
                    ui,
                    &palette,
                    filter.label(app.locale).as_ref(),
                    count,
                    selected,
                )
                .tab_stop(match filter {
                    ChatFilter::All => Stop::All,
                    ChatFilter::Unread => Stop::Unread,
                    ChatFilter::Private => Stop::Private,
                    ChatFilter::Favorites => Stop::Favorites,
                    ChatFilter::Groups => Stop::Groups,
                    ChatFilter::Channels => Stop::Channels,
                });
                // Store the chip rect for interaction tests.
                ui.ctx()
                    .data_mut(|data| data.insert_temp(filter_chip_id(filter), chip.rect));
                let chip = if filter == ChatFilter::Channels {
                    let now = crate::util::now();
                    let all_muted = app
                        .chats
                        .iter()
                        .filter(|chat| chat.is_channel())
                        .all(|chat| chat.muted(now));
                    chip.context_menu(|ui| {
                        let (icon, label) = if all_muted {
                            (Icon::Bell, "Unmute all channels")
                        } else {
                            (Icon::BellOff, "Mute all channels")
                        };
                        if widgets::menu_item(ui, &palette, Some(icon), label) {
                            app.actions.push(Action::MuteAllChannels(!all_muted));
                            ui.close();
                        }
                    });
                    chip
                } else {
                    chip
                };
                if chip.clicked() {
                    // A second click on the active chip returns to every chat.
                    let next = if selected { ChatFilter::All } else { filter };
                    app.actions.push(Action::SetChatFilter(next));
                }
            }
            ui.add_space(4.0);
        })
    });
    let _ = output;
    labels::chip_row(app, ui, &palette);
}

/// Stable id for a starred row, so its menu can be addressed by the demo,
/// by tests, and by the row that keeps it open.
pub(crate) fn list_row_id(chat: &str, id: &str) -> egui::Id {
    egui::Id::new(("list-row", chat, id))
}

/// The starred messages, in the place the chat list usually takes. Newest
/// star first, each row naming the chat, the moment, and the message.
pub(super) fn starred_list(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    if app.starred.is_empty() {
        widgets::empty_state(
            ui,
            &palette,
            Icon::Star,
            crate::i18n::gettext(app.locale, "No starred messages").as_ref(),
            crate::i18n::gettext(
                app.locale,
                "Right-click a message and choose Star to keep it here.",
            )
            .as_ref(),
        );
        return;
    }
    // Rows read the list from the app while they hand their actions back, so
    // the actions are collected here and applied once the list is drawn.
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for entry in &app.starred {
                if app
                    .chat(&entry.message.chat)
                    .is_some_and(|chat| chat.locked)
                {
                    continue;
                }
                starred_row(
                    app,
                    ui,
                    &palette,
                    &entry.message,
                    entry.starred_at,
                    conversation::Marks { starred: true },
                    &mut actions,
                );
            }
        });
    app.actions.append(&mut actions);
}

/// One starred message: where it is, when it was starred, and the message's own
/// words inside a bubble drawn from its side and fill. Clicking opens its chat
/// at the message; right-clicking the bubble opens the chat's own menu.
pub(super) fn starred_row(
    app: &App,
    ui: &mut egui::Ui,
    palette: &Palette,
    message: &Message,
    marked_at: i64,
    marks: conversation::Marks,
    actions: &mut Vec<Action>,
) {
    let width = ui.available_width();
    let clock = widgets::line(
        ui,
        &crate::util::clock(message.timestamp),
        theme::regular(11.0),
        palette.secondary,
        80.0,
        1,
    );
    let body_width = (width - 32.0 - 24.0 - clock.size().x - 10.0).max(60.0);
    // The message's own words with WhatsApp's markup taken off and mentions
    // named, the way the chat list previews one. Color emoji and wrapping go
    // through the same line helper as chat text.
    let summary = message.content.full_summary_in(app.locale);
    let words = crate::markup::plain(&app.resolve_mention_tokens(&summary), &[]);
    let body = widgets::line(
        ui,
        &words,
        theme::regular(13.0),
        palette.text,
        body_width,
        12,
    );
    let bubble_height = body.size().y + 12.0;
    let row_id = list_row_id(&message.chat, &message.id);
    let (rect, _) =
        ui.allocate_exact_size(vec2(width, 26.0 + bubble_height + 10.0), Sense::hover());
    let response = ui.interact(rect, row_id, Sense::click());
    theme::reveal_focus(&response);
    // The chat's own title, as the chat list writes it: a group without a
    // subject is named after its members, never "Unknown".
    let name = app.chat_title_of(&message.chat);
    let label = format!("{name}, {words}");
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &label)
    });
    if !ui.is_rect_visible(rect) {
        return;
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, palette.surface_hover.gamma_multiply(0.5));
    }
    let when = crate::util::moment_stamp(app.locale, marked_at);
    let name_line = widgets::line(
        ui,
        &name,
        theme::medium(14.0),
        palette.text,
        width - 140.0,
        1,
    );
    name_line.paint(
        ui,
        pos2(
            rect.left() + 16.0,
            rect.top() + 14.0 - name_line.size().y / 2.0,
        ),
        palette.text,
    );
    ui.painter().text(
        pos2(rect.right() - 16.0, rect.top() + 14.0),
        egui::Align2::RIGHT_CENTER,
        when,
        theme::regular(11.5),
        palette.secondary,
    );
    // The message itself, as the bubble the chat shows: same fill, same side,
    // with the time in its bottom corner.
    let bubble_width = (body.size().x + 20.0 + clock.size().x + 6.0).min(width - 32.0);
    let left = if message.from_me {
        rect.right() - 16.0 - bubble_width
    } else {
        rect.left() + 16.0
    };
    let bubble = Rect::from_min_size(
        pos2(left, rect.top() + 26.0),
        vec2(bubble_width, bubble_height),
    );
    ui.painter().rect_filled(
        bubble,
        10.0,
        if message.from_me {
            palette.bubble_out
        } else {
            palette.bubble_in
        },
    );
    body.paint(
        ui,
        pos2(bubble.left() + 10.0, bubble.top() + 6.0),
        palette.text,
    );
    clock.paint(
        ui,
        pos2(
            bubble.right() - 10.0 - clock.size().x,
            bubble.bottom() - 6.0 - clock.size().y,
        ),
        palette.secondary,
    );
    // The bubble's rect is what the menu is anchored to, and what a test reads
    // to click it.
    ui.ctx()
        .data_mut(|data| data.insert_temp(row_id.with("bubble"), bubble));
    // Right-click is read from the input because the row's own response cannot
    // tell the bubble from the name line above it. The menu opens only over the
    // bubble, and only when no floating layer covers the chat panel.
    let right_clicked = ui.input(|input| {
        input.pointer.secondary_clicked()
            && input
                .pointer
                .interact_pos()
                .is_some_and(|pos| bubble.contains(pos))
    }) && ui
        .input(|input| input.pointer.interact_pos())
        .is_some_and(|pos| {
            ui.ctx()
                .layer_id_at(pos)
                .is_none_or(|layer| layer == response.layer_id)
        });
    #[cfg(any(test, feature = "demo"))]
    let force_menu = app
        .open_list_menu
        .as_ref()
        .is_some_and(|(chat, id)| chat == &message.chat && id == &message.id);
    #[cfg(not(any(test, feature = "demo")))]
    let force_menu = false;
    let open = if right_clicked || force_menu {
        Some(egui::SetOpenCommand::Bool(true))
    } else if response.clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    let popup = egui::Popup::menu(&response)
        .open_memory(open)
        .width(conversation::menu_width(
            ui,
            app.locale,
            &app.settings.reaction_emoji,
            message,
        ))
        .frame(widgets::menu_frame(palette));
    let popup = if force_menu {
        popup.at_position(bubble.left_top() + vec2(12.0, 8.0))
    } else {
        popup.at_pointer_fixed()
    };
    popup.show(|ui| {
        let chat = app
            .chat(&message.chat)
            .cloned()
            .unwrap_or_else(|| Chat::new(message.chat.clone(), name.clone()));
        conversation::list_menu(app, ui, &chat, message, marks, actions);
    });
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        actions.push(Action::OpenMessage {
            chat: message.chat.clone(),
            message: message.id.clone(),
        });
    }
}

#[cfg(test)]
pub(super) fn list(app: &mut App, ui: &mut egui::Ui) {
    list_under(app, ui, 0.0);
}

pub(super) fn list_under(app: &mut App, ui: &mut egui::Ui, under: f32) {
    let palette = app.palette;
    // Taken here so a send seen while the list is hidden cannot move it later.
    let to_top = std::mem::take(&mut app.scroll_chats_to_top);
    if app.locked_folder_open() {
        if under > 0.0 {
            ui.add_space(under);
        }
        locked_list(app, ui);
        return;
    }
    if app.secret_code_matched() {
        if under > 0.0 {
            ui.add_space(under);
        }
        // Typing the secret code hides every other result: the folder entry
        // is all the search reveals until it is clicked.
        locked_entry(app, ui);
        return;
    }
    if app.show_starred {
        if under > 0.0 {
            ui.add_space(under);
        }
        starred_list(app, ui);
        return;
    }
    if !app.search.trim().is_empty() {
        if under > 0.0 {
            ui.add_space(under);
        }
        results(app, ui);
        return;
    }
    let chats: Vec<Chat> = app.visible_chats().into_iter().cloned().collect();
    if chats.is_empty() {
        if under > 0.0 {
            ui.add_space(under);
        }
        // The favorites title is translated, so it is bound here: the tuple
        // below borrows it for this frame, and every other arm stays a literal.
        let favorites_title;
        let (title, body) = if app.show_archived {
            ("Nothing archived", "Archived chats appear here.")
        } else if app.chat_filter != ChatFilter::All {
            let title = match app.chat_filter {
                ChatFilter::Unread => "No unread chats",
                ChatFilter::Private => "No private chats",
                ChatFilter::Channels => "No channels",
                ChatFilter::Favorites => {
                    favorites_title = crate::i18n::gettext(app.locale, "No favorites yet");
                    favorites_title.as_ref()
                }
                _ => "No groups",
            };
            (title, "Choose All to see every chat.")
        } else if app.syncing {
            ("Loading your chats", "Receiving history from your phone.")
        } else {
            (
                "No chats yet",
                "Use New chat to message a contact or yourself.",
            )
        };
        widgets::empty_state(ui, &palette, Icon::MessageCircle, title, body);
        return;
    }
    let show_archived_banner = !app.show_archived
        && app.chat_filter == ChatFilter::All
        && app.label_filter.is_none()
        && app.archived_count() > 0;
    let banner_h = if show_archived_banner { 42.0 } else { 0.0 };
    // Rows touch: one clickable surface from top to bottom, no gaps or rules.
    ui.spacing_mut().item_spacing.y = 0.0;
    let row_height = theme::ROW_HEIGHT;
    let total = chats.len();
    let mut scroll_area = egui::ScrollArea::vertical()
        .id_salt("chat-list")
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    if to_top && near_top(ui, "chat-list", row_height) {
        scroll_area = scroll_area.vertical_scroll_offset(0.0);
    }
    let target_row = app
        .scroll_chat_into_view
        .as_ref()
        .and_then(|target| chats.iter().position(|chat| chat.id == *target));
    // The copies a narrow window's slide draws have widget ids of their own:
    // they show the real list's offset instead of keeping one.
    let copy = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(slide_copy_id()))
        .is_some();
    if copy
        && let Some(offset) = ui
            .ctx()
            .data(|data| data.get_temp::<f32>(shared_offset_id()))
    {
        scroll_area = scroll_area.vertical_scroll_offset(offset);
    }
    // A disabled list leaves the request and any carried scroll to the list
    // drawn for real.
    if let Some(target_row) = target_row.filter(|_| ui.is_enabled()) {
        let id = ui.make_persistent_id(egui::IdSalt::new("chat-list"));
        let current = egui::scroll_area::State::load(ui.ctx(), id)
            .unwrap_or_default()
            .offset
            .y;
        let visible_h = (ui.available_height() - under - banner_h).max(row_height);
        let offset = row_scroll_offset(
            current,
            visible_h,
            target_row,
            row_height,
            ui.spacing().item_spacing.y,
        );
        scroll_area = scroll_area.vertical_scroll_offset(offset);
        app.scroll_chat_into_view = None;
    }
    // A scroll gesture that began over the list stays with it (#274).
    let carried = if ui.is_enabled() {
        app.scroll_route.take(crate::app::ScrollPane::Chats)
    } else {
        0.0
    };
    let output = scroll_area.show_viewport(ui, |ui, viewport| {
        if carried != 0.0 {
            ui.scroll_with_delta_animation(
                vec2(0.0, carried),
                egui::style::ScrollAnimation::none(),
            );
        }
        if under > 0.0 {
            ui.add_space(under);
        }
        if show_archived_banner {
            archived_banner_row(app, ui, &palette);
        }
        let head = under + banner_h;
        let first = ((viewport.min.y - head) / row_height).floor().max(0.0) as usize;
        let last = (((viewport.max.y - head) / row_height).ceil().max(0.0) as usize).min(total);
        let first = first.min(last);
        if first > 0 {
            ui.add_space(first as f32 * row_height);
        }
        for chat in &chats[first..last] {
            // Key by chat so an open menu survives list reordering.
            let response = ui
                .push_id(("chat", &chat.id), |ui| row(app, ui, chat))
                .inner;
            // Store the row rect for interaction tests.
            ui.ctx()
                .data_mut(|data| data.insert_temp(chat_row_id(&chat.id), response.rect));
            #[cfg(test)]
            ui.ctx().data_mut(|data| {
                data.insert_temp(chat_row_id(&chat.id).with("widget"), response.id);
            });
            if response.clicked() && !app.show_archived {
                app.actions.push(Action::KeepUnread(chat.id.clone()));
            }
        }
        if last < total {
            ui.add_space((total - last) as f32 * row_height);
        }
    });
    if !copy {
        ui.ctx()
            .data_mut(|data| data.insert_temp(shared_offset_id(), output.state.offset.y));
        ui.ctx().data_mut(|data| {
            data.insert_temp(active_scroll_id(), (output.id, output.content_size.y))
        });
    }
    app.scroll_route
        .place(crate::app::ScrollPane::Chats, output.inner_rect);
    #[cfg(test)]
    ui.ctx().data_mut(|data| {
        data.insert_temp(list_offset_id(), output.state.offset.y);
        data.insert_temp(list_offset_id().with("id"), output.id);
    });
}

/// Whether the list scrolled by `salt` is near enough its top to follow a sent
/// message's chat there: at most one row down, so its first row still shows
/// at least in part. A reader further down is working through older chats, and
/// a send there keeps their place instead of throwing them back to the top.
pub(super) fn near_top(ui: &egui::Ui, salt: &str, row_height: f32) -> bool {
    let id = ui.make_persistent_id(egui::IdSalt::new(salt));
    let offset = egui::scroll_area::State::load(ui.ctx(), id)
        .unwrap_or_default()
        .offset
        .y;
    offset <= row_height
}

/// Set while a narrow window's slide draws copies of the list.
pub(crate) fn slide_copy_id() -> egui::Id {
    egui::Id::new("chat-list-slide-copy")
}

/// The real list's scroll offset, for the copies a slide draws.
pub(super) fn shared_offset_id() -> egui::Id {
    egui::Id::new("chat-list-real-offset")
}

/// Where the chat list's scroll offset is kept for tests.
#[cfg(test)]
pub(crate) fn list_offset_id() -> egui::Id {
    egui::Id::new("chat-list-offset")
}

/// The row the secret code reveals: the only thing the search then shows.
pub(super) fn locked_entry(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let count = app.locked_count();
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), theme::ROW_HEIGHT),
        Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            widgets::row_highlight(ui, &palette, rect, palette.surface_hover);
        }
        let icon_rect =
            Rect::from_center_size(pos2(rect.left() + 38.0, rect.center().y), Vec2::splat(22.0));
        Icon::LockOpen
            .image(palette.accent, 22.0)
            .paint_at(ui, icon_rect);
        ui.painter().text(
            pos2(rect.left() + 76.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            crate::i18n::gettext(app.locale, "Locked chats"),
            theme::medium(14.5),
            palette.text,
        );
        ui.painter().text(
            pos2(rect.right() - 16.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            count.to_string(),
            theme::regular(12.5),
            palette.accent,
        );
    }
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        app.actions.push(Action::OpenLockedFolder);
    }
}

/// The authenticated folder, including archived chats and local title search.
pub(super) fn locked_list(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let chats = app.visible_chats();
    if chats.is_empty() {
        widgets::empty_state(
            ui,
            &palette,
            Icon::LockOpen,
            "No locked chats",
            "Lock a chat from its context menu to hide it here.",
        );
        return;
    }
    let chats: Vec<Chat> = chats.into_iter().cloned().collect();
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut scroll_area = egui::ScrollArea::vertical()
        .id_salt("locked-chats")
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    let target_row = app
        .scroll_chat_into_view
        .as_ref()
        .and_then(|target| chats.iter().position(|chat| chat.id == *target));
    if let Some(target_row) = target_row {
        let id = ui.make_persistent_id(egui::IdSalt::new("locked-chats"));
        let current = egui::scroll_area::State::load(ui.ctx(), id)
            .unwrap_or_default()
            .offset
            .y;
        let offset = row_scroll_offset(
            current,
            ui.available_height(),
            target_row,
            theme::ROW_HEIGHT,
            ui.spacing().item_spacing.y,
        );
        scroll_area = scroll_area.vertical_scroll_offset(offset);
        app.scroll_chat_into_view = None;
    }
    let output = scroll_area.show_rows(ui, theme::ROW_HEIGHT, chats.len(), |ui, range| {
        for chat in &chats[range] {
            ui.push_id(("chat", &chat.id), |ui| row(app, ui, chat));
        }
    });
    ui.ctx()
        .data_mut(|data| data.insert_temp(active_scroll_id(), (output.id, output.content_size.y)));
}

/// Returns the smallest offset that fully reveals a fixed-height row.
pub(super) fn row_scroll_offset(
    current: f32,
    viewport_height: f32,
    row: usize,
    row_height: f32,
    spacing: f32,
) -> f32 {
    let top = row as f32 * (row_height + spacing);
    let bottom = top + row_height;
    if top < current {
        top
    } else if bottom > current + viewport_height {
        (bottom - viewport_height).max(0.0)
    } else {
        current
    }
}

/// Search results grouped into chats, messages, and contacts.
pub(super) fn results(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let chats: Vec<Chat> = app.visible_chats().into_iter().cloned().collect();
    let hits: Vec<Message> = app.search_hits.clone();
    let contacts: Vec<Contact> = app.matching_contacts().into_iter().cloned().collect();
    let needle = crate::util::search_key(app.search.trim());
    let offer_self = !needle.is_empty()
        && app.offers_self(&needle)
        && !chats
            .iter()
            .any(|chat| app.me.as_deref() == Some(chat.id.as_str()));
    if chats.is_empty() && hits.is_empty() && contacts.is_empty() && !offer_self {
        widgets::empty_state(
            ui,
            &palette,
            Icon::Search,
            "No results",
            "Try another name, number, or message text.",
        );
        return;
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    let output = egui::ScrollArea::vertical()
        .id_salt("search-results")
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            if !chats.is_empty() {
                section(ui, &palette, "Chats");
                for chat in &chats {
                    let reveal = ui.is_enabled()
                        && app.scroll_chat_into_view.as_deref() == Some(chat.id.as_str());
                    // A letter matches most chats. Laying every one of them
                    // out makes the whole window slow while the search is
                    // open, so a row nothing would show keeps its height and
                    // nothing else. The row reached with the arrows is always
                    // laid out, so it can ask to be scrolled to.
                    if !reveal && offscreen(ui, theme::ROW_HEIGHT) {
                        // Out of the layout, like the virtualized chat list,
                        // but still announced: a screen reader keeps reading
                        // the results as it does everywhere else.
                        let title = app.chat_title(chat);
                        ui.push_id(("chat", &chat.id), |ui| {
                            let (_, placed) = ui.allocate_exact_size(
                                vec2(ui.available_width(), theme::ROW_HEIGHT),
                                Sense::click(),
                            );
                            placed.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::SelectableLabel,
                                    ui.is_enabled(),
                                    unread_announcement(&title, chat),
                                )
                            });
                            // A screen reader can activate the node: open the
                            // chat as a click on a drawn row does.
                            if placed.clicked() {
                                app.actions.push(Action::OpenChat(chat.id.clone()));
                            }
                        });
                        continue;
                    }
                    let response = ui
                        .push_id(("chat", &chat.id), |ui| row(app, ui, chat))
                        .inner;
                    if reveal {
                        response.scroll_to_me(None);
                        app.scroll_chat_into_view = None;
                    }
                }
            }
            if !hits.is_empty() {
                section(ui, &palette, "Messages");
                for hit in &hits {
                    ui.push_id(("hit", &hit.chat, &hit.id), |ui| hit_row(app, ui, hit));
                }
            }
            if !contacts.is_empty() || offer_self {
                section(ui, &palette, "Contacts");
                if offer_self {
                    ui.push_id("self", |ui| self_row(app, ui));
                }
                for contact in &contacts {
                    ui.push_id(("contact", &contact.id), |ui| {
                        contact_row(app, ui, contact, false)
                    });
                }
            }
            ui.add_space(8.0);
        });
    ui.ctx()
        .data_mut(|data| data.insert_temp(active_scroll_id(), (output.id, output.content_size.y)));
}

/// Whether a row of `height` about to be laid out at the cursor lies
/// entirely outside the viewport.
pub(super) fn offscreen(ui: &egui::Ui, height: f32) -> bool {
    let clip = ui.clip_rect();
    let top = ui.cursor().min.y;
    top + height <= clip.top() || top >= clip.bottom()
}

pub(super) fn section(ui: &mut egui::Ui, palette: &Palette, label: &str) {
    ui.add_space(10.0);
    Frame::new()
        .inner_margin(Margin {
            left: 14,
            right: 14,
            top: 0,
            bottom: 10,
        })
        .show(ui, |ui| {
            theme::text(ui, label, theme::semibold(12.5), palette.accent);
        });
}

/// A message search result. Clicking it opens the chat at that message.
pub(super) fn hit_row(app: &mut App, ui: &mut egui::Ui, hit: &Message) {
    let palette = app.palette;
    let title = match app.chat(&hit.chat) {
        Some(chat) => app.chat_title(&chat.clone()),
        None => app.display_name_or(&hit.chat, None),
    };
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), theme::ROW_HEIGHT),
        Sense::click(),
    );
    theme::reveal_focus(&response);
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            widgets::row_highlight(ui, &palette, rect, palette.surface_hover);
        }
        let avatar_rect =
            Rect::from_center_size(pos2(rect.left() + 38.0, rect.center().y), Vec2::splat(48.0));
        let picture = app.avatar(&hit.chat);
        widgets::paint_avatar(
            ui,
            &palette,
            avatar_rect,
            &title,
            &hit.chat,
            picture.as_deref(),
        );
        let left = rect.left() + 76.0;
        let right = rect.right() - 16.0;
        let stamp_galley = ui.painter().layout_no_wrap(
            crate::util::chat_stamp(app.locale, hit.timestamp),
            theme::regular(11.5),
            palette.dim,
        );
        let name_top = rect.top() + 14.0;
        ui.painter().galley(
            pos2(right - stamp_galley.size().x, name_top + 1.0),
            stamp_galley.clone(),
            palette.dim,
        );
        let name_width = (right - stamp_galley.size().x - 8.0 - left).max(0.0);
        let name = widgets::line(ui, &title, theme::medium(14.5), palette.text, name_width, 1);
        name.paint(ui, pos2(left, name_top), palette.text);
        // Show the sender for group messages.
        let line_y = rect.top() + 38.0;
        let mut x = left;
        if hit.from_me {
            let who = widgets::line(
                ui,
                "You: ",
                theme::regular(13.0),
                palette.dim,
                (right - x) * 0.5,
                1,
            );
            who.paint(ui, pos2(x, line_y), palette.dim);
            x += who.size().x;
        } else if crate::model::ChatKind::from_id(&hit.chat) == crate::model::ChatKind::Group {
            let sender = app.display_name_or(&hit.sender, hit.sender_name.as_deref());
            let first = app.short_name(&hit.sender, &sender);
            let who = widgets::line(
                ui,
                &format!("{first}: "),
                theme::regular(13.0),
                palette.dim,
                (right - x) * 0.5,
                1,
            );
            who.paint(ui, pos2(x, line_y), palette.dim);
            x += who.size().x;
        }
        let words = widgets::line(
            ui,
            &app.preview_line(&hit.summary_in(app.locale), hit),
            theme::regular(13.0),
            palette.dim,
            (right - x).max(0.0),
            1,
        );
        words.paint(ui, pos2(x, line_y), palette.dim);
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        app.actions.push(Action::OpenMessage {
            chat: hit.chat.clone(),
            message: hit.id.clone(),
        });
    }
}

/// A contact without a chat. Clicking starts one.
pub(super) fn contact_row(app: &mut App, ui: &mut egui::Ui, contact: &Contact, selected: bool) {
    let name = app.display_name(&contact.id);
    let detail = crate::model::phone_of(&contact.id).map(crate::util::phone);
    if person_row(app, ui, &contact.id, &name, detail.as_deref(), selected).clicked() {
        app.actions.push(Action::StartChat {
            id: contact.id.clone(),
            name,
            dismiss_dialog: true,
        });
    }
}

/// Offers the chat with ourselves, as "Name (You)" over "Message yourself".
pub(super) fn self_row(app: &mut App, ui: &mut egui::Ui) {
    let Some(me) = app.me.clone() else {
        return;
    };
    let name = app.self_title();
    let detail = crate::i18n::gettext(app.locale, "Message yourself");
    if person_row(app, ui, &me, &name, Some(detail.as_ref()), false).clicked() {
        app.actions.push(Action::MessageYourself);
    }
}

/// The contact whose row New chat last scrolled into view as its first match.
pub(super) fn revealed_row_id() -> egui::Id {
    egui::Id::new("person-row-revealed")
}

pub(super) fn person_row(
    app: &mut App,
    ui: &mut egui::Ui,
    id: &str,
    name: &str,
    detail: Option<&str>,
    selected: bool,
) -> egui::Response {
    let palette = app.palette;
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), theme::ROW_HEIGHT),
        Sense::click(),
    );
    theme::reveal_focus(&response);
    // The highlighted row is scrolled into view once each time it changes, so
    // Enter never opens a chat the list has scrolled past. Scrolling again
    // every frame would fight the reader.
    let revealed = revealed_row_id();
    if selected {
        if ui
            .ctx()
            .data(|data| data.get_temp::<String>(revealed))
            .as_deref()
            != Some(id)
        {
            response.scroll_to_me(Some(egui::Align::Center));
            ui.ctx()
                .data_mut(|data| data.insert_temp(revealed, id.to_owned()));
        }
    } else if ui
        .ctx()
        .data(|data| data.get_temp::<String>(revealed))
        .as_deref()
        == Some(id)
    {
        ui.ctx().data_mut(|data| data.remove::<String>(revealed));
    }
    if ui.is_rect_visible(rect) {
        if selected {
            widgets::row_highlight(ui, &palette, rect, palette.surface_active);
        } else if response.hovered() {
            widgets::row_highlight(ui, &palette, rect, palette.surface_hover);
        }
        let avatar_rect =
            Rect::from_center_size(pos2(rect.left() + 38.0, rect.center().y), Vec2::splat(48.0));
        let picture = app.avatar(id);
        widgets::paint_avatar(ui, &palette, avatar_rect, name, id, picture.as_deref());
        let left = rect.left() + 76.0;
        let name_line = widgets::line(
            ui,
            name,
            theme::medium(14.5),
            palette.text,
            rect.right() - 14.0 - left,
            1,
        );
        name_line.paint(ui, pos2(left, rect.top() + 14.0), palette.text);
        if let Some(detail) = detail {
            let phone_line = widgets::line(
                ui,
                detail,
                theme::regular(13.0),
                palette.dim,
                rect.right() - 14.0 - left,
                1,
            );
            phone_line.paint(ui, pos2(left, rect.top() + 38.0), palette.dim);
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn preview_label_icon(summary: &str) -> Option<(Icon, bool)> {
    const LABELS: &[(&str, Icon, bool)] = &[
        ("View once voice message", Icon::ViewOnce, false),
        ("View once video", Icon::ViewOnce, false),
        ("View once photo", Icon::ViewOnce, false),
        ("View once audio", Icon::ViewOnce, false),
        ("View once message", Icon::ViewOnce, false),
        ("Live location ended", Icon::MapPin, false),
        ("Live location", Icon::MapPin, false),
        ("Missed voice call", Icon::PhoneMissed, true),
        ("Missed video call", Icon::VideoOff, true),
        ("Voice message", Icon::Mic, false),
        ("Video message", Icon::Video, false),
        ("Sticker pack", Icon::Sticker, false),
        ("Voice call", Icon::Phone, false),
        ("Video call", Icon::Video, false),
        ("This message was deleted", Icon::Ban, false),
        ("Photo", Icon::Image, false),
        ("Video", Icon::Video, false),
        ("GIF", Icon::Gif, false),
        ("Audio", Icon::Music, false),
        ("Document", Icon::FileText, false),
        ("Sticker", Icon::Sticker, false),
        ("Location", Icon::MapPin, false),
        ("Contact", Icon::Contact, false),
        ("Poll", Icon::ListChecks, false),
    ];
    LABELS.iter().find_map(|&(label, icon, missed)| {
        summary
            .strip_prefix(label)
            .filter(|rest| rest.is_empty() || rest.starts_with(": ") || rest.starts_with(" ("))
            .map(|_| (icon, missed))
    })
}

mod rows;
use rows::*;
pub(super) use rows::compact_list;
pub use rows::{compact_chat_id, compact_width, preview_id};

#[cfg(test)]
mod tests;
