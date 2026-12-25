use super::*;


#[test]
fn image_navigation_revokes_access_when_a_conversation_is_locked() {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir().unwrap();
    let paths = [dir.path().join("first.png"), dir.path().join("second.png")];
    for path in &paths {
        std::fs::write(path, b"fixture").unwrap();
    }
    for remote_lock in [false, true] {
        let mut app = app();
        let mut chat = Chat::new("fixture".into(), "Fixture".into());
        chat.locked = !remote_lock;
        app.chats.push(chat.clone());
        if !remote_lock {
            app.settings.set_chat_lock_code(Some("fixture-code"));
            app.enter_locked_folder();
        }
        app.open_chat = Some(chat.id.clone());
        let rows = paths
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let mut row = message(&chat.id, &format!("photo-{index}"), index as i64);
                row.content = Content::Image {
                    motion: None,
                    caption: None,
                    media: Media {
                        album: None,
                        mime: "image/png".into(),
                        size: 7,
                        width: None,
                        height: None,
                        path: Some(path.clone()),
                        state: MediaState::Idle,
                    },
                };
                row
            })
            .collect();
        app.conversations.insert(
            chat.id.clone(),
            Conversation {
                messages: rows,
                ..Default::default()
            },
        );
        app.viewer_media = app.conversations[&chat.id]
            .messages
            .iter()
            .flat_map(crate::model::MediaItem::of_message)
            .collect();
        app.viewer_media_chat = Some(chat.id.clone());
        let album = app.viewer_media.clone();
        app.apply(
            Action::PreviewImage {
                path: paths[0].clone(),
                chat: chat.id.clone(),
                message: "photo-0".into(),
                card: None,
            },
            &ctx,
        );
        app.viewer_media = album;
        app.apply(Action::ViewerStep(1), &ctx);
        assert_eq!(
            app.image_preview.as_ref().unwrap().path(),
            Some(paths[1].as_path())
        );
        app.apply(Action::ViewerStep(-1), &ctx);
        assert_eq!(
            app.image_preview.as_ref().unwrap().path(),
            Some(paths[0].as_path())
        );
        let retained_preview = app.image_preview.clone();
        if remote_lock {
            chat.locked = true;
            app.apply_backend_event(Event::ChatUpdated(Box::new(chat)), true);
        } else {
            app.apply(Action::CloseLockedFolder, &ctx);
        }
        assert!(app.image_preview.is_none());
        assert!(app.open_chat.is_none());
        // Even a retained viewer cannot step through the chat's album.
        for step in [-1, 1] {
            app.image_preview = retained_preview.clone();
            app.apply(Action::ViewerStep(step), &ctx);
            assert!(app.image_preview.is_none());
        }
    }
}

#[test]
fn chat_snapshots_reconcile_image_preview_access_only_for_the_visible_account() {
    let ctx = egui::Context::default();
    for present in [false, true] {
        for locked in [false, true] {
            for authorized in [false, true] {
                for hidden in [false, true] {
                    let mut app = app();
                    if authorized {
                        app.settings.set_chat_lock_code(Some("fixture-code"));
                        app.enter_locked_folder();
                    }
                    let preview = PreviewState::new(
                        Some("fixture.png".into()),
                        "fixture".into(),
                        "photo".into(),
                    );
                    app.image_preview = Some(preview.clone());
                    // Preview access depends on its captured chat, even if no chat is open.
                    app.open_chat = None;
                    let mut chat = Chat::new("fixture".into(), "Fixture".into());
                    chat.locked = locked;
                    let chats = if present { vec![chat] } else { Vec::new() };
                    app.events_hidden = hidden;
                    app.apply_backend_event(Event::Chats(chats), true);
                    let accessible = present && (!locked || authorized);
                    assert_eq!(app.image_preview.is_some(), hidden || accessible);
                    if !hidden {
                        for step in [-1, 1] {
                            app.image_preview = Some(preview.clone());
                            app.apply(Action::ViewerStep(step), &ctx);
                            assert_eq!(app.image_preview.is_some(), accessible);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn copying_an_image_dispatches_background_decode() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let path = std::path::PathBuf::from("sample-photo.png");

    app.apply(Action::CopyImage(path.clone()), &ctx);
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::PrepareClipboardImage(p)) if p == path
    ));
}

#[test]
fn clipboard_image_event_preserves_pixels_and_toasts() {
    let mut app = app();
    let pixels = vec![
        255, 0, 0, 255, // red
        0, 255, 0, 255, // green
        0, 0, 255, 255, // blue
        255, 255, 0, 255, // yellow
    ];
    let decoded = crate::model::DecodedImage {
        width: 2,
        height: 2,
        bytes: pixels.clone(),
    };

    let mut written = None;
    app.handle_clipboard_image(Ok(decoded), |image| {
        written = Some((image.width, image.height, image.bytes.clone()));
        Ok(())
    });

    assert_eq!(written, Some((2, 2, pixels)));
    assert_eq!(app.toasts.len(), 1);
    assert_eq!(app.toasts[0].message, "Copied image");
    assert_eq!(app.toasts[0].kind, ToastKind::Info);

    // Failure during clipboard write surfaces an error toast.
    app.toasts.clear();
    let decoded_err = crate::model::DecodedImage {
        width: 1,
        height: 1,
        bytes: vec![0; 4],
    };
    app.handle_clipboard_image(Ok(decoded_err), |_| Err("OS clipboard locked".into()));
    assert_eq!(app.toasts.len(), 1);
    assert_eq!(app.toasts[0].message, "Failed to copy image");
    assert_eq!(app.toasts[0].kind, ToastKind::Error);

    // Failure during background decoding also surfaces an error toast.
    app.toasts.clear();
    app.handle_clipboard_image(Err("Corrupt image data".into()), |_| unreachable!());
    assert_eq!(app.toasts.len(), 1);
    assert_eq!(app.toasts[0].message, "Failed to copy image");
    assert_eq!(app.toasts[0].kind, ToastKind::Error);
}

#[test]
fn a_hidden_start_starts_the_backend_without_a_frame() {
    let root = tempfile::tempdir().unwrap();
    let (backend, mut started) = Backend::detached_with_startup();
    let mut app = App::with_backend(
        AppDirs::under(root.path()),
        Settings::default(),
        backend,
        Waker::default(),
    );
    assert!(started.try_recv().is_err(), "nothing starts before asked");
    app.start_hidden();
    assert!(app.hide_intent);
    assert_eq!(started.try_recv(), Ok(()));
}

/// The shell asks the app what a closed window means and what each
/// headless tick wants; without a tray a hidden start opens the window.
#[test]
fn the_shell_hides_shows_and_quits_as_the_app_asks() {
    use fastframe_shell::{Closed, Headless, Resident};
    let mut app = app();
    assert_eq!(app.closed(), Closed::Quit);
    app.hide_intent = true;
    assert_eq!(app.closed(), Closed::Hide);
    app.quit_requested = true;
    assert_eq!(app.closed(), Closed::Quit);
    app.quit_requested = false;
    Resident::window_gone(&mut app);
    assert!(!app.hide_intent && !app.wants_show);
    let ctx = egui::Context::default();
    assert_eq!(app.headless_frame(&ctx), Headless::Wait);
    app.wants_show = true;
    assert_eq!(app.headless_frame(&ctx), Headless::Show);
    app.quit_requested = true;
    assert_eq!(app.headless_frame(&ctx), Headless::Quit);

    let mut app = self::app();
    assert!(app.tray.is_none());
    assert!(!Resident::start_hidden(&mut app), "no tray, no way back");
    assert!(!app.hide_intent);
}

/// On Linux the tray item exists before a panel shows it (WhatsappBro started
/// at login before the panel, or a desktop without one). Until a panel
/// shows it, closing quits and the window is not hidden, since nothing
/// could bring it back. A hidden start waits for a panel instead; see
/// `a_hidden_start_waits_for_a_panel_to_show_the_tray`.
#[test]
fn a_tray_no_panel_shows_does_not_keep_the_app_running() {
    use fastframe_shell::Resident;
    let ctx = egui::Context::default();
    let mut app = app();
    assert!(app.settings.keep_running_in_background);
    app.test_tray_shown = Some(false);
    assert!(!app.keeps_running_on_close());
    app.apply(Action::HideWindow, &ctx);
    assert!(!app.hide_intent);

    app.test_tray_shown = Some(true);
    assert!(app.keeps_running_on_close());
    app.apply(Action::HideWindow, &ctx);
    assert!(app.hide_intent);
    app.hide_intent = false;
    assert!(Resident::start_hidden(&mut app));
    assert!(app.hide_intent);

    app.settings.keep_running_in_background = false;
    assert!(!app.keeps_running_on_close(), "the setting still decides");
    assert!(!Resident::start_hidden(&mut app));
}

/// On macOS the Dock brings a closed window back, so closing it keeps
/// WhatsappBro running with or without a menu-bar item, and the setting
/// decides only the item. A hidden start still needs the item: the
/// Dock's reopen handler needs a window made first.
#[test]
fn the_dock_keeps_a_closed_app_running_without_a_menu_bar_item() {
    use fastframe_shell::{Closed, Resident};
    let ctx = egui::Context::default();
    let mut app = app();
    app.dock = Some(fastframe_tray::Dock::spawn(|| {}));
    app.settings.keep_running_in_background = false;
    app.test_tray_shown = Some(false);
    let mut input = egui::RawInput::default();
    let info = input.viewports.entry(egui::ViewportId::ROOT).or_default();
    info.events.push(egui::ViewportEvent::Close);
    let mut output = ctx.run_ui(input, |ui| app.window_logic(ui.ctx()));
    output.textures_delta.clear();
    assert_eq!(app.closed(), Closed::Hide);

    app.hide_intent = false;
    assert!(
        !Resident::start_hidden(&mut app),
        "no item, no hidden start"
    );
    app.settings.keep_running_in_background = true;
    assert!(app.keeps_running_on_close());
    assert!(Resident::start_hidden(&mut app));
}

/// At login on GNOME the tray watcher comes up after WhatsappBro (#429): a
/// hidden start keeps the window hidden while it waits for a panel, stays
/// hidden once one shows the item, and shows the window if none has
/// within `TRAY_WAIT`.
#[test]
fn a_hidden_start_waits_for_a_panel_to_show_the_tray() {
    use fastframe_shell::{Headless, Resident};
    let ctx = egui::Context::default();
    let mut app = app();
    app.test_tray_shown = Some(false);
    assert!(Resident::start_hidden(&mut app), "waits for a panel");
    assert!(app.hide_intent);
    let started = Instant::now();
    app.check_tray_wait(started + Duration::from_secs(5));
    assert!(!app.wants_show, "still waiting");
    assert_eq!(app.headless_frame(&ctx), Headless::Wait);
    app.test_tray_shown = Some(true);
    app.check_tray_wait(started + Duration::from_secs(10));
    assert!(app.tray_wait.is_none(), "a panel showed it");
    app.test_tray_shown = Some(false);
    app.check_tray_wait(started + TRAY_WAIT * 2);
    assert!(!app.wants_show, "the panel came; nothing more to wait for");

    let mut app = self::app();
    app.test_tray_shown = Some(false);
    assert!(Resident::start_hidden(&mut app));
    app.check_tray_wait(Instant::now() + TRAY_WAIT + Duration::from_secs(1));
    assert!(app.wants_show, "no panel came: the window shows");
    assert_eq!(app.headless_frame(&ctx), Headless::Show);
}

/// eframe runs only the logic pass for a minimized window, so closing one
/// (from the taskbar, say) must still hide it to the tray rather than
/// quit, and quit when nothing could bring it back.
#[test]
fn closing_a_minimized_window_hides_it_to_the_tray() {
    use fastframe_shell::{Closed, Resident};
    let ctx = egui::Context::default();
    let close_minimized = |app: &mut App| {
        let mut input = egui::RawInput::default();
        let info = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        info.minimized = Some(true);
        info.events.push(egui::ViewportEvent::Close);
        let mut output = ctx.run_ui(input, |ui| app.window_logic(ui.ctx()));
        output.textures_delta.clear();
    };

    let mut app = app();
    app.test_tray_shown = Some(true);
    close_minimized(&mut app);
    assert!(app.hide_intent);
    assert_eq!(app.closed(), Closed::Hide);

    let mut app = self::app();
    app.test_tray_shown = Some(false);
    close_minimized(&mut app);
    assert_eq!(app.closed(), Closed::Quit, "no tray, no way back");

    let mut app = self::app();
    app.test_tray_shown = Some(true);
    app.quit_requested = true;
    close_minimized(&mut app);
    assert_eq!(app.closed(), Closed::Quit);
}

/// A Wayland compositor ignores an app's focus and unminimize requests, so
/// a notification click or a second launch closes the window and asks the
/// shell for a fresh one, which the compositor raises, unless the
/// compositor (niri) can raise the existing one. Elsewhere the window is
/// only told to restore and focus.
#[test]
fn a_wayland_show_reopens_the_window_instead_of_focusing_it() {
    use fastframe_shell::{Closed, Resident};
    let ctx = egui::Context::default();

    let mut app = app();
    app.wayland = true;
    app.apply(Action::ShowWindow, &ctx);
    assert!(app.reopen, "Wayland closes the window to make a fresh one");
    assert_eq!(app.closed(), Closed::Reopen);

    // niri brings the existing window forward, on its own workspace.
    let mut app = self::app();
    app.wayland = true;
    app.test_raised = true;
    app.apply(Action::ShowWindow, &ctx);
    assert!(!app.reopen, "a raised window is not reopened");
    assert_ne!(app.closed(), Closed::Reopen);

    let mut app = self::app();
    app.wayland = false;
    app.apply(Action::ShowWindow, &ctx);
    assert!(!app.reopen, "elsewhere the window is only focused");
    assert_ne!(app.closed(), Closed::Reopen);
}

/// The title bar choice is saved and, because decorations are fixed when
/// a window is made, replaces the window on Windows and Linux. macOS has
/// no such choice: its traffic lights stay.
#[test]
fn choosing_the_custom_title_bar_replaces_the_window() {
    use fastframe_shell::{Closed, Resident};
    let ctx = egui::Context::default();
    let mut app = app();
    assert!(!app.settings.custom_titlebar, "off by default");
    app.apply(Action::SetCustomTitlebar(true), &ctx);
    assert!(app.settings.custom_titlebar);
    let replaced = cfg!(any(windows, target_os = "linux"));
    assert_eq!(app.reopen, replaced);
    assert_eq!(app.closed() == Closed::Reopen, replaced);

    app.reopen = false;
    app.apply(Action::SetCustomTitlebar(true), &ctx);
    assert!(!app.reopen, "an unchanged choice keeps the window");

    // A hidden app has no window to replace; the next one follows.
    app.window_hidden = true;
    app.apply(Action::SetCustomTitlebar(false), &ctx);
    assert!(!app.settings.custom_titlebar);
    assert!(!app.reopen);
}

/// #662: a file that is gone is not a safety question, and its folder
/// would not help. The bubble gets its download control back.
#[test]
fn opening_a_missing_attachment_says_so_and_asks_to_mend_it() {
    let ctx = egui::Context::default();
    let mut app = app();
    let (backend, mut commands, _events) = Backend::recording_with_events();
    app.backend = backend;
    let path = PathBuf::from("/fixture/gone.jpg");
    let mut row = message("1@s.whatsapp.net", "m1", 1);
    row.content = Content::Image {
        motion: None,
        caption: None,
        media: crate::model::Media {
            mime: "image/jpeg".into(),
            size: 4,
            width: None,
            height: None,
            album: None,
            path: Some(path.clone()),
            state: crate::model::MediaState::Idle,
        },
    };
    app.open_chat = Some(row.chat.clone());
    app.conversations
        .entry(row.chat.clone())
        .or_default()
        .messages
        .push(row);
    app.apply(Action::OpenFile(path.clone()), &ctx);
    assert!(
        !app.actions
            .iter()
            .any(|action| matches!(action, Action::OpenFolder(_))),
        "no folder to look through"
    );
    assert!(
        app.toasts
            .iter()
            .all(|toast| !toast.message.contains("For safety"))
    );
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
            command,
            Command::AttachmentMissing { message, card: None, path: gone, .. }
                if message == "m1" && gone == path
        ))
    );
}

#[cfg(target_os = "macos")]
#[test]
fn switching_transparency_reopens_the_window_without_losing_the_chat() {
    use fastframe_shell::{Closed, Resident};
    let ctx = egui::Context::default();
    let mut app = app();
    app.open_chat = Some("test-chat".into());
    app.palette = crate::theme::Palette::messages();
    app.match_window_transparency(&ctx, false);
    assert_eq!(app.closed(), Closed::Reopen);
    assert_eq!(app.open_chat.as_deref(), Some("test-chat"));

    app.reopen = false;
    app.match_window_transparency(&ctx, true);
    assert!(!app.reopen, "a matching window stays open");
    app.palette = crate::theme::Palette::dark();
    app.match_window_transparency(&ctx, true);
    assert_eq!(app.closed(), Closed::Reopen);
    assert_eq!(app.open_chat.as_deref(), Some("test-chat"));

    app.reopen = false;
    app.window_hidden = true;
    app.palette = crate::theme::Palette::messages();
    app.match_window_transparency(&ctx, false);
    assert!(!app.reopen, "a hidden window needs no replacement");
}

#[test]
fn attaching_a_new_window_releases_call_textures_but_keeps_frames() {
    let mut app = app();
    let old_ctx = egui::Context::default();
    let image = std::sync::Arc::new(egui::ColorImage::example());
    app.call_local_frame = Some(image.clone());
    app.call_local_texture = Some(CallTexture {
        texture: old_ctx.load_texture("old-call", image.clone(), egui::TextureOptions::LINEAR),
        frame: image.clone(),
    });
    app.call_member_frames
        .insert("member".into(), image.clone());
    app.call_member_textures.insert(
        "member".into(),
        CallTexture {
            texture: old_ctx.load_texture(
                "old-member",
                image.clone(),
                egui::TextureOptions::LINEAR,
            ),
            frame: image.clone(),
        },
    );
    app.attach(&egui::Context::default());
    assert!(app.call_local_texture.is_none());
    assert!(app.call_member_textures.is_empty());
    assert!(std::sync::Arc::ptr_eq(
        app.call_local_frame.as_ref().unwrap(),
        &image
    ));
    assert!(std::sync::Arc::ptr_eq(
        &app.call_member_frames["member"],
        &image
    ));
}

#[test]
fn unsupported_media_falls_back_to_the_external_opener() {
    let ctx = egui::Context::default();
    let mut app = app();
    let file = tempfile::NamedTempFile::with_suffix(".heic").unwrap();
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
        app.image_preview.is_none(),
        "no preview for unsupported media"
    );
    assert!(
        app.actions
            .iter()
            .any(|action| matches!(action, Action::OpenFile(path) if path == file.path())),
        "the external opener is queued instead"
    );
}

#[test]
fn marking_unread_uses_the_empty_dot_until_the_chat_opens() {
    let mut app = app();
    let id = "1@s.whatsapp.net".to_owned();
    app.chats.push(Chat::new(id.clone(), "Ada".to_owned()));
    app.mark_unread(&id);
    let chat = app.chat(&id).expect("chat");
    assert!(chat.marked_unread);
    assert_eq!(chat.unread, 0);
    assert!(chat.looks_unread());
    app.open_chat(id.clone());
    let chat = app.chat(&id).expect("chat");
    assert!(!chat.marked_unread);
    assert!(!chat.looks_unread());
}

#[test]
fn marking_unread_leaves_a_real_count_alone() {
    let mut app = app();
    let id = "1@s.whatsapp.net".to_owned();
    let mut chat = Chat::new(id.clone(), "Ada".to_owned());
    chat.unread = 3;
    app.chats.push(chat);
    app.mark_unread(&id);
    let chat = app.chat(&id).expect("chat");
    assert_eq!(chat.unread, 3);
    assert!(!chat.marked_unread);
}

#[test]
fn archive_request_keeps_the_confirmed_state_until_whatsapp_answers() {
    for archived in [false, true] {
        let mut app = app();
        let (backend, mut commands, events) = Backend::recording_with_events();
        app.backend = backend;
        let id = "15550002222@s.whatsapp.net".to_owned();
        let mut chat = Chat::new(id.clone(), "Fixture".into());
        chat.archived = !archived;
        app.chats.push(chat.clone());
        app.open_chat = Some(id.clone());
        let ctx = egui::Context::default();

        app.apply(Action::SetArchived(id.clone(), archived), &ctx);
        app.apply_actions(&ctx);

        assert_eq!(app.chat(&id).unwrap().archived, !archived);
        assert_eq!(app.open_chat.as_deref(), Some(id.as_str()));
        assert!(
            matches!(commands.try_recv(), Ok(Command::SetArchived(chat, state)) if chat == id && state == archived)
        );
        events
            .send(Event::ArchiveFailed {
                archived,
                failure: crate::backend::ArchiveFailure::Sync,
            })
            .unwrap();
        app.handle_events();
        assert_eq!(app.chat(&id).unwrap().archived, !archived);
        assert_eq!(app.open_chat.as_deref(), Some(id.as_str()));
        assert!(
            app.toasts
                .iter()
                .any(|toast| toast.message.contains("Try again"))
        );

        chat.archived = archived;
        events.send(Event::ChatUpdated(Box::new(chat))).unwrap();
        app.handle_events();
        app.apply_actions(&ctx);
        assert_eq!(app.chat(&id).unwrap().archived, archived);
        assert_eq!(app.open_chat.is_none(), archived);
    }
}

#[test]
fn leaving_a_group_marks_it_read_only_and_can_archive() {
    let mut app = app();
    let me = "me@s.whatsapp.net";
    app.me = Some(me.into());
    let id = "1-2@g.us".to_owned();
    let mut chat = Chat::new(id.clone(), "Rust".into());
    chat.participants = vec![me.into(), "other@s.whatsapp.net".into()];
    app.chats.push(chat);
    app.open_chat = Some(id.clone());
    app.dialog = Some(Dialog::ConfirmLeaveGroup(id.clone()));
    let ctx = egui::Context::default();
    app.apply(
        Action::LeaveGroup {
            chat: id.clone(),
            archive: false,
        },
        &ctx,
    );
    let chat = app.chat(&id).expect("chat");
    assert!(chat.read_only);
    assert!(!chat.participants.iter().any(|id| id == me));
    assert!(!chat.archived);
    assert_eq!(app.open_chat.as_deref(), Some(id.as_str()));
    assert!(app.dialog.is_none());
    // The chat no longer offers leave once we are out of it.
    assert!(!chat.can_leave(&app.our_ids()));
    app.apply(
        Action::LeaveGroup {
            chat: id.clone(),
            archive: true,
        },
        &ctx,
    );
    let chat = app.chat(&id).expect("chat");
    assert!(!chat.archived, "the archive waits for the phone");
    assert_eq!(
        app.open_chat.as_deref(),
        Some(id.as_str()),
        "and the conversation stays open until then"
    );
    // The phone agreed, so the archive lands and the open chat closes.
    let mut confirmed = chat.clone();
    confirmed.archived = true;
    app.handle_chat_updated(confirmed, true);
    app.apply_actions(&ctx);
    assert!(app.chat(&id).expect("chat").archived);
    assert!(app.open_chat.is_none(), "the confirmed archive closes it");
}

#[test]
fn a_refused_leave_rolls_back_the_local_mark() {
    let mut app = app();
    let me = "me@s.whatsapp.net";
    app.me = Some(me.into());
    let id = "1-2@g.us".to_owned();
    let mut chat = Chat::new(id.clone(), "Rust".into());
    chat.participants = vec![me.into(), "other@s.whatsapp.net".into()];
    app.chats.push(chat.clone());
    let ctx = egui::Context::default();
    app.apply(
        Action::LeaveGroup {
            chat: id.clone(),
            archive: false,
        },
        &ctx,
    );
    assert!(
        app.chat(&id).expect("chat").read_only,
        "the menu marks the chat at once"
    );
    // The worker could not reach the phone, so it sends the archive row
    // back untouched. The mark has to go with it.
    app.handle_chat_updated(chat, true);
    let chat = app.chat(&id).expect("chat");
    assert!(!chat.read_only, "the refused leave is rolled back");
    assert!(!chat.left, "and so is the leave itself");
    assert!(chat.participants.iter().any(|id| id == me));
    assert!(chat.can_leave(&app.our_ids()), "and it can be tried again");
}

#[test]
fn leaving_a_channel_marks_it_read_only_and_can_archive() {
    let mut app = app();
    let id = "1@newsletter".to_owned();
    let chat = Chat::new(id.clone(), "News".into());
    app.chats.push(chat);
    app.open_chat = Some(id.clone());
    app.dialog = Some(Dialog::ConfirmLeaveGroup(id.clone()));
    let ctx = egui::Context::default();
    app.apply(
        Action::LeaveGroup {
            chat: id.clone(),
            archive: false,
        },
        &ctx,
    );
    let chat = app.chat(&id).expect("chat");
    assert!(chat.read_only);
    assert!(!chat.archived);
    assert_eq!(app.open_chat.as_deref(), Some(id.as_str()));
    assert!(app.dialog.is_none());
    assert!(!chat.can_leave(&app.our_ids()));
    app.apply(
        Action::LeaveGroup {
            chat: id.clone(),
            archive: true,
        },
        &ctx,
    );
    let chat = app.chat(&id).expect("chat");
    assert!(!chat.archived, "the archive waits for the phone");
    assert_eq!(
        app.open_chat.as_deref(),
        Some(id.as_str()),
        "and the conversation stays open until then"
    );
    // The phone agreed, so the archive lands and the open chat closes.
    let mut confirmed = chat.clone();
    confirmed.archived = true;
    app.handle_chat_updated(confirmed, true);
    app.apply_actions(&ctx);
    assert!(app.chat(&id).expect("chat").archived);
    assert!(app.open_chat.is_none(), "the confirmed archive closes it");
}

#[test]
fn failed_poll_requests_keep_the_draft_and_clear_pending_controls() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, events) =
        App::headless(AppDirs::under(directory.path()), Settings::default());
    let ctx = egui::Context::default();
    let draft = crate::model::PollDraft {
        question: "Lunch?".into(),
        options: vec!["Pizza".into(), "Pasta".into()],
        multiple: false,
    };
    app.dialog = Some(Dialog::CreatePoll("chat".into()));
    app.poll_draft = draft.clone();
    app.apply(
        Action::CreatePoll {
            chat: "chat".into(),
            draft: draft.clone(),
        },
        &ctx,
    );
    assert!(app.poll_creating);
    events
        .send(Event::PollCreated {
            chat: "chat".into(),
            error: Some("Could not send".into()),
        })
        .unwrap();
    app.background_frame(&ctx);
    assert!(!app.poll_creating);
    assert_eq!(app.poll_draft, draft);
    assert!(app.dialog.is_some());
    app.apply(
        Action::VotePoll {
            chat: "chat".into(),
            message: "poll".into(),
            choices: vec![0],
        },
        &ctx,
    );
    assert_eq!(app.poll_voting.len(), 1);
    events
        .send(Event::PollVoted {
            chat: "chat".into(),
            message: "poll".into(),
            error: Some("Could not vote".into()),
        })
        .unwrap();
    app.background_frame(&ctx);
    assert!(app.poll_voting.is_empty());
}

#[test]
fn picking_a_chip_lets_go_of_the_label() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.labels = vec![label("label-1", "Work")];
    app.apply(Action::SelectLabel(Some("label-1".into())), &ctx);
    app.apply(Action::SetChatFilter(ChatFilter::Groups), &ctx);
    assert!(app.label_filter.is_none());
    assert_eq!(app.chat_filter, ChatFilter::Groups);
}

/// The chip or label the list showed comes back at the next start, with
/// its account (#380).
#[test]
fn the_list_filter_survives_a_restart() {
    let ctx = egui::Context::default();
    let restart = |settings: crate::settings::AccountSettings| {
        let root = tempfile::tempdir().unwrap();
        let dirs = AppDirs::under(root.path());
        let (account, _events) =
            Account::detached(&dirs, AccountId::first(), settings).unwrap();
        let roster = AccountRoster {
            active: account.id.0.clone(),
            ..AccountRoster::default()
        };
        let app = App::with_accounts(
            dirs,
            Settings::default(),
            roster,
            vec![account],
            0,
            Waker::default(),
        );
        (app, root)
    };
    let mut app = app();
    app.apply(Action::SetChatFilter(ChatFilter::Groups), &ctx);
    assert_eq!(
        app.account().settings.list_filter.as_deref(),
        Some("groups")
    );
    let (again, _root) = restart(app.account().settings.clone());
    assert_eq!(again.chat_filter, ChatFilter::Groups);
    assert!(again.label_filter.is_none());

    app.labels = vec![label("label-1", "Work")];
    app.apply(Action::SelectLabel(Some("label-1".into())), &ctx);
    let (mut again, _root) = restart(app.account().settings.clone());
    assert_eq!(again.chat_filter, ChatFilter::All);
    assert_eq!(again.label_filter.as_deref(), Some("label-1"));

    // The label is deleted elsewhere: the list shows every chat, now
    // and at the next start.
    again.apply_backend_event(Event::Labels(Vec::new()), true);
    assert!(again.label_filter.is_none());
    assert_eq!(again.account().settings.list_filter, None);

    app.apply(Action::SetChatFilter(ChatFilter::All), &ctx);
    assert_eq!(app.account().settings.list_filter, None);
}

#[test]
fn a_label_lists_its_channels_and_leaves_the_archive_alone() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.labels = vec![label("label-1", "Work")];
    let channel = labeled("1@newsletter", 0, &["label-1"]);
    let mut archived = labeled("2@s.whatsapp.net", 0, &["label-1"]);
    archived.archived = true;
    app.chats = vec![channel, archived, labeled("3@s.whatsapp.net", 0, &[])];
    app.apply(Action::ShowArchived(true), &ctx);
    app.apply(Action::SelectLabel(Some("label-1".into())), &ctx);
    assert!(!app.show_archived, "a label chip leaves the archive");
    let listed: Vec<String> = app
        .visible_chats()
        .into_iter()
        .map(|chat| chat.id.clone())
        .collect();
    assert_eq!(listed, ["1@newsletter".to_owned()]);
    app.apply(Action::ShowArchived(true), &ctx);
    assert_eq!(
        app.visible_chats().len(),
        1,
        "the archive lists every archived chat, labelled or not"
    );
}

#[test]
fn a_taken_label_name_is_refused_in_the_app() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.labels = vec![label("label-1", "Work")];
    app.label_name = "work".into();
    app.apply(
        Action::CreateLabel {
            name: " work ".into(),
            color_hex: "#3b82f6".into(),
        },
        &ctx,
    );
    assert_eq!(app.label_name, "work", "the typed name stays to be fixed");
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.kind == ToastKind::Error)
    );
}

#[test]
fn a_label_chip_replaces_the_chip_filter() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.labels = vec![label("label-1", "Work")];
    app.chat_filter = ChatFilter::Unread;
    app.apply(Action::SelectLabel(Some("label-1".into())), &ctx);
    assert_eq!(app.label_filter.as_deref(), Some("label-1"));
    assert_eq!(
        app.chat_filter,
        ChatFilter::All,
        "a label replaces what the chips were filtering"
    );
}

#[test]
fn a_label_counts_its_unread_chats() {
    let mut app = app();
    app.labels = vec![label("label-1", "Work")];
    let mut archived = labeled("3@s.whatsapp.net", 5, &["label-1"]);
    archived.archived = true;
    let mut locked = labeled("5@s.whatsapp.net", 4, &["label-1"]);
    locked.locked = true;
    app.chats = vec![
        labeled("1@s.whatsapp.net", 3, &["label-1"]),
        labeled("2@s.whatsapp.net", 2, &["label-1", "label-2"]),
        labeled("4@s.whatsapp.net", 7, &[]),
        labeled("6@s.whatsapp.net", 0, &["label-1"]),
        archived,
        locked,
    ];
    assert_eq!(
        app.label_unread("label-1"),
        2,
        "unread chats, as the other chips count; archived and locked ones stay out"
    );
    assert!(app.chat_wears(&app.chats[1], "label-2"));
    assert!(!app.chat_wears(&app.chats[2], "label-1"));
}

#[test]
fn the_list_shows_only_the_chosen_label() {
    let mut app = app();
    app.labels = vec![label("label-1", "Work")];
    app.chats = vec![
        labeled("1@s.whatsapp.net", 0, &["label-1"]),
        labeled("2@s.whatsapp.net", 0, &[]),
    ];
    app.label_filter = Some("label-1".into());
    let listed: Vec<String> = app
        .visible_chats()
        .into_iter()
        .map(|chat| chat.id.clone())
        .collect();
    assert_eq!(listed, vec!["1@s.whatsapp.net".to_owned()]);
    app.label_filter = None;
    assert_eq!(
        app.visible_chats().len(),
        2,
        "without a label every chat shows"
    );
}

#[test]
fn a_gone_label_leaves_the_list_showing_all_chats() {
    let root = std::env::temp_dir().join(format!("whatsappbro-labels-{}", std::process::id()));
    let (mut app, events) = App::headless(AppDirs::under(&root), Settings::default());
    let ctx = egui::Context::default();
    app.labels = vec![label("label-1", "Work"), label("label-2", "Home")];
    app.label_filter = Some("label-2".into());
    app.label_editing = Some(("label-2".into(), "Hous".into()));
    events
        .send(Event::Labels(vec![label("label-1", "Work")]))
        .unwrap();
    app.background_frame(&ctx);
    assert!(
        app.label_filter.is_none(),
        "the list falls back to showing every chat"
    );
    assert!(
        app.label_editing.is_none(),
        "the editor let go of the label"
    );
}

#[test]
fn follow_system_retains_the_os_theme_between_platform_events() {
    let mut app = app();
    app.settings.theme = ThemeChoice::System;
    let ctx = egui::Context::default();
    let mut input = egui::RawInput::default();
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        input.system_theme = Some(theme);
        // Native input preserves the OS preference when taking each frame.
        for _ in 0..2 {
            let mut output = ctx.run_ui(input.take(), |_| app.apply_theme(&ctx));
            output.textures_delta.clear();
            assert_eq!(app.palette.dark, theme == egui::Theme::Dark);
            assert_eq!(ctx.theme(), theme);
        }
    }
}

#[test]
fn tray_clicks_show_hide_and_quit() {
    use fastframe_tray::Event;
    assert!(matches!(
        super::tray_action(Event::Show, false),
        Some(Action::ShowWindow)
    ));
    for event in [Event::Toggle, Event::Menu(super::TRAY_SHOW)] {
        assert!(matches!(
            super::tray_action(event, true),
            Some(Action::ShowWindow)
        ));
        assert!(matches!(
            super::tray_action(event, false),
            Some(Action::HideWindow)
        ));
    }
    assert!(matches!(
        super::tray_action(Event::Menu(super::TRAY_QUIT), false),
        Some(Action::Quit)
    ));
    assert!(super::tray_action(Event::Menu("other"), false).is_none());
    assert!(matches!(
        super::tray_action(Event::Menu(super::TRAY_LOCK), false),
        Some(Action::LockApp)
    ));
    for lockable in [false, true] {
        assert_eq!(
            super::tray_config(lockable).menu,
            [
                fastframe_tray::MenuItem::action(super::TRAY_SHOW, "Show or hide WhatsappBro"),
                fastframe_tray::MenuItem::action(super::TRAY_LOCK, "Lock WhatsappBro")
                    .visible(lockable),
                fastframe_tray::MenuItem::Separator,
                fastframe_tray::MenuItem::action(super::TRAY_QUIT, "Quit"),
            ]
        );
    }
}

/// The tray offers "Lock WhatsappBro" as soon as a password is set and stops
/// as soon as it is removed, not at the next start.
#[test]
fn the_tray_offers_the_lock_while_a_password_is_set() {
    let mut app = app();
    assert!(!app.tray_lockable);
    app.settings.app_lock_hash = Some(crate::app_lock::verifier("secret"));
    app.handle_tray();
    assert!(app.tray_lockable);
    app.settings.app_lock_hash = None;
    app.handle_tray();
    assert!(!app.tray_lockable);
}

#[test]
fn custom_theme_cache_survives_a_missing_file_and_follows_system_updates() {
    use crate::theme::{Catalog, CustomTheme};
    let mut app = app();
    let ctx = egui::Context::default();
    let mut first = CustomTheme {
        filename: "mine.json".into(),
        palette: Palette::dark(),
    };
    first.palette.accent = egui::Color32::RED;
    app.custom_themes = Catalog::preview(vec![first.clone()], false);
    app.apply(Action::SetCustomTheme(first.filename.clone()), &ctx);
    assert_eq!(app.palette.accent, egui::Color32::RED);
    // Cached selection remains usable while the file is temporarily missing.
    app.custom_themes = Catalog::default();
    app.settings =
        serde_json::from_str(&serde_json::to_string(&app.settings).unwrap()).unwrap();
    app.apply_theme(&ctx);
    assert_eq!(app.palette, first.palette);
    app.apply(Action::SetTheme(ThemeChoice::System), &ctx);
    assert!(app.settings.custom_theme.is_none());
    let mut system = first;
    system.filename = "omarchy.json".into();
    system.palette.accent = egui::Color32::GREEN;
    app.custom_themes = Catalog::preview(vec![system.clone()], true);
    app.cache_custom_themes();
    assert_eq!(app.settings.system_theme_cache.as_ref(), Some(&system));
    app.apply_theme(&ctx);
    assert_eq!(app.palette.accent, egui::Color32::GREEN);
    app.apply(Action::SetTheme(ThemeChoice::Light), &ctx);
    assert_eq!(app.palette, Palette::light());
}

/// winit reports no system theme on Linux, so "Follow system" takes the
/// desktop portal's preference, and a fixed choice ignores it.
#[cfg(target_os = "linux")]
#[test]
fn follow_system_uses_the_desktops_preference_on_linux() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.settings.theme = ThemeChoice::System;
    assert!(app.settings.cached_palette().is_none());
    app.system_appearance = Some(crate::appearance::SystemAppearance::fixed(false));
    app.apply_theme(&ctx);
    assert_eq!(ctx.theme(), egui::Theme::Light);
    assert_eq!(app.palette, Palette::light());

    app.system_appearance = Some(crate::appearance::SystemAppearance::fixed(true));
    app.apply_theme(&ctx);
    assert_eq!(ctx.theme(), egui::Theme::Dark);
    assert_eq!(app.palette, Palette::dark());

    app.settings.theme = ThemeChoice::Light;
    app.apply_theme(&ctx);
    assert_eq!(ctx.theme(), egui::Theme::Light, "a chosen theme wins");
    assert_eq!(app.palette, Palette::light());
}

/// A change of colours keeps the old palette while the window's picture
/// of it is on its way, and applies the new one once it arrives or after
/// a short wait without it. The window's first palette is not revealed.
#[test]
fn a_theme_change_holds_the_old_colours_until_its_reveal_can_start() {
    let mut app = app();
    app.reveal_theme_changes = true;
    app.settings.theme = ThemeChoice::Dark;
    app.settings.custom_theme = None;
    let ctx = egui::Context::default();
    let at = |app: &mut App, time: f64| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |ui| app.apply_theme(ui.ctx()),
        );
        output.textures_delta.clear();
    };
    at(&mut app, 0.0);
    assert_eq!(
        app.palette,
        Palette::dark(),
        "the first palette applies at once"
    );

    app.settings.theme = ThemeChoice::Light;
    at(&mut app, 1.0);
    assert_eq!(
        app.palette,
        Palette::dark(),
        "held for the window's picture"
    );
    at(&mut app, 1.1);
    assert_eq!(app.palette, Palette::dark());
    at(&mut app, 1.5);
    assert_eq!(
        app.palette,
        Palette::light(),
        "no picture came: applied anyway"
    );
}

#[test]
fn automatic_updates_require_opt_in_and_explicit_restart() {
    use crate::updates::{DownloadState, Installation, Kind, Prepared};
    let mut app = app();
    let ctx = egui::Context::default();
    app.update = Some(crate::updates::Release {
        version: "99.0.0".into(),
        url: "https://github.com/arias028/whatsappbro/releases/latest".into(),
        published_at: None,
    });
    app.update_support = Some(Err("Use your package manager".into()));
    app.settings.download_updates_automatically = true;
    app.maybe_download_update();
    assert!(matches!(app.update_download, DownloadState::Idle));
    let installation = Installation {
        executable: PathBuf::from("/fixture/whatsappbro"),
        kind: Kind::Portable,
    };
    app.update_support = Some(Ok(installation.clone()));
    app.settings.download_updates_automatically = false;
    app.maybe_download_update();
    assert!(matches!(app.update_download, DownloadState::Idle));
    app.settings.download_updates_automatically = true;
    app.maybe_download_update();
    assert!(matches!(
        app.update_download,
        DownloadState::Downloading { .. }
    ));
    app.update_download =
        DownloadState::Ready(Box::new(Prepared::sample(installation, "99.0.0")));
    app.maybe_download_update();
    assert!(matches!(app.update_download, DownloadState::Ready(_)));
    assert!(!app.quit_requested);
    app.apply(Action::InstallUpdate, &ctx);
    assert!(matches!(app.update_download, DownloadState::Installing));
    assert!(!app.quit_requested, "wait for the helper before closing");
}

#[test]
fn github_update_opens_popup_automatically_once_per_version() {
    let mut app = app();
    let ctx = egui::Context::default();
    let release = crate::updates::Release {
        version: "99.0.0".into(),
        url: "https://github.com/arias028/whatsappbro/releases/tag/v99.0.0".into(),
        published_at: None,
    };
    app.update_checking = true;
    app.apply_backend_event(
        Event::UpdateChecked {
            result: Ok(Some(release.clone())),
            manual: false,
        },
        true,
    );
    assert!(!app.update_checking);
    assert_eq!(app.update.as_ref(), Some(&release));
    assert!(app.show_update, "a newly discovered release opens the update popup");
    assert!(app.update_inspecting, "opening the popup inspects installation support");

    app.apply(Action::CloseUpdate, &ctx);
    assert!(!app.show_update);

    // A later automatic check for the same version must not re-open the closed popup.
    app.apply_backend_event(
        Event::UpdateChecked {
            result: Ok(Some(release.clone())),
            manual: false,
        },
        true,
    );
    assert!(!app.show_update);

    // A manual check for the same version re-opens the popup on demand.
    app.apply_backend_event(
        Event::UpdateChecked {
            result: Ok(Some(release)),
            manual: true,
        },
        true,
    );
    assert!(app.show_update);
}

#[test]
fn manual_update_check_reports_up_to_date_and_errors() {
    let mut app = app();
    app.update_checking = true;
    app.apply_backend_event(
        Event::UpdateChecked {
            result: Ok(None),
            manual: false,
        },
        true,
    );
    assert!(!app.update_checking);
    assert!(!app.show_update);
    assert!(app.toasts.is_empty(), "automatic up-to-date check stays silent");

    app.apply_backend_event(
        Event::UpdateChecked {
            result: Ok(None),
            manual: true,
        },
        true,
    );
    assert_eq!(app.toasts.len(), 1);
    assert_eq!(app.toasts[0].kind, ToastKind::Info);

    app.toasts.clear();
    app.apply_backend_event(
        Event::UpdateChecked {
            result: Err("network offline".into()),
            manual: false,
        },
        true,
    );
    assert!(app.toasts.is_empty(), "automatic check failure stays silent");

    app.apply_backend_event(
        Event::UpdateChecked {
            result: Err("network offline".into()),
            manual: true,
        },
        true,
    );
    assert_eq!(app.toasts.len(), 1);
    assert_eq!(app.toasts[0].kind, ToastKind::Error);
}

#[test]
fn a_closed_window_does_not_read_new_messages_in_the_last_chat() {
    let mut app = app();
    let mut chat = Chat::new("peer@s.whatsapp.net".into(), "Peer".into());
    app.open_chat = Some(chat.id.clone());
    app.window_focused = true;
    app.window_gone();
    assert!(!app.window_focused);
    chat.unread = 2;
    app.handle_chat_updated(chat.clone(), true);
    assert_eq!(app.chat(&chat.id).unwrap().unread, 2);
    // Focus left over from a window callback is insufficient while hidden.
    app.window_focused = true;
    app.handle_chat_updated(chat.clone(), true);
    assert_eq!(app.chat(&chat.id).unwrap().unread, 2);
    app.window_hidden = false;
    app.handle_chat_updated(chat.clone(), true);
    assert_eq!(app.chat(&chat.id).unwrap().unread, 0);
}

#[test]
fn losing_focus_takes_effect_before_processing_an_incoming_chat_update() {
    let root = std::env::temp_dir().join("whatsappbro-focus-test");
    let (mut app, events) = App::headless(AppDirs::under(&root), Settings::default());
    let mut chat = Chat::new("peer@s.whatsapp.net".into(), "Peer".into());
    chat.unread = 1;
    app.open_chat = Some(chat.id.clone());
    app.window_focused = true;
    events
        .send(Event::ChatUpdated(Box::new(chat.clone())))
        .unwrap();
    let ctx = egui::Context::default();
    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .focused = Some(false);
    let mut output = ctx.run_ui(input, |ui| app.background_frame(ui.ctx()));
    output.textures_delta.clear();
    assert_eq!(app.chat(&chat.id).unwrap().unread, 1);
}

#[test]
fn message_info_follows_a_group_messages_receipts_only_while_open() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let group = "123-456@g.us";
    let watches = |commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>| {
        std::iter::from_fn(|| commands.try_recv().ok())
            .filter_map(|command| match command {
                Command::WatchReceipts(watch) => Some(watch),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let receipts = |message: &str| crate::model::MessageReceipts {
        chat: group.into(),
        message: message.into(),
        recipients: Vec::new(),
    };
    app.apply(
        Action::ShowDialog(Dialog::MessageInfo {
            chat: group.into(),
            message: "m".into(),
        }),
        &ctx,
    );
    app.follow_receipts();
    app.follow_receipts();
    assert_eq!(
        watches(&mut commands),
        [Some((group.to_owned(), "m".to_owned()))]
    );
    // Receipts for another message, from a dialog opened earlier, are stale.
    events.send(Event::Receipts(receipts("other"))).unwrap();
    app.handle_events();
    assert!(app.message_receipts.is_none());
    events.send(Event::Receipts(receipts("m"))).unwrap();
    app.handle_events();
    assert_eq!(app.message_receipts, Some(receipts("m")));
    app.apply(Action::CloseDialog, &ctx);
    app.follow_receipts();
    assert_eq!(watches(&mut commands), [None]);
    assert!(app.message_receipts.is_none());
    // A direct message's times are on its row: nothing to follow.
    app.apply(
        Action::ShowDialog(Dialog::MessageInfo {
            chat: "1@s.whatsapp.net".into(),
            message: "m".into(),
        }),
        &ctx,
    );
    app.follow_receipts();
    assert!(watches(&mut commands).is_empty());
}

#[test]
fn drafts_come_back_after_a_restart_and_leave_with_the_account() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let (open, other) = ("1@s.whatsapp.net", "2@s.whatsapp.net");
    app.open_chat = Some(open.into());
    events
        .send(Event::Drafts(vec![
            (open.into(), "half a reply".into()),
            (other.into(), "later".into()),
        ]))
        .unwrap();
    app.handle_events();
    assert_eq!(app.composer, "half a reply", "the reopened chat shows it");
    assert_eq!(app.drafts.get(other).map(String::as_str), Some("later"));
    // Quitting stores what is in the composer.
    app.composer = "half a reply, finished".into();
    app.shutdown();
    let saved: Vec<(String, String)> = std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::SaveDraft { chat, text } => Some((chat, text)),
            _ => None,
        })
        .collect();
    assert_eq!(
        saved,
        [(open.to_owned(), "half a reply, finished".to_owned())]
    );
    // Unlinking forgets every draft.
    events.send(Event::Link(LinkStatus::LoggedOut)).unwrap();
    app.handle_events();
    assert!(app.drafts.is_empty());
    assert!(app.composer.is_empty());
}

#[test]
/// Checks a selected message batch is forwarded in its original conversation order.
fn selected_messages_forward_together_in_chat_order() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.chats = vec![Chat::new(chat.into(), "Ada".into())];
    app.open_chat = Some(chat.into());
    app.conversations.entry(chat.into()).or_default().merge(
        vec![
            message(chat, "first", 1),
            message(chat, "second", 2),
            message(chat, "third", 3),
        ],
        false,
    );
    app.apply(Action::SelectMessage("third".into()), &ctx);
    app.apply(Action::ToggleSelected("first".into()), &ctx);
    assert_eq!(
        app.selection,
        Some((chat.into(), vec!["first".into(), "third".into()]))
    );
    app.chats
        .push(Chat::new("2@s.whatsapp.net".into(), "Grace".into()));
    app.apply(
        Action::ShowDialog(Dialog::Forward {
            chat: chat.into(),
            messages: vec!["first".into(), "third".into()],
        }),
        &ctx,
    );
    app.apply(
        Action::ToggleForwardRecipient("2@s.whatsapp.net".into()),
        &ctx,
    );
    app.apply(Action::ReviewForward, &ctx);
    app.apply(Action::ConfirmForward, &ctx);
    let forwarded: Vec<String> = std::iter::from_fn(|| commands.try_recv().ok())
        .flat_map(|command| match command {
            Command::Forward { messages, .. } => messages,
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(forwarded, ["first", "third"]);
    assert!(app.selection.is_none());
    // Shift-click selects everything between the last click and this one,
    // skipping what cannot be forwarded.
    let mut deleted = message(chat, "gone", 4);
    deleted.content = Content::Revoked;
    app.conversations
        .get_mut(chat)
        .unwrap()
        .merge(vec![deleted, message(chat, "fifth", 5)], false);
    app.apply(Action::SelectMessage("second".into()), &ctx);
    app.apply(Action::SelectRange("fifth".into()), &ctx);
    assert_eq!(
        app.selection.as_ref().map(|(_, ids)| ids.clone()),
        Some(vec!["second".into(), "third".into(), "fifth".into()])
    );
    app.apply(Action::CancelSelection, &ctx);
    // Unselecting the last message keeps selecting, as WhatsApp Web
    // does, and the chat menu opens a selection with nothing in it.
    app.apply(Action::SelectMessage("second".into()), &ctx);
    app.apply(Action::ToggleSelected("second".into()), &ctx);
    assert_eq!(app.selection, Some((chat.into(), Vec::new())));
    app.apply(Action::CancelSelection, &ctx);
    app.apply(Action::StartSelection, &ctx);
    assert_eq!(app.selection, Some((chat.into(), Vec::new())));
    app.apply(Action::ToggleSelected("fifth".into()), &ctx);
    assert_eq!(app.selection, Some((chat.into(), vec!["fifth".into()])));
    // Choosing it again keeps what is ticked, and a deleted message
    // cannot be ticked.
    app.apply(Action::StartSelection, &ctx);
    app.apply(Action::ToggleSelected("gone".into()), &ctx);
    assert_eq!(app.selection, Some((chat.into(), vec!["fifth".into()])));
}

#[test]
fn selection_drops_messages_that_become_ineligible() {
    let mut app = app();
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.conversations.entry(chat.into()).or_default().merge(
        vec![message(chat, "first", 1), message(chat, "second", 2)],
        false,
    );
    app.apply(Action::SelectMessage("first".into()), &ctx);
    app.apply(
        Action::SweepMessages {
            anchor: "first".into(),
            to: "second".into(),
        },
        &ctx,
    );
    let mut revoked = message(chat, "first", 1);
    revoked.content = Content::Revoked;
    events
        .send(Event::MessageUpdated(Box::new(revoked)))
        .unwrap();
    app.handle_events();
    assert_eq!(app.selection, Some((chat.into(), vec!["second".into()])));
    assert_eq!(app.selection_anchor.as_deref(), Some("second"));
    assert!(app.sweep.as_ref().unwrap().base.is_empty());
    app.apply(
        Action::SweepMessages {
            anchor: "first".into(),
            to: "second".into(),
        },
        &ctx,
    );
    assert_eq!(app.selection, Some((chat.into(), vec!["second".into()])));

    app.apply(
        Action::DeleteForEveryone {
            chat: chat.into(),
            id: "second".into(),
        },
        &ctx,
    );
    assert_eq!(app.selection, Some((chat.into(), Vec::new())));

    // Delete for me keeps the row until the deletion is accepted, then
    // drops it from the selection along with the message.
    app.conversations
        .get_mut(chat)
        .unwrap()
        .merge(vec![message(chat, "kept", 3)], false);
    app.apply(Action::SelectMessage("kept".into()), &ctx);
    events
        .send(Event::MessageDeleted {
            chat: chat.to_owned(),
            id: "kept".into(),
        })
        .unwrap();
    app.handle_events();
    assert_eq!(app.selection, Some((chat.into(), Vec::new())));
    assert!(app.conversations[chat].message("kept").is_none());
}

#[test]
fn selection_rejects_messages_that_cannot_be_forwarded() {
    let mut app = app();
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    let blocked = [
        Content::Revoked,
        Content::PhoneOnly {
            view_once: true,
            live_location: false,
            once: None,
        },
        Content::Unsupported {
            what: "Test".into(),
        },
        Content::Poll {
            question: "Lunch?".into(),
            options: vec!["Yes".into(), "No".into()],
            state: Default::default(),
        },
        Content::Interactive {
            text: "Choose an option".into(),
            card: None,
        },
    ];
    let mut messages = vec![message(chat, "first", 1)];
    for (index, content) in blocked.into_iter().enumerate() {
        let mut row = message(chat, &format!("blocked-{index}"), index as i64 + 2);
        row.content = content;
        messages.push(row);
    }
    messages.push(message(chat, "last", 10));
    app.conversations
        .entry(chat.into())
        .or_default()
        .merge(messages, false);
    for id in (0..5)
        .map(|index| format!("blocked-{index}"))
        .chain(std::iter::once("missing".into()))
    {
        app.apply(Action::SelectMessage(id.clone()), &ctx);
        assert!(app.selection.is_none(), "{id} cannot start a selection");
        assert!(app.selection_anchor.is_none());
        app.apply(Action::SelectMessage("first".into()), &ctx);
        app.apply(Action::SelectMessage(id.clone()), &ctx);
        app.apply(Action::ToggleSelected(id.clone()), &ctx);
        assert_eq!(
            app.selection,
            Some((chat.into(), vec!["first".into()])),
            "{id} cannot replace or join a selection"
        );
        assert_eq!(app.selection_anchor.as_deref(), Some("first"));
        app.apply(Action::CancelSelection, &ctx);
        app.selection_anchor = None;
    }
    app.apply(Action::SelectMessage("first".into()), &ctx);
    app.apply(Action::SelectRange("last".into()), &ctx);
    assert_eq!(
        app.selection,
        Some((chat.into(), vec!["first".into(), "last".into()]))
    );
    app.apply(Action::CancelSelection, &ctx);
    app.apply(
        Action::SweepMessages {
            anchor: "first".into(),
            to: "last".into(),
        },
        &ctx,
    );
    assert_eq!(
        app.selection,
        Some((chat.into(), vec!["first".into(), "last".into()]))
    );
}

/// #246: a sweep adds its range to what was selected when it began, in
/// the chat's order, and shrinks again when dragged back.
#[test]
fn a_sweep_adds_its_range_to_the_selection_it_began_from() {
    let mut app = app();
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.chats = vec![Chat::new(chat.into(), "Ada".into())];
    app.open_chat = Some(chat.into());
    let mut gone = message(chat, "gone", 3);
    gone.content = Content::Revoked;
    app.conversations.entry(chat.into()).or_default().merge(
        vec![
            message(chat, "first", 1),
            message(chat, "second", 2),
            gone,
            message(chat, "fourth", 4),
            message(chat, "fifth", 5),
        ],
        false,
    );
    let selected = |app: &App| app.selection.as_ref().map(|(_, ids)| ids.clone());
    let sweep = |app: &mut App, to: &str| {
        app.apply(
            Action::SweepMessages {
                anchor: "fifth".into(),
                to: to.into(),
            },
            &ctx,
        );
    };
    // Outside a selection, a sweep starts one.
    sweep(&mut app, "fifth");
    assert_eq!(selected(&app), Some(vec!["fifth".into()]));
    sweep(&mut app, "second");
    assert_eq!(
        selected(&app),
        Some(vec!["second".into(), "fourth".into(), "fifth".into()]),
        "what cannot be forwarded stays out"
    );
    sweep(&mut app, "fourth");
    assert_eq!(selected(&app), Some(vec!["fourth".into(), "fifth".into()]));
    app.apply(Action::EndSweep, &ctx);
    assert!(app.sweep.is_none());
    // A new sweep keeps what was selected before it.
    app.apply(Action::ToggleSelected("first".into()), &ctx);
    app.apply(
        Action::SweepMessages {
            anchor: "second".into(),
            to: "second".into(),
        },
        &ctx,
    );
    assert_eq!(
        selected(&app),
        Some(vec![
            "first".into(),
            "second".into(),
            "fourth".into(),
            "fifth".into()
        ])
    );
    // Escape ends both.
    app.apply(Action::CancelSelection, &ctx);
    assert!(app.selection.is_none() && app.sweep.is_none());
}

#[test]
fn mentions_and_other_messages_keep_their_own_notification_sound() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.apply(
        Action::SetNotificationSound {
            mention: true,
            sound: NotificationSound::None,
        },
        &ctx,
    );
    assert_eq!(app.settings.mention_sound, NotificationSound::None);
    assert_eq!(app.settings.message_sound, NotificationSound::Receive);
}
