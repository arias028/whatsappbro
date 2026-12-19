use super::*;


/// Checks that incoming group mentions and quotes identify us across phone and privacy ids.
#[test]
fn a_group_message_addresses_us_by_phone_number_privacy_id_or_reply() {
    let mut app = app();
    app.me = Some("15550001111@s.whatsapp.net".into());
    app.me_lid = Some("98765@lid".into());
    let group = "fixture@g.us";
    let mention = |user: &str, id: &str| crate::model::MentionRef {
        user: user.into(),
        id: id.into(),
    };
    let mut plain = message(group, "plain", 1);
    plain.sender = "15550002222@s.whatsapp.net".into();
    assert!(!app.addresses_us(&plain));

    let mut by_number = plain.clone();
    by_number.mentions = vec![mention("15550001111", "15550001111@s.whatsapp.net")];
    assert!(app.addresses_us(&by_number));

    // Once the worker knows our pair, a privacy-id mention arrives under
    // the phone number; before that, as the privacy id itself.
    let mut by_privacy_id = plain.clone();
    by_privacy_id.mentions = vec![mention("98765", "98765@lid")];
    assert!(app.addresses_us(&by_privacy_id));
    app.me_lid = None;
    assert!(
        !app.addresses_us(&by_privacy_id),
        "an unknown privacy id is someone else"
    );
    app.me_lid = Some("98765@lid".into());

    let mut someone_else = plain.clone();
    someone_else.mentions = vec![mention("15550002222", "15550002222@s.whatsapp.net")];
    assert!(!app.addresses_us(&someone_else));

    let quote = |sender: &str| crate::model::Quoted {
        labelled: None,
        chat: None,
        id: "earlier".into(),
        sender: sender.into(),
        sender_name: None,
        summary: "earlier".into(),
        mentions: Vec::new(),
    };
    let mut reply = plain.clone();
    reply.quoted = Some(quote("15550001111@s.whatsapp.net"));
    assert!(app.addresses_us(&reply));
    reply.quoted = Some(quote("98765@lid"));
    assert!(app.addresses_us(&reply));
    reply.quoted = Some(quote("15550002222@s.whatsapp.net"));
    assert!(!app.addresses_us(&reply));

    let mut everyone = plain.clone();
    everyone.mentions = vec![crate::mentions::everyone_ref()];
    assert!(
        app.addresses_us(&everyone),
        "mentioning everyone includes us"
    );
}

#[test]
fn mentions_sound_even_in_quiet_groups_and_chat_sounds_win() {
    let mut settings = Settings::default();
    let sound = |settings: &Settings, chat, group, for_us| {
        notification_sound(settings, chat, group, for_us)
    };
    // Pidgin's model: the message sound everywhere, the alert when
    // someone addresses us in a group.
    assert_eq!(
        sound(&settings, None, false, false),
        NotificationSound::Receive
    );
    assert_eq!(
        sound(&settings, None, true, false),
        NotificationSound::Receive
    );
    assert_eq!(sound(&settings, None, true, true), NotificationSound::Alert);

    settings.group_sounds = false;
    assert_eq!(sound(&settings, None, true, false), NotificationSound::None);
    assert_eq!(sound(&settings, None, true, true), NotificationSound::Alert);
    assert_eq!(
        sound(&settings, None, false, false),
        NotificationSound::Receive,
        "one-to-one chats are not groups"
    );

    // A chat's own sound covers every message in it, mentions included.
    let custom = NotificationSound::Custom("/sounds/ding.wav".into());
    assert_eq!(sound(&settings, Some(custom.clone()), true, false), custom);
    assert_eq!(sound(&settings, Some(custom.clone()), true, true), custom);
    assert_eq!(
        sound(&settings, Some(NotificationSound::None), true, true),
        NotificationSound::None
    );
}

#[test]
fn opening_an_unread_chat_remembers_where_its_unread_messages_begin() {
    let mut app = app();
    let mut busy = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    busy.unread = 4;
    let quiet = Chat::new("2@s.whatsapp.net".into(), "Bob".into());
    app.chats = vec![busy, quiet];
    app.open_chat("1@s.whatsapp.net".into());
    assert_eq!(
        app.unread_divider.as_ref().map(|divider| divider.count),
        Some(4)
    );
    assert_eq!(app.chat("1@s.whatsapp.net").unwrap().unread, 0);
    // Reopening the same chat keeps it; another chat without unread clears it.
    app.open_chat("1@s.whatsapp.net".into());
    assert!(app.unread_divider.is_some());
    app.open_chat("2@s.whatsapp.net".into());
    assert!(app.unread_divider.is_none());
}

#[test]
fn an_invite_link_is_previewed_and_joined_inside_the_app() {
    use crate::model::{InviteInfo, InviteState};
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    app.apply(
        Action::OpenUrl("https://chat.whatsapp.com/AbCdEf1234567890XyZ".into()),
        &ctx,
    );
    assert_eq!(app.dialog, Some(Dialog::JoinGroup));
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::PreviewInvite(code)) if code == "AbCdEf1234567890XyZ"
    ));
    let info = InviteInfo {
        id: "1@g.us".into(),
        subject: "Club".into(),
        description: None,
        members: 3,
        approval: false,
    };
    app.invite.as_mut().unwrap().state = InviteState::Ready(info);
    app.apply(Action::JoinGroup, &ctx);
    assert!(matches!(commands.try_recv(), Ok(Command::JoinInvite(_))));
    assert!(matches!(
        app.invite.as_ref().unwrap().state,
        InviteState::Joining(_)
    ));
    // A second click while joining sends nothing more.
    app.apply(Action::JoinGroup, &ctx);
    assert!(commands.try_recv().is_err());
}

/// Create sends the draft once; WhatsApp's answer opens the group and
/// names who could not be added, a failure keeps the dialog for another
/// try, and an answer nobody waits for opens nothing.
#[test]
fn a_created_group_opens_and_names_who_was_left_out() {
    use crate::new_group::{CreateFailure, Created, Draft, Stage};
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let ada = "15550000001@s.whatsapp.net";
    let grace = "15550000002@s.whatsapp.net";
    app.contacts.insert(
        grace.into(),
        Contact {
            id: grace.into(),
            full_name: Some("Grace Hopper".into()),
            ..Default::default()
        },
    );
    app.apply(Action::ShowDialog(Dialog::NewChat), &ctx);
    app.apply(Action::StartNewGroup, &ctx);
    app.apply(Action::ToggleNewGroupMember(ada.into()), &ctx);
    app.apply(Action::ToggleNewGroupMember(grace.into()), &ctx);
    app.apply(Action::CreateGroup, &ctx);
    assert!(commands.try_recv().is_err(), "not before the name");
    app.apply(Action::NewGroupNext, &ctx);
    app.new_group.as_mut().unwrap().name = " Book club ".into();
    app.apply(Action::CreateGroup, &ctx);
    app.apply(Action::CreateGroup, &ctx);
    let request = match commands.try_recv() {
        Ok(Command::CreateGroup {
            request,
            subject,
            members,
            picture: None,
        }) => {
            assert_eq!(subject, "Book club");
            assert_eq!(members, [ada, grace]);
            request
        }
        other => panic!("{other:?}"),
    };
    assert!(commands.try_recv().is_err(), "sent once");

    // A failure says why in plain words and leaves the name for a retry.
    app.apply_backend_event(
        Event::GroupCreated {
            request,
            result: Err(CreateFailure::RateLimited),
        },
        true,
    );
    let draft = app.new_group.as_ref().unwrap();
    assert!(!draft.creating);
    assert_eq!(draft.stage, Stage::Naming);
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message.contains("too many groups")),
    );

    app.apply(Action::CreateGroup, &ctx);
    let Ok(Command::CreateGroup { request, .. }) = commands.try_recv() else {
        panic!("retried");
    };
    let chat = "120363000000000001@g.us";
    app.chats.push(Chat::new(chat.into(), "Book club".into()));
    // An earlier request's answer is not the one the window waits for.
    app.apply_backend_event(
        Event::GroupCreated {
            request: request.wrapping_sub(1),
            result: Ok(Created {
                chat: chat.into(),
                unadded: Vec::new(),
            }),
        },
        true,
    );
    assert!(app.new_group.is_some());
    app.apply_backend_event(
        Event::GroupCreated {
            request,
            result: Ok(Created {
                chat: chat.into(),
                unadded: vec![grace.into()],
            }),
        },
        true,
    );
    assert_eq!(app.dialog, None);
    assert!(app.new_group.is_none());
    assert!(
        app.actions
            .iter()
            .any(|action| matches!(action, Action::OpenChat(id) if id == chat))
    );
    assert!(app.toasts.iter().any(|toast| toast.message
        == "Grace Hopper could not be added to the group. Their privacy settings may not allow it."));

    // Back out of naming and choosing; letting the last one go leaves too.
    app.apply(Action::ShowDialog(Dialog::NewChat), &ctx);
    assert!(app.new_group.is_none(), "a new dialog starts fresh");
    app.new_group = Some(Draft::default());
    app.apply(Action::ToggleNewGroupMember(ada.into()), &ctx);
    app.apply(Action::ToggleNewGroupMember(ada.into()), &ctx);
    assert!(app.new_group.is_none());
}

#[test]
fn a_fourth_pin_is_refused_like_on_the_phone() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    for index in 0..5 {
        let mut chat = Chat::new(format!("{index}@s.whatsapp.net"), format!("Chat {index}"));
        chat.pinned = index < 3;
        chat.archived = index == 4;
        app.chats.push(chat);
    }
    app.apply(
        Action::SetPinned("3@s.whatsapp.net".into(), true),
        &egui::Context::default(),
    );
    assert!(!app.chat("3@s.whatsapp.net").unwrap().pinned);
    assert!(commands.try_recv().is_err());
    app.apply(
        Action::SetPinned("0@s.whatsapp.net".into(), false),
        &egui::Context::default(),
    );
    app.apply(
        Action::SetPinned("3@s.whatsapp.net".into(), true),
        &egui::Context::default(),
    );
    assert!(app.chat("3@s.whatsapp.net").unwrap().pinned);
}

#[test]
fn a_fourth_pinned_message_is_refused_here() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net".to_owned();
    app.pins.insert(
        chat.clone(),
        ["a".to_owned(), "b".to_owned(), "c".to_owned()]
            .into_iter()
            .collect(),
    );
    app.chat_pins.insert(
        chat.clone(),
        vec![
            pinned_row(&chat, "a"),
            pinned_row(&chat, "b"),
            pinned_row(&chat, "c"),
        ],
    );
    app.apply(
        Action::SetMessagePinned {
            chat: chat.clone(),
            message: "d".into(),
            pinned: true,
        },
        &ctx,
    );
    assert!(
        !matches!(commands.try_recv(), Ok(Command::SetMessagePinned { .. })),
        "a fourth pin never reaches the phone"
    );
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message.contains("three pinned messages")),
        "and the window says why"
    );
    app.apply(
        Action::SetMessagePinned {
            chat,
            message: "a".into(),
            pinned: false,
        },
        &ctx,
    );
    assert!(
        matches!(
            commands.try_recv(),
            Ok(Command::SetMessagePinned { pinned: false, .. })
        ),
        "unpinning always goes through"
    );
}

/// The banner reads a cache, so a delete, a clear or a lock has to take
/// the pinned words off it: the archive join would no longer return them.
#[test]
fn a_deleted_message_takes_its_pin_off_the_banner() {
    let mut app = app();
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let chat = "1@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Fixture".into()));
    app.chat_pins
        .insert(chat.into(), vec![pinned_row(chat, "m1")]);
    app.pins
        .insert(chat.into(), ["m1".to_owned()].into_iter().collect());

    events
        .send(Event::MessageDeleted {
            chat: chat.into(),
            id: "m1".into(),
        })
        .unwrap();
    app.handle_events();

    assert!(app.chat_pins.get(chat).is_some_and(Vec::is_empty));
    assert!(app.pins.get(chat).is_some_and(HashSet::is_empty));
}

#[test]
fn clearing_a_chat_drops_its_pins() {
    let mut app = app();
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let chat = "1@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Fixture".into()));
    app.chat_pins
        .insert(chat.into(), vec![pinned_row(chat, "m1")]);

    events
        .send(Event::ChatCleared {
            chat: chat.into(),
            through: 100,
        })
        .unwrap();
    app.handle_events();

    assert!(!app.chat_pins.contains_key(chat), "the pins went with it");
}

#[test]
fn a_locked_chat_keeps_none_of_its_pins_on_screen() {
    let mut app = app();
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let chat = "1@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Fixture".into()));
    app.chat_pins
        .insert(chat.into(), vec![pinned_row(chat, "m1")]);
    app.pins
        .insert(chat.into(), ["m1".to_owned()].into_iter().collect());

    let mut locked = Chat::new(chat.into(), "Fixture".into());
    locked.locked = true;
    events.send(Event::ChatUpdated(Box::new(locked))).unwrap();
    app.handle_events();

    assert!(!app.chat_pins.contains_key(chat));
    assert!(!app.pins.contains_key(chat));
}

#[test]
fn an_expired_pin_does_not_count_toward_the_cap() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let chat = "1@s.whatsapp.net".to_owned();
    let mut rows = vec![
        pinned_row(&chat, "a"),
        pinned_row(&chat, "b"),
        pinned_row(&chat, "c"),
    ];
    for row in &mut rows {
        row.expires_at = 1;
    }
    app.pins.insert(
        chat.clone(),
        ["a".to_owned(), "b".to_owned(), "c".to_owned()]
            .into_iter()
            .collect(),
    );
    app.chat_pins.insert(chat.clone(), rows);
    app.apply(
        Action::SetMessagePinned {
            chat,
            message: "d".into(),
            pinned: true,
        },
        &egui::Context::default(),
    );
    assert!(
        matches!(
            commands.try_recv(),
            Ok(Command::SetMessagePinned { pinned: true, .. })
        ),
        "expired rows leave a free slot"
    );
}

#[test]
fn a_revoked_message_leaves_the_pin_banner() {
    let mut app = app();
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let chat = "1@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Fixture".into()));
    app.chat_pins
        .insert(chat.into(), vec![pinned_row(chat, "m1")]);
    app.pins
        .insert(chat.into(), ["m1".to_owned()].into_iter().collect());
    let mut message = message(chat, "m1", 1);
    message.content = Content::Revoked;
    events
        .send(Event::MessageUpdated(Box::new(message)))
        .unwrap();
    app.handle_events();
    assert!(app.chat_pins.get(chat).is_some_and(Vec::is_empty));
    assert!(app.pins.get(chat).is_some_and(HashSet::is_empty));
}

#[test]
fn a_worker_pin_refusal_uses_the_reader_language() {
    let mut app = app();
    let (backend, events) = Backend::detached();
    app.backend = backend;
    app.locale = crate::i18n::Locale::Spanish;
    events
        .send(Event::Error(
            "This chat already has three pinned messages".into(),
        ))
        .unwrap();
    app.handle_events();
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message.contains("fijados")),
        "the toast is translated"
    );
}

/// A pin that expires while the chat is closed leaves the line when it is
/// opened again, so the read is asked for on every open.
#[test]
fn opening_a_chat_reads_its_pins_again() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let chat = "1@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Fixture".into()));

    app.open_chat(chat.into());

    let mut asked = false;
    while let Ok(command) = commands.try_recv() {
        if matches!(command, Command::LoadPins(id) if id == chat) {
            asked = true;
        }
    }
    assert!(asked, "the pins are read when the chat opens");
}

#[test]
fn whatsapp_plus_raises_the_pin_limit() {
    let mut app = app();
    let (backend, _commands) = Backend::recording();
    app.backend = backend;
    for index in 0..4 {
        let mut chat = Chat::new(format!("{index}@s.whatsapp.net"), format!("Chat {index}"));
        chat.pinned = index < 3;
        app.chats.push(chat);
    }
    app.pin_limit = crate::backend::PLUS_PINNED_CHATS;
    app.apply(
        Action::SetPinned("3@s.whatsapp.net".into(), true),
        &egui::Context::default(),
    );
    assert!(app.chat("3@s.whatsapp.net").unwrap().pinned);
}

#[test]
fn presence_follows_focus_and_the_hidden_window() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let mut reported = || {
        std::iter::from_fn(|| commands.try_recv().ok())
            .filter_map(|command| match command {
                Command::SetOnline(online) => Some(online),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    app.window_focused = true;
    app.report_presence();
    app.report_presence();
    assert_eq!(reported(), [true]);
    app.window_gone();
    app.report_presence();
    assert_eq!(reported(), [false]);
    // Focus left over from a window callback does not count while hidden.
    app.window_focused = true;
    app.report_presence();
    assert!(reported().is_empty());
}

#[test]
fn presence_goes_offline_while_the_display_is_off() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    app.window_focused = true;
    app.report_presence();
    assert!(matches!(commands.try_recv(), Ok(Command::SetOnline(true))));

    app.power.set_conditions(fastframe_power::Conditions {
        display_off: true,
        ..Default::default()
    });
    app.report_presence();
    assert!(matches!(commands.try_recv(), Ok(Command::SetOnline(false))));

    app.power.set_conditions(Default::default());
    app.report_presence();
    assert!(matches!(commands.try_recv(), Ok(Command::SetOnline(true))));
    assert!(commands.try_recv().is_err());
}

#[test]
fn a_deleted_chat_leaves_only_after_the_phone_confirmed_it() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let chat = "peer@s.whatsapp.net";
    let other = "friend@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Peer".into()));
    app.chats.push(Chat::new(other.into(), "Friend".into()));
    app.conversations
        .entry(chat.into())
        .or_default()
        .merge(vec![message(chat, "m1", 100)], false);
    app.drafts.insert(chat.into(), "half-written".into());
    app.open_chat = Some(chat.into());
    app.settings.last_chat = Some(chat.into());
    app.unread_kept.insert(chat.into());
    app.scroll_chat_into_view = Some(chat.into());
    app.search_hits.push(message(chat, "m1", 100));
    app.search_hits.push(message(other, "m2", 100));
    app.info = Some(InfoPanel {
        chat: chat.into(),
        view: InfoView::Overview,
    });
    app.dialog = Some(Dialog::ConfirmClearChat(chat.into()));

    let ctx = egui::Context::default();
    app.apply(Action::DeleteChat(chat.into()), &ctx);

    // Nothing changes here until the phone has deleted the chat too.
    assert!(app.chat(chat).is_some());
    assert!(app.drafts.contains_key(chat));
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok())
            .any(|command| matches!(command, Command::DeleteChat(id) if id == chat))
    );

    let (backend, events) = Backend::detached();
    app.backend = backend;
    events
        .send(Event::ChatRemoved { chat: chat.into() })
        .unwrap();
    app.handle_events();

    assert!(app.chat(chat).is_none());
    assert!(!app.conversations.contains_key(chat));
    // The draft goes with the chat: closing would have kept it, but there
    // is nothing left to send it to.
    assert!(!app.drafts.contains_key(chat));
    assert_eq!(app.open_chat, None);
    // A restart must not try to reopen a chat that is gone.
    assert_eq!(app.settings.last_chat, None);
    // Nothing may keep pointing at a chat that is gone.
    assert!(!app.unread_kept.contains(chat));
    assert_eq!(app.scroll_chat_into_view, None);
    assert!(app.search_hits.iter().all(|hit| hit.chat != chat));
    assert!(app.dialog.is_none());
    assert!(app.info.is_none(), "the panel goes with the chat");
    // Neighbouring chats and their search hits stay.
    assert!(app.chat(other).is_some());
    assert_eq!(app.search_hits.len(), 1);
}

/// A pending delete-message question belongs to one chat. When that chat
/// goes away the message is gone with it, so the question must not stay
/// open over another chat.
#[test]
fn a_removed_chat_closes_its_pending_message_deletion() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, events) =
        App::headless(AppDirs::under(directory.path()), Settings::default());
    let chat = "peer@s.whatsapp.net";
    let other = "other@s.whatsapp.net";
    for id in [chat, other] {
        app.chats.push(Chat::new(id.into(), "Peer".into()));
    }
    app.dialog = Some(Dialog::ConfirmDeleteMessage {
        chat: other.into(),
        message: "m1".into(),
        for_everyone: true,
    });

    events
        .send(Event::ChatRemoved { chat: chat.into() })
        .unwrap();
    app.handle_events();
    // Another chat's question stays open.
    assert!(app.dialog.is_some());

    events
        .send(Event::ChatRemoved { chat: other.into() })
        .unwrap();
    app.handle_events();
    assert_eq!(app.dialog, None);
}

#[test]
fn a_cleared_chat_keeps_its_row_until_the_phone_confirmed_it() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let chat = "peer@s.whatsapp.net";
    let other = "friend@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Peer".into()));
    app.conversations
        .entry(chat.into())
        .or_default()
        .merge(vec![message(chat, "m1", 100)], false);
    app.drafts.insert(chat.into(), "half-written".into());
    app.open_chat = Some(chat.into());
    app.search_hits.push(message(chat, "m1", 100));
    app.search_hits.push(message(other, "m2", 100));

    let ctx = egui::Context::default();
    app.apply(Action::ClearChat(chat.into()), &ctx);

    // Nothing changes here until the phone has cleared the chat too.
    assert!(app.chat(chat).is_some());
    assert_eq!(
        app.conversations.get(chat).map(|open| open.messages.len()),
        Some(1)
    );
    assert!(app.drafts.contains_key(chat));
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok())
            .any(|command| matches!(command, Command::ClearChat(id) if id == chat))
    );

    let (backend, events) = Backend::detached();
    app.backend = backend;
    events
        .send(Event::ChatCleared {
            chat: chat.into(),
            through: 100,
        })
        .unwrap();
    app.handle_events();

    // The chat stays open with nothing left in it, and its draft goes.
    assert!(app.chat(chat).is_some());
    assert_eq!(
        app.conversations.get(chat).map(|open| open.messages.len()),
        Some(0)
    );
    assert!(!app.drafts.contains_key(chat));
    assert_eq!(app.open_chat, Some(chat.into()));
    // Only the cleared chat loses its search hits.
    assert!(app.search_hits.iter().all(|hit| hit.chat != chat));
    assert_eq!(app.search_hits.len(), 1);
}

#[test]
fn clearing_a_chat_preserves_a_surviving_edit_and_other_account_composer() {
    let chat = "peer@s.whatsapp.net";
    for live in [true, false] {
        let mut app = app();
        app.open_chat = Some(chat.into());
        app.composer = "Synthetic edited text".into();
        app.editing = Some("newer".into());
        app.conversations
            .entry(chat.into())
            .or_default()
            .merge(vec![message(chat, "newer", 200)], false);
        app.handle_chat_cleared(chat, 100, live);
        assert_eq!(app.composer, "Synthetic edited text");
        assert_eq!(app.editing.as_deref(), Some("newer"));
    }
    let mut app = app();
    app.open_chat = Some(chat.into());
    app.composer = "Other account draft".into();
    app.handle_chat_cleared(chat, 100, false);
    assert_eq!(app.composer, "Other account draft");
    app.handle_chat_cleared("another@s.whatsapp.net", 100, true);
    assert_eq!(app.composer, "Other account draft");
}

#[test]
fn a_chat_deleted_on_the_phone_disappears_here_too() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, events) =
        App::headless(AppDirs::under(directory.path()), Settings::default());
    let chat = "peer@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Peer".into()));
    app.open_chat = Some(chat.into());

    events
        .send(Event::ChatRemoved { chat: chat.into() })
        .unwrap();
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.background_frame(ui.ctx())
    });
    output.textures_delta.clear();

    assert!(app.chat(chat).is_none());
    assert_eq!(app.open_chat, None);
}

#[test]
fn a_chat_cleared_on_the_phone_keeps_the_chat_but_drops_its_messages() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, events) =
        App::headless(AppDirs::under(directory.path()), Settings::default());
    let chat = "peer@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Peer".into()));
    app.conversations
        .entry(chat.into())
        .or_default()
        .merge(vec![message(chat, "m1", 100)], false);
    app.open_chat = Some(chat.into());
    app.editing = Some("m1".into());
    app.composer = "edited text".into();
    app.reply_to = Some("m1".into());
    app.reaction_target = Some((chat.into(), "m1".into()));
    app.search_hits.push(message(chat, "m1", 100));

    events
        .send(Event::ChatCleared {
            chat: chat.into(),
            through: 100,
        })
        .unwrap();
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.background_frame(ui.ctx())
    });
    output.textures_delta.clear();

    assert!(app.chat(chat).is_some());
    let conversation = &app.conversations[chat];
    assert!(conversation.messages.is_empty());
    // Nothing older remains, locally or on the phone, so neither is asked.
    assert!(conversation.complete && conversation.phone_exhausted);
    // Nothing may point at a message that was just removed.
    assert_eq!(app.editing, None);
    assert!(app.composer.is_empty());
    assert_eq!(app.reply_to, None);
    assert_eq!(app.reaction_target, None);
    assert!(app.search_hits.is_empty());
    // The chat itself stays open.
    assert_eq!(app.open_chat.as_deref(), Some(chat));
}

#[test]
fn read_receipt_preference_applies_to_both_reading_and_voice_playback() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let chat = "peer@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.conversations
        .entry(chat.into())
        .or_default()
        .merge(vec![message(chat, "voice", 100)], false);
    app.account_mut().settings.send_read_receipts = false;
    app.mark_read(chat);
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::MarkRead {
            receipts: false,
            ..
        }
    ));
    app.tell_played("voice".into());
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::MarkPlayed {
            receipts: false,
            ..
        }
    ));
    app.account_mut().settings.send_read_receipts = true;
    app.played_told.clear();
    app.tell_played("voice".into());
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::MarkPlayed { receipts: true, .. }
    ));
}

#[test]
fn a_clicked_notification_leaves_a_locked_chat_shut() {
    let mut app = app();
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    let mut locked = Chat::new(chat.into(), "Ada".into());
    locked.locked = true;
    app.chats = vec![locked];
    app.conversations
        .entry(chat.into())
        .or_default()
        .merge(vec![message(chat, "secret", 1)], false);
    app.notification_opens
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push(crate::notify::NotificationTarget {
            account: crate::model::AccountId::first(),
            chat: chat.into(),
            message: Some("secret".into()),
        });

    app.handle_notification_opens();
    app.apply_actions(&ctx);

    assert_eq!(app.open_chat, None);
    assert_eq!(app.scroll_anchor, None);
}

#[test]
fn a_clicked_notification_opens_the_message_it_announced() {
    let mut app = app();
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.chats = vec![Chat::new(chat.into(), "Ada".into())];
    app.conversations.entry(chat.into()).or_default().merge(
        vec![message(chat, "first", 1), message(chat, "second", 2)],
        false,
    );
    app.notification_opens
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push(crate::notify::NotificationTarget {
            account: crate::model::AccountId::first(),
            chat: chat.into(),
            message: Some("second".into()),
        });

    app.handle_notification_opens();
    app.apply_actions(&ctx);

    assert_eq!(
        app.open_chat.as_deref(),
        Some(chat),
        "the click opens its chat"
    );
    assert_eq!(
        app.scroll_anchor.as_deref(),
        Some("second"),
        "and brings the announced message into view"
    );
}

#[test]
fn a_finished_voice_message_carries_on_with_the_next_unplayed_one() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.chats = vec![Chat::new(chat.into(), "Ada".into())];
    app.open_chat = Some(chat.into());
    app.settings.pause_other_media = true;
    app.conversations.entry(chat.into()).or_default().merge(
        vec![
            voice(chat, "first", 1, Some("first.ogg")),
            voice(chat, "second", 2, None),
        ],
        false,
    );
    app.played_told.insert("first".into());
    app.voice_chat = Some(chat.into());

    app.continue_voice("first");
    assert_eq!(
        app.voice_wanted
            .as_ref()
            .map(|(chat, id, _)| (chat.as_str(), id.as_str())),
        Some((chat, "second")),
        "a clip that is not downloaded yet is fetched first"
    );
    assert!(
        app.wants_quiet(),
        "music stays paused while the next clip downloads"
    );
    app.apply_actions(&ctx);
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::Download { message, .. } if message == "second"
    ));

    app.handle_media(chat, "second", None, Ok(PathBuf::from("second.ogg")));
    assert!(
        app.actions.iter().any(|action| matches!(
            action,
            Action::PlayVoice { message, .. } if message == "second"
        )),
        "the fetched clip plays when it lands"
    );
    assert!(app.voice_wanted.is_none());
}

#[test]
fn a_voice_run_goes_through_consecutive_unheard_voice_messages() {
    let mut app = app();
    let chat = "1@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    let mut own = voice(chat, "own", 2, None);
    own.from_me = true;
    // Played on the phone.
    let mut heard = voice(chat, "heard", 3, None);
    heard.status = Delivery::Played;
    let mut song = voice(chat, "song", 6, None);
    if let Content::Audio { voice_note, .. } = &mut song.content {
        *voice_note = false;
    }
    app.conversations.entry(chat.into()).or_default().merge(
        vec![
            voice(chat, "played", 1, None),
            own,
            heard,
            voice(chat, "waiting", 4, None),
            message(chat, "text", 5),
            voice(chat, "after text", 6, None),
            song,
            voice(chat, "after song", 7, None),
        ],
        false,
    );
    app.played_told.insert("played".into());

    assert_eq!(
        app.next_voice_after(chat, "played").as_deref(),
        Some("waiting"),
        "own voice messages and those already heard are passed over"
    );
    assert_eq!(
        app.next_voice_after(chat, "waiting"),
        None,
        "a message in between ends the run"
    );
    assert_eq!(
        app.next_voice_after(chat, "after text"),
        None,
        "an audio file ends the run"
    );
    assert_eq!(
        app.next_voice_after(chat, "song"),
        None,
        "an audio file does not start one"
    );
}

#[test]
fn leaving_the_chat_or_playing_a_video_ends_a_voice_run() {
    let mut app = app();
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    let other = "2@s.whatsapp.net";
    app.chats = vec![
        Chat::new(chat.into(), "Ada".into()),
        Chat::new(other.into(), "Bob".into()),
    ];
    app.conversations.entry(chat.into()).or_default().merge(
        vec![
            voice(chat, "first", 1, Some("first.ogg")),
            voice(chat, "second", 2, Some("second.ogg")),
            voice(chat, "third", 3, None),
        ],
        false,
    );
    app.open_chat = Some(chat.into());
    app.voice_chat = Some(chat.into());
    app.voice_wanted = Some((chat.into(), "third".into(), Instant::now()));

    app.open_chat(other.into());
    app.open_chat(chat.into());
    assert!(app.voice_wanted.is_none(), "a pending clip is dropped");
    app.continue_voice("first");
    assert!(
        app.actions.is_empty(),
        "a clip from before does not carry on"
    );
    app.handle_media(chat, "third", None, Ok(PathBuf::from("third.ogg")));
    assert!(app.actions.is_empty(), "nor does one that lands later");

    app.voice_chat = Some(chat.into());
    app.voice_wanted = Some((chat.into(), "third".into(), Instant::now()));
    app.actions
        .push(Action::PlayVideoWhenDownloaded("video".into()));
    app.apply_actions(&ctx);
    assert!(app.voice_wanted.is_none() && app.voice_chat.is_none());
}

#[test]
fn a_failed_download_ends_the_wait_for_the_next_voice_message() {
    let mut app = app();
    let chat = "1@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.settings.pause_other_media = true;
    app.conversations
        .entry(chat.into())
        .or_default()
        .merge(vec![voice(chat, "next", 1, None)], false);
    app.voice_wanted = Some((chat.into(), "next".into(), Instant::now()));
    app.handle_media(chat, "next", None, Err("404".into()));
    assert!(app.voice_wanted.is_none());
    assert!(!app.wants_quiet(), "music resumes");

    app.voice_wanted = Some((
        chat.into(),
        "next".into(),
        Instant::now() - VOICE_FETCH_HOLD,
    ));
    assert!(
        !app.wants_quiet(),
        "a download that takes too long does not keep music paused"
    );
}

/// Settings measures the account's media cache as it opens; Clear empties
/// that account's cache, and the files on screen that lived there are
/// forgotten so they download again. An older measurement is dropped.
#[test]
fn the_media_cache_is_measured_in_settings_and_cleared_for_its_account() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    app.apply(Action::Open(Page::Settings), &ctx);
    let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
    let Some(asked) = sent.iter().find_map(|command| match command {
        Command::LoadStorageStats { token } => Some(*token),
        _ => None,
    }) else {
        panic!("opening Settings measures the cache: {sent:?}");
    };
    let cache = app.account().dirs.media_cache_dir();
    let chat = "fixture@s.whatsapp.net";
    let mut photo = message(chat, "photo", 1);
    photo.content = Content::Image {
        caption: None,
        motion: None,
        media: Media {
            mime: "image/jpeg".into(),
            size: 1,
            width: None,
            height: None,
            album: None,
            path: Some(cache.join("photo.jpg")),
            state: MediaState::Idle,
        },
    };
    app.conversations
        .entry(chat.into())
        .or_default()
        .messages
        .push(photo);
    let id = app.account().id.clone();
    app.apply(Action::ClearMediaCache(id), &ctx);
    assert!(app.storage_clearing);
    let token = match commands.try_recv() {
        Ok(Command::ClearMediaCache { token }) => token,
        other => panic!("the account's backend empties its cache: {other:?}"),
    };
    assert!(token > asked);
    // The measurement asked for before the clear arrives late and is dropped.
    let stats = |images| crate::model::StorageStats {
        images,
        image_bytes: images,
        ..Default::default()
    };
    for (stats, token, cleared) in [(stats(5), asked, false), (stats(0), token, true)] {
        events
            .send(Event::StorageStats {
                stats: Some(stats),
                token,
                cleared,
            })
            .unwrap();
    }
    app.handle_events();
    assert_eq!(app.storage_stats, Some(stats(0)));
    assert!(!app.storage_clearing);
    let shown = &app.conversations[chat].messages[0];
    assert_eq!(shown.content.media().unwrap().path, None);
}

/// Home moves to the oldest loaded message first; Home again there asks
/// for older history.
#[test]
fn home_on_the_oldest_message_asks_for_older_history() {
    use crate::ui::list_nav::Step;
    let mut app = app();
    let ctx = egui::Context::default();
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    let conversation = Conversation {
        messages: (0..3)
            .map(|n| message(chat, &format!("m{n}"), 100 + n))
            .collect(),
        ..Default::default()
    };
    app.conversations.insert(chat.into(), conversation);
    app.message_cursor.insert(chat.into(), "m1".into());
    app.apply(Action::MessageCursor(Step::First), &ctx);
    assert_eq!(app.message_cursor[chat], "m0");
    assert!(app.reveal_cursor);
    assert!(
        !app.conversations[chat].loading_older,
        "the first Home only moves"
    );
    app.apply(Action::MessageCursor(Step::First), &ctx);
    assert_eq!(app.message_cursor[chat], "m0");
    assert!(
        app.conversations[chat].loading_older,
        "Home on the oldest asks for more"
    );
}

#[test]
fn following_a_message_reveals_it_only_in_a_focused_list() {
    let mut app = app();
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.follow_message(chat, "m1");
    assert_eq!(app.message_cursor[chat], "m1");
    assert!(
        !app.reveal_cursor,
        "an unfocused list only moves its cursor"
    );
    app.messages_focused = true;
    app.follow_message(chat, "m2");
    assert_eq!(app.message_cursor[chat], "m2");
    assert!(app.reveal_cursor);
}

/// Checks that incoming replacements retain local downloaded media paths and transfer state.
#[test]
fn merge_keeps_a_downloaded_medias_path_and_state() {
    let mut conversation = Conversation::default();
    let chat = "fixture@s.whatsapp.net";
    let image = |path: Option<PathBuf>, state: MediaState| Message {
        content: Content::Image {
            motion: None,
            caption: None,
            media: Media {
                mime: "image/jpeg".into(),
                size: 100,
                width: None,
                height: None,
                album: None,
                path,
                state,
            },
        },
        ..message(chat, "picture", 1)
    };
    conversation.merge(vec![image(None, MediaState::Idle)], false);
    // A download lands, then is marked failed after the fact.
    let downloaded = PathBuf::from("/tmp/picture.jpg");
    if let Some(media) = conversation
        .message_mut("picture")
        .expect("loaded")
        .content
        .media_mut()
    {
        media.path = Some(downloaded.clone());
        media.state = MediaState::Failed("gone".into());
    }
    // A reload delivers the same message freshly classified, without the
    // local path or the runtime state.
    conversation.merge(vec![image(None, MediaState::Idle)], false);
    conversation.merge(vec![image(None, MediaState::Idle)], true);
    let media = conversation
        .message("picture")
        .and_then(|message| message.content.media().cloned())
        .expect("still present");
    assert_eq!(media.path, Some(downloaded));
    assert_eq!(media.state, MediaState::Failed("gone".into()));
    // A copy with its own path replaces the in-memory one.
    let relocated = PathBuf::from("/elsewhere/picture.jpg");
    conversation.merge(
        vec![image(Some(relocated.clone()), MediaState::Idle)],
        false,
    );
    let media = conversation
        .message("picture")
        .and_then(|message| message.content.media().cloned())
        .expect("still present");
    assert_eq!(media.path, Some(relocated));
    assert_eq!(media.state, MediaState::Idle);
}

/// Checks that clicking a pending video note resumes playback only after its download arrives.
#[test]
fn a_video_note_clicked_before_download_plays_once_it_arrives() {
    let mut app = app();
    app.video.silence();
    let chat = "fixture@s.whatsapp.net";
    let mut clip = message(chat, "clip", 1);
    clip.content = Content::Video {
        caption: None,
        media: Media {
            mime: "video/mp4".into(),
            size: 100,
            width: None,
            height: None,
            album: None,
            path: None,
            state: MediaState::Idle,
        },
        seconds: Some(3),
        gif: false,
        note: true,
    };
    app.conversations
        .entry(chat.into())
        .or_default()
        .merge(vec![clip], false);
    app.open_chat = Some(chat.into());
    let ctx = egui::Context::default();
    app.apply(Action::PlayVideoWhenDownloaded("clip".into()), &ctx);
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let path = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/video/sample.mp4"
    ));
    events
        .send(Event::Media {
            card: None,
            chat: chat.into(),
            message: "clip".into(),
            result: Ok(path.clone()),
        })
        .unwrap();
    app.handle_events();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    app.apply_actions(&ctx);
    assert_eq!(app.video.message(), Some("clip"));
    // A round video message is played like a voice message.
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::MarkPlayed { message, .. }) if message == "clip"
    ));
    // Leaving the chat stops it.
    app.open_chat = None;
    app.tick_video(&ctx);
    assert!(app.video.message().is_none());
}

/// Choosing a font saves the choice and installs it at once.
#[test]
fn choosing_a_font_saves_and_applies_it() {
    use crate::settings::FontChoice;
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    assert_eq!(app.settings.font, FontChoice::System);
    app.apply(Action::SetFont(FontChoice::Inter), &ctx);
    assert_eq!(app.settings.font, FontChoice::Inter);
    assert!(crate::theme::inter_chosen());
    app.apply(Action::SetFont(FontChoice::System), &ctx);
    assert_eq!(app.settings.font, FontChoice::System);
    assert!(!crate::theme::inter_chosen());
}

/// A video opens in the viewer at a size worth the room, goes back to
/// its message at the bubble's, and does not outlive the chat.
#[test]
fn a_video_covers_the_window_and_goes_back_to_its_message() {
    let mut app = app();
    app.video.silence();
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    let ctx = egui::Context::default();
    let path = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/video/sample.mp4"
    ));
    let media = Media {
        album: None,
        mime: "video/mp4".into(),
        size: 1,
        width: None,
        height: None,
        path: Some(path.clone()),
        state: MediaState::Idle,
    };
    app.conversations.entry(chat.into()).or_default().messages = vec![Message {
        content: Content::Video {
            caption: None,
            media,
            seconds: None,
            gif: false,
            note: false,
        },
        ..message(chat, "clip", 1)
    }];
    let bubble = app.video.side();
    let expand = || Action::ExpandVideo {
        message: "clip".into(),
        path: path.clone(),
    };
    let viewing = |app: &App| {
        app.image_preview
            .as_ref()
            .is_some_and(|preview| preview.message() == "clip")
    };

    // Not loaded yet: it starts in the viewer, already at the larger size.
    app.apply(expand(), &ctx);
    assert_eq!(app.video.message(), Some("clip"));
    assert!(viewing(&app) && app.video.is_active());
    assert!(
        app.image_preview
            .as_ref()
            .unwrap()
            .shows_video(&app.viewer_media),
        "a video from its bubble is a clip, whatever the album says"
    );
    assert!(app.video.side() > bubble);

    app.apply(Action::CloseImagePreview, &ctx);
    assert!(app.image_preview.is_none());
    assert_eq!(app.video.side(), bubble);
    assert!(
        app.video.message().is_none(),
        "closing the viewer stops the clip, even one its bubble could show"
    );

    // Playing in its bubble, expanding it keeps it playing in the viewer.
    app.apply(
        Action::PlayVideo {
            message: "clip".into(),
            path: path.clone(),
        },
        &ctx,
    );
    assert!(app.video.is_active());
    app.apply(expand(), &ctx);
    assert!(viewing(&app) && app.video.is_active());

    // Leaving the chat stops the video and takes the viewer down with it.
    app.open_chat = None;
    app.tick_video(&ctx);
    assert!(app.video.message().is_none());
    assert!(app.image_preview.is_none());
    assert_eq!(app.video.side(), bubble);
}

/// A motion photo's clip plays over its photo in the viewer; going back
/// to the photo, or closing the viewer, stops it, since the photo's
/// bubble has no player to take it back.
#[test]
fn a_motion_clip_plays_over_its_photo_and_stops_with_it() {
    let mut app = app();
    app.video.silence();
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    let ctx = egui::Context::default();
    let clip = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/video/sample.mp4"
    ));
    let photo = PathBuf::from("/fixture/photo.jpg");
    let media = Media {
        album: None,
        mime: "image/jpeg".into(),
        size: 1,
        width: None,
        height: None,
        path: Some(photo.clone()),
        state: MediaState::Idle,
    };
    app.conversations.entry(chat.into()).or_default().messages = vec![Message {
        content: Content::Image {
            caption: None,
            media,
            motion: Some(crate::model::Motion {
                path: Some(clip.clone()),
                ..Default::default()
            }),
        },
        ..message(chat, "photo", 1)
    }];
    let play = || Action::ExpandVideo {
        message: "photo".into(),
        path: clip.clone(),
    };

    app.apply(play(), &ctx);
    let preview = app.image_preview.as_ref().expect("the viewer opens");
    assert_eq!(preview.message(), "photo", "the photo stays the item");
    assert_eq!(preview.path(), Some(photo.as_path()));
    assert_eq!(preview.motion(), Some(clip.as_path()));
    assert_eq!(app.video.message(), Some("photo"));

    // Back to the photo, which the album does not hold yet.
    app.apply(
        Action::ViewImage {
            card: None,
            message: "photo".into(),
        },
        &ctx,
    );
    let preview = app.image_preview.as_ref().unwrap();
    assert_eq!(preview.motion(), None);
    assert_eq!(preview.path(), Some(photo.as_path()));
    assert!(app.video.message().is_none(), "the clip stops");

    app.apply(play(), &ctx);
    assert_eq!(app.video.message(), Some("photo"));
    app.apply(Action::CloseImagePreview, &ctx);
    assert!(app.video.message().is_none(), "nothing takes the clip back");
}

/// Checks that repeated media clicks do not duplicate an active download command.
#[test]
fn repeated_download_clicks_do_not_queue_more_requests() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let chat = "fixture@s.whatsapp.net";
    let mut attachment = message(chat, "picture", 1);
    attachment.content = Content::Image {
        motion: None,
        caption: None,
        media: Media {
            mime: "image/jpeg".into(),
            size: 100,
            width: None,
            height: None,
            album: None,
            path: None,
            state: MediaState::Idle,
        },
    };
    app.conversations
        .entry(chat.into())
        .or_default()
        .merge(vec![attachment], false);
    let ctx = egui::Context::default();
    for _ in 0..2 {
        app.apply(
            Action::Download {
                manual: false,
                card: None,
                chat: chat.into(),
                message: "picture".into(),
            },
            &ctx,
        );
    }
    assert!(matches!(commands.try_recv(), Ok(Command::Download { .. })));
    assert!(commands.try_recv().is_err());
    let (backend, events) = Backend::detached();
    app.backend = backend;
    events
        .send(Event::Media {
            card: None,
            chat: chat.into(),
            message: "picture".into(),
            result: Err("Download timed out".into()),
        })
        .unwrap();
    app.handle_events();
    assert!(matches!(
        app.media_of(chat, "picture").map(|media| &media.state),
        Some(MediaState::Failed(_))
    ));
    assert!(app.toasts.is_empty());
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    app.apply(
        Action::Download {
            manual: true,
            card: None,
            chat: chat.into(),
            message: "picture".into(),
        },
        &ctx,
    );
    assert!(matches!(commands.try_recv(), Ok(Command::Download { .. })));
}

/// The viewer browses the album the archive holds, which reaches older
/// messages than the loaded transcript. Downloading one of those has to
/// reach the worker all the same: it reads the download keys from the
/// archive, so a message that is not in `conversations` is not a reason to
/// drop the request.
#[test]
fn a_download_for_a_message_outside_the_loaded_transcript_reaches_the_worker() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let chat = "fixture@s.whatsapp.net";
    let ctx = egui::Context::default();
    assert!(!app.conversations.contains_key(chat));
    app.apply(
        Action::Download {
            manual: true,
            card: None,
            chat: chat.into(),
            message: "older-picture".into(),
        },
        &ctx,
    );
    assert!(matches!(commands.try_recv(), Ok(Command::Download { .. })));
}

/// Checks that carousel download results update only the requested card.
#[test]
fn carousel_downloads_track_each_card_separately() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let chat = "fixture@s.whatsapp.net";
    let card = || crate::model::InteractiveCard {
        image: Some(Media {
            mime: "image/jpeg".into(),
            size: 100,
            width: None,
            height: None,
            album: None,
            path: None,
            state: MediaState::Idle,
        }),
        ..Default::default()
    };
    let mut carousel = message(chat, "carousel", 1);
    carousel.content = Content::Interactive {
        text: String::new(),
        card: Some(Box::new(crate::model::InteractiveCard {
            carousel: vec![card(), card()],
            ..Default::default()
        })),
    };
    app.conversations
        .entry(chat.into())
        .or_default()
        .merge(vec![carousel.clone()], false);
    let images = |app: &App| -> Vec<Media> {
        match &app.conversations[chat].message("carousel").unwrap().content {
            Content::Interactive {
                card: Some(card), ..
            } => card
                .carousel
                .iter()
                .map(|card| card.image.clone().unwrap())
                .collect(),
            _ => Vec::new(),
        }
    };
    let ctx = egui::Context::default();
    app.apply(
        Action::Download {
            manual: true,
            card: Some(1),
            chat: chat.into(),
            message: "carousel".into(),
        },
        &ctx,
    );
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::Download { card: Some(1), .. })
    ));
    let states = |app: &App| {
        images(app)
            .into_iter()
            .map(|media| media.state)
            .collect::<Vec<_>>()
    };
    assert_eq!(states(&app), [MediaState::Idle, MediaState::Downloading]);
    // A worker update carries no download state; the card keeps its own.
    let (backend, events) = Backend::detached();
    app.backend = backend;
    events
        .send(Event::MessageUpdated(Box::new(carousel)))
        .unwrap();
    app.handle_events();
    assert_eq!(states(&app), [MediaState::Idle, MediaState::Downloading]);
    let path = PathBuf::from("/cache/whatsappbro/media/carousel-card-1.jpg");
    events
        .send(Event::Media {
            card: Some(1),
            chat: chat.into(),
            message: "carousel".into(),
            result: Ok(path.clone()),
        })
        .unwrap();
    app.handle_events();
    let images = images(&app);
    assert_eq!(images[0].path, None);
    assert_eq!(images[1].path, Some(path));
    assert_eq!(images[1].state, MediaState::Idle);
}

/// Checks that refusing a text send restores both draft text and the original quote target.
#[test]
fn sending_a_message_scrolls_the_chat_list_to_the_top() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (backend, _commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.chats
        .push(Chat::new("other@s.whatsapp.net".into(), "Other".into()));
    app.dialog = Some(Dialog::Forward {
        chat: chat.into(),
        messages: vec!["fixture-message".into()],
    });
    app.forward_recipients = vec!["other@s.whatsapp.net".into()];
    let sends = [
        Action::SendText {
            chat: chat.into(),
            text: "Text fixture".into(),
            quoting: None,
        },
        Action::SendSticker(PathBuf::from("sticker.webp")),
        Action::ShareStickerPack(PathBuf::from("sticker-pack")),
        Action::ConfirmForward,
        Action::CreatePoll {
            chat: chat.into(),
            draft: crate::model::PollDraft {
                question: "Question fixture".into(),
                options: vec!["One".into(), "Two".into()],
                multiple: false,
            },
        },
    ];
    for send in sends {
        let name = format!("{send:?}");
        app.scroll_chats_to_top = false;
        app.apply(send, &ctx);
        assert!(app.scroll_chats_to_top, "{name} scrolls the list up");
    }
}

#[test]
fn sending_under_the_favorites_chip_keeps_the_list_in_place() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, _) = App::headless(AppDirs::under(root.path()), Settings::default());
    let (backend, _commands) = Backend::recording();
    app.backend = backend;
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    // Favorites keep the phone's order, so the chat does not move up.
    app.chat_filter = ChatFilter::Favorites;
    app.apply(
        Action::SendText {
            chat: chat.into(),
            text: "Text fixture".into(),
            quoting: None,
        },
        &egui::Context::default(),
    );
    assert!(!app.scroll_chats_to_top);
}
