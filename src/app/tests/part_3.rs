use super::*;


#[test]
fn the_new_contact_box_remembers_whether_to_save_to_the_phone() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let to_phone = |commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>| {
        std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|command| match command {
                Command::NewContact { to_phone, .. } => Some(to_phone),
                _ => None,
            })
            .expect("the number is checked")
    };
    app.apply(Action::ShowDialog(Dialog::NewContact), &ctx);
    assert!(app.new_contact_to_phone, "on until turned off");
    let add = |to_phone, first: &str| Action::NewContact {
        phone: "15550002222".into(),
        first: first.into(),
        last: String::new(),
        to_phone,
    };
    app.apply(add(Some(false), "Ada"), &ctx);
    assert!(!to_phone(&mut commands));
    assert!(!app.account().settings.save_contacts_to_phone);
    assert!(app.account().settings_dirty);
    app.apply(Action::ShowDialog(Dialog::NewContact), &ctx);
    assert!(!app.new_contact_to_phone, "the next dialog starts from it");
    // Opening a chat without a name saves nothing, so it keeps the choice.
    app.apply(add(Some(true), ""), &ctx);
    assert!(to_phone(&mut commands));
    assert!(!app.account().settings.save_contacts_to_phone);
    // A shared contact's Add follows the last choice.
    app.apply(add(None, "Bob"), &ctx);
    assert!(!to_phone(&mut commands));
}

#[test]
fn hiding_the_chat_list_always_collapses_it_to_avatars() {
    let mut app = app();
    let ctx = egui::Context::default();
    assert_eq!(app.sidebar_mode(), SidebarDisplayMode::Expanded);
    app.apply(Action::ToggleSidebar, &ctx);
    assert_eq!(
        app.sidebar_mode(),
        SidebarDisplayMode::CollapsedIconsOnly,
        "hiding the list leaves the avatar column"
    );
    app.apply(Action::ToggleSidebar, &ctx);
    assert_eq!(
        app.sidebar_mode(),
        SidebarDisplayMode::Expanded,
        "and brings the full list back"
    );
}

#[test]
fn wallpaper_colors_remain_independent_between_themes() {
    let mut app = app();
    let ctx = egui::Context::default();
    let light_color = crate::settings::WallpaperColor::Cruise;
    let dark_color = crate::settings::WallpaperColor::Nordic;
    let original_dark_color = app.settings.dark_wallpaper_color;

    app.palette.dark = false;
    app.apply(Action::SetWallpaperColor(light_color), &ctx);
    assert_eq!(app.settings.wallpaper_color, light_color);
    assert_eq!(app.settings.dark_wallpaper_color, original_dark_color);
    assert!(app.settings_dirty);

    app.settings_dirty = false;
    app.palette.dark = true;
    app.apply(Action::SetWallpaperColor(dark_color), &ctx);
    assert_eq!(app.settings.dark_wallpaper_color, dark_color);
    assert_eq!(app.settings.wallpaper_color, light_color);
    assert!(app.settings_dirty);
}

#[test]
fn a_new_pack_is_selected_once_the_backend_lists_it() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, events) = App::headless(AppDirs::under(root.path()), Settings::default());
    let ctx = egui::Context::default();
    app.apply(Action::CreateStickerPack("   ".into()), &ctx);
    app.apply(Action::CreateStickerPack("  Bom dia  ".into()), &ctx);
    assert_eq!(app.sticker_shelf, StickerShelf::Recent, "no folder yet");
    events.send(stickers_event(Vec::new())).unwrap();
    app.handle_events();
    assert_eq!(app.sticker_shelf, StickerShelf::Recent, "an update waits");
    events
        .send(stickers_event(vec![
            local_pack("Bom dia", "/packs/Bom dia 2"),
            local_pack("Bom dia", "/packs/Bom dia"),
        ]))
        .unwrap();
    app.handle_events();
    assert_eq!(
        app.sticker_shelf,
        StickerShelf::Pack(PathBuf::from("/packs/Bom dia 2")),
        "the trimmed name picks the newest pack of that name"
    );
    app.apply(Action::SelectStickerShelf(StickerShelf::Favorites), &ctx);
    assert_eq!(app.sticker_shelf, StickerShelf::Favorites);
}

#[test]
fn a_pack_that_vanished_cannot_stay_selected() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, events) = App::headless(AppDirs::under(root.path()), Settings::default());
    events
        .send(stickers_event(vec![local_pack(
            "Bom dia",
            "/packs/Bom dia",
        )]))
        .unwrap();
    app.handle_events();
    let ctx = egui::Context::default();
    app.apply(
        Action::SelectStickerShelf(StickerShelf::Pack(PathBuf::from("/packs/Bom dia"))),
        &ctx,
    );
    assert!(app.selected_pack().is_some());
    events.send(stickers_event(Vec::new())).unwrap();
    app.handle_events();
    assert_eq!(
        app.sticker_shelf,
        StickerShelf::Recent,
        "a pack deleted elsewhere cannot stay open"
    );
}

#[test]
fn image_paste_consumes_source_text_and_stages_once_across_frames() {
    let (mut app, ctx) = clipboard_app();
    let reads = clipboard_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Paste("https://example.org/picture.png".into())],
        true,
    );
    assert_eq!(reads, 1);
    assert_eq!(app.pending.len(), 1);
    assert_eq!(app.composer, "caption");
    assert_eq!(
        clipboard_frame(&mut app, &ctx, vec![paste_release()], true),
        0
    );
    assert_eq!(
        app.pending.len(),
        1,
        "release must not duplicate the picture"
    );
    assert_eq!(
        clipboard_frame(&mut app, &ctx, vec![paste_release()], true),
        1
    );
    assert_eq!(app.pending.len(), 2, "a later image-only paste still works");
}

#[test]
fn plain_text_paste_does_not_read_attachments() {
    for modifiers in [
        egui::Modifiers {
            ctrl: true,
            command: true,
            shift: true,
            ..egui::Modifiers::NONE
        },
        egui::Modifiers {
            mac_cmd: true,
            command: true,
            shift: true,
            ..egui::Modifiers::NONE
        },
        egui::Modifiers {
            mac_cmd: true,
            command: true,
            shift: true,
            alt: true,
            ..egui::Modifiers::NONE
        },
    ] {
        let (mut app, ctx) = clipboard_app();
        assert_eq!(
            clipboard_frame(
                &mut app,
                &ctx,
                vec![
                    egui::Event::ModifiersChanged(modifiers),
                    egui::Event::Paste("plain ✓".into()),
                ],
                true
            ),
            0
        );
        assert_eq!(app.composer, "captionplain ✓");
        assert!(app.pending.is_empty());
        let mut release = paste_release();
        if let egui::Event::Key { modifiers, .. } = &mut release {
            *modifiers = egui::Modifiers::NONE;
        }
        assert_eq!(
            clipboard_frame(
                &mut app,
                &ctx,
                vec![
                    egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                    release,
                ],
                true
            ),
            0
        );
        assert!(app.pending.is_empty());
        assert_eq!(
            clipboard_frame(
                &mut app,
                &ctx,
                vec![egui::Event::Paste("image URL".into()),],
                true
            ),
            1
        );
        assert_eq!(
            app.pending.len(),
            1,
            "a subsequent ordinary paste still stages images"
        );
    }
}

#[test]
fn plain_text_paste_without_text_does_not_attach_on_release() {
    let (mut app, ctx) = clipboard_app();
    let modifiers = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    assert_eq!(
        clipboard_frame(
            &mut app,
            &ctx,
            vec![egui::Event::ModifiersChanged(modifiers),],
            true
        ),
        0
    );
    let mut release = paste_release();
    if let egui::Event::Key { modifiers, .. } = &mut release {
        *modifiers = egui::Modifiers::NONE;
    }
    assert_eq!(
        clipboard_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                release,
            ],
            true
        ),
        0
    );
    assert_eq!(app.composer, "caption");
    assert!(app.pending.is_empty());
}

#[test]
fn a_menu_paste_does_not_suppress_a_later_image_only_shortcut() {
    let (mut app, ctx) = clipboard_app();
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                egui::Event::Paste("fixture URL".into()),
            ],
            ..Default::default()
        },
        |ui| {
            app.take_clipboard_paste(ui.ctx(), || {
                Some(ClipboardPaste::Image {
                    width: 2,
                    height: 2,
                    rgba: vec![200; 16],
                })
            });
            app.apply_actions(ui.ctx());
        },
    );
    output.textures_delta.clear();
    assert_eq!(app.pending.len(), 1);
    clipboard_frame(&mut app, &ctx, vec![paste_release()], true);
    assert_eq!(app.pending.len(), 2);
}

/// A keyboard paste remains owned until V-up even if Control went up first.
#[test]
fn a_paste_after_modifier_up_is_not_repeated_on_v_up() {
    let (mut app, ctx) = clipboard_app();
    assert_eq!(clipboard_frame(&mut app, &ctx, vec![], true), 0);
    assert_eq!(
        clipboard_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                egui::Event::Paste("fixture image URL".into()),
            ],
            true,
        ),
        1,
    );
    let mut release = paste_release();
    if let egui::Event::Key { modifiers, .. } = &mut release {
        *modifiers = egui::Modifiers::NONE;
    }
    assert_eq!(
        clipboard_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                release
            ],
            true,
        ),
        0,
    );
    assert_eq!(app.pending.len(), 1);
}

/// Replayed drop input must stage once across discarded layout passes.
#[test]
fn a_layout_retry_does_not_stage_the_same_dropped_file_twice() {
    #[derive(Debug)]
    struct FixtureDrop(PathBuf);
    impl egui::DroppedFile for FixtureDrop {
        /// Supplies a synthetic path without consulting the user's files.
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        /// Drop staging needs only the path, so fixture bytes are empty.
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }
    }
    let (mut app, ctx) = clipboard_app();
    let mut passes = 0;
    let mut output = ctx.run_ui(
        egui::RawInput {
            dropped_files: vec![std::sync::Arc::new(FixtureDrop("fixture.png".into()))],
            ..Default::default()
        },
        |ui| {
            passes += 1;
            app.take_drops_and_pastes(ui.ctx());
            if passes == 1 {
                ui.ctx().request_discard("fixture drop relayout");
            }
        },
    );
    output.textures_delta.clear();
    assert_eq!(passes, 2);
    assert_eq!(app.pending.len(), 1);
}

#[test]
fn image_paste_handles_press_and_release_in_one_frame() {
    let (mut app, ctx) = clipboard_app();
    clipboard_frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::Paste("<img src='fixture'>".into()),
            paste_release(),
        ],
        true,
    );
    assert_eq!(app.pending.len(), 1);
    assert_eq!(app.composer, "caption");
    clipboard_frame(&mut app, &ctx, vec![paste_release()], true);
    assert_eq!(app.pending.len(), 2);
}

#[test]
fn screenshot_paste_survives_releasing_control_before_v() {
    let (mut app, ctx) = clipboard_app();
    let mut release = paste_release();
    if let egui::Event::Key { modifiers, .. } = &mut release {
        *modifiers = egui::Modifiers::NONE;
    }
    assert_eq!(clipboard_frame(&mut app, &ctx, vec![], true), 0);
    assert_eq!(
        clipboard_frame(
            &mut app,
            &ctx,
            vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
            true
        ),
        0
    );
    clipboard_frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            release.clone(),
        ],
        true,
    );
    assert_eq!(app.pending.len(), 1);
    clipboard_frame(&mut app, &ctx, vec![release], true);
    assert_eq!(app.pending.len(), 2, "each shortcut stages one image");
}

/// A quick tap whose events land in one frame (#494): by the V release,
/// neither the event nor the frame says Ctrl any more.
#[test]
fn a_quick_tap_releasing_control_first_pastes_within_one_frame() {
    let (mut app, ctx) = clipboard_app();
    let up = egui::Event::ModifiersChanged(egui::Modifiers::NONE);
    let down = egui::Event::ModifiersChanged(egui::Modifiers::COMMAND);
    let reads = timed_clipboard_frames(
        &mut app,
        &ctx,
        vec![
            (10.0, vec![up.clone()]),
            (20.0, vec![down, up, bare_v_release()]),
        ],
    );
    assert_eq!(reads, 1);
    assert_eq!(app.pending.len(), 1);
}

/// A V release without a press of its own long after Ctrl went up (an
/// input method that kept the press, say) is not the shortcut.
#[test]
fn a_v_release_long_after_control_is_not_a_paste() {
    let (mut app, ctx) = clipboard_app();
    let reads = timed_clipboard_frames(
        &mut app,
        &ctx,
        vec![
            (
                10.0,
                vec![egui::Event::ModifiersChanged(egui::Modifiers::COMMAND)],
            ),
            (
                10.1,
                vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
            ),
            (10.2 + PASTE_RELEASE_GRACE, vec![bare_v_release()]),
        ],
    );
    assert_eq!(reads, 0);
    assert!(app.pending.is_empty());
}

#[test]
fn a_bare_v_release_after_refocusing_never_reads_the_clipboard() {
    let (mut app, ctx) = clipboard_app();
    let mut reads = 0;
    let mut release = paste_release();
    if let egui::Event::Key { modifiers, .. } = &mut release {
        *modifiers = egui::Modifiers::NONE;
    }
    for (focused, events) in [
        (
            true,
            vec![egui::Event::ModifiersChanged(egui::Modifiers::COMMAND)],
        ),
        (false, vec![]),
        (true, vec![release]),
    ] {
        let mut output = ctx.run_ui(
            egui::RawInput {
                focused,
                events,
                ..Default::default()
            },
            |ui| {
                app.take_clipboard_paste(ui.ctx(), || {
                    reads += 1;
                    Some(ClipboardPaste::Image {
                        width: 2,
                        height: 2,
                        rgba: vec![200; 16],
                    })
                });
            },
        );
        output.textures_delta.clear();
    }
    assert_eq!(reads, 0);
    assert!(app.pending.is_empty());
}

#[test]
fn typing_v_does_not_paste_a_screenshot_on_release() {
    let (mut app, ctx) = clipboard_app();
    let mut press = paste_release();
    if let egui::Event::Key {
        pressed, modifiers, ..
    } = &mut press
    {
        *pressed = true;
        *modifiers = egui::Modifiers::NONE;
    }
    let mut release = paste_release();
    if let egui::Event::Key { modifiers, .. } = &mut release {
        *modifiers = egui::Modifiers::NONE;
    }
    assert_eq!(clipboard_frame(&mut app, &ctx, vec![press], true), 0);
    assert_eq!(clipboard_frame(&mut app, &ctx, vec![release], true), 0);
    assert!(app.pending.is_empty());
}

/// Adding Control before an ordinary V release never reads images or copied files.
#[test]
fn typing_v_then_control_before_release_never_stages_attachments() {
    for same_frame in [true, false] {
        for files in [None, Some(vec![PathBuf::from("unrelated-fixture.png")])] {
            let (mut app, ctx) = clipboard_app();
            let mut press = paste_release();
            if let egui::Event::Key {
                pressed, modifiers, ..
            } = &mut press
            {
                *pressed = true;
                *modifiers = egui::Modifiers::NONE;
            }
            let events = if same_frame {
                vec![
                    egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                    press,
                    egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
                    paste_release(),
                ]
            } else {
                assert_eq!(
                    clipboard_frame_with_files(
                        &mut app,
                        &ctx,
                        vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE), press],
                        files.clone(),
                        true
                    ),
                    (0, 0)
                );
                vec![
                    egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
                    paste_release(),
                ]
            };
            assert_eq!(
                clipboard_frame_with_files(&mut app, &ctx, events, files, true),
                (0, 0)
            );
            assert!(app.pending.is_empty());
        }
    }
}

#[test]
fn screenshot_paste_takes_focus_back_from_a_message() {
    let (mut app, ctx) = clipboard_app();
    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("fixture-message")));
    clipboard_frame(&mut app, &ctx, vec![paste_release()], true);
    assert_eq!(app.pending.len(), 1);
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
}

#[test]
fn a_layout_retry_does_not_stage_the_same_screenshot_twice() {
    let (mut app, ctx) = clipboard_app();
    let mut passes = 0;
    let mut reads = 0;
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: vec![paste_release()],
            ..Default::default()
        },
        |ui| {
            passes += 1;
            app.take_clipboard_paste(ui.ctx(), || {
                reads += 1;
                Some(ClipboardPaste::Image {
                    width: 2,
                    height: 2,
                    rgba: vec![200; 16],
                })
            });
            app.apply_actions(ui.ctx());
            if passes == 1 {
                ui.ctx().request_discard("fixture relayout");
            }
        },
    );
    output.textures_delta.clear();
    assert_eq!(passes, 2);
    assert_eq!(reads, 1);
    assert_eq!(app.pending.len(), 1);
}

#[test]
fn text_paste_is_preserved_when_the_clipboard_has_no_image() {
    let (mut app, ctx) = clipboard_app();
    clipboard_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Paste("plain text".into())],
        false,
    );
    assert!(app.composer.contains("plain text"));
    assert!(app.pending.is_empty());
    assert_eq!(
        clipboard_frame(&mut app, &ctx, vec![paste_release()], true),
        0,
        "a clipboard change before release must not stage an unrelated image"
    );
    assert!(app.pending.is_empty());
}

#[test]
fn a_copied_file_stages_the_file_and_not_its_icon() {
    let directory = tempfile::tempdir().unwrap();
    let pdf = directory.path().join("fixture.pdf");
    let zip = directory.path().join("fixture archive.zip");
    std::fs::write(&pdf, b"%PDF-fixture").unwrap();
    std::fs::write(&zip, b"PK-fixture").unwrap();
    let (mut app, ctx) = clipboard_app();
    // Finder offers the path, the file name as text, and an icon picture.
    let (reads, image_reads) = clipboard_frame_with_files(
        &mut app,
        &ctx,
        vec![egui::Event::Paste("fixture.pdf".into()), paste_release()],
        Some(vec![pdf.clone(), zip.clone()]),
        true,
    );
    assert_eq!(reads, 1);
    assert_eq!(image_reads, 0, "the icon picture is never read");
    assert!(matches!(
        app.pending.as_slice(),
        [
            Staged { item: Pending::File(first), .. },
            Staged { item: Pending::File(second), .. }
        ] if *first == pdf && *second == zip
    ));
    assert_eq!(app.composer, "caption", "the file name is not pasted");
}

#[test]
fn a_uri_list_line_ending_does_not_hide_the_file() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("fixture.zip");
    std::fs::write(&file, b"PK-fixture").unwrap();
    let mut listed = file.clone().into_os_string();
    listed.push("\r");
    let contents = clipboard_contents(
        || Ok(vec![PathBuf::from(listed)]),
        || Err("no fixture picture".to_owned()),
    );
    assert!(matches!(contents, Ok(ClipboardPaste::Files(paths)) if paths == [file]));
}

/// A file copied in Explorer and pasted with a quick Ctrl+V right after
/// switching back (#404): egui-winit swallows the V press while it looks
/// for text that is not there, so only the V release arrives, after Ctrl
/// already went up, and a chat row clicked to get here may still hold the
/// focus. Explorer offers the file's icon too, and the file must win.
#[test]
fn a_file_copied_in_explorer_pastes_on_a_quick_tap_after_switching_back() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("fixture report.pdf");
    std::fs::write(&file, b"%PDF-fixture").unwrap();
    let (mut app, ctx) = clipboard_app();
    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("fixture-chat-row")));
    let up = egui::Event::ModifiersChanged(egui::Modifiers::NONE);
    let down = egui::Event::ModifiersChanged(egui::Modifiers::COMMAND);
    let mut reads = 0;
    for (time, events) in [
        (10.0, vec![egui::Event::WindowFocused(true), up.clone()]),
        (10.5, vec![down]),
        (10.6, vec![up, bare_v_release()]),
    ] {
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                app.take_clipboard_paste(ui.ctx(), || {
                    reads += 1;
                    clipboard_contents(|| Ok(vec![file.clone()]), || Ok((2, 2, vec![200; 16])))
                        .ok()
                });
                app.apply_actions(ui.ctx());
            },
        );
        output.textures_delta.clear();
    }
    assert_eq!(reads, 1);
    assert_eq!(app.pending.len(), 1);
    assert!(matches!(&app.pending[0].item, Pending::File(path) if *path == file));
}

/// A paste that finds nothing says why for the log, naming no file.
#[test]
fn an_empty_paste_explains_itself_without_naming_files() {
    let missing = PathBuf::from("/fixture/secret-name.pdf");
    let why = clipboard_contents(
        || Ok(vec![missing.clone()]),
        || Err("no picture here".to_owned()),
    )
    .unwrap_err();
    assert!(why.contains("1 copied files, none found on disk"), "{why}");
    assert!(why.contains("no picture here"), "{why}");
    assert!(!why.contains("secret-name"), "{why}");
    let why = clipboard_contents(
        || Err("format unavailable".to_owned()),
        || Err("empty".to_owned()),
    )
    .unwrap_err();
    assert_eq!(
        why,
        "no copied files (format unavailable), no picture (empty)"
    );
}

#[test]
fn a_missing_copied_file_falls_back_to_the_picture() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, ctx) = clipboard_app();
    let (_, image_reads) = clipboard_frame_with_files(
        &mut app,
        &ctx,
        vec![paste_release()],
        Some(vec![directory.path().join("gone.pdf")]),
        true,
    );
    assert_eq!(image_reads, 1);
    assert!(matches!(
        app.pending.as_slice(),
        [Staged {
            item: Pending::Picture { .. },
            ..
        }]
    ));
}

#[test]
fn clipboard_fallback_leaves_overlay_and_recording_focus_alone() {
    for state in ["reaction", "popup", "recording"] {
        let (mut app, ctx) = clipboard_app();
        let control = egui::Id::new("fixture-active-control");
        match state {
            "reaction" => {
                app.reaction_target = Some(("fixture".into(), "fixture-message".into()))
            }
            "popup" => egui::Popup::open_id(&ctx, egui::Id::new("fixture-menu")),
            "recording" => app.recording = Some(crate::audio::Recorder::rehearsal()),
            _ => unreachable!(),
        }
        let mut reads = 0;
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![paste_release()],
                ..Default::default()
            },
            |ui| {
                let response = ui.interact(
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(50.0, 20.0)),
                    control,
                    egui::Sense::click(),
                );
                response.request_focus();
                app.take_clipboard_paste(ui.ctx(), || {
                    reads += 1;
                    Some(ClipboardPaste::Image {
                        width: 2,
                        height: 2,
                        rgba: vec![200; 16],
                    })
                });
                assert!(ui.memory(|memory| memory.has_focus(control)), "{state}");
            },
        );
        assert_eq!(reads, 0, "{state}");
        assert!(app.pending.is_empty(), "{state}");
    }
}

#[test]
fn image_paste_only_reads_the_clipboard_for_a_writable_composer() {
    for state in ["search", "dialog", "settings", "read-only", "closed"] {
        let (mut app, ctx) = clipboard_app();
        match state {
            "search" => ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("search"))),
            "dialog" => app.dialog = Some(Dialog::NewContact),
            "settings" => app.page = Page::Settings,
            "read-only" => app.chats[0].read_only = true,
            "closed" => app.open_chat = None,
            _ => unreachable!(),
        }
        let reads = clipboard_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Paste("fixture".into())],
            true,
        );
        assert_eq!(reads, 0, "{state}");
        assert!(app.pending.is_empty(), "{state}");
        assert!(
            ctx.input(|input| input
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::Paste(_)))),
            "{state}"
        );
    }
}

#[test]
fn interactive_send_events_release_only_the_matching_message() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, events) =
        App::headless(AppDirs::under(directory.path()), Settings::default());
    let ctx = egui::Context::default();
    for id in ["first", "second"] {
        events
            .send(Event::InteractiveReplyState {
                chat: "chat".into(),
                message: id.into(),
                pending: true,
            })
            .unwrap();
    }
    app.background_frame(&ctx);
    assert_eq!(app.interactive_sending.len(), 2);
    events
        .send(Event::InteractiveReplyState {
            chat: "chat".into(),
            message: "first".into(),
            pending: false,
        })
        .unwrap();
    app.background_frame(&ctx);
    assert!(
        !app.interactive_sending
            .contains(&("chat".into(), "first".into()))
    );
    assert!(
        app.interactive_sending
            .contains(&("chat".into(), "second".into()))
    );
    events.send(Event::Link(LinkStatus::LoggedOut)).unwrap();
    app.background_frame(&ctx);
    assert!(app.interactive_sending.is_empty());
}

#[test]
fn archived_chats_do_not_qualify_for_notifications_until_unarchived() {
    let now = crate::util::now();
    for (id, kind) in [
        ("1@s.whatsapp.net", ChatKind::Direct),
        ("2@g.us", ChatKind::Group),
    ] {
        let mut chat = Chat::new(id.into(), "Fixture".into());
        assert_eq!(chat.kind, kind, "fixture id picks the chat kind");
        chat.unread = 1;

        chat.archived = true;
        assert!(!notification_eligible(&chat, now, now), "{id} archived");

        chat.archived = false;
        assert!(notification_eligible(&chat, now, now), "{id} unarchived");
    }
}

#[test]
fn stepping_the_viewer_walks_the_album_and_stops_at_its_ends() {
    let mut app = app_with_album(3);
    let ctx = egui::Context::default();
    open_viewer(&mut app, 0);
    app.apply(Action::ViewerStep(-1), &ctx);
    assert_eq!(
        app.image_preview.as_ref().unwrap().message(),
        "m0",
        "nothing comes before the first"
    );
    app.apply(Action::ZoomImageIn, &ctx);
    app.apply(Action::ViewerStep(1), &ctx);
    let preview = app.image_preview.as_ref().unwrap();
    assert_eq!(preview.message(), "m1");
    assert!(preview.is_fit(), "the next picture starts fitted");
    app.apply(Action::ViewerStep(1), &ctx);
    assert_eq!(app.image_preview.as_ref().unwrap().message(), "m2");
    app.apply(Action::ViewerStep(1), &ctx);
    assert_eq!(
        app.image_preview.as_ref().unwrap().message(),
        "m2",
        "nothing comes after the last"
    );
    app.apply(Action::ViewerStep(-1), &ctx);
    assert_eq!(app.image_preview.as_ref().unwrap().message(), "m1");
}

/// An album item whose attachment is not here yet keeps that state. It is
/// not shown as the picture that happens to be on screen: that would be
/// another file under this item's name.
#[test]
fn an_item_without_a_file_is_not_shown_as_another_one() {
    let mut app = app_with_album(3);
    let ctx = egui::Context::default();
    app.viewer_media[2].path = None;
    open_viewer(&mut app, 0);
    app.apply(
        Action::ViewImage {
            card: None,
            message: "m2".into(),
        },
        &ctx,
    );
    let preview = app.image_preview.as_ref().unwrap();
    assert_eq!(preview.message(), "m2", "the viewer moved to the item");
    assert_eq!(preview.path(), None, "the previous picture is not reused");
    // Stepping onto it says the same.
    app.apply(Action::ViewerStep(-1), &ctx);
    assert_eq!(app.image_preview.as_ref().unwrap().message(), "m1");
    app.apply(Action::ViewerStep(1), &ctx);
    let preview = app.image_preview.as_ref().unwrap();
    assert_eq!(preview.message(), "m2");
    assert_eq!(preview.path(), None, "and stepping does not either");
}

/// An album item with no file is shown for what it is, and the viewer is
/// waiting on the download it offered. When the file lands, the viewer has
/// to be given it too, or it keeps offering the download it just did.
#[test]
fn a_download_gives_the_viewer_the_file_it_was_waiting_for() {
    let mut app = app_with_album(3);
    let ctx = egui::Context::default();
    app.viewer_media[2].path = None;
    open_viewer(&mut app, 0);
    app.apply(
        Action::ViewImage {
            card: None,
            message: "m2".into(),
        },
        &ctx,
    );
    assert_eq!(app.image_preview.as_ref().unwrap().path(), None);

    let (backend, events) = Backend::detached();
    app.backend = backend;
    events
        .send(Event::Media {
            card: None,
            chat: "1@s.whatsapp.net".into(),
            message: "m2".into(),
            result: Ok(PathBuf::from("/fixture/2.png")),
        })
        .unwrap();
    app.handle_events();

    let preview = app.image_preview.as_ref().unwrap();
    assert_eq!(preview.message(), "m2");
    assert_eq!(
        preview.path(),
        Some(std::path::Path::new("/fixture/2.png")),
        "the viewer takes the file that just arrived"
    );
    assert_eq!(
        app.viewer_media[2].path.as_deref(),
        Some(std::path::Path::new("/fixture/2.png")),
        "and so does the album"
    );
}

/// The album is centred on the message the viewer opened on, so a photo
/// older than the newest page still has neighbours to step through.
#[test]
fn opening_a_photo_asks_for_the_album_around_it() {
    let ctx = egui::Context::default();
    let mut app = app_with_album(3);
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let file = tempfile::NamedTempFile::with_suffix(".png").unwrap();
    std::fs::write(file.path(), b"not a real image").unwrap();

    app.apply(
        Action::PreviewImage {
            card: None,
            path: file.path().to_owned(),
            chat: "1@s.whatsapp.net".into(),
            message: "m1".into(),
        },
        &ctx,
    );

    assert!(
        matches!(
            commands.try_recv(),
            Ok(Command::LoadChatMedia { ref around, .. }) if around.as_deref() == Some("m1")
        ),
        "the album is asked for around the opened message"
    );
}

/// The viewer tracks its own download: progress while it runs, and the
/// worker's own message when it fails, instead of a button that looks dead.
#[test]
fn a_download_from_the_viewer_shows_progress_and_a_failure() {
    let ctx = egui::Context::default();
    let mut app = app_with_album(3);
    app.viewer_media[2].path = None;
    open_viewer(&mut app, 0);
    let (backend, events) = Backend::detached();
    app.backend = backend;

    app.apply(
        Action::Download {
            manual: true,
            card: None,
            chat: "1@s.whatsapp.net".into(),
            message: "m2".into(),
        },
        &ctx,
    );
    assert_eq!(
        app.viewer_media_state.get("m2"),
        Some(&MediaState::Downloading),
        "the viewer shows the download it started"
    );

    events
        .send(Event::Media {
            card: None,
            chat: "1@s.whatsapp.net".into(),
            message: "m2".into(),
            result: Err("403 Forbidden".into()),
        })
        .unwrap();
    app.handle_events();
    assert_eq!(
        app.viewer_media_state.get("m2"),
        Some(&MediaState::Failed(
            "No longer available on WhatsApp's servers".into()
        )),
        "and why it failed"
    );

    events
        .send(Event::Media {
            card: None,
            chat: "1@s.whatsapp.net".into(),
            message: "m2".into(),
            result: Ok(PathBuf::from("/fixture/2.png")),
        })
        .unwrap();
    app.handle_events();
    assert_eq!(
        app.viewer_media_state.get("m2"),
        None,
        "the file landing ends the progress"
    );
}

/// A download's percent lasts until its file lands or fails, and an
/// upload's strip until the worker says it is over, sent or not.
#[test]
fn transfer_progress_lasts_until_the_transfer_ends() {
    let mut app = app_with_album(3);
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let chat: ChatId = "1@s.whatsapp.net".into();
    for event in [
        Event::DownloadProgress {
            chat: chat.clone(),
            message: "m2".into(),
            percent: 40,
        },
        Event::UploadProgress {
            id: 7,
            gate: crate::model::UploadGate::default(),
            chat: chat.clone(),
            name: "a.pdf".into(),
            percent: 0,
            seconds_left: None,
            meta: None,
        },
        Event::UploadProgress {
            id: 7,
            gate: crate::model::UploadGate::default(),
            chat: chat.clone(),
            name: "a.pdf".into(),
            percent: 55,
            seconds_left: Some(12),
            meta: None,
        },
    ] {
        events.send(event).unwrap();
    }
    app.handle_events();
    assert_eq!(
        app.download_progress
            .get(&chat)
            .and_then(|sent| sent.get("m2")),
        Some(&40)
    );
    assert_eq!(
        app.uploads
            .iter()
            .map(|upload| (upload.id, upload.percent, upload.seconds_left))
            .collect::<Vec<_>>(),
        [(7, 55, Some(12))],
        "one strip per upload, at its latest percent"
    );

    events
        .send(Event::Media {
            card: None,
            chat: chat.clone(),
            message: "m2".into(),
            result: Err("Download timed out".into()),
        })
        .unwrap();
    events.send(Event::UploadEnded { id: 7 }).unwrap();
    app.handle_events();
    assert!(
        app.download_progress.is_empty(),
        "a failed download drops its ring"
    );
    assert!(app.uploads.is_empty(), "an ended upload drops its strip");
}

/// Cancelling settles the gate and drops the strip at once; a late report
/// from that upload does not bring the strip back.
#[test]
fn a_cancelled_upload_leaves_at_once() {
    let ctx = egui::Context::default();
    let mut app = app_with_album(3);
    let (backend, _commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let gate = crate::model::UploadGate::default();
    let upload = |percent| Event::UploadProgress {
        id: 7,
        gate: gate.clone(),
        chat: "1@s.whatsapp.net".into(),
        name: "a.pdf".into(),
        percent,
        seconds_left: None,
        meta: None,
    };
    events.send(upload(0)).unwrap();
    app.handle_events();
    assert_eq!(app.uploads.len(), 1);

    app.apply(Action::CancelUpload(7), &ctx);
    assert!(app.uploads.is_empty(), "the strip leaves at once");
    assert!(gate.is_cancelled(), "the worker will not send it");
    assert!(!gate.commit());
    events.send(upload(30)).unwrap();
    app.handle_events();
    assert!(app.uploads.is_empty(), "a late report stays away");
}

/// Once the worker has committed the message is going out, so the strip
/// must not pretend otherwise.
#[test]
fn a_cancel_too_late_keeps_the_strip_until_the_send_ends() {
    let ctx = egui::Context::default();
    let mut app = app_with_album(3);
    let (backend, _commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let gate = crate::model::UploadGate::default();
    events
        .send(Event::UploadProgress {
            id: 7,
            gate: gate.clone(),
            chat: "1@s.whatsapp.net".into(),
            name: "a.pdf".into(),
            percent: 0,
            seconds_left: None,
            meta: None,
        })
        .unwrap();
    app.handle_events();
    assert!(gate.commit());
    app.apply(Action::CancelUpload(7), &ctx);
    assert_eq!(app.uploads.len(), 1, "the send cannot be stopped now");
    events.send(Event::UploadEnded { id: 7 }).unwrap();
    app.handle_events();
    assert!(app.uploads.is_empty());
}

/// The album on screen follows the chat: a message deleted while the viewer
/// is open leaves the strip, and the page is asked for again so a photo
/// that arrives does not wait for the next open.
#[test]
fn the_album_follows_a_chat_while_the_viewer_is_open() {
    let ctx = egui::Context::default();
    let mut app = app_with_album(3);
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    open_viewer(&mut app, 1);
    app.viewer_media_state
        .insert("m1".into(), MediaState::Downloading);

    events
        .send(Event::MessageDeleted {
            chat: "1@s.whatsapp.net".into(),
            id: "m1".into(),
        })
        .unwrap();
    app.handle_events();
    let ids: Vec<&str> = app
        .viewer_media
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    assert_eq!(ids, ["m0", "m2"], "the deleted message left the album");
    assert_eq!(
        app.viewer_media_state.get("m1"),
        None,
        "and its download state"
    );
    assert!(
        matches!(
            commands.try_recv(),
            Ok(Command::LoadChatMedia { ref around, .. }) if around.as_deref() == Some("m1")
        ),
        "the page is asked for again, anchored on what is on screen"
    );

    // A message arriving in the same chat asks for it again too.
    events
        .send(Event::Messages {
            chat: "1@s.whatsapp.net".into(),
            messages: Vec::new(),
            older: false,
            complete: true,
        })
        .unwrap();
    app.handle_events();
    assert!(
        matches!(commands.try_recv(), Ok(Command::LoadChatMedia { .. })),
        "a message that arrives refreshes the album"
    );

    // And a chat the viewer is not showing is left alone.
    let ctx = ctx;
    app.apply(Action::CloseImagePreview, &ctx);
    events
        .send(Event::Messages {
            chat: "1@s.whatsapp.net".into(),
            messages: Vec::new(),
            older: false,
            complete: true,
        })
        .unwrap();
    app.handle_events();
    assert!(
        commands.try_recv().is_err(),
        "no album is asked for once the viewer is closed"
    );
}

#[test]
fn stepping_does_nothing_without_an_album() {
    let mut app = app();
    app.chats
        .push(Chat::new("1@s.whatsapp.net".into(), "Ada".into()));
    let ctx = egui::Context::default();
    open_viewer(&mut app, 0);
    app.apply(Action::ViewerStep(1), &ctx);
    assert_eq!(
        app.image_preview.as_ref().unwrap().message(),
        "m0",
        "a picture opened on its own has nowhere to step"
    );
}

#[test]
fn a_thumbnail_click_shows_that_item() {
    let mut app = app_with_album(3);
    let ctx = egui::Context::default();
    open_viewer(&mut app, 0);
    app.apply(
        Action::ViewImage {
            card: None,
            message: "m2".into(),
        },
        &ctx,
    );
    let preview = app.image_preview.as_ref().unwrap();
    assert_eq!(preview.message(), "m2");
    assert_eq!(preview.path(), Some(std::path::Path::new("/fixture/2.png")));
    assert!(preview.is_fit(), "the picture opens fitted");
    // An id the album does not hold leaves the viewer where it was.
    app.apply(
        Action::ViewImage {
            card: None,
            message: "nope".into(),
        },
        &ctx,
    );
    assert_eq!(app.image_preview.as_ref().unwrap().message(), "m2");
}

#[test]
fn closing_the_viewer_forgets_the_album() {
    let mut app = app_with_album(3);
    let ctx = egui::Context::default();
    open_viewer(&mut app, 0);
    app.apply(Action::CloseImagePreview, &ctx);
    assert!(app.image_preview.is_none());
    assert!(app.viewer_media.is_empty());
    assert!(app.viewer_media_chat.is_none());
}

#[test]
fn an_album_answer_for_another_chat_is_dropped() {
    let root = std::env::temp_dir().join(format!("whatsappbro-album-{}", std::process::id()));
    let (mut app, events) = App::headless(AppDirs::under(&root), Settings::default());
    app.viewer_media_chat = Some("1@s.whatsapp.net".into());
    // An album for a chat the viewer has already left arrives too late.
    events
        .send(Event::ChatMedia {
            chat: "2@s.whatsapp.net".into(),
            around: None,
            items: Vec::new(),
        })
        .unwrap();
    app.handle_events();
    assert!(app.viewer_media_chat.as_deref() == Some("1@s.whatsapp.net"));
    // Its own album lands.
    events
        .send(Event::ChatMedia {
            chat: "1@s.whatsapp.net".into(),
            around: None,
            items: Vec::new(),
        })
        .unwrap();
    app.handle_events();
    assert!(app.viewer_media.is_empty());
}

/// The viewer belongs to the window. Another linked account may use the
/// same chat and message ids, and nothing it sends while it is not on
/// screen reaches the viewer: not its album, not a download, not a
/// deletion, and it asks for no album either.
#[test]
fn a_hidden_accounts_album_never_reaches_the_viewer() {
    let directory = tempfile::tempdir().unwrap();
    let dirs = AppDirs::under(directory.path());
    let (mut app, _) = App::headless(dirs.clone(), Settings::default());
    let (visible, mut visible_commands) = Backend::recording();
    app.backend = visible;
    let mut second = Account::detached(
        &dirs,
        AccountId::parse("2").unwrap(),
        crate::settings::AccountSettings::default(),
    )
    .unwrap()
    .0;
    let (hidden, mut hidden_commands, hidden_events) = Backend::recording_with_events();
    second.backend = hidden;
    second.link = LinkStatus::Connected;
    app.accounts.push(second);
    app.active = 0;

    let chat = "1@s.whatsapp.net";
    let item = |id: &str| crate::model::MediaItem {
        card: None,
        id: id.into(),
        timestamp: 0,
        video: false,
        path: Some(PathBuf::from(format!("/fixture/{id}.png"))),
        thumbnail: None,
    };
    app.viewer_media = vec![item("m0"), item("m1")];
    app.viewer_media_chat = Some(chat.into());
    app.image_preview = Some(PreviewState::new(
        Some(PathBuf::from("/fixture/m0.png")),
        chat.into(),
        "m0".into(),
    ));
    for event in [
        Event::ChatMedia {
            chat: chat.into(),
            around: None,
            items: vec![item("other")],
        },
        Event::Media {
            card: None,
            chat: chat.into(),
            message: "m1".into(),
            result: Err("404".into()),
        },
        Event::MessageDeleted {
            chat: chat.into(),
            id: "m1".into(),
        },
    ] {
        hidden_events.send(event).unwrap();
    }
    app.handle_events();

    assert_eq!(app.active, 0, "the first account stays on screen");
    let ids: Vec<_> = app
        .viewer_media
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    assert_eq!(ids, ["m0", "m1"], "the album on screen is untouched");
    assert!(
        app.viewer_media_state.is_empty(),
        "another account's failed download is not the viewer's"
    );
    assert_eq!(
        app.image_preview.as_ref().map(PreviewState::message),
        Some("m0")
    );
    assert!(
        visible_commands.try_recv().is_err() && hidden_commands.try_recv().is_err(),
        "no album is asked for on either account"
    );
}

#[test]
fn a_video_in_the_viewer_keeps_clipboard_and_control_focus() {
    let (mut app, ctx) = clipboard_app();
    app.image_preview = Some(PreviewState::new_clip(
        PathBuf::from("/cache/clip.mp4"),
        "fixture@s.whatsapp.net".into(),
        "m1".into(),
    ));
    let control = egui::Id::new("fixture-video-control");
    ctx.memory_mut(|memory| memory.request_focus(control));
    let mut reads = 0;
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: vec![paste_release()],
            ..Default::default()
        },
        |ui| {
            ui.interact(
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(40.0, 40.0)),
                control,
                egui::Sense::click(),
            );
            app.take_clipboard_paste(ui.ctx(), || {
                reads += 1;
                Some(ClipboardPaste::Image {
                    width: 2,
                    height: 2,
                    rgba: vec![200; 16],
                })
            });
        },
    );
    output.textures_delta.clear();
    assert_eq!(reads, 0);
    assert!(app.pending.is_empty());
    assert!(ctx.memory(|memory| memory.has_focus(control)));
}

#[test]
fn image_preview_opens_zooms_fits_and_closes() {
    let ctx = egui::Context::default();
    let mut app = app();
    let file = tempfile::NamedTempFile::with_suffix(".png").unwrap();
    std::fs::write(file.path(), b"not a real image").unwrap();

    app.apply(
        Action::PreviewImage {
            card: None,
            path: file.path().to_owned(),
            chat: "1@s.whatsapp.net".into(),
            message: "m1".into(),
        },
        &ctx,
    );
    let preview = app.image_preview.as_ref().expect("preview opens");
    assert_eq!(preview.path(), Some(file.path()));
    assert!(preview.is_fit());

    app.apply(Action::ZoomImageIn, &ctx);
    assert_eq!(app.image_preview.as_ref().unwrap().zoom(), 1.25);
    app.apply(Action::FitImage, &ctx);
    assert!(app.image_preview.as_ref().unwrap().is_fit());

    app.image_preview.as_mut().unwrap().zoom_in();
    app.apply(Action::CloseImagePreview, &ctx);
    assert!(app.image_preview.is_none());
    assert!(app.dialog.is_none());
}

#[test]
fn the_album_holds_photos_clips_and_card_pictures_in_chat_order() {
    let ctx = egui::Context::default();
    let mut app = app();
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = [
        "first.png",
        "middle.jpg",
        "last.webp",
        "sticker.png",
        "other.png",
    ]
    .iter()
    .map(|name| dir.path().join(name))
    .collect();
    for path in &paths {
        std::fs::write(path, b"fixture").unwrap();
    }
    let media = |path: Option<PathBuf>| Media {
        album: None,
        mime: "image/png".into(),
        size: 7,
        width: None,
        height: None,
        path,
        state: MediaState::Idle,
    };
    let mut rows = Vec::new();
    for (index, path) in paths[..3].iter().enumerate() {
        if index == 2 {
            rows.push(message("chat", "text-between-photos", 3));
        }
        let mut row = message("chat", &format!("photo-{index}"), index as i64 * 2);
        row.content = Content::Image {
            motion: None,
            caption: None,
            media: media(Some(path.clone())),
        };
        rows.push(row);
    }
    let mut sticker = message("chat", "sticker", 6);
    sticker.content = Content::Sticker {
        media: media(Some(paths[3].clone())),
        animated: false,
        audio: None,
    };
    rows.push(sticker);
    let mut pending = message("chat", "pending", 7);
    pending.content = Content::Image {
        motion: None,
        caption: None,
        media: media(None),
    };
    rows.push(pending);
    let mut video = message("chat", "video", 8);
    video.content = Content::Video {
        caption: None,
        media: media(Some(paths[3].clone())),
        seconds: Some(1),
        gif: false,
        note: false,
    };
    rows.push(video);
    let mut card = message("chat", "card", 9);
    card.content = Content::Interactive {
        text: String::new(),
        card: Some(Box::new(crate::model::InteractiveCard {
            carousel: vec![crate::model::InteractiveCard {
                image: Some(media(Some(paths[0].clone()))),
                ..Default::default()
            }],
            ..Default::default()
        })),
    };
    rows.push(card);
    app.conversations.insert(
        "chat".into(),
        Conversation {
            messages: rows,
            ..Default::default()
        },
    );
    let mut other = message("other", "photo", 0);
    other.content = Content::Image {
        motion: None,
        caption: None,
        media: media(Some(paths[4].clone())),
    };
    app.conversations.insert(
        "other".into(),
        Conversation {
            messages: vec![other],
            ..Default::default()
        },
    );
    app.open_chat = Some("chat".into());
    app.chats.push(Chat::new("chat".into(), "Fixture".into()));
    // The album the archive would list for this chat, from the same rows.
    app.viewer_media = app.conversations["chat"]
        .messages
        .iter()
        .flat_map(crate::model::MediaItem::of_message)
        .collect();
    app.viewer_media_chat = Some("chat".into());
    let items: Vec<_> = app
        .viewer_media
        .iter()
        .map(|item| (item.id.as_str(), item.card))
        .collect();
    assert_eq!(
        items,
        [
            ("photo-0", None),
            ("photo-1", None),
            ("photo-2", None),
            ("pending", None),
            ("video", None),
            ("card", Some(0)),
        ],
        "photos, a clip and a card's picture, in chat order; no sticker, no text"
    );
    let album = app.viewer_media.clone();
    app.apply(
        Action::PreviewImage {
            path: paths[1].clone(),
            chat: "chat".into(),
            message: "photo-1".into(),
            card: None,
        },
        &ctx,
    );
    // As the worker's answer would bring it.
    app.viewer_media = album;
    assert_eq!(
        app.image_preview.as_ref().unwrap().path(),
        Some(paths[1].as_path())
    );
    app.apply(Action::ZoomImageIn, &ctx);
    app.apply(Action::ViewerStep(1), &ctx);
    let preview = app.image_preview.as_ref().unwrap();
    assert_eq!(preview.path(), Some(paths[2].as_path()));
    assert!(preview.is_fit());
    assert_eq!(preview.zoom(), 1.0);
    // The photo not downloaded yet is shown for what it is.
    app.apply(Action::ViewerStep(1), &ctx);
    let preview = app.image_preview.as_ref().unwrap();
    assert_eq!(preview.message(), "pending");
    assert_eq!(preview.path(), None);
    app.apply(Action::ViewerStep(1), &ctx);
    app.apply(Action::ViewerStep(1), &ctx);
    let preview = app.image_preview.as_ref().unwrap();
    assert_eq!((preview.message(), preview.card()), ("card", Some(0)));
    assert_eq!(preview.path(), Some(paths[0].as_path()));
    app.apply(Action::ViewerStep(1), &ctx);
    assert_eq!(
        app.image_preview.as_ref().unwrap().card(),
        Some(0),
        "the album ends there"
    );
    // A photo of another chat opens over that chat's album instead.
    app.apply(
        Action::PreviewImage {
            path: paths[4].clone(),
            chat: "other".into(),
            message: "photo".into(),
            card: None,
        },
        &ctx,
    );
    assert_eq!(
        app.image_preview.as_ref().unwrap().path(),
        Some(paths[4].as_path())
    );
}
