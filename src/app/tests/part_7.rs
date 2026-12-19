use super::*;


/// Every send preserves hidden private quotes and drafts until their source is authorized.
#[test]
fn hidden_private_quotes_cannot_be_sent_by_any_composer_action() {
    for authorized in [false, true] {
        for kind in 0..7 {
            let mut app = app();
            let (backend, mut commands) = Backend::recording();
            app.backend = backend;
            let group = "12345@g.us";
            let recipient = "15550002222@s.whatsapp.net";
            let mut source = Chat::new(group.into(), "Locked source fixture".into());
            source.locked = true;
            app.chats.extend([
                source,
                Chat::new(recipient.into(), "Recipient fixture".into()),
            ]);
            app.open_chat = Some(recipient.into());
            let target = ReplyTarget {
                id: "original".into(),
                chat: Some(group.into()),
            };
            app.reply_to = Some(target.clone());
            app.settings.chat_lock_code_hash = Some("synthetic authenticated verifier".into());
            if authorized {
                app.enter_locked_folder();
            }
            let action = match kind {
                0 => Action::SendText {
                    chat: recipient.into(),
                    text: "Private draft".into(),
                    quoting: Some(target.clone()),
                },
                1 => {
                    app.stage(Pending::File(PathBuf::from("synthetic-attachment.png")));
                    Action::SendPending {
                        account: app.account().id.clone(),
                        chat: recipient.into(),
                        caption: "Private draft".into(),
                        mentions: Vec::new(),
                    }
                }
                2 => Action::SendSticker(PathBuf::from("synthetic-sticker.webp")),
                3 => Action::SendGif(Gif {
                    id: "fixture".into(),
                    still: None,
                    animated: None,
                    animated_source: None,
                    mp4: "https://example.invalid/fixture.mp4".into(),
                    width: 2,
                    height: 2,
                }),
                4 => {
                    app.unsent_voice = Some((recipient.into(), vec![0.0; 10]));
                    Action::SendRecording
                }
                5 => {
                    app.recording = Some(crate::audio::Recorder::recorded_fixture(vec![
                            0.0;
                            crate::voice::RATE
                                as usize
                        ]));
                    Action::SendRecording
                }
                _ => {
                    app.sticker_draft = Some(crate::model::StickerDraft {
                        source: PathBuf::from("synthetic-sticker.png"),
                        width: 1,
                        height: 1,
                        transparent: false,
                        crop: crate::model::StickerCrop::centered(1, 1),
                        keep_transparent: false,
                        emojis: String::new(),
                    });
                    Action::MakeSticker { send: true }
                }
            };
            app.apply(action, &egui::Context::default());
            let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
            if authorized {
                assert!(
                    sent.iter().any(|command| matches!(command,
                        Command::SendText { quoting: Some(quote), .. } |
                        Command::SendFiles { quoting: Some(quote), .. } |
                        Command::SendSticker { quoting: Some(quote), .. } |
                        Command::SendGif { quoting: Some(quote), .. } |
                        Command::MakeSticker { quoting: Some(quote), .. } |
                        Command::SendVoice { quoting: Some(quote), .. } if quote == &target
                    )),
                    "kind {kind}"
                );
                if kind == 6 {
                    assert_eq!(app.reply_to, Some(target));
                } else {
                    assert!(app.reply_to.is_none());
                }
            } else {
                assert!(
                    !sent.iter().any(|command| matches!(
                        command,
                        Command::SendText { .. }
                            | Command::SendFiles { .. }
                            | Command::SendImage { .. }
                            | Command::SendSticker { .. }
                            | Command::SendGif { .. }
                            | Command::SendVoice { .. }
                            | Command::MakeSticker { .. }
                    )),
                    "kind {kind}"
                );
                assert_eq!(app.reply_to, Some(target));
                if kind <= 1 {
                    assert_eq!(app.composer, "Private draft");
                }
                if kind == 1 {
                    assert_eq!(app.pending.len(), 1);
                }
                if (4..=5).contains(&kind) {
                    assert!(app.unsent_voice.is_some());
                    assert!(app.recording.is_none());
                }
            }
        }
    }
}

/// Checks that sticker dispatch consumes and forwards the pending quote exactly once.
#[test]
fn a_loaded_reply_drops_a_pending_one_and_cancel_drops_both() {
    let mut app = app();
    let chat = "fixture@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.conversations.insert(
        chat.into(),
        Conversation {
            messages: vec![message(chat, "here", 10)],
            ..Default::default()
        },
    );
    app.reply_when_loaded = Some((chat.into(), "gone".into()));
    app.apply(Action::Reply("here".into()), &egui::Context::default());
    assert_eq!(app.reply_to.as_deref(), Some("here"));
    assert!(app.reply_when_loaded.is_none());
    app.apply(Action::CancelReply, &egui::Context::default());
    assert!(app.reply_to.is_none());
    assert!(app.reply_when_loaded.is_none());
}

#[test]
fn locking_a_chat_drops_it_from_the_open_starred_list() {
    let mut app = app();
    let chat = "fixture@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    app.show_starred = true;
    app.starred.push(crate::archive::Starred {
        message: message(chat, "m1", 10),
        starred_at: 10,
    });
    let mut locked = Chat::new(chat.into(), "Ada".into());
    locked.locked = true;
    app.handle_chat_updated(locked, true);
    assert!(app.starred.is_empty());
}

/// Stars synced from the phone arrive in a burst at link time; only a
/// click here that WhatsApp confirmed says so with a toast.
#[test]
fn only_a_confirmed_local_star_toasts() {
    let mut app = app();
    let chat = "fixture@s.whatsapp.net";
    for id in ["m1", "m2", "m3"] {
        app.apply_backend_event(
            Event::StarChanged {
                chat: chat.into(),
                message: id.into(),
                starred: true,
                local: false,
            },
            true,
        );
    }
    assert!(app.toasts.is_empty(), "phone stars stay quiet");
    assert_eq!(app.stars[chat].len(), 3, "but still mark the messages");
    app.apply_backend_event(
        Event::StarChanged {
            chat: chat.into(),
            message: "m4".into(),
            starred: true,
            local: true,
        },
        true,
    );
    assert_eq!(app.toasts.len(), 1);
    assert_eq!(app.toasts[0].message, "Starred");
}

#[test]
fn an_edited_message_replaces_the_open_starred_row() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    app.show_starred = true;
    let chat = "fixture@s.whatsapp.net";
    app.starred.push(crate::archive::Starred {
        message: message(chat, "m1", 10),
        starred_at: 1,
    });
    let mut edited = message(chat, "m1", 11);
    edited.content = Content::text("edited");
    events
        .send(Event::MessageUpdated(Box::new(edited.clone())))
        .unwrap();
    app.handle_events();
    assert_eq!(app.starred[0].message.content, edited.content);
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok())
            .any(|command| { matches!(command, Command::LoadStarred) })
    );
}

#[test]
fn toggling_starred_opens_the_sidebar() {
    let mut app = app();
    app.sidebar_visible = false;
    app.apply(Action::ToggleStarred, &egui::Context::default());
    assert!(app.show_starred);
    assert!(app.sidebar_visible);
}

#[test]
fn sending_a_sticker_consumes_the_pending_reply() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    app.open_chat = Some("fixture@s.whatsapp.net".into());
    app.reply_to = Some("quoted-message".into());

    app.apply(
        Action::SendSticker(std::path::PathBuf::from("sticker.webp")),
        &egui::Context::default(),
    );

    assert!(app.reply_to.is_none());
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::SendSticker {
            chat,
            quoting: Some(id),
            ..
        }) if chat == "fixture@s.whatsapp.net" && id.id == "quoted-message"
    ));
}

/// Checks that oversized attachment clicks are refused before a download command is queued.
#[test]
fn only_a_click_downloads_an_oversized_attachment() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let chat = "peer@s.whatsapp.net";
    let mut attachment = message(chat, "picture", 1);
    attachment.content = Content::Image {
        motion: None,
        caption: None,
        media: Media {
            mime: "image/jpeg".into(),
            size: crate::model::ATTACHMENT_DOWNLOAD_LIMIT + 1,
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

    app.apply(
        Action::Download {
            manual: false,
            card: None,
            chat: chat.into(),
            message: "picture".into(),
        },
        &egui::Context::default(),
    );

    assert!(commands.try_recv().is_err());
    assert!(matches!(
        app.media_of(chat, "picture").map(|media| &media.state),
        Some(MediaState::Failed(_))
    ));

    app.apply(
        Action::Download {
            manual: true,
            card: None,
            chat: chat.into(),
            message: "picture".into(),
        },
        &egui::Context::default(),
    );
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::Download { manual: true, .. })
    ));
    assert!(matches!(
        app.media_of(chat, "picture").map(|media| &media.state),
        Some(MediaState::Downloading)
    ));
}

#[test]
fn history_fidelity_reload_repairs_loaded_order_and_content() {
    let mut conversation = Conversation::default();
    conversation.merge(
        vec![message("c", "third", 100), message("c", "first", 100)],
        false,
    );
    let refreshed = [("second", 2), ("first", 1), ("third", 3)]
        .into_iter()
        .map(|(id, order)| Message {
            history_order: Some(order),
            content: Content::text(format!("updated {id}")),
            edited: true,
            ..message("c", id, 100)
        })
        .collect::<Vec<_>>();
    conversation.merge(refreshed.clone(), true);
    conversation.merge(refreshed, true);
    assert_eq!(
        conversation
            .messages
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["first", "second", "third"]
    );
    assert!(conversation.messages.iter().all(|m| m.edited));
    assert_eq!(
        conversation.messages[0].content,
        Content::text("updated first")
    );
}

#[test]
fn conversations_merge_pages_without_duplicates() {
    let mut conversation = Conversation::default();
    conversation.merge(vec![message("c", "b", 2), message("c", "c", 3)], false);
    conversation.merge(vec![message("c", "a", 1), message("c", "b", 2)], true);
    let ids: Vec<&str> = conversation
        .messages
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(ids, vec!["a", "b", "c"]);
    conversation.merge(vec![message("c", "c", 3)], false);
    assert_eq!(conversation.messages.len(), 3);
}

#[test]
fn a_restamped_message_moves_to_its_new_place() {
    let mut app = app();
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let chat = "1@s.whatsapp.net";
    let mut mine = message(chat, "mine", 200);
    mine.from_me = true;
    let restamped = Message {
        timestamp: 120,
        ..mine.clone()
    };
    app.conversations.entry(chat.into()).or_default().merge(
        vec![message(chat, "a", 100), mine, message(chat, "reply", 150)],
        false,
    );
    let ids = |app: &App| {
        app.conversations[chat]
            .messages
            .iter()
            .map(|m| m.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&app), ["a", "reply", "mine"]);
    app.selection = Some((chat.into(), vec!["reply".into(), "mine".into()]));
    // The server's time for our message arrives as an update.
    events
        .send(Event::MessageUpdated(Box::new(restamped)))
        .unwrap();
    app.handle_events();
    assert_eq!(ids(&app), ["a", "mine", "reply"]);
    assert_eq!(
        app.selection.as_ref().map(|(_, ids)| ids.as_slice()),
        Some(["mine".to_owned(), "reply".to_owned()].as_slice()),
        "the selection follows the chat's order"
    );
}

/// Events of a hidden account are checked against that account's chats,
/// so they must not prune the selection the window holds.
#[test]
fn a_hidden_accounts_event_keeps_the_window_selection() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _commands) = two_accounts(directory.path());
    let chat = "15550003333@s.whatsapp.net";
    app.conversations
        .entry(chat.into())
        .or_default()
        .merge(vec![message(chat, "reply", 150)], false);
    app.selection = Some((chat.into(), vec!["reply".into()]));
    app.active = 1;
    app.events_hidden = true;
    app.apply_backend_event(Event::Info("Contact saved".into()), false);
    app.events_hidden = false;
    app.active = 0;
    assert_eq!(
        app.selection,
        Some((chat.into(), vec!["reply".into()])),
        "the window's selection survives another account's event"
    );
}

#[test]
fn a_jump_flash_rises_holds_and_fades_out() {
    assert_eq!(JumpHighlight::strength(-1.0), 0.0);
    assert_eq!(JumpHighlight::strength(0.0), 0.0);
    assert_eq!(JumpHighlight::strength(0.5), 1.0);
    let fading = JumpHighlight::strength(1.5);
    assert!(fading > 0.0 && fading < 1.0, "{fading}");
    assert_eq!(JumpHighlight::strength(JumpHighlight::DURATION), 0.0);
    assert_eq!(JumpHighlight::strength(10.0), 0.0);
}

#[test]
fn the_chat_search_scans_once_after_the_typing_stops() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = App::headless(AppDirs::under(directory.path()), Settings::default()).0;
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    for text in ["e", "en", "eng"] {
        app.apply(Action::Search(text.into()), &ctx);
        assert!(app.search_due.is_some(), "the scan waits for {text}");
    }
    assert!(
        commands.try_recv().is_err(),
        "no scan of the archive while the reader is still typing"
    );
    // The wait ends: the text in force is scanned for once.
    app.search_due = Some(Instant::now());
    app.tick(&ctx);
    let queries: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::SearchMessages { query } => Some(query),
            _ => None,
        })
        .collect();
    assert_eq!(queries, ["eng"]);
    assert!(app.search_due.is_none());
}

/// An answer to an earlier scan cannot end the wait a later keystroke
/// started: typing "a", "ab" and back to "a" keeps its scan.
#[test]
fn an_older_hit_list_keeps_the_scan_a_later_keystroke_asked_for() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = App::headless(AppDirs::under(directory.path()), Settings::default()).0;
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    for text in ["a", "ab", "a"] {
        app.apply(Action::Search(text.into()), &ctx);
    }
    let due = app
        .search_due
        .expect("the last keystroke waits its turn before scanning");
    events_for(
        &mut app,
        Event::SearchHits {
            query: "a".into(),
            messages: Vec::new(),
        },
    );
    assert_eq!(
        app.search_due,
        Some(due),
        "the answer to the first scan keeps the waiting one"
    );
    app.search_due = Some(Instant::now());
    app.tick(&ctx);
    let queries: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::SearchMessages { query } => Some(query),
            _ => None,
        })
        .collect();
    assert_eq!(queries, ["a"], "the waiting scan still runs");
}

#[test]
fn quotes_and_search_hits_flash_their_message_until_the_chat_changes() {
    let mut app = app();
    let ctx = egui::Context::default();
    let (ada, bob) = ("1@s.whatsapp.net", "2@s.whatsapp.net");
    for chat in [ada, bob] {
        app.chats.push(Chat::new(chat.into(), "Chat".into()));
        app.conversations.insert(
            chat.into(),
            Conversation {
                requested: true,
                complete: true,
                messages: vec![message(chat, "old", 10)],
                ..Default::default()
            },
        );
    }
    app.apply(
        Action::OpenMessage {
            chat: ada.into(),
            message: "old".into(),
        },
        &ctx,
    );
    assert_eq!(
        app.jump_highlight,
        Some(JumpHighlight::new(ada.into(), "old".into()))
    );
    app.jump_highlight = None;
    app.apply(Action::ScrollTo("old".into()), &ctx);
    assert_eq!(
        app.jump_highlight,
        Some(JumpHighlight::new(ada.into(), "old".into()))
    );
    app.open_chat(bob.into());
    assert_eq!(app.jump_highlight, None);
}

#[test]
fn a_search_hit_opens_its_chat_at_the_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    let conversation = Conversation {
        requested: true,
        complete: true,
        messages: vec![message(chat, "old", 10)],
        ..Default::default()
    };
    app.conversations.insert(chat.into(), conversation);
    app.apply(
        Action::OpenMessage {
            chat: chat.into(),
            message: "old".into(),
        },
        &ctx,
    );
    assert_eq!(app.open_chat.as_deref(), Some(chat));
    assert_eq!(app.scroll_anchor.as_deref(), Some("old"));
    assert!(!app.scroll_to_bottom, "aims at the hit, not the end");
}

#[test]
fn ctrl_f_searches_the_open_chat_in_the_pane_and_ctrl_k_the_list() {
    let mut app = app();
    let ctx = egui::Context::default();
    // Without an open chat there is nothing to search inside.
    app.apply(Action::OpenChatSearch, &ctx);
    assert!(!app.chat_search_open);
    app.open_chat = Some("1@s.whatsapp.net".into());
    app.apply(Action::OpenChatSearch, &ctx);
    assert!(app.chat_search_visible());
    assert!(app.focus_chat_search);
    assert!(!app.focus_composer, "the pane's field takes the keyboard");
    // Ctrl+K searches the chat list, and closes the pane.
    app.apply(Action::FocusSearch, &ctx);
    app.apply_actions(&ctx);
    assert!(app.focus_search);
    assert!(!app.chat_search_open);
}

#[test]
fn the_pane_keeps_the_chat_list_search_and_gives_the_composer_back() {
    let mut app = app();
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    app.open_chat = Some(chat.into());
    app.search = "list".into();
    app.apply(Action::OpenChatSearch, &ctx);
    assert!(app.chat_search_open);
    assert_eq!(app.search, "list", "the two searches are independent");
    app.search.clear();
    app.apply(Action::ChatSearch("engine".into()), &ctx);
    app.apply(Action::CloseChatSearch, &ctx);
    assert!(!app.chat_search_open);
    assert!(app.chat_search.is_empty());
    assert!(app.focus_composer, "closing hands the keyboard back");
}

#[test]
fn the_pane_lists_only_the_answer_to_the_query_and_day_in_force() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.open_chat = Some(chat.into());
    app.apply(Action::OpenChatSearch, &ctx);
    let searches = |commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>| {
        std::iter::from_fn(|| commands.try_recv().ok())
            .filter_map(|command| match command {
                Command::SearchChatMessages {
                    query, from, until, ..
                } => Some((query, from.is_some() && until.is_some())),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(searches(&mut commands).is_empty(), "nothing to ask yet");
    app.apply(Action::ChatSearch("eng".into()), &ctx);
    app.apply(Action::ChatSearch(" engine ".into()), &ctx);
    assert_eq!(
        searches(&mut commands),
        [("eng".to_owned(), false), ("engine".to_owned(), false)]
    );
    assert!(app.chat_search_pending);
    let hits =
        |query: &str, from: Option<i64>, until: Option<i64>, ids: &[&str]| Event::ChatHits {
            chat: chat.into(),
            query: query.into(),
            from,
            until,
            messages: ids.iter().map(|id| message(chat, id, 1)).collect(),
            truncated: false,
        };
    // The answer to the query already replaced arrives too late.
    events.send(hits("eng", None, None, &["old"])).unwrap();
    app.handle_events();
    assert!(app.chat_search_hits.is_empty());
    assert!(app.chat_search_pending);
    events
        .send(hits("engine", None, None, &["m1", "m2"]))
        .unwrap();
    app.handle_events();
    assert_eq!(app.chat_search_hits.len(), 2);
    assert!(!app.chat_search_pending);
    // A day narrows the same query, and an answer without it is stale.
    let day = jiff::civil::Date::new(2026, 9, 23).expect("a date");
    app.apply(Action::SetChatSearchDay(Some(day)), &ctx);
    assert_eq!(searches(&mut commands), [("engine".to_owned(), true)]);
    assert_eq!(app.chat_search_day, Some(day));
    assert_eq!(app.chat_search_month, day, "the calendar follows the pick");
    assert!(!app.chat_search_calendar, "picking a day closes it");
    events.send(hits("engine", None, None, &["m3"])).unwrap();
    app.handle_events();
    assert_eq!(app.chat_search_hits.len(), 2, "still the earlier list");
    let (from, until) = app.chat_search_range();
    events.send(hits("engine", from, until, &["m1"])).unwrap();
    app.handle_events();
    assert_eq!(app.chat_search_hits.len(), 1);
    // A day on its own lists that day; with neither, nothing is asked.
    app.apply(Action::ChatSearch(String::new()), &ctx);
    assert_eq!(searches(&mut commands), [(String::new(), true)]);
    app.apply(Action::SetChatSearchDay(None), &ctx);
    assert!(searches(&mut commands).is_empty());
    assert!(app.chat_search_hits.is_empty());
    assert!(!app.chat_search_pending);
    assert_eq!(app.chat_search_range(), (None, None));
}

#[test]
fn a_result_opened_from_the_pane_keeps_the_keyboard_there() {
    let mut app = app();
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    let conversation = Conversation {
        requested: true,
        complete: true,
        messages: vec![message(chat, "hit", 10)],
        ..Default::default()
    };
    app.conversations.insert(chat.into(), conversation);
    app.apply(Action::OpenChat(chat.into()), &ctx);
    app.apply(Action::OpenChatSearch, &ctx);
    app.apply(Action::ChatSearch("engine".into()), &ctx);
    app.apply(
        Action::OpenMessage {
            chat: chat.into(),
            message: "hit".into(),
        },
        &ctx,
    );
    assert!(app.chat_search_open, "the pane stays open");
    assert_eq!(app.chat_search, "engine", "with its query");
    assert!(!app.focus_composer);
    assert_eq!(
        app.jump_highlight
            .as_ref()
            .map(|jump| jump.message.as_str()),
        Some("hit"),
        "and the result flashes"
    );
    // Another chat's search does not follow the reader there.
    let other = "2@s.whatsapp.net";
    app.chats.push(Chat::new(other.into(), "Bo".into()));
    app.apply(Action::OpenChat(other.into()), &ctx);
    assert!(!app.chat_search_open);
    assert!(app.chat_search.is_empty());
}

#[test]
fn clearing_the_search_clears_its_hits() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.search_hits.push(message("1@s.whatsapp.net", "m", 1));
    app.apply(Action::Search(String::new()), &ctx);
    assert!(app.search_hits.is_empty());
}

#[test]
fn the_info_panel_opens_beside_the_chat_and_asks_for_its_media_once() {
    use crate::model::{InfoPanel, InfoView, MediaTab};
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    app.apply(Action::OpenChat(chat.into()), &ctx);
    app.contact_edit = Some(("Ada".into(), String::new()));
    app.apply(Action::OpenInfo(chat.into()), &ctx);
    assert_eq!(
        app.info,
        Some(InfoPanel {
            chat: chat.into(),
            view: InfoView::Overview,
        })
    );
    assert!(app.info_visible());
    assert!(app.dialog.is_none(), "a panel, not a modal");
    assert!(app.contact_edit.is_none(), "opening starts without an edit");
    assert_eq!(media_requests(&mut commands).len(), 1);
    assert!(app.info_media_pending);
    // Opened again for the same chat, from the header, it asks nothing
    // more and returns to the overview.
    app.apply(Action::ShowInfo(InfoView::Media(MediaTab::Docs)), &ctx);
    assert_eq!(
        app.info.as_ref().map(|info| info.view),
        Some(InfoView::Media(MediaTab::Docs))
    );
    app.apply(Action::OpenInfo(chat.into()), &ctx);
    assert!(media_requests(&mut commands).is_empty());
    assert_eq!(
        app.info.as_ref().map(|info| info.view),
        Some(InfoView::Overview)
    );
}

#[test]
fn the_info_panel_and_the_search_pane_never_show_together() {
    let mut app = app();
    let ctx = egui::Context::default();
    let chat = "1@s.whatsapp.net";
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    app.apply(Action::OpenChat(chat.into()), &ctx);
    app.apply(Action::OpenInfo(chat.into()), &ctx);
    app.apply(Action::OpenChatSearch, &ctx);
    assert!(app.chat_search_visible());
    assert!(app.info.is_none(), "the pane takes the panel's place");
    app.apply(Action::OpenInfo(chat.into()), &ctx);
    assert!(app.info_visible());
    assert!(!app.chat_search_open, "and the panel the pane's");
}

#[test]
fn the_info_panel_closes_with_a_chat_switch_a_close_or_a_leave() {
    let mut app = app();
    let ctx = egui::Context::default();
    let (ada, bob) = ("1@s.whatsapp.net", "2@s.whatsapp.net");
    app.chats.push(Chat::new(ada.into(), "Ada".into()));
    app.chats.push(Chat::new(bob.into(), "Bob".into()));
    app.apply(Action::OpenChat(ada.into()), &ctx);
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    app.apply(Action::OpenChat(ada.into()), &ctx);
    assert!(app.info.is_some(), "the same chat again keeps it");
    app.apply(Action::OpenChat(bob.into()), &ctx);
    assert!(app.info.is_none(), "another chat closes it");
    // A member's panel over a group goes when that member's chat is
    // deleted; every panel goes when the chat under it is closed.
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    app.leave_chat(ada);
    assert!(app.info.is_none());
    assert!(app.open_chat.is_some(), "the chat under it stays open");
    app.apply(Action::OpenInfo(bob.into()), &ctx);
    app.apply(Action::CloseChat, &ctx);
    assert!(app.info.is_none());
}

/// The chat under the panel can go without a close or a switch: the
/// account is unlinked, or the open group is left while a member's panel
/// is showing. The panel goes with it either way.
#[test]
fn the_info_panel_goes_when_the_chat_under_it_goes() {
    let mut app = app();
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let ctx = egui::Context::default();
    let group = "1-2@g.us";
    let mira = "2@s.whatsapp.net";
    let mut chat = Chat::new(group.into(), "Rust".into());
    chat.participants = vec![mira.into()];
    app.chats.push(chat);
    app.apply(Action::OpenChat(group.into()), &ctx);
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    app.leave_chat(group);
    assert!(app.open_chat.is_none());
    assert!(
        app.info.is_none(),
        "leaving the open group closes a member's panel"
    );
    app.chats.push(Chat::new(group.into(), "Rust".into()));
    app.apply(Action::OpenChat(group.into()), &ctx);
    app.apply(Action::OpenInfo(group.into()), &ctx);
    events.send(Event::Link(LinkStatus::LoggedOut)).unwrap();
    app.handle_events();
    assert!(app.open_chat.is_none());
    assert!(app.info.is_none(), "unlinking closes the panel");
}

/// A locked chat's media stays private: a member's panel opened from an
/// unlocked group shows who they are, not what was shared with them.
#[test]
fn a_locked_members_media_stays_out_of_the_panel() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    let group = "1-2@g.us";
    let mira = "2@s.whatsapp.net";
    let mut chat = Chat::new(group.into(), "Rust".into());
    chat.participants = vec![mira.into()];
    app.chats.push(chat);
    let mut private = Chat::new(mira.into(), "Mira".into());
    private.locked = true;
    app.chats.push(private);
    app.apply(Action::OpenChat(group.into()), &ctx);
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    assert!(app.info.is_some(), "the identity still shows");
    assert!(!app.info_media_allowed(), "the media section does not");
    assert!(media_requests(&mut commands).is_empty(), "nothing is asked");
    assert!(!app.info_media_pending);
    // A change in that chat does not ask either.
    events_for(&mut app, Event::ChatSharedChanged(mira.into()));
    assert!(media_requests(&mut commands).is_empty());
}

#[test]
fn media_arrives_for_the_shown_chat_only_and_leaves_with_the_panel() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let (ada, bob) = ("1@s.whatsapp.net", "2@s.whatsapp.net");
    app.chats.push(Chat::new(ada.into(), "Ada".into()));
    app.apply(Action::OpenChat(ada.into()), &ctx);
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    let request = media_requests(&mut commands)[0].1;
    events
        .send(media_listing(request, bob, &["theirs"]))
        .unwrap();
    app.handle_events();
    assert!(
        app.info_media.is_none(),
        "another chat's listing is ignored"
    );
    assert!(app.info_media_pending);
    events
        .send(media_listing(request, ada, &["photo"]))
        .unwrap();
    app.handle_events();
    assert_eq!(
        app.info_media.as_ref().map(|media| media.media.len()),
        Some(1)
    );
    assert!(!app.info_media_pending);
    app.apply(Action::CloseInfo, &ctx);
    assert!(app.info.is_none());
    assert!(app.info_media.is_none(), "closing drops the listing");
    assert!(app.focus_composer, "and hands the keyboard back");
}

/// A refreshed listing frees the pictures it no longer lists, and
/// another chat's panel frees the rest, on the panel's next frame and
/// not only once the panel closes.
#[test]
fn pictures_a_listing_drops_are_freed_while_the_panel_stays() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let (ada, bob) = ("1@s.whatsapp.net", "2@s.whatsapp.net");
    app.chats.push(Chat::new(ada.into(), "Ada".into()));
    app.chats.push(Chat::new(bob.into(), "Bob".into()));
    app.apply(Action::OpenChat(ada.into()), &ctx);
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    let uri = |id| crate::ui::info::thumbnail_uri(ada, id);
    let registered = |uri: &str| ctx.try_load_bytes(uri).is_ok();
    let frame = |app: &mut App| {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::ui::info::release_thumbnails(app, ui.ctx());
            crate::ui::info::show(app, ui);
        });
        output.textures_delta.clear();
    };
    let request = media_requests(&mut commands)[0].1;
    events
        .send(media_listing(request, ada, &["old", "kept"]))
        .unwrap();
    app.handle_events();
    for id in ["old", "kept"] {
        crate::image_cache::include(&ctx, &uri(id), b"picture");
    }
    events.send(Event::ChatSharedChanged(ada.into())).unwrap();
    app.handle_events();
    let request = media_requests(&mut commands)[0].1;
    events
        .send(media_listing(request, ada, &["kept", "new"]))
        .unwrap();
    app.handle_events();
    frame(&mut app);
    assert!(app.info_visible());
    assert!(!registered(&uri("old")), "the dropped picture is freed");
    assert!(registered(&uri("kept")), "a picture still listed stays");
    // A member's panel opened over the same chat lists another chat.
    app.apply(Action::OpenInfo(bob.into()), &ctx);
    frame(&mut app);
    assert!(app.info_visible());
    assert!(!registered(&uri("kept")), "the first chat's go too");
}

/// A chat's new picture arrives under the file name of its old one, and
/// the window reads it afresh instead of keeping the old one it loaded.
#[test]
fn a_changed_chat_picture_is_read_again() {
    let mut app = app();
    let (backend, _commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let group = "fixture@g.us";
    let path = std::path::PathBuf::from("/cache/avatars/fixture.jpg");
    let uri = crate::util::image_uri(&path);
    let picture = |events: &std::sync::mpsc::Sender<Event>| {
        events
            .send(Event::Avatar {
                id: group.into(),
                full: false,
                path: Some(path.clone()),
            })
            .unwrap();
    };
    picture(&events);
    app.background_frame(&ctx);
    crate::image_cache::include(&ctx, &uri, b"old picture");
    assert!(
        ctx.try_load_bytes(&uri).is_ok(),
        "the old picture is loaded"
    );
    picture(&events);
    app.background_frame(&ctx);
    let old = matches!(
        ctx.try_load_bytes(&uri),
        Ok(egui::load::BytesPoll::Ready { bytes, .. }) if bytes.as_ref() == b"old picture"
    );
    assert!(!old, "the old picture is gone, so the new file is read");
    assert_eq!(app.avatars.get(group), Some(&Some(path)));
}

/// A picture a listing drops and the next one lists again, before the
/// panel draws a frame, stays: it is not freed while it is shown.
#[test]
fn a_picture_listed_again_before_a_frame_is_not_freed() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let ada = "1@s.whatsapp.net";
    app.chats.push(Chat::new(ada.into(), "Ada".into()));
    app.apply(Action::OpenChat(ada.into()), &ctx);
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    let uri = crate::ui::info::thumbnail_uri(ada, "photo");
    for listed in [&["photo"][..], &[], &["photo"]] {
        events.send(Event::ChatSharedChanged(ada.into())).unwrap();
        app.handle_events();
        let request = media_requests(&mut commands)
            .last()
            .map(|(_, request)| *request)
            .unwrap_or(app.info_media_request);
        events.send(media_listing(request, ada, listed)).unwrap();
        app.handle_events();
    }
    crate::image_cache::include(&ctx, &uri, b"picture");
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        crate::ui::info::release_thumbnails(&mut app, ui.ctx());
        crate::ui::info::show(&mut app, ui);
    });
    output.textures_delta.clear();
    assert!(ctx.try_load_bytes(&uri).is_ok(), "the listed picture stays");
}

/// The pictures of a panel that closed are freed on the next frame even
/// when that frame only draws the login or lock screen.
#[test]
fn a_closed_panels_pictures_are_freed_on_the_login_screen() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let ada = "1@s.whatsapp.net";
    app.chats.push(Chat::new(ada.into(), "Ada".into()));
    app.apply(Action::OpenChat(ada.into()), &ctx);
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    let request = media_requests(&mut commands)[0].1;
    events
        .send(media_listing(request, ada, &["photo"]))
        .unwrap();
    app.handle_events();
    let uri = crate::ui::info::thumbnail_uri(ada, "photo");
    crate::image_cache::include(&ctx, &uri, b"picture");
    app.apply(Action::CloseInfo, &ctx);
    app.link = crate::backend::LinkStatus::LoggedOut;
    assert!(!app.is_linked(), "the frame draws the login screen");
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        crate::ui::show(&mut app, ui);
    });
    output.textures_delta.clear();
    assert!(ctx.try_load_bytes(&uri).is_err(), "the picture is freed");
}

/// Closing and reopening the panel asks again; the first request's
/// answer, arriving late, must not clear the wait for the second.
#[test]
fn only_the_newest_requests_answer_is_accepted() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let ada = "1@s.whatsapp.net";
    app.chats.push(Chat::new(ada.into(), "Ada".into()));
    app.apply(Action::OpenChat(ada.into()), &ctx);
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    app.apply(Action::CloseInfo, &ctx);
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    let requests = media_requests(&mut commands);
    assert_eq!(requests.len(), 2);
    assert_ne!(requests[0].1, requests[1].1, "each request is its own");
    events
        .send(media_listing(requests[0].1, ada, &["old"]))
        .unwrap();
    app.handle_events();
    assert!(app.info_media.is_none(), "the first answer is stale");
    assert!(app.info_media_pending, "and the second is still due");
    events
        .send(media_listing(requests[1].1, ada, &["new"]))
        .unwrap();
    app.handle_events();
    assert_eq!(
        app.info_media
            .as_ref()
            .map(|media| media.media[0].id.as_str()),
        Some("new")
    );
    assert!(!app.info_media_pending);
}

/// A stale listing is one event of a batch; the ones after it in the
/// same batch still count.
#[test]
fn a_stale_listing_does_not_drop_the_rest_of_its_batch() {
    let mut app = app();
    let (backend, events) = Backend::detached();
    app.backend = backend;
    let ctx = egui::Context::default();
    let ada = "1@s.whatsapp.net";
    app.chats.push(Chat::new(ada.into(), "Ada".into()));
    app.apply(Action::OpenChat(ada.into()), &ctx);
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    events.send(media_listing(999, ada, &["stale"])).unwrap();
    events
        .send(Event::Presence {
            id: ada.into(),
            online: true,
            last_seen: None,
        })
        .unwrap();
    app.handle_events();
    assert!(app.info_media.is_none());
    assert!(
        app.presence
            .get(ada)
            .is_some_and(|presence| presence.online),
        "the event after the stale listing was applied"
    );
}

/// A listing the worker could not make is reported, not waited for, and
/// can be asked for again.
#[test]
fn a_failed_listing_is_reported_and_can_be_asked_for_again() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let ada = "1@s.whatsapp.net";
    app.chats.push(Chat::new(ada.into(), "Ada".into()));
    app.apply(Action::OpenChat(ada.into()), &ctx);
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    let first = media_requests(&mut commands)[0].1;
    events
        .send(Event::ChatShared {
            request: first,
            result: Err("disk".into()),
        })
        .unwrap();
    app.handle_events();
    assert!(!app.info_media_pending, "nothing is waited for");
    assert!(app.info_media_failed, "and the panel says so");
    app.apply(Action::RetryInfoMedia, &ctx);
    let again = media_requests(&mut commands);
    assert_eq!(again.len(), 1);
    assert_ne!(again[0].1, first);
    assert!(app.info_media_pending);
    events
        .send(media_listing(again[0].1, ada, &["photo"]))
        .unwrap();
    app.handle_events();
    assert!(!app.info_media_failed);
    assert_eq!(
        app.info_media.as_ref().map(|media| media.media.len()),
        Some(1)
    );
}

/// The worker says when what the panel lists changed in the archive;
/// the app asks again on that word alone, one request at a time.
/// Receipts, reactions, pages and even new messages in the transcript
/// are not that word.
#[test]
fn the_workers_change_signal_refreshes_the_listing_one_request_at_a_time() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let (ada, bob) = ("1@s.whatsapp.net", "2@s.whatsapp.net");
    app.chats.push(Chat::new(ada.into(), "Ada".into()));
    let picture = |id: &str, timestamp: i64| Message {
        content: Content::Image {
            motion: None,
            caption: None,
            media: Media {
                album: None,
                mime: "image/jpeg".into(),
                size: 1,
                width: None,
                height: None,
                path: None,
                state: MediaState::Idle,
            },
        },
        ..message(ada, id, timestamp)
    };
    app.conversations.insert(
        ada.into(),
        Conversation {
            requested: true,
            complete: true,
            messages: vec![picture("photo", 10)],
            ..Default::default()
        },
    );
    app.apply(Action::OpenChat(ada.into()), &ctx);
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    let request = media_requests(&mut commands)[0].1;
    events
        .send(media_listing(request, ada, &["photo"]))
        .unwrap();
    app.handle_events();
    let mut read = picture("photo", 10);
    read.status = Delivery::Read;
    events.send(Event::MessageUpdated(Box::new(read))).unwrap();
    let mut liked = picture("photo", 10);
    liked.reactions.push(crate::model::Reaction {
        sender: ada.into(),
        from_me: false,
        emoji: "❤️".into(),
    });
    events.send(Event::MessageUpdated(Box::new(liked))).unwrap();
    events
        .send(Event::Messages {
            chat: ada.into(),
            messages: vec![picture("older", 1)],
            older: true,
            complete: true,
        })
        .unwrap();
    events
        .send(Event::Messages {
            chat: ada.into(),
            messages: vec![picture("fresh", 12)],
            older: false,
            complete: true,
        })
        .unwrap();
    events.send(Event::ChatSharedChanged(bob.into())).unwrap();
    app.handle_events();
    assert!(
        media_requests(&mut commands).is_empty(),
        "the transcript's events are not the archive's word"
    );
    events.send(Event::ChatSharedChanged(ada.into())).unwrap();
    events.send(Event::ChatSharedChanged(ada.into())).unwrap();
    app.handle_events();
    let asked = media_requests(&mut commands);
    assert_eq!(asked.len(), 1, "one request at a time");
    events
        .send(media_listing(asked[0].1, ada, &["fresh", "photo"]))
        .unwrap();
    app.handle_events();
    assert_eq!(
        media_requests(&mut commands).len(),
        1,
        "the change during the wait is asked for once it is over"
    );
}

/// A locked member's panel opened while the locked folder was open goes
/// when lock authentication ends: the folder closes, the window goes, or
/// the chat is locked under it. Its listing and the answer it was
/// waiting for go with it.
#[test]
fn the_end_of_lock_authentication_takes_a_locked_panel_with_it() {
    use crate::model::{InfoView, MediaTab};
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let group = "1-2@g.us";
    let mira = "2@s.whatsapp.net";
    let mut chat = Chat::new(group.into(), "Rust".into());
    chat.participants = vec![mira.into()];
    app.chats.push(chat);
    let mut private = Chat::new(mira.into(), "Mira".into());
    private.locked = true;
    app.chats.push(private);
    app.settings.set_chat_lock_code(Some("fixture-code"));
    app.apply(Action::OpenChat(group.into()), &ctx);
    app.enter_locked_folder();
    assert!(app.locked_folder_open());
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    let first = media_requests(&mut commands);
    assert_eq!(first.len(), 1, "listed while the folder is open");
    events
        .send(media_listing(first[0].1, mira, &["theirs"]))
        .unwrap();
    app.handle_events();
    app.apply(Action::ShowInfo(InfoView::Media(MediaTab::Media)), &ctx);
    assert!(app.info_media.is_some());
    app.close_locked_folder();
    assert!(app.info.is_none(), "the folder closing takes the panel");
    assert!(app.info_media.is_none(), "and its listing");
    assert!(!app.info_media_pending);
    assert_eq!(
        app.open_chat.as_deref(),
        Some(group),
        "the group stays open"
    );
    // A late answer to the request made while authenticated is refused.
    app.enter_locked_folder();
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    let second = media_requests(&mut commands);
    assert_eq!(second.len(), 1);
    app.close_locked_folder();
    events
        .send(media_listing(second[0].1, mira, &["theirs"]))
        .unwrap();
    app.handle_events();
    assert!(app.info.is_none() && app.info_media.is_none());
    // The window going away ends the session the same way.
    app.enter_locked_folder();
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    let third = media_requests(&mut commands);
    events
        .send(media_listing(third[0].1, mira, &["theirs"]))
        .unwrap();
    app.handle_events();
    assert!(app.info_media.is_some());
    app.window_gone();
    assert!(app.info.is_none(), "the window going takes the panel");
    assert!(app.info_media.is_none());
    // And a chat locked under its panel, with the folder closed, loses it.
    app.chat_mut(mira).expect("chat").locked = false;
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    let fourth = media_requests(&mut commands);
    events
        .send(media_listing(fourth[0].1, mira, &["theirs"]))
        .unwrap();
    app.handle_events();
    assert!(app.info_media.is_some());
    let mut locked_now = app.chats.clone();
    locked_now
        .iter_mut()
        .find(|chat| chat.id == mira)
        .expect("chat")
        .locked = true;
    events.send(Event::Chats(locked_now)).unwrap();
    app.handle_events();
    assert!(app.info.is_none(), "locking the shown chat takes the panel");
    assert!(app.info_media.is_none());
}

/// A locked member's panel opened before authentication asks for its
/// listing once the locked folder opens, or once the chat is unlocked;
/// opening the same panel again asks only while nothing is loaded.
#[test]
fn a_locked_members_listing_loads_once_the_way_is_open() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let group = "1-2@g.us";
    let mira = "2@s.whatsapp.net";
    let mut chat = Chat::new(group.into(), "Rust".into());
    chat.participants = vec![mira.into()];
    app.chats.push(chat);
    let mut private = Chat::new(mira.into(), "Mira".into());
    private.locked = true;
    app.chats.push(private);
    app.settings.set_chat_lock_code(Some("fixture-code"));
    app.apply(Action::OpenChat(group.into()), &ctx);
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    assert!(
        media_requests(&mut commands).is_empty(),
        "locked: not asked"
    );
    app.enter_locked_folder();
    let asked = media_requests(&mut commands);
    assert_eq!(asked.len(), 1, "authentication asks once");
    assert!(app.info_media_pending);
    events
        .send(media_listing(asked[0].1, mira, &["theirs"]))
        .unwrap();
    app.handle_events();
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    assert!(
        media_requests(&mut commands).is_empty(),
        "reopening with a listing loaded asks nothing"
    );
    // Opened again with nothing loaded: the chat was unlocked meanwhile.
    app.close_locked_folder();
    assert!(app.info.is_none());
    app.chat_mut(mira).expect("chat").locked = true;
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    assert!(media_requests(&mut commands).is_empty());
    app.chat_mut(mira).expect("chat").locked = false;
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    assert_eq!(
        media_requests(&mut commands).len(),
        1,
        "reopening with nothing loaded asks once"
    );
    // The phone unlocking the chat opens the way too.
    app.apply(Action::CloseInfo, &ctx);
    app.chat_mut(mira).expect("chat").locked = true;
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    media_requests(&mut commands);
    let mut unlocked = app.chats.clone();
    unlocked
        .iter_mut()
        .find(|chat| chat.id == mira)
        .expect("chat")
        .locked = false;
    events.send(Event::Chats(unlocked)).unwrap();
    app.handle_events();
    assert_eq!(
        media_requests(&mut commands).len(),
        1,
        "an unlocked chat is listed"
    );
}

/// The phone unlocking one chat arrives as that chat's update, not as
/// a new chat list; a panel waiting for it asks once and shows the answer.
#[test]
fn a_chat_the_phone_unlocks_alone_is_listed_in_its_waiting_panel() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let group = "1-2@g.us";
    let mira = "2@s.whatsapp.net";
    let mut chat = Chat::new(group.into(), "Rust".into());
    chat.participants = vec![mira.into()];
    app.chats.push(chat);
    let mut private = Chat::new(mira.into(), "Mira".into());
    private.locked = true;
    app.chats.push(private);
    app.settings.set_chat_lock_code(Some("fixture-code"));
    app.apply(Action::OpenChat(group.into()), &ctx);
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    assert!(
        media_requests(&mut commands).is_empty(),
        "locked: not asked"
    );
    let mut unlocked = app.chat(mira).expect("chat").clone();
    unlocked.locked = false;
    events.send(Event::ChatUpdated(Box::new(unlocked))).unwrap();
    app.handle_events();
    let asked = media_requests(&mut commands);
    assert_eq!(asked.len(), 1, "the unlocked chat is asked for once");
    events
        .send(media_listing(asked[0].1, mira, &["theirs"]))
        .unwrap();
    app.handle_events();
    assert_eq!(
        app.info_media.as_ref().map(|media| media.chat.as_str()),
        Some(mira),
        "and its answer is shown"
    );
}

/// Switching the panel to another chat invalidates the request still
/// out for the first one, even when the new chat cannot be asked for:
/// the old answer is refused, nothing stays pending, and once the new
/// chat may be listed it is asked for exactly once.
#[test]
fn switching_the_panel_while_a_listing_is_due_invalidates_that_request() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let group = "1-2@g.us";
    let mira = "2@s.whatsapp.net";
    let mut chat = Chat::new(group.into(), "Rust".into());
    chat.participants = vec![mira.into()];
    app.chats.push(chat);
    let mut private = Chat::new(mira.into(), "Mira".into());
    private.locked = true;
    app.chats.push(private);
    app.settings.set_chat_lock_code(Some("fixture-code"));
    app.apply(Action::OpenChat(group.into()), &ctx);
    app.apply(Action::OpenInfo(group.into()), &ctx);
    let groups = media_requests(&mut commands);
    assert_eq!(groups.len(), 1);
    app.apply(Action::OpenInfo(mira.into()), &ctx);
    assert!(!app.info_media_pending, "nothing is due for the member");
    events
        .send(media_listing(groups[0].1, group, &["group-photo"]))
        .unwrap();
    app.handle_events();
    assert!(
        app.info_media.is_none(),
        "the group's late answer is refused"
    );
    assert!(!app.info_media_pending);
    app.enter_locked_folder();
    let members = media_requests(&mut commands);
    assert_eq!(members.len(), 1, "authentication asks for the member once");
    events
        .send(media_listing(members[0].1, mira, &["theirs"]))
        .unwrap();
    app.handle_events();
    assert_eq!(
        app.info_media.as_ref().map(|media| media.chat.as_str()),
        Some(mira),
        "and that answer is accepted"
    );
    assert!(!app.info_media_pending);
}

/// A download that finishes lands in the listing too, so a picture
/// without a preview stops being blank once its file is there.
#[test]
fn a_finished_download_lands_in_the_listing() {
    let mut app = app();
    let (backend, mut commands, events) = Backend::recording_with_events();
    app.backend = backend;
    let ctx = egui::Context::default();
    let ada = "1@s.whatsapp.net";
    app.chats.push(Chat::new(ada.into(), "Ada".into()));
    let picture = Message {
        content: Content::Image {
            motion: None,
            caption: None,
            media: Media {
                album: None,
                mime: "image/jpeg".into(),
                size: 1,
                width: None,
                height: None,
                path: None,
                state: MediaState::Idle,
            },
        },
        ..message(ada, "photo", 10)
    };
    app.conversations.insert(
        ada.into(),
        Conversation {
            requested: true,
            complete: true,
            messages: vec![picture.clone()],
            ..Default::default()
        },
    );
    app.apply(Action::OpenChat(ada.into()), &ctx);
    app.apply(Action::OpenInfo(ada.into()), &ctx);
    let request = media_requests(&mut commands)[0].1;
    events
        .send(Event::ChatShared {
            request,
            result: Ok(crate::model::ChatMedia {
                chat: ada.into(),
                media: vec![picture],
                ..Default::default()
            }),
        })
        .unwrap();
    events
        .send(Event::Media {
            card: None,
            chat: ada.into(),
            message: "photo".into(),
            result: Ok(PathBuf::from("photo.jpg")),
        })
        .unwrap();
    app.handle_events();
    let listed = &app.info_media.as_ref().expect("listed").media[0];
    assert_eq!(
        listed
            .content
            .media()
            .and_then(|media| media.path.as_deref()),
        Some(std::path::Path::new("photo.jpg"))
    );
    assert!(media_requests(&mut commands).is_empty(), "no query for it");
}

#[test]
fn matching_contacts_are_people_not_yet_talked_to() {
    let mut app = app();
    app.me = Some("490000000000@s.whatsapp.net".into());
    let contact = |id: &str, name: &str| crate::model::Contact {
        id: id.into(),
        full_name: Some(name.into()),
        first_name: None,
        push_name: None,
    };
    // Exclude contacts that already have chats.
    app.contacts.insert(
        "491700000001@s.whatsapp.net".into(),
        contact("491700000001@s.whatsapp.net", "Ada Lovelace"),
    );
    app.chats.push(Chat::new(
        "491700000001@s.whatsapp.net".into(),
        "Ada Lovelace".into(),
    ));
    // Include contacts without chats.
    app.contacts.insert(
        "491700000002@s.whatsapp.net".into(),
        contact("491700000002@s.whatsapp.net", "Adele Goldberg"),
    );
    // Exclude groups and our own id.
    app.contacts
        .insert("12345@g.us".into(), contact("12345@g.us", "Adventurers"));
    app.contacts.insert(
        "490000000000@s.whatsapp.net".into(),
        contact("490000000000@s.whatsapp.net", "Adah Me"),
    );
    app.search = "ad".into();
    let names: Vec<&str> = app
        .matching_contacts()
        .iter()
        .filter_map(|contact| contact.display_name())
        .collect();
    assert_eq!(names, vec!["Adele Goldberg"]);
    // Match phone-number digits.
    app.search = "491700000002".into();
    assert_eq!(app.matching_contacts().len(), 1);
    app.search = String::new();
    assert!(app.matching_contacts().is_empty());
}

#[test]
fn muting_all_channels_leaves_other_chats_alone() {
    let mut app = app();
    let (backend, mut commands) = Backend::recording();
    app.backend = backend;
    let ctx = egui::Context::default();
    app.chats = vec![
        Chat::new("1@newsletter".into(), "News".into()),
        Chat::new("2@newsletter".into(), "More news".into()),
        Chat::new("3@s.whatsapp.net".into(), "Ada".into()),
    ];
    app.apply(Action::MuteAllChannels(true), &ctx);
    app.apply_actions(&ctx);
    let muted: Vec<String> = std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::SetMuted(chat, Some(0)) => Some(chat),
            _ => None,
        })
        .collect();
    assert_eq!(muted, ["1@newsletter", "2@newsletter"]);
}

#[test]
fn the_unread_chip_finds_a_chat_marked_unread_by_hand() {
    let mut app = app();
    let ctx = egui::Context::default();
    let mut marked = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    marked.marked_unread = true;
    let read = Chat::new("2@s.whatsapp.net".into(), "Grace".into());
    app.chats = vec![marked, read];
    assert_eq!(app.unread_chats(ChatFilter::Unread), 1);
    app.apply(Action::SetChatFilter(ChatFilter::Unread), &ctx);
    let shown: Vec<&str> = app
        .visible_chats()
        .iter()
        .map(|chat| chat.name.as_str())
        .collect();
    assert_eq!(shown, ["Ada"], "the chip finds the chat marked by hand");
    // The app badge counts it too, as WhatsApp does.
    assert_eq!(app.unread_chat_count(), 1);
}

/// Opening a chat where someone mentioned us shows the mention, and
/// reading it takes the "@" away (#487).
#[test]
fn opening_a_chat_goes_to_its_unread_mention() {
    let mut app = app();
    let ctx = egui::Context::default();
    let id = "1-2@g.us";
    let mut club = Chat::new(id.into(), "Club".into());
    club.unread = 3;
    club.unread_mention = Some("m2".into());
    app.chats = vec![club, Chat::new("3@s.whatsapp.net".into(), "Ada".into())];
    app.conversations.entry(id.into()).or_default().merge(
        (1..=4).map(|n| message(id, &format!("m{n}"), n)).collect(),
        false,
    );
    app.apply(Action::OpenChat(id.into()), &ctx);
    assert_eq!(app.open_chat.as_deref(), Some(id));
    assert_eq!(app.scroll_anchor.as_deref(), Some("m2"));
    let chat = app.chat(id).unwrap();
    assert_eq!((chat.unread, chat.unread_mention.as_ref()), (0, None));

    // Without a mention, a chat opens as before.
    app.apply(Action::OpenChat("3@s.whatsapp.net".into()), &ctx);
    app.scroll_anchor = None;
    app.apply(Action::OpenChat(id.into()), &ctx);
    assert_eq!(app.scroll_anchor, None);
}

#[test]
fn the_app_badge_counts_unread_chats_not_messages() {
    let mut app = app();
    let mut busy = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    busy.unread = 7;
    let mut quiet = Chat::new("2@s.whatsapp.net".into(), "Grace".into());
    quiet.unread = 1;
    let mut archived = Chat::new("3@s.whatsapp.net".into(), "Old".into());
    archived.archived = true;
    archived.unread = 4;
    let mut muted = Chat::new("4@s.whatsapp.net".into(), "Loud".into());
    muted.muted_until = Some(i64::MAX);
    muted.unread = 9;
    let read = Chat::new("5@s.whatsapp.net".into(), "Done".into());
    app.chats = vec![busy, quiet, archived, muted, read];
    assert_eq!(app.unread_chat_count(), 2);
}

#[test]
fn channels_have_their_own_chip_and_archived_chats_theirs() {
    let mut app = app();
    let ctx = egui::Context::default();
    let mut friend = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    friend.unread = 1;
    let mut channel = Chat::new("2@newsletter".into(), "News".into());
    channel.unread = 3;
    let mut archived = Chat::new("3@s.whatsapp.net".into(), "Old".into());
    archived.archived = true;
    archived.unread = 2;
    app.chats = vec![friend, channel, archived];
    let names = |app: &App| {
        app.visible_chats()
            .iter()
            .map(|chat| chat.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&app), ["Ada"], "All leaves channels out");
    assert_eq!(app.unread_chats(ChatFilter::Unread), 1);
    assert_eq!(app.unread_chats(ChatFilter::Channels), 1);
    app.apply(Action::SetChatFilter(ChatFilter::Channels), &ctx);
    assert_eq!(names(&app), ["News"]);
    app.apply(Action::ShowArchived(true), &ctx);
    assert_eq!(names(&app), ["Old"]);
    assert_eq!(app.archived_unread(), 1);
    app.apply(Action::SetChatFilter(ChatFilter::All), &ctx);
    assert!(!app.show_archived, "choosing a filter leaves the archive");
    assert_eq!(names(&app), ["Ada"]);
}

#[test]
fn visible_chats_pin_first_and_filter() {
    let mut app = app();
    let mut a = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    a.last_activity = 10;
    let mut b = Chat::new("2@s.whatsapp.net".into(), "Bob".into());
    b.last_activity = 20;
    let mut c = Chat::new("3@s.whatsapp.net".into(), "Cy".into());
    c.last_activity = 5;
    c.pinned = true;
    let mut d = Chat::new("4@s.whatsapp.net".into(), "Dee".into());
    d.archived = true;
    app.chats = vec![b, a, c, d];
    let names: Vec<&str> = app
        .visible_chats()
        .iter()
        .map(|chat| chat.name.as_str())
        .collect();
    assert_eq!(names, vec!["Cy", "Bob", "Ada"]);
    app.search = "ad".into();
    let names: Vec<&str> = app
        .visible_chats()
        .iter()
        .map(|chat| chat.name.as_str())
        .collect();
    assert_eq!(names, vec!["Ada"]);
}
