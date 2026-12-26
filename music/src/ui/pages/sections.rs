use super::*;

pub(in crate::ui) fn artist_shelf(app: &mut App, ui: &mut Ui, artist: &str, title: &str, now: f64) {
    let Some(s) = app.shelf.as_ref().filter(|s| s.key == (artist.to_owned(), title.to_owned())) else {
        placeholder(app, ui, now, 1, CARD);
        return;
    };
    if s.loading && s.cards.is_empty() && s.tracks.is_none() {
        placeholder(app, ui, now, 1, CARD);
        return;
    }
    let rows = Rows::new(app, now);
    let acts = &mut app.actions;
    ui.add_space(6.0);
    // The header: the shelf's name over the artist, whose name goes back to their page.
    ui.label(RichText::new(s.title.to_uppercase()).font(theme::semibold(12.0)).color(theme::text_dim()));
    let (name_rect, name_r) = ui.allocate_exact_size(vec2(ui.available_width().min(560.0), 46.0), Sense::click());
    ui.painter().text(name_rect.left_center(), Align2::LEFT_CENTER, &s.artist_name, theme::bold(40.0), theme::text());
    if name_r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if name_r.clicked() {
        acts.push(Action::Go(Page::Artist(artist.to_owned())));
    }
    let (count, songs) = match &s.tracks {
        Some(t) => (format!("{} songs", t.len()), true),
        None => (format!("{} releases", s.cards.len()), false),
    };
    ui.label(RichText::new(count).font(theme::regular(13.5)).color(theme::text_faint()));
    ui.add_space(16.0);
    if songs {
        let Some(tracks) = &s.tracks else { return };
        if !tracks.is_empty() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if pill(ui, "Play", Some(icon::PLAY), true).clicked() {
                    acts.push(Action::Play(tracks.clone(), 0));
                }
                if pill(ui, "Shuffle", Some(icon::SHUFFLE), false).clicked() {
                    let mut t = tracks.clone();
                    crate::ui::shuffle(&mut t);
                    acts.push(Action::Play(t, 0));
                }
            });
            ui.add_space(14.0);
        }
        let liked = &app.liked;
        let plain = |_: usize, _: &Track| None;
        let mut sel = std::mem::take(&mut app.selection);
        let page = app.page.clone();
        let cx = ListCtx { sel: &mut sel, page: &page, own: false };
        let clicked = list(ui, &rows, liked, tracks, None, true, plain, cx, &mut app.row_drag, egui::Id::new(("shelf", app.page.clone())), acts);
        app.selection = sel;
        let _ = clicked;
    } else if !s.cards.is_empty() {
        if let Some(first) = s.cards.first()
            && let Target::Album(id) = &first.target
        {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if pill(ui, "Play", Some(icon::PLAY), true).clicked() {
                    acts.push(Action::PlayCollection(Target::Album(id.clone()), false));
                }
            });
            ui.add_space(14.0);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(20.0, 22.0);
            for c in &s.cards {
                card(ui, c, CARD, false, None, acts);
            }
        });
    }
    if s.loading {
        ui.add_space(10.0);
        ui.spinner();
    }
}

// ------------------------------------------------------------------ library

pub(in crate::ui) fn library(app: &mut App, ui: &mut Ui, tab: LibTab, now: f64) {
    page_title(ui, "Library");
    // The Uploads tab holds this computer's songs too, below the account's: it opens
    // signed out, with its upload half asking for a sign-in.
    if !app.logged_in && tab != LibTab::Uploads {
        ui.add_space(10.0);
        ui.label(RichText::new("Sign in to see your playlists, liked songs and history.").color(theme::text_dim()));
        ui.add_space(12.0);
        if pill(ui, "Sign in with Google", Some(icon::CIRCLE_USER), true).clicked() {
            app.start_sign_in(ui.ctx());
        }
        return;
    }
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let podcasts = app.show_podcasts;
        for (t, label) in [(LibTab::Playlists, "Playlists"), (LibTab::Saved, "Songs"), (LibTab::Songs, "Liked songs"), (LibTab::Albums, "Albums"), (LibTab::Artists, "Artists"), (LibTab::Podcasts, "Podcasts"), (LibTab::History, "History"), (LibTab::Uploads, "Uploads")].into_iter().filter(|(t, _)| podcasts || *t != LibTab::Podcasts) {
            if chip(ui, label, tab == t).clicked() {
                // Tabs swap in place (no history entry); the current one refreshes.
                if tab == t {
                    app.refresh();
                } else {
                    app.page = Page::Library(t);
                    app.page_loaded();
                }
            }
        }
    });
    ui.add_space(12.0);
    // `pinned`: on Library › Playlists, where playlists are pinned.
    let grid = |ui: &mut Ui, cards: &[Card], order: &[usize], pinned: Option<&[String]>, acts: &mut Vec<Action>| {
        let g = arrive::group(ui, "library-grid");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(20.0, 22.0);
            for (k, &i) in order.iter().enumerate() {
                let pin = pinned.map(|p| matches!(&cards[i].target, Target::Playlist(id) if p.contains(id)));
                arrive::item(ui, g, k, 16.0, |ui| card(ui, &cards[i], CARD, false, pin, acts));
            }
        });
    };
    let rows = Rows::new(app, now);
    let plain = |_: usize, _: &Track| None;
    match tab {
        LibTab::History => {
            if app.history.is_none() {
                placeholder(app, ui, now, 1, 48.0);
                return;
            }
            let Some(h) = &app.history else { return };
            ui.horizontal(|ui| {
                sort_pill(ui, &mut app.sorts, &app.page, false);
            });
            ui.add_space(10.0);
            let order = app.sorts.order("history", h);
            list(ui, &rows, &app.liked, h, order.as_deref(), true, plain, ListCtx { sel: &mut app.selection, page: &app.page, own: false }, &mut app.row_drag, egui::Id::new("history"), &mut app.actions);
        }
        LibTab::Uploads => uploads_tab(app, ui, now, &rows),
        // Liked Music, and the songs saved to the library: kept like any playlist.
        LibTab::Songs | LibTab::Saved => {
            let id = if tab == LibTab::Songs { crate::ui::LIKED_MUSIC } else { crate::ui::LIBRARY_SONGS };
            if app.opened(id).is_none() {
                placeholder(app, ui, now, 1, 48.0);
                return;
            }
            let more = app.receiving(id);
            // Play in arrival order until all the songs are here.
            app.sorts.hold(id, more);
            let Some(o) = app.lists.get(id) else { return };
            let liked = &o.c.tracks;
            if liked.is_empty() && !more {
                ui.add_space(20.0);
                ui.label(RichText::new("Nothing saved yet").color(theme::text_dim()));
            }
            if !liked.is_empty() {
                ui.horizontal(|ui| {
                    if pill(ui, "Play", Some(icon::PLAY), true).clicked() {
                        // All of it from the top, in the order it's sorted.
                        let plays = match app.sorts.sorted(id, liked) {
                            Some(o) => o.iter().map(|&i| liked[i].clone()).collect(),
                            None => liked.clone(),
                        };
                        app.actions.push(Action::Play(plays, 0));
                    }
                    if pill(ui, "Shuffle", Some(icon::SHUFFLE), false).clicked() {
                        let mut t = liked.clone();
                        crate::ui::shuffle(&mut t);
                        app.actions.push(Action::Play(t, 0));
                    }
                    select_pill(ui, &mut app.selection, &app.page);
                    sort_pill(ui, &mut app.sorts, &app.page, more);
                });
                ui.add_space(10.0);
            }
            let order = app.sorts.order(id, liked);
            list(ui, &rows, &app.liked, liked, order.as_deref(), true, plain, ListCtx { sel: &mut app.selection, page: &app.page, own: false }, &mut app.row_drag, egui::Id::new("liked"), &mut app.actions);
            if more {
                widgets::skeleton_rows(ui, now, 3);
            }
        }
        _ => {
            if app.library.is_none() {
                placeholder(app, ui, now, 2, CARD);
                return;
            }
            let Some(lib) = &app.library else { return };
            if matches!(tab, LibTab::Playlists | LibTab::Albums | LibTab::Artists | LibTab::Podcasts) {
                ui.horizontal(|ui| {
                    sort_pill(ui, &mut app.sorts, &app.page, false);
                });
                ui.add_space(10.0);
            }
            match tab {
                LibTab::Playlists => {
                    if pill(ui, "New playlist", None, false).clicked() {
                        app.actions.push(Action::NewPlaylist(Vec::new()));
                    }
                    ui.add_space(14.0);
                    let pinned = app.pinned.as_slice();
                    let order = crate::ui::collections::pinned_first(pinned, &lib.playlists, app.sorts.cards("playlists", &lib.playlists));
                    grid(ui, &lib.playlists, &order, Some(pinned), &mut app.actions)
                }
                LibTab::Albums => grid(ui, &lib.albums, &app.sorts.cards("albums", &lib.albums), None, &mut app.actions),
                LibTab::Artists => grid(ui, &lib.artists, &app.sorts.cards("artists", &lib.artists), None, &mut app.actions),
                LibTab::Podcasts => grid(ui, &lib.podcasts, &app.sorts.cards("podcasts", &lib.podcasts), None, &mut app.actions),
                LibTab::Songs | LibTab::Saved | LibTab::History | LibTab::Uploads => unreachable!(),
            }
        }
    }
}

// ------------------------------------------------------------------ downloads

/// Library › Uploads: two ways to have songs of your own. Uploading puts them in the
/// account's cloud library — playable on any device, but YouTube Music converts what it
/// takes, so a FLAC doesn't stay lossless. Local music plays straight from this
/// computer, each file as it is.
pub(in crate::ui) fn uploads_tab(app: &mut App, ui: &mut Ui, now: f64, rows: &Rows) {
    let plain = |_: usize, _: &Track| None;
    ui.label(RichText::new("Upload to YouTube Music").font(theme::bold(15.0)).color(theme::text()));
    ui.add_space(4.0);
    ui.label(RichText::new("Songs go into the account's cloud library, playable on any device. YouTube Music converts what it takes — MP3, M4A, FLAC, OGG and WMA — so a FLAC doesn't stay lossless.").font(theme::regular(13.0)).color(theme::text_dim()));
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        if pill(ui, "Upload to YouTube Music", Some(icon::UPLOAD), true).clicked() {
            app.pick_uploads(ui.ctx());
        }
        if app.uploads.as_ref().is_some_and(|u| !u.is_empty()) && pill(ui, "Shuffle", Some(icon::SHUFFLE), false).clicked() {
            let mut t = app.uploads.clone().unwrap_or_default();
            crate::ui::shuffle(&mut t);
            app.actions.push(Action::Play(t, 0));
        }
    });
    ui.add_space(12.0);
    if !app.logged_in {
        ui.label(RichText::new("Sign in to upload. Local music below works without an account.").font(theme::regular(13.0)).color(theme::text_dim()));
    } else if app.uploads.is_none() {
        placeholder(app, ui, now, 1, 48.0);
    } else if let Some(up) = &app.uploads {
        if up.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new("No uploads yet").color(theme::text_dim()));
        } else {
            ui.horizontal(|ui| {
                sort_pill(ui, &mut app.sorts, &app.page, false);
            });
            ui.add_space(10.0);
        }
        let order = app.sorts.order("uploads", up);
        list(ui, rows, &app.liked, up, order.as_deref(), true, plain, ListCtx { sel: &mut app.selection, page: &app.page, own: false }, &mut app.row_drag, egui::Id::new("uploads"), &mut app.actions);
    }
    ui.add_space(30.0);
    ui.label(RichText::new("Local music").font(theme::bold(15.0)).color(theme::text()));
    ui.add_space(4.0);
    ui.label(RichText::new("Songs from this computer, played straight from their files: nothing is uploaded, and a FLAC plays as the FLAC it is. Add files or a folder, or drop them anywhere on the window.").font(theme::regular(13.0)).color(theme::text_dim()));
    ui.add_space(10.0);
    let empty = app.local.is_empty();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        if pill(ui, "Add music", Some(icon::MUSIC), false).clicked() {
            app.pick_local(ui.ctx());
        }
        if pill(ui, "Add folder", Some(icon::FOLDER_OPEN), false).clicked() {
            app.pick_local_folder(ui.ctx());
        }
        if !empty {
            if pill(ui, "Play", Some(icon::PLAY), true).clicked() {
                // All of them from the top, in the order it's sorted.
                let plays = match app.sorts.sorted("local", &app.local) {
                    Some(o) => o.iter().map(|&i| app.local[i].clone()).collect(),
                    None => app.local.clone(),
                };
                app.actions.push(Action::Play(plays, 0));
            }
            if pill(ui, "Shuffle", Some(icon::SHUFFLE), false).clicked() {
                let mut t = app.local.clone();
                crate::ui::shuffle(&mut t);
                app.actions.push(Action::Play(t, 0));
            }
            sort_pill_list(ui, &mut app.sorts, &app.page, "local", false);
        }
    });
    ui.add_space(12.0);
    if empty {
        ui.label(RichText::new("No local music yet").color(theme::text_dim()));
        return;
    }
    let order = app.sorts.order("local", &app.local);
    // Its rows pick nothing: the Select bar belongs to the uploads above, whose rows
    // are a different list.
    let mut no_sel = Selection::default();
    list(ui, rows, &app.liked, &app.local, order.as_deref(), true, plain, ListCtx { sel: &mut no_sel, page: &app.page, own: false }, &mut app.row_drag, egui::Id::new("local"), &mut app.actions);
}

pub(in crate::ui) fn downloads(app: &mut App, ui: &mut Ui, now: f64) {
    page_title(ui, "Downloads");
    let Some(songs) = &app.downloads else { return };
    ui.add_space(4.0);
    ui.label(
        RichText::new(format!("{} songs \u{2022} {}", songs.len(), crate::downloads::folder().display()))
            .font(theme::regular(13.0))
            .color(theme::text_dim()),
    );
    // Runs side by side, as many to a line as fit at 280 wide or more.
    let mut cancel = None;
    let (gap, full) = (8.0, ui.available_width());
    let cols = (((full + gap) / (280.0 + gap)).floor() as usize).max(1);
    let w = (full - gap * (cols - 1) as f32) / cols as f32;
    for line in app.download_runs.chunks(cols) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for r in line {
                if download_run(ui, r, run_thumbs(app, &r.key), w) {
                    cancel = Some(r.key.clone());
                }
            }
        });
    }
    if let Some(key) = cancel {
        app.actions.push(Action::CancelDownload(key));
    }
    ui.add_space(12.0);
    if songs.is_empty() {
        ui.label(RichText::new("No downloads yet").font(theme::semibold(16.0)).color(theme::text()));
        ui.add_space(4.0);
        ui.label(
            RichText::new("Right-click a song and choose Download, or a whole album or playlist from its page, to keep it on this computer, playable offline.")
                .font(theme::regular(13.0))
                .color(theme::text_dim()),
        );
        ui.add_space(10.0);
        if pill(ui, "Open folder", Some(icon::FOLDER_OPEN), false).clicked() {
            crate::downloads::open_folder();
        }
        return;
    }
    ui.horizontal(|ui| {
        if pill(ui, "Play", Some(icon::PLAY), true).clicked() {
            // All of them from the top, in the order they're sorted.
            let plays = match app.sorts.sorted("downloads", songs) {
                Some(o) => o.iter().map(|&i| songs[i].clone()).collect(),
                None => songs.clone(),
            };
            app.actions.push(Action::Play(plays, 0));
        }
        if pill(ui, "Shuffle", Some(icon::SHUFFLE), false).clicked() {
            let mut t = songs.clone();
            crate::ui::shuffle(&mut t);
            app.actions.push(Action::Play(t, 0));
        }
        if pill(ui, "Open folder", Some(icon::FOLDER_OPEN), false).clicked() {
            crate::downloads::open_folder();
        }
        sort_pill(ui, &mut app.sorts, &app.page, false);
    });
    ui.add_space(12.0);
    let rows = Rows::new(app, now);
    let order = app.sorts.order("downloads", songs);
    list(ui, &rows, &app.liked, songs, order.as_deref(), true, |_, _| None, ListCtx { sel: &mut app.selection, page: &app.page, own: false }, &mut app.row_drag, egui::Id::new("downloads"), &mut app.actions);
}

// ------------------------------------------------------------------ settings

// ── Settings ─────────────────────────────────────────────────────────────

/// The categories Settings splits into: most used first, which is how they're listed.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsTab {
    #[default]
    Account,
    Connections,
    Discord,
    Playback,
    Sources,
    Lyrics,
    Appearance,
    General,
    Shortcuts,
}

impl SettingsTab {
    pub(in crate::ui) const ALL: [Self; 8] = [Self::Account, Self::Connections, Self::Playback, Self::Sources, Self::Lyrics, Self::Appearance, Self::General, Self::Shortcuts];

    pub(in crate::ui) fn label(self) -> &'static str {
        match self {
            Self::Account => "Account",
            Self::Connections => "Connections",
            Self::Discord => "Discord",
            Self::Playback => "Playback",
            Self::Sources => "Music sources",
            Self::Lyrics => "Lyrics",
            Self::Appearance => "Appearance",
            Self::General => "General",
            Self::Shortcuts => "Keyboard shortcuts",
        }
    }
}

/// What Settings' search box is looking for, for the frame being drawn. Only Settings
/// sets it, so the rows and cards other pages borrow stay as they are.
#[derive(Default)]
pub(in crate::ui) struct SettingsFilter {
    pub(in crate::ui) words: Vec<String>,
    /// The section and category being drawn, which count as part of each row's text.
    pub(in crate::ui) section: String,
    pub(in crate::ui) tab: &'static str,
    /// What's shown so far, in this section and on the whole page.
    pub(in crate::ui) in_section: usize,
    pub(in crate::ui) total: usize,
}

thread_local! {
    pub(in crate::ui) static FILTER: std::cell::RefCell<SettingsFilter> = std::cell::RefCell::default();
}

/// Every word is in `text` or the name of its section. `words` are lowercase.
pub(in crate::ui) fn words_match(words: &[String], section: &str, text: &str) -> bool {
    let (section, text) = (section.to_lowercase(), text.to_lowercase());
    words.iter().all(|w| section.contains(w.as_str()) || text.contains(w.as_str()))
}

pub(in crate::ui) fn filtering() -> bool {
    FILTER.with_borrow(|f| !f.words.is_empty())
}

/// Whether what's looked for is in `text`, and it isn't counted as shown.
pub(in crate::ui) fn filter_hit(text: &str) -> bool {
    FILTER.with_borrow(|f| f.words.is_empty() || words_match(&f.words, &f.section, text))
}

/// Whether something described by `text` is shown. In a search it's counted, and set off
/// from what's above it, as the rows that would have gone between aren't there.
pub(in crate::ui) fn filter_show(ui: &mut Ui, text: &str) -> bool {
    if !filtering() {
        return true;
    }
    if !filter_hit(text) {
        return false;
    }
    let first = FILTER.with_borrow_mut(|f| {
        f.in_section += 1;
        f.total += 1;
        f.in_section == 1
    });
    if !first {
        divider_line(ui);
    }
    true
}

/// A wide window has room for the categories beside what's in them; this is the page's
/// width below which they go above it.
pub(in crate::ui) const SETTINGS_SIDE_BY_SIDE: f32 = 680.0;
pub(in crate::ui) const SETTINGS_RAIL: f32 = 200.0;
pub(in crate::ui) const SETTINGS_GAP: f32 = 32.0;
pub(in crate::ui) const SETTINGS_COLUMN: f32 = 800.0;
pub(in crate::ui) const SETTINGS_SEARCH_H: f32 = 38.0;

pub(in crate::ui) fn settings(app: &mut App, ui: &mut Ui) {
    let words: Vec<String> = app.settings_search.to_lowercase().split_whitespace().map(str::to_owned).collect();
    FILTER.set(SettingsFilter { words, ..Default::default() });
    let full = ui.available_rect_before_wrap();
    // Its rail and heading don't scroll: clear of the window buttons above and the
    // floating player below, which pages otherwise run under.
    let bar_top = crate::ui::titlebar::buttons_rect(ui.ctx()).map_or(0.0, |b| b.height());
    let full = full.with_min_y(full.top() + bar_top).with_max_y(full.bottom() - app.bar_height());
    let side_by_side = full.width() >= SETTINGS_SIDE_BY_SIDE;
    let used = SETTINGS_RAIL + SETTINGS_GAP + SETTINGS_COLUMN;
    let left = full.left() + ((full.width() - used) / 2.0).max(0.0);
    let top_down = egui::Layout::top_down(egui::Align::Min);
    let body = if side_by_side {
        let rail = Rect::from_min_max(pos2(left, full.top()), pos2(left + SETTINGS_RAIL, full.bottom()));
        settings_rail(app, &mut ui.new_child(egui::UiBuilder::new().max_rect(rail).layout(top_down)));
        Rect::from_min_max(pos2(rail.right() + SETTINGS_GAP, full.top()), full.max)
    } else {
        let mut head = ui.new_child(egui::UiBuilder::new().max_rect(full.shrink2(vec2(16.0, 0.0))).layout(top_down));
        settings_head(app, &mut head);
        head.horizontal_wrapped(|ui| {
            let mut pick = None;
            for t in SettingsTab::ALL {
                if widgets::chip(ui, t.label(), !filtering() && t == app.settings_tab).clicked() {
                    pick = Some(t);
                }
            }
            if let Some(t) = pick {
                settings_open(app, t);
            }
        });
        Rect::from_min_max(pos2(full.left() + 16.0, head.min_rect().bottom()), full.max)
    };
    let mut area = egui::ScrollArea::vertical().id_salt(("settings", if filtering() { None } else { Some(app.settings_tab.label()) })).auto_shrink(false);
    // Dev hook: YTM_SCROLL=<px> pins the page scroll, for screenshots of lower sections.
    if let Some(y) = crate::ui::dev_var("YTM_SCROLL").and_then(|v| v.parse::<f32>().ok()) {
        area = area.vertical_scroll_offset(y);
    }
    let mut column = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(top_down));
    area.show(&mut column, |ui| {
        ui.set_max_width((ui.available_width() - 20.0).clamp(0.0, SETTINGS_COLUMN));
        if filtering() {
            // A search looks in every category, and what each one finds is drawn
            // without the rows that don't match.
            for tab in SettingsTab::ALL {
                FILTER.with_borrow_mut(|f| f.tab = tab.label());
                settings_tab(app, ui, tab);
            }
            if FILTER.with_borrow(|f| f.total == 0) {
                ui.add_space(40.0);
                ui.label(RichText::new(format!("No settings match \u{201c}{}\u{201d}.", app.settings_search.trim())).font(theme::regular(14.0)).color(theme::text_dim()));
            }
        } else {
            settings_tab(app, ui, app.settings_tab);
        }
        // Room to scroll the last rows clear of the player's frosted strip.
        ui.add_space(40.0);
    });
    ui.advance_cursor_after_rect(full);
    FILTER.take();
}

/// Picking a category ends a search: it's where you were looking to go.
pub(in crate::ui) fn settings_open(app: &mut App, tab: SettingsTab) {
    app.settings_tab = tab;
    app.settings_search.clear();
}

pub(in crate::ui) fn settings_tab(app: &mut App, ui: &mut Ui, tab: SettingsTab) {
    match tab {
        SettingsTab::Account => {
            settings_account(app, ui);
            settings_connections(app, ui);
            // Spotify, with the accounts it signs into: its transfer card and its
            // account row belong with the Google account above them.
            if filter_show(ui, "Import Spotify transfer Liked Songs playlists account") {
                crate::ui::transfer::settings_section(app, ui);
            }
        }
        // A Settings search already sees these controls under Account.
        SettingsTab::Connections if !filtering() => settings_connections(app, ui),
        SettingsTab::Connections => {},
        SettingsTab::Discord => crate::ui::presence::settings(app, ui),
        SettingsTab::Playback => settings_playback(app, ui),
        SettingsTab::Sources => {
            settings_sources(app, ui);
        }
        SettingsTab::Lyrics => {
            settings_lyrics(app, ui);
        }
        SettingsTab::Appearance => {
            settings_appearance(app, ui);
            settings_artists(app, ui);
        }
        SettingsTab::General => {
            settings_window(app, ui);
            settings_downloads(ui);
            settings_section(ui, "Network", None, None, |ui| network(app, ui));
            crate::ui::storage::settings_section(app, ui);
            // Last, as most apps keep it.
            settings_about(ui);
        }
        SettingsTab::Shortcuts => {
            if filter_show(ui, "Keyboard shortcuts keys hotkeys shortcuts combo") {
                crate::ui::keybinds::settings_section(app, ui);
            }
        }
    }
}

/// The page's title and its search box.
pub(in crate::ui) fn settings_head(app: &mut App, ui: &mut Ui) {
    page_title(ui, "Settings");
    ui.add_space(12.0);
    settings_search(app, ui);
    ui.add_space(14.0);
}

/// The title, the search box and the categories, on a wide window.
pub(in crate::ui) fn settings_rail(app: &mut App, ui: &mut Ui) {
    settings_head(app, ui);
    let mut pick = None;
    for t in SettingsTab::ALL {
        if settings_rail_row(ui, t.label(), !filtering() && t == app.settings_tab).clicked() {
            pick = Some(t);
        }
    }
    if let Some(t) = pick {
        settings_open(app, t);
    }
}

pub(in crate::ui) fn settings_rail_row(ui: &mut Ui, label: &str, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let resp = widgets::named(resp, label).on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.15);
    let s = theme::anim_bool(ui.ctx(), resp.id.with("s"), selected, 0.15);
    if h + s > 0.0 {
        ui.painter().rect_filled(rect, 10.0, theme::glass(0.05 * h + 0.10 * s));
    }
    let color = theme::lerp_color(theme::text_dim(), theme::text(), h.max(s));
    ui.painter().text(pos2(rect.left() + 14.0, rect.center().y), Align2::LEFT_CENTER, label, theme::semibold(14.0), color);
    resp
}

/// The search box under the page title: while it has words, only the rows they match
/// stay up.
pub(in crate::ui) fn settings_search(app: &mut App, ui: &mut Ui) {
    let (rect, field) = ui.allocate_exact_size(vec2(ui.available_width(), SETTINGS_SEARCH_H), Sense::click());
    let field = field.on_hover_cursor(egui::CursorIcon::Text);
    ui.painter().rect_filled(rect, SETTINGS_SEARCH_H / 2.0, theme::glass(0.09));
    widgets::icon_at(ui, pos2(rect.left() + 18.0, rect.center().y), icon::SEARCH, 15.0, theme::text_dim());
    let clearable = !app.settings_search.is_empty();
    let end = rect.right() - if clearable { 34.0 } else { 12.0 };
    let inner = Rect::from_min_max(pos2(rect.left() + 34.0, rect.top() + 3.0), pos2(end, rect.bottom() - 3.0));
    let edit = ui.put(
        inner,
        egui::TextEdit::singleline(&mut app.settings_search)
            .hint_text(RichText::new("Search settings").color(theme::text_faint()))
            .font(theme::regular(14.0))
            .frame(egui::Frame::NONE)
            .horizontal_align(egui::Align::LEFT).vertical_align(egui::Align::Center)
            .desired_width(inner.width()),
    );
    if clearable {
        let x = Rect::from_center_size(pos2(rect.right() - 19.0, rect.center().y), Vec2::splat(26.0));
        let resp = widgets::named(ui.interact(x, ui.id().with("settings-clear"), Sense::click()), "Clear").on_hover_cursor(egui::CursorIcon::PointingHand);
        let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.15);
        if h > 0.0 {
            ui.painter().circle_filled(x.center(), 13.0, theme::glass(0.10 * h));
        }
        widgets::icon_at(ui, x.center(), icon::X, 14.0, theme::lerp_color(theme::text_dim(), theme::text(), h));
        if resp.clicked() {
            app.settings_search.clear();
            edit.request_focus();
        }
    }
    if field.clicked() {
        edit.request_focus();
    }
    // Esc takes the focus from a text box: it clears this one too.
    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.settings_search.clear();
    }
}

/// Settings › Account: signing in and out, and which channel to use.
pub(in crate::ui) fn settings_account(app: &mut App, ui: &mut Ui) {
    let busy = app.signing_in.load(Ordering::Relaxed);
    let (mut sign_in, mut sign_out) = (false, false);
    // Asked again now and then while Settings shows: a failed ask, or a channel made since.
    let now = ui.input(|i| i.time);
    if app.logged_in && app.channels_asked.is_none_or(|at| now - at > 60.0) {
        app.channels_asked = Some(now);
        app.backend.request(crate::backend::Req::Channels);
    }
    settings_section(ui, "Account", None, None, |ui| {
        if app.logged_in {
            let name = app.account_name.clone().unwrap_or_else(|| "YouTube Music".to_owned());
            setting_row(ui, &name, Some(&format!("Signed in with Google. Your home feed, library and likes come from this account. Saved encrypted in {}.", crate::ui::secret_store())), |ui| {
                sign_out = pill(ui, "Sign out", Some(icon::LOG_OUT), false).clicked();
            });
            // Also with one, when the one in use isn't it (a brand channel since deleted).
            if app.channels.as_ref().is_some_and(|c| c.list.len() > 1 || !c.list.iter().any(|l| l.page_id == c.current)) {
                divider(ui);
                setting_row(ui, "Channel", Some("Your Google account and each YouTube channel it manages have their own library, likes, history and recommendations."), |ui| {
                    channel_picker(app, ui);
                });
            }
        } else {
            setting_row(ui, "Not signed in", Some("Sign in to get your home feed, library and likes."), |ui| {
                if busy {
                    ui.spinner();
                } else {
                    sign_in = pill(ui, "Sign in with Google", Some(icon::CIRCLE_USER), true).clicked();
                }
            });
        }
    });
    if busy && filter_show(ui, "finish signing in in the window that opened") {
        ui.add_space(6.0);
        ui.label(RichText::new("Finish signing in in the window that opened.").font(theme::regular(12.5)).color(theme::text_dim()));
    }
    if sign_in {
        app.start_sign_in(ui.ctx());
    }
    if sign_out {
        app.settle_now();
        app.backend.request(crate::backend::Req::Logout);
    }
}

pub(in crate::ui) fn channel_picker(app: &mut App, ui: &mut Ui) {
    let Some(crate::backend::Channels { list, current, epoch }) = &app.channels else { return };
    // A brand channel often has the account's name: the handle, or "No channel" (as
    // YouTube's switcher says), tells them apart.
    let label = |c: &crate::ytm::Channel| match (&c.handle, c.has_channel) {
        (Some(h), _) => format!("{} ({h})", c.name),
        (None, false) => format!("{} (No channel)", c.name),
        (None, true) => c.name.clone(),
    };
    // The button is narrower: a handle alone is enough there.
    let shown = match list.iter().find(|c| c.page_id == *current) {
        Some(c) => c.handle.clone().unwrap_or_else(|| label(c)),
        None => "Another channel".to_owned(),
    };
    // A transfer would go on as the new channel.
    if app.transfer.running() {
        ui.label(RichText::new("Not while a transfer runs").font(theme::regular(13.0)).color(theme::text_dim()));
        return;
    }
    let switching = app.switching_to.is_some();
    let btn = dropdown_button(ui, if switching { "Switching…" } else { &shown }, 220.0, "Channel");
    let mut pick = None;
    egui::Popup::menu(&btn).show(|ui| {
        ui.set_width(300.0);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            ui.add_space(4.0);
            for c in list {
                if option_row(ui, &label(c), c.page_id == *current).clicked() {
                    pick = Some(c.clone());
                    ui.close();
                }
            }
            ui.add_space(4.0);
        });
    });
    if let Some(c) = pick.filter(|c| c.page_id != *current && !switching) {
        app.switching_to = Some(label(&c));
        let epoch = *epoch;
        app.settle_now();
        app.backend.request(crate::backend::Req::SwitchChannel { page_id: c.page_id, epoch });
    }
}

/// Settings › Playback, and below it the equalizer in its own section.
pub(in crate::ui) fn settings_playback(app: &mut App, ui: &mut Ui) {
    settings_section(ui, "Playback", None, None, |ui| {
        setting_row(ui, "Autoplay", Some("Keep playing similar songs when the queue ends."), |ui| {
            toggle(ui, &mut app.autoplay, "Autoplay");
        });
        divider(ui);
        let desc = normalization_desc(app);
        setting_row(ui, "Volume normalization", Some(&desc), |ui| {
            use crate::audio::Normalize;
            let btn = dropdown_button(ui, app.normalize.label(), 120.0, "Volume normalization");
            egui::Popup::menu(&btn).show(|ui| {
                ui.set_width(120.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.add_space(4.0);
                for level in Normalize::ALL {
                    if option_row(ui, level.label(), level == app.normalize).clicked() {
                        app.normalize = level;
                        app.audio.set_normalize(level);
                        ui.close();
                    }
                }
                ui.add_space(4.0);
            });
        });
        divider(ui);
        setting_row(ui, "Logarithmic volume", Some("Space the volume slider out the way ears hear loudness, so quiet levels aren't squeezed into its first few pixels."), |ui| {
            if toggle(ui, &mut app.log_volume, "Logarithmic volume").changed() {
                app.audio.set_log_volume(app.log_volume);
            }
        });
        divider(ui);
        setting_row(ui, "Fade when pausing", Some("Turn the music down when you pause, and back up when you play again, over a fifth of a second. Off, it stops and starts right away."), |ui| {
            if toggle(ui, &mut app.pause_fade, "Fade when pausing").changed() {
                app.audio.set_pause_fade(app.pause_fade);
            }
        });
        divider(ui);
        setting_row(ui, "Play songs, not music videos", Some("An official music video plays as its song, the album recording, when YouTube Music has one: no intros, skits or video-only edits. Lists still show what they hold."), |ui| {
            toggle(ui, &mut app.play_songs, "Play songs, not music videos");
        });
        divider(ui);
        setting_row(ui, "Play on", Some("Where the music plays: this computer's speakers or headphones, or speakers on your network. A speaker picked shows what it's doing as it connects, and a device that isn't there leaves it to the system's default until it's back."), |ui| {
            play_on_picker(app, ui);
        });
        divider(ui);
        let label = "Find speakers on your network";
        setting_row(ui, label, Some("Look for speakers to play on, so Play on can list them. Your firewall may ask to let the app through."), |ui| {
            if toggle(ui, &mut app.local_network, label).changed() {
                app.set_local_network();
            }
        });
        divider(ui);
        setting_row(ui, "Show music videos", Some("Music videos play as moving video, with their own sound and no lyrics. Turned off while songs play in their place, songs have no Song and Video switch in Now playing; music videos keep theirs."), |ui| {
            let mut on = app.show_video;
            if toggle(ui, &mut on, "Show music videos").changed() {
                app.actions.push(Action::ToggleVideo);
            }
        });
        divider(ui);
        setting_row(ui, "Video quality", Some("Music videos play this sharp, or as close below it as the video comes. 1080p takes about three times the work of 720p, which a slower computer may not keep up with."), |ui| {
            let label = |h: u32| format!("{h}p");
            let btn = dropdown_button(ui, &label(app.video_quality), 120.0, "Video quality");
            egui::Popup::menu(&btn).show(|ui| {
                ui.set_width(120.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.add_space(4.0);
                for h in crate::ui::VIDEO_QUALITIES {
                    if option_row(ui, &label(h), h == app.video_quality).clicked() {
                        crate::ui::nowplaying::set_video_quality(app, h);
                        ui.close();
                    }
                }
            });
        });
        divider(ui);
        setting_row(ui, "Hide videos in search", Some("Only songs, albums, artists and playlists in search results."), |ui| {
            toggle(ui, &mut app.hide_search_videos, "Hide videos in search");
        });
        divider(ui);
        setting_row(ui, "Show comments", Some("A Comments tab in now playing, beside Up next and Lyrics: what people say about the song, Top or Newest, with replies. Signed in, you can comment, reply and like too."), |ui| {
            if toggle(ui, &mut app.show_comments, "Show comments").changed() && !app.show_comments && app.np_tab == crate::ui::NpTab::Comments {
                app.np_tab = crate::ui::NpTab::Art;
            }
        });
        divider(ui);
        setting_row(ui, "Automix", Some("Slide from one song into the next the way a DJ would: both hold their level for a moment, then swap in one smooth move, instead of a straight fade. The mix picks its own length, in phrases of 8 or 16 bars (16 on long songs), following the beat it hears."), |ui| {
            if toggle(ui, &mut app.automix, "Automix").changed() {
                app.set_crossfade();
            }
        });
        if !app.automix {
            divider(ui);
            // Off (and shown off) while crossfade is on: songs overlap rather than chaining end to end.
            ui.add_enabled_ui(!app.crossfade, |ui| {
                setting_row(ui, "Gapless playback", Some("Play consecutive songs without a pause between them, for albums and live sets that run together."), |ui| {
                    let mut on = !app.crossfade && app.gapless;
                    if toggle(ui, &mut on, "Gapless playback").changed() {
                        app.gapless = on;
                        app.set_gapless();
                    }
                });
            });
            divider(ui);
            setting_row(ui, "Crossfade songs", Some("Blend the end of each song into the start of the next."), |ui| {
                if toggle(ui, &mut app.crossfade, "Crossfade songs").changed() {
                    app.set_crossfade();
                }
            });
            if app.crossfade {
                divider(ui);
                setting_row(ui, "Crossfade length", None, |ui| {
                    if seconds_slider(ui, &mut app.crossfade_secs, 1..=crate::ui::CROSSFADE_MAX, "Crossfade length").changed() {
                        app.set_crossfade();
                    }
                });
            }
        }
        divider(ui);
        setting_row(ui, "Skip silence at the end", Some("When a song goes quiet for a few seconds in its second half, go on to the next one. Skips long silent endings and the hidden tracks after them."), |ui| {
            if toggle(ui, &mut app.skip_silence, "Skip silence at the end").changed() {
                app.audio.set_skip_silence(app.skip_silence);
            }
        });
        divider(ui);
        setting_row(ui, "Skip non-music parts", Some("Jump over talking, skits and sponsor breaks in music videos, as marked by the SponsorBlock community. Album songs don't have any."), |ui| {
            if toggle(ui, &mut app.sponsorblock, "Skip non-music parts").changed() {
                app.request_segments();
            }
        });
        divider(ui);
        setting_row(ui, "Hide explicit songs", Some("Leave songs marked E out of lists, search, the queue and autoplay. Ones already playing finish."), |ui| {
            if toggle(ui, &mut app.hide_explicit, "Hide explicit songs").changed() {
                app.set_hide_explicit();
            }
        });
        divider(ui);
        setting_row(ui, "Show podcasts", Some("Podcast shows and episodes: a Podcasts filter on Home, in search results, and the ones you've saved in your library."), |ui| {
            if toggle(ui, &mut app.show_podcasts, "Show podcasts").changed() {
                app.set_show_podcasts();
            }
        });
        divider(ui);
        // Only with hiding on: it's off (and shown off) until then.
        ui.add_enabled_ui(app.hide_explicit, |ui| {
            setting_row(ui, "Use YouTube's Restricted Mode", Some("Stricter: YouTube also leaves out whatever else it finds mature, not just explicit songs. Applies to pages loaded from now on."), |ui| {
                let mut on = app.hide_explicit && app.restricted_mode;
                if toggle(ui, &mut on, "Use YouTube's Restricted Mode").changed() {
                    app.restricted_mode = on;
                    app.set_hide_explicit();
                }
            });
        });
    });
    settings_equalizer(app, ui);
    settings_tempo(app, ui);
    settings_ratings(app, ui);
}

pub(in crate::ui) fn settings_tempo(app: &mut App, ui: &mut Ui) {
    let jam = app.jam.active();
    settings_section(ui, "Playback speed", None, jam.then_some(TEMPO_IN_JAM), |ui| {
        setting_row(ui, "Playback speed", Some("Play songs faster or slower, also from a button in the player bar. Lyrics stay in time. Back to 1× each time MusicBro starts."), |ui| {
            toggle(ui, &mut app.tempo_on, "Playback speed");
        });
        ui.add_enabled_ui(app.tempo_on && !jam, |ui| {
            use crate::audio::tempo::{MAX_SPEED, MIN_SPEED};
            divider(ui);
            setting_row(ui, "Speed", None, |ui| {
                step_slider(ui, &mut app.speed, (MIN_SPEED, MAX_SPEED, 0.05), Some(1.0), times, "Speed");
            });
            divider(ui);
            setting_row(ui, "Keep the pitch", Some("Faster or slower without sounding higher or lower. Off, the pitch changes with the speed, like a record."), |ui| {
                toggle(ui, &mut app.keep_pitch, "Keep the pitch");
            });
        });
    });
}

/// Settings › Playback › Song ratings: the like half of YouTube Music's ratings, read
/// and shown without the fork's removed dislikes.
pub(in crate::ui) fn settings_ratings(app: &mut App, ui: &mut Ui) {
    settings_section(ui, "Song ratings", None, None, |ui| {
        let ratings = &mut app.rating_settings;
        for (i, (title, description, value)) in [
            ("Rating stars in song lists", "Show the like star beside the duration. Hover over an unrated song to reveal it.", &mut ratings.list_icons),
            ("Safe liked songs", "Hold the star to remove a like.", &mut ratings.confirm_unlike),
            ("Like removal notifications", "Show an Undo button before sending the removal to YouTube Music.", &mut ratings.unlike_notices),
        ].into_iter().enumerate() {
            if i != 0 {
                divider(ui);
            }
            setting_row(ui, title, Some(description), |ui| {
                toggle(ui, value, title);
            });
        }
        divider(ui);
        setting_row(ui, "Hold to remove like", None, |ui| {
            ui.add_enabled_ui(ratings.confirm_unlike, |ui| {
                use crate::ui::ratings::{DEFAULT_UNLIKE_MS, MAX_UNLIKE_MS, MIN_UNLIKE_MS};
                let font = egui::TextStyle::Body.resolve(ui.style());
                let width = ui.painter().layout_no_wrap("8888 ms".to_owned(), font, theme::text()).size().x;
                ui.add_sized(vec2(width, 26.0), egui::Label::new(format!("{:.0} ms", ratings.unlike_hold_ms)).halign(egui::Align::RIGHT));
                slider_track(ui, &mut ratings.unlike_hold_ms, (MIN_UNLIKE_MS, MAX_UNLIKE_MS, 50.0), Some(DEFAULT_UNLIKE_MS), 112.0, "Hold to remove like");
            });
        });
    });
}

pub(in crate::ui) const TEMPO_IN_JAM: &str = "Back to normal while you're in a jam, so everyone hears the same song.";

/// A speed as it's shown: 1×, 1.5×, 1.25×.
pub(in crate::ui) fn times(v: f32) -> String {
    format!("{}×", (v * 100.0).round() / 100.0)
}

/// Settings › Playback › Equalizer: ten bands, presets, and the curve they make drawn
/// behind the sliders. Shapes only what you hear: not downloads, or what others in a jam
/// hear.
pub(in crate::ui) fn settings_equalizer(app: &mut App, ui: &mut Ui) {
    use crate::audio::eq;
    settings_section(ui, "Equalizer", None, None, |ui| {
        setting_row(ui, "Equalizer", Some("Shape the sound from deep bass to treble, on everything MusicBro plays. Only what you hear changes: not downloads, or what others in a jam hear."), |ui| {
            if toggle(ui, &mut app.eq_on, "Equalizer").changed() {
                app.set_eq();
            }
        });
        ui.add_enabled_ui(app.eq_on, |ui| {
            divider(ui);
            setting_row(ui, "Preset", None, |ui| {
                let btn = dropdown_button(ui, eq::preset_name(&app.eq_gains).unwrap_or("Custom"), 180.0, "Equalizer preset");
                let mut pick = None;
                egui::Popup::menu(&btn).show(|ui| {
                    ui.set_width(200.0);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    ui.add_space(4.0);
                    for (name, gains) in &eq::PRESETS {
                        if option_row(ui, name, app.eq_gains == *gains).clicked() {
                            pick = Some(*gains);
                            ui.close();
                        }
                    }
                });
                if let Some(g) = pick {
                    app.eq_gains = g;
                    app.set_eq();
                }
            });
            if filter_show(ui, "Equalizer bands bass mids treble frequency slider") {
                divider(ui);
                if eq_bands(ui, &mut app.eq_gains) {
                    app.set_eq();
                }
            }
            divider(ui);
            setting_row(ui, "Prevent clipping", Some("Turn everything down by as much as the bands boost, so loud songs are less likely to crackle."), |ui| {
                if toggle(ui, &mut app.eq_no_clip, "Prevent clipping").changed() {
                    app.set_eq();
                }
            });
        });
    });
}

/// The equalizer's bands as vertical sliders, over the curve they make together.
/// Drag or click to set one, or double-click for 0 dB. True if one changed.
pub(in crate::ui) fn eq_bands(ui: &mut Ui, gains: &mut crate::audio::eq::Gains) -> bool {
    use crate::audio::eq::{BANDS, MAX_DB, response};
    const LABELS: [&str; 10] = ["31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];
    const NAMES: [&str; 10] = ["31 Hz", "62 Hz", "125 Hz", "250 Hz", "500 Hz", "1 kHz", "2 kHz", "4 kHz", "8 kHz", "16 kHz"];
    const GUTTER: f32 = 34.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 210.0), Sense::hover());
    let fade = if ui.is_enabled() { 1.0 } else { 0.45 };
    let accent = ui.ctx().data(|d| d.get_temp::<Color32>(egui::Id::new("accent"))).unwrap_or(theme::RED);
    let p = ui.painter();
    let top = rect.top() + 26.0;
    let bottom = rect.bottom() - 30.0;
    let mid = (top + bottom) / 2.0;
    let y_of = |db: f32| mid - db / MAX_DB * (bottom - top) / 2.0;
    let col_w = (rect.width() - GUTTER) / BANDS.len() as f32;
    let x_of = |i: f32| rect.left() + GUTTER + col_w * (i + 0.5);
    for (db, text) in [(MAX_DB, "+12"), (0.0, "0"), (-MAX_DB, "\u{2212}12")] {
        p.text(pos2(rect.left(), y_of(db)), Align2::LEFT_CENTER, text, theme::regular(11.5), theme::with_alpha(theme::text_dim(), fade));
    }
    p.line_segment([pos2(x_of(-0.5), mid), pos2(x_of(9.5), mid)], egui::Stroke::new(1.0, theme::glass(0.10 * fade)));
    // Bands are an octave apart, so evenly spaced columns sit on a log frequency axis.
    // The curve can go a little past ±12 between bands; it runs off the top rather than
    // flattening there and hiding it. It's drawn from the first band to the last: past
    // them it only shows the filters' tails, which the sliders don't set.
    let db_at = response(gains);
    let curve: Vec<egui::Pos2> = (0..=180)
        .map(|k| {
            let i = 9.0 * k as f32 / 180.0;
            pos2(x_of(i), y_of(db_at(BANDS[0] * 2f32.powf(i))))
        })
        .collect();
    ui.painter_at(rect).add(egui::Shape::line(curve, egui::Stroke::new(2.0, theme::with_alpha(accent, 0.55 * fade))));
    let mut changed = false;
    for (i, g) in gains.iter_mut().enumerate() {
        let x = x_of(i as f32);
        // Just the track and a knob's reach past its ends, so clicking a label doesn't
        // send the band to the bottom.
        let col = Rect::from_min_max(pos2(x - col_w / 2.0, top - 8.0), pos2(x + col_w / 2.0, bottom + 8.0));
        let mut resp = ui.interact(col, ui.id().with(("eq-band", i)), Sense::click_and_drag());
        let name = NAMES[i];
        let old = *g;
        if resp.double_clicked() {
            *g = 0.0;
        } else if let Some(pos) = resp.interact_pointer_pos()
            && (resp.dragged() || resp.clicked())
        {
            *g = (((mid - pos.y) / ((bottom - top) / 2.0) * MAX_DB * 2.0).round() / 2.0).clamp(-MAX_DB, MAX_DB);
        }
        if *g != old {
            changed = true;
            resp.mark_changed();
        }
        let value = *g;
        resp.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), value as f64, name));
        let resp = resp.on_hover_cursor(egui::CursorIcon::ResizeVertical);
        let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered() || resp.dragged() || resp.has_focus(), 0.12);
        let track = Rect::from_center_size(pos2(x, mid), vec2(4.0, bottom - top));
        p.rect_filled(track, 2.0, theme::glass(0.15 * fade));
        let knob = pos2(x, y_of(value));
        p.rect_filled(Rect::from_two_pos(pos2(x - 2.0, mid), pos2(x + 2.0, knob.y)), 2.0, theme::with_alpha(accent, fade));
        p.circle_filled(knob + vec2(0.0, 1.0), 7.0 + h, theme::shade(0.25 * fade));
        p.circle_filled(knob, 7.0 + h, theme::with_alpha(Color32::WHITE, fade));
        if h > 0.0 {
            let text = match value {
                0.0 => "0 dB".to_owned(),
                v if v > 0.0 => format!("+{v} dB"),
                v => format!("\u{2212}{} dB", -v),
            };
            p.text(pos2(x, rect.top() + 9.0), Align2::CENTER_CENTER, text, theme::semibold(12.0), theme::with_alpha(theme::text(), h * fade));
        }
        p.text(pos2(x, rect.bottom() - 12.0), Align2::CENTER_CENTER, LABELS[i], theme::regular(12.0), theme::with_alpha(theme::text_dim(), fade));
    }
    changed
}

/// The addon list: one line per addon with its on/off switch and its Test, and
/// "+ Add a source" below it that opens a fresh line for the next one. Test
/// health-checks the link (BitChord's source editor's Test, [`crate::hires::Client::probe`]),
/// whether or not it's saved. A switched-off addon stays in the list, but no song
/// is looked up on it.
pub(in crate::ui) fn bitchord_addons_editor(app: &mut App, ui: &mut Ui) {
    let mut edited = false;
    let mut remove = None;
    // ↑/↓ through the list: the song asks the addons in this order, so an addon moved
    // up is asked first (the same priority the sources list above orders by).
    let mut swap = None;
    for i in 0..app.hires_sources.len() {
        let link = app.hires_sources[i].trim().to_owned();
        // One addon: switch, field, Test and × are one unit in a search.
        if !filter_show(ui, &format!("MusicBro addon {link} test")) {
            continue;
        }
        ui.horizontal(|ui| {
            let mut on = app.hires_enabled.get(i).copied().unwrap_or(true);
            if toggle(ui, &mut on, "Addon on").changed() {
                if let Some(slot) = app.hires_enabled.get_mut(i) {
                    *slot = on;
                }
                app.backend.set_hires_source(&live_sources(app));
            }
            ui.add_space(6.0);
            let field_w = (ui.available_width() - 150.0).max(120.0);
            ui.allocate_ui_with_layout(vec2(field_w, 42.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(field_w);
                if crate::ui::text_field(ui, "", &mut app.hires_sources[i], false, "https://your-addon.example").changed() {
                    edited = true;
                }
            });
            hires_test_button(app, ui, &link);
            // Priority: up and down through the addon list.
            if widgets::icon_button(ui, icon::CHEVRON_UP, 11.0, "Move this addon up", false).clicked()
                && i > 0
            {
                swap = Some((i - 1, i));
            }
            if widgets::icon_button(ui, icon::CHEVRON_DOWN, 11.0, "Move this addon down", false).clicked()
                && i + 1 < app.hires_sources.len()
            {
                swap = Some((i, i + 1));
            }
            if widgets::icon_button(ui, icon::X, 14.0, "Remove source", false).clicked() {
                remove = Some(i);
            }
        });
        hires_test_line(app, ui, &link);
        ui.add_space(6.0);
    }
    if let Some((a, b)) = swap {
        // The tests' verdicts are keyed by the links themselves, so they follow their
        // link to its new place; only the list order and the switches move.
        app.hires_sources.swap(a, b);
        if a < app.hires_enabled.len() && b < app.hires_enabled.len() {
            app.hires_enabled.swap(a, b);
        }
        edited = true;
    }
    if let Some(i) = remove {
        let gone = app.hires_sources.remove(i);
        if i < app.hires_enabled.len() {
            app.hires_enabled.remove(i);
        }
        app.hires_tests.remove(gone.trim());
        edited = true;
    }
    if edited {
        // One row per distinct link: an exact repeat of one already listed is dropped
        // (it would fire duplicate searches and streams at one server, which is how a
        // working source starts answering 502). A different link on the same host is a
        // separate source the user asked for and stays.
        let mut seen = std::collections::HashSet::new();
        let mut i = 0;
        while i < app.hires_sources.len() {
            let key = app.hires_sources[i].trim().to_owned();
            if !key.is_empty() && !seen.insert(key) {
                app.hires_sources.remove(i);
                if i < app.hires_enabled.len() {
                    app.hires_enabled.remove(i);
                }
            } else {
                i += 1;
            }
        }
        app.backend.set_hires_source(&live_sources(app));
    }
    if app.hires_adding {
        if filter_show(ui, "MusicBro addon add a source link test") {
            let resp = crate::ui::text_field(ui, "", &mut app.hires_draft, false, "https://your-addon.example");
            if app.hires_focus {
                resp.request_focus();
                app.hires_focus = false;
            }
            // Test before the link is even saved: finding out here beats finding out the
            // first time a song would have used it (the editor's Test beside Save).
            let typed = app.hires_draft.trim().to_owned();
            ui.horizontal(|ui| {
                hires_test_button(app, ui, &typed);
                if typed.is_empty() {
                    ui.label(RichText::new("Enter a link, then Test it or press Enter to add it.").font(theme::regular(12.5)).color(theme::text_faint()));
                }
            });
            hires_test_line(app, ui, &typed);
            // Enter commits without needing to click away; clicking elsewhere does too.
            let enter = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if resp.lost_focus() || enter {
                let link = app.hires_draft.trim().to_owned();
                if !link.is_empty() && !app.hires_sources.iter().any(|s| s.trim() == link) {
                    app.hires_sources.push(link);
                    app.hires_enabled.push(true);
                    app.backend.set_hires_source(&live_sources(app));
                }
                app.hires_draft.clear();
                app.hires_adding = false;
            }
            ui.add_space(6.0);
        }
    } else if filter_show(ui, "MusicBro addon add a source") && pill(ui, "+  Add a source", None, false).clicked() {
        app.hires_adding = true;
        app.hires_focus = true;
        app.hires_draft.clear();
    }
}

/// The Test pill for one source link (saved or still being typed): empty links can't be
/// probed, a running probe spins, and a re-Test asks again.
pub(in crate::ui) fn hires_test_button(app: &mut App, ui: &mut Ui, link: &str) {
    let empty = link.is_empty();
    if empty {
        ui.add_space(ui.available_width().min(76.0));
        return;
    }
    let slot = app.hires_tests.entry(link.to_owned()).or_default().clone();
    let state = slot.lock().unwrap().clone();
    if matches!(state, Some(None)) {
        ui.add_space(ui.available_width().min(76.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spinner();
        });
        return;
    }
    if pill(ui, "Test", None, false).clicked() {
        *slot.lock().unwrap() = Some(None);
        let (slot, http, link) = (slot, app.backend.http(), link.to_owned());
        app.backend.spawn(async move {
            let health = crate::hires::probe_link(&link, &http).await;
            *slot.lock().unwrap() = Some(Some((health.good(), health.message().to_owned())));
        });
    }
}

/// The verdict line under one source's row, colored like the sources list's status line:
/// green when the probe reached a working addon, red when the addon (or the link) is
/// wrong, dimmed gray while it asks.
pub(in crate::ui) fn hires_test_line(app: &App, ui: &mut Ui, link: &str) {
    let Some(state) = app.hires_tests.get(link).and_then(|s| s.lock().unwrap().clone()) else { return };
    let Some((good, msg)) = state else { return };
    let color = if good { theme::GREEN } else { theme::RED };
    let label = if good { format!("{msg}") } else { format!("Didn't work: {msg}") };
    ui.label(RichText::new(label).font(theme::regular(12.5)).color(color));
}

/// The non-empty, switched-on links as one newline-separated list, the way the backend
/// reads them. A row's link edits are saved whether its switch is on or not; only the
/// on ones reach the backend.
pub(in crate::ui) fn live_sources(app: &App) -> String {
    app.hires_sources.iter().enumerate().filter(|(i, s)| {
        let on = app.hires_enabled.get(*i).copied().unwrap_or(true);
        on && !s.trim().is_empty()
    }).map(|(_, s)| s.trim()).collect::<Vec<_>>().join("\n")
}

/// Settings › Music sources: the providers ported from Mochy-Music. When one has the
/// song, its copy plays instead of YouTube's, and its quality shows in the player.
/// The page reads one way: how a song plays, then the sources in the order they're
/// asked — each with its own settings under its row, like every other — then the
/// servers themselves.
pub(in crate::ui) fn settings_sources(app: &mut App, ui: &mut Ui) {
    settings_section(ui, "How songs play", None, Some("Every source on this page plays by these, whichever one a song comes from."), |ui| {
        setting_row(ui, "Prefer Dolby Atmos", Some("Ask the addons for a Dolby Atmos copy when they offer one. Falls back to the best stereo copy when the stream's codec can't be decoded."), |ui| {
            if toggle(ui, &mut app.prefer_atmos, "Prefer Dolby Atmos").changed() {
                app.backend.set_prefer_atmos(app.prefer_atmos);
            }
        });
        divider(ui);
        setting_row(ui, "Play YouTube first, upgrade after", Some("Start every song from YouTube at once and swap in the hi-res copy in place when an addon answers, instead of waiting for the addons before the song starts."), |ui| {
            if toggle(ui, &mut app.disable_direct_stream, "Play YouTube first, upgrade after").changed() {
                app.backend.set_disable_direct_stream(app.disable_direct_stream);
            }
        });
        divider(ui);
        setting_row(ui, "Stats for nerds", Some("Show the codec, sample rate and bitrate of what's playing at the foot of the cover in Now playing, whatever the source."), |ui| {
            toggle(ui, &mut app.show_nerd_stats, "Stats for nerds");
        });
    });
    settings_section(ui, "Source priority", None, Some("The first source in this list that has the song plays its own copy; when none does, YouTube Music plays as usual. The arrows beside a source's switch move it up and down."), |ui| {
        for i in 0..app.source_order.len() {
            let kind = app.source_order[i];
            if i > 0 {
                divider(ui);
            }
            ui.horizontal(|ui| {
                setting_row(ui, kind.label(), Some(source_blurb(kind)), |ui| {
                    let mut on = match kind {
                        crate::backend::MusicSource::Addons => app.addons_on,
                        crate::backend::MusicSource::MonoServers => app.mono_servers_on,
                        crate::backend::MusicSource::Monochrome => app.monochrome,
                        crate::backend::MusicSource::JioSaavn => app.jiosaavn,
                        crate::backend::MusicSource::Youtube => app.youtube_on,
                    };
                    if toggle(ui, &mut on, kind.label()).changed() {
                        match kind {
                            crate::backend::MusicSource::Addons => app.addons_on = on,
                            crate::backend::MusicSource::MonoServers => app.mono_servers_on = on,
                            crate::backend::MusicSource::Monochrome => app.monochrome = on,
                            crate::backend::MusicSource::JioSaavn => app.jiosaavn = on,
                            crate::backend::MusicSource::Youtube => app.youtube_on = on,
                        }
                        app.apply_sources();
                    }
                    ui.add_space(8.0);
                    // The arrows live beside the switch: up and down through the order.
                    if widgets::icon_button(ui, icon::CHEVRON_UP, 11.0, "Move this source up", false).clicked()
                        && i > 0
                    {
                        app.source_order.swap(i - 1, i);
                        app.apply_sources();
                    }
                    if widgets::icon_button(ui, icon::CHEVRON_DOWN, 11.0, "Move this source down", false).clicked()
                        && i + 1 < app.source_order.len()
                    {
                        app.source_order.swap(i, i + 1);
                        app.apply_sources();
                    }
                });
            });
            // The built-in streamer's check, under its own row: its own unit in a search.
            if kind == crate::backend::MusicSource::Monochrome && filter_show(ui, "Monochrome test connection") {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let slot = app.monochrome_test.clone();
                    let state = slot.lock().unwrap().clone();
                    if matches!(state, Some(None)) {
                        ui.add_space(ui.available_width().min(76.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spinner();
                        });
                    } else if pill(ui, "Test", None, false).clicked() {
                        *slot.lock().unwrap() = Some(None);
                        let (slot, http) = (slot, app.backend.http());
                        app.backend.spawn(async move {
                            let (good, msg) = crate::providers::probe_monochrome(&http, crate::providers::MONO_STREAMER).await;
                            *slot.lock().unwrap() = Some(Some((good, msg)));
                        });
                    }
                });
                test_line(ui, &app.monochrome_test.lock().unwrap().clone());
                ui.add_space(10.0);
            }
            // JioSaavn's own settings, under its row the same way: its stream quality and
            // its check, one unit in a search. Which quality plays is the row's say above.
            if kind == crate::backend::MusicSource::JioSaavn && filter_show(ui, "JioSaavn stream quality test connection") {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let btn = dropdown_button(ui, app.jiosaavn_quality.label(), 200.0, "JioSaavn stream");
                    egui::Popup::menu(&btn).show(|ui| {
                        ui.set_width(200.0);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        ui.add_space(4.0);
                        for quality in crate::providers::SaavnQuality::ALL {
                            if option_row(ui, quality.label(), app.jiosaavn_quality == quality).clicked() {
                                app.jiosaavn_quality = quality;
                                app.backend.set_saavn_quality(quality);
                                ui.close();
                            }
                        }
                        ui.add_space(4.0);
                    });
                    let slot = app.saavn_test.clone();
                    let state = slot.lock().unwrap().clone();
                    if matches!(state, Some(None)) {
                        ui.spinner();
                    } else if pill(ui, "Test", None, false).clicked() {
                        *slot.lock().unwrap() = Some(None);
                        let (slot, http) = (slot, app.backend.http());
                        app.backend.spawn(async move {
                            let (good, msg) = crate::providers::probe_saavn(&http).await;
                            *slot.lock().unwrap() = Some(Some((good, msg)));
                        });
                    }
                });
                test_line(ui, &app.saavn_test.lock().unwrap().clone());
                ui.add_space(10.0);
            }
        }
    });
    settings_provider_add(app, ui);
    settings_sources_lists(app, ui);
}

/// One source's row: what it is and what turning it off means.
pub(in crate::ui) fn source_blurb(kind: crate::backend::MusicSource) -> &'static str {
    match kind {
        crate::backend::MusicSource::Addons => "The MusicBro addon servers below: links that serve hi-res copies of songs, compatible with MusicBro modules.",
        crate::backend::MusicSource::MonoServers => "Monochrome-format servers you've added below. A link's kind is found when its first search runs.",
        crate::backend::MusicSource::Monochrome => "Monochrome's own track streamer: lossless FLAC, no account needed, no setup.",
        crate::backend::MusicSource::JioSaavn => "JioSaavn's catalog in AAC up to 320 kbps, no account needed. Strongest on Indian music; it misses many big international labels.",
        crate::backend::MusicSource::Youtube => "YouTube Music itself, where every song ends up when the sources above it have no copy. Switching it off leaves only the sources above.",
    }
}
