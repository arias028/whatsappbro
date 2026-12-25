//! Page bodies. Every page fades and slides in when navigated to.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use egui::{Align2, Color32, Rect, RichText, Sense, Ui, Vec2, pos2, vec2};

use super::arrive;
use super::row_drag;
use super::widgets::{self, RowOpts, card, chip, h_scroll, named, paint_cover, pill, shelf_header, shelf_header_ext, track_row, video_card};
use super::{Action, App, Dialog, HomeRows, LibTab, Page, ProviderVerdicts, Selection};
use crate::backend::{PlaylistSort, compact};
use crate::model::{Card, ShelfKind, Target, Track};
use crate::theme::{self, icon};

pub(super) const CARD: f32 = 180.0;

/// The central panel's left inset (its frame, in `mod.rs`), which full-bleed art —
/// the artist's banner, home's hero — paints across to reach the sidebar's edge.
pub(crate) const PAGE_INSET: i8 = 28;

/// How many tiles Apple fits across a feed row at this content width. The site
/// measures from its own viewport, which includes the navigation column this page
/// already sits past.
mod sections;
mod settings_extra;
pub(super) use sections::*;
pub(super) use settings_extra::*;

pub(super) fn feed_columns(width: f32, square: bool) -> usize {
    let viewport = width + 260.0;
    match square {
        true if viewport < 1260.0 => 4,
        true if viewport < 1580.0 => 5,
        true => 6,
        false if viewport < 1260.0 => 2,
        false if viewport < 1580.0 => 3,
        false => 4,
    }
}

/// One tile of an Apple feed row: a share of the content on wide windows (the
/// site's own breakpoints), and below them as many whole tiles as the width
/// holds. The site's fixed narrow tile left a stub of the next card hanging off
/// the edge, with room for a whole one beside it; tiling leaves neither.
pub(super) fn feed_tile(ui: &Ui, square: bool) -> f32 {
    let width = ui.available_width();
    let min = if square { 144.0 } else { 240.0 };
    if width >= 1024.0 {
        let cols = feed_columns(width, square);
        return ((width - 20.0 * (cols - 1) as f32) / cols as f32).max(min);
    }
    let cols = (((width + 20.0) / (min + 20.0)).floor() as usize).max(1);
    (width - 20.0 * (cols - 1) as f32) / cols as f32
}

pub fn page(app: &mut App, ui: &mut Ui, now: f64) {
    arrive::page(ui.ctx(), app.page_changed);
    let t = theme::ease_out(((now - app.page_changed) / 0.32) as f32);
    if t < 1.0 {
        // The fade-in finishes even when nothing else is drawing frames.
        ui.ctx().request_repaint();
    }
    ui.set_opacity(0.15 + 0.85 * t);
    let page = app.page.clone();
    // Each page (each album, each search) keeps its own scroll position.
    let mut area = egui::ScrollArea::vertical().id_salt(("page", &page)).auto_shrink(false);
    // At the window's right edge: clear of where it resizes the window.
    ui.spacing_mut().scroll.bar_outer_margin += super::titlebar::edge_inset();
    // And below the window buttons at the top right, which its strip would cross.
    let outer = ui.max_rect();
    let bar_top = super::titlebar::buttons_rect(ui.ctx()).map_or(0.0, |b| b.height());
    area = area.scroll_bar_rect(Rect::from_min_max(pos2(outer.left(), outer.top() + bar_top), outer.max));
    // Dev hook: YTM_SCROLL=<px> pins the page scroll, for screenshots of lower sections.
    if let Some(y) = super::dev_var("YTM_SCROLL").and_then(|v| v.parse::<f32>().ok()) {
        area = area.vertical_scroll_offset(y);
    }
    // Settings manages its own scrolling, so its list of categories stays put while one
    // of them scrolls.
    if page == Page::Settings {
        settings(app, ui);
        return;
    }
    let out = area.show(ui, |ui| {
        ui.set_max_width((ui.available_width() - 20.0).max(0.0));
        ui.add_space(18.0 * (1.0 - t));
        match &page {
            Page::Home => home(app, ui, now),
            Page::New => new(app, ui, now),
            Page::Mood(p) => mood(app, ui, p, now),
            Page::Search(q) => search(app, ui, q, now),
            Page::Album(id) | Page::Playlist(id) => collection(app, ui, id, now),
            Page::Artist(id) => artist(app, ui, id, now),
            Page::ArtistShelf { artist, title } => artist_shelf(app, ui, artist, title, now),
            Page::Library(tab) => library(app, ui, *tab, now),
            Page::Downloads => downloads(app, ui, now),
            Page::Settings => {}
            Page::Transfer => super::transfer::page(app, ui, now),
            Page::Jam => super::jam::page(app, ui),
        }
        // Room to scroll the last rows clear of the player's frosted strip.
        ui.add_space(96.0);
    });
    selection_bar(app, ui.ctx(), &page, out.inner_rect);
    // Infinite scroll on home: fetch the next shelves when nearing the bottom.
    if page == Page::Home {
        let remaining = out.content_size.y - (out.state.offset.y + out.inner_rect.height());
        if let Some(h) = &mut app.home {
            // A failed fetch reports nothing (it's a quiet request): allow a retry later.
            if h.loading_more.is_some_and(|t| now - t > 20.0) {
                h.loading_more = None;
            }
            if remaining < 700.0 && h.loading_more.is_none()
                && let Some(token) = h.continuation.clone()
            {
                h.loading_more = Some(now);
                app.backend.request(crate::backend::Req::HomeMore(token));
            }
        }
    }
}

/// What every song row needs from the app, gathered once per frame.
pub(super) struct Rows {
    pub(super) current: Option<String>,
    pub(super) playing: bool,
    pub(super) accent: Color32,
    pub(super) now: f64,
    pub(super) hide_explicit: bool,
}

impl Rows {
    pub(super) fn new(app: &App, now: f64) -> Self {
        Self {
            current: app.current_id().map(str::to_owned),
            playing: app.audio.status.playing.load(Ordering::Relaxed),
            accent: app.accent_color(),
            now,
            hide_explicit: app.hide_explicit,
        }
    }

    /// `t` is listed: it isn't an explicit song while those are hidden.
    pub(super) fn shows(&self, t: &Track) -> bool {
        !(self.hide_explicit && t.explicit)
    }

    pub(super) fn opts(&self, liked: &HashSet<String>, t: &Track, number: Option<usize>, show_album: bool) -> RowOpts {
        RowOpts {
            number,
            rank: false,
            show_album,
            current: self.current.as_deref() == Some(t.id.as_str()),
            playing: self.playing,
            accent: self.accent,
            time: self.now,
            liked: liked.contains(&t.id),
            added_by: None,
            pick: false,
            selected: None,
            remove: None,
            hide_duration_hover: false,
        }
    }
}

/// A page's data hasn't arrived: shimmering placeholders while it loads, a retry if the
/// request failed.
pub(super) fn placeholder(app: &mut App, ui: &mut Ui, now: f64, rows: usize, card: f32) {
    if app.load_failed {
        ui.add_space(40.0);
        ui.label(RichText::new("Couldn't load this page").color(theme::text_dim()));
        ui.add_space(12.0);
        if pill(ui, "Try again", None, false).clicked() {
            app.refresh();
        }
    } else {
        widgets::skeleton(ui, now, rows, card);
    }
}

/// What a collection header's round buttons draw: a font glyph, or the three dots.
pub(super) enum CircleGlyph {
    Char(char),
    More,
}

/// A round glass action on a collection header (shuffle, search, more).
pub(super) fn circle_action(ui: &mut Ui, glyph: CircleGlyph, name: &str, active: bool) -> egui::Response {
    // Same 38 px height as the Play pill beside it, so the row shares one centre line.
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::click());
    let resp = named(resp, name).on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered() || open, 0.15);
    let press = if resp.is_pointer_button_down_on() { 18.3 } else { 19.0 };
    ui.painter().circle_filled(rect.center(), press, theme::glass(0.10 + 0.09 * h));
    let color = theme::lerp_color(theme::text_dim(), theme::text(), h.max(active as u8 as f32));
    match glyph {
        CircleGlyph::Char(g) => widgets::icon_at(ui, rect.center(), g, 16.0, color),
        CircleGlyph::More => {
            for i in -1..=1 {
                ui.painter().circle_filled(rect.center() + vec2(i as f32 * 5.2, 0.0), 1.8, color);
            }
        }
    }
    resp
}

/// A page's main Play button. Shows Pause while this page's album / playlist / artist
/// is playing, and toggles instead of restarting when it's already loaded.
pub(super) fn play_pill(ui: &mut Ui, acts: &mut Vec<Action>, target: &Target, tracks: &[Track], order: Option<&[usize]>) {
    let active = widgets::active_state(ui, target);
    let (label, glyph) = if active == Some(true) { ("Pause", icon::PAUSE) } else { ("Play", icon::PLAY) };
    if pill(ui, label, Some(glyph), true).clicked() {
        if active.is_some() {
            acts.push(Action::TogglePlay);
        } else if !tracks.is_empty() {
            // All of it from the top, in the order it's sorted.
            let plays = match order {
                Some(o) => o.iter().map(|&i| tracks[i].clone()).collect(),
                None => tracks.to_vec(),
            };
            acts.push(Action::Play(plays, 0));
        }
    }
}

pub(super) fn card_row(ui: &mut Ui, id: &str, title: &str, cards: &[Card], acts: &mut Vec<Action>) {
    if cards.is_empty() {
        return;
    }
    let g = arrive::group(ui, id);
    let (l, r) = arrive::item(ui, g, 0, 10.0, |ui| shelf_header(ui, title, None, None, Some(widgets::shelf_arrows(ui, id, false))));
    let nudge = r as i32 - l as i32;
    let tile = feed_tile(ui, true);
    h_scroll(ui, id, nudge, cards.len(), tile, 20.0, |ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        for (i, c) in cards.iter().enumerate() {
            arrive::item(ui, g, 1 + i, 16.0, |ui| card(ui, c, tile, false, None, acts));
        }
    });
}

/// A shelf of Mochy's concert cards: video frames a little wider than tall, the
/// title and who it's by over a scrim at the top. Empty shelves leave no gap.
pub(super) fn video_row(ui: &mut Ui, id: &str, title: &str, cards: &[Card], acts: &mut Vec<Action>) {
    if cards.is_empty() {
        return;
    }
    let g = arrive::group(ui, id);
    let (l, r) = arrive::item(ui, g, 0, 10.0, |ui| shelf_header(ui, title, None, None, Some(widgets::shelf_arrows(ui, id, false))));
    let nudge = r as i32 - l as i32;
    // four across a wide window, the frames keeping the phone card's proportions;
    // on a narrower one, fewer and wider rather than a frame cut off at the edge
    let width = ui.available_width();
    let mut cols = 4.0;
    while cols > 1.0 && (width - 20.0 * (cols - 1.0)) / cols < 240.0 {
        cols -= 1.0;
    }
    let tile = ((width - 20.0 * (cols - 1.0)) / cols).min(330.0).min(width - 40.0);
    h_scroll(ui, id, nudge, cards.len(), tile, 20.0, |ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        for (i, c) in cards.iter().enumerate() {
            arrive::item(ui, g, 1 + i, 16.0, |ui| video_card(ui, c, tile, acts));
        }
    });
}

/// A card shelf with a Show all on its header (`all`: there is more where this came
/// from, and `open` asks for it). The arrows stay: the shelf still scrolls sideways.
pub(super) fn card_row_all(ui: &mut Ui, id: &str, title: &str, cards: &[Card], all: bool, acts: &mut Vec<Action>, open: impl FnOnce() -> Action) {
    if cards.is_empty() {
        return;
    }
    let g = arrive::group(ui, id);
    let (l, r, show_all) = arrive::item(ui, g, 0, 10.0, |ui| widgets::shelf_header_ext(ui, title, None, None, Some(widgets::shelf_arrows(ui, id, false)), all));
    if show_all {
        acts.push(open());
    }
    let nudge = r as i32 - l as i32;
    let tile = feed_tile(ui, true);
    h_scroll(ui, id, nudge, cards.len(), tile, 20.0, |ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        for (i, c) in cards.iter().enumerate() {
            arrive::item(ui, g, 1 + i, 16.0, |ui| card(ui, c, tile, false, None, acts));
        }
    });
}

/// Songs laid out in columns of `rows`, scrolling sideways (Quick picks). Clicking a
/// song starts its radio. Returns whether the arrows reached the end, where there can be
/// `more` to bring in.
#[allow(clippy::too_many_arguments)]
pub(super) fn song_grid(ui: &mut Ui, rows_ctx: &Rows, liked: &HashSet<String>, acts: &mut Vec<Action>, id: &str, title: &str, strap: Option<&str>, tracks: &[Track], rows: usize, more: bool) -> bool {
    let g = arrive::group(ui, id);
    let (l, r) = arrive::item(ui, g, 0, 10.0, |ui| shelf_header(ui, title, strap, None, Some(widgets::shelf_arrows(ui, id, more))));
    let nudge = r as i32 - l as i32;
    let col_w = feed_tile(ui, false);
    let tracks: Vec<&Track> = tracks.iter().filter(|t| rows_ctx.shows(t)).collect();
    let mut picked = None;
    let (_, reached_end) = h_scroll(ui, id, nudge, tracks.len().div_ceil(rows.max(1)), col_w, 20.0, |ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        for (c, col) in tracks.chunks(rows.max(1)).enumerate() {
            ui.allocate_ui(vec2(col_w, rows as f32 * 60.0), |ui| {
                ui.set_width(col_w);
                ui.vertical(|ui| {
                    for (i, t) in col.iter().enumerate() {
                        let o = rows_ctx.opts(liked, t, None, false);
                        if arrive::item(ui, g, 1 + c + i, 10.0, |ui| track_row(ui, t, &o, acts)).clicked() {
                            picked = Some(c * rows + i);
                        }
                    }
                });
            });
        }
    });
    if let Some(i) = picked {
        acts.push(Action::Radio(Track::clone(tracks[i])));
    }
    reached_end
}

/// Where a song list lives: the page its selection belongs to, and whether it's your own
/// playlist (so songs can be taken out of it).
pub(super) struct ListCtx<'a> {
    pub(super) sel: &'a mut Selection,
    pub(super) page: &'a Page,
    pub(super) own: bool,
}

/// A long song list; only the rows on screen are built. Clicking one plays `tracks` from it,
/// or picks it while selecting: Ctrl-click picks one song, Shift-click a run of them.
#[allow(clippy::too_many_arguments)]
pub(super) fn list(ui: &mut Ui, rows: &Rows, liked: &HashSet<String>, tracks: &[Track], order: Option<&[usize]>, show_album: bool, number: impl Fn(usize, &Track) -> Option<usize>, cx: ListCtx, drag: &mut Option<row_drag::RowDrag>, drag_list: egui::Id, acts: &mut Vec<Action>) {
    let ListCtx { sel, page, own } = cx;
    let selecting = sel.on(page);
    let mods = ui.input(|i| i.modifiers);
    let count = order.map_or(tracks.len(), |o| o.len());
    let height = count as f32 * widgets::ROW_H + count.saturating_sub(1) as f32 * ui.spacing().item_spacing.y;
    let g = arrive::group_in(ui, ("list", page), height);
    widgets::visible_rows(ui, count, |ui, k| {
        let i = order.map_or(k, |o| o[k]);
        let t = &tracks[i];
        // Keyed on the song as well as the place: a song's open menu closes when the order
        // changes under it, instead of turning into another song's.
        ui.push_id(&t.id, |ui| {
            // Any song can be dragged onto a playlist in the sidebar.
            row_drag::grip(ui, drag, drag_list, i, t);
            let o = RowOpts {
                selected: selecting.then(|| sel.rows.contains(&i)),
                remove: own.then_some(i),
                ..rows.opts(liked, t, number(i, t), show_album)
            };
            if arrive::item(ui, g, k, 10.0, |ui| track_row(ui, t, &o, acts)).clicked() {
                if selecting || mods.command || mods.shift {
                    // A run of picks is of the rows on show, in their order on screen.
                    sel.pick(page, i, mods.shift, order);
                } else if let Some(o) = order {
                    // What's on show plays, in its order.
                    let plays: Vec<Track> = o.iter().map(|&r| tracks[r].clone()).collect();
                    acts.push(Action::Play(plays, k));
                } else {
                    acts.push(Action::Play(tracks.to_vec(), i));
                }
            }
        });
    });
    // These lists don't change order: a picked-up song is only carried out, onto a
    // playlist in the sidebar.
    row_drag::carry(ui, drag, drag_list);
}

/// A list page's "Select" button: turns select mode on and off.
pub(super) fn select_pill(ui: &mut Ui, sel: &mut Selection, page: &Page) {
    let on = sel.on(page);
    if pill(ui, if on { "Done" } else { "Select" }, Some(icon::LIST_CHECKS), false).clicked() {
        if on { sel.clear() } else { sel.start(page) }
    }
}

/// A list's Sort button, with its orders in a menu. Away while the list is still coming in.
pub(super) fn sort_pill(ui: &mut Ui, sorts: &mut super::sorts::ListSorts, page: &Page, held: bool) {
    if let Some(list) = super::sorts::list_id(page) {
        sort_pill_list(ui, sorts, page, &list, held);
    }
}

/// The same Sort button for a list that isn't the page's only one (the Uploads page's
/// local music): the page's orders, kept under the list's own id.
pub(super) fn sort_pill_list(ui: &mut Ui, sorts: &mut super::sorts::ListSorts, page: &Page, list: &str, held: bool) {
    if held {
        return;
    }
    let options = super::sorts::options(page);
    let now = sorts.sort(list);
    let label = match options.iter().find(|(s, _)| *s == now && now != super::sorts::Sort::Default) {
        Some((_, name)) => format!("Sort: {name}"),
        None => "Sort".to_owned(),
    };
    let resp = pill(ui, &label, None, false);
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_width(190.0);
        ui.add_space(3.0);
        for (s, name) in options {
            if widgets::menu_choice(ui, name, s == now) {
                sorts.set_sort(list, s);
            }
        }
        ui.add_space(3.0);
    });
}

/// Your own playlist's Sort button: YouTube Music's orders, saved to the playlist as there,
/// which then loads again in the new order. Away while the list is still coming in.
pub(super) fn saved_sort_pill(ui: &mut Ui, sorts: &mut super::sorts::ListSorts, id: &str, saved: &[PlaylistSort], busy: bool, sorting: bool, acts: &mut Vec<Action>) {
    // It comes in the order picked here: none of the app's own sorts on top.
    if sorts.sort(id) != super::sorts::Sort::Default {
        sorts.set_sort(id, super::sorts::Sort::Default);
    }
    // One sort at a time: what's ticked is stale until the playlist has loaded again.
    let label = match saved.iter().find(|s| s.on && !s.manual) {
        _ if sorting => "Sorting…".to_owned(),
        Some(s) => format!("Sort: {}", s.name),
        None => "Sort".to_owned(),
    };
    let resp = ui.add_enabled_ui(!busy, |ui| pill(ui, &label, None, false)).inner;
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_width(190.0);
        ui.add_space(3.0);
        for s in saved {
            if widgets::menu_choice(ui, &s.name, s.on) && !s.on {
                acts.push(Action::SortPlaylist(id.to_owned(), s.actions.clone()));
            }
        }
        ui.add_space(3.0);
    });
}

/// The songs a page lists, and whether they're your own playlist's.
pub(super) fn selectable<'a>(app: &'a App, page: &Page) -> Option<(&'a [Track], bool)> {
    match page {
        Page::Album(id) | Page::Playlist(id) => {
            app.opened(id).map(|o| &o.c).map(|c| (c.tracks.as_slice(), app.logged_in && c.owned && !c.is_album))
        }
        Page::Library(LibTab::Songs) => app.opened(super::LIKED_MUSIC).map(|o| (o.c.tracks.as_slice(), false)),
        Page::Library(LibTab::Saved) => app.opened(super::LIBRARY_SONGS).map(|o| (o.c.tracks.as_slice(), false)),
        Page::Library(LibTab::History) => app.history.as_deref().map(|h| (h, false)),
        Page::Library(LibTab::Uploads) => app.uploads.as_deref().map(|u| (u, false)),
        _ => None,
    }
}

/// While selecting: a bar floating over the bottom of the page with what to do with the picks.
pub(super) fn selection_bar(app: &mut App, ctx: &egui::Context, page: &Page, area: Rect) {
    if !app.selection.on(page) {
        return;
    }
    let Some((tracks, own)) = selectable(app, page) else { return };
    let n = tracks.len();
    // In the order on screen.
    let order = super::sorts::list_id(page).and_then(|l| app.sorts.order(&l, tracks));
    let picked: Vec<Track> = match &order {
        Some(s) => s.iter().filter(|i| app.selection.rows.contains(i)).map(|&i| tracks[i].clone()).collect(),
        None => app.selection.rows.iter().filter_map(|&i| tracks.get(i).cloned()).collect(),
    };
    let all = !picked.is_empty() && picked.len() == n;
    let all_liked = !picked.is_empty() && picked.iter().all(|t| app.liked.contains(&t.id));
    // Labelled buttons when there's room, icons with tooltips when the window is narrow.
    let wide = area.width() > 820.0;
    let button = |ui: &mut Ui, label: &str, glyph: char, primary: bool| {
        if wide { pill(ui, label, Some(glyph), primary) } else { widgets::icon_button(ui, glyph, 18.0, label, false) }
    };
    let mut acts = Vec::new();
    let mut toggle_all = false;
    let mut done = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    egui::Area::new(egui::Id::new("selection-bar"))
        .order(egui::Order::Foreground)
        .pivot(Align2::CENTER_BOTTOM)
        .fixed_pos(pos2(area.center().x, area.bottom() - 18.0))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(theme::menu_fill())
                .corner_radius(14)
                .inner_margin(egui::Margin { left: 20, right: 10, top: 8, bottom: 8 })
                .shadow(egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: theme::shade(0.45) })
                .show(ui, |ui| {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let count = if picked.is_empty() { "Select songs".to_owned() } else { format!("{} selected", picked.len()) };
                        ui.label(RichText::new(count).font(theme::semibold(14.0)).color(theme::text()));
                        ui.add_space(10.0);
                        if !picked.is_empty() {
                            if button(ui, "Add to playlist", icon::LIST_PLUS, true).clicked() {
                                acts.push(Action::AddToPlaylist(picked.clone()));
                            }
                            if own && button(ui, "Remove from playlist", icon::LIST_MINUS, false).clicked() {
                                acts.push(Action::RemoveFromPlaylist(app.selection.rows.iter().copied().collect()));
                            }
                            if button(ui, if all_liked { "Remove like" } else { "Like" }, icon::HEART, false).clicked() {
                                acts.push(Action::LikeMany(picked.clone(), !all_liked));
                            }
                            if button(ui, "Add to queue", icon::LIST_MUSIC, false).clicked() {
                                acts.extend(picked.iter().cloned().map(Action::Enqueue));
                            }
                            // Local songs have nothing to download: their file is already here.
                            let downloadable: Vec<Track> = picked.iter().filter(|t| !crate::local::is_local(&t.id)).cloned().collect();
                            if !downloadable.is_empty() && !matches!(page, Page::Downloads) && button(ui, "Download", icon::DOWNLOAD, false).clicked() {
                                acts.push(Action::DownloadMany(None, String::new(), Some(downloadable)));
                            }
                        }
                        toggle_all = button(ui, if all { "Select none" } else { "Select all" }, icon::LIST_CHECKS, false).clicked();
                        done |= widgets::icon_button(ui, icon::X, 18.0, "Done selecting", false).clicked();
                    });
                });
        });
    if toggle_all {
        let page = page.clone();
        app.selection.start(&page);
        if !all {
            app.selection.rows = (0..n).collect();
        }
    }
    if done || !acts.is_empty() {
        app.selection.clear();
    }
    app.actions.extend(acts);
}

// ------------------------------------------------------------------ home

pub(super) fn home(app: &mut App, ui: &mut Ui, now: f64) {
    // No title of its own: the hero opens the page, the way Mochy's phone and TV
    // homes both do — the stage is the greeting.
    // A refresh keeps showing the current feed; the skeleton is only for an empty one.
    if app.home.as_ref().is_none_or(|h| app.home_loading && h.shelves.is_empty()) {
        placeholder(app, ui, now, 3, CARD);
        return;
    }
    let rows = Rows::new(app, now);
    // The hero that opens the page: what's playing, a roll, discoveries, playlists.
    super::hero::draw(app, ui, now);
    // The local rows and the recommendation rows, grown from what you play here,
    // dealt one against the other the way Mochy's home deals its categories between
    // its own rows — two of its own first, the releases after the first round of
    // recommendation rows.
    let reco: Vec<crate::recommend::Row> = app.reco.rows.clone();
    let new_from = app.reco.new_from.clone();
    if app.home.as_ref().is_none_or(|h| h.shelves.is_empty()) && reco.is_empty() && new_from.is_empty() && app.home_rows.is_empty() {
        ui.add_space(40.0);
        ui.label(RichText::new("Nothing here yet").color(theme::text_dim()));
    }
    // Which local row is next: recently played and most played open the page, keep
    // listening and the forgotten favourites follow against the recommendation rows.
    let mut local = 0usize;
    for (i, r) in reco.iter().enumerate() {
        while local < if i == 0 { 2 } else { 1 } {
            local = draw_local_row(&app.home_rows, local, ui, &rows, &app.liked, &mut app.actions);
        }
        if i == 3 && !new_from.is_empty() {
            card_row(ui, "reco-new", "New from your artists", &new_from, &mut app.actions);
        }
        let id = format!("reco-{i}-{}", r.title);
        reco_grid(ui, &rows, &app.liked, &mut app.actions, &id, r);
    }
    while local < 4 {
        local = draw_local_row(&app.home_rows, local, ui, &rows, &app.liked, &mut app.actions);
    }
    if reco.len() < 3 && !new_from.is_empty() {
        card_row(ui, "reco-new", "New from your artists", &new_from, &mut app.actions);
    }
    // From the community — playlists off the artists you play that aren't YouTube's
    // own — and the live shows and music videos of theirs, as Mochy's concert cards:
    // wide frames with the words laid over the top
    video_row(ui, "local-community", "From the community", &app.community, &mut app.actions);
    video_row(ui, "local-live", "Live shows", &app.live_shows, &mut app.actions);
    video_row(ui, "local-videos", "Music videos for you", &app.videos_for_you, &mut app.actions);
    let Some(h) = &app.home else { return };
    let mut more_picks = None;
    for (i, s) in h.shelves.iter().enumerate() {
        // "All time hits" after the first feed shelf, the way Mochy slots the charts in
        if i == 1 {
            card_row(ui, "local-hits", "All time hits", &app.all_time_hits, &mut app.actions);
        }
        let id = format!("home-{i}-{}", s.title);
        match &s.kind {
            ShelfKind::Cards(cards) => {
                let cards: Vec<&Card> = cards.iter().filter(|c| !matches!(&c.target, Target::Song(t) if !rows.shows(t))).collect();
                if cards.is_empty() {
                    continue;
                }
                let (strap, thumb) = if s.title == "Listen again" { (None, None) } else { (s.strapline.as_deref(), s.strap_thumb.as_deref()) };
                let g = arrive::group(ui, &id);
                let (l, r) = arrive::item(ui, g, 0, 10.0, |ui| shelf_header(ui, &s.title, strap, thumb, Some(widgets::shelf_arrows(ui, &id, false))));
                let nudge = r as i32 - l as i32;
                let tile = feed_tile(ui, true);
                let acts = &mut app.actions;
                let liked = &app.liked;
                h_scroll(ui, &id, nudge, cards.len(), tile, 20.0, |ui| {
                    ui.spacing_mut().item_spacing.x = 20.0;
                    for (i, c) in cards.iter().enumerate() {
                        let is_liked = matches!(&c.target, Target::Song(t) if liked.contains(&t.id));
                        arrive::item(ui, g, 1 + i, 16.0, |ui| card(ui, c, tile, is_liked, None, acts));
                    }
                });
            }
            ShelfKind::Songs { tracks, rows: n } => {
                let more = s.title == "Quick picks" && !h.picks_loading && !h.picks_expanded;
                if song_grid(ui, &rows, &app.liked, &mut app.actions, &id, &s.title, s.strapline.as_deref(), tracks, *n, more) && more {
                    more_picks = tracks.last().map(|t| t.id.clone());
                }
            }
        }
    }
    let loading_more = h.loading_more.is_some();
    if let Some(seed) = more_picks
        && let Some(h) = &mut app.home
    {
        h.picks_loading = true;
        app.backend.request(crate::backend::Req::MoreQuickPicks(seed));
    }
    if loading_more {
        widgets::skeleton(ui, now, 1, CARD);
    }
}

/// One of Home's local rows (the listening-history half): `which` — recently
/// played (0), most played (1), keep listening (2), the forgotten favourites (3).
/// Empty rows leave no gap: the count moves on either way. Returns the next row.
pub(super) fn draw_local_row(hr: &HomeRows, which: usize, ui: &mut Ui, rows_ctx: &Rows, liked: &HashSet<String>, acts: &mut Vec<Action>) -> usize {
    match which {
        0 => card_row(ui, "local-recent", "Recently played", &hr.recently_played, acts),
        1 => {
            if !hr.most_played.is_empty() {
                ranked_grid(ui, rows_ctx, liked, acts, "local-most", "Most played", &hr.most_played);
            }
        }
        2 => card_row(ui, "local-keep", "Keep listening", &hr.keep, acts),
        _ => {
            if !hr.forgotten.is_empty() {
                song_grid(ui, rows_ctx, liked, acts, "local-forgotten", "Don't forget these songs", None, &hr.forgotten, 3, false);
            }
        }
    }
    which + 1
}

/// "Most played", each song with its rank in front of it — Mochy's HomeTrackGrid.
pub(super) fn ranked_grid(ui: &mut Ui, rows_ctx: &Rows, liked: &HashSet<String>, acts: &mut Vec<Action>, id: &str, title: &str, tracks: &[Track]) {
    let g = arrive::group(ui, id);
    let (l, r) = arrive::item(ui, g, 0, 10.0, |ui| shelf_header(ui, title, None, None, Some(widgets::shelf_arrows(ui, id, false))));
    let nudge = r as i32 - l as i32;
    let col_w = feed_tile(ui, false);
    let tracks: Vec<&Track> = tracks.iter().filter(|t| rows_ctx.shows(t)).collect();
    let mut picked = None;
    h_scroll(ui, id, nudge, tracks.len().div_ceil(3), col_w, 20.0, |ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        for (c, col) in tracks.chunks(3).enumerate() {
            ui.allocate_ui(vec2(col_w, 3.0 * 60.0), |ui| {
                ui.set_width(col_w);
                ui.vertical(|ui| {
                    for (i, t) in col.iter().enumerate() {
                        // the rank, not a track number: 1 to 20 in front of each song
                        let o = rows_ctx.opts(liked, t, Some(c * 3 + i + 1), false);
                        let o = RowOpts { rank: true, ..o };
                        if arrive::item(ui, g, 1 + c + i, 10.0, |ui| track_row(ui, t, &o, acts)).clicked() {
                            picked = Some(c * 3 + i);
                        }
                    }
                });
            });
        }
    });
    if let Some(i) = picked {
        acts.push(Action::Radio(Track::clone(tracks[i])));
    }
}

/// One of Home's recommendation rows (the HomeRecommender port): a song grid with
/// a header for what it grew from — the seed's cover beside the title, a Show all
/// onto the artist or genre — and clicking a song starts its radio, as the feed's do.
/// A row with nowhere to send a Show all (a "Because you like" one) is a handful
/// of songs rather than a grid's worth: it lays out as big covers, the way Listen
/// again does.
pub(super) fn reco_grid(ui: &mut Ui, rows_ctx: &Rows, liked: &HashSet<String>, acts: &mut Vec<Action>, id: &str, r: &crate::recommend::Row) {
    let strap = match r.kind {
        crate::recommend::Kind::BecauseYouLike => "Because you like",
        crate::recommend::Kind::MoreLike => "More like",
        crate::recommend::Kind::YourGenre => "Because you listen to",
        crate::recommend::Kind::NewGenre => "Try something new",
    };
    let g = arrive::group(ui, id);
    let (l, right, show_all) = arrive::item(ui, g, 0, 10.0, |ui| shelf_header_ext(ui, &r.title, Some(strap), r.thumb.as_deref(), Some(widgets::shelf_arrows(ui, id, false)), r.endpoint.is_some()));
    if show_all {
        match r.endpoint.as_ref() {
            Some(crate::recommend::Endpoint::Artist(id)) => acts.push(Action::Go(Page::Artist(id.clone()))),
            Some(crate::recommend::Endpoint::Mood(params)) => acts.push(Action::Go(Page::Mood(params.clone()))),
            None => {}
        }
    }
    let tracks: Vec<&Track> = r.tracks.iter().filter(|t| rows_ctx.shows(t)).collect();
    if tracks.is_empty() {
        return;
    }
    let nudge = right as i32 - l as i32;
    if r.endpoint.is_none() {
        // Nothing behind a Show all: the songs are the row's whole worth, and
        // covers say more than thin rows do at that size.
        let tile = feed_tile(ui, true);
        h_scroll(ui, id, nudge, tracks.len(), tile, 20.0, |ui| {
            ui.spacing_mut().item_spacing.x = 20.0;
            for (i, t) in tracks.iter().enumerate() {
                let is_liked = liked.contains(&t.id);
                arrive::item(ui, g, 1 + i, 16.0, |ui| card(ui, &super::responses::song_card(t), tile, is_liked, None, acts));
            }
        });
        return;
    }
    let col_w = feed_tile(ui, false);
    let mut picked = None;
    h_scroll(ui, id, nudge, tracks.len().div_ceil(3), col_w, 20.0, |ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        for (c, col) in tracks.chunks(3).enumerate() {
            ui.allocate_ui(vec2(col_w, 3.0 * 60.0), |ui| {
                ui.set_width(col_w);
                ui.vertical(|ui| {
                    for (i, t) in col.iter().enumerate() {
                        let o = rows_ctx.opts(liked, t, None, false);
                        if arrive::item(ui, g, 1 + c + i, 10.0, |ui| track_row(ui, t, &o, acts)).clicked() {
                            picked = Some(c * 3 + i);
                        }
                    }
                });
            });
        }
    });
    if let Some(i) = picked {
        acts.push(Action::Radio(Track::clone(tracks[i])));
    }
}

// ------------------------------------------------------------------ new

pub(super) fn new(app: &mut App, ui: &mut Ui, now: f64) {
    page_title(ui, "New");
    if app.explore.is_none() {
        placeholder(app, ui, now, 2, CARD);
        return;
    }
    let rows = Rows::new(app, now);
    let Some(e) = &app.explore else { return };
    card_row(ui, "ex-new", if app.logged_in { "New releases for you" } else { "Popular new releases" }, &e.new_albums, &mut app.actions);
    if !e.top.is_empty() {
        song_grid(ui, &rows, &app.liked, &mut app.actions, "ex-top", "Top songs", None, &e.top, 4, false);
    }
    card_row(ui, "ex-charts", "Charts", &e.charts, &mut app.actions);
    for g in &e.moods {
        mood_grid(ui, g, &mut app.actions);
    }
}

/// A group of Moods & genres: its categories in as many columns as fit, each opening its page.
pub(super) fn mood_grid(ui: &mut Ui, g: &crate::ytm::MoodGroup, acts: &mut Vec<Action>) {
    let arr = arrive::group(ui, ("moods", &g.title));
    arrive::item(ui, arr, 0, 10.0, |ui| shelf_header(ui, &g.title, None, None, None));
    let gap = 14.0;
    let w = ui.available_width();
    let cols = ((w + gap) / (190.0 + gap)).floor().max(1.0);
    // A little under the exact share, so rounding never pushes the last one to a new line.
    let bw = ((w - gap * (cols - 1.0)) / cols - 0.5).max(60.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for (i, m) in g.moods.iter().enumerate() {
            if arrive::item(ui, arr, 1 + i / 2, 10.0, |ui| mood_button(ui, m, bw)).clicked() {
                acts.push(Action::Go(Page::Mood(m.params.clone())));
            }
        }
    });
}

/// A category's button: its name, and the stripe of its own colour down the left edge.
pub(super) fn mood_button(ui: &mut Ui, m: &crate::ytm::Mood, w: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 48.0), Sense::click());
    let resp = named(resp, &m.title).on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.15);
    let radius = (crate::preset::active().chrome.radius * 0.4).clamp(4.0, 12.0) as u8;
    let p = ui.painter();
    p.rect_filled(rect, radius, theme::glass(0.08 + 0.06 * h));
    let [_, r, g, b] = m.color.to_be_bytes();
    let stripe = Rect::from_min_size(rect.min, vec2(6.0, rect.height()));
    p.rect_filled(stripe, egui::CornerRadius { nw: radius, sw: radius, ne: 0, se: 0 }, Color32::from_rgb(r, g, b));
    let font = theme::semibold(14.5);
    let y = rect.center().y - ui.fonts_mut(|f| f.row_height(&font)) / 2.0;
    widgets::text_at(ui, pos2(rect.left() + 20.0, y), &m.title, font, theme::text(), w - 28.0);
    resp
}

/// A Moods & genres category: its shelves of playlists.
pub(super) fn mood(app: &mut App, ui: &mut Ui, params: &str, now: f64) {
    let Some(m) = app.mood.as_ref().filter(|m| m.params == params) else {
        placeholder(app, ui, now, 3, CARD);
        return;
    };
    page_title(ui, &m.title);
    let rows = Rows::new(app, now);
    for (i, s) in m.shelves.iter().enumerate() {
        let id = format!("{:?}", ("mood", i, &s.title, params));
        match &s.kind {
            ShelfKind::Cards(cards) => {
                let cards: Vec<Card> = cards.iter().filter(|c| !matches!(&c.target, Target::Song(t) if !rows.shows(t))).cloned().collect();
                if !cards.is_empty() {
                    card_row(ui, &id, &s.title, &cards, &mut app.actions);
                }
            }
            ShelfKind::Songs { tracks, rows: n } => {
                song_grid(ui, &rows, &app.liked, &mut app.actions, &id, &s.title, s.strapline.as_deref(), tracks, *n, false);
            }
        }
    }
}

pub(super) fn page_title(ui: &mut Ui, title: &str) {
    // Left-aligned with the page's content, a little below the top edge.
    ui.add_space(18.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
    ui.painter().text(pos2(rect.left(), rect.center().y), Align2::LEFT_CENTER, title, theme::bold(34.0), theme::text());
}

// ------------------------------------------------------------------ search

pub(super) fn search(app: &mut App, ui: &mut Ui, q: &str, now: f64) {
    let pick = super::transfer::pick_banner(app, ui);
    page_title(ui, "Search");
    ui.add_space(10.0);
    // Coming from a suggestion, the sidebar or a link, the field says what's shown.
    // Only when the route changed: clearing the box leaves the route alone until Enter.
    if app.search_synced != q {
        app.search_synced = q.to_owned();
        app.search_text = q.trim().to_owned();
    }
    super::shell::search_field(app, ui, ui.available_width().min(560.0));
    // Where the search looks, as on the website: everywhere, or your own music.
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (scope, label) in [(crate::ytm::Scope::Everywhere, "YT Music"), (crate::ytm::Scope::Library, "Library"), (crate::ytm::Scope::Uploads, "Uploads")] {
            if widgets::chip(ui, label, app.search_scope == scope).clicked() && app.search_scope != scope {
                app.search_scope = scope;
                app.search = None;
            }
        }
    });
    if q.trim().is_empty() {
        ui.add_space(26.0);
        recent_searches(ui, app);
        return;
    }
    if app.search.as_ref().is_none_or(|r| r.query != q) {
        ui.add_space(14.0);
        placeholder(app, ui, now, 2, CARD);
        return;
    }
    let rows = Rows::new(app, now);
    // A song played from here starts its radio, as in YouTube Music, rather than the other
    // results queued after it; the one playing pauses or resumes.
    let current = app.current_id().map(str::to_owned);
    let play = |t: &Track| {
        if pick {
            Action::TransferPick(t.clone())
        } else if current.as_deref() == Some(t.id.as_str()) {
            Action::TogglePlay
        } else {
            Action::Radio(t.clone())
        }
    };
    let Some(r) = &app.search else { return };
    let acts = &mut app.actions;
    let liked = &app.liked;
    // Songs here can be dragged onto a playlist in the sidebar, but not into another order.
    let drag = &mut app.row_drag;
    let ids = |section: &str| egui::Id::new(("search", section));
    // Each search's shelves scroll on their own: one scrolled for an earlier query
    // doesn't open scrolled here.
    let scope = app.search_scope;
    let shelf = |name: &str| format!("s-{name}-{scope:?}-{q}");
    let tracks: Vec<&Track> = r.tracks.iter().filter(|t| rows.shows(t)).collect();
    let videos: Vec<&Track> = r.videos.iter().filter(|t| rows.shows(t)).collect();
    let episodes: Vec<&Track> = r.episodes.iter().filter(|t| rows.shows(t)).collect();
    if tracks.is_empty() && videos.is_empty() && r.artists.is_empty() && r.albums.is_empty() && r.playlists.is_empty() && r.community.is_empty() && r.podcasts.is_empty() && episodes.is_empty() {
        ui.add_space(18.0);
        ui.label(RichText::new("No results").font(theme::bold(20.0)).color(theme::text()));
        return;
    }
    ui.add_space(14.0);
    // Top result: the first artist when the query names one, otherwise the first song.
    ui.horizontal_top(|ui| {
        if let Some(top) = r.artists.first().filter(|a| a.title.eq_ignore_ascii_case(q.trim())) {
            top_result(ui, top, false, false, acts);
        } else if let Some(t) = tracks.first().copied() {
            let c = Card {
                title: t.title.clone(),
                subtitle: format!("{} • {}", if t.music_video { "Video" } else { "Song" }, t.artist_line()),
                thumbs: t.thumbs.clone(),
                target: Target::Song(t.clone()),
                round: false,
                links: t.artists.clone(),
            };
            let liked_it = liked.contains(&t.id);
            top_result(ui, &c, pick, liked_it, acts);
        }
        ui.add_space(24.0);
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                // The pill's height from the start, so the heading is centred beside it.
                if !pick && !tracks.is_empty() {
                    ui.set_min_height(38.0);
                }
                ui.label(RichText::new("Songs").font(theme::bold(24.0)));
                // A song played alone starts its radio; this plays the songs found, in order
                // (these and More songs), as a list does.
                if !pick && !tracks.is_empty() && widgets::pill(ui, "Play", Some(icon::PLAY), true).clicked() {
                    acts.push(Action::PlayFound(tracks.iter().map(|&t| t.clone()).collect()));
                }
            });
            ui.add_space(8.0);
            let g = arrive::group(ui, "search-songs");
            for (i, t) in tracks.iter().copied().take(4).enumerate() {
                // Its own scope, so a picked-up row dims alone.
                ui.push_id(i, |ui| {
                    row_drag::grip(ui, drag, ids("songs"), i, t);
                    // The album beside the artist, as every other song row shows it.
                    let o = RowOpts { pick, ..rows.opts(liked, t, None, true) };
                    if arrive::item(ui, g, i, 10.0, |ui| track_row(ui, t, &o, acts)).clicked() {
                        acts.push(play(t));
                    }
                });
            }
            row_drag::carry(ui, drag, ids("songs"));
        });
    });
    card_row(ui, &shelf("artists"), "Artists", &r.artists, acts);
    card_row(ui, &shelf("albums"), "Albums", &r.albums, acts);
    if !videos.is_empty() && !app.hide_search_videos {
        ui.add_space(26.0);
        ui.label(RichText::new("Videos").font(theme::bold(24.0)));
        ui.add_space(10.0);
        let g = arrive::group(ui, "search-videos");
        for (i, t) in videos.iter().copied().take(6).enumerate() {
            ui.push_id(("videos", i), |ui| {
                row_drag::grip(ui, drag, ids("videos"), i, t);
                let o = RowOpts { pick, ..rows.opts(liked, t, None, false) };
                if arrive::item(ui, g, i, 10.0, |ui| track_row(ui, t, &o, acts)).clicked() {
                    acts.push(play(t));
                }
            });
        }
        row_drag::carry(ui, drag, ids("videos"));
    }
    if tracks.len() > 4 {
        ui.add_space(26.0);
        ui.label(RichText::new("More songs").font(theme::bold(24.0)));
        ui.add_space(10.0);
        let g = arrive::group(ui, "search-more");
        for (i, t) in tracks.iter().copied().skip(4).enumerate() {
            ui.push_id(("more", i), |ui| {
                row_drag::grip(ui, drag, ids("more"), i, t);
                let o = RowOpts { pick, ..rows.opts(liked, t, None, true) };
                if arrive::item(ui, g, i, 10.0, |ui| track_row(ui, t, &o, acts)).clicked() {
                    acts.push(play(t));
                }
            });
        }
        row_drag::carry(ui, drag, ids("more"));
    }
    card_row(ui, &shelf("pl"), "Playlists", &r.playlists, acts);
    card_row(ui, &shelf("community"), "Community playlists", &r.community, acts);
    card_row(ui, &shelf("podcasts"), "Podcasts", &r.podcasts, acts);
    if !episodes.is_empty() {
        ui.add_space(26.0);
        ui.label(RichText::new("Episodes").font(theme::bold(24.0)));
        ui.add_space(10.0);
        let g = arrive::group(ui, "search-episodes");
        for (i, t) in episodes.iter().copied().take(6).enumerate() {
            ui.push_id(("episodes", i), |ui| {
                row_drag::grip(ui, drag, ids("episodes"), i, t);
                let o = RowOpts { pick, ..rows.opts(liked, t, None, false) };
                if arrive::item(ui, g, i, 10.0, |ui| track_row(ui, t, &o, acts)).clicked() {
                    // An episode plays alone: a radio from it would queue songs after it.
                    acts.push(match play(t) {
                        Action::Radio(t) => Action::Play(vec![t], 0),
                        other => other,
                    });
                }
            });
        }
        row_drag::carry(ui, drag, ids("episodes"));
    }
}

/// Apple's search landing: what was opened from the last few searches, with its artwork.
pub(super) fn recent_searches(ui: &mut Ui, app: &mut App) {
    if app.recent_searches.is_empty() {
        ui.label(RichText::new("Search for artists, songs, albums and playlists.").font(theme::regular(15.0)).color(theme::text_dim()));
        return;
    }
    ui.label(RichText::new("Recently Searched").font(theme::bold(22.0)).color(theme::text()));
    ui.add_space(12.0);
    let w = ui.available_width().min(620.0);
    // The rows are cloned so a removal can be applied after the list is drawn.
    let recents = app.recent_searches.clone();
    let mut remove = None;
    for (i, r) in recents.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 64.0), Sense::click());
        let resp = named(resp, &r.title).on_hover_cursor(egui::CursorIcon::PointingHand);
        let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.contains_pointer(), 0.12);
        ui.painter().rect_filled(rect, 10.0, theme::glass(0.05 + 0.06 * h));
        let art = Rect::from_min_size(rect.left_top() + vec2(8.0, 8.0), Vec2::splat(48.0));
        let radius = if r.round { 24.0 } else { 6.0 };
        match r.thumb.as_deref().filter(|u| !u.is_empty()) {
            Some(url) => {
                let thumbs = [crate::model::Thumb { url: url.to_owned(), width: 300, height: 300 }];
                paint_cover(ui, art, &thumbs, radius, 1.0);
            }
            None => {
                ui.painter().rect_filled(art, radius, theme::glass(0.1));
            }
        }
        let x = art.right() + 14.0;
        widgets::text_at(ui, pos2(x, rect.center().y - 17.0), &r.title, theme::semibold(15.0), theme::text(), rect.right() - x - 12.0);
        widgets::text_at(ui, pos2(x, rect.center().y + 4.0), &r.subtitle, theme::regular(13.0), theme::text_dim(), rect.right() - x - 12.0);
        egui::Popup::context_menu(&resp).show(|ui| {
            ui.set_min_width(200.0);
            if ui.button("Remove from Recently Searched").clicked() {
                remove = Some(i);
                ui.close();
            }
        });
        if resp.clicked() {
            app.actions.push(match &r.target {
                Some(t) => Action::Open(t.clone()),
                // An entry from an earlier version kept only the search.
                None => Action::Go(Page::Search(r.query.clone())),
            });
        }
        ui.add_space(6.0);
    }
    if let Some(i) = remove {
        app.recent_searches.remove(i);
    }
}

/// `pick`: choosing a transfer match, so clicking a song picks it.
pub(super) fn top_result(ui: &mut Ui, c: &Card, pick: bool, liked: bool, acts: &mut Vec<Action>) {    ui.vertical(|ui| {
        ui.label(RichText::new("Top result").font(theme::bold(24.0)));
        ui.add_space(8.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(420.0, 236.0), Sense::click());
        let resp = named(resp, &c.title).on_hover_cursor(egui::CursorIcon::PointingHand);
        let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.contains_pointer(), 0.2);
        ui.painter().rect_filled(rect, 14.0, theme::glass(0.07 + 0.05 * h));
        let img = Rect::from_min_size(rect.min + vec2(20.0, 20.0), Vec2::splat(110.0));
        paint_cover(ui, img, &c.thumbs, if c.round { 55.0 } else { theme::card_radius() }, 1.0);
        let x = rect.left() + 20.0;
        widgets::text_at(ui, pos2(x, img.bottom() + 16.0), &c.title, theme::bold(26.0), theme::text(), rect.width() - 40.0);
        widgets::linked_text(ui, pos2(x, img.bottom() + 52.0), &c.subtitle, &c.links, theme::regular(14.0), theme::text_dim(), rect.width() - 40.0, acts);
        // Floating play button
        let pc = rect.right_bottom() + vec2(-44.0, -44.0 + 6.0 * (1.0 - h));
        let pr = Rect::from_center_size(pc, Vec2::splat(52.0));
        let active = widgets::active_state(ui, &c.target);
        let playing = active == Some(true);
        let label = format!("{} {}", if playing { "Pause" } else { "Play" }, c.title);
        let p = named(ui.interact(pr, resp.id.with("play"), Sense::click()), &label).on_hover_cursor(egui::CursorIcon::PointingHand);
        ui.painter().circle_filled(pc, 26.0, theme::with_alpha(Color32::WHITE, 0.4 + 0.6 * h));
        let nudge = if playing { 0.0 } else { 1.5 };
        widgets::play_pause_glyph(ui, pc + vec2(nudge, 0.0), 10.0, Color32::from_gray(15), playing);
        if p.clicked() {
            acts.push(match &c.target {
                _ if active.is_some() => Action::TogglePlay,
                Target::Song(t) => Action::Radio(t.clone()),
                t => Action::PlayCollection(t.clone(), false),
            });
        } else if resp.clicked() {
            acts.push(match &c.target {
                Target::Song(t) if pick => Action::TransferPick(t.clone()),
                t => Action::Open(t.clone()),
            });
        }
        // Right-click the box for the same menu the tile's ⋮ carries, anywhere on it —
        // over the play button and linked names too, which take the click themselves.
        let behavior = if matches!(c.target, Target::Song(_)) { egui::PopupCloseBehavior::CloseOnClickOutside } else { egui::PopupCloseBehavior::CloseOnClick };
        widgets::right_click_menu(&resp).close_behavior(behavior).show(|ui| widgets::card_menu_contents(ui, c, liked, None, acts));
    });
}

// ------------------------------------------------------------------ album / playlist

pub(super) fn collection(app: &mut App, ui: &mut Ui, id: &str, now: f64) {
    if app.opened(id).is_none() {
        placeholder(app, ui, now, 1, 232.0);
        return;
    }
    let rows = Rows::new(app, now);
    // Whether every song of it is on this computer, and how far a download of it is.
    let downloaded = all_downloaded(app, id);
    let run = app.download_runs.iter().find(|r| r.key == id).map(|r| (r.done, r.total, r.cancelled));
    // The header's animated cover: the release's first song stands in for the album —
    // Apple files the release's clip with its songs, and the canvas finds it there.
    let px = (232.0 * ui.ctx().pixels_per_point()).round().max(256.0) as u32;
    let proxy = app.opened(id).and_then(|o| o.c.tracks.first().cloned());
    let sprite = proxy.and_then(|t| app.animated_cover(ui.ctx(), &t, px));
    let Some(o) = app.lists.get(id) else { return };
    let more = app.receiving(id);
    // Sorted once all of it is here: until then it plays as it arrives.
    app.sorts.hold(id, more);
    // A sort of it is under way. None starts while it loads (what's ticked may be stale).
    let sorting = app.sorting.contains_key(id);
    let busy = sorting || app.lists.loading(id);
    let (c, more) = (&o.c, more);
    let acts = &mut app.actions;
    let tracks = &c.tracks;
    let play_order = super::sorts::list_id(&app.page).and_then(|l| app.sorts.sorted(&l, tracks));
    let is_album = c.is_album;
    let filter_on = app.coll_search.as_ref().is_some_and(|(fid, _)| fid == id);
    let selecting = app.selection.on(&app.page);
    let mut toggle_search = false;
    let mut start_select = false;
    let mut stop_select = false;
    ui.add_space(18.0);
    ui.horizontal_top(|ui| {
        let (img, _) = ui.allocate_exact_size(Vec2::splat(232.0), Sense::hover());
        widgets::soft_shadow(ui, img, 10.0, 40.0, 0.5);
        paint_cover(ui, img, &c.thumbs, theme::card_radius() + 2.0, 1.0);
        if let Some(s) = &sprite {
            widgets::paint_motion(ui, img, theme::card_radius() + 2.0, s);
        }
        widgets::download_veil(ui, img, theme::card_radius() + 2.0, id);
        ui.add_space(26.0);
        ui.vertical(|ui| {
            ui.set_max_width(ui.available_width().min(760.0));
            ui.add_space(24.0);
            ui.label(RichText::new(if is_album { "ALBUM" } else if c.is_show() { "PODCAST" } else { "PLAYLIST" }).font(theme::semibold(12.0)).color(theme::text_dim()));
            ui.label(RichText::new(&c.title).font(theme::bold(40.0)).color(theme::text()));
            ui.add_space(2.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
            widgets::linked_text(ui, r.min, &c.byline(), &c.artists, theme::regular(15.0), theme::text_dim(), r.width(), acts);
            let total: u32 = tracks.iter().filter_map(|t| t.duration).sum();
            if total > 0 {
                ui.label(
                    RichText::new(format!("{} {} • {} min", tracks.len(), c.things(), total / 60)).font(theme::regular(13.5)).color(theme::text_faint()),
                );
            }
            if let Some(d) = c.description.as_deref().filter(|d| !d.trim().is_empty()) {
                ui.add_space(6.0);
                let trimmed = d.trim();
                let g = widgets::galley_wrapped(ui, trimmed, theme::regular(13.5), theme::text_dim(), ui.available_width(), 2);
                let resp = ui.label(g.clone());
                if widgets::is_elided(&g, trimmed) {
                    resp.on_hover_text(trimmed);
                }
            }
            ui.add_space(16.0);
            let target = if is_album { Target::Album(id.to_owned()) } else { Target::Playlist(id.to_owned()) };
            // Liked Music and Episodes for later are the account's own lists: they can't be
            // saved, removed, edited or deleted.
            let auto = matches!(id, "LM" | "SE");
            let saved = app.library.as_ref().is_some_and(|l| {
                let cards = if is_album { &l.albums } else { &l.playlists };
                cards.iter().any(|card| card.target == target)
            });
            // Saving only applies to someone else's playlist or an album.
            let save_id = if is_album { c.save_id.clone() } else { (!c.owned).then(|| id.to_owned()) };
            let owned = !is_album && c.owned;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
                play_pill(ui, acts, &target, tracks, play_order.as_deref());
                if circle_action(ui, CircleGlyph::Char(icon::SHUFFLE), "Shuffle", false).clicked() && !tracks.is_empty() {
                    let mut t = tracks.clone();
                    super::shuffle(&mut t);
                    acts.push(Action::Play(t, 0));
                }
                if !c.sorts.is_empty() && !more {
                    saved_sort_pill(ui, &mut app.sorts, id, &c.sorts, busy, sorting, acts);
                } else if !more {
                    sort_pill(ui, &mut app.sorts, &app.page, false);
                }
                if let Some((.., true)) = run {
                    // Cancelled: the songs on their way finish first.
                    pill(ui, "Stopping\u{2026}", None, false);
                } else if let Some((done, total, _)) = run {
                    if pill(ui, &format!("Downloading {done} of {total}"), Some(icon::X), false).on_hover_text("Cancel download").clicked() {
                        acts.push(Action::CancelDownload(id.to_owned()));
                    }
                } else if downloaded {
                    pill(ui, "Downloaded", Some(icon::CHECK), false).on_hover_text(format!("All {} are on this computer", c.things()));
                } else if !tracks.is_empty() && pill(ui, "Download", Some(icon::DOWNLOAD), false).clicked() {
                    // A whole list goes as it is; a partial one is fetched in full by the backend.
                    let complete = !more && !app.lists.loading(id);
                    acts.push(Action::DownloadMany(Some(target.clone()), c.title.clone(), complete.then(|| tracks.clone())));
                }
                if circle_action(ui, CircleGlyph::Char(icon::SEARCH), "Search in this list", filter_on).clicked() {
                    toggle_search = true;
                }
                let more = circle_action(ui, CircleGlyph::More, "More", false);
                egui::Popup::menu(&more).show(|ui| {
                    ui.set_width(226.0);
                    ui.add_space(3.0);
                    if let Some(first) = tracks.first()
                        && widgets::menu_action(ui, Some(icon::RADIO), "Start radio")
                    {
                        acts.push(Action::Radio(first.clone()));
                    }
                    if let Some(save_id) = save_id.clone()
                        && widgets::menu_action(ui, Some(icon::LIBRARY), if saved { "Remove from library" } else { "Save to library" })
                    {
                        acts.push(Action::SaveCollection(save_id, !saved));
                    }
                    if app.logged_in && !auto && !tracks.is_empty() {
                        if widgets::menu_action(ui, Some(icon::LIST_CHECKS), if selecting { "Done selecting" } else { "Select" }) {
                            if selecting { stop_select = true } else { start_select = true }
                        }
                    }
                    if app.logged_in && !auto && (save_id.is_some() || owned) {
                        ui.separator();
                    }
                    if owned {
                        if widgets::menu_action(ui, Some(icon::MUSIC), "Edit playlist") {
                            acts.push(Action::EditPlaylist);
                        }
                        if widgets::menu_action(ui, Some(icon::USERS), "Collaborate") {
                            acts.push(Action::Collaborate);
                        }
                        if widgets::menu_action(ui, Some(icon::TRASH_2), "Delete playlist") {
                            acts.push(Action::DeletePlaylist);
                        }
                    }
                    if app.logged_in && !auto && !owned && save_id.is_none() {
                        ui.separator();
                    }
                    if widgets::menu_action(ui, Some(icon::LINK), "Share") {
                        acts.push(Action::Share(target.clone()));
                    }
                    ui.add_space(3.0);
                });
            });
            if toggle_search {
                let closing = app.coll_search.as_ref().is_some_and(|(fid, _)| fid == id);
                app.coll_search = (!closing).then(|| (id.to_owned(), String::new()));
            }
            if start_select {
                app.selection.start(&app.page);
            }
            if stop_select {
                app.selection.clear();
            }

        });
    });
    let mut dismiss_search = false;
    if let Some((fid, query)) = &mut app.coll_search
        && fid == id
    {
        ui.add_space(14.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().min(420.0), 40.0), Sense::hover());
        ui.painter().rect_filled(rect, 20.0, theme::glass(0.09));
        widgets::icon_at(ui, pos2(rect.left() + 20.0, rect.center().y), icon::SEARCH, 16.0, theme::text_dim());
        let clearable = !query.is_empty();
        let inner = Rect::from_min_max(pos2(rect.left() + 40.0, rect.top() + 4.0), pos2(rect.right() - if clearable { 40.0 } else { 16.0 }, rect.bottom() - 4.0));
        let edit = ui.put(
            inner,
            egui::TextEdit::singleline(query)
                .hint_text(egui::RichText::new("Search in this list").color(theme::text_faint()))
                .font(theme::regular(14.0))
                .horizontal_align(egui::Align::LEFT).vertical_align(egui::Align::Center)
                .frame(egui::Frame::NONE)
                .desired_width(inner.width()),
        );
        if toggle_search {
            edit.request_focus();
        } else if !edit.has_focus() && query.is_empty() {
            // Left alone empty, the field goes away instead of sitting over the list.
            dismiss_search = true;
        }
        if clearable {
            let x = Rect::from_center_size(pos2(rect.right() - 20.0, rect.center().y), Vec2::splat(26.0));
            let resp = named(ui.interact(x, ui.id().with("coll-clear"), Sense::click()), "Clear search").on_hover_cursor(egui::CursorIcon::PointingHand);
            widgets::icon_at(ui, x.center(), icon::X, 14.0, theme::text_dim());
            if resp.clicked() {
                query.clear();
            }
        }
        ui.add_space(18.0);
    } else {
        ui.add_space(26.0);
    }
    if dismiss_search {
        app.coll_search = None;
    }
    let needle = app.coll_search.as_ref().filter(|(fid, _)| fid == id).map(|(_, q)| q.trim().to_lowercase()).unwrap_or_default();
    let filtered: Vec<Track> = if needle.is_empty() {
        Vec::new()
    } else {
        c.tracks
            .iter()
            .filter(|t| {
                t.title.to_lowercase().contains(&needle)
                    || t.artist_line().to_lowercase().contains(&needle)
                    || t.album.as_ref().is_some_and(|a| a.name.to_lowercase().contains(&needle))
            })
            .cloned()
            .collect()
    };
    let shown: &[Track] = if needle.is_empty() { tracks } else { &filtered };
    let order = super::sorts::list_id(&app.page).and_then(|l| app.sorts.order(&l, shown));
    let number = |i: usize, t: &Track| is_album.then(|| t.track_nr.map_or(i + 1, |n| n as usize));
    let own = app.logged_in && c.owned && !is_album;
    list(ui, &rows, &app.liked, shown, order.as_deref(), !is_album, number, ListCtx { sel: &mut app.selection, page: &app.page, own }, &mut app.row_drag, egui::Id::new(("list", id)), acts);
    if more {
        widgets::skeleton_rows(ui, now, 3);
    }
}

/// Whether every song of a fully loaded album or playlist is downloaded; worked out once
/// per list (its songs and the downloads folder) and kept until a download changes it.
pub(super) fn all_downloaded(app: &mut App, id: &str) -> bool {
    use std::hash::{Hash, Hasher};
    let Some(o) = app.lists.get(id) else { return false };
    // Not while it loads or downloads: its files land one by one, and the run says how far it is.
    if app.lists.receiving(id) || app.lists.loading(id) || app.download_runs.iter().any(|r| r.key == id) {
        return false;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    crate::downloads::folder().hash(&mut h);
    crate::downloads::looks().hash(&mut h);
    o.c.tracks.iter().for_each(|t| t.id.hash(&mut h));
    let seen = h.finish();
    if let Some(&(s, all)) = app.all_downloaded.get(id)
        && s == seen
    {
        return all;
    }
    let all = !o.c.tracks.is_empty() && crate::downloads::all_listed(&o.c.tracks);
    app.all_downloaded.insert(id.to_owned(), (seen, all));
    all
}

/// The cover of an album or playlist being downloaded, from its kept copy or its card.
pub(super) fn run_thumbs<'a>(app: &'a App, key: &str) -> &'a [crate::model::Thumb] {
    if let Some(o) = app.opened(key) {
        return &o.c.thumbs;
    }
    let lib = app.library.iter().flat_map(|l| l.playlists.iter().chain(&l.albums));
    lib.chain(app.sidebar_cache.iter().flatten())
        .find(|c| matches!(&c.target, Target::Album(id) | Target::Playlist(id) if id == key))
        .map_or(&[], |c| &c.thumbs)
}

/// A download of many songs in the Downloads page: its cover (veiled as it goes), its
/// name, how far it's got, and a button to cancel it. True when cancelled.
pub(super) fn download_run(ui: &mut Ui, r: &crate::backend::DownloadRun, thumbs: &[crate::model::Thumb], width: f32) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 64.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 10.0, theme::glass(0.04));
    let img = Rect::from_min_size(rect.min + vec2(10.0, 10.0), Vec2::splat(44.0));
    if r.title.is_empty() {
        p.rect_filled(img, theme::thumb_radius(), theme::glass(0.07));
        widgets::icon_at(ui, img.center(), icon::DOWNLOAD, 20.0, theme::text_dim());
    } else {
        paint_cover(ui, img, thumbs, theme::thumb_radius(), 1.0);
        widgets::download_veil(ui, img, theme::thumb_radius(), &r.key);
    }
    let close = Rect::from_center_size(pos2(rect.right() - 26.0, rect.center().y), Vec2::splat(32.0));
    let x = img.right() + 14.0;
    let w = close.left() - 14.0 - x;
    let title = if r.title.is_empty() { "Selected songs" } else { &r.title };
    widgets::text_at(ui, pos2(x, rect.top() + 11.0), title, theme::semibold(14.0), theme::text(), w);
    widgets::text_at(ui, pos2(x, rect.top() + 30.0), &if r.cancelled { "Stopping\u{2026}".to_owned() } else { format!("{} of {} songs", r.done, r.total) }, theme::regular(12.5), theme::text_dim(), w);
    let bar = Rect::from_min_size(pos2(x, rect.bottom() - 12.0), vec2(w, 3.0));
    let f = theme::anim(ui.ctx(), ("download-run-bar", &r.key), r.done as f32 / r.total.max(1) as f32, 0.4);
    let accent = ui.ctx().data(|d| d.get_temp::<Color32>(egui::Id::new("accent"))).unwrap_or(theme::RED);
    p.rect_filled(bar, 1.5, theme::glass(0.1));
    p.rect_filled(Rect::from_min_size(bar.min, vec2(w * f, bar.height())), 1.5, accent);
    if r.cancelled {
        return false;
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(close));
    widgets::icon_button(&mut child, icon::X, 16.0, "Cancel download", false).clicked()
}

// ------------------------------------------------------------------ artist

pub(super) fn artist(app: &mut App, ui: &mut Ui, id: &str, now: f64) {
    if app.artist.as_ref().is_none_or(|a| a.id != id) {
        placeholder(app, ui, now, 2, CARD);
        return;
    }
    let rows = Rows::new(app, now);
    let accent = app.accent_color();
    let subscribing = app.subscriptions.busy();
    let name = app.artist.as_ref().map(|a| a.name.clone()).unwrap_or_default();
    // The listener's signature service stands in for the name where it has one.
    let signature = app.signature_texture(ui.ctx(), &name);
    let Some(a) = &app.artist else { return };
    let top: Vec<Track> = a.top.iter().filter(|t| rows.shows(t)).cloned().collect();
    let top = &top;
    // Videos stand in for Top songs on a channel with none shown (a user channel, a cover
    // artist), whose page would be empty without them; an artist's page has its songs.
    let videos: Vec<Card> = if top.is_empty() {
        a.videos.iter().filter(|c| !matches!(&c.target, Target::Song(t) if !rows.shows(t))).cloned().collect()
    } else {
        Vec::new()
    };
    let header_tracks: Vec<Track> = if !top.is_empty() {
        top.clone()
    } else {
        videos.iter().filter_map(|c| match &c.target {
            Target::Song(t) => Some(t.clone()),
            _ => None,
        }).collect()
    };
    // The hero, full-bleed at the header aspect the artist pages use (about 1.93:1),
    // fading into the page at the bottom. YouTube's banner draws it — out to the
    // window's own edges: no gutter against the sidebar, none above or right.
    let w = ui.available_width();
    let screen = ui.ctx().input(|i| i.raw.screen_rect.unwrap_or(ui.clip_rect()));
    let screen_h = screen.height();
    let hero_h = (w / 1.93).clamp(240.0, (screen_h * 0.7).max(380.0));
    let (hero, _) = ui.allocate_exact_size(vec2(w, hero_h), Sense::hover());
    let clip = ui.clip_rect();
    // The scroll's clip already spans the panel — its left is the sidebar's own edge,
    // so crossing a page gutter again would paint over the sidebar — and on the
    // right the content's gutter (the set_max_width in `page`) sits inside it. The
    // title strip above is crossed.
    let bleed = Rect::from_min_max(pos2(clip.left(), hero.top() - (clip.top() - screen.top())), pos2(clip.right(), hero.bottom()));
    let outer = ui.clip_rect();
    ui.set_clip_rect(Rect::from_min_max(pos2(bleed.left(), screen.top()), pos2(bleed.right(), clip.bottom())));
    if let Some(t) = a.banner.iter().max_by_key(|t| t.width) {
        let img_ratio = if t.height > 0 { t.width as f32 / t.height as f32 } else { 16.0 / 9.0 };
        // Cover-fit: preserve aspect ratio without stretching; wider banners crop
        // symmetrically at the sides, taller ones keep the top band.
        let uv = banner_cover_uv(img_ratio, bleed.width() / bleed.height().max(1.0));
        ui.painter().rect_filled(bleed, 0.0, theme::glass(0.07));
        widgets::paint_remote(ui, &t.url, bleed, 0.0, uv, Color32::WHITE);
    } else {
        ui.painter().rect_filled(bleed, 0.0, theme::with_alpha(accent, 0.25));
    }
    // The banner melts into the page on every side — a header wash, not a photograph
    // pasted over it — and the name sits in the foot ramp's dark, where the old shade
    // used to cut the image off hard. The ramp takes the page's own colour at the
    // banner's foot: the playing cover's, so the blend follows the background's art
    // instead of sitting as a black band over it.
    let fy = ((bleed.bottom() - screen.top()) / screen_h).clamp(0.0, 1.0);
    widgets::melt_edges(ui, bleed, super::shell::page_line_color(app, fy), 110.0, 64.0, bleed.height() * 0.55);
    // The melt's own ramp lands a shade short of the page, leaving the banner's foot to
    // read as a line. A tight second pass takes the last stretch the rest of the way,
    // and a wash of the same colour bleeds below the edge, so the header marries the
    // background under it instead of ending against it.
    let foot = super::shell::page_line_color(app, fy);
    super::shell::vgradient(ui.painter(), Rect::from_min_max(pos2(bleed.left(), bleed.bottom() - 72.0), pos2(bleed.right(), bleed.bottom())), theme::with_alpha(foot, 0.0), foot);
    super::shell::vgradient(ui.painter(), Rect::from_min_max(pos2(bleed.left(), bleed.bottom()), pos2(bleed.right(), bleed.bottom() + 110.0)), foot, theme::with_alpha(foot, 0.0));
    let x = bleed.left() + PAGE_INSET as f32;
    // The buttons ride the banner's foot, centred on the page and cut exactly in half
    // by its bottom edge — half over the art, half over the melt — which leaves the art
    // above them to the name. The website's play circle in the accent, with the shuffle
    // and the subscribe at its sides as the player's own transparent circles — the
    // subscribe wearing the songs' star.
    let acts = &mut app.actions;
    let play_r = 32.0;
    let side_r = 22.0;
    let cy = bleed.bottom();
    let gap = play_r + side_r + 12.0;
    let cx = bleed.center().x;
    // The transparent discs take their colour from the art they sit on; the glyphs stay
    // white on the dark pages, the theme's own ink on light ones.
    let ink = if theme::light() { theme::text() } else { Color32::WHITE };
    let active = widgets::active_state(ui, &Target::Artist(id.to_owned()));
    let (play_glyph, play_name) = if active == Some(true) { (icon::PAUSE, "Pause") } else { (icon::PLAY, "Play") };
    let prect = Rect::from_center_size(pos2(cx, cy), Vec2::splat(play_r * 2.0));
    let presp = ui.interact(prect, egui::Id::new(("artist-play", id)), Sense::click());
    let presp = widgets::named(presp, play_name).on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), presp.id.with("h"), presp.hovered(), 0.15);
    let pr = prect.shrink(if presp.is_pointer_button_down_on() { 1.0 } else { 0.0 });
    ui.painter().circle_filled(pr.center(), pr.width() / 2.0, theme::lerp_color(accent, Color32::WHITE, 0.1 * h));
    widgets::icon_at(ui, pr.center(), play_glyph, 26.0, Color32::WHITE);
    if presp.clicked() {
        if active.is_some() {
            acts.push(Action::TogglePlay);
        } else if let Some(pl) = a.top_playlist.clone() {
            acts.push(Action::PlayCollection(Target::Playlist(pl), false));
        } else if !header_tracks.is_empty() {
            // All of it from the top.
            acts.push(Action::Play(header_tracks.clone(), 0));
        }
    }
    let srect = Rect::from_center_size(pos2(cx - gap, cy), Vec2::splat(side_r * 2.0));
    let sresp = ui.interact(srect, egui::Id::new(("artist-shuffle", id)), Sense::click());
    let sresp = widgets::named(sresp, "Shuffle").on_hover_cursor(egui::CursorIcon::PointingHand);
    let sh = theme::anim_bool(ui.ctx(), sresp.id.with("h"), sresp.hovered(), 0.15);
    let sr = srect.shrink(if sresp.is_pointer_button_down_on() { 1.0 } else { 0.0 });
    if sh > 0.0 {
        ui.painter().circle_filled(sr.center(), sr.width() / 2.0 + 1.5 * sh, theme::glass(0.1 * sh));
    }
    widgets::icon_at(ui, sr.center(), icon::SHUFFLE, 17.0, ink);
    if sresp.clicked() {
        if let Some(pl) = a.top_playlist.clone() {
            acts.push(Action::PlayCollection(Target::Playlist(pl), true));
        } else if !header_tracks.is_empty() {
            let mut t = header_tracks.clone();
            super::shuffle(&mut t);
            acts.push(Action::Play(t, 0));
        }
    }
    // The subscribe, the songs' star over the transparent disc: filled in the cover's
    // accent while subscribed, with the little pop the player bar's star turns with.
    if a.channel_id.is_some() {
        let rect = Rect::from_center_size(pos2(cx + gap, cy), Vec2::splat(side_r * 2.0));
        ui.add_enabled_ui(!subscribing, |ui| {
            let resp = ui.interact(rect, egui::Id::new(("artist-sub", id)), Sense::click());
            let resp = widgets::named(resp, if a.subscribed { "Subscribed" } else { "Subscribe" }).on_hover_cursor(egui::CursorIcon::PointingHand);
            let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.15);
            let pop = theme::anim_bool(ui.ctx(), egui::Id::new(("artist-subbed", id)), a.subscribed, 0.3);
            let r = rect.shrink(if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 });
            if h > 0.0 {
                ui.painter().circle_filled(r.center(), r.width() / 2.0 + 1.5 * h, theme::glass(0.1 * h));
            }
            let size = 16.0 * (1.0 + 0.25 * (pop * std::f32::consts::PI).sin());
            super::glyphs::draw(ui, r.center(), size, super::glyphs::STAR, ink);
            if pop > 0.0 {
                super::glyphs::draw(ui, r.center(), size, super::glyphs::STAR_FILLED, theme::with_alpha(accent, pop));
            }
            if resp.clicked() {
                acts.push(Action::Subscribe(!a.subscribed));
            }
        });
    }
    // With the buttons out of the art, the name and its subscriber count settle toward
    // the foot's own inset, clear of the circles riding the edge.
    let base = pos2(x, bleed.bottom() - 26.0);
    match &signature {
        // The artist's own hand, credited above it the way a page signs itself off.
        Some(tex) => {
            let tex_size = tex.size_vec2();
            let aspect = tex_size.x / tex_size.y.max(1.0);
            let mut size = vec2(96.0 * aspect, 96.0);
            let max_w = (w * 0.42).min(340.0);
            if size.x > max_w {
                size = vec2(max_w, max_w / aspect);
            }
            let rect = Rect::from_min_size(pos2(base.x, base.y - 40.0 - size.y), size);
            ui.painter().text(pos2(base.x, rect.top() - 8.0), Align2::LEFT_BOTTOM, format!("Signed by {name}"), theme::regular(12.0), Color32::from_white_alpha(199));
            let tex = egui::load::SizedTexture::from_handle(tex);
            egui::Image::from_texture(tex).uv(Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))).paint_at(ui, rect);
        }
        None => {
            ui.painter().text(base - vec2(0.0, 44.0), Align2::LEFT_BOTTOM, &name, theme::bold(58.0), Color32::WHITE);
        }
    }
    if let Some(s) = a.subscribers {
        ui.painter().text(base - vec2(0.0, 18.0), Align2::LEFT_BOTTOM, format!("{} subscribers", compact(s)), theme::regular(14.0), theme::text_dim());
    }
    // The radio, pinned to the image's bottom-right edge where the website keeps its
    // corner button. The About card stacks above it, ending short of it.
    let mut radio_top = None;
    if let Some(first) = header_tracks.first() {
        let text = ui.painter().layout_no_wrap("Radio".to_owned(), theme::semibold(14.0), Color32::PLACEHOLDER);
        let rw = text.size().x + 24.0 + 36.0;
        let rect = Rect::from_min_size(pos2(bleed.right() - PAGE_INSET as f32 - rw, bleed.bottom() - 24.0 - 38.0), vec2(rw, 38.0));
        if widgets::pill_at(ui, rect, "artist-radio", "Radio", Some(icon::RADIO), false).clicked() {
            acts.push(Action::Radio(first.clone()));
        }
        radio_top = Some(rect.top());
    }
    // The About, stacked over the radio in the banner's bottom-right corner: a few rows
    // ending in an ellipsis, the whole card — sized to its text, no pane above the rows
    // for the hover to light up — a click into the full text (with the channel's
    // picture) that used to close the page.
    if let Some(d) = a.description.as_deref().filter(|d| !d.trim().is_empty())
        && bleed.width() >= 640.0
    {
        let aw = (bleed.width() * 0.26).clamp(220.0, 340.0);
        let full = widgets::galley_wrapped(ui, d.trim(), theme::regular(14.0), theme::with_alpha(Color32::WHITE, 0.88), aw, usize::MAX);
        let g = widgets::galley_wrapped(ui, d.trim(), theme::regular(14.0), theme::with_alpha(Color32::WHITE, 0.88), aw, 4);
        let g_size = g.size().y;
        // "More" only says something when rows were actually cut.
        let cut = full.size().y > g_size + 1.0;
        let block_h = 24.0 + g_size + if cut { 30.0 } else { 0.0 };
        // The card sits on the radio's head (the foot ramp's own inset where the radio
        // isn't), right-flush with it, and stays clear of the name running the left
        // flank at the same height.
        let abottom = radio_top.map_or(bleed.bottom() - 24.0, |t| t - 12.0);
        let aright = bleed.right() - PAGE_INSET as f32;
        let aleft = aright - aw;
        let name_w = ui.painter().layout_no_wrap(name.clone(), theme::bold(58.0), Color32::PLACEHOLDER).size().x;
        if aleft > x + name_w + 30.0 {
            let arect = Rect::from_min_max(pos2(aleft, (abottom - block_h).max(bleed.top() + 56.0)), pos2(aright, abottom));
            let resp = widgets::named(ui.interact(arect, egui::Id::new(("artist-about", id)), Sense::click()), "About this artist")
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.15);
            if h > 0.0 {
                ui.painter().rect_filled(arect, 14.0, theme::glass(0.12 * h));
            }
            // The card is its text: the ABOUT header at the top, the rows under it, the
            // More that opens it all at the foot.
            let ty = (arect.bottom() - block_h).max(arect.top());
            ui.painter().text(pos2(arect.left(), ty), Align2::LEFT_TOP, "ABOUT", theme::semibold(11.5), theme::with_alpha(Color32::WHITE, 0.72));
            ui.painter().galley(pos2(arect.left(), ty + 24.0), g, Color32::PLACEHOLDER);
            if cut {
                ui.painter().text(pos2(arect.left(), ty + 24.0 + g_size + 12.0), Align2::LEFT_TOP, "More", theme::semibold(13.5), theme::with_alpha(Color32::WHITE, 0.85));
            }
            if resp.clicked() {
                // The picture rides along when the channel has one (the microformat's);
                // without it the card still opens — the description is the point.
                let avatar = crate::model::pick(&a.avatar, 120).map(str::to_owned);
                app.dialog = Some(Dialog::ArtistAbout { name: name.clone(), description: d.trim().to_owned(), avatar, subscribers: a.subscribers });
            }
        }
    }
    ui.set_clip_rect(outer);
    // An artist of your uploads: all your songs by them, as on the website.
    let uploaded = crate::ytm::uploaded(id);
    if !top.is_empty() {
        ui.add_space(26.0);
        ui.horizontal(|ui| {
            // The website's heading: the arrow after the title opens what the Show all
            // pill listed, and the title clicks with it. With a "Top songs" playlist
            // behind the shelf it opens; without one, the shelf page stands in and
            // lists everything the page holds.
            if widgets::heading_link(ui, if uploaded { "Songs" } else { "Top songs" }, theme::bold(24.0)) {
                match a.top_playlist.clone() {
                    Some(pl) => acts.push(Action::Open(Target::Playlist(pl))),
                    None => acts.push(Action::Go(Page::ArtistShelf { artist: id.to_owned(), title: super::SONGS_SHELF.to_owned() })),
                }
            }
        });
        ui.add_space(12.0);
        // They can be dragged onto a playlist in the sidebar.
        let drag = &mut app.row_drag;
        let list = egui::Id::new(("artist-top", id));
        for (i, t) in top.iter().enumerate().take(if uploaded { top.len() } else { 5 }) {
            // Its own scope, so a picked-up row dims alone.
            ui.push_id(i, |ui| {
                row_drag::grip(ui, drag, list, i, t);
                let o = rows.opts(&app.liked, t, None, true);
                if track_row(ui, t, &o, acts).clicked() {
                    acts.push(Action::Play(top.clone(), i));
                }
            });
        }
        row_drag::carry(ui, drag, list);
    }
    // Albums and singles keep their own shelves now, each with its Show all into the
    // artist's full discography for that kind of release.
    card_row_all(ui, &format!("a-albums-{id}"), "Albums", &a.albums, a.albums_more.is_some(), acts, || Action::Go(Page::ArtistShelf { artist: id.to_owned(), title: "Albums".to_owned() }));
    card_row_all(ui, &format!("a-singles-{id}"), "Singles", &a.singles, a.singles_more.is_some(), acts, || Action::Go(Page::ArtistShelf { artist: id.to_owned(), title: super::SINGLES_SHELF.to_owned() }));
    if !videos.is_empty() {
        card_row(ui, &format!("a-videos-{id}"), "Videos", &videos, acts);
    }
    // Their songs you've saved, less those hidden as explicit.
    let library: Vec<Card> = a.library.iter().filter(|c| !matches!(&c.target, Target::Song(t) if !rows.shows(t))).cloned().collect();
    if !library.is_empty() {
        card_row(ui, &format!("a-lib-{id}"), "From your library", &library, acts);
    }
    card_row(ui, &format!("a-pl-{id}"), "Featured on", &a.playlists, acts);
    card_row(ui, &format!("a-sim-{id}"), "Fans might also like", &a.similar, acts);
}

/// An artist shelf with everything on it (a Show all): the artist's releases for one
/// kind (`cards`), or every song the page listed (`tracks`). The cards open like any
/// shelf's; the songs play in order, like a playlist's rows do.

#[cfg(test)]
mod tests;
