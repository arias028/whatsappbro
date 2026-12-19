use super::*;


#[test]
fn the_favorites_chip_keeps_the_phone_order_below_pins() {
    let mut app = app();
    let favorite = |id: &str, name: &str, position: u32, activity: i64| {
        let mut chat = Chat::new(id.into(), name.into());
        chat.favorite = true;
        chat.favorite_position = position;
        chat.last_activity = activity;
        chat
    };
    let mut pinned = favorite("3@s.whatsapp.net", "Cy", 2, 1);
    pinned.pinned = true;
    app.chats = vec![
        favorite("1@s.whatsapp.net", "Ada", 1, 30),
        favorite("2@s.whatsapp.net", "Bob", 0, 10),
        pinned,
        Chat {
            last_activity: 1,
            ..Chat::new("4@s.whatsapp.net".into(), "Dee".into())
        },
    ];
    app.chat_filter = ChatFilter::Favorites;
    app.drafts
        .insert("1@s.whatsapp.net".into(), "Unsent favorite".into());
    let names: Vec<&str> = app
        .visible_chats()
        .iter()
        .map(|chat| chat.name.as_str())
        .collect();
    assert_eq!(names, ["Cy", "Bob", "Ada"]);
    app.chat_filter = ChatFilter::All;
    let names: Vec<&str> = app
        .visible_chats()
        .iter()
        .map(|chat| chat.name.as_str())
        .collect();
    assert_eq!(
        names,
        ["Cy", "Ada", "Bob", "Dee"],
        "other chips keep recency"
    );
}

/// Pins retain their order above text and attachment drafts; filtered
/// chats do not reappear merely because they contain a draft.
#[test]
fn pins_stay_above_eligible_text_and_attachment_drafts() {
    let mut app = app();
    let mut chat = |id: &str, activity| {
        let mut chat = Chat::new(id.into(), id.into());
        chat.last_activity = activity;
        app.chats.push(chat);
    };
    chat("pin-old", 1);
    chat("pin-new", 2);
    chat("recent", 50);
    chat("text", 20);
    chat("file", 10);
    chat("locked", 100);
    chat("archived", 100);
    app.chats[0].pinned = true;
    app.chats[0].pinned_at = 10;
    app.chats[1].pinned = true;
    app.chats[1].pinned_at = 20;
    app.chats[5].locked = true;
    app.chats[6].archived = true;
    for id in ["pin-old", "text", "locked", "archived"] {
        app.drafts.insert(id.into(), "Unsent text".into());
    }
    app.open_chat("file".into());
    app.stage_files(vec!["Synthetic document.pdf".into()]);
    app.apply(Action::CloseChat, &egui::Context::default());
    let ids: Vec<_> = app
        .visible_chats()
        .iter()
        .map(|chat| chat.id.clone())
        .collect();
    assert_eq!(ids, ["pin-new", "pin-old", "text", "file", "recent"]);
}

/// A new draft moves only on leaving; reopening and clearing a saved
/// draft cannot move its row while the reader is composing.
#[test]
fn draft_priority_changes_on_leaving_instead_of_typing_or_opening() {
    let mut app = app();
    let mut recent = Chat::new("recent".into(), "Recent".into());
    recent.last_activity = 20;
    // An older chat, not a stranger never written to: those leave the
    // list once their draft is gone.
    let mut draft = Chat::new("draft".into(), "Draft".into());
    draft.last_activity = 10;
    app.chats = vec![recent, draft];
    let ids = |app: &App| -> Vec<String> {
        app.visible_chats()
            .iter()
            .map(|chat| chat.id.clone())
            .collect()
    };
    app.open_chat("draft".into());
    app.composer = "Typing a new draft".into();
    assert_eq!(ids(&app), ["recent", "draft"]);
    app.open_chat("recent".into());
    assert_eq!(ids(&app), ["draft", "recent"]);
    app.open_chat("draft".into());
    assert_eq!(ids(&app), ["draft", "recent"]);
    app.composer.clear();
    assert_eq!(ids(&app), ["draft", "recent"]);
    app.open_chat("recent".into());
    assert_eq!(ids(&app), ["recent", "draft"]);
}

/// Archive drafts can establish the initial startup priority, but a
/// delayed answer cannot promote an active attachment composer.
#[test]
fn late_archived_draft_keeps_an_attachment_composers_priority() {
    for staged_attachment in [false, true] {
        let mut app = app();
        let mut recent = Chat::new("recent".into(), "Recent".into());
        recent.last_activity = 20;
        app.chats = vec![recent, Chat::new("draft".into(), "Draft".into())];
        app.open_chat("draft".into());
        if staged_attachment {
            app.stage_files(vec!["Synthetic document.pdf".into()]);
        }
        assert_eq!(app.visible_chats()[0].id, "recent");
        events_for(
            &mut app,
            Event::Drafts(vec![("draft".into(), "Saved archive text".into())]),
        );
        assert_eq!(app.composer, "Saved archive text");
        assert_eq!(app.pending.len(), usize::from(staged_attachment));
        assert_eq!(
            app.visible_chats()[0].id,
            if staged_attachment { "recent" } else { "draft" },
            "only the untouched startup composer gains draft priority"
        );
        app.open_chat("recent".into());
        assert_eq!(app.visible_chats()[0].id, "draft");
    }
}

/// Identical chat ids in two accounts never share draft priority, and
/// restoring an account keeps its parked draft in the same priority group.
#[test]
fn draft_priority_stays_with_its_account() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _) = two_accounts(directory.path());
    for account in &mut app.accounts {
        let mut recent = Chat::new("recent".into(), "Recent".into());
        recent.last_activity = 20;
        account.chats = vec![recent, Chat::new("draft".into(), "Draft".into())];
    }
    let first = app.account().id.clone();
    let second = app.accounts[1].id.clone();
    app.drafts
        .insert("draft".into(), "First account only".into());
    app.open_chat("draft".into());
    assert_eq!(app.visible_chats()[0].id, "draft");
    app.switch_account(&second);
    app.open_chat("draft".into());
    assert_eq!(app.visible_chats()[0].id, "recent");
    app.switch_account(&first);
    assert_eq!(app.visible_chats()[0].id, "draft");
    assert_eq!(app.composer, "First account only");
}

#[test]
fn the_chat_filter_narrows_the_main_list_only() {
    let mut app = app();
    let mut ada = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    ada.last_activity = 40;
    ada.unread = 2;
    let mut bob = Chat::new("2@s.whatsapp.net".into(), "Bob".into());
    bob.last_activity = 30;
    let mut club = Chat::new("3@g.us".into(), "Club".into());
    club.last_activity = 20;
    club.unread = 1;
    let mut news = Chat::new("4@newsletter".into(), "News".into());
    news.last_activity = 10;
    let mut old = Chat::new("5@g.us".into(), "Old group".into());
    old.archived = true;
    old.unread = 3;
    app.chats = vec![ada, bob, club, news, old];
    let names = |app: &App| -> Vec<String> {
        app.visible_chats()
            .iter()
            .map(|chat| chat.name.clone())
            .collect()
    };
    assert_eq!(
        names(&app),
        ["Ada", "Bob", "Club"],
        "channels have their own chip"
    );
    app.chat_filter = ChatFilter::Channels;
    assert_eq!(names(&app), ["News"]);
    app.chat_filter = ChatFilter::Unread;
    assert_eq!(names(&app), ["Ada", "Club"]);
    app.chat_filter = ChatFilter::Private;
    assert_eq!(names(&app), ["Ada", "Bob"], "no groups or broadcasts");
    app.chat_filter = ChatFilter::Groups;
    assert_eq!(names(&app), ["Club"], "archived groups stay in the archive");
    // Unread chats per chip, archived ones left out.
    assert_eq!(app.unread_chats(ChatFilter::Unread), 2);
    assert_eq!(app.unread_chats(ChatFilter::Private), 1);
    assert_eq!(app.unread_chats(ChatFilter::Groups), 1);
    // Search and the archive ignore the filter.
    app.search = "bob".into();
    assert_eq!(names(&app), ["Bob"]);
    app.search = String::new();
    app.show_archived = true;
    assert_eq!(names(&app), ["Old group"]);
}

#[test]
fn the_unread_filter_keeps_the_open_chat_after_it_is_read() {
    let mut app = app();
    let mut ada = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    ada.unread = 1;
    ada.last_activity = 2;
    let bob = Chat::new("2@s.whatsapp.net".into(), "Bob".into());
    app.chats = vec![ada, bob];
    let mut cy = Chat::new("3@s.whatsapp.net".into(), "Cy".into());
    cy.unread = 1;
    cy.last_activity = 1;
    app.chats.push(cy);
    app.chat_filter = ChatFilter::Unread;
    let ctx = egui::Context::default();
    // Every chat opened from the list stays, not only the latest.
    for index in [0, 2] {
        let id = app.chats[index].id.clone();
        app.apply(Action::KeepUnread(id.clone()), &ctx);
        app.open_chat(id);
        app.chats[index].unread = 0;
    }
    assert_eq!(app.visible_chats().len(), 2, "both still listed once read");
    // Choosing a filter again forgets the kept chats.
    app.apply(Action::SetChatFilter(ChatFilter::Unread), &ctx);
    assert!(app.visible_chats().is_empty());
    // A chat opened from search or a notification is not kept.
    app.chats[0].unread = 1;
    app.open_chat("1@s.whatsapp.net".into());
    app.chats[0].unread = 0;
    assert!(app.visible_chats().is_empty());
    // Nothing is kept under another filter.
    app.apply(Action::SetChatFilter(ChatFilter::Private), &ctx);
    app.apply(Action::KeepUnread("2@s.whatsapp.net".into()), &ctx);
    app.apply(Action::SetChatFilter(ChatFilter::Unread), &ctx);
    assert!(app.visible_chats().is_empty());
}

#[test]
fn people_never_written_to_stay_out_of_the_list_until_searched() {
    let mut app = app();
    let mut ada = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    ada.last_activity = 10;
    let stranger = Chat::new("2@s.whatsapp.net".into(), "Stranger".into());
    let group = Chat::new("3@g.us".into(), "Group".into());
    app.chats = vec![ada, stranger, group];
    let names = |app: &App| {
        app.visible_chats()
            .iter()
            .map(|chat| chat.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&app), ["Ada", "Group"], "groups stay listed");
    app.search = "Stran".into();
    assert_eq!(names(&app), ["Stranger"]);
    app.search.clear();
    app.open_chat("2@s.whatsapp.net".into());
    assert_eq!(names(&app), ["Ada", "Stranger", "Group"]);
    // A draft left unsent keeps the chat listed once it is closed, and
    // parked drafts come before other chats.
    app.open_chat = None;
    app.drafts.insert("2@s.whatsapp.net".into(), "hello".into());
    assert_eq!(names(&app), ["Stranger", "Ada", "Group"]);
}

#[test]
fn strangers_the_reader_kept_stay_listed_and_counted() {
    let mut app = app();
    let stranger = |id: &str| Chat::new(id.into(), id.into());
    let mut pinned = stranger("1@s.whatsapp.net");
    pinned.pinned = true;
    let mut favorite = stranger("2@s.whatsapp.net");
    favorite.favorite = true;
    let mut unread = stranger("3@s.whatsapp.net");
    unread.unread = 1;
    let mut locked = stranger("4@s.whatsapp.net");
    locked.locked = true;
    let mut labeled = stranger("6@s.whatsapp.net");
    labeled.labels = vec!["label".into()];
    let mut archived = stranger("5@s.whatsapp.net");
    archived.archived = true;
    app.chats = vec![pinned, favorite, unread, locked, labeled, archived];
    let unlisted: Vec<bool> = app
        .chats
        .iter()
        .map(|chat| app.unlisted_stranger(chat))
        .collect();
    assert_eq!(unlisted, [false, false, false, false, false, true]);
    assert_eq!(
        app.archived_count(),
        0,
        "Archived does not count a hidden stranger"
    );
    assert_eq!(
        app.locked_count(),
        1,
        "the locked folder keeps a locked stranger"
    );
}

#[test]
fn leaving_the_locked_folder_closes_its_open_conversation() {
    let mut app = app();
    let ctx = egui::Context::default();
    let mut chat = Chat::new("fixture".into(), "Fixture".into());
    chat.locked = true;
    app.chats.push(chat);
    app.settings.set_chat_lock_code(Some("fixture-code"));
    app.search = "fixture-code".into();
    app.locked_folder = true;
    app.open_chat("fixture".into());
    assert!(app.current_chat().is_some());
    app.composer = "fixture draft".into();
    app.reply_to = Some("fixture-message".into());
    app.apply(Action::Search(String::new()), &ctx);
    assert!(app.current_chat().is_none());
    assert!(app.open_chat.is_none());
    assert!(app.composer.is_empty());
    assert!(app.reply_to.is_none());
    assert_eq!(app.drafts["fixture"], "fixture draft");
}

#[test]
fn locked_tab_authenticates_without_using_search_and_relocks_on_filter_change() {
    let mut app = app();
    let ctx = egui::Context::default();
    let mut chat = Chat::new("fixture@g.us".into(), "Secret fixture".into());
    chat.locked = true;
    chat.archived = true;
    app.chats.push(chat);
    app.settings.set_chat_lock_code(Some("test-code"));
    app.apply(Action::OpenLockedFolder, &ctx);
    assert_eq!(app.dialog, Some(Dialog::UnlockLockedChats));
    assert!(app.visible_chats().is_empty());
    app.apply(Action::UnlockLockedFolder("wrong".into()), &ctx);
    assert!(app.chat_lock_error);
    assert!(!app.locked_folder_open());
    app.apply(Action::UnlockLockedFolder("test-code".into()), &ctx);
    assert!(app.locked_folder_open());
    assert!(app.search.is_empty());
    assert_eq!(
        app.visible_chats().len(),
        1,
        "includes archived locked chats"
    );
    app.apply(Action::Search("secret".into()), &ctx);
    assert_eq!(app.visible_chats().len(), 1);
    app.apply(Action::Search("unmatched".into()), &ctx);
    assert!(app.visible_chats().is_empty());
    assert!(app.locked_folder_open());
    app.open_chat("fixture@g.us".into());
    app.apply(Action::SetChatFilter(ChatFilter::All), &ctx);
    assert!(!app.locked_folder_open());
    assert!(app.current_chat().is_none());
    assert!(app.chat_lock_session.is_none());
    app.apply(Action::OpenLockedFolder, &ctx);
    assert_eq!(app.dialog, Some(Dialog::UnlockLockedChats));
}

#[test]
fn code_setup_cannot_replace_an_existing_verifier_and_clears_prompt_state() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.apply(Action::CreateChatLockCode("fixture-code".into()), &ctx);
    assert!(app.locked_folder_open());
    app.apply(Action::CreateChatLockCode("replacement".into()), &ctx);
    assert!(app.settings.verifies_chat_lock_code("fixture-code"));
    app.apply(Action::CloseLockedFolder, &ctx);
    app.apply(Action::OpenLockedFolder, &ctx);
    app.chat_lock_entry = "partial".into();
    app.chat_lock_confirm = "partial".into();
    app.window_gone();
    assert!(app.chat_lock_entry.is_empty());
    assert!(app.chat_lock_confirm.is_empty());
    assert!(app.dialog.is_none());
}

#[test]
fn our_own_chat_is_titled_and_found_by_our_name() {
    let mut app = app();
    let me = "15550000000@s.whatsapp.net";
    app.me = Some(me.into());
    let mut own = Chat::new(me.into(), "You".into());
    own.last_activity = 10;
    let mut ada = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    ada.last_activity = 20;
    app.chats = vec![own, ada];
    assert_eq!(app.chat_title(&app.chats[0].clone()), "You");
    app.me_name = Some("Carmine Paolino".into());
    assert_eq!(
        app.chat_title(&app.chats[0].clone()),
        "Carmine Paolino (You)"
    );
    for search in ["carmine", "you", "5550000"] {
        app.search = search.into();
        let ids: Vec<&str> = app
            .visible_chats()
            .iter()
            .map(|chat| chat.id.as_str())
            .collect();
        assert_eq!(ids, vec![me], "{search}");
    }
    app.locale = crate::i18n::Locale::German;
    assert_eq!(
        app.chat_title(&app.chats[0].clone()),
        "Carmine Paolino (Du)"
    );
}

#[test]
fn contact_searches_offer_to_message_ourselves() {
    let mut app = app();
    assert!(!app.offers_self(""), "not before we know who we are");
    app.me = Some("15550000000@s.whatsapp.net".into());
    app.me_name = Some("Carmine".into());
    for needle in ["", "carm", "you", "message your", "555000"] {
        assert!(app.offers_self(needle), "{needle}");
    }
    assert!(!app.offers_self("ada"));
    app.locale = crate::i18n::Locale::Italian;
    assert!(app.offers_self("te stesso"), "the interface language");
    assert!(app.offers_self("yourself"), "English still works");
    let mut own = Chat::new(app.me.clone().unwrap(), "You".into());
    own.locked = true;
    app.chats = vec![own];
    assert!(
        !app.offers_self(""),
        "a locked chat stays in the locked list"
    );
}

#[test]
fn message_yourself_creates_one_chat_and_respects_its_lock() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.me = Some("15550000000@s.whatsapp.net".into());
    app.dialog = Some(Dialog::NewChat);
    app.apply(Action::MessageYourself, &ctx);
    assert_eq!(app.open_chat, app.me);
    assert!(app.dialog.is_none());
    app.apply(Action::MessageYourself, &ctx);
    assert_eq!(app.chats.len(), 1);
    app.apply(Action::SetLocked(app.me.clone().unwrap(), true), &ctx);
    app.apply(Action::MessageYourself, &ctx);
    assert!(app.open_chat.is_none());
    assert_eq!(app.dialog, Some(Dialog::UnlockLockedChats));
}

#[test]
fn quick_reaction_preferences_count_use_without_counting_removal_or_insertions() {
    let mut app = app();
    let ctx = egui::Context::default();
    for emoji in ["🦀", "🎉", "🦀", ""] {
        app.apply(
            Action::React {
                chat: "fixture".into(),
                message: "message".into(),
                emoji: emoji.into(),
            },
            &ctx,
        );
    }
    app.remember_emoji("🔥");
    assert_eq!(
        app.settings.reaction_emoji,
        vec![("🦀".into(), 2), ("🎉".into(), 1)]
    );
    let saved = serde_json::to_string(&app.settings).unwrap();
    let loaded: Settings = serde_json::from_str(&saved).unwrap();
    assert_eq!(loaded.reaction_emoji, app.settings.reaction_emoji);
}

#[test]
fn locked_conversations_close_on_back_code_changes_and_window_close() {
    for exit in ["back", "change-code", "clear-code", "window"] {
        let mut app = app();
        let ctx = egui::Context::default();
        let mut chat = Chat::new("fixture".into(), "Fixture".into());
        chat.locked = true;
        app.chats.push(chat);
        app.settings.set_chat_lock_code(Some("fixture-code"));
        app.search = "wrong-code".into();
        app.apply(Action::OpenLockedFolder, &ctx);
        assert!(!app.locked_folder);
        app.search = "fixture-code".into();
        app.apply(Action::OpenLockedFolder, &ctx);
        app.open_chat("fixture".into());
        assert!(app.current_chat().is_some());
        match exit {
            "back" => app.apply(Action::CloseLockedFolder, &ctx),
            "change-code" => app.apply(Action::SetChatLockCode(Some("new-code".into())), &ctx),
            "clear-code" => app.apply(Action::SetChatLockCode(None), &ctx),
            "window" => app.window_gone(),
            _ => unreachable!(),
        }
        assert!(!app.locked_folder, "{exit}");
        assert!(app.current_chat().is_none(), "{exit}");
        assert!(app.open_chat.is_none(), "{exit}");
        assert!(app.search.is_empty(), "{exit}");
    }
}

#[test]
fn locked_chats_hide_everywhere_until_the_code_opens_the_folder() {
    let mut app = app();
    let mut a = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    a.last_activity = 10;
    a.unread = 3;
    let mut b = Chat::new("2@s.whatsapp.net".into(), "Bob".into());
    b.last_activity = 20;
    b.locked = true;
    b.unread = 5;
    app.chats = vec![b, a];
    app.settings.set_chat_lock_code(Some("1234"));

    // Hidden from the list, search, and the unread badge.
    let names: Vec<&str> = app
        .visible_chats()
        .iter()
        .map(|chat| chat.name.as_str())
        .collect();
    assert_eq!(names, vec!["Ada"]);
    app.search = "bob".into();
    assert!(app.visible_chats().is_empty());
    assert_eq!(app.unread_chat_count(), 1);
    assert_eq!(app.unread_chats(ChatFilter::All), 1);

    // Typing the code reveals the entry; opening the folder shows only
    // the locked chats; editing the search away hides them again.
    assert!(!app.secret_code_matched());
    app.search = "1234".into();
    assert!(app.secret_code_matched());
    app.locked_folder = true;
    let names: Vec<&str> = app
        .visible_chats()
        .iter()
        .map(|chat| chat.name.as_str())
        .collect();
    assert_eq!(names, vec!["Bob"]);
    assert_eq!(app.locked_count(), 1);
    app.search = "123".into();
    assert_eq!(
        app.visible_chats()
            .iter()
            .map(|chat| chat.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Ada"]
    );
    app.apply(Action::Search("123".into()), &egui::Context::default());
    assert!(!app.locked_folder);
    app.apply(Action::Search(String::new()), &egui::Context::default());
    let names: Vec<&str> = app
        .visible_chats()
        .iter()
        .map(|chat| chat.name.as_str())
        .collect();
    assert_eq!(names, vec!["Ada"]);
}

#[test]
fn locked_chat_code_hint_is_shown_once() {
    let mut app = app();
    let mut chat = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    chat.locked = true;
    app.chats.push(chat);

    assert!(app.should_show_chat_lock_hint());
    app.apply(Action::DismissChatLockHint, &egui::Context::default());
    assert!(!app.should_show_chat_lock_hint());
}

#[test]
fn locking_the_open_chat_closes_it() {
    let mut app = app();
    let id: ChatId = "2@s.whatsapp.net".into();
    app.chats = vec![Chat::new(id.clone(), "Bob".into())];
    app.open_chat = Some(id.clone());
    app.locked_folder = true;
    app.apply(Action::SetLocked(id, true), &egui::Context::default());
    assert!(app.open_chat.is_none());
    assert!(app.chats[0].locked);
}

#[test]
fn a_remote_lock_closes_the_chat_and_hides_search_hits() {
    let mut app = app();
    let id: ChatId = "2@s.whatsapp.net".into();
    app.chats = vec![Chat::new(id.clone(), "Bob".into())];
    app.open_chat = Some(id.clone());
    app.search_hits.push(message(&id, "m", 1));
    app.composer = "Synthetic draft".into();
    let mut chat = app.chats[0].clone();
    chat.archived = true;
    chat.locked = true;
    app.handle_chat_updated(chat, true);
    assert!(app.open_chat.is_none());
    assert!(app.search_hits.is_empty());
    assert!(app.composer.is_empty());
    assert_eq!(
        app.drafts.get(&id).map(String::as_str),
        Some("Synthetic draft")
    );
    // A locked chat never contributes an archived row either.
    assert_eq!(app.archived_count(), 0);

    // Reopening it needs the folder open with the code typed.
    app.open_chat(id.clone());
    assert!(app.open_chat.is_none());
    app.settings.set_chat_lock_code(Some("1234"));
    app.search = "1234".into();
    app.locked_folder = true;
    app.open_chat(id.clone());
    assert_eq!(app.open_chat.as_deref(), Some(id.as_str()));
}

#[test]
fn desktop_handlers_are_validated_even_for_archived_urls() {
    let mut app = app();
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(Default::default(), |_| {
        app.apply(Action::OpenUrl("file:///fixture.exe".into()), &ctx);
        app.apply(
            Action::OpenFile(PathBuf::from("/fixture/program.exe")),
            &ctx,
        );
    });
    output.textures_delta.clear();
    assert!(
        output
            .platform_output
            .commands
            .iter()
            .all(|command| !matches!(command, egui::OutputCommand::OpenUrl(_)))
    );
    assert!(
        app.actions
            .iter()
            .any(|action| matches!(action, Action::OpenFolder(_)))
    );
}

#[test]
fn locked_last_chat_is_not_restored_from_a_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let settings = Settings {
        last_chat: Some("locked".into()),
        ..Default::default()
    };
    let (mut app, events) = App::headless(AppDirs::under(root.path()), settings);
    let mut chat = Chat::new("locked".into(), "Fixture".into());
    chat.locked = true;
    events.send(Event::Chats(vec![chat])).unwrap();
    app.handle_events();
    assert!(app.open_chat.is_none());
    assert!(app.conversations.is_empty());
}

#[test]
fn pinned_order_survives_new_messages_and_legacy_pin_ties() {
    let mut app = app();
    for (id, pin, activity) in [("a", 100, 999), ("b", 200, 1), ("c", 0, 0), ("d", 0, 900)] {
        let mut chat = Chat::new(id.into(), id.into());
        chat.pinned = true;
        chat.pinned_at = pin;
        chat.last_activity = activity;
        app.chats.push(chat);
    }
    let order = |app: &App| {
        app.visible_chats()
            .iter()
            .map(|chat| chat.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&app), ["b", "a", "c", "d"]);
    app.chats[0].last_activity = 10_000;
    app.chats[2].last_activity = 20_000;
    assert_eq!(order(&app), ["b", "a", "c", "d"]);
}

#[test]
fn chat_and_contact_search_ignore_composed_and_decomposed_accents() {
    let mut app = app();
    app.chats
        .push(Chat::new("1@s.whatsapp.net".into(), "Ángel".into()));
    let contact = Contact {
        id: "2@s.whatsapp.net".into(),
        full_name: Some("A\u{301}ngel".into()),
        first_name: None,
        push_name: None,
    };
    app.contacts.insert(contact.id.clone(), contact);
    for query in ["angel", "ÁNGEL", "A\u{301}ngel"] {
        app.search = query.into();
        assert_eq!(app.visible_chats().len(), 1, "{query}");
        assert_eq!(app.matching_contacts().len(), 1, "{query}");
    }
    assert_eq!(app.chats[0].name, "Ángel");
    app.search = "bob".into();
    assert!(app.visible_chats().is_empty());
    assert!(app.matching_contacts().is_empty());
}

#[test]
fn chat_and_contact_search_match_the_start_of_each_word() {
    let mut app = app();
    app.chats.push(Chat::new(
        "1@s.whatsapp.net".into(),
        "William Shakespeare".into(),
    ));
    let contact = Contact {
        id: "2@s.whatsapp.net".into(),
        full_name: Some("John Doe".into()),
        first_name: None,
        push_name: None,
    };
    app.contacts.insert(contact.id.clone(), contact);
    app.search = "will shak".into();
    assert_eq!(app.visible_chats().len(), 1);
    app.search = "j d".into();
    assert!(app.visible_chats().is_empty());
    assert_eq!(app.matching_contacts().len(), 1);
    app.search = "will x".into();
    assert!(app.visible_chats().is_empty());
    assert!(app.matching_contacts().is_empty());
}

#[test]
fn closing_a_chat_preserves_its_text_draft() {
    let mut app = app();
    let id = "1@s.whatsapp.net";
    app.chats.push(Chat::new(id.into(), "Ada".into()));
    app.open_chat(id.into());
    app.composer = "unfinished message".into();
    app.actions.push(Action::CloseChat);
    app.apply_actions(&egui::Context::default());
    assert!(app.open_chat.is_none());
    app.open_chat(id.into());
    assert_eq!(app.composer, "unfinished message");
}

#[test]
fn a_chat_with_its_own_speed_keeps_it_and_leaves_settings_alone() {
    let mut app = app();
    let ctx = egui::Context::default();
    let (own, other) = ("1@s.whatsapp.net", "2@s.whatsapp.net");
    app.chats.push(Chat::new(own.into(), "Ada".into()));
    app.chats.push(Chat::new(other.into(), "Bob".into()));
    app.apply(Action::SetVoiceSpeed(2.0), &ctx);

    app.open_chat(own.into());
    app.apply(
        Action::SetChatVoiceSpeed {
            chat: own.into(),
            speed: Some(1.0),
        },
        &ctx,
    );
    assert_eq!(app.voice_speed_in(Some(own)), 1.0);
    assert_eq!(app.player.speed(), 1.0);
    assert_eq!(app.voice_speed_in(Some(other)), 2.0);

    // Settings leave a chat with its own speed alone.
    app.apply(
        Action::SetChatVoiceSpeed {
            chat: own.into(),
            speed: Some(1.5),
        },
        &ctx,
    );
    app.open_chat(other.into());
    app.apply(Action::SetVoiceSpeed(1.25), &ctx);
    assert_eq!(app.settings.voice_speed, 1.25);
    assert_eq!(app.chat(own).unwrap().voice_speed, Some(1.5));

    // A clip from that chat still playing in another chat keeps the
    // chat's speed when Settings change, and follows the chat's own.
    app.voice_clip_chat = Some(own.into());
    app.apply(Action::SetVoiceSpeed(2.0), &ctx);
    assert_eq!(app.settings.voice_speed, 2.0);
    assert_eq!(app.player.speed(), 1.5);
    app.apply(
        Action::SetChatVoiceSpeed {
            chat: own.into(),
            speed: Some(1.0),
        },
        &ctx,
    );
    assert_eq!(app.player.speed(), 1.0);
    app.voice_clip_chat = None;
    app.apply(Action::SetVoiceSpeed(1.25), &ctx);

    // Back to Default, the chat follows Settings again.
    app.apply(
        Action::SetChatVoiceSpeed {
            chat: own.into(),
            speed: None,
        },
        &ctx,
    );
    assert_eq!(app.voice_speed_in(Some(own)), 1.25);
}

#[test]
fn a_saved_speed_between_choices_snaps_to_one() {
    let root = std::env::temp_dir().join(format!("whatsappbro-speed-{}", std::process::id()));
    let settings = Settings {
        voice_speed: 1.3,
        ..Settings::default()
    };
    let app = App::headless(AppDirs::under(&root), settings).0;
    assert_eq!(app.player.speed(), 1.25);
    assert_eq!(app.settings.voice_speed, 1.25);
}

#[test]
fn direct_speed_selection_reaches_player_and_settings() {
    let mut app = app();
    let ctx = egui::Context::default();

    for speed in crate::audio::SPEEDS {
        app.apply(Action::SetVoiceSpeed(speed), &ctx);
        assert_eq!(app.player.speed(), speed);
        assert_eq!(app.settings.voice_speed, speed);
    }

    app.apply(Action::SetVoiceSpeed(4.0), &ctx);
    assert_eq!(app.settings.voice_speed, crate::audio::SPEEDS[4]);
}

#[test]
fn opening_a_chat_keeps_drafts_apart() {
    let mut app = app();
    app.chats
        .push(Chat::new("1@s.whatsapp.net".into(), "Ada".into()));
    app.chats
        .push(Chat::new("2@s.whatsapp.net".into(), "Bob".into()));
    app.open_chat("1@s.whatsapp.net".into());
    app.composer = "hello ada".into();
    app.open_chat("2@s.whatsapp.net".into());
    assert_eq!(app.composer, "");
    app.open_chat("1@s.whatsapp.net".into());
    assert_eq!(app.composer, "hello ada");
    assert_eq!(app.settings.last_chat.as_deref(), Some("1@s.whatsapp.net"));
}

#[test]
fn selected_mentions_become_wire_tokens_and_context_jids() {
    let mut app = app();
    let chat_id = "123@g.us";
    let member = "491702222222@s.whatsapp.net";
    let mut chat = Chat::new(chat_id.into(), "Group".into());
    chat.participants.push(member.into());
    app.chats.push(chat);
    app.composer_mentions.push(ComposerMention {
        id: member.into(),
        name: "Mira Example".into(),
    });

    let (text, mentions) = app.encode_composer_mentions(chat_id, "hello @Mira Example".into());

    assert_eq!(text, "hello @491702222222");
    assert_eq!(mentions, vec![member]);
}

#[test]
fn existing_wire_mentions_survive_an_edit() {
    let mut app = app();
    let chat_id = "123@g.us";
    let member = "491702222222@s.whatsapp.net";
    let mut chat = Chat::new(chat_id.into(), "Group".into());
    chat.participants.push(member.into());
    app.chats.push(chat);

    let (text, mentions) = app.encode_composer_mentions(chat_id, "still @491702222222!".into());

    assert_eq!(text, "still @491702222222!");
    assert_eq!(mentions, vec![member]);
}

#[test]
fn editing_a_selected_name_drops_its_mention() {
    let mut app = app();
    let chat_id = "123@g.us";
    let member = "491702222222@s.whatsapp.net";
    let mut chat = Chat::new(chat_id.into(), "Group".into());
    chat.participants.push(member.into());
    app.chats.push(chat);
    app.composer_mentions.push(ComposerMention {
        id: member.into(),
        name: "Mira".into(),
    });

    let (text, mentions) = app.encode_composer_mentions(chat_id, "hello @Miranda".into());

    assert_eq!(text, "hello @Miranda");
    assert!(mentions.is_empty());
}

#[test]
fn a_localized_everyone_word_becomes_the_visible_token() {
    let mut app = app();
    app.locale = Locale::PortugueseBrazil;
    app.chats.push(group_chat(3));

    let (text, mentions) =
        app.encode_composer_mentions("123@g.us", "oi @todos, mail@todos.com @todosX".into());

    assert_eq!(text, "oi @all, mail@todos.com @todosX");
    assert!(mentions.is_empty());
}

#[test]
fn english_leaves_a_portuguese_everyone_word_alone() {
    let mut app = app();
    app.chats.push(group_chat(3));

    let (text, _) = app.encode_composer_mentions("123@g.us", "hi @todos and @all".into());

    assert_eq!(text, "hi @todos and @all");
}

#[test]
fn everyone_is_not_rewritten_when_the_group_disallows_it() {
    let mut app = app();
    app.locale = Locale::PortugueseBrazil;
    let chat = group_chat(33);
    assert!(!chat.can_mention_everyone());
    app.chats.push(chat);

    let (text, _) = app.encode_composer_mentions("123@g.us", "oi @todos @all".into());

    assert_eq!(text, "oi @todos @all");
}

#[test]
fn everyone_is_offered_only_when_the_group_allows_it() {
    let mut app = app();
    app.locale = Locale::PortugueseBrazil;
    let small = group_chat(3);
    let offered = app.mention_candidates(&small, "to");
    assert_eq!(offered[0].0, crate::mentions::ALL_ID);
    assert!(
        app.mention_candidates(&small, "mira")
            .iter()
            .all(|(id, _)| id != crate::mentions::ALL_ID)
    );

    let mut large = group_chat(33);
    assert!(
        app.mention_candidates(&large, "")
            .iter()
            .all(|(id, _)| id != crate::mentions::ALL_ID)
    );
    large.admin = true;
    assert_eq!(
        app.mention_candidates(&large, "all")[0].0,
        crate::mentions::ALL_ID
    );

    let direct = Chat::new("1@s.whatsapp.net".into(), "Ada".into());
    assert!(app.mention_candidates(&direct, "").is_empty());
}

#[test]
fn choosing_everyone_inserts_the_visible_token() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.chats.push(group_chat(3));
    app.open_chat("123@g.us".into());
    app.composer = "@tod".into();

    app.apply(
        Action::InsertMention {
            id: crate::mentions::ALL_ID.into(),
            name: "all".into(),
            start: 0,
            end: app.composer.len(),
        },
        &ctx,
    );

    assert_eq!(app.composer, "@all ");
    assert!(app.composer_mentions.is_empty());

    app.composer = "@all".into();
    app.chats[0].participants = (0..33)
        .map(|index| format!("{index}@s.whatsapp.net"))
        .collect();
    app.apply(
        Action::InsertMention {
            id: crate::mentions::ALL_ID.into(),
            name: "all".into(),
            start: 0,
            end: app.composer.len(),
        },
        &ctx,
    );
    assert_eq!(
        app.composer, "@all",
        "a large group hides it from non-admins"
    );
}

#[test]
fn dismissing_shortcut_hints_persists_and_focusing_keeps_the_draft() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.composer = "Unsent draft".into();
    app.focus_search = true;
    app.apply(Action::SetShortcutHints(false), &ctx);
    assert!(!app.settings.show_shortcut_hints);
    assert!(app.settings_dirty);
    app.apply(Action::SetShortcutHints(true), &ctx);
    assert!(
        app.settings.show_shortcut_hints,
        "the shortcuts dialog brings them back"
    );
    app.apply(Action::FocusComposer, &ctx);
    assert!(app.focus_composer);
    assert!(!app.focus_search);
    assert_eq!(app.composer, "Unsent draft");
}

#[test]
fn returning_to_a_conversation_refocuses_the_composer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.open_chat = Some("1@s.whatsapp.net".into());
    app.page = Page::Settings;

    app.apply(Action::Open(Page::Chats), &ctx);

    assert!(app.focus_composer);
}

#[test]
fn recreating_the_window_refocuses_the_composer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.open_chat = Some("1@s.whatsapp.net".into());

    app.attach(&ctx);

    assert!(app.focus_composer);
}

/// Plain egui text (a label, a tooltip) gets its emoji in colour from
/// the plugin, while a line laid out with placeholders gets exactly one
/// picture, its own, and no second one from the plugin.
#[test]
fn plain_text_emoji_are_coloured_without_painting_placeholders_twice() {
    use egui::epaint::{Shape, TextureId};
    fn pictures(shape: &Shape) -> usize {
        match shape {
            Shape::Vec(shapes) => shapes.iter().map(pictures).sum(),
            Shape::Mesh(mesh) if mesh.texture_id != TextureId::default() => 1,
            _ => 0,
        }
    }
    assert!(
        crate::emoji::available(),
        "the bundled font is always there"
    );
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let count = |draw: &dyn Fn(&mut egui::Ui)| {
        let mut total = 0;
        // A new area is measured in its first frame and drawn after.
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| draw(ui));
            output.textures_delta.clear();
            total = output
                .shapes
                .iter()
                .map(|clipped| pictures(&clipped.shape))
                .sum::<usize>();
        }
        total
    };
    assert_eq!(count(&|ui| drop(ui.label("plain 😀"))), 1, "a label");
    assert_eq!(
        count(&|ui| {
            egui::Area::new(egui::Id::new("tip"))
                .order(egui::Order::Tooltip)
                .show(ui.ctx(), |ui| ui.label("tip 👍🏽"));
        }),
        1,
        "a tooltip"
    );
    assert_eq!(
        count(&|ui| {
            let line = crate::ui::widgets::line(
                ui,
                "placeholder 😀",
                egui::FontId::proportional(14.0),
                egui::Color32::WHITE,
                300.0,
                1,
            );
            line.paint(ui, egui::pos2(0.0, 0.0), egui::Color32::WHITE);
        }),
        1,
        "a placeholder line"
    );
}

#[test]
fn returning_to_a_conversation_does_not_interrupt_search() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.open_chat = Some("1@s.whatsapp.net".into());
    app.page = Page::Settings;
    app.search = "ada".into();

    app.apply(Action::Open(Page::Chats), &ctx);

    assert!(!app.focus_composer);

    app.search.clear();
    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("chat-search")));
    app.dialog = Some(Dialog::About);
    app.apply(Action::CloseDialog, &ctx);
    assert!(!app.focus_composer);
}

#[test]
fn names_fall_back_from_contacts_to_phones() {
    let mut app = app();
    app.contacts.insert(
        "1@s.whatsapp.net".into(),
        Contact {
            id: "1@s.whatsapp.net".into(),
            full_name: Some("Ada".into()),
            first_name: None,
            push_name: None,
        },
    );
    assert_eq!(app.display_name("1@s.whatsapp.net"), "Ada");
    assert_eq!(
        app.display_name("393331234567@s.whatsapp.net"),
        "+39 333 123 4567"
    );
    assert_eq!(app.display_name("42@lid"), "Unknown");
    app.contacts.insert(
        "42@lid".into(),
        Contact {
            id: "42@lid".into(),
            full_name: None,
            first_name: None,
            push_name: Some("Bob".into()),
        },
    );
    assert_eq!(app.display_name("42@lid"), "~Bob");
    app.me = Some("42@lid".into());
    assert_eq!(app.display_name("42@lid"), "You");
}

#[test]
fn an_archived_phone_name_is_grouped_again() {
    // Unnamed chats keep the number as it was formatted when they were
    // filed, which used to split every country code after two digits.
    let mut app = app();
    app.chats.push(Chat::new(
        "15551234567@s.whatsapp.net".into(),
        "+15 551 234 567".into(),
    ));
    app.chats.push(Chat::new(
        "5511999999999@s.whatsapp.net".into(),
        "+55 (11) 99999-9999".into(),
    ));
    assert_eq!(
        app.display_name("15551234567@s.whatsapp.net"),
        "+1 555 123 4567"
    );
    assert_eq!(
        app.display_name("5511999999999@s.whatsapp.net"),
        "+55 (11) 99999-9999"
    );
    // Without a number in the id there is nothing to format afresh.
    app.chats
        .push(Chat::new("42@lid".into(), "+1 555 123 4567".into()));
    assert_eq!(app.display_name("42@lid"), "+1 555 123 4567");
    app.chats.push(Chat::new("43@lid".into(), "43".into()));
    assert_eq!(app.display_name("43@lid"), "Unknown");
}
