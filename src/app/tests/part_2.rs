use super::*;


/// A hidden account's late lookup result cannot alter the visible account's dialog.
#[test]
fn hidden_account_number_lookups_leave_the_visible_request_alone() {
    for failed in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let dirs = AppDirs::under(directory.path());
        let mut app = App::headless(dirs.clone(), Settings::default()).0;
        let (backend, _commands, events) = Backend::recording_with_events();
        app.backend = backend;
        let second_id = AccountId::parse("2").unwrap();
        let (second, _) = Account::detached(
            &dirs,
            second_id.clone(),
            crate::settings::AccountSettings::default(),
        )
        .unwrap();
        app.accounts.push(second);
        let ctx = egui::Context::default();
        let lookup = || Action::NewContact {
            phone: "15550000001".into(),
            first: String::new(),
            last: String::new(),
            to_phone: None,
        };
        app.apply(Action::ShowDialog(Dialog::NewContact), &ctx);
        app.apply(lookup(), &ctx);
        let first_request = app.new_contact_request.unwrap();
        app.switch_account(&second_id);
        app.apply(Action::ShowDialog(Dialog::NewContact), &ctx);
        app.apply(lookup(), &ctx);
        let visible_request = app.new_contact_request.unwrap();
        events
            .send(if failed {
                Event::ContactFailed {
                    request: first_request,
                    error: "Synthetic lookup failure".into(),
                }
            } else {
                Event::ContactReady {
                    request: first_request,
                    id: "15550000001@s.whatsapp.net".into(),
                    name: None,
                }
            })
            .unwrap();
        app.handle_events();
        assert_eq!(app.account().id, second_id);
        assert_eq!(app.dialog, Some(Dialog::NewContact));
        assert_eq!(app.new_contact_request, Some(visible_request));
        assert!(app.new_contact_pending);
        assert!(app.toasts.is_empty());
        assert!(
            !app.actions
                .iter()
                .any(|action| matches!(action, Action::StartChat { .. }))
        );
        assert!(!app.accounts[0].new_contact_pending);
        assert!(
            !app.deferred_account_actions
                .iter()
                .any(|(_, action)| matches!(action, Action::StartChat { .. }))
        );
        assert!(app.accounts[0].new_contact_request.is_none());
    }
}

/// Logout invalidates pending lookups and reconnect permits a fresh request.
#[test]
fn logout_ends_number_lookups_and_allows_retry_after_reconnect() {
    let mut app = app();
    let (backend, _commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let lookup = || Action::NewContact {
        phone: "15550000001".into(),
        first: String::new(),
        last: String::new(),
        to_phone: None,
    };
    app.apply(Action::ShowDialog(Dialog::NewContact), &ctx);
    app.apply(lookup(), &ctx);
    let old_request = app.new_contact_request.unwrap();
    app.handle_link(LinkStatus::LoggedOut, true);
    assert!(!app.new_contact_pending);
    assert!(app.new_contact_request.is_none());
    assert!(app.new_contact_dialog_request.is_none());
    app.handle_link(LinkStatus::Connected, true);
    app.apply(lookup(), &ctx);
    let retry = app.new_contact_request.unwrap();
    assert_ne!(retry, old_request);
    events
        .send(Event::ContactReady {
            request: old_request,
            id: "15550000001@s.whatsapp.net".into(),
            name: None,
        })
        .unwrap();
    app.handle_events();
    assert_eq!(app.new_contact_request, Some(retry));
    assert!(app.new_contact_pending);
    assert_eq!(app.dialog, Some(Dialog::NewContact));
    assert!(
        !app.actions
            .iter()
            .any(|action| matches!(action, Action::StartChat { .. }))
    );
    events
        .send(Event::ContactFailed {
            request: retry,
            error: "Fixture retry failure".into(),
        })
        .unwrap();
    app.handle_events();
    assert!(!app.new_contact_pending);
}

/// Private-reply refusals preserve the owning account's quote and text.
#[test]
fn hidden_account_private_reply_recovery_keeps_the_visible_composer_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _) = two_accounts(directory.path());
    let chat = "recipient@s.whatsapp.net";
    for account in &mut app.accounts {
        account
            .chats
            .push(Chat::new(chat.into(), "Synthetic recipient".into()));
        account.open_chat = Some(chat.into());
    }
    let (backend, events) = Backend::detached();
    app.accounts[1].backend = backend;
    let quote = crate::model::ReplyTarget {
        id: "source-message".into(),
        chat: Some("source@g.us".into()),
    };
    events
        .send(Event::SendRefused {
            chat: chat.into(),
            quoting: Some(quote.clone()),
            unsent: Unsent::Text("Hidden correction".into()),
            reason: Refusal::QuoteUnavailable,
        })
        .unwrap();
    app.handle_events();
    assert!(app.composer.is_empty());
    assert!(app.reply_to.is_none());
    let second = app.accounts[1].id.clone();
    app.switch_account(&second);
    assert_eq!(app.composer, "Hidden correction");
    assert_eq!(app.reply_to, Some(quote));
}

#[test]
fn a_second_account_is_remembered_with_the_one_on_screen() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = App::headless(AppDirs::under(directory.path()), Settings::default()).0;
    assert!(!app.has_several_accounts());
    let ctx = egui::Context::default();
    app.apply(Action::AddAccount, &ctx);
    assert!(app.has_several_accounts());
    assert_eq!(app.account().id.as_str(), "2");
    assert!(app.adding_account);
    app.link = LinkStatus::Connected;
    let first = AccountId::first();
    app.apply(Action::SwitchAccount(first.clone()), &ctx);
    assert_eq!(app.account().id, first);
    assert!(app.files.flush(Duration::from_secs(10)));
    let roster = AccountRoster::load(&app.dirs.accounts_file()).unwrap();
    assert_eq!(roster.order, ["1".to_string(), "2".to_string()]);
    assert_eq!(roster.active, "1");
}

#[test]
fn blocking_preserves_drafts_and_returns_to_the_list_after_confirmation() {
    let mut app = app();
    let ctx = egui::Context::default();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    app.link = LinkStatus::Connected;
    let chat = "15550002222@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Fixture".into()));
    app.open_chat = Some(chat.into());
    app.composer = "Unsent fixture".into();
    app.stage(Pending::File("fixture.png".into()));
    app.recording = Some(Recorder::simulated(app.waker.clone()));
    app.blocklist.ids = Some([chat.into()].into());
    app.apply(
        Action::SendText {
            chat: chat.into(),
            text: app.composer.clone(),
            quoting: None,
        },
        &ctx,
    );
    assert_eq!(app.composer, "Unsent fixture");
    assert_eq!(app.pending.len(), 1);
    assert!(commands.try_recv().is_err());
    assert!(
        app.recording.is_some(),
        "blocking does not discard an ongoing recording"
    );
    app.apply(Action::CancelRecording, &ctx);
    app.apply(Action::StartRecording, &ctx);
    assert!(
        app.recording.is_none(),
        "a blocked chat cannot start a recording"
    );
    for blocked in [false, true] {
        app.dialog = Some(Dialog::ConfirmBlock {
            chat: chat.into(),
            blocked,
            from_list: true,
        });
        app.apply(
            Action::SetBlocked {
                chat: chat.into(),
                blocked,
            },
            &ctx,
        );
        assert!(
            matches!(commands.try_recv(), Ok(Command::SetBlocked { blocked: value, .. }) if value == blocked)
        );
        assert!(
            app.blocklist.contains(chat),
            "the server has not confirmed a change"
        );
        app.apply(Action::CloseDialog, &ctx);
        assert_eq!(app.dialog, Some(Dialog::BlockedContacts));
    }
    app.dialog = Some(Dialog::ConfirmBlock {
        chat: chat.into(),
        blocked: false,
        from_list: true,
    });
    app.apply(Action::CloseDialog, &ctx);
    assert_eq!(app.dialog, Some(Dialog::BlockedContacts));
    assert!(commands.try_recv().is_err(), "cancel sends nothing");
}

#[test]
fn blocking_events_stay_with_their_account_and_logout_forgets_them() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _) = two_accounts(directory.path());
    let chat = "15550002222@s.whatsapp.net";
    app.composer = "Visible draft".into();
    let dialog = Some(Dialog::ConfirmBlock {
        chat: "200000000000001@lid".into(),
        blocked: false,
        from_list: true,
    });
    app.dialog = dialog.clone();
    let state = crate::blocking::Blocklist {
        ids: Some([chat.into()].into()),
        ..Default::default()
    };
    app.active = 1;
    app.events_hidden = true;
    app.apply_backend_event(
        Event::Blocklist {
            state,
            error: Some(crate::blocking::Failure::Refused),
        },
        false,
    );
    let mut mapped = Chat::new(chat.into(), "Hidden fixture".into());
    mapped.locked = true;
    app.apply_backend_event(
        Event::BlocklistMapped {
            from: "200000000000001@lid".into(),
            to: chat.into(),
            chats: vec![mapped],
            state: app.blocklist.clone(),
        },
        false,
    );
    app.events_hidden = false;
    app.active = 0;
    assert!(!app.blocklist.contains(chat));
    assert!(app.accounts[1].blocklist.contains(chat));
    assert_eq!(app.composer, "Visible draft");
    assert_eq!(app.dialog, dialog);
    assert!(app.toasts.is_empty());
    app.switch_account(&AccountId::parse("2").unwrap());
    app.handle_link(LinkStatus::LoggedOut, true);
    assert!(app.blocklist.ids.is_none());
}

#[test]
fn a_gif_preview_is_requested_once() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = App::headless(AppDirs::under(directory.path()), Settings::default()).0;
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let request = || Action::FetchGifAnimation {
        id: "fixture".into(),
        url: "https://example.invalid/fixture.webp".into(),
        extension: "webp".into(),
    };
    app.apply(request(), &ctx);
    app.apply(request(), &ctx);
    let requests = std::iter::from_fn(|| commands.try_recv().ok())
        .filter(|command| {
            matches!(command, Command::FetchGifAnimation { id, .. } if id == "fixture")
        })
        .count();
    assert_eq!(requests, 1);
    assert!(app.gif_requested.contains("fixture"));
}

/// GIF search results and their cached previews belong to the account on
/// screen, never to a hidden one using the same picker.
#[test]
fn a_hidden_accounts_gif_results_never_reach_the_picker() {
    let directory = tempfile::tempdir().unwrap();
    let chat = "15550007777@s.whatsapp.net";
    let (mut app, events) = two_accounts_on_settings(directory.path(), chat);
    let gif = |id: &str| Gif {
        id: id.into(),
        still: None,
        animated: None,
        animated_source: None,
        mp4: String::new(),
        width: 200,
        height: 200,
    };
    app.gif_query = "fixture".into();
    app.gif_results = vec![gif("visible")];
    app.gif_requested.insert("visible".into());
    app.gif_pending = true;
    app.gif_error = Some(GifError {
        message: "stale".into(),
        bad_key: false,
    });
    events
        .send(Event::Gifs {
            query: "fixture".into(),
            offset: 0,
            request: app.gif_request,
            results: Ok(crate::model::GifPage {
                gifs: vec![gif("hidden")],
                next_offset: None,
            }),
        })
        .unwrap();
    events
        .send(Event::GifAnimated {
            id: "visible".into(),
            path: Some(PathBuf::from("/hidden/visible.webp")),
        })
        .unwrap();
    app.handle_events();
    assert_eq!(app.gif_results, vec![gif("visible")]);
    assert!(app.gif_results[0].animated.is_none());
    assert!(app.gif_pending, "the hidden result is not the search's end");
    assert!(app.gif_error.is_some(), "the visible search still failed");

    app.switch_account(&AccountId::parse("2").unwrap());
    assert!(app.gif_query.is_empty());
    assert!(app.gif_results.is_empty());
    assert!(app.gif_requested.is_empty());
    assert!(!app.gif_pending);
    assert!(app.gif_error.is_none());
}

/// Export state follows its account and ignores progress from an older request.
#[test]
fn chat_exports_are_account_local_and_ignore_stale_progress() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, mut commands) = two_accounts(directory.path());
    app.active = 1;
    app.chats
        .push(Chat::new("fixture".into(), "Fixture".into()));
    app.apply(
        Action::ExportChat {
            chat: "fixture".into(),
            include_media: true,
        },
        &egui::Context::default(),
    );
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::SetChatExportAllowed(true)
    ));
    let request = match commands.try_recv().unwrap() {
        Command::ExportChat {
            request,
            chat,
            include_media: true,
        } => {
            assert_eq!(chat, "fixture");
            request
        }
        _ => panic!("expected an account-local export"),
    };
    assert!(app.accounts[0].chat_export.is_none());
    app.apply_backend_event(
        Event::ChatExportFinished {
            request: request.wrapping_add(1),
            result: Ok(None),
        },
        false,
    );
    assert!(app.chat_export.is_some());
    app.apply_backend_event(
        Event::ChatExportFinished {
            request,
            result: Ok(None),
        },
        false,
    );
    assert!(app.chat_export.is_none());
}

/// Hidden-account results report their account while preserving the visible account's dialog.
#[test]
fn hidden_account_exports_report_outcomes_without_closing_the_visible_dialog() {
    for failed in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _) = two_accounts(directory.path());
        app.accounts[1].me_name = Some("Studio".into());
        app.accounts[1].chat_export = Some((7, Default::default()));
        app.dialog = Some(Dialog::ExportChat {
            chat: "visible".into(),
            include_media: false,
        });
        app.active = 1;
        app.events_hidden = true;
        let result = if failed {
            Err("Synthetic storage failure".into())
        } else {
            Ok(Some((PathBuf::from("fixture.txt"), Default::default())))
        };
        app.apply_backend_event(Event::ChatExportFinished { request: 7, result }, false);
        assert!(app.chat_export.is_none());
        assert!(
            matches!(&app.dialog, Some(Dialog::ExportChat { chat, .. }) if chat == "visible")
        );
        app.events_hidden = false;
        app.active = 0;
        app.announcer.show(&egui::Context::default(), true);
        let spoken = app.announcer.spoken().join(" ");
        let expected = if failed {
            "Studio: Synthetic storage failure"
        } else {
            "Studio: Saved fixture.txt"
        };
        assert!(spoken.contains(expected), "{spoken}");
    }
}

/// Background history is each account's own switch. Only the account on
/// screen names a chat to ask first, and the worker hears only changes.
#[test]
fn background_history_follows_each_accounts_switch_and_the_screen() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, mut commands) = two_accounts(directory.path());
    let mut sent = || -> Vec<(bool, Option<ChatId>)> {
        std::iter::from_fn(|| commands.try_recv().ok())
            .filter_map(|command| match command {
                Command::SetHistoryPrefetch { on, focused } => Some((on, focused)),
                _ => None,
            })
            .collect()
    };
    app.accounts[1].open_chat = Some("hidden@s.whatsapp.net".into());
    app.sync_prefetch();
    assert_eq!(sent(), [(false, None)], "off by default, and hidden");
    app.sync_prefetch();
    assert!(sent().is_empty(), "nothing changed, nothing sent");

    app.accounts[1].settings.history_prefetch = true;
    app.sync_prefetch();
    assert_eq!(sent(), [(true, None)]);

    app.active = 1;
    app.sync_prefetch();
    assert_eq!(
        sent(),
        [(true, Some("hidden@s.whatsapp.net".into()))],
        "on screen, its open chat goes first"
    );
    assert!(
        !app.accounts[0].settings.history_prefetch,
        "the other account keeps its own switch"
    );
}

/// A pending request for the message list's focus ends with its account.
#[test]
fn switching_accounts_drops_a_message_list_focus_request() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let ctx = egui::Context::default();
    app.focus_messages = true;
    app.apply(Action::SwitchAccount(AccountId::parse("2").unwrap()), &ctx);
    assert!(!app.focus_messages);
}

/// A reaction picker the message list opened is not handed back to the
/// list of another account's chat.
#[test]
fn switching_accounts_forgets_the_lists_reaction_picker() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let ctx = egui::Context::default();
    app.reaction_from_list = true;
    app.apply(Action::SwitchAccount(AccountId::parse("2").unwrap()), &ctx);
    assert!(!app.reaction_from_list);
}

/// A reaction picker the list opened and something else closed (the
/// emoji tab, the composer tools, the chat cleared on the phone) has no
/// claim on focus: a later reaction from a chip leaves focus alone.
#[test]
fn a_reaction_after_the_lists_picker_closed_elsewhere_leaves_focus_alone() {
    let chat = "peer@s.whatsapp.net";
    for close in ["emoji tab", "composer tools", "chat cleared"] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _events) =
            App::headless(AppDirs::under(directory.path()), Settings::default());
        app.chats.push(Chat::new(chat.into(), "Peer".into()));
        app.conversations.entry(chat.into()).or_default().merge(
            vec![message(chat, "m1", 100), message(chat, "m2", 200)],
            false,
        );
        app.open_chat = Some(chat.into());
        let ctx = egui::Context::default();
        app.apply(
            crate::ui::conversation::open_reaction_picker_action(chat, "m1", true),
            &ctx,
        );
        assert!(app.reaction_target.is_some() && app.reaction_from_list);
        match close {
            "emoji tab" => app.apply(Action::TogglePicker(PickerTab::Emoji), &ctx),
            "composer tools" => app.apply(Action::SetComposerTools(true), &ctx),
            _ => app.handle_chat_cleared(chat, 100, true),
        }
        assert_eq!(app.reaction_target, None, "{close} closes the picker");
        app.focus_messages = false;
        app.apply(
            Action::React {
                chat: chat.into(),
                message: "m2".into(),
                emoji: "👍".into(),
            },
            &ctx,
        );
        assert!(
            !app.focus_messages,
            "after the {close}, a chip's reaction does not move focus to the list"
        );
        assert!(!app.reaction_from_list, "{close}: the flag is gone");
    }
}

/// A message menu asked for and not drawn yet is not opened on another
/// account's chat.
#[test]
fn switching_accounts_drops_a_pending_message_menu() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let ctx = egui::Context::default();
    app.open_message_menu = Some(("15550007777@s.whatsapp.net".into(), "m".into()));
    app.apply(Action::SwitchAccount(AccountId::parse("2").unwrap()), &ctx);
    assert!(app.open_message_menu.is_none());
}

/// A replied message still loading ends with its account, as with its
/// chat.
#[test]
fn switching_accounts_ends_the_wait_for_a_replied_message() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let ctx = egui::Context::default();
    app.pending_follow = Some(PendingFollow {
        chat: "15550007777@s.whatsapp.net".into(),
        message: "quoted".into(),
        focus: None,
        frame: 0,
        asked: true,
        answered: false,
    });
    app.apply(Action::SwitchAccount(AccountId::parse("2").unwrap()), &ctx);
    assert!(app.pending_follow.is_none());
}

/// An empty answer to G's request is said on the next frame, so it asks
/// for that frame: nothing else may come to draw one before the next key,
/// which would end the wait unsaid.
#[test]
fn an_empty_answer_for_a_replied_message_asks_for_the_frame_that_says_it() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, events) =
        App::headless(AppDirs::under(directory.path()), Settings::default());
    let chat = "15550007777@s.whatsapp.net";
    app.pending_follow = Some(PendingFollow {
        chat: chat.into(),
        message: "quoted".into(),
        focus: None,
        frame: 0,
        asked: true,
        answered: false,
    });
    let ctx = egui::Context::default();
    app.waker.attach(&ctx);
    // Quiet passes use up egui's own follow-up frames.
    for _ in 0..10 {
        if !ctx.has_requested_repaint() {
            break;
        }
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
    }
    assert!(!ctx.has_requested_repaint(), "the window is idle");
    events
        .send(Event::Messages {
            chat: chat.into(),
            messages: Vec::new(),
            older: true,
            complete: false,
        })
        .unwrap();
    app.handle_events();
    assert!(
        app.pending_follow
            .as_ref()
            .is_some_and(|pending| pending.answered)
    );
    assert!(ctx.has_requested_repaint(), "the next frame says it");
}

#[test]
fn leaving_an_account_before_it_is_linked_removes_it() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = App::headless(AppDirs::under(directory.path()), Settings::default()).0;
    let ctx = egui::Context::default();
    app.apply(Action::AddAccount, &ctx);
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    app.link = LinkStatus::Unlinked {
        qr: None,
        pair_code: None,
        pairing_phone: None,
    };
    app.apply(Action::CancelAddAccount, &ctx);
    assert_eq!(app.account().id, AccountId::first());
    assert!(!app.adding_account);
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok())
            .any(|command| matches!(command, Command::RemoveAccount)),
        "the unlinked account is removed"
    );
}

#[test]
fn a_hidden_account_never_marks_its_remembered_chat_read() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, mut commands) = two_accounts(directory.path());
    app.window_focused = true;
    app.window_hidden = false;
    let chat = "15550003333@s.whatsapp.net";
    app.accounts[1].open_chat = Some(chat.into());
    app.accounts[1].settings.notifications = true;
    let mut update = Chat::new(chat.into(), "Grace".into());
    update.unread = 1;
    app.active = 1;
    app.events_hidden = true;
    app.handle_chat_updated(update, false);
    app.events_hidden = false;
    app.active = 0;
    let kept = app.accounts[1].chats.iter().find(|known| known.id == chat);
    assert_eq!(kept.unwrap().unread, 1);
    assert!(
        !std::iter::from_fn(|| commands.try_recv().ok())
            .any(|command| matches!(command, Command::MarkRead { .. })),
        "no read receipt for a chat nobody is looking at"
    );
}

/// A hidden account's toasts are spoken with its name first, since they
/// show over the chats of the account on screen: a message of its own,
/// and its way back online after a drop that was never announced.
#[test]
fn a_hidden_accounts_toasts_name_the_account() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    app.accounts[1].me_name = Some("Studio".into());
    app.accounts[1].link = LinkStatus::Disconnected {
        reason: "fixture".into(),
    };
    app.active = 1;
    app.events_hidden = true;
    app.apply_backend_event(Event::Info("Contact saved".into()), false);
    app.apply_backend_event(Event::Link(LinkStatus::Connected), false);
    app.events_hidden = false;
    app.active = 0;
    app.announcer.show(&egui::Context::default(), true);
    let spoken = app.announcer.spoken().join(" ");
    assert!(spoken.contains("Studio: Contact saved"), "{spoken}");
    assert!(spoken.contains("Studio: Back online"), "{spoken}");
    assert!(!spoken.contains("Connection lost"), "{spoken}");
    // The toasts show as upstream shows them.
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message == "Contact saved")
    );
}

/// eframe draws no frame for a minimized, covered or hidden window, so
/// nothing is spoken then. On return, what happened meanwhile is not read
/// out in one burst: only what is still on screen, an unclosed error.
#[test]
fn announcements_go_stale_with_their_toasts_while_nothing_is_drawn() {
    use fastframe_shell::Resident;
    let root = tempfile::tempdir().unwrap();
    let (mut app, _events) = App::headless(AppDirs::under(root.path()), Settings::default());
    let ctx = egui::Context::default();
    app.window_hidden = true;
    app.toast("Copied");
    app.toast_error("Could not send");
    app.headless_frame(&ctx);
    app.announcer.age(INFO_TOAST_LIFETIME);
    app.window_hidden = false;
    app.announcer.show(&ctx, true);
    assert_eq!(app.announcer.spoken()[0], "Could not send");
    assert!(
        app.announcer
            .spoken()
            .iter()
            .all(|text| !text.contains("Copied")),
        "{:?}",
        app.announcer.spoken()
    );
}

/// The lock screen draws no toasts, so a toast, which can name a hidden
/// account or a contact, is not spoken behind it either.
#[test]
fn a_toast_is_not_spoken_while_the_app_is_locked() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    app.accounts[1].me_name = Some("Studio".into());
    app.active = 1;
    app.events_hidden = true;
    app.apply_backend_event(Event::Info("Contact saved".into()), false);
    app.events_hidden = false;
    app.active = 0;
    // What ui::announce passes on a locked frame.
    app.announcer.show(&egui::Context::default(), false);
    let spoken = app.announcer.spoken().join(" ");
    assert!(!spoken.contains("Studio"), "{spoken}");
    assert!(!spoken.contains("Contact saved"), "{spoken}");
}

/// Another account on screen has its own link: the previous account's
/// offline episode is over for the announcements.
#[test]
fn switching_accounts_ends_the_announced_offline_episode() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let ctx = egui::Context::default();
    app.announced_offline = true;
    app.announced_connecting = true;
    app.apply(Action::SwitchAccount(AccountId::parse("2").unwrap()), &ctx);
    assert_eq!(app.account().id.as_str(), "2");
    assert!(!app.announced_offline);
    assert!(!app.announced_connecting);
}

/// The current message of a chat is the account on screen's: another
/// account with the same chat starts from its own newest message.
#[test]
fn switching_accounts_forgets_the_current_messages() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let ctx = egui::Context::default();
    app.message_cursor
        .insert("1@s.whatsapp.net".into(), "m1".into());
    app.cursor_followed = Some(("1@s.whatsapp.net".into(), "m1".into()));
    app.apply(Action::SwitchAccount(AccountId::parse("2").unwrap()), &ctx);
    assert_eq!(app.account().id.as_str(), "2");
    assert!(app.message_cursor.is_empty());
    assert_eq!(app.cursor_followed, None);
}

/// A message spoken for one account is not left readable in the tree
/// once another account is on screen.
#[test]
fn switching_accounts_empties_the_spoken_messages() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let ctx = egui::Context::default();
    app.announcer
        .say(crate::announcer::Category::Message, "Ada: Hello");
    app.announcer.show(&ctx, true);
    assert!(app.announcer.spoken().contains(&"Ada: Hello"));
    app.apply(Action::SwitchAccount(AccountId::parse("2").unwrap()), &ctx);
    app.announcer.show(&ctx, true);
    assert!(
        !app.announcer
            .spoken()
            .iter()
            .any(|slot| slot.contains("Hello"))
    );
}

#[test]
fn the_taskbar_counts_every_account_and_the_switcher_the_others() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let mut mine = Chat::new("15550004444@s.whatsapp.net".into(), "Ada".into());
    mine.unread = 1;
    app.accounts[0].chats.push(mine);
    for id in ["15550005555@s.whatsapp.net", "15550006666@s.whatsapp.net"] {
        let mut theirs = Chat::new(id.into(), "Grace".into());
        theirs.unread = 3;
        app.accounts[1].chats.push(theirs);
    }
    assert_eq!(app.unread_chat_count(), 1);
    assert_eq!(app.unread_chat_count_everywhere(), 3);
    assert_eq!(app.unread_chat_count_elsewhere(), 2);

    // A muted account counts toward neither, as a muted chat does not.
    app.accounts[1].settings.notifications = false;
    assert_eq!(app.unread_chat_count_everywhere(), 1);
    assert_eq!(app.unread_chat_count_elsewhere(), 0);
    app.accounts[0].settings.notifications = false;
    assert_eq!(app.unread_chat_count_everywhere(), 0);
}

/// The switcher's bell mutes one account without showing it: that
/// account stops notifying, stays linked, and the others keep notifying.
#[test]
fn the_switcher_mutes_an_account_that_is_not_on_screen() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let ctx = egui::Context::default();
    let chat = "15550008888@s.whatsapp.net";
    let mut theirs = Chat::new(chat.into(), "Grace".into());
    theirs.unread = 1;
    app.accounts[1].chats.push(theirs);
    let message = |id: &str| Message {
        id: id.into(),
        chat: chat.into(),
        sender: chat.into(),
        sender_name: None,
        from_me: false,
        timestamp: crate::util::now(),
        content: crate::model::Content::text("are you there?"),
        status: crate::model::Delivery::None,
        delivered_at: None,
        read_at: None,
        quoted: None,
        reactions: Vec::new(),
        history_order: None,
        edited: false,
        mentions: Vec::new(),
        forwarded: false,
        thumbnail: None,
    };
    let arrives = |app: &mut App, id: &str| {
        app.active = 1;
        app.events_hidden = true;
        app.maybe_notify(chat, &message(id));
        app.events_hidden = false;
        app.active = 0;
    };
    arrives(&mut app, "m1");
    assert_eq!(app.notifications.shown.len(), 1);

    let second = AccountId::parse("2").unwrap();
    app.apply(Action::SetAccountNotifications(second.clone(), false), &ctx);
    assert_eq!(app.active, 0, "muting does not switch accounts");
    assert!(!app.accounts[1].settings.notifications);
    assert!(app.accounts[1].settings_dirty, "the choice is saved");
    assert!(app.accounts[0].settings.notifications);
    assert_eq!(app.accounts[1].link, LinkStatus::Connected);
    arrives(&mut app, "m2");
    assert_eq!(app.notifications.shown.len(), 1, "a muted account is quiet");

    app.apply(Action::SetAccountNotifications(second, true), &ctx);
    assert!(app.accounts[1].settings.notifications);
    arrives(&mut app, "m3");
    assert_eq!(app.notifications.shown.len(), 2);
}

#[test]
fn global_settings_reach_every_account() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, mut commands) = two_accounts(directory.path());
    let ctx = egui::Context::default();
    let folder = directory.path().join("Downloads");
    app.apply(Action::SetDownloadFolder(Some(folder.clone())), &ctx);
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
            command,
            Command::SetDownloadFolder(Some(ref chosen)) if *chosen == folder
        )),
        "the hidden account downloads there too"
    );
    app.apply(Action::SetKeepChatsArchived(false), &ctx);
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok())
            .any(|command| matches!(command, Command::SetKeepChatsArchived(false))),
        "the hidden account unarchives on new messages too"
    );
}

/// `whatsappbro quit` takes the tray's Quit path, and does even behind the
/// app lock, since quitting reveals nothing.
#[test]
fn a_quit_request_quits_even_behind_the_lock() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.app_lock = crate::app_lock::AppLock::new(true);
    assert!(app.app_lock.is_locked());
    let queue = std::sync::Arc::new(std::sync::Mutex::new(vec![ControlCommand::Quit]));
    app.control_commands = Some(queue);
    app.handle_control_commands();
    app.apply_actions(&ctx);
    assert!(app.quit_requested);
    assert_eq!(
        fastframe_shell::Resident::closed(&app),
        fastframe_shell::Closed::Quit
    );
}

#[test]
fn a_notification_behind_the_lock_keeps_its_account() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    app.app_lock = crate::app_lock::AppLock::new(true);
    app.notification_opens
        .lock()
        .unwrap()
        .push(crate::notify::NotificationTarget {
            account: AccountId::parse("2").unwrap(),
            chat: "15550003333@s.whatsapp.net".into(),
            message: Some("m1".into()),
        });
    app.handle_notification_opens();
    assert_eq!(
        app.account().id,
        AccountId::first(),
        "nothing changes while locked"
    );
    assert!(matches!(
        app.app_lock.deferred.as_slice(),
        [crate::app_lock::Deferred::Message(target)] if target.account.as_str() == "2"
    ));
}

#[test]
fn removing_an_earlier_account_keeps_the_open_one() {
    let directory = tempfile::tempdir().unwrap();
    let dirs = AppDirs::under(directory.path());
    let mut app = App::headless(dirs.clone(), Settings::default()).0;
    let second = Account::detached(
        &dirs,
        AccountId::parse("2").unwrap(),
        crate::settings::AccountSettings::default(),
    )
    .unwrap()
    .0;
    let third = Account::detached(
        &dirs,
        AccountId::parse("3").unwrap(),
        crate::settings::AccountSettings::default(),
    )
    .unwrap()
    .0;
    app.accounts.push(second);
    app.accounts.push(third);
    app.active = 1;
    app.composer = "keep typing".into();
    let kept = app.account().id.clone();
    app.finish_removed(0);
    assert_eq!(app.account().id, kept);
    assert_eq!(app.accounts.len(), 2);
    assert_eq!(app.composer, "keep typing");
}

#[test]
fn a_hidden_account_draft_does_not_fill_the_open_composer() {
    let directory = tempfile::tempdir().unwrap();
    let dirs = AppDirs::under(directory.path());
    let mut app = App::headless(dirs.clone(), Settings::default()).0;
    let (second, events) = Account::detached(
        &dirs,
        AccountId::parse("2").unwrap(),
        crate::settings::AccountSettings::default(),
    )
    .unwrap();
    app.accounts.push(second);
    app.active = 0;
    app.composer = "visible".into();
    app.accounts[1].open_chat = Some("1@s.whatsapp.net".into());
    events
        .send(crate::backend::Event::Drafts(vec![(
            "1@s.whatsapp.net".into(),
            "from work".into(),
        )]))
        .unwrap();
    app.handle_events();
    assert_eq!(app.composer, "visible");
    assert_eq!(
        app.accounts[1]
            .drafts
            .get("1@s.whatsapp.net")
            .map(String::as_str),
        Some("from work")
    );
}

#[test]
fn a_notification_action_keeps_its_account_when_another_emits() {
    let directory = tempfile::tempdir().unwrap();
    let dirs = AppDirs::under(directory.path());
    let mut app = App::headless(dirs.clone(), Settings::default()).0;
    let (second, events) = Account::detached(
        &dirs,
        AccountId::parse("2").unwrap(),
        crate::settings::AccountSettings::default(),
    )
    .unwrap();
    app.accounts.push(second);
    app.active = 0;
    app.actions.push(Action::ShowWindow);
    events
        .send(crate::backend::Event::ChatSoundPicked {
            chat: "1@s.whatsapp.net".into(),
            path: directory.path().join("ding.ogg"),
        })
        .unwrap();
    app.handle_events();
    assert!(
        app.actions
            .iter()
            .any(|action| matches!(action, Action::ShowWindow)),
        "a click waiting before the batch stays untagged"
    );
    assert_eq!(app.deferred_account_actions.len(), 1);
    assert_eq!(app.deferred_account_actions[0].0.as_str(), "2");
}

/// A mouse wheel notch must apply its full step on the frame it arrives
/// and zero out on the next frame, with none of egui's exponential
/// coasting tail.
#[test]
fn wheel_scroll_applies_immediately_without_trailing_inertia() {
    let mut app = app();
    let ctx = egui::Context::default();
    let mut run = |time: f64, events: Vec<egui::Event>| -> egui::Vec2 {
        let mut delta = egui::Vec2::ZERO;
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.apply_scroll(&ctx);
                app.route_scroll(&ctx);
                delta = ctx.input(|input| input.smooth_scroll_delta);
            },
        );
        output.textures_delta.clear();
        delta
    };
    // Prime options on frame 0 so line_scroll_speed is initialized.
    assert_eq!(run(0.0, Vec::new()), egui::Vec2::ZERO);
    let on_tick = run(
        1.0 / 60.0,
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -1.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        }],
    );
    assert_eq!(on_tick, egui::vec2(0.0, -App::WHEEL_SCROLL_STEP));
    for frame in 2..10 {
        let after = run(f64::from(frame) / 60.0, Vec::new());
        assert_eq!(
            after,
            egui::Vec2::ZERO,
            "frame {frame} must not add trailing scroll after wheel stopped"
        );
    }
}

/// A trackpad gesture keeps its pane while fastframe-scroll says it goes
/// on: a frame that is slow to draw is no pause, and the gesture's glide
/// stays with the pane too. A pause in the input itself ends the gesture.
#[cfg(target_os = "linux")]
#[test]
fn a_trackpad_gesture_keeps_its_pane_through_a_slow_frame_and_its_glide() {
    let mut app = app();
    let ctx = egui::Context::default();
    let run = |app: &mut App, time: f64, delta: egui::Vec2| {
        let events = if delta == egui::Vec2::ZERO {
            Vec::new()
        } else {
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta,
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            }]
        };
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.scrolling.apply(&ctx);
                app.route_scroll(&ctx);
            },
        );
        output.textures_delta.clear();
    };
    for frame in 0..6 {
        run(&mut app, f64::from(frame) / 60.0, egui::vec2(0.0, 30.0));
    }
    assert!(app.scrolling.from_trackpad());
    app.scroll_route.owner = Some(ScrollPane::Messages);
    // A frame that takes a quarter of a second to draw, 16 ms of input
    // time after the last: nothing about the gesture has changed.
    std::thread::sleep(Duration::from_millis(250));
    run(&mut app, 6.0 / 60.0, egui::Vec2::ZERO);
    assert!(
        !app.scrolling.gliding(),
        "a slow frame lets the gesture glide"
    );
    assert_eq!(
        app.scroll_route.owner,
        Some(ScrollPane::Messages),
        "a slow frame lets go of the gesture's pane"
    );
    // A pause in the input itself ends the gesture, which glides, still
    // with its pane.
    run(&mut app, 6.0 / 60.0 + 0.2, egui::Vec2::ZERO);
    assert!(app.scrolling.gliding(), "the lifted gesture glides");
    run(&mut app, 6.0 / 60.0 + 0.25, egui::Vec2::ZERO);
    assert_eq!(
        app.scroll_route.owner,
        Some(ScrollPane::Messages),
        "the glide lets go of the gesture's pane"
    );
    // Once the glide is over, the pane is free for the next gesture.
    let mut time = 6.0 / 60.0 + 0.25;
    while app.scrolling.gliding() && time < 10.0 {
        time += 1.0 / 60.0;
        run(&mut app, time, egui::Vec2::ZERO);
    }
    assert!(!app.scrolling.gliding(), "the glide stops");
    run(&mut app, time + 1.0, egui::Vec2::ZERO);
    assert_eq!(app.scroll_route.owner, None, "the next gesture picks");
}

/// The chat a link asked for can refuse to open: a locked chat outside
/// its folder stays shut, leaving the reader where they were. Its
/// template must not follow them there.
#[test]
fn a_template_does_not_land_in_another_chat() {
    let ctx = egui::Context::default();
    let mut app = app();
    let here = "here@s.whatsapp.net";
    let locked = "locked@s.whatsapp.net";
    app.chats.push(Chat::new(here.into(), "Here".into()));
    let mut shut = Chat::new(locked.into(), "Shut".into());
    shut.locked = true;
    app.chats.push(shut);
    app.open_chat = Some(here.into());

    app.apply(
        Action::PrefillComposer {
            chat: locked.into(),
            text: "This is not here".into(),
        },
        &ctx,
    );

    assert_eq!(app.open_chat.as_deref(), Some(here));
    assert!(
        app.composer.is_empty(),
        "the template stayed out of the open chat: {:?}",
        app.composer
    );
}

/// A link's template is a start, not something the reader left behind:
/// leaving the chat it filled must not store it as their draft.
#[test]
fn a_template_is_not_stored_as_a_draft() {
    let ctx = egui::Context::default();
    let mut app = app();
    let chat = "peer@s.whatsapp.net";
    let other = "other@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Peer".into()));
    app.chats.push(Chat::new(other.into(), "Other".into()));

    app.apply(
        Action::StartChat {
            dismiss_dialog: true,
            id: chat.into(),
            name: "Peer".into(),
        },
        &ctx,
    );
    app.apply(
        Action::PrefillComposer {
            chat: chat.into(),
            text: "Invoice 123 is attached".into(),
        },
        &ctx,
    );
    assert_eq!(app.composer, "Invoice 123 is attached");

    app.apply(Action::OpenChat(other.into()), &ctx);

    assert_eq!(
        app.drafts.get(chat),
        None,
        "the template became a draft: {:?}",
        app.drafts.get(chat)
    );
}

/// Every path that saves the composer has to know a template is not the
/// reader's text, not only the one that switches chats.
#[test]
fn a_template_is_not_saved_by_any_other_path_either() {
    for save in [
        // Closing the chat.
        "close", // Switching account parks the composer.
        "park",  // Locking or shutting down flushes it.
        "flush", // Hiding a locked chat stores it.
        "hide",
    ] {
        let ctx = egui::Context::default();
        let mut app = app();
        let chat = "peer@s.whatsapp.net";
        app.chats.push(Chat::new(chat.into(), "Peer".into()));
        app.apply(
            Action::StartChat {
                dismiss_dialog: true,
                id: chat.into(),
                name: "Peer".into(),
            },
            &ctx,
        );
        app.apply(
            Action::PrefillComposer {
                chat: chat.into(),
                text: "Invoice 123".into(),
            },
            &ctx,
        );

        match save {
            "close" => app.apply(Action::CloseChat, &ctx),
            "park" => app.park_composer(),
            "flush" => app.flush_open_draft(),
            "hide" => app.hide_locked_chat(chat),
            _ => unreachable!(),
        }

        assert_eq!(
            app.drafts.get(chat),
            None,
            "the {save} path stored the template as a draft: {:?}",
            app.drafts.get(chat)
        );
    }
}

/// The same paths must not delete a draft the reader did write, which is
/// the other half of the same rule.
#[test]
fn a_template_never_deletes_the_readers_draft() {
    let ctx = egui::Context::default();
    let mut app = app();
    let chat = "peer@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Peer".into()));
    app.apply(
        Action::StartChat {
            dismiss_dialog: true,
            id: chat.into(),
            name: "Peer".into(),
        },
        &ctx,
    );
    // The reader's draft arrives while the chat is open, as it does when
    // the archive answers after the window is up.
    app.drafts.insert(chat.into(), "Half written".into());
    app.composer = "Half written".into();

    app.apply(Action::CloseChat, &ctx);

    assert_eq!(
        app.drafts.get(chat).map(String::as_str),
        Some("Half written"),
        "the reader's own draft survived"
    );
}

/// A reply the reader armed is theirs to send: a template must not take
/// the composer and drop the quote with it.
#[test]
fn a_template_leaves_an_armed_reply_alone() {
    let ctx = egui::Context::default();
    let mut app = app();
    let chat = "peer@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Peer".into()));
    app.apply(
        Action::StartChat {
            dismiss_dialog: true,
            id: chat.into(),
            name: "Peer".into(),
        },
        &ctx,
    );
    app.reply_to = Some("m1".into());

    app.apply(
        Action::PrefillComposer {
            chat: chat.into(),
            text: "Invoice 123".into(),
        },
        &ctx,
    );

    assert_eq!(app.reply_to.as_deref(), Some("m1"), "the reply is kept");
    assert!(app.composer.is_empty(), "and the composer is untouched");
}

/// An edit of a template is the reader's own text, and is kept the way
/// any other unsent text is.
#[test]
fn an_edited_template_is_kept_as_a_draft() {
    let ctx = egui::Context::default();
    let mut app = app();
    let chat = "peer@s.whatsapp.net";
    let other = "other@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Peer".into()));
    app.chats.push(Chat::new(other.into(), "Other".into()));

    app.apply(
        Action::StartChat {
            dismiss_dialog: true,
            id: chat.into(),
            name: "Peer".into(),
        },
        &ctx,
    );
    app.apply(
        Action::PrefillComposer {
            chat: chat.into(),
            text: "Invoice 123".into(),
        },
        &ctx,
    );
    app.composer = "Invoice 123, paid".into();

    app.apply(Action::OpenChat(other.into()), &ctx);

    assert_eq!(
        app.drafts.get(chat).map(String::as_str),
        Some("Invoice 123, paid")
    );
}

/// Unsent text the reader wrote wins over a template: a link does not
/// replace what they were already going to send.
#[test]
fn a_template_leaves_the_readers_own_draft_alone() {
    let ctx = egui::Context::default();
    let mut app = app();
    let chat = "peer@s.whatsapp.net";
    let other = "other@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Peer".into()));
    app.chats.push(Chat::new(other.into(), "Other".into()));
    app.drafts.insert(chat.into(), "Half written".into());

    app.apply(
        Action::StartChat {
            dismiss_dialog: true,
            id: chat.into(),
            name: "Peer".into(),
        },
        &ctx,
    );
    app.apply(
        Action::PrefillComposer {
            chat: chat.into(),
            text: "Invoice 123".into(),
        },
        &ctx,
    );

    assert_eq!(app.composer, "Half written", "the draft is what is shown");

    // Opening the chat took the draft into the composer, as it does for
    // any chat. Leaving stores it back, and it is still the reader's.
    app.apply(Action::OpenChat(other.into()), &ctx);
    assert_eq!(
        app.drafts.get(chat).map(String::as_str),
        Some("Half written"),
        "the template did not become the stored draft"
    );
    app.apply(Action::OpenChat(chat.into()), &ctx);
    assert_eq!(app.composer, "Half written", "and it comes back");
}

/// A chat that is gone or emptied takes its confirmation with it: a modal
/// left behind for a chat that no longer exists still dispatches its
/// action, and after a remote clear that action would take what arrived
/// since.
#[test]
fn a_remote_removal_or_clear_closes_the_confirmation() {
    let mut app = app();
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let chat = "peer@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Peer".into()));

    app.dialog = Some(Dialog::ConfirmClearChat(chat.into()));
    events
        .send(Event::ChatCleared {
            chat: chat.into(),
            through: 100,
        })
        .unwrap();
    app.handle_events();
    assert!(
        app.dialog.is_none(),
        "a cleared chat closes its confirmation"
    );

    app.dialog = Some(Dialog::ConfirmClearChat(chat.into()));
    events
        .send(Event::ChatRemoved { chat: chat.into() })
        .unwrap();
    app.handle_events();
    assert!(
        app.dialog.is_none(),
        "a removed chat closes its confirmation"
    );
}

/// Demo and test runs share the machine with a linked WhatsappBro, whose real
/// taskbar badge they must not overwrite.
/// A background page is not an answer to a request the reader made.
/// Counting it as one would look like the phone missing, and back off the
/// next scroll by the miss cooldown.
#[test]
fn a_silent_page_does_not_count_against_the_phone() {
    let mut app = app();
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let chat = "peer@s.whatsapp.net";
    {
        let conversation = app.conversations.entry(chat.into()).or_default();
        conversation.fetching_phone = true;
        conversation.phone_misses = 2;
        conversation.complete = true;
    }

    events
        .send(Event::OlderFetched {
            chat: chat.into(),
            more: true,
            silent: true,
        })
        .unwrap();
    app.handle_events();

    let conversation = app.conversations.get(chat).expect("the chat");
    assert_eq!(
        conversation.phone_misses, 2,
        "a background page is not a miss"
    );
    assert!(
        !conversation.complete,
        "and it sends the view back to the archive, which holds the older messages the page just filed"
    );
    assert!(
        conversation.fetching_phone,
        "a background page leaves the reader's request in flight"
    );

    // A page the reader asked for still counts, and ends the wait.
    events
        .send(Event::OlderFetched {
            chat: chat.into(),
            more: false,
            silent: false,
        })
        .unwrap();
    app.handle_events();
    let conversation = app.conversations.get(chat).expect("the chat");
    assert_eq!(conversation.phone_misses, 3);
    assert!(conversation.phone_exhausted);
    assert!(!conversation.complete);
    assert!(!conversation.fetching_phone);
}

#[test]
fn the_tray_item_follows_keep_running_in_the_background() {
    assert!(super::wants_tray_item(true, true, false));
    // Off: no item, and so no menu-bar or panel icon (#457).
    assert!(!super::wants_tray_item(true, false, false));
    // Tests and demos have none, and one item is enough.
    assert!(!super::wants_tray_item(false, true, false));
    assert!(!super::wants_tray_item(true, true, true));
}

#[test]
fn the_tray_icon_is_monochrome_against_a_known_panel() {
    use fastframe_tray::IconColour;
    assert_eq!(super::tray_colour(Some(true)), IconColour::White);
    assert_eq!(super::tray_colour(Some(false)), IconColour::Black);
    assert_eq!(super::tray_colour(None), IconColour::Original);
}

#[test]
fn the_playing_clip_keeps_its_controls_in_other_chats() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.chats
        .push(Chat::new("1@s.whatsapp.net".into(), "Ada".into()));
    app.chats
        .push(Chat::new("2@s.whatsapp.net".into(), "Bob".into()));
    assert_eq!(app.voice_elsewhere(), None);
    app.player.hold_paused("clip");
    app.voice_clip_chat = Some("1@s.whatsapp.net".into());
    // Its own chat is on screen, and the bubble has the controls.
    app.open_chat = Some("1@s.whatsapp.net".into());
    assert_eq!(app.voice_elsewhere(), None);
    app.open_chat = Some("2@s.whatsapp.net".into());
    assert_eq!(
        app.voice_elsewhere(),
        Some(("1@s.whatsapp.net".into(), "clip".into()))
    );
    assert_eq!(app.voice_chat_title("1@s.whatsapp.net"), "Ada");
    app.chat_mut("1@s.whatsapp.net").unwrap().locked = true;
    assert_eq!(app.voice_chat_title("1@s.whatsapp.net"), "Locked chat");
    app.apply(Action::StopVoice, &ctx);
    assert_eq!(app.voice_elsewhere(), None);
}

#[test]
fn a_windows_tray_click_hides_a_window_in_front_and_shows_one_behind() {
    let mut app = app();
    let start = Instant::now();
    let later = |millis| start + Duration::from_millis(millis);
    // Open behind other windows: brought up.
    assert!(matches!(app.tray_click(start), Some(Action::ShowWindow)));
    // The second release of that click, on the window it just showed.
    app.has_focus = true;
    assert!(app.tray_click(later(200)).is_none());
    // In front, with the press having taken the focus just before.
    app.has_focus = false;
    app.focus_left = Some(later(900));
    assert!(matches!(
        app.tray_click(later(1000)),
        Some(Action::HideWindow)
    ));
    // Hidden meanwhile: however recently it had the focus, it comes back.
    app.window_hidden = true;
    assert!(matches!(
        app.tray_click(later(1600)),
        Some(Action::ShowWindow)
    ));
    // Left long ago for another window: brought up, not hidden.
    app.window_hidden = false;
    assert!(matches!(
        app.tray_click(later(2600)),
        Some(Action::ShowWindow)
    ));
}

#[test]
fn demo_and_test_runs_do_not_publish_a_taskbar_badge() {
    let app = app();
    assert!(app.badge.is_none());
    #[cfg(target_os = "windows")]
    assert!(app.taskbar_badge_count().is_none());
}

/// Every account reconnects when the system reports a wake, and a sleep
/// is answered at once, with the settings saved.
#[test]
fn a_wake_reconnects_every_account_and_a_sleep_saves_first() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    app.power.send(fastframe_power::Event::Resumed);
    app.handle_power();
    assert!(matches!(commands.try_recv(), Ok(Command::Resumed)));
    assert!(commands.try_recv().is_err(), "once per wake");

    app.settings_dirty = true;
    let ack = fastframe_power::Ack::default();
    app.power.send(fastframe_power::Event::Suspending(ack));
    app.handle_power();
    assert!(!app.settings_dirty, "saved before sleeping");
    assert!(commands.try_recv().is_err());
}

/// A settings save hands its bytes to the file writer and returns while
/// the disk is still busy, so the window never waits for it.
#[test]
fn a_settings_save_does_not_wait_for_the_disk() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _events) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(gate);
    let (written, writes) = std::sync::mpsc::channel();
    app.files = fastframe_file::Writer::with_write(move |path, contents, access| {
        gate.lock().unwrap().recv().unwrap();
        written
            .send((path.to_owned(), contents.to_vec(), access))
            .unwrap();
        Ok(())
    });
    app.settings.check_for_updates = false;
    app.save_settings();
    assert!(writes.try_recv().is_err(), "nothing written yet");
    release.send(()).unwrap();
    assert!(app.files.flush(Duration::from_secs(10)));
    let (path, contents, access) = writes.try_recv().expect("written after the flush");
    assert_eq!(path, app.dirs.settings_file());
    assert_eq!(access, fastframe_file::Access::Default);
    let saved: serde_json::Value = serde_json::from_slice(&contents).unwrap();
    assert_eq!(saved["check_for_updates"], false);
}

/// Settings and account settings waiting for their save are on the disk
/// by the time a sleep is acknowledged, and again when the app quits.
#[test]
fn sleeping_and_quitting_wait_for_the_settings_to_reach_the_disk() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _events) = App::headless(AppDirs::under(root.path()), Settings::default());
    app.settings.check_for_updates = false;
    app.mark_settings_dirty();
    app.account_mut().settings.history_prefetch = true;
    app.account_mut().mark_settings_dirty();
    app.power.send(fastframe_power::Event::Suspending(
        fastframe_power::Ack::default(),
    ));
    app.handle_power();
    assert!(!Settings::load(&app.dirs.settings_file()).check_for_updates);
    let account_file = app.account().dirs.settings_file();
    assert!(crate::settings::AccountSettings::load(&account_file).history_prefetch);

    app.settings.check_for_updates = true;
    app.mark_settings_dirty();
    app.shutdown();
    assert!(Settings::load(&app.dirs.settings_file()).check_for_updates);
}

/// The window's geometry is remembered in the logic pass, which eframe
/// runs for a minimized window too, and only a change marks the settings
/// for saving.
#[test]
fn the_logic_pass_remembers_the_window_geometry() {
    let mut app = app();
    let ctx = egui::Context::default();
    let run = |app: &mut App, rect: egui::Rect| {
        let mut input = egui::RawInput::default();
        let info = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        info.inner_rect = Some(rect);
        info.outer_rect = Some(rect.expand(4.0));
        info.maximized = Some(false);
        let mut output = ctx.run_ui(input, |ui| app.window_logic(ui.ctx()));
        output.textures_delta.clear();
    };
    let rect = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(1280.0, 800.0));
    run(&mut app, rect);
    assert!(app.settings_dirty);
    assert_eq!(
        (app.settings.window_width, app.settings.window_height),
        (Some(1280.0), Some(800.0))
    );

    app.settings_dirty = false;
    run(&mut app, rect);
    assert!(!app.settings_dirty, "nothing changed, nothing to save");
}

/// A short chat asks the phone by itself; only the reader scrolling to
/// the top makes a request theirs, so only then may a silent phone be
/// reported (#325). Scrolling up during an automatic request claims it
/// once rather than asking twice.
#[test]
fn only_the_reader_scrolling_up_asks_the_phone_explicitly() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    app.link = LinkStatus::Connected;
    let chat = "4915700000003@s.whatsapp.net";
    let conversation = app.conversations.entry(chat.into()).or_default();
    conversation.merge(vec![message(chat, "m1", 100)], false);
    conversation.complete = true;
    let mut asked = || {
        std::iter::from_fn(|| commands.try_recv().ok())
            .filter_map(|command| match command {
                Command::FetchOlder { explicit, .. } => Some(explicit),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    app.load_older(chat, false);
    assert_eq!(asked(), [false]);
    app.load_older(chat, false);
    assert_eq!(asked(), [false; 0], "one request at a time");
    app.load_older(chat, true);
    assert_eq!(asked(), [true], "the reader claims the waiting request");
    app.load_older(chat, true);
    assert_eq!(asked(), [false; 0], "and only once");

    events
        .send(Event::OlderFetched {
            chat: chat.into(),
            more: false,
            silent: false,
        })
        .unwrap();
    app.handle_events();
    assert!(!app.conversations[chat].phone_explicit);
    app.load_older(chat, true);
    assert_eq!(
        asked(),
        [false; 0],
        "a chat at its start is not asked again"
    );
}
