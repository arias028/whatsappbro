use super::*;

pub(super) fn gif_tab(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    // Ask for a key when none is set or GIPHY rejects it.
    let bad_key = app.gif_error.as_ref().is_some_and(|error| error.bad_key);
    if app.settings.effective_giphy_key().is_none() || bad_key {
        ui.add_space(8.0);
        if let Some(error) = app.gif_error.as_ref().filter(|error| error.bad_key) {
            theme::paragraph(ui, &error.message, theme::regular(13.0), palette.danger);
            ui.add_space(6.0);
        }
        theme::paragraph(
            ui,
            if bad_key {
                "This GIPHY API key was rejected. Create a free key at developers.giphy.com and paste it here. It is saved in your settings."
            } else {
                "GIF search needs a GIPHY API key. Create a free key at developers.giphy.com and paste it here. It is saved in your settings."
            },
            theme::regular(13.0),
            palette.text,
        );
        ui.add_space(6.0);
        if theme::link(
            ui,
            "developers.giphy.com",
            theme::medium(13.0),
            palette.link,
        )
        .clicked()
        {
            app.actions
                .push(Action::OpenUrl("https://developers.giphy.com/".to_owned()));
        }
        ui.add_space(6.0);
        let field = Frame::new()
            .fill(palette.surface)
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut app.settings.giphy_key)
                        .hint_text(
                            egui::RichText::new("GIPHY API key")
                                .color(palette.dim)
                                .font(theme::regular(13.5)),
                        )
                        .font(theme::regular(13.5))
                        .text_color(palette.text)
                        .frame(Frame::NONE)
                        .desired_width(f32::INFINITY),
                );
                if response.changed() {
                    app.actions.push(Action::SettingsChanged);
                }
                if response.lost_focus()
                    && !app.settings.giphy_key.trim().is_empty()
                    && app.gif_results.is_empty()
                {
                    app.actions.push(Action::SearchGifs(app.gif_query.clone()));
                }
                response
            });
        theme::focus_outline(
            ui,
            field.inner.id,
            field.response.rect,
            f32::from(theme::RADIUS),
        );
        if app.gif_results.is_empty() {
            return;
        }
    }
    let mut query = app.picker_search.clone();
    let submit = ui.memory(|memory| memory.has_focus(egui::Id::new("gif-search")))
        && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
    let search_hint = gettext(app.locale, "Search GIFs via GIPHY");
    search_box(ui, palette, "gif-search", &mut query, &search_hint);
    if query != app.picker_search {
        app.picker_search = query.clone();
    }
    if submit && (query.trim() != app.gif_query.trim() || app.gif_error.is_some()) {
        if query.trim() == app.gif_query.trim() && app.gif_next_offset.is_some() {
            app.actions.push(Action::MoreGifs);
        } else {
            app.actions.push(Action::SearchGifs(query));
        }
    }
    if app.gif_pending {
        ui.horizontal(|ui| {
            theme::spinner(ui, 16.0, palette.accent);
            theme::text(
                ui,
                gettext(app.locale, "Searching…"),
                theme::regular(12.5),
                palette.secondary,
            );
        });
    } else if let Some(error) = app.gif_error.as_ref().filter(|error| !error.bad_key) {
        theme::paragraph(ui, &error.message, theme::regular(13.0), palette.danger);
    }
    let results = app.gif_results.clone();
    let columns = 3;
    let gap = 6.0;
    let tile_width = (ui.available_width() - gap * (columns as f32 - 1.0)) / columns as f32;
    let mut picked = None;
    egui::ScrollArea::vertical()
        .id_salt("gif-grid")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            for row in results.chunks(columns) {
                ui.horizontal(|ui| {
                    for gif in row {
                        let ratio =
                            (gif.height.max(1) as f32 / gif.width.max(1) as f32).clamp(0.5, 1.4);
                        let size = vec2(tile_width, (tile_width * ratio).min(150.0));
                        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                        if ui.is_rect_visible(rect) {
                            ui.painter().rect_filled(rect, 6.0, palette.surface);
                            if !app.gif_pending
                                && gif.animated.is_none()
                                && !app.gif_requested.contains(&gif.id)
                                && let Some((url, extension)) = &gif.animated_source
                            {
                                app.actions.push(Action::FetchGifAnimation {
                                    id: gif.id.clone(),
                                    url: url.clone(),
                                    extension: extension.clone(),
                                });
                            }
                            // Visible tiles play; the animation player pauses
                            // tiles that are off screen. The still stays
                            // underneath while a preview decodes or fails.
                            let playing = gif.animated.as_ref().and_then(|path| {
                                match crate::animation::frame_with_cache(
                                    ui,
                                    path,
                                    rect,
                                    true,
                                    gif_animations(),
                                ) {
                                    crate::animation::Frame::Ready(texture) => Some(texture),
                                    _ => None,
                                }
                            });
                            if let Some(texture) = playing {
                                egui::Image::from_texture(egui::load::SizedTexture::new(
                                    texture.id(),
                                    texture.size_vec2(),
                                ))
                                .fit_to_exact_size(size)
                                .corner_radius(6.0)
                                .paint_at(ui, rect);
                            } else if let Some(still) = &gif.still {
                                widgets::file_image(ui, still)
                                    .fit_to_exact_size(size)
                                    .corner_radius(6.0)
                                    .paint_at(ui, rect);
                            }
                            if response.hovered() {
                                ui.painter().rect_stroke(
                                    rect,
                                    6.0,
                                    Stroke::new(2.0, palette.accent),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        }
                        if response
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            picked = Some(gif.clone());
                        }
                    }
                });
            }
            if !app.gif_pending && app.gif_next_offset.is_some() {
                let label = if app.gif_error.is_some() {
                    gettext(app.locale, "Retry")
                } else {
                    gettext(app.locale, "Load more")
                };
                if theme::soft_button(ui, palette, None, &label, false).clicked() {
                    app.actions.push(Action::MoreGifs);
                }
            }
            if results.is_empty() && !app.gif_pending && app.gif_error.is_none() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    theme::text(
                        ui,
                        gettext(app.locale, "Search for a GIF or browse trending results."),
                        theme::regular(13.0),
                        palette.secondary,
                    );
                });
            }
        });
    if let Some(gif) = picked {
        app.actions.push(Action::SendGif(gif));
    }
}

// --- stickers -----------------------------------------------------------

/// Side of one tab in the sticker tab strip.
const SHELF_TAB: f32 = 34.0;

/// What a click or the right-click menu asked of a sticker tile.
#[derive(Default)]
pub(super) struct StickerChoices {
    send: Option<PathBuf>,
    save: Option<PathBuf>,
    forget: Option<PathBuf>,
    /// Taking a sticker out of Recent.
    unrecent: Option<PathBuf>,
    /// Filing a sticker into a local pack, or taking it out of one.
    pack: Option<(PathBuf, PathBuf, bool)>,
}

/// The tab strip: Recent, Favorites, and Received, then every pack and the
/// page for adding stickers.
pub(super) fn shelf_entries(packs: &[StickerPack]) -> Vec<StickerShelf> {
    let mut shelves = vec![
        StickerShelf::Recent,
        StickerShelf::Favorites,
        StickerShelf::Received,
    ];
    shelves.extend(
        packs
            .iter()
            .map(|pack| StickerShelf::Pack(pack.dir.clone())),
    );
    shelves.push(StickerShelf::Add);
    shelves
}

/// Where a shelf's tab was drawn, so interaction tests and the tour can click it.
pub fn shelf_tab_id(shelf: &StickerShelf) -> egui::Id {
    egui::Id::new(("sticker-shelf-tab", shelf))
}

/// The row of tabs under the search field. Packs show their first sticker.
pub(super) fn shelf_strip(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    let current = app.sticker_shelf.clone();
    let locale = app.locale;
    let shelves = shelf_entries(&app.sticker_packs);
    let mut picked = None;
    egui::ScrollArea::horizontal()
        .id_salt("sticker-shelves")
        .auto_shrink([false, true])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for shelf in shelves {
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::splat(SHELF_TAB), Sense::click());
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(shelf_tab_id(&shelf), rect));
                    let pack = match &shelf {
                        StickerShelf::Pack(dir) => {
                            app.sticker_packs.iter().find(|pack| pack.dir == *dir)
                        }
                        _ => None,
                    };
                    let selected = shelf == current;
                    if ui.is_rect_visible(rect) {
                        if selected {
                            ui.painter().rect_filled(
                                rect.shrink(1.0),
                                6.0,
                                palette.accent.gamma_multiply(0.22),
                            );
                        } else if response.hovered() {
                            ui.painter()
                                .rect_filled(rect.shrink(1.0), 6.0, palette.surface_hover);
                        }
                        let icon = match &shelf {
                            StickerShelf::Recent => Some(Icon::Clock),
                            StickerShelf::Favorites => Some(Icon::Star),
                            StickerShelf::Received => Some(Icon::MessageCircle),
                            StickerShelf::Add => Some(Icon::Plus),
                            StickerShelf::Pack(_) => None,
                        };
                        let color = if selected {
                            palette.text
                        } else {
                            palette.secondary
                        };
                        match (icon, pack.and_then(|pack| pack.stickers.first())) {
                            (Some(icon), _) => theme::paint_icon(ui, icon, rect, 17.0, color),
                            (None, Some(cover)) => sticker_picture(ui, cover, rect.shrink(5.0)),
                            (None, None) => theme::paint_icon(ui, Icon::Sticker, rect, 17.0, color),
                        }
                        if selected {
                            ui.painter().hline(
                                rect.x_range().shrink(6.0),
                                rect.bottom() - 2.0,
                                Stroke::new(2.0, palette.accent),
                            );
                        }
                    }
                    let tip = match (&shelf, pack) {
                        (StickerShelf::Recent, _) => gettext(locale, "Recent"),
                        (StickerShelf::Favorites, _) => gettext(locale, "Favorites"),
                        (StickerShelf::Received, _) => gettext(locale, "Received"),
                        (StickerShelf::Add, _) => gettext(locale, "Add stickers"),
                        (StickerShelf::Pack(_), Some(pack)) => pack.name.clone().into(),
                        (StickerShelf::Pack(_), None) => "".into(),
                    };
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(tip.as_ref())
                        .clicked()
                    {
                        picked = Some(shelf);
                    }
                }
            });
        });
    if let Some(shelf) = picked {
        app.sticker_search.clear();
        app.actions.push(Action::SelectStickerShelf(shelf));
    }
}

/// A short centered note in place of an empty grid.
pub(super) fn shelf_hint(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        theme::paragraph(ui, text, theme::regular(13.0), palette.secondary);
    });
}

pub(super) fn sticker_tab(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    let locale = app.locale;
    search_box(
        ui,
        palette,
        "sticker-search",
        &mut app.sticker_search,
        &gettext(locale, "Search by emoji, word, or pack"),
    );
    shelf_strip(app, ui, palette);
    ui.add_space(2.0);
    let query = app.sticker_search.trim().to_owned();
    let shelf = app.sticker_shelf.clone();
    if query.is_empty() && shelf == StickerShelf::Add {
        add_page(app, ui, palette);
        return;
    }
    let local: Vec<StickerPack> = app
        .sticker_packs
        .iter()
        .filter(|pack| pack.local)
        .cloned()
        .collect();
    let stickers_dir = (**app).dirs.saved_sticker_dir();
    let grid = GridContext {
        locale,
        animate: app.window_focused,
        local: &local,
        stickers_dir: &stickers_dir,
    };
    let mut choices = StickerChoices::default();
    let mut delete_pack = None;
    let mut share_pack = None;
    if !query.is_empty() {
        let found = crate::sticker_search::search(
            &crate::sticker_search::Library {
                recent: &app.stickers,
                favorites: &app.stickers_saved,
                packs: &app.sticker_packs,
                received: &app.stickers_received,
                emojis: &app.sticker_emojis,
            },
            &query,
        );
        if found.is_empty() {
            shelf_hint(
                ui,
                palette,
                &gettext(locale, "No stickers match your search."),
            );
        } else {
            egui::ScrollArea::vertical()
                .id_salt("sticker-results")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    sticker_grid(ui, palette, &found, Shelf::Pack, &grid, &mut choices);
                });
        }
    } else {
        match &shelf {
            StickerShelf::Recent if app.stickers.is_empty() => {
                let text = if app.stickers_pending {
                    gettext(locale, "Loading your stickers…")
                } else {
                    gettext(locale, "Stickers you send appear here.")
                };
                shelf_hint(ui, palette, &text);
            }
            StickerShelf::Favorites if app.stickers_saved.is_empty() => shelf_hint(
                ui,
                palette,
                &gettext(
                    locale,
                    "Right-click any sticker to add it to your favorites. They stay in sync with your phone.",
                ),
            ),
            StickerShelf::Received if app.stickers_received.is_empty() => shelf_hint(
                ui,
                palette,
                &gettext(locale, "Stickers people send you appear here."),
            ),
            StickerShelf::Pack(_) => {
                let Some(pack) = app.selected_pack().cloned() else {
                    return;
                };
                ui.horizontal(|ui| {
                    theme::text(ui, &pack.name, theme::semibold(13.0), palette.text);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let remove = theme::icon_button(
                            ui,
                            Icon::Trash,
                            15.0,
                            palette.dim,
                            palette.danger,
                            &gettext(locale, "Remove this pack"),
                        );
                        ui.ctx()
                            .data_mut(|data| data.insert_temp(remove_pack_id(), remove.rect));
                        if remove.clicked() {
                            delete_pack = Some((pack.name.clone(), pack.dir.clone()));
                        }
                        if !pack.stickers.is_empty()
                            && theme::icon_button(
                                ui,
                                Icon::Forward,
                                15.0,
                                palette.dim,
                                palette.text,
                                &gettext(locale, "Send this pack to the chat"),
                            )
                            .clicked()
                        {
                            share_pack = Some(pack.dir.clone());
                        }
                    });
                });
                if pack.stickers.is_empty() {
                    shelf_hint(
                        ui,
                        palette,
                        &gettext(
                            locale,
                            "Nothing here yet. Right-click any sticker to add it to this pack.",
                        ),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt(("sticker-pack", &pack.dir))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            sticker_grid(
                                ui,
                                palette,
                                &pack.stickers,
                                Shelf::Pack,
                                &grid,
                                &mut choices,
                            );
                        });
                }
            }
            StickerShelf::Recent | StickerShelf::Favorites | StickerShelf::Received => {
                let (stickers, kind) = match shelf {
                    StickerShelf::Recent => (&app.stickers, Shelf::Recent),
                    StickerShelf::Favorites => (&app.stickers_saved, Shelf::Favorites),
                    _ => (&app.stickers_received, Shelf::Pack),
                };
                egui::ScrollArea::vertical()
                    .id_salt(("sticker-shelf", &shelf))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        sticker_grid(ui, palette, stickers, kind, &grid, &mut choices);
                    });
            }
            StickerShelf::Add => {}
        }
    }
    if let Some(path) = choices.send {
        app.actions.push(Action::SendSticker(path));
    }
    if let Some(path) = choices.save {
        app.actions.push(Action::SaveSticker(path));
    }
    if let Some(path) = choices.forget {
        app.actions.push(Action::ForgetSticker(path));
    }
    if let Some(path) = choices.unrecent {
        app.actions.push(Action::RemoveRecentSticker(path));
    }
    if let Some((pack, sticker, member)) = choices.pack {
        app.actions.push(Action::SetStickerPack {
            pack,
            sticker,
            member,
        });
    }
    if let Some((name, dir)) = delete_pack {
        app.actions
            .push(Action::ShowDialog(Dialog::ConfirmRemoveStickerPack {
                name,
                dir,
            }));
    }
    if let Some(dir) = share_pack {
        app.actions.push(Action::ShareStickerPack(dir));
    }
}

/// The page behind the strip's plus: import packs, start a pack, or make a
/// sticker from a picture.
pub(super) fn add_page(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    let locale = app.locale;
    egui::ScrollArea::vertical()
        .id_salt("sticker-add")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(4.0);
            theme::text(
                ui,
                gettext(locale, "Import a pack"),
                theme::semibold(13.0),
                palette.text,
            );
            theme::paragraph(
                ui,
                gettext(
                    locale,
                    "Paste a signal.art link from signalstickers.org, or open a .wastickers file.",
                ),
                theme::regular(12.5),
                palette.secondary,
            );
            ui.add_space(4.0);
            import_row(app, ui, palette);
            ui.add_space(14.0);
            theme::text(
                ui,
                gettext(locale, "Make your own"),
                theme::semibold(13.0),
                palette.text,
            );
            theme::paragraph(
                ui,
                gettext(
                    locale,
                    "Start a pack, then right-click any sticker to add it. Or turn a picture into a sticker.",
                ),
                theme::regular(12.5),
                palette.secondary,
            );
            ui.add_space(4.0);
            new_pack_row(app, ui, palette);
            ui.add_space(6.0);
            if theme::soft_button(
                ui,
                palette,
                Some(Icon::Image),
                &gettext(locale, "Make a sticker from a picture…"),
                false,
            )
            .clicked()
            {
                app.actions.push(Action::PickStickerPicture);
            }
        });
}

/// Names and creates a local pack.
pub(super) fn new_pack_row(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    let locale = app.locale;
    let mut create = false;
    ui.horizontal(|ui| {
        let label = gettext(locale, "Create pack");
        let button = theme::soft_button_width(ui, &label, true);
        let field = Frame::new()
            .fill(palette.surface)
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.sticker_pack_name)
                        .id(egui::Id::new("sticker-pack-name"))
                        .hint_text(
                            egui::RichText::new(gettext(locale, "New pack…"))
                                .color(palette.dim)
                                .font(theme::regular(13.0)),
                        )
                        .font(theme::regular(13.0))
                        .text_color(palette.text)
                        .frame(Frame::NONE)
                        .desired_width(ui.available_width() - button - 26.0),
                )
            });
        theme::focus_outline(
            ui,
            field.inner.id,
            field.response.rect,
            f32::from(theme::RADIUS),
        );
        if field.inner.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
            create = true;
        }
        if theme::soft_button(ui, palette, Some(Icon::Plus), &label, false).clicked() {
            create = true;
        }
    });
    let name = app.sticker_pack_name.trim().to_owned();
    if create && !name.is_empty() {
        app.actions.push(Action::CreateStickerPack(name));
        app.sticker_pack_name.clear();
    }
}

/// Imports packs from pasted signal.art links or .wastickers files.
pub(super) fn import_row(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    let locale = app.locale;
    let find = gettext(locale, "Find packs");
    let open = gettext(locale, "Open file");
    ui.horizontal(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        let buttons = theme::soft_button_width(ui, &find, true)
            + theme::soft_button_width(ui, &open, true)
            + spacing * 2.0;
        let field = Frame::new()
            .fill(palette.surface)
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.sticker_link)
                        .id(egui::Id::new("sticker-link"))
                        .hint_text(
                            egui::RichText::new(gettext(locale, "Paste a signal.art link"))
                                .color(palette.dim)
                                .font(theme::regular(13.0)),
                        )
                        .font(theme::regular(13.0))
                        .text_color(palette.text)
                        .frame(Frame::NONE)
                        .desired_width(ui.available_width() - buttons - 26.0),
                )
            });
        theme::focus_outline(
            ui,
            field.inner.id,
            field.response.rect,
            f32::from(theme::RADIUS),
        );
        let field = field.inner;
        let pasted = field.changed()
            && crate::backend::sticker_import::looks_like_signal_url(app.sticker_link.trim());
        let submitted = field.lost_focus()
            && ui.input(|input| input.key_pressed(Key::Enter))
            && !app.sticker_link.trim().is_empty();
        if pasted || submitted {
            app.actions
                .push(Action::ImportStickerUrl(app.sticker_link.trim().to_owned()));
        }
        // Open the gallery where users can copy signal.art pack links.
        if theme::soft_button(ui, palette, Some(Icon::ExternalLink), &find, false)
            .on_hover_text(gettext(locale, "Browse signalstickers.org").as_ref())
            .clicked()
        {
            app.actions
                .push(Action::OpenUrl("https://signalstickers.org/".to_owned()));
        }
        if theme::soft_button(ui, palette, Some(Icon::FileText), &open, false).clicked() {
            app.actions.push(Action::PickStickerArchive);
        }
    });
    if app.sticker_import_pending {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            theme::spinner(ui, 14.0, palette.accent);
            theme::text(
                ui,
                gettext(locale, "Importing the pack…"),
                theme::regular(12.5),
                palette.secondary,
            );
        });
    }
}

/// Which list a sticker grid shows, which decides its right-click menu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shelf {
    Recent,
    Favorites,
    Pack,
}

/// Where the pack header's remove button was drawn, for interaction tests.
pub(super) fn remove_pack_id() -> egui::Id {
    egui::Id::new("remove-pack-button")
}

/// Where the first tile of the last grid was drawn, so interaction tests and
/// the demo tour can click it.
pub fn first_tile_id() -> egui::Id {
    egui::Id::new("first-sticker-tile")
}

/// What every sticker grid in the tab shares.
pub(super) struct GridContext<'a> {
    locale: crate::i18n::Locale,
    /// Play animated stickers while visible.
    animate: bool,
    /// Local packs a sticker can be filed into.
    local: &'a [StickerPack],
    /// Account sticker folder used to detect cached sound sticker tracks.
    stickers_dir: &'a Path,
}

/// Sticker tiles. Click sends; right-click saves, removes, or files the tile
/// into one of the local packs.
pub(super) fn sticker_grid(
    ui: &mut egui::Ui,
    palette: &Palette,
    stickers: &[PathBuf],
    shelf: Shelf,
    grid: &GridContext<'_>,
    choices: &mut StickerChoices,
) {
    let animate = grid.animate;
    let remove_label = gettext(grid.locale, "Remove from favorites");
    let save_label = gettext(grid.locale, "Add to favorites");
    let unrecent_label = gettext(grid.locale, "Remove from recents");
    let columns = 5;
    let gap = 6.0;
    let cell = (ui.available_width() - gap * (columns as f32 - 1.0)) / columns as f32;
    ui.spacing_mut().item_spacing = vec2(gap, gap);
    let mut labels = vec![
        remove_label.as_ref(),
        save_label.as_ref(),
        unrecent_label.as_ref(),
    ];
    labels.extend(grid.local.iter().map(|pack| pack.name.as_str()));
    let menu_width = widgets::menu_width(ui, &labels, true);
    for row in stickers.chunks(columns) {
        ui.horizontal(|ui| {
            for path in row {
                let (rect, response) = ui.allocate_exact_size(Vec2::splat(cell), Sense::click());
                if Some(path) == stickers.first() {
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(first_tile_id(), rect));
                }
                let has_sound = tile_has_sound(grid.stickers_dir, path);
                paint_tile(ui, palette, path, rect, response.hovered(), animate, has_sound);
                egui::Popup::context_menu(&response)
                    .width(menu_width)
                    .frame(widgets::menu_frame(palette))
                    .show(|ui| {
                        // Lottie is receive-only; picker send/favorite/pack
                        // actions currently assume raw WebP bytes.
                        if path.extension().is_some_and(|extension| extension == "was") {
                            return;
                        }
                        if shelf == Shelf::Favorites {
                            if widgets::menu_item(ui, palette, Some(Icon::StarOff), &remove_label) {
                                choices.forget = Some(path.clone());
                            }
                        } else if widgets::menu_item(ui, palette, Some(Icon::Star), &save_label) {
                            choices.save = Some(path.clone());
                        }
                        if shelf == Shelf::Recent
                            && widgets::menu_item(ui, palette, Some(Icon::X), &unrecent_label)
                        {
                            choices.unrecent = Some(path.clone());
                        }
                        if !grid.local.is_empty() {
                            widgets::menu_separator(ui, palette);
                            let hash = content_hash(ui.ctx(), path);
                            for pack in grid.local {
                                // A checked entry is a member: picking it again
                                // takes the sticker back out.
                                let member =
                                    hash.as_deref().is_some_and(|hash| pack_holds(pack, hash));
                                let icon = member.then_some(Icon::Check);
                                if widgets::menu_item(ui, palette, icon, &pack.name) {
                                    choices.pack = Some((pack.dir.clone(), path.clone(), !member));
                                }
                            }
                        }
                    });
                if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                    && path.extension().is_none_or(|extension| extension != "was")
                {
                    choices.send = Some(path.clone());
                }
            }
        });
    }
}

/// Whether a picker sticker tile has a cached sound track beside the store.
pub(super) fn tile_has_sound(stickers_dir: &Path, path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    stem.len() == 64
        && stem.bytes().all(|b| b.is_ascii_hexdigit())
        && crate::backend::sticker_store::sound_path(stickers_dir, stem).is_some()
}

/// Draws one sticker tile. Visible animated stickers play automatically while
/// the window is active, and sound stickers display a small speaker badge.
pub(super) fn paint_tile(
    ui: &mut egui::Ui,
    palette: &Palette,
    path: &Path,
    rect: Rect,
    hovered: bool,
    animate: bool,
    has_sound: bool,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    if hovered {
        ui.painter().rect_filled(rect, 8.0, palette.surface_hover);
    }
    let shown = rect.shrink(4.0);
    let animated = moves(ui.ctx(), path);
    let played = animated
        && match crate::animation::frame(ui, path, rect, animate) {
            crate::animation::Frame::Ready(texture) => {
                let size = texture.size_vec2();
                let scale = (shown.width() / size.x).min(shown.height() / size.y);
                let fitted = Rect::from_center_size(shown.center(), size * scale);
                ui.painter().image(
                    texture.id(),
                    fitted,
                    Rect::from_min_max(egui::Pos2::ZERO, pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
                true
            }
            _ => false,
        };
    if !played {
        if animated {
            ui.painter().rect_filled(shown, 6.0, palette.surface);
            theme::paint_icon(ui, Icon::Sticker, shown, 24.0, palette.secondary);
        } else {
            sticker_picture(ui, path, shown);
        }
    }
    if has_sound {
        let badge = Rect::from_min_size(
            pos2(shown.right() - 18.0, shown.bottom() - 18.0),
            Vec2::splat(18.0),
        );
        ui.painter().circle_filled(
            badge.center(),
            9.0,
            egui::Color32::from_rgba_unmultiplied(18, 24, 28, 200),
        );
        ui.painter().circle_stroke(
            badge.center(),
            9.0,
            Stroke::new(1.0, egui::Color32::from_white_alpha(64)),
        );
        theme::paint_icon(ui, Icon::Volume2, badge, 11.0, egui::Color32::WHITE);
    }
}

/// Sticker tiles to look at, as in a shared pack before adding it.
pub fn sticker_preview_grid(
    ui: &mut egui::Ui,
    palette: &Palette,
    stickers: &[PathBuf],
    animate: bool,
) {
    let columns = 5;
    let gap = 6.0;
    let cell = (ui.available_width() - gap * (columns as f32 - 1.0)) / columns as f32;
    ui.spacing_mut().item_spacing = vec2(gap, gap);
    for row in stickers.chunks(columns) {
        ui.horizontal(|ui| {
            for path in row {
                let (rect, response) = ui.allocate_exact_size(Vec2::splat(cell), Sense::hover());
                paint_tile(ui, palette, path, rect, response.hovered(), animate, false);
            }
        });
    }
}

/// A file's size and modification time, used to notice when a sticker changed
/// on disk so its memoized motion probe can be re-run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FileStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

impl FileStamp {
    fn of(path: &Path) -> Self {
        match std::fs::metadata(path) {
            Ok(metadata) => FileStamp {
                len: metadata.len(),
                modified: metadata.modified().ok(),
            },
            Err(_) => FileStamp {
                len: 0,
                modified: None,
            },
        }
    }
}

/// A memoized motion probe: the animated flag plus the file stamp it was read
/// from.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MotionEntry {
    animated: bool,
    stamp: FileStamp,
}

/// Caches one motion probe per sticker path, re-probing only when the file
/// changes on disk. Without this the picker opened and read every visible
/// sticker every frame, which made tiles flicker between empty and decoded
/// and, when a read failed, left tiles permanently blank.
#[derive(Clone, Default)]
pub(super) struct MotionMemo(HashMap<PathBuf, MotionEntry>);

impl MotionMemo {
    /// Returns whether `path` moves, calling `probe` only when the cached
    /// result is missing or the file changed since it was last probed.
    ///
    /// A failed probe is not memoized: on Windows a sharing violation or a
    /// transient read error would otherwise be remembered as "still" and an
    /// animated sticker would stay misclassified until the file next changed.
    pub(super) fn moves(&mut self, path: &Path, probe: impl FnOnce(&Path) -> Option<bool>) -> bool {
        let stamp = FileStamp::of(path);
        if let Some(entry) = self.0.get(path)
            && entry.stamp == stamp
        {
            return entry.animated;
        }
        let Some(animated) = probe(path) else {
            // Report "still" for this frame without caching the failure, so the
            // next frame retries instead of trusting a transient error.
            return false;
        };
        self.0
            .insert(path.to_path_buf(), MotionEntry { animated, stamp });
        animated
    }
}

/// Content hashes of sticker files, re-read only when a file changes.
#[derive(Clone, Default)]
pub(super) struct HashMemo(HashMap<PathBuf, (FileStamp, String)>);

/// A sticker's content hash, which names it inside local packs. Read once per
/// file version, and only while a sticker menu is open.
pub(super) fn content_hash(ctx: &egui::Context, path: &Path) -> Option<String> {
    let id = egui::Id::new("sticker-content-hashes");
    let stamp = FileStamp::of(path);
    let known = ctx.data(|data| {
        data.get_temp::<HashMemo>(id).and_then(|memo| {
            memo.0
                .get(path)
                .filter(|(seen, _)| *seen == stamp)
                .map(|(_, hash)| hash.clone())
        })
    });
    if known.is_some() {
        return known;
    }
    let hash = crate::backend::sticker_store::content_hash(&std::fs::read(path).ok()?);
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<HashMemo>(id)
            .0
            .insert(path.to_path_buf(), (stamp, hash.clone()))
    });
    Some(hash)
}

/// Whether a local pack holds the sticker with this content hash.
pub(super) fn pack_holds(pack: &StickerPack, hash: &str) -> bool {
    pack.stickers
        .iter()
        .any(|path| path.file_stem().is_some_and(|stem| stem == hash))
}

/// Returns whether a sticker moves, probing each path once and re-probing
/// only when the file changes on disk.
pub(crate) fn moves(ctx: &egui::Context, path: &Path) -> bool {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<MotionMemo>(egui::Id::new("animated-sticker-paths"))
            .moves(path, probe_motion)
    })
}

/// Checks a WebP header for animation without decoding the file.
///
/// Returns `None` when the header cannot be read, so the caller can tell a read
/// failure from a still image and retry instead of memoizing the failure.
pub(super) fn probe_motion(path: &Path) -> Option<bool> {
    if path.extension().is_some_and(|extension| extension == "was") {
        return Some(true);
    }
    let mut head = [0u8; 64];
    let mut file = std::fs::File::open(path).ok()?;
    let read = std::io::Read::read(&mut file, &mut head).ok()?;
    Some(crate::animation::webp_moves(&head[..read]))
}

pub(super) fn sticker_picture(ui: &egui::Ui, path: &Path, rect: Rect) {
    widgets::file_image(ui, path)
        .fit_to_exact_size(rect.size())
        .paint_at(ui, rect);
}

