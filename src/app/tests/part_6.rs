use super::*;


#[test]
fn sending_a_spot_closes_the_dialog_and_a_refusal_brings_it_back() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.dialog = Some(Dialog::SendLocation(chat.into()));
    app.location_draft = "-23.5505, -46.6333".into();
    app.apply(
        Action::SendLocation {
            chat: chat.into(),
            latitude: -23.5505,
            longitude: -46.6333,
            quoting: None,
        },
        &egui::Context::default(),
    );
    let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
    assert!(sent.iter().any(|command| matches!(command,
        Command::SendLocation { latitude, longitude, .. }
            if *latitude == -23.5505 && *longitude == -46.6333)));
    assert_eq!(app.dialog, None, "the dialog closes over the spot");
    assert!(app.location_draft.is_empty(), "and forgets it");

    // A refusal sends the spot back to the dialog, which is the only place
    // it can be held: the composer takes text.
    events
        .send(refused(
            chat,
            None,
            Unsent::Location {
                latitude: -23.5505,
                longitude: -46.6333,
            },
            Refusal::Offline,
        ))
        .unwrap();
    app.handle_events();
    assert_eq!(app.dialog, Some(Dialog::SendLocation(chat.into())));
    assert_eq!(app.location_draft, "-23.55050, -46.63330");
}

/// A refusal that arrives late never replaces a dialog opened since, and
/// never drops the spot: it goes to the chat's composer or draft as text.
#[test]
fn a_late_location_refusal_keeps_newer_state_and_the_spot() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (backend, _commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let chat = "fixture@s.whatsapp.net";
    let other = "other@s.whatsapp.net";
    let spot = Unsent::Location {
        latitude: -23.5505,
        longitude: -46.6333,
    };

    // The reader opened a second location dialog and typed another spot.
    app.open_chat = Some(chat.into());
    app.dialog = Some(Dialog::SendLocation(chat.into()));
    app.location_draft = "51.5074, -0.1278".into();
    events
        .send(refused(chat, None, spot.clone(), Refusal::Offline))
        .unwrap();
    app.handle_events();
    assert_eq!(app.dialog, Some(Dialog::SendLocation(chat.into())));
    assert_eq!(
        app.location_draft, "51.5074, -0.1278",
        "the newer spot stays"
    );
    assert_eq!(
        app.composer, "-23.55050, -46.63330",
        "the refused one waits"
    );

    // The reader moved to another chat: the spot waits in its own draft.
    app.dialog = None;
    app.composer.clear();
    app.open_chat = Some(other.into());
    events
        .send(refused(chat, None, spot, Refusal::Offline))
        .unwrap();
    app.handle_events();
    assert_eq!(app.dialog, None);
    assert_eq!(
        app.drafts.get(chat).map(String::as_str),
        Some("-23.55050, -46.63330")
    );
}

#[test]
fn a_refused_text_reply_returns_to_the_composer_with_its_reply() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.reply_to = Some("original".into());
    app.apply(
        Action::SendText {
            chat: chat.into(),
            text: "Reply fixture".into(),
            quoting: app.reply_to.clone(),
        },
        &egui::Context::default(),
    );
    assert!(app.reply_to.is_none());
    let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
    assert!(sent.iter().any(|command| matches!(command,
        Command::SendText { quoting: Some(id), .. } if id.id == "original")));
    events
        .send(refused(
            chat,
            Some("original"),
            Unsent::Text("Reply fixture".into()),
            Refusal::QuoteUnavailable,
        ))
        .unwrap();
    app.handle_events();
    assert_eq!(app.composer, "Reply fixture");
    assert_eq!(
        app.reply_to.as_deref(),
        Some("original"),
        "the reply is re-armed"
    );
    assert!(app.focus_composer);
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(command,
            Command::SaveDraft { chat: saved, text } if saved == chat && text == "Reply fixture")),
        "the returned text is a draft again"
    );
    assert!(error_toasts(&app)[0].contains("replying to"));
    // Text typed since is not overwritten by a later refusal.
    app.composer = "Newer draft".into();
    events
        .send(refused(
            chat,
            None,
            Unsent::Text("Older text".into()),
            Refusal::Offline,
        ))
        .unwrap();
    app.handle_events();
    assert_eq!(app.composer, "Newer draft");
    assert!(error_toasts(&app)[1].contains("not connected"));
}

/// Checks that sending a quoted reply preserves the loaded transcript rather than dropping older rows.
#[test]
fn sending_a_reply_keeps_older_messages_in_view() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.at_bottom = false;
    app.scroll_to_bottom = false;

    app.apply(
        Action::SendText {
            chat: chat.into(),
            text: "Reply fixture".into(),
            quoting: Some("older-message".into()),
        },
        &egui::Context::default(),
    );

    assert!(!app.scroll_to_bottom, "the older position stays selected");
    assert!(!app.at_bottom, "sending does not pretend the view moved");
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
            command,
            Command::SendText { quoting: Some(id), .. } if id.id == "older-message"
        ))
    );

    app.at_bottom = true;
    app.scroll_to_bottom = false;
    app.apply(
        Action::SendText {
            chat: chat.into(),
            text: "Latest fixture".into(),
            quoting: None,
        },
        &egui::Context::default(),
    );

    assert!(
        app.scroll_to_bottom,
        "a reader at the newest edge keeps following outgoing messages"
    );
    assert!(app.at_bottom);
}

/// A link typed in the composer is asked for once the text has rested
/// for half a second, and not before.
#[test]
fn composer_preview_link_in_composer_requests_preview_after_pause() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    app.chats
        .push(Chat::new(PREVIEW_CHAT.into(), "Fixture".into()));
    app.open_chat(PREVIEW_CHAT.into());
    let ctx = egui::Context::default();
    composer_undo_boundary_frame(&mut app, &ctx, 0.0, vec![]);
    composer_undo_boundary_frame(
        &mut app,
        &ctx,
        0.1,
        vec![egui::Event::Text("hi https://ex.com/a".into())],
    );
    assert_eq!(app.composer, "hi https://ex.com/a");
    composer_undo_boundary_frame(&mut app, &ctx, 0.3, vec![]);
    composer_undo_boundary_frame(&mut app, &ctx, 0.55, vec![]);
    assert!(
        preview_fetches(&mut commands).is_empty(),
        "not before the pause"
    );
    composer_undo_boundary_frame(&mut app, &ctx, 0.65, vec![]);
    composer_undo_boundary_frame(&mut app, &ctx, 1.5, vec![]);
    composer_undo_boundary_frame(&mut app, &ctx, 3.0, vec![]);
    assert_eq!(
        preview_fetches(&mut commands),
        [PREVIEW_URL],
        "exactly once"
    );
}

/// The state check asks the window back for the end of the pause, so no
/// frame has to come by chance and none spins in between.
#[test]
fn composer_preview_pause_asks_for_a_frame_at_its_end() {
    let (mut app, _commands, _events) = composer_preview_app();
    app.composer = "hi https://ex.com/a".into();
    let wait = app.watch_link_preview(1.0).unwrap();
    assert!((wait.as_secs_f64() - 0.5).abs() < 1e-6, "{wait:?}");
    let wait = app.watch_link_preview(1.2).unwrap();
    assert!((wait.as_secs_f64() - 0.3).abs() < 1e-6, "{wait:?}");
    assert_eq!(app.watch_link_preview(1.5), None);
    assert_eq!(app.watch_link_preview(1.6), None, "nothing to wait for");
}

#[test]
fn composer_preview_ready_preview_is_sent() {
    let (mut app, mut commands, events) = composer_preview_app();
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
    assert_eq!(app.current_preview(), None, "still loading");
    events
        .send(Event::LinkPreview {
            url: PREVIEW_URL.into(),
            preview: Some(composed_preview(PREVIEW_URL)),
        })
        .unwrap();
    app.handle_events();
    assert_eq!(app.current_preview(), Some(&composed_preview(PREVIEW_URL)));
    send_composer(&mut app);
    assert_eq!(
        sent_preview(&mut commands),
        Some(Some(composed_preview(PREVIEW_URL)))
    );
    assert!(app.composer_preview.is_none(), "the card went with it");
}

/// A page with nothing to show leaves no card, and is not asked again.
#[test]
fn composer_preview_failed_fetch_shows_nothing() {
    let (mut app, mut commands, events) = composer_preview_app();
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    events
        .send(Event::LinkPreview {
            url: PREVIEW_URL.into(),
            preview: None,
        })
        .unwrap();
    app.handle_events();
    assert_eq!(app.current_preview(), None);
    rest_on(&mut app, "hi https://ex.com/a again", 1.0);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
    send_composer(&mut app);
    assert_eq!(sent_preview(&mut commands), Some(None));
}

#[test]
fn composer_preview_dismissed_preview_is_not_sent() {
    let (mut app, mut commands, events) = composer_preview_app();
    let arrive = |url: &str| {
        events
            .send(Event::LinkPreview {
                url: url.into(),
                preview: Some(composed_preview(url)),
            })
            .unwrap();
    };
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    arrive(PREVIEW_URL);
    app.handle_events();
    app.apply(Action::DismissLinkPreview, &egui::Context::default());
    assert_eq!(app.current_preview(), None);
    send_composer(&mut app);
    assert_eq!(sent_preview(&mut commands), Some(None));

    // Dismissing is for that link only: sent, it is offered again, and
    // another link in the same text brings a card of its own.
    rest_on(&mut app, "hi https://ex.com/a", 1.0);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
    arrive(PREVIEW_URL);
    app.handle_events();
    app.apply(Action::DismissLinkPreview, &egui::Context::default());
    rest_on(&mut app, "hi https://ex.com/a, see", 2.0);
    assert!(preview_fetches(&mut commands).is_empty(), "still dismissed");
    assert_eq!(app.current_preview(), None);
    rest_on(&mut app, "hi https://ex.com/b", 3.0);
    assert_eq!(preview_fetches(&mut commands), ["https://ex.com/b"]);
    arrive("https://ex.com/b");
    app.handle_events();
    assert_eq!(
        app.current_preview(),
        Some(&composed_preview("https://ex.com/b"))
    );
}

#[test]
fn composer_preview_sending_while_loading_sends_plain() {
    let (mut app, mut commands, events) = composer_preview_app();
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
    send_composer(&mut app);
    assert_eq!(sent_preview(&mut commands), Some(None), "sent at once");
    // The answer that comes after has nothing to go with.
    events
        .send(Event::LinkPreview {
            url: PREVIEW_URL.into(),
            preview: Some(composed_preview(PREVIEW_URL)),
        })
        .unwrap();
    app.handle_events();
    assert_eq!(app.current_preview(), None);
    assert!(app.composer_preview.is_none());
}

#[test]
fn composer_preview_late_result_ignored_in_other_chat() {
    let (mut app, mut commands, events) = composer_preview_app();
    let other = "other@s.whatsapp.net";
    app.chats.push(Chat::new(other.into(), "Other".into()));
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
    // The reader moves to another chat holding the same link.
    app.open_chat = Some(other.into());
    app.composer = "also https://ex.com/a".into();
    app.watch_link_preview(1.0);
    let arrive = || {
        events
            .send(Event::LinkPreview {
                url: PREVIEW_URL.into(),
                preview: Some(composed_preview(PREVIEW_URL)),
            })
            .unwrap();
    };
    arrive();
    app.handle_events();
    assert_eq!(app.current_preview(), None, "the first chat's answer");
    app.watch_link_preview(1.6);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL], "its own");
    assert_eq!(app.current_preview(), None);
    arrive();
    app.handle_events();
    assert_eq!(app.current_preview(), Some(&composed_preview(PREVIEW_URL)));
    // And back in the first chat, nothing of the other's shows.
    app.open_chat = Some(PREVIEW_CHAT.into());
    app.composer = "hi https://ex.com/a".into();
    assert_eq!(app.current_preview(), None);
}

#[test]
fn composer_preview_hidden_account_result_ignored() {
    let (mut app, mut commands, _events) = composer_preview_app();
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
    app.events_hidden = true;
    app.apply_backend_event(
        Event::LinkPreview {
            url: PREVIEW_URL.into(),
            preview: Some(composed_preview(PREVIEW_URL)),
        },
        false,
    );
    app.events_hidden = false;
    assert_eq!(app.current_preview(), None);
}

/// An answer dropped while its account was hidden does not leave the
/// card loading: back on the account, the pause asks again.
#[test]
fn composer_preview_hidden_account_result_is_asked_again() {
    let (mut app, mut commands, _events) = composer_preview_app();
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
    app.events_hidden = true;
    app.apply_backend_event(
        Event::LinkPreview {
            url: PREVIEW_URL.into(),
            preview: Some(composed_preview(PREVIEW_URL)),
        },
        false,
    );
    app.events_hidden = false;
    app.watch_link_preview(1.0);
    app.watch_link_preview(1.6);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
}

/// A hidden account's dropped answer leaves the card and pause of the
/// account on screen alone.
#[test]
fn composer_preview_hidden_answer_leaves_other_account_alone() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _hidden_commands) = two_accounts(directory.path());
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    app.chats
        .push(Chat::new(PREVIEW_CHAT.into(), "Fixture".into()));
    app.open_chat = Some(PREVIEW_CHAT.into());
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
    // Typing again starts a pause that is still running.
    app.composer = "hi https://ex.com/a!".into();
    app.watch_link_preview(2.0);
    let (card, seen, typed_at) = (
        app.composer_preview.clone(),
        app.preview_seen.clone(),
        app.preview_typed_at,
    );
    assert!(typed_at.is_some());
    // The other account's answer, applied the way `handle_events` does.
    app.active = 1;
    app.events_hidden = true;
    app.apply_backend_event(
        Event::LinkPreview {
            url: PREVIEW_URL.into(),
            preview: Some(composed_preview(PREVIEW_URL)),
        },
        false,
    );
    app.events_hidden = false;
    app.active = 0;
    assert_eq!(app.composer_preview, card);
    assert_eq!(app.preview_seen, seen);
    assert_eq!(app.preview_typed_at, typed_at);
    app.watch_link_preview(2.6);
    assert!(preview_fetches(&mut commands).is_empty(), "asked once");
}

/// A caption never gets a card: with attachments staged nothing is
/// fetched, and taking them away lets the link be asked for afresh.
#[test]
fn composer_preview_staged_attachment_requests_nothing() {
    let (mut app, mut commands, _events) = composer_preview_app();
    app.pending.push(Staged {
        id: 1,
        item: Pending::File("a.png".into()),
        preview: None,
    });
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    assert!(preview_fetches(&mut commands).is_empty());
    assert!(app.composer_preview.is_none());
    app.pending.clear();
    app.watch_link_preview(2.0);
    app.watch_link_preview(2.6);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
}

/// A dismissed card stays dismissed while attachments come and go.
#[test]
fn composer_preview_dismissal_survives_staged_attachments() {
    let (mut app, mut commands, _events) = composer_preview_app();
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
    app.composer_preview.as_mut().unwrap().state = LinkPreviewState::Dismissed;
    app.pending.push(Staged {
        id: 1,
        item: Pending::File("a.png".into()),
        preview: None,
    });
    app.watch_link_preview(1.0);
    app.watch_link_preview(1.6);
    app.pending.clear();
    app.watch_link_preview(2.0);
    app.watch_link_preview(2.6);
    assert!(preview_fetches(&mut commands).is_empty());
    assert_eq!(
        app.composer_preview.as_ref().map(|card| &card.state),
        Some(&LinkPreviewState::Dismissed)
    );
    assert_eq!(app.current_preview(), None);
    send_composer(&mut app);
    assert_eq!(sent_preview(&mut commands), Some(None));
}

#[test]
fn composer_preview_disabled_setting_requests_nothing() {
    let (mut app, mut commands, events) = composer_preview_app();
    app.link_previews_disabled = true;
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    assert!(preview_fetches(&mut commands).is_empty());
    events
        .send(Event::LinkPreview {
            url: PREVIEW_URL.into(),
            preview: Some(composed_preview(PREVIEW_URL)),
        })
        .unwrap();
    app.handle_events();
    assert!(app.composer_preview.is_none());
    assert_eq!(app.current_preview(), None);
    send_composer(&mut app);
    assert_eq!(sent_preview(&mut commands), Some(None));
}

/// The phone's setting turning on drops a card already shown, and an
/// answer still on its way when it does.
#[test]
fn composer_preview_setting_turned_on_drops_the_card() {
    let (mut app, mut commands, events) = composer_preview_app();
    let arrive = || {
        events
            .send(Event::LinkPreview {
                url: PREVIEW_URL.into(),
                preview: Some(composed_preview(PREVIEW_URL)),
            })
            .unwrap();
    };
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    arrive();
    app.handle_events();
    assert!(app.current_preview().is_some());
    events.send(Event::LinkPreviewsDisabled(true)).unwrap();
    app.handle_events();
    assert!(app.composer_preview.is_none());
    assert_eq!(app.current_preview(), None);

    events.send(Event::LinkPreviewsDisabled(false)).unwrap();
    app.handle_events();
    rest_on(&mut app, "hi https://ex.com/a again", 1.0);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL, PREVIEW_URL]);
    events.send(Event::LinkPreviewsDisabled(true)).unwrap();
    arrive();
    app.handle_events();
    assert_eq!(app.current_preview(), None);
    send_composer(&mut app);
    assert_eq!(sent_preview(&mut commands), Some(None));
}

#[test]
fn composer_preview_editing_never_previews() {
    let (mut app, mut commands, _events) = composer_preview_app();
    app.editing = Some("edited-message".into());
    rest_on(&mut app, "hi https://ex.com/a", 0.0);
    assert!(preview_fetches(&mut commands).is_empty());
    send_composer(&mut app);
    let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
    assert!(
        sent.iter().any(|command| matches!(command,
            Command::EditText { chat, id, text, mentions }
                if chat == PREVIEW_CHAT && id == "edited-message"
                    && text == "hi https://ex.com/a" && mentions.is_empty())),
        "{sent:?}"
    );
    assert!(
        !sent
            .iter()
            .any(|command| matches!(command, Command::SendText { .. }))
    );
}

/// The card sits above the composer's pill; its X dismisses it.
#[test]
fn composer_preview_card_is_drawn_above_the_pill_and_dismissed() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    app.chats
        .push(Chat::new(PREVIEW_CHAT.into(), "Fixture".into()));
    app.open_chat(PREVIEW_CHAT.into());
    let ctx = egui::Context::default();
    let card = |ctx: &egui::Context| {
        ctx.data(|data| {
            data.get_temp::<egui::Rect>(crate::ui::conversation::link_preview_strip_id())
        })
    };
    composer_undo_boundary_frame(&mut app, &ctx, 0.0, vec![]);
    app.composer = "hi https://ex.com/a".into();
    composer_undo_boundary_frame(&mut app, &ctx, 0.1, vec![]);
    composer_undo_boundary_frame(&mut app, &ctx, 0.7, vec![]);
    assert_eq!(preview_fetches(&mut commands), [PREVIEW_URL]);
    composer_undo_boundary_frame(&mut app, &ctx, 0.8, vec![]);
    assert!(card(&ctx).is_some(), "loading shows a quiet card");
    events
        .send(Event::LinkPreview {
            url: PREVIEW_URL.into(),
            preview: Some(crate::model::ComposedPreview {
                // Not a picture egui can read, but it holds the card's room.
                thumbnail: Some(vec![0; 4]),
                ..composed_preview(PREVIEW_URL)
            }),
        })
        .unwrap();
    app.handle_events();
    ctx.data_mut(|data| {
        data.remove::<egui::Rect>(crate::ui::conversation::link_preview_strip_id())
    });
    composer_undo_boundary_frame(&mut app, &ctx, 0.9, vec![]);
    let strip = card(&ctx).expect("the ready card");
    let pill = ctx
        .data(|data| data.get_temp::<egui::Rect>(crate::ui::conversation::composer_pill_id()))
        .unwrap();
    assert!(strip.bottom() <= pill.top(), "{strip:?} above {pill:?}");
    assert!(strip.height() >= 64.0, "room for the thumbnail: {strip:?}");
    let close = ctx
        .data(|data| data.get_temp::<egui::Rect>(egui::Id::new("link-preview-dismiss")))
        .unwrap();
    let at = close.center();
    composer_undo_boundary_frame(
        &mut app,
        &ctx,
        1.0,
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    composer_undo_boundary_frame(
        &mut app,
        &ctx,
        1.05,
        vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(app.current_preview(), None, "dismissed");
    assert_eq!(app.composer, "hi https://ex.com/a", "the text stays");
    ctx.data_mut(|data| {
        data.remove::<egui::Rect>(crate::ui::conversation::link_preview_strip_id())
    });
    composer_undo_boundary_frame(&mut app, &ctx, 1.1, vec![]);
    assert!(card(&ctx).is_none(), "a dismissed card is not drawn");
}

#[test]
fn a_refused_text_for_another_chat_becomes_its_draft() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    app.open_chat = Some("other@s.whatsapp.net".into());
    app.composer = "Other chat's text".into();
    let chat = "fixture@s.whatsapp.net";
    events
        .send(refused(
            chat,
            Some("original"),
            Unsent::Text("Reply fixture".into()),
            Refusal::QuoteUnavailable,
        ))
        .unwrap();
    app.handle_events();
    assert_eq!(app.composer, "Other chat's text");
    assert!(
        app.reply_to.is_none(),
        "no reply is armed in the wrong chat"
    );
    assert_eq!(
        app.drafts.get(chat).map(String::as_str),
        Some("Reply fixture")
    );
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(command,
            Command::SaveDraft { chat: saved, text } if saved == chat && text == "Reply fixture"))
    );
    // A draft the chat already has is kept.
    events
        .send(refused(
            chat,
            None,
            Unsent::Text("Later text".into()),
            Refusal::Offline,
        ))
        .unwrap();
    app.handle_events();
    assert_eq!(
        app.drafts.get(chat).map(String::as_str),
        Some("Reply fixture")
    );
}

/// Checks that attachment and GIF refusals restore the same quote alongside their unsent media.
#[test]
/// Attachment and GIF sends preserve replies and restore their drafts when refused.
fn attachments_and_gifs_carry_the_reply_and_come_back_when_refused() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.reply_to = Some("original".into());
    app.stage(Pending::Picture {
        width: 1,
        height: 1,
        rgba: std::sync::Arc::new(vec![1, 2, 3, 4]),
        texture: None,
    });
    app.stage(Pending::File("/fixture/a.pdf".into()));
    app.apply(
        Action::SendPending {
            account: app.account().id.clone(),
            mentions: app.composer_mentions.clone(),
            chat: chat.into(),
            caption: "Caption fixture".into(),
        },
        &ctx,
    );
    let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
    // Only the first attachment, which carries the caption, is the reply.
    assert!(matches!(
        sent.as_slice(),
        [
            Command::SaveDraft { text, .. },
            Command::SendImage { quoting: Some(id), caption: Some(_), .. },
            Command::SendFiles { quoting: None, caption: None, .. },
        ] if id.id == "original" && text.is_empty()
    ));
    assert!(app.reply_to.is_none());
    assert!(app.pending.is_empty());
    app.reply_to = Some("original".into());
    app.apply(
        Action::SendGif(Gif {
            id: "fixture".into(),
            still: None,
            animated: None,
            animated_source: None,
            mp4: "https://example.invalid/fixture.mp4".into(),
            width: 2,
            height: 2,
        }),
        &ctx,
    );
    assert!(app.reply_to.is_none());
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(command,
            Command::SendGif { quoting: Some(id), .. } if id.id == "original"))
    );
    // Refused attachments return to the composer with their caption.
    for unsent in [
        Unsent::Image {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 4],
            view_once: false,
            caption: Some("Caption fixture".into()),
        },
        Unsent::Files {
            paths: vec!["/fixture/a.pdf".into()],
            documents: false,
            view_once: false,
            caption: None,
        },
        Unsent::Gif,
    ] {
        events
            .send(refused(
                chat,
                Some("original"),
                unsent,
                Refusal::QuoteUnavailable,
            ))
            .unwrap();
    }
    app.handle_events();
    assert!(matches!(
        app.pending.as_slice(),
        [
            Staged { item: Pending::Picture { width: 1, height: 1, .. }, .. },
            Staged { item: Pending::File(path), .. }
        ] if path == std::path::Path::new("/fixture/a.pdf")
    ));
    assert_eq!(app.composer, "Caption fixture");
    assert_eq!(app.reply_to.as_deref(), Some("original"));
    // Repeats of one error share a toast.
    assert_eq!(error_toasts(&app).len(), 1);
}

#[test]
fn a_pasted_photo_can_be_sent_view_once_and_keeps_the_choice_in_its_draft() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = App::headless(AppDirs::under(directory.path()), Settings::default()).0;
    let chat = "fixture@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Fixture".into()));
    app.open_chat(chat.into());
    app.stage(Pending::Picture {
        width: 1,
        height: 1,
        rgba: std::sync::Arc::new(vec![1, 2, 3, 4]),
        texture: None,
    });
    assert!(app.pending_supports_view_once());
    let ctx = egui::Context::default();
    app.apply(Action::SetPendingViewOnce(true), &ctx);
    assert!(app.pending_view_once);

    app.park_composer();
    assert!(app.attachment_drafts[chat].view_once);
    app.restore_composer();
    assert!(app.pending_view_once);

    // Extra attachments cannot silently switch the photo back to normal
    // media. The choice stays until the draft is valid again or disabled.
    app.stage(Pending::File("notes.pdf".into()));
    assert!(app.pending_view_once);
    app.apply(Action::RemovePending(1), &ctx);
    assert!(app.pending_view_once);

    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let account = app.account().id.clone();
    app.send_pending(account, chat.into(), "Caption".into(), Vec::new());
    let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
    assert!(sent.iter().any(|command| matches!(command,
        Command::SendImage { chat: sent_chat, view_once: true, caption: Some(caption), .. }
            if sent_chat == chat && caption == "Caption")));
    assert!(app.pending.is_empty());
    assert!(!app.pending_view_once);
}

#[test]
fn one_supported_photo_file_can_be_sent_view_once() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = App::headless(AppDirs::under(directory.path()), Settings::default()).0;
    let chat = "fixture@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Fixture".into()));
    app.open_chat(chat.into());
    app.stage(Pending::File("photo.png".into()));
    assert!(app.pending_supports_view_once());
    let ctx = egui::Context::default();
    app.apply(Action::SetPendingViewOnce(true), &ctx);

    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let account = app.account().id.clone();
    app.send_pending(account, chat.into(), String::new(), Vec::new());
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(command,
        Command::SendFiles { paths, documents: false, view_once: true, .. }
            if paths == [PathBuf::from("photo.png")]))
    );
}

#[test]
fn a_refused_view_once_photo_returns_to_its_chat_with_caption_and_quote() {
    for away in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = App::headless(AppDirs::under(directory.path()), Settings::default()).0;
        let chat = "fixture@s.whatsapp.net";
        let other = "other@s.whatsapp.net";
        app.chats.push(Chat::new(chat.into(), "Fixture".into()));
        app.chats.push(Chat::new(other.into(), "Other".into()));
        app.open_chat(if away { other } else { chat }.into());
        app.send_refused(
            chat.into(),
            Some("original".into()),
            Unsent::Files {
                paths: vec!["photo.png".into()],
                documents: false,
                view_once: true,
                caption: Some("Caption fixture".into()),
            },
            Refusal::Offline,
        );
        if away {
            assert!(app.pending.is_empty());
            assert!(!app.pending_view_once);
            assert!(app.attachment_drafts[chat].view_once);
            app.open_chat(chat.into());
        }
        assert!(app.pending_view_once);
        assert_eq!(app.pending.len(), 1);
        assert_eq!(app.composer, "Caption fixture");
        assert_eq!(app.reply_to.as_deref(), Some("original"));
    }
}

#[test]
fn a_refused_view_once_photo_cannot_be_downgraded_when_new_attachments_exist() {
    for away in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = App::headless(AppDirs::under(directory.path()), Settings::default()).0;
        let chat = "fixture@s.whatsapp.net";
        let other = "other@s.whatsapp.net";
        app.chats.push(Chat::new(chat.into(), "Fixture".into()));
        app.chats.push(Chat::new(other.into(), "Other".into()));
        app.open_chat(chat.into());
        app.stage(Pending::Document("notes.pdf".into()));
        app.stage(Pending::Document("second.pdf".into()));
        if away {
            app.open_chat(other.into());
        }
        app.send_refused(
            chat.into(),
            None,
            Unsent::Files {
                paths: vec!["photo.png".into()],
                documents: false,
                view_once: true,
                caption: Some("Caption fixture".into()),
            },
            Refusal::Offline,
        );
        if away {
            app.open_chat(chat.into());
        }
        let (backend, mut commands) = Backend::recording();
        app.backend = backend;
        // The view takes the caption before submitting SendPending.
        let caption = std::mem::take(&mut app.composer);
        app.send_pending(app.account().id.clone(), chat.into(), caption, vec![]);
        assert!(
            !std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
                command,
                Command::SendFiles { .. } | Command::SendImage { .. }
            ))
        );
        assert_eq!(app.pending.len(), 3);
        assert!(app.pending_view_once);
        assert_eq!(app.composer, "Caption fixture");
        assert!(!error_toasts(&app).is_empty());

        // Removing only one extra does not silently clear the choice.
        app.apply(Action::RemovePending(0), &egui::Context::default());
        assert!(app.pending_view_once);
        let caption = std::mem::take(&mut app.composer);
        app.send_pending(app.account().id.clone(), chat.into(), caption, vec![]);
        assert!(
            !std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
                command,
                Command::SendFiles { .. } | Command::SendImage { .. }
            ))
        );
        assert_eq!(app.composer, "Caption fixture");
        // Once only the original photo remains, it keeps the option.
        app.apply(Action::RemovePending(0), &egui::Context::default());
        let caption = std::mem::take(&mut app.composer);
        app.send_pending(app.account().id.clone(), chat.into(), caption, vec![]);
        assert!(
            std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
                command,
                Command::SendFiles {
                    view_once: true,
                    ..
                }
            ))
        );
    }
}

#[test]
fn view_once_file_types_match_the_enabled_photo_decoders() {
    for extension in ["jpg", "jpeg", "png", "webp"] {
        let path = PathBuf::from(format!("photo.{extension}"));
        assert!(
            Pending::is_view_once_photo_file(&path),
            "{extension} should be eligible"
        );
    }
    for extension in ["bmp", "tif", "tiff", "gif", "avif", "pdf"] {
        let path = PathBuf::from(format!("attachment.{extension}"));
        assert!(
            !Pending::is_view_once_photo_file(&path),
            "{extension} should not be eligible"
        );
    }
}

/// Checks that an unsent recording remains scoped to its destination and retains its quote.
#[test]
fn a_picture_between_files_is_sent_in_its_place() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.stage(Pending::File("/fixture/a.png".into()));
    app.stage(Pending::Picture {
        width: 1,
        height: 1,
        rgba: std::sync::Arc::new(vec![0; 4]),
        texture: None,
    });
    app.stage(Pending::File("/fixture/b.png".into()));
    app.apply(
        Action::SendPending {
            account: app.account().id.clone(),
            mentions: Vec::new(),
            chat: chat.into(),
            caption: "Caption fixture".into(),
        },
        &ctx,
    );
    let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::SendFiles { paths, caption, .. } => Some((Some(paths), caption)),
            Command::SendImage { caption, .. } => Some((None, caption)),
            _ => None,
        })
        .collect();
    // The caption goes with the first thing staged, a file here.
    assert_eq!(
        sent,
        vec![
            (
                Some(vec![PathBuf::from("/fixture/a.png")]),
                Some("Caption fixture".to_owned())
            ),
            (None, None),
            (Some(vec![PathBuf::from("/fixture/b.png")]), None),
        ]
    );
}

#[test]
fn picked_documents_are_sent_as_documents_in_the_order_they_were_staged() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.apply(Action::Attach { documents: true }, &ctx);
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::PickFiles { chat: id, documents: true }) if id == chat
    ));
    app.stage(Pending::File("/fixture/a.png".into()));
    events
        .send(Event::Picked {
            chat: chat.into(),
            paths: vec!["/fixture/b.png".into(), "/fixture/c.pdf".into()],
            documents: true,
        })
        .unwrap();
    app.handle_events();
    app.stage(Pending::File("/fixture/d.png".into()));
    let staged: Vec<_> = app.pending.iter().map(|staged| &staged.item).collect();
    assert!(matches!(
        staged.as_slice(),
        [Pending::File(_), Pending::Document(b), Pending::Document(c), Pending::File(_)]
            if b == std::path::Path::new("/fixture/b.png")
                && c == std::path::Path::new("/fixture/c.pdf")
    ));
    app.apply(
        Action::SendPending {
            account: app.account().id.clone(),
            mentions: Vec::new(),
            chat: chat.into(),
            caption: "Caption fixture".into(),
        },
        &ctx,
    );
    let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::SendFiles {
                paths,
                documents,
                caption,
                ..
            } => Some((paths, documents, caption)),
            _ => None,
        })
        .collect();
    // The caption goes with the first file, and each run keeps its kind.
    assert_eq!(
        sent,
        vec![
            (
                vec![PathBuf::from("/fixture/a.png")],
                false,
                Some("Caption fixture".to_owned())
            ),
            (
                vec![
                    PathBuf::from("/fixture/b.png"),
                    PathBuf::from("/fixture/c.pdf")
                ],
                true,
                None
            ),
            (vec![PathBuf::from("/fixture/d.png")], false, None),
        ]
    );
    // A refused document comes back as a document.
    events
        .send(refused(
            chat,
            None,
            Unsent::Files {
                paths: vec!["/fixture/b.png".into()],
                documents: true,
                view_once: false,
                caption: None,
            },
            Refusal::Offline,
        ))
        .unwrap();
    app.handle_events();
    assert!(matches!(
        app.pending.as_slice(),
        [Staged { item: Pending::Document(path), .. }]
            if path == std::path::Path::new("/fixture/b.png")
    ));
}

#[test]
fn a_crop_that_lands_after_its_attachment_was_removed_is_dropped() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let source = std::path::PathBuf::from("/fixture/photo.png");
    let target = app.stage(Pending::File(source.clone()));
    app.picture_applying.insert(
        target,
        crate::model::PictureOrigin {
            source: crate::model::PictureSource::File(source),
            width: 4,
            height: 4,
            crop: crate::model::PictureCrop::full(4, 4),
            turns: 0,
        },
    );
    // Unstaged while its crop is still being written.
    app.pending.clear();
    app.apply_backend_event(
        Event::PictureEdited {
            target,
            result: Ok(std::path::PathBuf::from("/fixture/edited.jpg")),
        },
        true,
    );
    assert!(app.pending.is_empty(), "nothing was staged back");
    assert!(
        !app.picture_origins.contains_key(&target),
        "and nothing was remembered about it"
    );
}

#[test]
fn a_crop_that_lands_closes_only_the_editor_it_opened() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let first = app.stage(Pending::File("/fixture/one.png".into()));
    let second = app.stage(Pending::File("/fixture/two.png".into()));
    // The first crop has been applied, so its editor is already gone, and
    // the second picture has been opened while its file is written.
    let open = crate::model::PictureEdit::new(
        second,
        crate::model::PictureSource::File("/fixture/two.png".into()),
        12,
        6,
    );
    app.picture_edit = Some(open.clone());
    app.apply_backend_event(
        Event::PictureEdited {
            target: first,
            result: Ok(std::path::PathBuf::from("/fixture/edited.jpg")),
        },
        true,
    );
    assert_eq!(
        app.picture_edit,
        Some(open),
        "the crop that landed threw away the editor the user was in"
    );
    let staged = app.pending.first().expect("the first is still staged");
    assert!(
        matches!(
            &staged.item,
            Pending::File(path) if path == std::path::Path::new("/fixture/edited.jpg")
        ),
        "and the first picture was still replaced by its own crop"
    );
}

#[test]
fn a_size_only_opens_the_cropper_while_it_is_still_being_waited_for() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let target = app.stage(Pending::File("/fixture/photo.png".into()));
    // Waited for, so the answer opens the cropper.
    app.picture_inspecting = Some(target);
    app.apply_backend_event(
        Event::PictureInspected {
            target,
            result: Ok((8, 6)),
        },
        true,
    );
    assert!(
        app.picture_edit.is_some(),
        "the size that was asked for opened the cropper"
    );
    // Cancelled, so a later answer for anything else opens nothing.
    app.picture_edit = None;
    app.picture_inspecting = None;
    app.apply_backend_event(
        Event::PictureInspected {
            target,
            result: Ok((8, 6)),
        },
        true,
    );
    assert!(
        app.picture_edit.is_none(),
        "a size that was no longer wanted reopened the cropper"
    );
}

#[test]
fn a_crop_cannot_land_on_the_attachment_that_took_its_place() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let going = app.stage(Pending::File("/fixture/one.png".into()));
    let staying = std::path::PathBuf::from("/fixture/two.png");
    app.stage(Pending::File(staying.clone()));
    // The first goes, so the second moves up into its place.
    app.pending.remove(0);
    app.apply_backend_event(
        Event::PictureEdited {
            target: going,
            result: Ok(std::path::PathBuf::from("/fixture/edited.jpg")),
        },
        true,
    );
    let staged = app.pending.first().expect("the other one is still staged");
    assert!(
        matches!(&staged.item, Pending::File(path) if *path == staying),
        "the late result did not replace the picture that moved into its place"
    );
}

#[test]
fn a_refused_voice_message_is_sent_again_only_from_its_chat_or_discarded() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let chat = "fixture@s.whatsapp.net";
    let other = "other@s.whatsapp.net";
    let clip = vec![0.25; crate::voice::RATE as usize * 2];
    app.open_chat = Some(chat.into());
    events
        .send(refused(
            chat,
            Some("original"),
            Unsent::Voice(clip.clone()),
            Refusal::QuoteUnavailable,
        ))
        .unwrap();
    app.handle_events();
    assert_eq!(app.unsent_voice, Some((chat.to_owned(), clip.clone())));
    assert_eq!(app.reply_to.as_deref(), Some("original"));
    assert!(app.composer.is_empty(), "the composer stays empty");
    // Another chat's Send neither sends nor drops the clip.
    app.open_chat = Some(other.into());
    app.reply_to = None;
    app.apply(Action::SendRecording, &ctx);
    assert!(commands.try_recv().is_err());
    assert!(app.unsent_voice.is_some());
    // Back in its chat, with the reply cancelled, it goes out unquoted
    // because the user chose so.
    app.open_chat = Some(chat.into());
    app.apply(Action::SendRecording, &ctx);
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::SendVoice { chat: sent, samples, quoting: None })
            if sent == chat && samples == clip
    ));
    assert!(app.unsent_voice.is_none());
    // Refused again: sending with the reply armed quotes it, and an active
    // recording is never preempted by the retained clip.
    events
        .send(refused(
            chat,
            Some("original"),
            Unsent::Voice(clip.clone()),
            Refusal::Offline,
        ))
        .unwrap();
    app.handle_events();
    app.recording = Some(crate::audio::Recorder::rehearsal());
    app.apply(Action::SendRecording, &ctx);
    assert!(app.recording.is_none());
    assert!(app.unsent_voice.is_some(), "the retained clip still waits");
    let _ = std::iter::from_fn(|| commands.try_recv().ok()).count();
    app.reply_to = Some("original".into());
    app.apply(Action::SendRecording, &ctx);
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::SendVoice { quoting: Some(id), .. }) if id.id == "original"
    ));
    // Discarding drops it for good.
    events
        .send(refused(chat, None, Unsent::Voice(clip), Refusal::Offline))
        .unwrap();
    app.handle_events();
    app.apply(Action::DiscardUnsentVoice, &ctx);
    assert!(app.unsent_voice.is_none());
    app.apply(Action::SendRecording, &ctx);
    assert!(commands.try_recv().is_err());
}

#[test]
fn replying_while_editing_starts_a_new_message() {
    let mut app = app();
    app.open_chat = Some("fixture@s.whatsapp.net".into());
    app.editing = Some("edited".into());
    app.composer = "Text being edited".into();
    app.apply(Action::Reply("original".into()), &egui::Context::default());
    assert!(app.editing.is_none());
    assert!(
        app.composer.is_empty(),
        "the edit's text is not sent as a reply"
    );
    assert_eq!(app.reply_to.as_deref(), Some("original"));
    assert!(app.focus_composer);
}

/// Private quotes keep their source identity through chat switches and send refusals.
#[test]
fn private_reply_opens_the_sender_and_preserves_both_drafts() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let group = "12345@g.us";
    let sender = "15550002222@s.whatsapp.net";
    app.chats
        .push(Chat::new(group.into(), "Group fixture".into()));
    let mut original = message(group, "original", 100);
    original.sender = sender.into();
    original.sender_name = Some("Sender fixture".into());
    app.conversations.insert(
        group.into(),
        Conversation {
            messages: vec![original],
            requested: true,
            ..Default::default()
        },
    );
    app.open_chat = Some(group.into());
    app.composer = "Group draft".into();
    app.drafts.insert(sender.into(), "Private draft".into());
    app.apply(
        Action::ReplyPrivately {
            chat: group.into(),
            message: "original".into(),
        },
        &ctx,
    );
    assert_eq!(app.open_chat.as_deref(), Some(sender));
    assert_eq!(app.composer, "Private draft");
    assert_eq!(
        app.drafts.get(group).map(String::as_str),
        Some("Group draft")
    );
    let target = app.reply_to.clone().unwrap();
    assert_eq!(target.id, "original");
    assert_eq!(target.chat.as_deref(), Some(group));
    assert!(app.focus_composer);
    assert!(
        !std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
            command,
            Command::SendText { .. } | Command::SendFiles { .. } | Command::SendVoice { .. }
        ))
    );
    app.apply(
        Action::SendText {
            chat: sender.into(),
            text: "Private reply".into(),
            quoting: Some(target.clone()),
        },
        &ctx,
    );
    assert!(std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(command,
        Command::SendText { chat, quoting: Some(quote), .. } if chat == sender && quote == target
    )));
    app.send_refused(
        sender.into(),
        Some(target.clone()),
        Unsent::Text("Private reply".into()),
        Refusal::QuoteUnavailable,
    );
    assert_eq!(app.reply_to, Some(target.clone()));
    app.open_chat(group.into());
    app.send_refused(
        sender.into(),
        Some(target.clone()),
        Unsent::Text("Returned private reply".into()),
        Refusal::Offline,
    );
    assert!(app.reply_to.is_none());
    app.open_chat(sender.into());
    assert_eq!(app.reply_to, Some(target));
}

/// Late refusals cannot restore a deleted recipient's private quote, text or voice.
#[test]
fn private_reply_refusals_do_not_recreate_deleted_destination_drafts() {
    for voice in [false, true] {
        let mut app = app();
        let (backend, mut commands) = Backend::recording();
        app.backend = backend;
        let ctx = egui::Context::default();
        let group = "12345@g.us";
        let recipient = "15550002222@s.whatsapp.net";
        app.chats
            .push(Chat::new(group.into(), "Group fixture".into()));
        let mut original = message(group, "original", 100);
        original.sender = recipient.into();
        app.conversations
            .entry(group.into())
            .or_default()
            .merge(vec![original], false);
        app.open_chat = Some(group.into());
        app.apply(
            Action::ReplyPrivately {
                chat: group.into(),
                message: "original".into(),
            },
            &ctx,
        );
        let target = app.reply_to.clone().unwrap();
        let unsent = if voice {
            let samples = vec![0.0; 10];
            app.unsent_voice = Some((recipient.into(), samples.clone()));
            app.apply(Action::SendRecording, &ctx);
            Unsent::Voice(samples)
        } else {
            app.apply(
                Action::SendText {
                    chat: recipient.into(),
                    text: "Private draft".into(),
                    quoting: Some(target.clone()),
                },
                &ctx,
            );
            Unsent::Text("Private draft".into())
        };
        assert!(std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(command,
            Command::SendText { quoting: Some(quote), .. } | Command::SendVoice { quoting: Some(quote), .. } if quote == target
        )));
        app.forget_chat(recipient);
        app.send_refused(recipient.into(), Some(target), unsent, Refusal::Offline);
        assert!(!app.attachment_drafts.contains_key(recipient));
        assert!(!app.drafts.contains_key(recipient));
        assert!(app.reply_to.is_none());
        assert!(app.unsent_voice.is_none());
        app.chats.push(Chat::new(
            recipient.into(),
            "Recreated recipient fixture".into(),
        ));
        app.open_chat(recipient.into());
        assert!(app.reply_to.is_none());
        assert!(app.composer.is_empty());
        // A new private send in the replacement lifetime still recovers normally.
        app.open_chat(group.into());
        app.apply(
            Action::ReplyPrivately {
                chat: group.into(),
                message: "original".into(),
            },
            &ctx,
        );
        let replacement = app.reply_to.take().unwrap();
        app.send_refused(
            recipient.into(),
            Some(replacement.clone()),
            Unsent::Text("Replacement draft".into()),
            Refusal::Offline,
        );
        assert_eq!(app.reply_to, Some(replacement));
        assert_eq!(app.composer, "Replacement draft");
    }
}

/// A private quote with nothing typed waits in the chat's attachment
/// draft, without making the chat list show a draft.
#[test]
fn a_bare_private_quote_is_kept_without_a_list_draft() {
    let mut app = app();
    let ctx = egui::Context::default();
    let recipient = "15550003333@s.whatsapp.net";
    let other = "15550004444@s.whatsapp.net";
    app.chats
        .push(Chat::new(recipient.into(), "Recipient fixture".into()));
    app.chats
        .push(Chat::new(other.into(), "Other fixture".into()));
    app.open_chat(recipient.into());
    let target = ReplyTarget {
        id: "original".into(),
        chat: Some("12345@g.us".into()),
    };
    app.reply_to = Some(target.clone());
    app.open_chat(other.into());
    assert!(app.reply_to.is_none());
    assert!(!app.has_draft(recipient));
    assert!(app.draft_preview(recipient).is_none());
    app.apply(Action::CloseChat, &ctx);
    app.open_chat(recipient.into());
    assert_eq!(app.reply_to, Some(target));
    assert!(app.pending.is_empty());
}

/// Closing and reopening a recipient restores its private quote, while cancel removes it.
#[test]
fn closing_a_private_reply_preserves_the_quote_until_cancelled() {
    let mut app = app();
    let ctx = egui::Context::default();
    let recipient = "15550001111@s.whatsapp.net";
    app.chats
        .push(Chat::new(recipient.into(), "Recipient fixture".into()));
    app.open_chat(recipient.into());
    let target = ReplyTarget {
        id: "original".into(),
        chat: Some("12345@g.us".into()),
    };
    app.reply_to = Some(target.clone());
    app.composer = "Private draft".into();
    app.apply(Action::CloseChat, &ctx);
    assert!(app.open_chat.is_none());
    assert!(app.reply_to.is_none());
    assert_eq!(
        app.attachment_drafts
            .get(recipient)
            .and_then(|draft| draft.quoting.as_ref()),
        Some(&target)
    );
    app.open_chat(recipient.into());
    assert_eq!(app.reply_to, Some(target));
    assert_eq!(app.composer, "Private draft");
    app.reply_to = None;
    app.apply(Action::CloseChat, &ctx);
    assert!(!app.attachment_drafts.contains_key(recipient));
    app.open_chat(recipient.into());
    assert!(app.reply_to.is_none());
}

/// Leaving or deleting one recipient must not erase another recipient's quote draft.
#[test]
fn leaving_a_chat_preserves_other_private_reply_drafts() {
    for delete in [false, true] {
        let mut app = app();
        let left = "15550001111@s.whatsapp.net";
        let other = "15550002222@s.whatsapp.net";
        let quote = ReplyTarget {
            id: "original".into(),
            chat: Some("12345@g.us".into()),
        };
        app.chats
            .push(Chat::new(left.into(), "Left fixture".into()));
        app.chats
            .push(Chat::new(other.into(), "Other fixture".into()));
        app.open_chat = Some(left.into());
        app.reply_to = Some(quote.clone());
        app.attachment_drafts.insert(
            other.into(),
            AttachmentDraft {
                pending: Vec::new(),
                view_once: false,
                quoting: Some(quote.clone()),
            },
        );
        if delete {
            app.forget_chat(left);
        } else {
            app.leave_chat(left);
        }
        assert!(app.open_chat.is_none());
        assert!(app.reply_to.is_none());
        assert!(!app.attachment_drafts.contains_key(left));
        assert!(app.attachment_drafts.contains_key(other));
        app.open_chat(other.into());
        assert_eq!(app.reply_to, Some(quote));
    }
}

/// Only a visible incoming group message and an accessible sender can start a reply.
#[test]
fn private_reply_ignores_own_deleted_invalid_and_locked_targets() {
    for case in [
        "own",
        "deleted",
        "invalid",
        "locked",
        "locked-source",
        "stale",
    ] {
        let mut app = app();
        let group = "12345@g.us";
        let sender = "15550002222@s.whatsapp.net";
        let mut original = message(group, "original", 100);
        original.sender = sender.into();
        match case {
            "own" => original.from_me = true,
            "deleted" => original.content = Content::Revoked,
            "invalid" => original.sender = group.into(),
            "locked" => {
                let mut chat = Chat::new(sender.into(), "Locked fixture".into());
                chat.locked = true;
                app.chats.push(chat);
            }
            "locked-source" => {
                let mut chat = Chat::new(group.into(), "Locked group fixture".into());
                chat.locked = true;
                app.chats.push(chat);
            }
            _ => {}
        }
        app.open_chat = Some(if case == "stale" { sender } else { group }.into());
        let previous = app.open_chat.clone();
        app.conversations.insert(
            group.into(),
            Conversation {
                messages: vec![original],
                ..Default::default()
            },
        );
        app.apply(
            Action::ReplyPrivately {
                chat: group.into(),
                message: "original".into(),
            },
            &egui::Context::default(),
        );
        assert_eq!(app.open_chat, previous, "{case}");
        assert!(app.reply_to.is_none(), "{case}");
    }
}

/// Cached source content stays hidden after switching out of an authenticated folder.
#[test]
fn private_quote_previews_follow_source_lock_authorization() {
    let mut app = app();
    let group = "12345@g.us";
    let sender = "15550002222@s.whatsapp.net";
    let other = "15550003333@s.whatsapp.net";
    let mut source = Chat::new(group.into(), "Locked group fixture".into());
    source.locked = true;
    app.chats.extend([
        source,
        Chat::new(sender.into(), "Sender fixture".into()),
        Chat::new(other.into(), "Other fixture".into()),
    ]);
    let mut original = message(group, "original", 100);
    original.sender = sender.into();
    app.conversations.insert(
        group.into(),
        Conversation {
            messages: vec![original],
            requested: true,
            ..Default::default()
        },
    );
    app.settings.chat_lock_code_hash = Some("synthetic authenticated verifier".into());
    app.enter_locked_folder();
    app.open_chat = Some(group.into());
    app.apply(
        Action::ReplyPrivately {
            chat: group.into(),
            message: "original".into(),
        },
        &egui::Context::default(),
    );
    assert_eq!(app.open_chat.as_deref(), Some(sender));
    assert!(!app.locked_folder_open());
    let target = app.reply_to.clone().unwrap();
    assert!(app.conversations[group].message(&target).is_some());
    assert!(app.reply_preview(&target, sender).is_none());
    app.open_chat(other.into());
    app.open_chat(sender.into());
    assert_eq!(app.reply_to, Some(target.clone()));
    assert!(app.reply_preview(&target, sender).is_none());
    app.enter_locked_folder();
    assert!(app.reply_preview(&target, sender).is_some());
    app.close_locked_folder();
    assert!(app.reply_preview(&target, sender).is_none());
    let mut unlocked = app.chat(group).unwrap().clone();
    unlocked.locked = false;
    app.handle_chat_updated(unlocked, true);
    assert!(app.reply_preview(&target, sender).is_some());
}
