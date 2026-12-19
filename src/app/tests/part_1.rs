use super::*;


/// Real keyboard undo cannot restore a previous chat/account's text
/// through the production composer, even with a stored checkpoint.
#[test]
fn editor_undo_cannot_restore_text_from_another_chat_or_account() {
    for switch_account in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _) = two_accounts(directory.path());
        for account in &mut app.accounts {
            account
                .chats
                .push(Chat::new("source@s.whatsapp.net".into(), "Source".into()));
            account
                .chats
                .push(Chat::new("target@s.whatsapp.net".into(), "Target".into()));
        }
        let ctx = egui::Context::default();
        let marker = "Synthetic source account draft";
        app.open_chat("source@s.whatsapp.net".into());
        composer_undo_boundary_frame(&mut app, &ctx, 0.0, vec![]);
        composer_undo_boundary_frame(
            &mut app,
            &ctx,
            0.1,
            vec![egui::Event::Text(marker.into())],
        );
        // egui's default stable_time is 1 second. No sleeping is needed.
        composer_undo_boundary_frame(&mut app, &ctx, 1.2, vec![]);
        assert_eq!(app.composer, marker);
        if switch_account {
            let second = app.accounts[1].id.clone();
            app.switch_account(&second);
            app.open_chat("source@s.whatsapp.net".into());
        } else {
            app.open_chat("target@s.whatsapp.net".into());
        }
        assert!(app.composer.is_empty());
        composer_undo_boundary_frame(&mut app, &ctx, 1.3, vec![composer_undo_key()]);
        assert!(
            !app.composer.contains(marker),
            "Ctrl/Cmd+Z crossed the composer ownership boundary"
        );
    }
}

/// Normal edits within one ownership lifetime keep ordinary undo/redo.
#[test]
fn composer_owner_isolation_preserves_same_chat_undo_and_redo() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.chats
        .push(Chat::new("source@s.whatsapp.net".into(), "Source".into()));
    app.open_chat("source@s.whatsapp.net".into());
    composer_undo_boundary_frame(&mut app, &ctx, 0.0, vec![]);
    composer_undo_boundary_frame(&mut app, &ctx, 0.1, vec![egui::Event::Text("alpha".into())]);
    composer_undo_boundary_frame(&mut app, &ctx, 1.2, vec![]);
    composer_undo_boundary_frame(&mut app, &ctx, 1.3, vec![egui::Event::Text(" beta".into())]);
    composer_undo_boundary_frame(&mut app, &ctx, 1.4, vec![composer_undo_key()]);
    assert_eq!(app.composer, "alpha");
    let mut redo = composer_undo_key();
    if let egui::Event::Key { modifiers, .. } = &mut redo {
        modifiers.shift = true;
    }
    composer_undo_boundary_frame(&mut app, &ctx, 1.5, vec![redo]);
    assert_eq!(app.composer, "alpha beta");
}

/// Reusing exactly the same ids cannot revive history from a composer
/// closed or unlinked between frames.
#[test]
fn composer_undo_resets_on_close_reopen_and_logout_with_reused_ids() {
    for logout in [false, true] {
        let mut app = app();
        let ctx = egui::Context::default();
        let chat = "source@s.whatsapp.net";
        let marker = "Synthetic previous lifetime";
        app.chats.push(Chat::new(chat.into(), "Source".into()));
        app.open_chat(chat.into());
        composer_undo_boundary_frame(&mut app, &ctx, 0.0, vec![]);
        composer_undo_boundary_frame(
            &mut app,
            &ctx,
            0.1,
            vec![egui::Event::Text(marker.into())],
        );
        composer_undo_boundary_frame(&mut app, &ctx, 1.2, vec![]);
        if logout {
            app.handle_link(LinkStatus::LoggedOut, true);
            app.handle_link(LinkStatus::Connected, true);
            app.chats.push(Chat::new(chat.into(), "New session".into()));
            app.open_chat(chat.into());
            composer_undo_boundary_frame(
                &mut app,
                &ctx,
                1.3,
                vec![egui::Event::Text("Fresh draft".into())],
            );
            composer_undo_boundary_frame(&mut app, &ctx, 1.4, vec![composer_undo_key()]);
            assert!(
                !app.composer.contains(marker),
                "a new session restored old editor history"
            );
        } else {
            app.apply(Action::CloseChat, &ctx);
            app.open_chat(chat.into());
            assert_eq!(app.composer, marker);
            composer_undo_boundary_frame(&mut app, &ctx, 1.3, vec![composer_undo_key()]);
            assert_eq!(
                app.composer, marker,
                "closing/reopening starts fresh editor history"
            );
        }
    }
}

/// Editing owns a distinct history from another message and the draft.
#[test]
fn composer_undo_cannot_cross_edit_targets_or_return_to_draft() {
    let mut app = app();
    let ctx = egui::Context::default();
    let chat = "source@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Source".into()));
    let mut first = message(chat, "first", crate::util::now());
    first.from_me = true;
    first.content = Content::text("First edit target");
    let mut second = message(chat, "second", crate::util::now());
    second.from_me = true;
    second.content = Content::text("Second edit target");
    app.conversations.insert(
        chat.into(),
        Conversation {
            messages: vec![first, second],
            requested: true,
            ..Default::default()
        },
    );
    app.open_chat(chat.into());
    composer_undo_boundary_frame(&mut app, &ctx, 0.0, vec![]);
    app.apply(Action::Edit("first".into()), &ctx);
    composer_undo_boundary_frame(&mut app, &ctx, 0.1, vec![]);
    composer_undo_boundary_frame(&mut app, &ctx, 1.2, vec![]);
    assert_eq!(app.composer, "First edit target");
    app.apply(Action::Edit("second".into()), &ctx);
    composer_undo_boundary_frame(&mut app, &ctx, 1.3, vec![composer_undo_key()]);
    assert_eq!(app.composer, "Second edit target");
    app.apply(Action::CancelEdit, &ctx);
    composer_undo_boundary_frame(&mut app, &ctx, 1.4, vec![composer_undo_key()]);
    assert!(
        app.composer.is_empty(),
        "draft undo cannot restore either edited message"
    );
}

/// Events for an account off screen cannot discard the active editor's
/// normal undo checkpoints, including removal that changes the roster.
#[test]
fn hidden_account_logout_and_removal_preserve_active_composer_undo() {
    for remove in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _) = two_accounts(directory.path());
        let ctx = egui::Context::default();
        let chat = "source@s.whatsapp.net";
        app.chats.push(Chat::new(chat.into(), "Source".into()));
        app.open_chat(chat.into());
        let (backend, events) = Backend::detached();
        app.accounts[1].backend = backend;
        composer_undo_boundary_frame(&mut app, &ctx, 0.0, vec![]);
        composer_undo_boundary_frame(
            &mut app,
            &ctx,
            0.1,
            vec![egui::Event::Text("alpha".into())],
        );
        composer_undo_boundary_frame(&mut app, &ctx, 1.2, vec![]);
        composer_undo_boundary_frame(
            &mut app,
            &ctx,
            1.3,
            vec![egui::Event::Text(" beta".into())],
        );
        events
            .send(if remove {
                Event::AccountRemoved
            } else {
                Event::Link(LinkStatus::LoggedOut)
            })
            .unwrap();
        app.handle_events();
        composer_undo_boundary_frame(&mut app, &ctx, 1.4, vec![composer_undo_key()]);
        assert_eq!(
            app.composer, "alpha",
            "hidden account event erased active undo"
        );
    }
}

#[test]
fn toasts_errors_and_connection_changes_are_announced() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _events) = App::headless(AppDirs::under(root.path()), Settings::default());
    app.toast("Copied");
    app.toast_error("Could not send");
    let ctx = egui::Context::default();
    app.announcer.show(&ctx, true);
    // Errors are read first.
    assert_eq!(app.announcer.spoken()[0], "Could not send. Copied");

    app.link = LinkStatus::Connected;
    app.handle_link(
        LinkStatus::Disconnected {
            reason: "fixture".into(),
        },
        true,
    );
    app.announcer.show(&ctx, true);
    assert!(app.announcer.spoken().contains(&"Connection lost"));
    app.handle_link(LinkStatus::Connected, true);
    app.announcer.show(&ctx, true);
    assert!(
        app.announcer
            .spoken()
            .iter()
            .any(|text| text.starts_with("Back online"))
    );
}

#[test]
fn connecting_is_announced_once_per_offline_episode() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _events) = App::headless(AppDirs::under(root.path()), Settings::default());
    let ctx = egui::Context::default();
    let mut spoken = Vec::new();
    app.link = LinkStatus::Connected;
    for status in [
        LinkStatus::Disconnected {
            reason: "fixture".into(),
        },
        LinkStatus::Connecting,
        LinkStatus::Disconnected {
            reason: "fixture".into(),
        },
        LinkStatus::Connecting,
        LinkStatus::Connected,
    ] {
        let before: Vec<String> = app.announcer.spoken().map(String::from).into();
        app.handle_link(status, true);
        app.announcer.show(&ctx, true);
        // A slot that changed this frame holds what was just spoken.
        for (old, new) in before.iter().zip(app.announcer.spoken()) {
            if old != new {
                spoken.push(new.trim_end_matches('\u{200B}').to_string());
            }
        }
    }
    assert_eq!(spoken.iter().filter(|t| *t == "Connection lost").count(), 1);
    assert_eq!(spoken.iter().filter(|t| *t == "Connecting").count(), 1);
    assert!(spoken.last().unwrap().starts_with("Back online"));
}

#[test]
fn startup_connection_is_not_announced() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _events) = App::headless(AppDirs::under(root.path()), Settings::default());
    app.handle_link(LinkStatus::Connecting, true);
    app.handle_link(LinkStatus::Connected, true);
    app.announcer.show(&egui::Context::default(), true);
    assert_eq!(app.announcer.spoken(), ["", ""]);
}

#[test]
fn gif_pages_append_retry_and_ignore_overtaken_searches() {
    let mut app = app();
    let ctx = egui::Context::default();
    let gif = |id: &str| Gif {
        id: id.into(),
        still: None,
        animated: None,
        animated_source: None,
        mp4: "https://example.test/gif.mp4".into(),
        width: 100,
        height: 100,
    };
    let page = |request, offset, ids: &[&str], next_offset| Event::Gifs {
        query: "cats".into(),
        request,
        offset,
        results: Ok(crate::model::GifPage {
            gifs: ids.iter().map(|id| gif(id)).collect(),
            next_offset,
        }),
    };
    app.apply(Action::SearchGifs("cats".into()), &ctx);
    let first = app.gif_request;
    app.apply(Action::SearchGifs("cats".into()), &ctx);
    let current = app.gif_request;
    app.apply_backend_event(page(first, 0, &["stale"], None), true);
    assert!(app.gif_pending);
    assert!(app.gif_results.is_empty());
    app.apply_backend_event(page(current, 0, &["one", "two"], Some(24)), true);
    app.apply(Action::MoreGifs, &ctx);
    let more = app.gif_request;
    app.apply(Action::MoreGifs, &ctx);
    assert_eq!(app.gif_request, more, "one page request at a time");
    app.apply_backend_event(
        Event::Gifs {
            query: "cats".into(),
            offset: 24,
            request: more,
            results: Err(GifError {
                message: "offline".into(),
                bad_key: false,
            }),
        },
        true,
    );
    assert_eq!(app.gif_results.len(), 2);
    assert_eq!(app.gif_next_offset, Some(24));
    app.gif_requested.insert("one".into());
    app.apply(Action::MoreGifs, &ctx);
    app.apply_backend_event(page(app.gif_request, 24, &["two", "three"], None), true);
    assert!(
        app.gif_requested.contains("one"),
        "a later page keeps the previews already asked for"
    );
    assert_eq!(
        app.gif_results
            .iter()
            .map(|gif| gif.id.as_str())
            .collect::<Vec<_>>(),
        ["one", "two", "three"]
    );
    assert!(!app.gif_pending);
    assert!(app.gif_error.is_none());
    assert!(app.gif_next_offset.is_none());
    app.apply(Action::SearchGifs("cats".into()), &ctx);
    let old_account = app.gif_request;
    app.apply_backend_event(page(old_account, 0, &["old-account"], Some(24)), true);
    app.apply(Action::MoreGifs, &ctx);
    let late = app.gif_request;
    app.clear_account_ui();
    assert!(app.gif_results.is_empty());
    assert!(app.gif_query.is_empty());
    assert!(app.gif_next_offset.is_none());
    assert!(!app.gif_pending);
    app.apply(Action::SearchGifs("cats".into()), &ctx);
    app.apply_backend_event(page(late, 24, &["late-old-account"], None), true);
    assert!(app.gif_pending);
    assert!(app.gif_results.is_empty());
    app.apply_backend_event(page(app.gif_request, 0, &["new-account"], None), true);
    assert_eq!(app.gif_results[0].id, "new-account");
}

/// Markup never closes after a space and is read line by line, so a
/// marker beside a selected space or across a line stays literal.
#[test]
fn composer_formatting_stops_at_edge_spaces_and_wraps_each_line() {
    use crate::model::ComposerFormat::{self, Bold, Italic, Monospace, Strikethrough};
    let format = |text: &str, start, end, format: ComposerFormat| {
        let mut app = app();
        app.open_chat("first".into());
        app.composer = text.into();
        let ctx = egui::Context::default();
        app.format_composer(&ctx, format, start, end);
        let range = egui::TextEdit::load_state(&ctx, egui::Id::new("composer-text"))
            .and_then(|state| state.cursor.char_range())
            .map(|range| {
                let sorted = range.as_sorted_char_range();
                sorted.start.0..sorted.end.0
            });
        (app.composer, range)
    };
    assert_eq!(
        format("say hello there", 3, 10, Bold),
        ("say *hello* there".into(), Some(5..10))
    );
    assert_eq!(
        format("one \n\n  two é\n", 0, 14, Italic),
        ("_one_ \n\n  _two é_\n".into(), Some(1..16))
    );
    assert_eq!(
        format("👋 a\nb 👋", 2, 5, Strikethrough),
        ("👋 ~a~\n~b~ 👋".into(), Some(3..8))
    );
    // A selected run of spaces has nothing to format.
    assert_eq!(format("a  \n b", 1, 5, Bold).0, "a  \n b");
    // Monospace spans lines, as one ``` pair.
    assert_eq!(
        format(" a\nb ", 0, 5, Monospace),
        (" ```a\nb``` ".into(), Some(4..7))
    );
    // The same selections read back with no marker left literal.
    for (text, start, end) in [("say hello there", 3, 10), ("one \n\n  two é", 0, 13)] {
        let (formatted, _) = format(text, start, end, Bold);
        assert_eq!(crate::markup::plain(&formatted, &[]), text);
    }
}

#[test]
fn composer_formatting_wraps_unicode_selection_and_can_be_undone() {
    use crate::model::ComposerFormat;
    for format in [
        ComposerFormat::Bold,
        ComposerFormat::Italic,
        ComposerFormat::Strikethrough,
        ComposerFormat::Monospace,
    ] {
        let mut app = app();
        app.open_chat("first".into());
        app.composer = "Hi 👋 café!".into();
        let ctx = egui::Context::default();
        app.format_composer(&ctx, format, 3, 9);
        let marker = format.marker();
        assert_eq!(app.composer, format!("Hi {marker}👋 café{marker}!"));
        let state = egui::TextEdit::load_state(&ctx, egui::Id::new("composer-text")).unwrap();
        let range = state.cursor.char_range().unwrap();
        assert_eq!(
            range.as_sorted_char_range().start.0..range.as_sorted_char_range().end.0,
            3 + marker.len()..9 + marker.len()
        );
        let mut undo = state.undoer();
        let before = undo.undo(&(range, app.composer.clone())).unwrap().clone();
        assert_eq!(before.1, "Hi 👋 café!");
        assert_eq!(undo.redo(&before).unwrap().1, app.composer);
        let unchanged = app.composer.clone();
        app.format_composer(&ctx, format, 4, 4);
        app.format_composer(&ctx, format, 0, 1000);
        assert_eq!(app.composer, unchanged);
        // A different format after Undo starts a new edit, not a redo branch.
        let mut state =
            egui::TextEdit::load_state(&ctx, egui::Id::new("composer-text")).unwrap();
        let range = state.cursor.char_range().unwrap();
        let mut undo = state.undoer();
        let before = undo.undo(&(range, app.composer.clone())).unwrap().clone();
        app.composer = before.1;
        state.cursor.set_char_range(Some(before.0));
        state.set_undoer(undo);
        egui::TextEdit::store_state(&ctx, egui::Id::new("composer-text"), state);
        app.format_composer(&ctx, ComposerFormat::Italic, 3, 9);
        let state = egui::TextEdit::load_state(&ctx, egui::Id::new("composer-text")).unwrap();
        assert!(
            !state
                .undoer()
                .has_redo(&(state.cursor.char_range().unwrap(), app.composer.clone()))
        );
    }
}

/// While recording, the light, the timer and the waveform ask for a
/// frame every 40 ms, or every step while a screen reader is attached,
/// and the recorder then stops asking for frames of its own.
#[test]
fn recording_progress_steps_while_a_screen_reader_is_attached() {
    let run = |reader: bool| {
        let directory = tempfile::tempdir().unwrap();
        let mut app = App::headless(AppDirs::under(directory.path()), Settings::default()).0;
        let ctx = crate::motion::tests::reading(reader);
        app.waker.attach(&ctx);
        app.recording = Some(Recorder::rehearsal());
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| app.tick_audio(ui.ctx()));
        output.textures_delta.clear();
        let stepped = app.recording.as_ref().is_some_and(Recorder::is_stepped);
        (
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            stepped,
        )
    };
    let predicted = Duration::from_secs_f32(1.0 / 60.0);
    assert_eq!(run(false), (Duration::from_millis(40) - predicted, false));
    assert_eq!(run(true), (crate::motion::STEP - predicted, true));
}

#[test]
fn back_and_forward_walk_between_chats_and_settings() {
    let ctx = egui::Context::default();
    let mut app = app();
    let chat = "15550008888@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    // The first frame fixes the place the window opened on.
    app.apply_actions(&ctx);

    let open = |app: &mut App, action: Action| {
        app.actions.push(action);
        app.apply_actions(&ctx);
    };
    open(&mut app, Action::OpenChat(chat.into()));
    assert_eq!(app.open_chat.as_deref(), Some(chat));
    open(&mut app, Action::Open(Page::Settings));
    assert_eq!(app.page, Page::Settings);
    assert_eq!(app.open_chat.as_deref(), Some(chat));

    app.apply(Action::NavigateBack, &ctx);
    assert_eq!(app.page, Page::Chats, "back leaves Settings");
    assert_eq!(app.open_chat.as_deref(), Some(chat));
    app.apply(Action::NavigateBack, &ctx);
    assert_eq!(app.open_chat, None, "back leaves the chat");

    app.apply(Action::NavigateForward, &ctx);
    assert_eq!(app.open_chat.as_deref(), Some(chat), "forward reopens it");
    app.apply(Action::NavigateForward, &ctx);
    assert_eq!(app.page, Page::Settings);
    assert_eq!(app.open_chat.as_deref(), Some(chat));
}

#[test]
fn a_dialog_is_not_a_place_in_the_history() {
    let ctx = egui::Context::default();
    let mut app = app();
    let chat = "15550007777@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    app.apply_actions(&ctx);

    app.actions.push(Action::OpenChat(chat.into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::ShowDialog(Dialog::NewChat));
    app.apply_actions(&ctx);
    app.actions.push(Action::CloseDialog);
    app.apply_actions(&ctx);

    // The dialog never became a place, so one back step reaches the list.
    app.apply(Action::NavigateBack, &ctx);
    assert_eq!(app.open_chat, None);
    assert_eq!(app.page, Page::Chats);
    assert_eq!(app.dialog, None, "the dialog is not restored");
}

#[test]
fn a_deleted_chat_is_not_reopened_from_the_history() {
    let ctx = egui::Context::default();
    let mut app = app();
    let chat = "15550007777@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    app.apply_actions(&ctx);

    app.actions.push(Action::OpenChat(chat.into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::Open(Page::Settings));
    app.apply_actions(&ctx);

    // The phone deletes the chat while the window is elsewhere.
    app.forget_chat(chat);
    app.apply_actions(&ctx);
    assert_eq!(app.open_chat, None);

    // The step skips the removed chat instead of reopening it.
    app.apply(Action::NavigateBack, &ctx);
    assert_eq!(app.page, Page::Chats);
    assert_eq!(app.open_chat, None);
}

#[test]
fn a_gone_chat_is_never_reopened_from_a_stale_place() {
    let ctx = egui::Context::default();
    let mut app = app();
    let chat = "15550007777@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::OpenChat(chat.into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::Open(Page::Settings));
    app.apply_actions(&ctx);

    // Defence in depth: even when a path clears chats without pruning the
    // history, a place naming a gone chat is not opened.
    app.chats.clear();
    app.open_chat = None;
    app.apply(Action::NavigateBack, &ctx);
    app.apply(Action::NavigateBack, &ctx);
    assert_eq!(app.open_chat, None);
    assert_eq!(app.page, Page::Chats);
}

#[test]
fn a_hidden_accounts_chat_removal_leaves_the_history_alone() {
    let directory = tempfile::tempdir().unwrap();
    let chat = "15550007777@s.whatsapp.net";
    let (mut app, events) = two_accounts_on_settings(directory.path(), chat);
    let ctx = egui::Context::default();

    events
        .send(crate::backend::Event::ChatRemoved { chat: chat.into() })
        .unwrap();
    app.handle_events();

    // The chat is gone from the hidden account only, and chat ids repeat
    // across accounts, so the window's own place still names it.
    app.apply(Action::NavigateBack, &ctx);
    assert_eq!(app.page, Page::Chats);
    assert_eq!(app.open_chat.as_deref(), Some(chat));
}

#[test]
fn a_hidden_accounts_logout_leaves_the_history_alone() {
    let directory = tempfile::tempdir().unwrap();
    let chat = "15550007777@s.whatsapp.net";
    let (mut app, events) = two_accounts_on_settings(directory.path(), chat);
    let ctx = egui::Context::default();

    events
        .send(crate::backend::Event::Link(LinkStatus::LoggedOut))
        .unwrap();
    app.handle_events();

    app.apply(Action::NavigateBack, &ctx);
    assert_eq!(
        app.page,
        Page::Chats,
        "back still leaves the window's own Settings"
    );
    assert_eq!(app.open_chat.as_deref(), Some(chat));
}

#[test]
fn a_gone_chat_keeps_the_forward_history() {
    let ctx = egui::Context::default();
    let mut app = app();
    let gone = "15550007771@s.whatsapp.net";
    let kept = "15550007772@s.whatsapp.net";
    app.chats.push(Chat::new(gone.into(), "Ada".into()));
    app.chats.push(Chat::new(kept.into(), "Grace".into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::OpenChat(gone.into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::OpenChat(kept.into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::Open(Page::Settings));
    app.apply_actions(&ctx);

    // A path that drops a chat without pruning the history, which the
    // guard in `show_location` exists for.
    app.chats.retain(|chat| chat.id != gone);

    app.actions.push(Action::NavigateBack);
    app.apply_actions(&ctx);
    assert_eq!(app.open_chat.as_deref(), Some(kept));
    app.actions.push(Action::NavigateBack);
    app.apply_actions(&ctx);
    assert_eq!(app.open_chat, None, "the gone chat is not reopened");

    // The step that skipped the gone chat must not drop where a forward
    // step would go.
    app.actions.push(Action::NavigateForward);
    app.apply_actions(&ctx);
    assert_eq!(app.open_chat.as_deref(), Some(kept));
}

#[test]
fn a_locked_chat_outside_its_folder_does_not_strand_the_history() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.settings.set_chat_lock_code(Some("123456"));
    let locked = "15550007774@s.whatsapp.net";
    let mut chat = Chat::new(locked.into(), "Ada".into());
    chat.locked = true;
    app.chats.push(chat);
    app.apply_actions(&ctx);

    // The reader opens the locked chat from the locked folder, then opens
    // Settings over it.
    app.apply(Action::UnlockLockedFolder("123456".into()), &ctx);
    assert!(app.locked_folder_open());
    app.actions.push(Action::OpenChat(locked.into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::Open(Page::Settings));
    app.apply_actions(&ctx);
    assert_eq!(app.open_chat.as_deref(), Some(locked));

    // Hiding the window closes the folder and drops the code, so the chat
    // can no longer be opened from the history.
    app.window_gone();
    app.apply_actions(&ctx);
    assert_eq!(app.open_chat, None, "the locked chat is hidden again");

    // Back must step past the place it cannot show in one press, and the
    // way forward must survive the step.
    app.actions.push(Action::NavigateBack);
    app.apply_actions(&ctx);
    assert_eq!(app.page, Page::Chats, "one press past the locked place");
    assert_eq!(app.open_chat, None);

    app.actions.push(Action::NavigateForward);
    app.apply_actions(&ctx);
    assert_eq!(app.page, Page::Settings, "forward still reaches Settings");
}

#[test]
fn a_new_place_drops_the_forward_history() {
    let ctx = egui::Context::default();
    let mut app = app();
    let first = "15550009991@s.whatsapp.net";
    let second = "15550009992@s.whatsapp.net";
    app.chats.push(Chat::new(first.into(), "Ada".into()));
    app.chats.push(Chat::new(second.into(), "Grace".into()));
    app.apply_actions(&ctx);

    app.actions.push(Action::OpenChat(first.into()));
    app.apply_actions(&ctx);
    app.apply(Action::NavigateBack, &ctx);
    assert_eq!(app.open_chat, None);

    app.actions.push(Action::OpenChat(second.into()));
    app.apply_actions(&ctx);
    app.apply(Action::NavigateForward, &ctx);
    assert_eq!(
        app.open_chat.as_deref(),
        Some(second),
        "forward no longer reaches the chat the back step left"
    );
}

#[test]
fn the_wheel_steps_through_the_accounts_once_per_turn() {
    assert_eq!(super::cycled(0, 1, 1), None);
    assert_eq!(super::cycled(0, 3, 1), Some(1));
    assert_eq!(super::cycled(2, 3, 1), Some(0));
    assert_eq!(super::cycled(0, 3, -1), Some(2));
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let now = Instant::now();
    let active = app.active;
    app.cycle_account(1, now);
    assert_ne!(app.active, active);
    // The same turn's next event.
    app.cycle_account(1, now + Duration::from_millis(50));
    assert_ne!(app.active, active);
    app.cycle_account(1, now + super::ACCOUNT_WHEEL_REST);
    assert_eq!(app.active, active);
}

#[test]
fn switching_accounts_forgets_the_history() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let ctx = egui::Context::default();
    let chat = "15550003333@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::OpenChat(chat.into()));
    app.apply_actions(&ctx);
    app.apply(Action::SwitchAccount(AccountId::parse("2").unwrap()), &ctx);
    assert_eq!(app.open_chat, None, "the other account has no chat open");
    app.apply(Action::NavigateBack, &ctx);
    assert_eq!(
        app.open_chat, None,
        "the first account's chat is not restored"
    );
}

/// The Calls tab stays open across a switch of account and shows that
/// account's calls; what each account had chosen there stays its own.
#[test]
fn the_calls_tab_follows_a_switch_of_account() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, mut commands) = two_accounts(directory.path());
    let ctx = egui::Context::default();
    app.apply(Action::Open(Page::Calls), &ctx);
    app.apply(
        Action::PickCall {
            chat: "15550003333@s.whatsapp.net".into(),
            message: "call-1".into(),
        },
        &ctx,
    );
    app.apply(Action::ShowNewCall(true), &ctx);
    assert!(app.new_call);
    app.apply(Action::SwitchAccount(AccountId::parse("2").unwrap()), &ctx);
    assert_eq!(app.page, Page::Calls);
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok())
            .any(|command| matches!(command, Command::LoadCallLog)),
        "the second account reads its own calls"
    );
    assert!(!app.new_call && app.picked_call.is_none());
    assert!(app.accounts[0].new_call && app.accounts[0].picked_call.is_some());
    // Coming back to the tab from elsewhere starts at the history.
    app.apply(Action::SwitchAccount(AccountId::parse("1").unwrap()), &ctx);
    app.apply(Action::Open(Page::Chats), &ctx);
    app.apply(Action::Open(Page::Calls), &ctx);
    assert!(!app.new_call);
    assert!(
        app.picked_call.is_none(),
        "a narrow window opens the tab on its history, not the last picked chat"
    );
    assert_eq!(app.page, Page::Calls);
}

#[test]
fn a_back_side_button_press_steps_back_through_a_frame() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.attach(&ctx);
    let chat = "15550007777@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::OpenChat(chat.into()));
    app.apply_actions(&ctx);
    assert_eq!(app.open_chat.as_deref(), Some(chat));

    let press = |app: &mut App, button: egui::PointerButton| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::PointerButton {
                    pos: egui::pos2(20.0, 20.0),
                    button,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        output.textures_delta.clear();
    };
    press(&mut app, egui::PointerButton::Extra1);
    assert_eq!(app.open_chat, None, "the back button closed the chat");
    press(&mut app, egui::PointerButton::Extra2);
    assert_eq!(
        app.open_chat.as_deref(),
        Some(chat),
        "the forward button reopened it"
    );
}

/// A cropped picture keeps its original while it waits in another account's draft.
#[test]
fn an_original_survives_a_picture_waiting_in_another_account() {
    let directory = tempfile::tempdir().unwrap();
    let dirs = AppDirs::under(directory.path());
    let mut app = App::headless(dirs.clone(), Settings::default()).0;
    let second_id = AccountId::parse("2").unwrap();
    let (second, _) = Account::detached(
        &dirs,
        second_id.clone(),
        crate::settings::AccountSettings::default(),
    )
    .unwrap();
    app.accounts.push(second);
    let chat = "fixture@g.us";
    for account in &mut app.accounts {
        account
            .chats
            .push(Chat::new(chat.into(), "Synthetic group".into()));
    }
    app.open_chat(chat.into());
    let source = std::path::PathBuf::from("/fixture/photo.png");
    let target = app.stage(Pending::File(source.clone()));
    app.picture_origins.insert(
        target,
        crate::model::PictureOrigin {
            source: crate::model::PictureSource::File(source),
            width: 8,
            height: 6,
            crop: crate::model::PictureCrop::full(8, 6),
            turns: 0,
        },
    );
    let first_id = app.account().id.clone();
    // Away to the other account, where this picture waits in a draft.
    app.switch_account(&second_id);
    assert!(
        app.picture_origins.contains_key(&target),
        "parked in a draft, so not forgotten yet"
    );
    // And back, where it must still know the original it was cropped from.
    app.switch_account(&first_id);
    assert!(
        app.picture_origins.contains_key(&target),
        "coming back kept the original its picture was cropped from"
    );
    assert!(
        app.pending.iter().any(|staged| staged.id == target),
        "and the picture itself came back with it"
    );
}

/// Preview completions follow stable ids, and never replace removed or cropped files.
#[test]
fn pasted_preview_results_follow_attachment_identity() {
    let root = tempfile::tempdir().unwrap();
    let (backend, mut commands, _) = Backend::recording_with_events();
    let mut app = App::headless(AppDirs::under(root.path()), Settings::default()).0;
    app.account_mut().backend = backend;
    let rgba = std::sync::Arc::new([80, 120, 180, 255].repeat(2048 * 2));
    let picture = || Pending::Picture {
        width: 2048,
        height: 2,
        rgba: rgba.clone(),
        texture: None,
    };
    let target = app.stage(picture());
    let Command::PreparePicturePreview {
        target: requested,
        width,
        height,
        rgba: sent,
    } = commands.try_recv().unwrap()
    else {
        panic!("preview command")
    };
    assert_eq!(requested, target);
    assert!(
        std::sync::Arc::ptr_eq(&rgba, &sent),
        "staging does not copy full pixels"
    );
    assert!(app.pending[0].preview.is_none());
    let ready = || Some(crate::backend::picture_edit::preview(width, height, &sent).unwrap());
    app.apply_backend_event(
        Event::PicturePreviewReady {
            target,
            image: ready(),
        },
        true,
    );
    assert_eq!(app.pending[0].preview.as_ref().unwrap().size, [1024, 1]);
    app.apply_backend_event(
        Event::PictureEdited {
            target,
            result: Ok("cropped.jpg".into()),
        },
        true,
    );
    app.apply_backend_event(
        Event::PicturePreviewReady {
            target,
            image: ready(),
        },
        true,
    );
    assert!(matches!(app.pending[0].item, Pending::File(_)));
    assert!(
        app.pending[0].preview.is_none(),
        "late preview cannot overwrite a crop"
    );
    app.apply(Action::ClearPending, &egui::Context::default());
    let replacement = app.stage(picture());
    assert_ne!(replacement, target);
    app.apply_backend_event(
        Event::PicturePreviewReady {
            target,
            image: ready(),
        },
        true,
    );
    assert!(
        app.pending[0].preview.is_none(),
        "a removed attachment cannot fill its replacement"
    );
}

/// A hidden account can fill its parked draft, but cannot touch the window's composer.
#[test]
fn pasted_preview_completions_respect_hidden_account_drafts() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(AppDirs::under(root.path()), Settings::default()).0;
    let target = app.stage(Pending::Picture {
        width: 1,
        height: 1,
        rgba: std::sync::Arc::new(vec![255; 4]),
        texture: None,
    });
    app.events_hidden = true;
    app.apply_backend_event(
        Event::PicturePreviewReady {
            target,
            image: Some(egui::ColorImage::example()),
        },
        false,
    );
    assert!(
        app.pending[0].preview.is_none(),
        "hidden events leave the live composer alone"
    );
    let pending = std::mem::take(&mut app.pending);
    app.account_mut().attachment_drafts.insert(
        "parked".into(),
        AttachmentDraft {
            pending,
            ..Default::default()
        },
    );
    app.apply_backend_event(
        Event::PicturePreviewReady {
            target,
            image: Some(egui::ColorImage::example()),
        },
        false,
    );
    assert!(app.attachment_drafts["parked"].pending[0].preview.is_some());
}

/// Identical chat IDs across accounts retain separate files, captions, mentions and reply quotes.
#[test]
fn attachment_drafts_keep_their_account_caption_mentions_and_quote() {
    let directory = tempfile::tempdir().unwrap();
    let dirs = AppDirs::under(directory.path());
    let mut app = App::headless(dirs.clone(), Settings::default()).0;
    let second_id = AccountId::parse("2").unwrap();
    let (second, _) = Account::detached(
        &dirs,
        second_id.clone(),
        crate::settings::AccountSettings::default(),
    )
    .unwrap();
    app.accounts.push(second);
    let chat = "fixture@g.us";
    let member = "fixture-member@s.whatsapp.net";
    for account in &mut app.accounts {
        let mut group = Chat::new(chat.into(), "Synthetic group".into());
        group.participants.push(member.into());
        account.chats.push(group);
    }
    app.open_chat(chat.into());
    app.composer = "Hello @Mira Example".into();
    app.composer_mentions.push(ComposerMention {
        id: member.into(),
        name: "Mira Example".into(),
    });
    app.reply_to = Some("synthetic-quote".into());
    app.stage_files(vec!["First account.pdf".into()]);
    let first_id = app.account().id.clone();
    let queued_caption = std::mem::take(&mut app.composer);
    let queued_mentions = app.composer_mentions.clone();
    app.switch_account(&second_id);
    app.open_chat(chat.into());
    assert!(
        !app.has_draft(chat),
        "identical chat IDs in another account must not expose a draft"
    );
    assert!(app.pending.is_empty());
    app.stage_files(vec!["Second account.pdf".into()]);
    app.send_pending(
        first_id.clone(),
        chat.into(),
        queued_caption,
        queued_mentions,
    );
    assert_eq!(
        app.pending.len(),
        1,
        "a queued send from another account cannot consume these files"
    );
    app.switch_account(&first_id);
    assert_eq!(app.composer, "Hello @Mira Example");
    assert_eq!(app.composer_mentions.len(), 1);
    assert_eq!(app.reply_to.as_deref(), Some("synthetic-quote"));
    assert!(
        matches!(app.pending.as_slice(), [Staged { item: Pending::File(path), .. }] if path == std::path::Path::new("First account.pdf"))
    );
    app.apply(Action::CloseChat, &egui::Context::default());
    assert!(app.pending.is_empty());
    assert!(app.has_draft(chat));
    app.open_chat(chat.into());
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let caption = std::mem::take(&mut app.composer);
    app.send_pending(
        first_id.clone(),
        chat.into(),
        caption,
        app.composer_mentions.clone(),
    );
    assert!(!app.has_draft(chat));
    let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
    assert!(sent.iter().any(|command| matches!(command, Command::SaveDraft { chat: id, text } if id == chat && text.is_empty())));
    assert!(sent.iter().any(|command| matches!(command,
        Command::SendFiles { chat: id, caption: Some(caption), mentions, quoting: Some(quote), .. }
        if id == chat && caption == "Hello @fixture-member" && mentions == &[member] && quote.id == "synthetic-quote")));
    app.switch_account(&second_id);
    assert!(
        matches!(app.pending.as_slice(), [Staged { item: Pending::File(path), .. }] if path == std::path::Path::new("Second account.pdf"))
    );
}

/// Attachment-only drafts remain recognizable after leaving their conversation.
#[test]
fn attachment_only_drafts_have_list_previews() {
    let mut app = app();
    let chat = "preview-fixture@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Fixture".into()));
    app.open_chat(chat.into());
    app.stage_files(vec!["Synthetic document.pdf".into()]);
    app.apply(Action::CloseChat, &egui::Context::default());
    assert_eq!(
        app.draft_preview(chat).as_deref(),
        Some("Synthetic document.pdf")
    );
    app.attachment_drafts.get_mut(chat).unwrap().pending = vec![Staged {
        id: 1,
        item: Pending::Picture {
            width: 1,
            height: 1,
            rgba: std::sync::Arc::new(vec![0; 4]),
            texture: None,
        },
        preview: None,
    }];
    assert_eq!(app.draft_preview(chat).as_deref(), Some("Image"));
    app.open_chat(chat.into());
    app.pending.clear();
    app.composer = "Active text stays in the composer".into();
    assert!(app.draft_preview(chat).is_none());
}

/// A reply without attachments is not parked, as before attachment
/// drafts: only staged files carry their reply with them.
#[test]
fn a_reply_without_attachments_is_not_kept_when_switching_chats() {
    let mut app = app();
    app.open_chat("synthetic-chat".into());
    app.reply_to = Some("first-quote".into());
    app.open_chat("other-chat".into());
    assert!(app.reply_to.is_none());
    app.open_chat("synthetic-chat".into());
    assert!(app.reply_to.is_none());
    assert!(app.attachment_drafts.is_empty());
}

/// Late file and image refusals recover only into their originating account's draft.
#[test]
fn hidden_account_attachment_refusals_cannot_enter_the_visible_draft() {
    for image in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _) = two_accounts(directory.path());
        let chat = "fixture@s.whatsapp.net";
        for account in &mut app.accounts {
            account
                .chats
                .push(Chat::new(chat.into(), "Synthetic chat".into()));
            account.open_chat = Some(chat.into());
        }
        let (backend, events) = Backend::detached();
        app.accounts[1].backend = backend;
        let caption = "Recovered hidden caption";
        let unsent = if image {
            Unsent::Image {
                width: 1,
                height: 1,
                rgba: vec![1, 2, 3, 4],
                view_once: true,
                caption: Some(caption.into()),
            }
        } else {
            Unsent::Files {
                paths: vec!["Hidden account.pdf".into()],
                documents: false,
                view_once: false,
                caption: Some(caption.into()),
            }
        };
        events
            .send(refused(
                chat,
                Some("hidden-quote"),
                unsent,
                Refusal::Offline,
            ))
            .unwrap();
        app.handle_events();
        assert!(
            app.pending.is_empty(),
            "inactive account files cannot enter the visible composer"
        );
        assert!(app.composer.is_empty());
        assert!(app.reply_to.is_none());
        assert!(
            !app.pending_view_once,
            "the hidden privacy choice stays in its account"
        );
        app.open_chat("other@s.whatsapp.net".into());
        assert!(!app.accounts[0].attachment_drafts.contains_key(chat));
        let second = app.accounts[1].id.clone();
        app.switch_account(&second);
        assert_eq!(app.composer, caption);
        assert_eq!(app.pending_view_once, image);
        assert_eq!(app.reply_to.as_deref(), Some("hidden-quote"));
        assert_eq!(app.pending.len(), 1);
        if image {
            assert!(
                matches!(&app.pending[0].item, Pending::Picture { rgba, .. } if rgba.as_slice() == [1, 2, 3, 4])
            );
        } else {
            assert!(
                matches!(&app.pending[0].item, Pending::File(path) if path == std::path::Path::new("Hidden account.pdf"))
            );
        }
    }
}

/// A send queued before switching chats preserves both drafts instead of sending the next chat's files.
#[test]
fn stale_attachment_sends_preserve_both_chats_and_the_original_caption() {
    let mut app = app();
    app.open_chat("first".into());
    app.stage_files(vec!["First.pdf".into()]);
    app.reply_to = Some("first-quote".into());
    app.composer = "First caption".into();
    let caption = std::mem::take(&mut app.composer);
    app.open_chat("second".into());
    app.stage_files(vec!["Second.pdf".into()]);
    app.reply_to = Some("second-quote".into());
    app.send_pending(
        app.account().id.clone(),
        "first".into(),
        caption,
        Vec::new(),
    );
    assert!(
        matches!(app.pending.as_slice(), [Staged { item: Pending::File(path), .. }] if path == std::path::Path::new("Second.pdf"))
    );
    assert_eq!(app.reply_to.as_deref(), Some("second-quote"));
    app.open_chat("first".into());
    assert_eq!(app.composer, "First caption");
    assert_eq!(app.reply_to.as_deref(), Some("first-quote"));
    assert!(
        matches!(app.pending.as_slice(), [Staged { item: Pending::File(path), .. }] if path == std::path::Path::new("First.pdf"))
    );
}

/// Clearing, deleting or unlinking removes the affected stored and active attachment drafts.
#[test]
fn clearing_deleting_and_unlinking_discard_attachment_drafts() {
    let mut app = app();
    app.open_chat("cleared".into());
    app.composer = "Caption".into();
    app.stage_files(vec!["Cleared.pdf".into()]);
    app.open_chat("other".into());
    assert!(app.has_draft("cleared"));
    app.handle_chat_cleared("cleared", 1, true);
    assert!(!app.has_draft("cleared"));
    app.open_chat("deleted".into());
    app.stage_files(vec!["Deleted.pdf".into()]);
    app.open_chat("other".into());
    assert!(app.has_draft("deleted"));
    app.forget_chat("deleted");
    assert!(!app.has_draft("deleted"));
    app.stage_files(vec!["Unlinked.pdf".into()]);
    app.open_chat("last".into());
    app.stage_files(vec!["Active.pdf".into()]);
    app.handle_link(LinkStatus::LoggedOut, true);
    assert!(app.attachment_drafts.is_empty());
    assert!(app.pending.is_empty());
}

/// A group or timer change still in flight belongs to the account that
/// went away. Logging out drops its saving state, since the completion
/// that would have cleared it is discarded.
#[test]
fn logout_drops_a_change_that_was_still_saving() {
    let mut app = app();
    app.group_saving.insert("120363000000000001@g.us".into());
    app.timer_saving.insert("15550000001@s.whatsapp.net".into());
    app.handle_link(LinkStatus::LoggedOut, true);
    assert!(app.group_saving.is_empty());
    assert!(app.timer_saving.is_empty());
}

/// Hiding a locked conversation retains its attachment draft without exposing it in the regular list.
#[test]
fn hiding_a_locked_chat_keeps_its_attachments_out_of_the_regular_list() {
    let mut app = app();
    let mut chat = Chat::new("locked".into(), "Synthetic locked chat".into());
    chat.locked = true;
    app.chats.push(chat);
    app.open_chat = Some("locked".into());
    app.stage_files(vec!["Private synthetic document.pdf".into()]);
    app.reply_to = Some("private-quote".into());
    app.hide_locked_chat("locked");
    assert!(app.open_chat.is_none());
    assert!(app.pending.is_empty());
    assert!(app.has_draft("locked"));
    assert!(app.visible_chats().iter().all(|chat| chat.id != "locked"));
    assert_eq!(
        app.attachment_drafts["locked"].quoting.as_deref(),
        Some("private-quote")
    );
}

#[test]
/// Several recipients are confirmed first, and going back keeps them.
fn forwarding_to_several_chats_asks_for_confirmation() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    for id in ["first", "second"] {
        app.chats.push(Chat::new(id.into(), id.into()));
    }
    let dialog = forward_dialog(&["m1", "m2"]);
    app.apply(Action::ShowDialog(dialog.clone()), &ctx);
    assert!(
        matches!(commands.try_recv(), Ok(Command::ForwardLimit { from_chat, messages })
            if from_chat == "source" && messages == ["m1", "m2"]),
        "opening the dialog asks for the limit"
    );
    app.apply(Action::ConfirmForward, &ctx);
    app.apply(Action::ToggleForwardRecipient("first".into()), &ctx);
    app.forward_search = "second".into();
    app.apply(Action::ToggleForwardRecipient("second".into()), &ctx);
    app.apply(Action::ConfirmForward, &ctx);
    assert!(
        sent_forwards(&mut commands).is_empty(),
        "two recipients are not sent without their confirmation"
    );
    app.apply(Action::ReviewForward, &ctx);
    app.apply(Action::BackToForwardSelection, &ctx);
    assert_eq!(app.forward_recipients, ["first", "second"]);
    assert!(
        sent_forwards(&mut commands).is_empty(),
        "review never sends"
    );
    app.apply(Action::ReviewForward, &ctx);
    app.apply(Action::ConfirmForward, &ctx);
    assert_eq!(
        sent_forwards(&mut commands),
        [(
            "source".to_owned(),
            vec!["m1".to_owned(), "m2".to_owned()],
            vec!["first".to_owned(), "second".to_owned()]
        )],
        "one batch for every recipient, in the order they were picked"
    );
    app.apply(Action::ConfirmForward, &ctx);
    assert!(
        sent_forwards(&mut commands).is_empty(),
        "double confirmation never duplicates"
    );
    assert!(app.dialog.is_none());
    app.apply(Action::ShowDialog(dialog), &ctx);
    app.apply(Action::ToggleForwardRecipient("first".into()), &ctx);
    app.apply(Action::CloseDialog, &ctx);
    assert!(app.forward_recipients.is_empty());
    assert!(!app.forward_reviewing);
    assert!(
        sent_forwards(&mut commands).is_empty(),
        "cancel never sends"
    );
}

#[test]
fn forwarding_to_one_chat_needs_no_confirmation() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    app.chats.push(Chat::new("first".into(), "First".into()));
    app.apply(Action::ShowDialog(forward_dialog(&["m"])), &ctx);
    app.apply(Action::ToggleForwardRecipient("first".into()), &ctx);
    app.apply(Action::ReviewForward, &ctx);
    assert!(
        !app.forward_reviewing,
        "one recipient has nothing to review"
    );
    app.apply(Action::ConfirmForward, &ctx);
    assert_eq!(
        sent_forwards(&mut commands),
        [(
            "source".to_owned(),
            vec!["m".to_owned()],
            vec!["first".to_owned()]
        )]
    );
    assert!(app.dialog.is_none());
}

#[test]
fn forwarding_takes_at_most_five_chats() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let ids: Vec<String> = (0..7).map(|index| format!("chat-{index}")).collect();
    for id in &ids {
        app.chats.push(Chat::new(id.clone(), id.clone()));
    }
    app.apply(Action::ShowDialog(forward_dialog(&["m"])), &ctx);
    for id in &ids {
        app.apply(Action::ToggleForwardRecipient(id.clone()), &ctx);
    }
    assert_eq!(app.forward_recipients, ids[..crate::model::FORWARD_LIMIT]);
    // Dropping one makes room for another.
    app.apply(Action::ToggleForwardRecipient(ids[0].clone()), &ctx);
    app.apply(Action::ToggleForwardRecipient(ids[6].clone()), &ctx);
    assert_eq!(app.forward_recipients.len(), crate::model::FORWARD_LIMIT);
    assert!(app.forward_recipients.contains(&ids[6]));
    app.apply(Action::ReviewForward, &ctx);
    app.apply(Action::ConfirmForward, &ctx);
    let sent = sent_forwards(&mut commands);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].2.len(), crate::model::FORWARD_LIMIT);
}

#[test]
fn a_message_forwarded_many_times_goes_to_one_chat() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    for id in ["first", "second", "third"] {
        app.chats.push(Chat::new(id.into(), id.into()));
    }
    app.apply(Action::ShowDialog(forward_dialog(&["m"])), &ctx);
    // Picked before the worker answered.
    app.apply(Action::ToggleForwardRecipient("first".into()), &ctx);
    app.apply(Action::ToggleForwardRecipient("second".into()), &ctx);
    app.apply(Action::ReviewForward, &ctx);
    assert!(app.forward_reviewing);
    // An answer for other messages changes nothing.
    app.apply_backend_event(
        Event::ForwardLimit {
            from_chat: "source".into(),
            messages: vec!["other".into()],
            limit: 1,
        },
        true,
    );
    assert_eq!(app.forward_limit, crate::model::FORWARD_LIMIT);
    app.apply_backend_event(
        Event::ForwardLimit {
            from_chat: "source".into(),
            messages: vec!["m".into()],
            limit: 1,
        },
        true,
    );
    assert_eq!(app.forward_limit, 1);
    assert_eq!(app.forward_recipients, ["first"], "the first pick stays");
    assert!(!app.forward_reviewing);
    // Another pick replaces it.
    app.apply(Action::ToggleForwardRecipient("third".into()), &ctx);
    assert_eq!(app.forward_recipients, ["third"]);
    app.apply(Action::ConfirmForward, &ctx);
    let sent = sent_forwards(&mut commands);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].2, ["third"]);
}

#[test]
/// Checks confirmation rejects destinations that became locked or left after selection.
fn forwarding_rechecks_destinations_before_sending() {
    for left in [false, true] {
        let mut app = app();
        app.locale = crate::i18n::Locale::PortugueseBrazil;
        let (backend, mut commands) = Backend::recording();
        app.backend = backend;
        let ctx = egui::Context::default();
        app.chats.push(Chat::new("target".into(), "Target".into()));
        app.chats.push(Chat::new("valid".into(), "Valid".into()));
        app.apply(Action::ShowDialog(forward_dialog(&["m"])), &ctx);
        app.apply(Action::ToggleForwardRecipient("target".into()), &ctx);
        app.apply(Action::ToggleForwardRecipient("valid".into()), &ctx);
        app.apply(Action::ReviewForward, &ctx);
        let target = app
            .chats
            .iter_mut()
            .find(|chat| chat.id == "target")
            .unwrap();
        target.left = left;
        target.locked = !left;
        app.apply(Action::ConfirmForward, &ctx);
        assert!(sent_forwards(&mut commands).is_empty());
        assert!(app.dialog.is_some());
        assert!(!app.forward_reviewing);
        assert_eq!(app.forward_recipients, ["valid"]);
        // The one recipient left goes without another confirmation.
        app.apply(Action::ConfirmForward, &ctx);
        let sent = sent_forwards(&mut commands);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].2, ["valid"]);
        assert!(app.toasts.iter().any(|toast| toast.message
            == "Não é mais possível enviar mensagens para uma das conversas selecionadas"));
    }
}

#[test]
/// Checks a chat the user has left cannot be selected as a forwarding destination.
fn forwarding_cannot_select_a_left_chat() {
    let mut app = app();
    let ctx = egui::Context::default();
    let mut target = Chat::new("left".into(), "Left".into());
    target.left = true;
    app.chats.push(target);
    app.apply(
        Action::ShowDialog(Dialog::Forward {
            chat: "source".into(),
            messages: vec!["m".into()],
        }),
        &ctx,
    );
    app.apply(Action::ToggleForwardRecipient("left".into()), &ctx);
    assert!(app.forward_recipients.is_empty());
}

/// Unrelated dialogs do not cancel a shared-contact lookup.
#[test]
fn shared_contact_lookup_survives_opening_and_closing_unrelated_dialogs() {
    for success in [false, true] {
        let mut app = app();
        app.locale = crate::i18n::Locale::PortugueseBrazil;
        let (backend, _commands, events) = Backend::recording_with_events();
        app.backend = backend;
        let ctx = egui::Context::default();
        app.apply(
            Action::NewContact {
                phone: "15550000001".into(),
                first: String::new(),
                last: String::new(),
                to_phone: None,
            },
            &ctx,
        );
        let request = app.new_contact_request.unwrap();
        app.apply(Action::ShowDialog(Dialog::Shortcuts), &ctx);
        app.apply(Action::CloseDialog, &ctx);
        app.apply(Action::ShowDialog(Dialog::NewContact), &ctx);
        assert_eq!(app.new_contact_request, Some(request));
        events
            .send(if success {
                Event::ContactReady {
                    request,
                    id: "15550000001@s.whatsapp.net".into(),
                    name: None,
                }
            } else {
                Event::ContactFailed {
                    request,
                    error: "Could not check the number. Please try again.".into(),
                }
            })
            .unwrap();
        app.handle_events();
        app.apply_actions(&ctx);
        assert_eq!(
            app.dialog,
            Some(Dialog::NewContact),
            "independent completion does not dismiss the new dialog"
        );
        assert!(app.new_contact_request.is_none());
        if success {
            assert_eq!(app.open_chat.as_deref(), Some("15550000001@s.whatsapp.net"));
        } else {
            assert!(app.toasts.iter().any(|toast| toast.message
                == "Não foi possível verificar o número. Tente novamente."));
        }
    }
}

/// Verifies that a later sticker dialog survives dispatching a completed number lookup.
#[test]
fn completed_number_lookup_preserves_a_later_sticker_dialog() {
    let mut app = app();
    let (backend, _commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    app.apply(Action::ShowDialog(Dialog::NewContact), &ctx);
    app.apply(
        Action::NewContact {
            phone: "15550000001".into(),
            first: String::new(),
            last: String::new(),
            to_phone: None,
        },
        &ctx,
    );
    let request = app.new_contact_request.unwrap();
    events
        .send(Event::ContactReady {
            request,
            id: "15550000001@s.whatsapp.net".into(),
            name: None,
        })
        .unwrap();
    events
        .send(Event::StickerPicture {
            path: PathBuf::from("synthetic-sticker.png"),
            width: 32,
            height: 32,
            transparent: false,
        })
        .unwrap();
    app.handle_events();
    assert_eq!(app.dialog, Some(Dialog::StickerMaker));
    app.apply_actions(&ctx);
    assert_eq!(app.dialog, Some(Dialog::StickerMaker));
    assert_eq!(app.open_chat.as_deref(), Some("15550000001@s.whatsapp.net"));
}

/// Settings cancel number-entry lookups while shared-contact requests remain active.
#[test]
fn opening_settings_invalidates_dialog_lookups_but_keeps_shared_contacts() {
    for dialog in [Some(Dialog::NewContact), Some(Dialog::NewContact), None] {
        let mut app = app();
        let (backend, _commands, events) = Backend::recording_with_events();
        app.backend = backend;
        let ctx = egui::Context::default();
        app.dialog = dialog.clone();
        app.apply(
            Action::NewContact {
                phone: "15550000001".into(),
                first: String::new(),
                last: String::new(),
                to_phone: None,
            },
            &ctx,
        );
        let request = app.new_contact_request.unwrap();
        app.apply(Action::ToggleSettings, &ctx);
        events
            .send(Event::ContactReady {
                request,
                id: "15550000001@s.whatsapp.net".into(),
                name: None,
            })
            .unwrap();
        app.handle_events();
        assert_eq!(app.page, Page::Settings);
        let opened = app
            .deferred_account_actions
            .iter()
            .any(|(account, action)| {
                account == &app.account().id && matches!(action, Action::StartChat { .. })
            });
        assert_eq!(
            opened,
            dialog.is_none(),
            "shared-contact requests are independent of dialogs"
        );
    }
}

/// Invalid international numbers cannot reach the backend lookup.
#[test]
fn invalid_number_actions_never_start_a_lookup() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    app.apply(
        Action::NewContact {
            phone: "+1 555 1234567 ext. 89".into(),
            first: String::new(),
            last: String::new(),
            to_phone: None,
        },
        &egui::Context::default(),
    );
    assert!(commands.try_recv().is_err());
    assert!(!app.new_contact_pending);
}

/// Cancelled lookup completions cannot disturb a newer dialog.
#[test]
fn cancelled_number_lookups_cannot_open_or_close_a_new_dialog() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let lookup = |phone: &str| Action::NewContact {
        phone: phone.into(),
        first: String::new(),
        last: String::new(),
        to_phone: None,
    };
    app.apply(Action::ShowDialog(Dialog::NewContact), &ctx);
    app.apply(lookup("15550000001"), &ctx);
    let first = app.new_contact_request.unwrap();
    app.apply(Action::CloseDialog, &ctx);
    app.apply(Action::ShowDialog(Dialog::NewContact), &ctx);
    app.apply(lookup("15550000002"), &ctx);
    let second = app.new_contact_request.unwrap();
    events
        .send(Event::ContactReady {
            request: first,
            id: "15550000001@s.whatsapp.net".into(),
            name: None,
        })
        .unwrap();
    events
        .send(Event::ContactFailed {
            request: first,
            error: "Stale failure".into(),
        })
        .unwrap();
    app.handle_events();
    assert_eq!(app.dialog, Some(Dialog::NewContact));
    assert_eq!(app.new_contact_request, Some(second));
    assert!(app.new_contact_pending);
    assert!(
        !app.actions
            .iter()
            .any(|action| matches!(action, Action::StartChat { .. }))
    );
    assert!(app.toasts.is_empty());
    events
        .send(Event::ContactFailed {
            request: second,
            error: "Try again".into(),
        })
        .unwrap();
    app.handle_events();
    assert_eq!(app.dialog, Some(Dialog::NewContact));
    assert!(!app.new_contact_pending);
    assert!(app.new_contact_request.is_none());
    app.apply(lookup("15550000002"), &ctx);
    let retry = app.new_contact_request.unwrap();
    assert_ne!(retry, second);
    events
        .send(Event::ContactReady {
            request: retry,
            id: "15550000002@s.whatsapp.net".into(),
            name: None,
        })
        .unwrap();
    app.handle_events();
    assert!(app.dialog.is_none());
    assert!(app.deferred_account_actions.iter().any(|(account, action)| account == &app.account().id && matches!(action, Action::StartChat { id, .. } if id == "15550000002@s.whatsapp.net")));
    assert!(commands.try_recv().is_ok());
}
