use super::*;

pub(in crate::ui) fn settings_provider_add(app: &mut App, ui: &mut Ui) {
    settings_section(ui, "Add a custom provider", None, None, |ui| {
        let desc = "Paste an addon server's link and MusicBro tries it as a MusicBro addon and as a Monochrome server at the same time, adding it to the formats that answer. Each verdict tells you whether search really works there.";
        let adding_text = format!("One link, both formats {desc}");
        setting_row(ui, "One link, both formats", Some(desc), |ui| {
            if !app.provider_adding && pill(ui, "+  Add a custom provider", None, false).clicked() {
                app.provider_adding = true;
                app.provider_focus = true;
                app.provider_draft.clear();
            }
        });
        // The field and its Add are that row's unit: they show exactly when it does.
        if app.provider_adding && filter_hit(&adding_text) {
            ui.add_space(6.0);
            let resp = crate::ui::text_field(ui, "", &mut app.provider_draft, false, "https://your-provider.example");
            if app.provider_focus {
                resp.request_focus();
                app.provider_focus = false;
            }
            let typed = app.provider_draft.trim().to_owned();
            let slot = app.provider_tests.entry(typed.clone()).or_default().clone();
            let state = slot.lock().unwrap().clone();
            ui.horizontal(|ui| {
                let running = matches!(state, Some(None));
                if !typed.is_empty() && !running && pill(ui, "Add", None, true).clicked() {
                    *slot.lock().unwrap() = Some(None);
                    let (slot, http, link) = (slot.clone(), app.backend.http(), typed.clone());
                    app.backend.spawn(async move {
                        let (bitchord, mono) = tokio::join!(crate::hires::probe_link(&link, &http), crate::providers::probe_monochrome(&http, &link));
                        *slot.lock().unwrap() = Some(Some(ProviderVerdicts { bitchord: Some((bitchord.good(), bitchord.message().to_owned())), mono: Some(mono) }));
                    });
                }
                if typed.is_empty() {
                    ui.label(RichText::new("Paste a link, then Add. Enter works too.").font(theme::regular(12.5)).color(theme::text_faint()));
                } else if running {
                    ui.label(RichText::new("Asking both formats…").font(theme::regular(12.5)).color(theme::text_faint()));
                }
            });
            // Enter in the field adds, the same as the button.
            if resp.lost_focus() {
                let link = app.provider_draft.trim().to_owned();
                if !link.is_empty() && !matches!(slot.lock().unwrap().as_ref(), Some(None)) {
                    let running = matches!(slot.lock().unwrap().as_ref(), Some(None));
                    if !running {
                        *slot.lock().unwrap() = Some(None);
                        let (slot, http, link) = (slot, app.backend.http(), link);
                        app.backend.spawn(async move {
                            let (bitchord, mono) = tokio::join!(crate::hires::probe_link(&link, &http), crate::providers::probe_monochrome(&http, &link));
                            *slot.lock().unwrap() = Some(Some(ProviderVerdicts { bitchord: Some((bitchord.good(), bitchord.message().to_owned())), mono: Some(mono) }));
                        });
                    }
                }
            }
            provider_verdicts(app, ui, &typed, &state);
            ui.add_space(6.0);
        }
        if !app.provider_adding && let Some(v) = &app.provider_last
            && filter_hit("Add a custom provider verdict")
            && FILTER.with_borrow(|f| f.in_section > 0)
        {
            ui.add_space(6.0);
            if let Some((good, msg)) = &v.bitchord {
                ui.label(RichText::new(verdict_line("MusicBro addon", *good, msg)).font(theme::regular(12.5)).color(if *good { theme::GREEN } else { theme::RED }));
            }
            if let Some((good, msg)) = &v.mono {
                ui.label(RichText::new(verdict_line("Monochrome", *good, msg)).font(theme::regular(12.5)).color(if *good { theme::GREEN } else { theme::RED }));
            }
        }
    });
}

/// A format's verdict, or how the ask went.
pub(in crate::ui) fn verdict_line(format: &str, good: bool, msg: &str) -> String {
    if good {
        format!("{format}: {msg}")
    } else {
        format!("{format}: didn't work ({msg})")
    }
}

/// The verdicts of the add-probe while the row is open — and the moment they're in, the
/// link joins every format that answered, the row closes and the verdicts stay below.
pub(in crate::ui) fn provider_verdicts(app: &mut App, ui: &mut Ui, typed: &str, state: &Option<Option<ProviderVerdicts>>) {
    let Some(Some(v)) = state else { return };
    let link = typed.to_owned();
    let mut added = false;
    if let Some((good, _)) = &v.bitchord
        && *good
        && !app.hires_sources.iter().any(|s| s.trim() == link)
    {
        app.hires_sources.push(link.clone());
        app.hires_enabled.push(true);
        added = true;
    }
    if let Some((good, _)) = &v.mono
        && *good
        && !app.mono_servers.iter().any(|s| s.trim() == link)
    {
        app.mono_servers.push(link.clone());
        added = true;
    }
    if added {
        app.backend.set_hires_source(&live_sources(app));
        app.backend.set_monochrome_servers(&live_mono_servers(app));
        app.apply_sources();
    }
    app.provider_last = Some(v.clone());
    app.provider_adding = false;
    app.provider_draft.clear();
    if let Some((good, msg)) = &v.bitchord {
        ui.label(RichText::new(verdict_line("MusicBro addon", *good, msg)).font(theme::regular(12.5)).color(if *good { theme::GREEN } else { theme::RED }));
    }
    if let Some((good, msg)) = &v.mono {
        ui.label(RichText::new(verdict_line("Monochrome", *good, msg)).font(theme::regular(12.5)).color(if *good { theme::GREEN } else { theme::RED }));
    }
}

/// The providers already added: the Bitchord addons, then the Monochrome servers, each
/// row with its Test and its switch; removing is the ×. New ones come from the one
/// button above, which asks both formats at once.
pub(in crate::ui) fn settings_sources_lists(app: &mut App, ui: &mut Ui) {
    settings_section(ui, "MusicBro addons", None, Some("Addon servers that serve hi-res copies of songs. A switched-off addon keeps its place in the list, but no song is looked up on it."), |ui| {
        bitchord_addons_editor(app, ui);
    });
    settings_section(ui, "Monochrome servers", None, Some("Monochrome-format servers you've added, tried before Monochrome's own streamer — they were added for a reason. A site's link is read for the server it plays from. New servers come from \"Add a custom provider\" above, which asks both formats at once."), |ui| {
        mono_servers_editor(app, ui);
    });
}

/// The Monochrome server list: one line per server with its Test. The built-in track
/// streamer has its own row in the priority list and isn't listed here. Test asks the
/// link whether a server answers there — or, for a Monochrome site's link, reads the
/// site for the server it plays from ([`crate::providers::probe_monochrome`]). New
/// servers come from "Add a custom provider" above, which asks both formats at once.
pub(in crate::ui) fn mono_servers_editor(app: &mut App, ui: &mut Ui) {
    let mut edited = false;
    let mut remove = None;
    for i in 0..app.mono_servers.len() {
        let link = app.mono_servers[i].trim().to_owned();
        // One server: field, Test and × are one unit in a search.
        if !filter_show(ui, &format!("Monochrome server {link} test")) {
            continue;
        }
        ui.horizontal(|ui| {
            let field_w = (ui.available_width() - 110.0).max(120.0);
            ui.allocate_ui_with_layout(vec2(field_w, 42.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(field_w);
                if crate::ui::text_field(ui, "", &mut app.mono_servers[i], false, "https://monochrome.example").changed() {
                    edited = true;
                }
            });
            mono_test_button(app, ui, &link);
            if widgets::icon_button(ui, icon::X, 14.0, "Remove server", false).clicked() {
                remove = Some(i);
            }
        });
        let state = app.mono_tests.get(&link).and_then(|s| s.lock().unwrap().clone());
        test_line(ui, &state);
        ui.add_space(6.0);
    }
    if let Some(i) = remove {
        let gone = app.mono_servers.remove(i);
        app.mono_tests.remove(gone.trim());
        edited = true;
    }
    if edited {
        app.backend.set_monochrome_servers(&live_mono_servers(app));
    }
}

/// The Test pill for one Monochrome server link (saved or still being typed).
pub(in crate::ui) fn mono_test_button(app: &mut App, ui: &mut Ui, link: &str) {
    if link.is_empty() {
        ui.add_space(ui.available_width().min(76.0));
        return;
    }
    let slot = app.mono_tests.entry(link.to_owned()).or_default().clone();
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
            let (good, msg) = crate::providers::probe_monochrome(&http, &link).await;
            *slot.lock().unwrap() = Some(Some((good, msg)));
        });
    }
}

/// The verdict line under a Test: green when the probe reached a working server, red
/// when the link (or the server) is wrong, nothing while it asks.
pub(in crate::ui) fn test_line(ui: &mut Ui, state: &Option<Option<(bool, String)>>) {
    let Some(Some((good, msg))) = state else { return };
    let color = if *good { theme::GREEN } else { theme::RED };
    let label = if *good { format!("{msg}") } else { format!("Didn't work: {msg}") };
    ui.label(RichText::new(label).font(theme::regular(12.5)).color(color));
}

/// The Monochrome servers as one newline-separated list, the way the backend reads them.
pub(in crate::ui) fn live_mono_servers(app: &App) -> String {
    app.mono_servers.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

/// Settings › General › Updates: the channel to take them from, and a check on demand.
/// A nightly build of the newest changes is published every night there are some; it can
/// break at any time. Stable follows the finished releases only.
pub(in crate::ui) fn settings_updates(app: &mut App, ui: &mut Ui) {
    use crate::update::State;
    let mut channel = None;
    settings_section(ui, "Updates", None, None, |ui| {
        // A Flatpak gets whichever version Flatpak gives it: there's no channel to pick.
        if !crate::update::flatpak() {
            let desc = "Stable: finished releases, ready for everyday listening.\nNightly: experimental. It can break at any time.";
            setting_row(ui, "Update channel", Some(desc), |ui| {
                let btn = dropdown_button(ui, if app.update_nightly { "Nightly" } else { "Stable" }, 140.0, "Update channel");
                egui::Popup::menu(&btn).show(|ui| {
                    ui.set_width(140.0);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    ui.add_space(4.0);
                    for (label, nightly) in [("Stable", false), ("Nightly", true)] {
                        if option_row(ui, label, nightly == app.update_nightly).clicked() {
                            channel = Some(nightly);
                            ui.close();
                        }
                    }
                    ui.add_space(4.0);
                });
            });
            divider(ui);
        }
        let status = match app.updater.as_ref().map(|u| u.state()) {
            Some(State::Checking) => "Checking for updates…".to_owned(),
            Some(State::Downloading { percent, .. }) => format!("Downloading… {percent}%"),
            Some(State::Ready { version, .. }) => format!("{version} is downloaded. Select Restart to update to install it"),
            Some(State::Available { version, appimage_missing: true, .. }) => format!("{version} is out. No AppImage is available for your system."),
            Some(State::Available { version, .. }) => format!("{version} is out"),
            Some(State::Failed(e)) => format!("The check failed: {e}"),
            _ => format!("You're on {}. Checks run at launch and every six hours.", crate::update::current_version()),
        };
        let mut check = false;
        setting_row(ui, "Check now", Some(&status), |ui| {
            ui.add_enabled_ui(crate::ui::updatable(), |ui| {
                check = pill(ui, "Check for updates", None, false).clicked();
            });
        });
        if check {
            if let Some(u) = &app.updater {
                u.set_nightly(app.update_nightly);
                u.check();
            }
        }
    });
    if let Some(nightly) = channel {
        app.set_update_nightly(nightly);
    }
}

/// Settings › General › About: where this app comes from. Most of it — the playback
/// engine, the UI, the jam sync, the installers — is ytm-rs's code, and the credit
/// for that belongs with ytm-rs. The README's Acknowledgements has the whole list.
pub(in crate::ui) fn settings_about(ui: &mut Ui) {
    settings_section(ui, "About", None, None, |ui| {
        about_row(ui, "A fork of ytm-rs", "By grapedjuice — most of the code this app runs, from playback to the installers, comes from ytm-rs.", "github.com/grapedjuice/ytm-rs", "https://github.com/grapedjuice/ytm-rs");
        divider(ui);
        about_row(ui, "It continues BitChord-PC-Continued", "By jackychan4891 — in the style of the BitChord Android app by kushagrasinghx, which made the icon and hosts the Listen Together relay.", "github.com/jackychan4891/BitChord-PC-Continued", "https://github.com/jackychan4891/BitChord-PC-Continued");
        divider(ui);
        about_row(ui, "Credits", "Changes and additions by LoserDenji and nxfu, with lyrics providers following ForkChord and ideas from Sonora and Mochy-Music. The full list is in the README's Acknowledgements.", "github.com/LoserDenji/Bitchord-Desktop-Revived", "https://github.com/LoserDenji/Bitchord-Desktop-Revived");
        divider(ui);
        about_row(ui, "License", "MusicBro (built into WhatsappBro) is free software under the GPL-3.0 license.", "gnu.org/licenses/gpl-3.0", "https://www.gnu.org/licenses/gpl-3.0");
        if filter_show(ui, "Noto Sans Devanagari font license") {
            divider(ui);
            egui::CollapsingHeader::new("Noto Sans Devanagari font license").show(ui, |ui| {
                ui.add(egui::Label::new(include_str!("../../../assets/fonts/LICENSE-notosansdevanagari.txt")).wrap().selectable(true));
            });
        }
    });
}

/// One About row: like `setting_row`, but the link rides on its own line under the
/// description instead of in the row's control column — a URL long enough to read
/// won't fit in there beside the text without running over it.
pub(in crate::ui) fn about_row(ui: &mut Ui, title: &str, desc: &str, label: &str, url: &str) {
    if !filter_show(ui, &format!("{title} {desc}")) {
        return;
    }
    let w = ui.available_width();
    let title_g = widgets::galley(ui, title, theme::semibold(14.5), theme::text(), w);
    let desc_g = widgets::galley_wrapped(ui, desc, theme::regular(12.5), theme::text_dim(), w, 3);
    let (title_h, desc_h) = (title_g.size().y, desc_g.size().y);
    let color = if theme::light() { Color32::from_rgb(0, 102, 204) } else { Color32::from_rgb(62, 166, 255) };
    let link_g = egui::WidgetText::from(RichText::new(label).font(theme::regular(13.5)).color(color))
        .into_galley(ui, Some(egui::TextWrapMode::Wrap), w, egui::FontSelection::Default);
    let text_h = title_h + 3.0 + desc_h + 6.0 + link_g.size().y;
    let h = (text_h + 26.0).max(58.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let top = rect.center().y - text_h / 2.0;
    ui.painter().galley(pos2(rect.left(), top), title_g, theme::text());
    ui.painter().galley(pos2(rect.left(), top + title_h + 3.0), desc_g, theme::text_dim());
    let lrect = Rect::from_min_size(pos2(rect.left(), top + title_h + 3.0 + desc_h + 6.0), vec2(w, link_g.size().y));
    let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(lrect).layout(egui::Layout::top_down(egui::Align::Min)));
    lui.hyperlink_to(link_g, url);
}

/// Settings › Mini player.
pub(in crate::ui) fn settings_mini(app: &mut App, ui: &mut Ui) {
    use crate::ui::mini;
    let dir = app.backend.data_dir().to_owned();
    let opengl = crate::renderer::active() == crate::renderer::Renderer::OpenGl;
    let desc = if opengl {
        "Experimental. A small pill that shows its controls when you point at it."
    } else {
        "Experimental. A small pill that shows its controls when you point at it. Needs OpenGL, not Vulkan."
    };
    settings_section(ui, "Mini player", None, None, |ui| {
        ui.add_enabled_ui(opengl, |ui| {
            setting_row(ui, "Pill mini player", Some(desc), |ui| {
                let mut on = opengl && mini::pill_saved(&dir);
                if toggle(ui, &mut on, "Pill mini player").changed()
                    && let Err(e) = mini::save_pill(&dir, on)
                {
                    log::warn!("mini player: couldn't save the style: {e}");
                }
            });
            divider(ui);
            setting_row(ui, "Auto-hide controls", Some("In lyrics mode, the top bar and player controls slide away, leaving only the lyrics. They come back while you point at the mini player."), |ui| {
                toggle(ui, &mut app.mini.lyrics_autohide, "Auto-hide controls");
            });
            divider(ui);
            setting_row(ui, "Keep the pill extended in lyrics mode", Some("The mini player stays at its hovered width while lyrics are showing, giving the line more room. Pointing at it still shows the controls."), |ui| {
                toggle(ui, &mut app.mini.pill_extended, "Keep the pill extended in lyrics mode");
            });
            divider(ui);
            setting_row(ui, "Cover art background", Some("The song's cover art fills the mini player card, dimmed behind the lyrics and controls."), |ui| {
                toggle(ui, &mut app.mini.cover_bg, "Cover art background");
            });
            if app.mini.cover_bg {
                divider(ui);
                setting_row(ui, "Cover blur index", None, |ui| {
                    step_slider(ui, &mut app.mini.cover_blur, (0.0, 10.0, 1.0), Some(0.0), |v| format!("{}", v.round() as u32), "Cover blur index");
                });
                divider(ui);
                setting_row(ui, "Cover opacity", None, |ui| {
                    // Fills from the left like a level; a double-click still goes to 100%.
                    step_slider_home(ui, &mut app.mini.cover_opacity, (0.0, 100.0, 1.0), Some(0.0), Some(100.0), |v| format!("{}%", v.round() as u32), "Cover opacity");
                });
            }
        });
        divider(ui);
        setting_row(ui, "Keep on top", Some("The mini player stays above other windows."), |ui| {
            let mut on = app.mini.pinned;
            if toggle(ui, &mut on, "Keep on top").changed() {
                app.mini.set_pinned(ui.ctx(), on);
            }
        });
        if opengl && mini::pill_saved(&dir) != mini::pill_active() {
            divider(ui);
            let mut restart = false;
            setting_row(ui, "Restart to apply", Some("The mini player changes style from the next start."), |ui| {
                restart = pill(ui, "Restart now", None, true).clicked();
            });
            if restart {
                app.restart(ui.ctx());
            }
        }
    });
}

/// Settings › Downloads.
pub(in crate::ui) fn settings_downloads(ui: &mut Ui) {
    settings_section(ui, "Downloads", None, Some("Download songs from their menu, or whole albums and playlists from their page. They're saved at the best quality your account gets, tagged with their cover art, and play from the file, even offline."), |ui| {
        let folder = crate::downloads::folder().display().to_string();
        setting_row(ui, "Download folder", Some(&folder), |ui| {
            if pill(ui, "Change", None, false).clicked() {
                crate::downloads::pick_folder(ui.ctx());
            }
            ui.add_space(6.0);
            if pill(ui, "Open", Some(icon::FOLDER_OPEN), false).clicked() {
                crate::downloads::open_folder();
            }
        });
    });
}

/// Settings › Lyrics: the better-lyrics extension's options.
pub(in crate::ui) fn settings_lyrics(app: &mut App, ui: &mut Ui) {
    settings_section(ui, "Lyrics", None, None, |ui| {
        setting_row(ui, "Romanization", Some("Japanese, Korean, Chinese, Cyrillic and other scripts in Latin letters. Timed with the lyrics when the source has it."), |ui| {
            toggle(ui, &mut app.show_roman, "Romanization");
        });
        divider(ui);
        setting_row(ui, "Translation", Some("Translated by Unison, or Google when it can't. Lyrics that ship their own translation use it."), |ui| {
            toggle(ui, &mut app.show_trans, "Translation");
        });
        divider(ui);
        setting_row(ui, "Translate into", None, |ui| {
            let current = crate::ui::lyric_prefs::LANGUAGES.iter().find(|(c, _)| *c == app.lyric_prefs.target).map_or(app.lyric_prefs.target.as_str(), |(_, n)| n);
            let btn = dropdown_button(ui, current, 200.0, "Translate into");
            let just_opened = btn.clicked();
            egui::Popup::menu(&btn).show(|ui| {
                ui.set_width(200.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    ui.add_space(4.0);
                    for (code, name) in crate::ui::lyric_prefs::LANGUAGES {
                        let on = app.lyric_prefs.target == *code;
                        let row = option_row(ui, name, on);
                        if on && just_opened {
                            row.scroll_to_me(Some(egui::Align::Center));
                        }
                        if row.clicked() {
                            app.lyric_prefs.target = (*code).to_owned();
                            ui.close();
                        }
                    }
                    ui.add_space(4.0);
                });
            });
        });
        divider(ui);
        setting_row(ui, "Text size", Some("Make the lyrics larger or smaller. Works on top of the theme's own size."), |ui| {
            let (min, max, step) = crate::ui::lyric_prefs::TEXT_SCALE;
            let v = &mut app.lyric_prefs.text_scale;
            if ui.add_enabled(*v < max - 0.01, egui::Button::new("+").min_size(vec2(28.0, 26.0))).on_hover_text("Larger").clicked() {
                *v = ((*v + step) * 10.0).round() / 10.0;
            }
            ui.label(egui::RichText::new(format!("{:.0}%", *v * 100.0)).font(theme::semibold(13.0)));
            if ui.add_enabled(*v > min + 0.01, egui::Button::new("−").min_size(vec2(28.0, 26.0))).on_hover_text("Smaller").clicked() {
                *v = ((*v - step) * 10.0).round() / 10.0;
            }
        });
        divider(ui);
        setting_row(ui, "Lyrics at the screen's refresh rate", Some("Synced lyrics animate as fast as your screen refreshes, such as 144 fps on a 144 Hz monitor, instead of 60. Smoother on fast screens, for more CPU and graphics work."), |ui| {
            if toggle(ui, &mut app.lyrics_full_rate, "Lyrics at the screen's refresh rate").changed() {
                // A bundle (Settings › Appearance) set this too; a hand change isn't one.
                app.visual = theme::VisualPreset::Custom;
            }
        });
        divider(ui);
        // Offsets: seconds taken off the lyrics clock, as the extension's dock sets them.
        for (title, desc, which) in [
            ("Timing offset", "Shift all lyrics later (+) or earlier (−).", 0),
            ("Word-synced trim", "Extra shift for syllable and word-synced lyrics.", 1),
            ("Line-synced trim", "Extra shift for line-synced lyrics.", 2),
        ] {
            setting_row(ui, title, Some(desc), |ui| {
                let v = match which {
                    0 => &mut app.lyric_prefs.global_offset,
                    1 => &mut app.lyric_prefs.word_trim,
                    _ => &mut app.lyric_prefs.line_trim,
                };
                if ui.add(egui::Button::new("+").min_size(vec2(28.0, 26.0))).on_hover_text("Later").clicked() {
                    *v = ((*v + 0.1) * 10.0).round() / 10.0;
                }
                ui.label(egui::RichText::new(format!("{:+.1} s", *v).replace("+0.0", "0.0")).font(theme::semibold(13.0)));
                if ui.add(egui::Button::new("−").min_size(vec2(28.0, 26.0))).on_hover_text("Earlier").clicked() {
                    *v = ((*v - 0.1) * 10.0).round() / 10.0;
                }
            });
            divider(ui);
        }
        // Source order: the first enabled source with lyrics for a song is shown; the
        // lyrics toolbar can pick another for that song. The row and the order rows
        // with their arrows are one unit in a search.
        let desc = "Tried in this order. Switch one off to skip it; the toolbar under the lyrics picks a different one for a single song.";
        let names = app.lyric_prefs.order.iter().map(|(p, _)| p.name()).collect::<Vec<_>>().join(" ");
        if filter_show(ui, &format!("Lyrics sources {desc} {names} order arrows")) {
            setting_row_shown(ui, "Lyrics sources", Some(desc), 210.0, |_| {});
            let n = app.lyric_prefs.order.len();
            let mut swap: Option<(usize, usize)> = None;
            for (i, entry) in app.lyric_prefs.order.iter_mut().enumerate() {
                let (p, on) = *entry;
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
                let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                let mut enabled = on;
                if toggle(&mut row, &mut enabled, p.name()).changed() {
                    entry.1 = enabled;
                }
                row.add_space(10.0);
                let kind = match p.sync() {
                    crate::lyrics::SyncKind::Syllable => "syllable",
                    crate::lyrics::SyncKind::Word => "word",
                    crate::lyrics::SyncKind::Line => "line",
                    crate::lyrics::SyncKind::Unsynced => "plain",
                };
                row.label(egui::RichText::new(p.name()).font(theme::semibold(13.5)).color(if on { theme::text() } else { theme::text_dim() }));
                row.label(egui::RichText::new(kind).font(theme::regular(12.0)).color(theme::text_dim()));
                row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(i + 1 < n, egui::Button::new("↓").min_size(vec2(28.0, 24.0))).on_hover_text("Lower").clicked() {
                        swap = Some((i, i + 1));
                    }
                    if ui.add_enabled(i > 0, egui::Button::new("↑").min_size(vec2(28.0, 24.0))).on_hover_text("Higher").clicked() {
                        swap = Some((i, i - 1));
                    }
                });
            }
            if let Some((a, b)) = swap {
                app.lyric_prefs.order.swap(a, b);
            }
            ui.add_space(6.0);
        }
    });
}

/// Settings › Appearance › Artist pages: the listener's own signature service.
pub(in crate::ui) fn settings_artists(app: &mut App, ui: &mut Ui) {
    settings_section(ui, "Artist pages", None, None, |ui| {
        // The row and its link field are one unit in a search.
        let desc = "A link to your own signature API. Artists get their handwritten signature, with “Signed by …” above it, standing in for their name in the page header; without a signature, their name is set in type.";
        if filter_show(ui, &format!("Signature service {desc} link")) {
            setting_row_shown(ui, "Signature service", Some(desc), 210.0, |_| {});
            divider(ui);
            ui.add_space(12.0);
            if crate::ui::text_field(ui, "Link", &mut app.signature_api, false, "https://your-signature-service.example").changed() {
                app.signature_reset();
            }
            ui.add_space(12.0);
        }
    });
}

/// Settings › Appearance.
pub(in crate::ui) fn settings_appearance(app: &mut App, ui: &mut Ui) {
    settings_section(ui, "Appearance", None, None, |ui| {
        let desc = if cfg!(windows) {
            "Light or dark pages. System follows Windows' app mode. Now playing stays dark, over the album art."
        } else {
            "Light or dark pages. System follows your system's setting. Now playing stays dark, over the album art."
        };
        let mut pick = None;
        setting_row(ui, "Mode", Some(desc), |ui| {
            let btn = dropdown_button(ui, app.appearance.label(), 160.0, "Mode");
            egui::Popup::menu(&btn).show(|ui| {
                ui.set_width(160.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.add_space(4.0);
                for a in theme::Appearance::ALL {
                    if option_row(ui, a.label(), a == app.appearance).clicked() {
                        pick = Some(a);
                        ui.close();
                    }
                }
                ui.add_space(4.0);
            });
        });
        if let Some(a) = pick {
            app.appearance = a;
        }
        divider(ui);
        // The row and its bundle: picking one sets every setting it owns, and changing
        // any of those by hand (here or in Lyrics, for the refresh rate) returns to
        // Custom, so the label never claims a bundle that isn't in force.
        setting_row(ui, "Visual preset", Some("A bundle of the visual settings below. Barebones turns every animation and glow off for older computers — Now playing keeps the theme's own backdrop, held still, and the lyrics take the Light renderer; nothing about playback changes. High visual turns them all on. Changing any of these settings afterwards returns to Custom."), |ui| {
            let mut pick = None;
            let btn = dropdown_button(ui, app.visual.label(), 160.0, "Visual preset");
            egui::Popup::menu(&btn).show(|ui| {
                ui.set_width(160.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.add_space(4.0);
                for v in theme::VisualPreset::ALL {
                    if option_row(ui, v.label(), v == app.visual).clicked() {
                        pick = Some(v);
                        ui.close();
                    }
                }
                ui.add_space(4.0);
            });
            if let Some(v) = pick {
                app.visual = v;
                app.apply_visual(Some(ui.ctx()));
            }
        });
        divider(ui);
        setting_row(ui, "Animated background", Some("The album art slowly drifts behind everything."), |ui| {
            if toggle(ui, &mut app.anim_bg, "Animated background").changed() {
                app.visual = theme::VisualPreset::Custom;
            }
        });
        divider(ui);
        setting_row(ui, "Pulse with the music", Some("The background swells with the beat."), |ui| {
            if toggle(ui, &mut app.reactive_bg, "Pulse with the music").changed() {
                app.visual = theme::VisualPreset::Custom;
            }
        });
        divider(ui);
        setting_row(ui, "Disable heavy background blur", Some("Replaces intensive GPU shader blur effects with a clean static ambient tint. Drastically reduces GPU usage, heat and battery consumption on integrated GPUs."), |ui| {
            if toggle(ui, &mut app.disable_blur, "Disable heavy background blur").changed() {
                app.visual = theme::VisualPreset::Custom;
            }
        });
        divider(ui);
        setting_row(ui, "Ambient light", Some("Now playing glows with the video's colours around it."), |ui| {
            if toggle(ui, &mut app.ambient_light, "Ambient light").changed() {
                app.visual = theme::VisualPreset::Custom;
            }
        });
        divider(ui);
        setting_row(ui, "Animated covers", Some("Where Apple Music has a clip for a song or its album, the cover moves in Now playing and on the album page, looping while the music plays and holding still when it's paused. Finding them sends each song's title and artist to Apple Music, remembered on disk so each song asks once."), |ui| {
            if toggle(ui, &mut app.animated_covers, "Animated covers").changed() {
                app.visual = theme::VisualPreset::Custom;
            }
        });
        divider(ui);
        setting_row(ui, "Now playing backdrop", Some("What plays behind the full-screen player: the theme's own, or one of the alternatives without editing the theme."), |ui| {
            use crate::preset::BgMode;
            let label = |m: Option<BgMode>| match m {
                None => "Theme default".to_owned(),
                Some(m) => match m {
                    BgMode::Kawarp => "Animated warp".to_owned(),
                    BgMode::CoverStatic => "Blurred cover".to_owned(),
                    BgMode::AccentGradient => "Flat accent".to_owned(),
                    BgMode::Solid => "Solid colour".to_owned(),
                    BgMode::CoverFullbleed => "Full-bleed cover".to_owned(),
                },
            };
            let mut pick: Option<Option<BgMode>> = None;
            let btn = dropdown_button(ui, &label(app.np_bg), 220.0, "Now playing backdrop");
            egui::Popup::menu(&btn).show(|ui| {
                ui.set_width(220.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.add_space(4.0);
                for option in [None, Some(BgMode::Kawarp), Some(BgMode::CoverStatic), Some(BgMode::AccentGradient), Some(BgMode::Solid), Some(BgMode::CoverFullbleed)] {
                    if option_row(ui, &label(option), option == app.np_bg).clicked() {
                        pick = Some(option);
                        ui.close();
                    }
                }
                ui.add_space(4.0);
            });
            if let Some(p) = pick {
                app.np_bg = p;
                app.visual = theme::VisualPreset::Custom;
            }
        });
        divider(ui);
        setting_row(ui, "Reduce motion", Some("Every transition lands at once — panels, hover states, the now-playing slide — and a record cover stops spinning. The lyrics' own sweep keeps its timing; how fast it redraws is set in Lyrics."), |ui| {
            if toggle(ui, &mut app.reduce_motion, "Reduce motion").changed() {
                theme::set_motion(!app.reduce_motion);
                theme::install_style(ui.ctx());
                app.visual = theme::VisualPreset::Custom;
            }
        });
        divider(ui);
        setting_row(ui, "Cover shadow and glow", Some("The soft shadow and the glow under the cover in Now playing."), |ui| {
            if toggle(ui, &mut app.cover_fx, "Cover shadow and glow").changed() {
                app.visual = theme::VisualPreset::Custom;
            }
        });
        divider(ui);
        setting_row(ui, "Lyric blur and glow", Some("The theme's blur on lines still to come and glow on the word being sung, in Now playing. Off leaves every line sharp and plain — much less work per frame."), |ui| {
            if toggle(ui, &mut app.lyric_fx, "Lyric blur and glow").changed() {
                app.visual = theme::VisualPreset::Custom;
            }
        });
        divider(ui);
        // Moved in from Lyrics: a visual effect among the others, so the presets reach it
        // (Barebones leaves it off with every other glow).
        setting_row(ui, "Intensive glow", Some("Light the word being sung with a far stronger glow than the theme's own, the way am-lyrics does it. Strength sets how far it goes."), |ui| {
            if toggle(ui, &mut app.lyric_prefs.glow_boost, "Intensive glow").changed() {
                app.visual = theme::VisualPreset::Custom;
            }
        });
        if app.lyric_prefs.glow_boost {
            divider(ui);
            setting_row(ui, "Glow strength", Some("How far the intensive glow goes, from a hint to all the way in."), |ui| {
                let (min, max, step) = crate::ui::lyric_prefs::GLOW_STRENGTH;
                let v = &mut app.lyric_prefs.glow_strength;
                if ui.add_enabled(*v < max - 0.01, egui::Button::new("+").min_size(vec2(28.0, 26.0))).on_hover_text("Stronger").clicked() {
                    *v = ((*v + step) * 10.0).round() / 10.0;
                }
                ui.label(egui::RichText::new(format!("{:.0}%", *v * 100.0)).font(theme::semibold(13.0)));
                if ui.add_enabled(*v > min + 0.01, egui::Button::new("−").min_size(vec2(28.0, 26.0))).on_hover_text("Softer").clicked() {
                    *v = ((*v - step) * 10.0).round() / 10.0;
                }
            });
        }
        divider(ui);
        setting_row(ui, "Lyrics renderer", Some("How the synced lyrics are drawn. Full is every per-letter animation; Light, ported from Sonora, draws whole words with a plain clipped sweep and one eased scroll — much the same look for a fraction of the work each frame. It gives up the letter waves, the words' sideways pop and the line's swell; Barebones uses it."), |ui| {
            let mut pick = None;
            let btn = dropdown_button(ui, if app.lyric_light { "Light" } else { "Full" }, 160.0, "Lyrics renderer");
            egui::Popup::menu(&btn).show(|ui| {
                ui.set_width(160.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.add_space(4.0);
                for (label, light) in [("Full", false), ("Light", true)] {
                    if option_row(ui, label, light == app.lyric_light).clicked() {
                        pick = Some(light);
                        ui.close();
                    }
                }
                ui.add_space(4.0);
            });
            if let Some(light) = pick {
                app.lyric_light = light;
                app.visual = theme::VisualPreset::Custom;
            }
        });
        divider(ui);
        setting_row(ui, "Accent-coloured controls", Some("The play button and volume slider in the accent colour, like the progress line."), |ui| {
            toggle(ui, &mut app.accent_controls, "Accent-coloured controls");
        });
        divider(ui);
        setting_row(ui, "Volume control", Some("How the volume shows at Now playing's left edge. Bar is the slim slider that grows out of the margin; Edge dial is the half disc pressed on the window's border, its level read round the rim. Bar is the app's own look."), |ui| {
            let mut pick = None;
            let btn = dropdown_button(ui, if app.np_vol_dial { "Edge dial" } else { "Bar" }, 160.0, "Volume control");
            egui::Popup::menu(&btn).show(|ui| {
                ui.set_width(160.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.add_space(4.0);
                for (label, dial) in [("Bar", false), ("Edge dial", true)] {
                    if option_row(ui, label, dial == app.np_vol_dial).clicked() {
                        pick = Some(dial);
                        ui.close();
                    }
                }
                ui.add_space(4.0);
            });
            if let Some(dial) = pick {
                app.np_vol_dial = dial;
            }
        });
        divider(ui);
        setting_row(ui, "Font", Some("For the whole app and the lyrics. Any font installed on this computer works, e.g. one made for your language."), |ui| {
            if let Some(name) = font_picker(ui) {
                theme::set_font_choice(&name);
                app.chrome_applied = None;
            }
        });
        divider(ui);
        let hidden = app.hidden_playlists.len();
        let desc = match hidden {
            0 => "Nothing hidden. Right-click a playlist in the sidebar to hide it from there.".to_owned(),
            1 => "1 playlist is hidden from the sidebar. Right-click a playlist there to hide or show it.".to_owned(),
            n => format!("{} playlists are hidden from the sidebar. Right-click a playlist there to hide or show it.", thousands(n as u64)),
        };
        setting_row(ui, "Hidden playlists", Some(&desc), |ui| {
            if hidden > 0 && pill(ui, "Show all", None, false).clicked() {
                app.hidden_playlists.clear();
            }
        });
        divider(ui);
        settings_zoom(ui);
    });
}

/// Settings › Appearance › Zoom: the size of everything, as Ctrl + plus / minus sets it.
pub(in crate::ui) fn settings_zoom(ui: &mut Ui) {
    const STEPS: [f32; 9] = [0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];
    let pct = |z: f32| format!("{}%", (z * 100.0).round() as i32);
    let zoom = ui.ctx().zoom_factor();
    let mut pick = None;
    setting_row(ui, "Zoom", Some("Makes everything bigger or smaller. Ctrl + plus and Ctrl + minus do the same, and Ctrl + 0 goes back to 100%."), |ui| {
        let btn = dropdown_button(ui, &pct(zoom), 120.0, "Zoom");
        egui::Popup::menu(&btn).show(|ui| {
            ui.set_width(120.0);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(4.0);
            for z in STEPS {
                if option_row(ui, &pct(z), (z - zoom).abs() < 0.005).clicked() {
                    pick = Some(z);
                    ui.close();
                }
            }
            ui.add_space(4.0);
        });
    });
    if let Some(z) = pick {
        ui.ctx().set_zoom_factor(z);
    }
}

/// Settings › General's first card: the project's Discord server — the same place the
/// update catalogue's news lands first.
pub(in crate::ui) fn settings_community(ui: &mut Ui) {
    settings_section(ui, "Community", None, None, |ui| {
        setting_row(ui, "Join the Discord server", Some("Release news as it happens, help with the app, and the talk the project runs on."), |ui| {
            if pill(ui, "Join server", Some(icon::USERS), true).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(crate::discord::DISCORD_INVITE));
            }
        });
    });
}

/// Settings › Window.
pub(in crate::ui) fn settings_window(app: &mut App, ui: &mut Ui) {
    settings_section(ui, "Sidebar", None, None, |ui| {
        setting_row(ui, "Collapse sidebar", Some("Show only icons in the music sidebar, for narrow views."), |ui| {
            toggle(ui, &mut app.sidebar_collapsed, "Collapse sidebar");
        });
    });
}

/// Settings › Account › Connections: Last.fm scrobbling.
pub(in crate::ui) fn settings_connections(app: &mut App, ui: &mut Ui) {
    settings_section(ui, "Connections", None, None, |ui| {
        let busy = app.lastfm_busy.load(Ordering::Relaxed);
        let desc = match &app.lastfm_user {
            Some(name) => format!("Scrobbling what you play to {name}'s profile."),
            None if busy => "Allow MusicBro on the Last.fm page that opened in your browser.".to_owned(),
            None => "Scrobble what you play to your Last.fm profile.".to_owned(),
        };
        let (mut lf_connect, mut lf_disconnect) = (false, false);
        setting_row(ui, "Last.fm", Some(&desc), |ui| {
            if app.lastfm_user.is_some() {
                lf_disconnect = pill(ui, "Disconnect", None, false).clicked();
            } else if busy {
                ui.spinner();
            } else {
                lf_connect = pill(ui, "Connect", None, false).clicked();
            }
        });
        if lf_connect {
            app.lastfm_sign_in();
        }
        if lf_disconnect {
            app.lastfm_sign_out();
        }
    });
}

/// Settings › Network: the proxy everything goes through, a connection test, and a
/// restart when the setting changed.
pub(in crate::ui) fn network(app: &mut App, ui: &mut Ui) {
    use crate::proxy::{self, Setting};
    const HIGHLIGHT_SECS: f64 = 3.0;
    setting_row(ui, "Backup stream", Some("Play songs through Safari's HLS when YouTube refuses the usual stream partway, as VPNs make it. Starts each song a little slower."), |ui| {
        let response = toggle(ui, &mut app.backup_stream, "Backup stream");
        let now = ui.input(|input| input.time);
        if std::mem::take(&mut app.reveal_backup_setting) {
            response.scroll_to_me(Some(egui::Align::Center));
            response.request_focus();
            app.backup_setting_highlight_until = now + HIGHLIGHT_SECS;
        }
        let remaining = app.backup_setting_highlight_until - now;
        if remaining > 0.0 {
            let elapsed = (HIGHLIGHT_SECS - remaining) as f32;
            let pulse = 0.5 + 0.5 * (elapsed * std::f32::consts::TAU).cos();
            let fade = (remaining / 0.25).min(1.0) as f32;
            let color = theme::with_alpha(app.accent_color(), (0.2 + 0.8 * pulse) * fade);
            let stroke = egui::Stroke::new(2.0, color);
            ui.painter().rect_stroke(response.rect.expand(4.0), response.rect.height() / 2.0 + 4.0, stroke, egui::StrokeKind::Outside);
            ui.ctx().request_repaint();
        }
        if response.changed() {
            app.backend.set_backup_stream(app.backup_stream);
        }
    });
    divider(ui);
    let same = |a: &Setting, b: &Setting| std::mem::discriminant(a) == std::mem::discriminant(b);
    let mut pick = None;
    setting_row(ui, "Proxy", Some("Send everything MusicBro fetches through a proxy: songs, lyrics, sign-in and Listen together."), |ui| {
        let btn = dropdown_button(ui, app.proxy_mode.label(), 220.0, "Proxy");
        egui::Popup::menu(&btn).show(|ui| {
            ui.set_width(220.0);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(4.0);
            for s in [Setting::System, Setting::Off, Setting::Custom(String::new())] {
                if option_row(ui, s.label(), same(&s, &app.proxy_mode)).clicked() {
                    pick = Some(s);
                    ui.close();
                }
            }
            ui.add_space(4.0);
        });
    });
    if let Some(s) = pick {
        app.proxy_error = None;
        *app.proxy_test.lock().unwrap() = None;
        app.proxy_mode = s.clone();
        // System and Off take effect as picked; a custom address once it's saved.
        if !matches!(s, Setting::Custom(_)) {
            match proxy::save(app.backend.data_dir(), &s) {
                Ok(()) => app.proxy_saved = s,
                Err(e) => app.proxy_error = Some(format!("{e:#}")),
            }
        }
    }
    match &app.proxy_mode {
        Setting::System => {
            divider(ui);
            match (proxy::system(), cfg!(windows)) {
                (Some(p), true) => {
                    setting_row(ui, "System proxy", Some(&format!("Windows is set to use {}.", proxy::redact(&p))), |_| {});
                }
                (None, true) => {
                    setting_row(ui, "System proxy", Some("Windows isn't set to use a proxy, so MusicBro connects directly."), |_| {});
                }
                (Some(p), false) => {
                    setting_row(ui, "System proxy", Some(&format!("The environment sets {}.", proxy::redact(&p))), |_| {});
                }
                (None, false) => {
                    setting_row(ui, "System proxy", Some("No HTTPS_PROXY or ALL_PROXY is set, so MusicBro connects directly."), |_| {});
                }
            }
        }
        Setting::Custom(_) => {
            divider(ui);
            // The address, its Save and the note are the Proxy row's unit in a search.
            if filter_show(ui, "Proxy custom address save password secret store") {
                ui.add_space(12.0);
                crate::ui::text_field(ui, "Address", &mut app.proxy_url, false, "http://127.0.0.1:8080 or socks5://user:pass@host:1080");
                ui.add_space(10.0);
                let custom = Setting::Custom(app.proxy_url.trim().to_owned());
                let saved = app.proxy_saved == custom;
                let mut save = false;
                ui.horizontal(|ui| {
                    save = pill(ui, if saved { "Saved" } else { "Save" }, None, !saved).clicked() && !saved;
                    ui.add_space(8.0);
                    ui.label(RichText::new(format!("A password in the address is kept in {}.", crate::ui::secret_store())).font(theme::regular(12.5)).color(theme::text_dim()));
                });
                if save {
                    match proxy::save(app.backend.data_dir(), &custom) {
                        Ok(()) => {
                            app.proxy_saved = custom;
                            app.proxy_error = None;
                        }
                        Err(e) => app.proxy_error = Some(format!("{e:#}")),
                    }
                }
                ui.add_space(12.0);
            }
        }
        Setting::Off => {}
    }
    if let Some(e) = &app.proxy_error
        && filter_show(ui, "proxy error didn't connect save")
    {
        ui.label(RichText::new(e).font(theme::regular(12.5)).color(theme::RED));
        ui.add_space(8.0);
    }
    divider(ui);
    let result = app.proxy_test.lock().unwrap().clone();
    let desc = match &result {
        Some(Some((_, msg))) => msg.clone(),
        Some(None) => "Checking…".to_owned(),
        None => "Checks that YouTube Music answers through this setting.".to_owned(),
    };
    setting_row(ui, "Test connection", Some(&desc), |ui| {
        if matches!(result, Some(None)) {
            ui.spinner();
        } else if pill(ui, "Test", None, false).clicked() {
            let s = match &app.proxy_mode {
                Setting::Custom(_) => Setting::Custom(app.proxy_url.trim().to_owned()),
                other => other.clone(),
            };
            let (slot, b) = (app.proxy_test.clone(), app.backend.clone());
            *slot.lock().unwrap() = Some(None);
            app.backend.spawn(async move {
                let out = match proxy::test(&s).await {
                    Ok(t) => (true, format!("Working: YouTube Music answered in {} ms.", t.as_millis())),
                    Err(e) => (false, format!("Didn't connect: {e:#}")),
                };
                *slot.lock().unwrap() = Some(Some(out));
                b.wake();
            });
        }
    });
    if app.proxy_saved != *proxy::active() {
        divider(ui);
        let mut restart = false;
        setting_row(ui, "Restart to apply", Some("The new proxy setting is used from the next start."), |ui| {
            restart = pill(ui, "Restart now", None, true).clicked();
        });
        if restart {
            app.restart(ui.ctx());
        }
    }
}

/// The font setting: the theme's own, a bundled face, or one installed on this PC.
/// Returns the new choice ("" for the theme's).
pub(in crate::ui) fn font_picker(ui: &mut Ui) -> Option<String> {
    let current = theme::font_choice();
    let btn = dropdown_button(ui, if current.is_empty() { "Theme's font" } else { &current }, 220.0, "Font");
    let just_opened = btn.clicked();
    let mut picked = None;
    egui::Popup::menu(&btn).show(|ui| {
        ui.set_width(220.0);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            ui.add_space(4.0);
            let mut row = |ui: &mut Ui, label: &str, value: &str| {
                let on = current.eq_ignore_ascii_case(value);
                let r = option_row(ui, label, on);
                if on && just_opened {
                    r.scroll_to_me(Some(egui::Align::Center));
                }
                if r.clicked() {
                    picked = Some(value.to_owned());
                    ui.close();
                }
            };
            row(ui, "Theme's font", "");
            for name in theme::BUNDLED_FONTS {
                row(ui, name, name);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new("Installed on this computer").font(theme::semibold(12.0)).color(theme::text_faint()));
            });
            ui.add_space(4.0);
            let ctx = ui.ctx().clone();
            match theme::installed_fonts(move || ctx.request_repaint()) {
                Some(fonts) => {
                    for f in fonts {
                        row(ui, &f.name, &f.name);
                    }
                }
                None => {
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(RichText::new("Looking for fonts…").font(theme::regular(13.0)).color(theme::text_dim()));
                    });
                }
            }
            ui.add_space(4.0);
        });
    });
    picked.filter(|p| *p != current)
}

/// Where the music plays, by name: the sound card's or the speakers', saying so if
/// they're not there. Speakers are found in the background, so this is read afresh.
pub(in crate::ui) fn destination_label(app: &App) -> String {
    use crate::destination::{self, Destination};
    let missing = |name: &str| format!("{name} (not connected)");
    match &app.destination {
        Destination::Local(None) => crate::ui::system_device_label().to_owned(),
        Destination::Local(Some(id)) => match app.output_devices.iter().find(|d| &d.id == id) {
            Some(d) => d.name.clone(),
            None if app.output_devices.is_empty() => app.destination_name.clone(),
            None => missing(&app.destination_name),
        },
        Destination::Remote { members, .. } => match destination::find_all(members) {
            Some(found) => found.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", "),
            None => missing(&app.destination_name),
        },
    }
}

pub(in crate::ui) fn play_on_picker(app: &mut App, ui: &mut Ui) {
    let btn = dropdown_button(ui, &destination_label(app), 210.0, "Output device");
    play_on_menu(app, &btn, 340.0);
}

/// "Play on", from `btn`: this computer's sound cards, then speakers on the network.
/// For Settings › Play on and the player bar's button.
pub(in crate::ui) fn play_on_menu(app: &mut App, btn: &egui::Response, width: f32) {
    use crate::destination::{self, Destination};
    // Listed when opened, so a device that just connected shows up. Only then: the player
    // bar draws this every frame, and listing asks the system each time.
    let opened = btn.clicked();
    // When speakers began to be looked for, to say so for a while: they answer in seconds.
    let since = egui::Id::new("play-on-looking");
    let mut pick: Option<(Destination, String)> = None;
    // It stays open on a pick, to watch the speaker connect or pick again.
    let popup = egui::Popup::menu(btn).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    popup.show(|ui| {
        if opened {
            let card = match &app.destination {
                Destination::Local(id) => id.as_deref(),
                Destination::Remote { .. } => None,
            };
            app.output_devices = crate::audio::output_devices(card);
            destination::discover();
            // The time first: reading it inside `data_mut` would wait on the lock it holds.
            let now = ui.ctx().input(|i| i.time);
            ui.ctx().data_mut(|d| d.insert_temp(since, now));
        }
        // Speakers turn up as they answer, and connect a while after they're picked.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        ui.set_width(width);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            ui.add_space(4.0);
            crate::ui::nowplaying::menu_caption(ui, "On this computer");
            // The speaker mark: not the bar's PNG glyph (the icon font has no monitor
            // speaker), its speaker-with-waves instead.
            let speaker = Some(theme::icon::VOLUME_2);
            // A sound card plays at once: nothing to watch, so the menu closes as it did.
            if option_row_marked(ui, crate::ui::system_device_label(), speaker, app.destination == Destination::Local(None)).clicked() {
                pick = Some((Destination::Local(None), String::new()));
                ui.close();
            }
            for d in &app.output_devices {
                if option_row_marked(ui, &d.name, speaker, app.destination == Destination::Local(Some(d.id.clone()))).clicked() {
                    pick = Some((Destination::Local(Some(d.id.clone())), d.name.clone()));
                    ui.close();
                }
            }
            crate::ui::nowplaying::menu_divider(ui);
            crate::ui::nowplaying::menu_caption(ui, "On your network");
            // Speakers need the network looked over, which the firewall may ask about:
            // only once it's asked for. The menu stays open for them to turn up.
            if !app.local_network {
                if hint_row(ui, theme::icon::AIRPLAY, "Find speakers on your network", "Your firewall may ask to let the app through").clicked() {
                    app.local_network = true;
                    app.set_local_network();
                    let now = ui.input(|i| i.time);
                    ui.data_mut(|d| d.insert_temp(since, now));
                }
                return;
            }
            let found = destination::receivers();
            let state = app.audio.remote_state();
            for r in &found {
                if speaker_row(ui, r, app.destination.has(&r.id), &state).clicked() {
                    pick = Some((Destination::speaker(r), r.name.clone()));
                }
            }
            // Looking, for a while after it's opened; then nothing, or that there's none.
            const LOOKING: f64 = 8.0;
            let now = ui.input(|i| i.time);
            let looking = ui.data(|d| d.get_temp::<f64>(since)).is_some_and(|t| now - t < LOOKING);
            let note = match (looking, found.is_empty()) {
                (true, true) => Some("Looking for speakers…"),
                (true, false) => Some("Looking for more speakers…"),
                (false, true) => Some("No speakers found"),
                (false, false) => None,
            };
            if let Some(note) = note {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
                if looking {
                    spinner(ui, pos2(r.left() + 20.0, r.center().y), 5.0, theme::text_faint());
                }
                widgets::text_at(ui, pos2(r.left() + 38.0, r.center().y - 8.0), note, theme::regular(13.0), theme::text_faint(), r.width() - 50.0);
            }
            ui.add_space(4.0);
        });
    });
    if let Some((to, name)) = pick {
        app.audio.send(crate::audio::AudioCmd::SetDestination(to.clone()));
        app.destination = to;
        app.destination_name = name;
    }
}

/// A small circle going round, for something on its way.
pub(in crate::ui) fn spinner(ui: &Ui, center: egui::Pos2, radius: f32, color: egui::Color32) {
    let a = ui.input(|i| i.time) as f32 * 6.0;
    let points = (0..16).map(|i| {
        let t = a + i as f32 * 0.28;
        center + vec2(t.cos(), t.sin()) * radius
    });
    ui.painter().add(egui::Shape::line(points.collect(), egui::Stroke::new(1.5, color)));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

/// A speaker on the network in "Play on": its kind's icon, its name and kind, and on the
/// one picked a check, a spinner while it connects, or why it isn't playing under it.
pub(in crate::ui) fn speaker_row(ui: &mut Ui, r: &crate::destination::Receiver, selected: bool, state: &crate::audio::RemoteState) -> egui::Response {
    use crate::audio::RemoteState;
    let why = match state {
        RemoteState::Failed(why) if selected => Some(why.as_str()),
        _ => None,
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), if why.is_some() { 52.0 } else { 34.0 }), Sense::click());
    let resp = widgets::named(resp, &r.name).on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
    if h > 0.0 || selected {
        ui.painter().rect_filled(rect, 8.0, theme::glass(0.05 * selected as u8 as f32 + 0.08 * h));
    }
    let kind = r.best();
    let y = rect.top() + 17.0;
    let x = rect.left() + 38.0;
    widgets::icon_at(ui, pos2(rect.left() + 20.0, y), kind.icon(), 15.0, theme::text_dim());
    let label = ui.painter().layout_no_wrap(kind.label().to_owned(), theme::regular(12.0), theme::text_faint());
    // At the edge, leaving room for the check only on the row that has it.
    let label_x = rect.right() - if selected { 36.0 } else { 12.0 } - label.size().x;
    ui.painter().galley(pos2(label_x, y - label.size().y / 2.0), label, theme::text_faint());
    let font = if selected { theme::semibold(14.0) } else { theme::regular(14.0) };
    widgets::text_at_elided(ui, pos2(x, y - 9.0), &r.name, font, theme::text(), label_x - 10.0 - x);
    if selected {
        let mark = pos2(rect.right() - 16.0, y);
        if *state == RemoteState::Connecting {
            spinner(ui, mark, 6.0, theme::text());
        } else {
            widgets::icon_at(ui, mark, theme::icon::CHECK, 15.0, theme::text());
        }
    }
    if let Some(why) = why {
        widgets::text_at_elided(ui, pos2(x, y + 10.0), why, theme::regular(12.0), theme::text_dim(), rect.right() - 16.0 - x);
    }
    resp
}

/// An option with an icon, and a line under it saying what it does.
pub(in crate::ui) fn hint_row(ui: &mut Ui, mark: char, label: &str, hint: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    let resp = widgets::named(resp, label).on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
    if h > 0.0 {
        ui.painter().rect_filled(rect, 8.0, theme::glass(0.08 * h));
    }
    let x = rect.left() + 38.0;
    widgets::icon_at(ui, pos2(rect.left() + 20.0, rect.top() + 17.0), mark, 15.0, theme::text_dim());
    widgets::text_at(ui, pos2(x, rect.top() + 8.0), label, theme::regular(14.0), theme::text(), rect.right() - 12.0 - x);
    widgets::text_at(ui, pos2(x, rect.top() + 27.0), hint, theme::regular(12.0), theme::text_faint(), rect.right() - 12.0 - x);
    resp
}

/// Volume normalization's description: what the levels do, and what it does to the song playing.
pub(in crate::ui) fn normalization_desc(app: &App) -> String {
    use crate::audio::Normalize;
    let what = match app.normalize {
        Normalize::Off => return "Songs play as loud as they were made. Normal brings them all to the same level, and Quiet to the same, lower one.".to_owned(),
        Normalize::Normal => "Songs play at the same level: loud ones turned down, as on YouTube Music, and quiet ones up by as much as 6 dB.",
        Normalize::Quiet => "Songs play at the same, lower level: loud ones turned down further, so quiet ones rarely need turning up.",
    };
    match (app.current().is_some(), crate::ui::shell::normalization_note(app)) {
        (true, Some(note)) => format!("{what} This song: {note}."),
        _ => what.to_owned(),
    }
}

/// A dropdown's closed state: the chosen value and a chevron on a glass pill.
pub(in crate::ui) fn dropdown_button(ui: &mut Ui, value: &str, width: f32, name: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 36.0), Sense::click());
    let resp = widgets::named(resp, name).on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered() || open, 0.12);
    ui.painter().rect_filled(rect, 10.0, theme::glass(0.08 + 0.05 * h));
    widgets::text_at(ui, pos2(rect.left() + 14.0, rect.center().y - 9.0), value, theme::regular(14.0), theme::text(), rect.width() - 44.0);
    let glyph = if open { theme::icon::CHEVRON_UP } else { theme::icon::CHEVRON_DOWN };
    widgets::icon_at(ui, pos2(rect.right() - 18.0, rect.center().y), glyph, 15.0, theme::lerp_color(theme::text_dim(), theme::text(), h));
    resp
}

/// A dropdown option: hover glass, and a check on the chosen one.
pub(in crate::ui) fn option_row(ui: &mut Ui, label: &str, selected: bool) -> egui::Response {
    option_row_marked(ui, label, None, selected)
}

/// An option with an icon before it (an AirPlay speaker's).
pub(in crate::ui) fn option_row_marked(ui: &mut Ui, label: &str, mark: Option<char>, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let resp = widgets::named(resp, label).on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
    if h > 0.0 || selected {
        ui.painter().rect_filled(rect, 8.0, theme::glass(0.05 * selected as u8 as f32 + 0.08 * h));
    }
    let font = if selected { theme::semibold(14.0) } else { theme::regular(14.0) };
    let mut x = rect.left() + 12.0;
    if let Some(m) = mark {
        widgets::icon_at(ui, pos2(x + 8.0, rect.center().y), m, 15.0, theme::text_dim());
        x += 26.0;
    }
    widgets::text_at(ui, pos2(x, rect.center().y - 9.0), label, font, theme::text(), rect.right() - 32.0 - x);
    if selected {
        widgets::icon_at(ui, pos2(rect.right() - 16.0, rect.center().y), theme::icon::CHECK, 15.0, theme::text());
    }
    resp
}

/// 12345 -> "12,345".
pub(in crate::ui) fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Small heading above a settings card, with an optional value on the right.
pub(in crate::ui) fn section_label(ui: &mut Ui, title: &str, value: Option<&str>) {
    ui.add_space(30.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    ui.painter().text(pos2(rect.left() + 2.0, rect.center().y), Align2::LEFT_CENTER, title, theme::bold(17.0), theme::text());
    if let Some(v) = value {
        ui.painter().text(pos2(rect.right() - 2.0, rect.center().y), Align2::RIGHT_CENTER, v, theme::semibold(13.0), theme::text_dim());
    }
    ui.add_space(10.0);
}

pub(in crate::ui) fn settings_card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    settings_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        body(ui);
    });
}

pub(in crate::ui) fn settings_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::glass(0.06))
        .stroke(egui::Stroke::new(1.0, theme::glass(0.05)))
        .corner_radius(theme::panel_radius())
        .inner_margin(egui::Margin::symmetric(20, 6))
}

/// The value beside a section's heading: in a search, the category it's in.
pub(in crate::ui) fn settings_value(value: Option<&str>) -> Option<String> {
    FILTER.with_borrow(|f| if f.words.is_empty() { value.map(str::to_owned) } else { Some(f.tab.to_owned()) })
}

/// A section of Settings: its heading, a line about it, and a card of rows. In a search
/// it shows only the rows that match, and nothing at all if none do.
pub(in crate::ui) fn settings_section(ui: &mut Ui, title: &str, value: Option<&str>, note: Option<&str>, body: impl FnOnce(&mut Ui)) {
    if !filtering() {
        section_label(ui, title, value);
        if let Some(n) = note {
            ui.label(RichText::new(n).font(theme::regular(13.0)).color(theme::text_dim()));
            ui.add_space(12.0);
        }
        settings_card(ui, body);
        return;
    }
    FILTER.with_borrow_mut(|f| {
        f.section = title.to_owned();
        f.in_section = 0;
    });
    // In a child, for whether it had anything to show to decide if it takes up room.
    const HEADING: f32 = 60.0;
    let area = ui.available_rect_before_wrap();
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("settings-section", title)).max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)));
    child.add_space(HEADING);
    let mut card = settings_frame().begin(&mut child);
    let w = card.content_ui.available_width();
    card.content_ui.set_width(w);
    body(&mut card.content_ui);
    if FILTER.with_borrow(|f| f.in_section > 0) {
        card.end(&mut child);
        let heading = Rect::from_min_size(pos2(area.left(), area.top() + 30.0), vec2(area.width(), 20.0));
        ui.painter().text(pos2(heading.left() + 2.0, heading.center().y), Align2::LEFT_CENTER, title, theme::bold(17.0), theme::text());
        if let Some(v) = settings_value(value).filter(|v| *v != title) {
            ui.painter().text(pos2(heading.right() - 2.0, heading.center().y), Align2::RIGHT_CENTER, v, theme::semibold(13.0), theme::text_dim());
        }
        ui.advance_cursor_after_rect(child.min_rect());
    }
}

/// A settings row: title and description on the left, the control on the right. A search
/// that doesn't find it leaves it out.
pub(in crate::ui) fn setting_row(ui: &mut Ui, title: &str, desc: Option<&str>, control: impl FnOnce(&mut Ui)) {
    if !filter_show(ui, &format!("{title} {}", desc.unwrap_or_default())) {
        return;
    }
    setting_row_shown(ui, title, desc, 210.0, control);
}

/// A settings row whose controls take `control_w` rather than one control's 230, for a
/// dropdown with a switch beside it (Discord's card lines).
pub(in crate::ui) fn setting_row_wide(ui: &mut Ui, title: &str, desc: Option<&str>, control_w: f32, control: impl FnOnce(&mut Ui)) {
    if !filter_show(ui, &format!("{title} {}", desc.unwrap_or_default())) {
        return;
    }
    setting_row_shown(ui, title, desc, control_w, control);
}

/// The row itself, without the filter check: for a block that's gated as one unit — a row
/// and the widgets that belong to it show together or not at all.
pub(in crate::ui) fn setting_row_shown(ui: &mut Ui, title: &str, desc: Option<&str>, control_w: f32, control: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    let text_w = (w - control_w - 20.0).max(200.0);
    let title_g = widgets::galley(ui, title, theme::semibold(14.5), theme::text(), text_w);
    // Up to three lines, and as many again for each line the description starts itself.
    let desc_g = desc.map(|d| widgets::galley_wrapped(ui, d, theme::regular(12.5), theme::text_dim(), text_w, 3 * (1 + d.matches('\n').count())));
    let text_h = title_g.size().y + desc_g.as_ref().map_or(0.0, |g| g.size().y + 3.0);
    let h = (text_h + 26.0).max(58.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let fade = if ui.is_enabled() { 1.0 } else { 0.45 };
    let top = rect.center().y - text_h / 2.0;
    let title_pos = pos2(rect.left(), top);
    widgets::galley_tipped(ui, title_pos, title_g.clone(), theme::with_alpha(theme::text(), fade), title);
    if let (Some(d), Some(g)) = (desc, desc_g) {
        let desc_pos = pos2(rect.left(), top + title_g.size().y + 3.0);
        widgets::galley_tipped(ui, desc_pos, g, theme::with_alpha(theme::text_dim(), fade), d);
    }
    let ctl = Rect::from_min_max(pos2(rect.left() + text_w + 20.0, rect.top()), rect.max);
    let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(ctl).layout(egui::Layout::right_to_left(egui::Align::Center)));
    control(&mut cui);
}

pub(in crate::ui) fn divider(ui: &mut Ui) {
    // A search has rows left out: each one it shows draws its own.
    if !filtering() {
        divider_line(ui);
    }
}

/// A settings row that opens somewhere else: the whole row is the button, with a
/// chevron on the right. A search that doesn't find it leaves it out.
pub(in crate::ui) fn open_row(ui: &mut Ui, title: &str, desc: &str) -> bool {
    if !filter_show(ui, &format!("{title} {desc}")) {
        return false;
    }
    let w = ui.available_width();
    let text_w = (w - 230.0).max(200.0);
    let title_g = widgets::galley(ui, title, theme::semibold(14.5), theme::text(), text_w);
    let desc_g = widgets::galley_wrapped(ui, desc, theme::regular(12.5), theme::text_dim(), text_w, 3);
    let text_h = title_g.size().y + desc_g.size().y + 3.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, (text_h + 26.0).max(58.0)), Sense::click());
    let resp = named(resp, title).on_hover_cursor(egui::CursorIcon::PointingHand);
    let top = rect.center().y - text_h / 2.0;
    let title_h = title_g.size().y;
    ui.painter().galley(pos2(rect.left(), top), title_g, theme::text());
    ui.painter().galley(pos2(rect.left(), top + title_h + 3.0), desc_g, theme::text_dim());
    widgets::icon_at(ui, pos2(rect.right() - 8.0, rect.center().y), icon::CHEVRON_RIGHT, 16.0, theme::text_faint());
    resp.clicked()
}

pub(in crate::ui) fn divider_line(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::glass(0.07));
}

/// On/off switch tinted with the accent.
pub(in crate::ui) fn toggle(ui: &mut Ui, on: &mut bool, name: &str) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(44.0, 26.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let value = *on;
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), value, name));
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let t = theme::anim_bool(ui.ctx(), resp.id.with("t"), value, 0.16);
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
    let accent = ui.ctx().data(|d| d.get_temp::<Color32>(egui::Id::new("accent"))).unwrap_or(theme::RED);
    let fade = if ui.is_enabled() { 1.0 } else { 0.4 };
    let off = theme::glass(0.16 + 0.06 * h);
    ui.painter().rect_filled(rect, 13.0, theme::with_alpha(theme::lerp_color(off, accent, t), fade));
    let knob = pos2(egui::lerp(rect.left() + 13.0..=rect.right() - 13.0, t), rect.center().y);
    ui.painter().circle_filled(knob + vec2(0.0, 1.0), 10.0, theme::shade(0.25 * fade));
    ui.painter().circle_filled(knob, 10.0, theme::with_alpha(Color32::WHITE, fade));
    resp
}

/// Whole seconds on a track like the volume slider's, with the ends labelled and the
/// value beside it: click or drag to set (scrolling over it scrolls the page).
pub(in crate::ui) fn seconds_slider(ui: &mut Ui, v: &mut u32, range: std::ops::RangeInclusive<u32>, name: &str) -> egui::Response {
    let mut f = *v as f32;
    let resp = step_slider(ui, &mut f, (*range.start() as f32, *range.end() as f32, 1.0), None, |v| format!("{v} s"), name);
    *v = f as u32;
    resp
}

/// A slider over `lo..=hi` in steps of `step`, for a settings row: the value, then the
/// track between its ends. It fills from `from` (`lo` when none) to the knob.
pub(in crate::ui) fn step_slider(ui: &mut Ui, v: &mut f32, range: (f32, f32, f32), from: Option<f32>, text: impl Fn(f32) -> String, name: &str) -> egui::Response {
    step_slider_home(ui, v, range, from, None, text, name)
}

/// [`step_slider`] with the fill's start and the double-click's home apart.
pub(in crate::ui) fn step_slider_home(ui: &mut Ui, v: &mut f32, range: (f32, f32, f32), fill_from: Option<f32>, home: Option<f32>, text: impl Fn(f32) -> String, name: &str) -> egui::Response {
    let label = |ui: &mut Ui, text: String, w: Option<f32>, font: egui::FontId, color: Color32| {
        let g = widgets::galley(ui, &text, font, color, 60.0);
        let (rect, _) = ui.allocate_exact_size(vec2(w.unwrap_or(g.size().x), 26.0), Sense::hover());
        ui.painter().galley(pos2(rect.right() - g.size().x, rect.center().y - g.size().y / 2.0), g, color);
    };
    label(ui, text(*v), Some(40.0), theme::semibold(13.0), theme::text());
    ui.add_space(6.0);
    label(ui, text(range.1), None, theme::regular(12.0), theme::text_dim());
    let resp = slider_track_home(ui, v, range, fill_from, home, 170.0, name);
    label(ui, text(range.0), None, theme::regular(12.0), theme::text_dim());
    resp
}

/// Just the track and knob of a step slider, `width` wide.
pub(in crate::ui) fn slider_track(ui: &mut Ui, v: &mut f32, range: (f32, f32, f32), from: Option<f32>, width: f32, name: &str) -> egui::Response {
    slider_track_home(ui, v, range, from, None, width, name)
}

/// [`slider_track`] with a double-click's home apart from the fill's start.
pub(in crate::ui) fn slider_track_home(ui: &mut Ui, v: &mut f32, (lo, hi, step): (f32, f32, f32), fill_from: Option<f32>, home: Option<f32>, width: f32, name: &str) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click_and_drag());
    let track = Rect::from_center_size(rect.center(), vec2(rect.width() - 16.0, 4.0));
    let old = *v;
    // Back home on a double-click, as the caller names it.
    if let Some(home) = home.filter(|_| resp.double_clicked()) {
        *v = home;
    } else if let Some(p) = resp.interact_pointer_pos()
        && (resp.dragged() || resp.clicked())
    {
        let t = ((p.x - track.left()) / track.width()).clamp(0.0, 1.0);
        *v = (((lo + t * (hi - lo)) / step).round() * step).clamp(lo, hi);
    }
    if *v != old {
        resp.mark_changed();
    }
    let value = *v;
    resp.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), value as f64, name));
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered() || resp.dragged(), 0.12);
    let accent = ui.ctx().data(|d| d.get_temp::<Color32>(egui::Id::new("accent"))).unwrap_or(theme::RED);
    let x = |v: f32| egui::lerp(track.left()..=track.right(), (v - lo) / (hi - lo));
    let knob = pos2(x(value), track.center().y);
    let from = x(fill_from.unwrap_or(lo));
    ui.painter().rect_filled(track, 2.0, theme::glass(0.15));
    ui.painter().rect_filled(Rect::from_min_max(pos2(from.min(knob.x), track.min.y), pos2(from.max(knob.x), track.max.y)), 2.0, accent);
    ui.painter().circle_filled(knob + vec2(0.0, 1.0), 7.0 + h, theme::shade(0.25));
    ui.painter().circle_filled(knob, 7.0 + h, Color32::WHITE);
    resp
}

/// Draw a key cap whose right edge is at `right`; returns its left edge.
pub(in crate::ui) fn keycap(ui: &Ui, right: egui::Pos2, key: &str) -> f32 {
    let g = widgets::galley(ui, key, theme::semibold(12.5), theme::text(), 200.0);
    let size = vec2((g.size().x + 18.0).max(30.0), 26.0);
    let rect = Rect::from_min_size(pos2(right.x - size.x, right.y - size.y / 2.0), size);
    ui.painter().rect_filled(rect, 7.0, theme::glass(0.08));
    ui.painter().rect_stroke(rect, 7.0, egui::Stroke::new(1.0, theme::glass(0.12)), egui::StrokeKind::Inside);
    ui.painter().rect_filled(Rect::from_min_max(pos2(rect.left() + 2.0, rect.bottom() - 2.0), pos2(rect.right() - 2.0, rect.bottom())), 2.0, theme::shade(0.25));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, theme::text());
    rect.left()
}

/// Cover-fit UV rect for an artist banner of aspect `img_ratio` inside a hero of aspect
/// `box_ratio`: wider banners crop symmetrically from the sides, taller ones keep the top
/// band so faces aren't cut off.
pub(in crate::ui) fn banner_cover_uv(img_ratio: f32, box_ratio: f32) -> Rect {
    if img_ratio > box_ratio {
        let vis_w = (box_ratio / img_ratio).clamp(0.0, 1.0);
        let pad = (1.0 - vis_w) * 0.5;
        Rect::from_min_max(pos2(pad, 0.0), pos2(1.0 - pad, 1.0))
    } else {
        let vis_h = (img_ratio / box_ratio).clamp(0.0, 1.0);
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, vis_h))
    }
}

