use super::*;

pub fn wallpaper_show(app: &mut App, ui: &mut egui::Ui) {
    crate::ui::banner(app, ui);
    let palette = app.palette;
    let body_height = ui.available_height().max(0.0);
    ui.with_layout(
        Layout::left_to_right(Align::Min).with_main_align(Align::Min),
        |ui| {
            const HEADER_HEIGHT: f32 = 52.0;
            const MIN_PREVIEW_WIDTH: f32 = 180.0;
            let total_width = ui.available_width();
            let left_width = (total_width * 0.42)
                .clamp(220.0, 520.0)
                .min((total_width - MIN_PREVIEW_WIDTH).max(0.0));
            let palette_width = (left_width - 40.0).max(0.0);
            let preview_width = (total_width - left_width).max(0.0);
            ui.allocate_ui_with_layout(
                vec2(left_width, body_height),
                Layout::top_down(Align::Min).with_main_align(Align::Min),
                |ui| {
                    let section = ui.max_rect();
                    let header = Rect::from_min_size(
                        section.left_top(),
                        vec2(left_width, HEADER_HEIGHT),
                    );
                    ui.painter().rect_filled(header, 0.0, palette.panel);
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(header)
                            .layout(
                                Layout::left_to_right(Align::Center)
                                    .with_main_align(Align::Min),
                            ),
                        |ui| {
                            ui.add_space(24.0);
                            if theme::icon_button(
                                ui,
                                Icon::ArrowLeft,
                                20.0,
                                palette.secondary,
                                palette.text,
                                "Back to settings",
                            )
                            .clicked()
                            {
                                app.actions.push(Action::Open(Page::Settings));
                            }
                            theme::text(ui, "Set chat wallpaper", theme::bold(18.0), palette.text);
                        },
                    );

                    let palette_rect = Rect::from_min_size(
                        pos2(section.left() + 20.0, header.bottom() + 20.0),
                        vec2(palette_width, (body_height - HEADER_HEIGHT - 20.0).max(0.0)),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(palette_rect)
                            .layout(Layout::top_down(Align::Min).with_main_align(Align::Min)),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("wallpaper-palette")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.allocate_ui_with_layout(
                                        vec2(palette_width, 28.0),
                                        Layout::top_down(Align::Center),
                                        |ui| {
                                            let mut doodles = app.settings.show_wallpaper;
                                            let checkbox = ui.checkbox(
                                                &mut doodles,
                                                crate::i18n::gettext(app.locale, "Add doodles"),
                                            );
                                            checkbox.on_hover_text(crate::i18n::gettext(
                                                app.locale,
                                                "Show the default doodles over the selected colour.",
                                            ));
                                            if doodles != app.settings.show_wallpaper {
                                                app.actions.push(Action::SetWallpaperDoodles(doodles));
                                            }
                                        },
                                    );
                                    ui.add_space(12.0);
                                    image_buttons(app, ui, palette_width);
                                    ui.add_space(18.0);
                                    let button_width = 80.0;
                                    let item_spacing = ui.spacing().item_spacing.x;
                                    let columns = ((palette_width + item_spacing)
                                        / (button_width + item_spacing))
                                        .floor()
                                        .max(1.0)
                                        as usize;
                                    let grid_width = button_width * columns as f32
                                        + item_spacing * columns.saturating_sub(1) as f32;
                                    ui.horizontal(|ui| {
                                        ui.add_space((palette_width - grid_width).max(0.0) / 2.0);
                                        ui.horizontal_wrapped(|ui| {
                                            let selected =
                                                app.settings.wallpaper_color_for(palette.dark);
                                            for color in WallpaperColor::choices(palette.dark) {
                                                if wallpaper_color_button(
                                                    ui,
                                                    &palette,
                                                    app.locale,
                                                    *color,
                                                    selected,
                                                ) {
                                                    app.actions.push(Action::SetWallpaperColor(*color));
                                                }
                                            }
                                        });
                                    });
                                });
                        },
                    );
                },
            );
            let divider_x = ui.cursor().left();
            let divider_top = ui.cursor().top();
            ui.allocate_ui_with_layout(
                vec2(preview_width, body_height),
                Layout::top_down(Align::Min).with_main_align(Align::Min),
                |ui| {
                    let section = ui.max_rect();
                    let header = Rect::from_min_size(
                        section.left_top(),
                        vec2(preview_width, HEADER_HEIGHT),
                    );
                    ui.painter().rect_filled(header, 0.0, palette.panel);
                    ui.painter().text(
                        header.center(),
                        egui::Align2::CENTER_CENTER,
                        "Wallpaper preview",
                        theme::bold(18.0),
                        palette.text,
                    );
                    let preview = Rect::from_min_size(
                        header.left_bottom(),
                        vec2(preview_width, (body_height - HEADER_HEIGHT).max(0.0)),
                    );
                    // The same look the chat draws, image and theme colour included.
                    wallpaper::paint_rect(ui, preview, &app.wallpaper());
                },
            );
            ui.painter().line_segment(
                [
                    pos2(divider_x, divider_top),
                    pos2(divider_x, divider_top + body_height),
                ],
                Stroke::new(1.0, palette.outline),
            );
        },
    );
}

/// "Choose image…", and "Remove image" while one is set, centred over the
/// colours. An image replaces the colour and doodles in the chat.
pub(super) fn image_buttons(app: &mut App, ui: &mut egui::Ui, width: f32) {
    let palette = app.palette;
    let choose = crate::i18n::gettext(app.locale, "Choose image…");
    let remove = crate::i18n::gettext(app.locale, "Remove image");
    let has_image = app.account().settings.wallpaper_image.is_some();
    let spacing = ui.spacing().item_spacing.x;
    let mut row_width = theme::soft_button_width(ui, &choose, true);
    if has_image {
        row_width += spacing + theme::soft_button_width(ui, &remove, true);
    }
    ui.allocate_ui_with_layout(
        vec2(width, 32.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(((width - row_width) / 2.0).max(0.0));
            if theme::soft_button(ui, &palette, Some(Icon::Image), &choose, false).clicked() {
                app.actions.push(Action::PickWallpaperImage);
            }
            if has_image
                && theme::soft_button(ui, &palette, Some(Icon::Trash), &remove, false).clicked()
            {
                app.actions.push(Action::RemoveWallpaperImage);
            }
        },
    );
}

/// A wallpaper colour's name in the interface language.
pub(super) fn wallpaper_label(locale: Locale, color: WallpaperColor) -> String {
    match color {
        WallpaperColor::Theme => {
            crate::i18n::pgettext(locale, "wallpaper colour", "Theme").into_owned()
        }
        color => color.label().to_owned(),
    }
}

pub(super) fn wallpaper_color_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    color: WallpaperColor,
    selected: WallpaperColor,
) -> bool {
    let fill = color.color32(palette);
    let label = wallpaper_label(locale, color);
    // Theme follows the palette, so its swatch names itself.
    let text = if color == WallpaperColor::Theme {
        egui::RichText::new(label.as_str())
            .font(theme::medium(13.0))
            .color(palette.text)
    } else {
        egui::RichText::new(" ")
    };
    let button = egui::Button::new(text)
        .min_size(Vec2::splat(80.0))
        .fill(fill)
        .stroke(if color == selected {
            Stroke::new(4.0, fill.gamma_multiply(0.5))
        } else if color == WallpaperColor::Theme {
            // Otherwise the swatch vanishes into a panel of the same colour.
            Stroke::new(1.0, palette.outline)
        } else {
            Stroke::NONE
        })
        .corner_radius(CornerRadius::ZERO);
    let response = ui.add(button).on_hover_text(label.as_str());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled(),
            color == selected,
            label.as_str(),
        )
    });
    response.clicked()
}

/// The space this account's media cache takes, split by kind, with the
/// button that empties it.
pub(super) fn storage_usage(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let locale = app.locale;
    let stats = app.storage_stats.unwrap_or_default();
    let measured = app.storage_stats.is_some();
    let total = stats.bytes_total();
    ui.horizontal(|ui| {
        theme::text(
            ui,
            crate::i18n::gettext(locale, "Storage used"),
            theme::medium(14.0),
            palette.text,
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clearing = app.storage_clearing;
            let label = crate::i18n::gettext(locale, "Clear…");
            let clear = ui
                .add_enabled_ui(measured && total > 0 && !clearing, |ui| {
                    theme::soft_button(ui, &palette, Some(Icon::Trash), &label, false)
                })
                .inner;
            if clear.clicked() {
                let id = app.account().id.clone();
                app.actions
                    .push(Action::ShowDialog(Dialog::ConfirmClearMediaCache(id)));
            }
            // A reading that never arrived shows no size rather than zero.
            if measured {
                theme::text(
                    ui,
                    crate::util::bytes(total),
                    theme::semibold(14.0),
                    palette.text,
                );
            }
        });
    });
    ui.add_space(2.0);
    // Each number has a cache of its own: say whose this is.
    let account = app.account().display_label(locale);
    let hint = widgets::line(
        ui,
        &crate::i18n::gettext(
            locale,
            "Photos, videos, stickers and files {account} downloaded to this computer. Clearing them keeps your messages; attachments download again when you open them.",
        )
        .replace("{account}", &account),
        theme::regular(12.5),
        palette.secondary,
        ui.available_width(),
        usize::MAX,
    );
    let (rect, _) = ui.allocate_exact_size(hint.size(), Sense::hover());
    if ui.is_rect_visible(rect) {
        hint.paint(ui, rect.min, palette.secondary);
    }
    if !measured {
        return;
    }
    ui.add_space(10.0);
    // Other only shows when there is something in it.
    for (label, count, bytes, always) in [
        (
            crate::i18n::gettext(locale, "Images"),
            stats.images,
            stats.image_bytes,
            true,
        ),
        (
            crate::i18n::gettext(locale, "Videos and GIFs"),
            stats.videos,
            stats.video_bytes,
            true,
        ),
        (
            crate::i18n::gettext(locale, "Stickers"),
            stats.stickers,
            stats.sticker_bytes,
            true,
        ),
        (
            crate::i18n::gettext(locale, "Other"),
            stats.other,
            stats.other_bytes,
            false,
        ),
    ] {
        if always || count > 0 {
            storage_bar_row(ui, &palette, &label, count, bytes, total);
        }
    }
}

/// One labelled bar: the kind, how many files and how much they weigh, and
/// the share of the total they take.
pub(super) fn storage_bar_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    count: u64,
    bytes: u64,
    total: u64,
) {
    ui.horizontal(|ui| {
        theme::text(ui, label, theme::medium(14.0), palette.text);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            theme::text(
                ui,
                format!("{count} · {}", crate::util::bytes(bytes)),
                theme::regular(12.5),
                palette.secondary,
            );
        });
    });
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, rect.height() / 2.0, palette.outline);
        let width = crate::model::StorageStats::bar_width(bytes, total, rect.width());
        if width > 0.5 {
            ui.painter().rect_filled(
                Rect::from_min_size(rect.min, vec2(width, rect.height())),
                rect.height() / 2.0,
                palette.accent,
            );
        }
    }
    ui.add_space(8.0);
}
