use super::*;

use super::*;

/// An app whose open chat holds `messages`, by id and content, in order,
/// with the folder it keeps its files in, which goes when dropped.
fn app_with(messages: Vec<(&str, crate::model::Content)>) -> (tempfile::TempDir, App, String) {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    let chat = "1@s.whatsapp.net".to_owned();
    let conversation = app.conversations.entry(chat.clone()).or_default();
    for (index, (id, content)) in messages.into_iter().enumerate() {
        conversation.messages.push(crate::model::Message {
            id: id.into(),
            chat: chat.clone(),
            sender: chat.clone(),
            sender_name: None,
            from_me: false,
            timestamp: 1 + index as i64,
            history_order: None,
            content,
            status: crate::model::Delivery::None,
            delivered_at: None,
            read_at: None,
            quoted: None,
            reactions: Vec::new(),
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        });
    }
    app.open_chat = Some(chat.clone());
    (root, app, chat)
}

/// G takes no key from a message that replies to nothing.
#[test]
fn g_is_left_alone_without_a_quote() {
    let (_root, mut app, chat) = app_with(vec![("text", crate::model::Content::text("Hello"))]);
    let ctx = egui::Context::default();
    let mut left = 0;
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: Key::G,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| {
            assert!(message_keys(&mut app, ui.ctx(), &chat, "text").is_empty());
            left = ui.input(|input| input.events.len());
        },
    );
    output.textures_delta.clear();
    assert_eq!(left, 1, "G is still there for others");
}

#[test]
fn ctrl_f_searches_the_open_chat_the_list_or_the_settings() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    assert!(matches!(find_action(&app), Action::FocusSearch));
    app.open_chat = Some("1@s.whatsapp.net".into());
    app.page = Page::Chats;
    assert!(matches!(find_action(&app), Action::OpenChatSearch));
    app.page = Page::Settings;
    assert!(matches!(find_action(&app), Action::FocusSettingsSearch));
    app.page = Page::Wallpaper;
    assert!(matches!(find_action(&app), Action::FocusSearch));
}

/// An app with three texts in its open chat, the message list focused.
fn focused_list() -> (tempfile::TempDir, App, String, egui::Context) {
    let (root, mut app, chat) = app_with(vec![
        ("one", crate::model::Content::text("One")),
        (
            "two",
            crate::model::Content::text("Two https://a.org https://b.org"),
        ),
        ("three", crate::model::Content::text("Three")),
    ]);
    app.page = Page::Chats;
    app.message_cursor.insert(chat.clone(), "two".into());
    (root, app, chat, egui::Context::default())
}

/// `press` with the message list of `chat` focused, and the actions it
/// queued.
fn press_in_list(app: &mut App, ctx: &egui::Context, chat: &str, key: Key) -> Vec<Action> {
    app.actions.clear();
    let list = crate::ui::conversation::messages_list_id(chat);
    ctx.memory_mut(|memory| memory.request_focus(list));
    press(app, ctx, key, Modifiers::NONE);
    std::mem::take(&mut app.actions)
}

/// The keys that act on one message (R, E, C, F, Delete) wait while the
/// chat selects messages: the bubbles draw no menu then, and the keys
/// would act behind the selection's back. Up and Down still move the
/// list.
#[test]
fn a_selection_holds_the_keys_that_act_on_a_message() {
    let (_root, mut app, chat, ctx) = focused_list();
    let keys = [Key::R, Key::E, Key::C, Key::F, Key::Delete];
    for key in keys {
        assert!(
            !press_in_list(&mut app, &ctx, &chat, key).is_empty(),
            "{key:?} acts without a selection"
        );
    }
    app.selection = Some((chat.clone(), Vec::new()));
    for key in keys {
        let actions = press_in_list(&mut app, &ctx, &chat, key);
        assert!(actions.is_empty(), "{key:?} while selecting: {actions:?}");
    }
    assert_eq!(
        press_in_list(&mut app, &ctx, &chat, Key::ArrowUp),
        [Action::MessageCursor(crate::ui::list_nav::Step::Previous)]
    );
}

/// The call screen covers the chats: the message keys leave the list
/// behind it alone, and come back once the screen is put aside.
#[test]
fn the_call_screen_holds_the_message_keys() {
    let (_root, mut app, chat, ctx) = focused_list();
    app.call = Some(crate::calls::CallUpdate {
        generation: 1,
        chat: chat.clone(),
        direction: crate::model::CallDirection::Outgoing,
        video: false,
        phase: crate::calls::CallPhase::Active,
        started: Some(std::time::Instant::now()),
        muted: false,
        camera_on: false,
        remote_video: false,
        video_requested: false,
        outcome: None,
        peer_audio: None,
        lost_devices: Vec::new(),
        microphone: None,
        speaker: None,
        camera: None,
        group: None,
    });
    assert_eq!(press_in_list(&mut app, &ctx, &chat, Key::R), []);
    app.call_surface_hidden = true;
    assert_eq!(
        press_in_list(&mut app, &ctx, &chat, Key::R),
        [Action::Reply("two".into()), Action::FocusComposer]
    );
}

/// One frame with the message list of `chat` focused, `events` in it and
/// `modifiers` held: the actions it queued, and what it said.
fn in_list_with(
    app: &mut App,
    ctx: &egui::Context,
    chat: &str,
    modifiers: Modifiers,
    events: Vec<egui::Event>,
) -> (Vec<Action>, String) {
    app.actions.clear();
    app.announcer = Default::default();
    let list = crate::ui::conversation::messages_list_id(chat);
    ctx.memory_mut(|memory| memory.request_focus(list));
    let held = std::iter::once(egui::Event::ModifiersChanged(modifiers));
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: held.chain(events).collect(),
            ..Default::default()
        },
        |ui| {
            handle(app, ui.ctx());
            app.announcer.show(ui.ctx(), true);
        },
    );
    output.textures_delta.clear();
    let spoken = app.announcer.spoken().concat();
    (std::mem::take(&mut app.actions), spoken)
}

/// Shift+Delete, as egui reports it outside Windows.
fn shift_delete() -> egui::Event {
    egui::Event::Key {
        key: Key::Delete,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::SHIFT,
    }
}

/// The focused list's current message made ours, sent now.
fn own_recent(app: &mut App, chat: &str) {
    let conversation = app.conversations.get_mut(chat).unwrap();
    let message = conversation
        .messages
        .iter_mut()
        .find(|message| message.id == "two")
        .unwrap();
    message.from_me = true;
    message.timestamp = crate::util::now();
}

/// Shift+Delete on our own recent message opens the confirmation that
/// the menu's "Delete for everyone" opens, and deletes nothing itself.
/// On Windows egui reports the press as Cut alone, with Shift held;
/// Ctrl+X, also Cut, deletes nothing.
#[test]
fn shift_delete_asks_to_delete_the_message_for_everyone() {
    let (_root, mut app, chat, ctx) = focused_list();
    own_recent(&mut app, &chat);
    let everyone = crate::ui::conversation::delete_for_everyone_action(&chat, "two");
    let (actions, spoken) = in_list_with(
        &mut app,
        &ctx,
        &chat,
        Modifiers::SHIFT,
        vec![shift_delete()],
    );
    assert_eq!(actions, std::slice::from_ref(&everyone));
    assert_eq!(spoken, "");
    assert!(
        app.dialog.is_none(),
        "the dialog opens from the action, not before"
    );
    let (actions, _) = in_list_with(
        &mut app,
        &ctx,
        &chat,
        Modifiers::SHIFT,
        vec![egui::Event::Cut],
    );
    if cfg!(target_os = "windows") {
        assert_eq!(actions, [everyone]);
    } else {
        assert_eq!(actions, []);
    }
    let (actions, _) = in_list_with(
        &mut app,
        &ctx,
        &chat,
        Modifiers::COMMAND,
        vec![egui::Event::Cut],
    );
    assert_eq!(actions, [], "Ctrl+X");
    assert!(
        app.conversations[&chat]
            .message("two")
            .is_some_and(|message| !matches!(message.content, crate::model::Content::Revoked)),
        "nothing deleted"
    );
}

/// Where the menu offers no "Delete for everyone", Shift+Delete opens
/// nothing and says why, as the keyboard menu names an unavailable entry.
#[test]
fn shift_delete_says_why_a_message_cannot_be_deleted_for_everyone() {
    let (_root, mut app, chat, ctx) = focused_list();
    let said = |app: &mut App| {
        let (actions, spoken) =
            in_list_with(app, &ctx, &chat, Modifiers::SHIFT, vec![shift_delete()]);
        assert_eq!(actions, []);
        spoken
    };
    assert_eq!(
        said(&mut app),
        "Delete for everyone, unavailable: Only messages you sent"
    );
    own_recent(&mut app, &chat);
    let two = app.conversations[&chat].message("two").unwrap().clone();
    let mut old = two.clone();
    old.timestamp = 1;
    let mut deleted = two;
    deleted.content = crate::model::Content::Revoked;
    for (message, reason) in [
        (old, "The time limit has passed"),
        (deleted, "This message was deleted"),
    ] {
        let messages = &mut app.conversations.get_mut(&chat).unwrap().messages;
        messages[1] = message;
        assert_eq!(
            said(&mut app),
            format!("Delete for everyone, unavailable: {reason}")
        );
    }
    assert!(app.dialog.is_none());
}

/// Shift+Delete waits during a selection and under the call screen, as
/// the other message keys do, and while the message field has focus it
/// is the field's.
#[test]
fn shift_delete_waits_as_the_other_message_keys_do() {
    let (_root, mut app, chat, ctx) = focused_list();
    own_recent(&mut app, &chat);
    app.selection = Some((chat.clone(), Vec::new()));
    let (actions, spoken) = in_list_with(
        &mut app,
        &ctx,
        &chat,
        Modifiers::SHIFT,
        vec![shift_delete()],
    );
    assert_eq!((actions, spoken.as_str()), (Vec::new(), ""), "selecting");
    app.selection = None;
    app.call_surface_hidden = false;
    app.call = Some(crate::calls::CallUpdate {
        generation: 1,
        chat: chat.clone(),
        direction: crate::model::CallDirection::Outgoing,
        video: false,
        phase: crate::calls::CallPhase::Active,
        started: Some(std::time::Instant::now()),
        muted: false,
        camera_on: false,
        remote_video: false,
        video_requested: false,
        outcome: None,
        peer_audio: None,
        lost_devices: Vec::new(),
        microphone: None,
        speaker: None,
        camera: None,
        group: None,
    });
    let (actions, spoken) = in_list_with(
        &mut app,
        &ctx,
        &chat,
        Modifiers::SHIFT,
        vec![shift_delete()],
    );
    assert_eq!((actions, spoken.as_str()), (Vec::new(), ""), "call screen");
    app.call = None;
    // Focus on the message field, not the list: no message is current.
    app.actions.clear();
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(Modifiers::SHIFT),
                shift_delete(),
            ],
            ..Default::default()
        },
        |ui| {
            ui.memory_mut(|memory| memory.request_focus(egui::Id::new("composer-text")));
            handle(&mut app, ui.ctx());
        },
    );
    output.textures_delta.clear();
    assert_eq!(app.actions, [], "typing");
}

/// A Mac's Delete key is Backspace: there it asks to delete the message
/// for me, as Delete does; elsewhere Backspace is left alone.
#[test]
fn backspace_deletes_for_me_on_macos_only() {
    let (_root, mut app, chat) = app_with(vec![("text", crate::model::Content::text("Hello"))]);
    let mut key = |key: Key, modifiers: Modifiers| {
        let ctx = egui::Context::default();
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            },
            |ui| actions = message_keys(&mut app, ui.ctx(), &chat, "text"),
        );
        output.textures_delta.clear();
        actions
    };
    let actions = key(Key::Backspace, Modifiers::NONE);
    if cfg!(target_os = "macos") {
        assert_eq!(
            actions,
            [crate::ui::conversation::delete_for_me_action(&chat, "text")]
        );
    } else {
        assert!(actions.is_empty(), "{actions:?}");
    }
    let actions = key(Key::Backspace, Modifiers::COMMAND);
    assert!(actions.is_empty(), "only plain: {actions:?}");
}

#[test]
fn escape_clears_the_settings_search_before_leaving_settings() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    app.page = Page::Settings;
    app.settings_search = "sound".into();
    let ctx = egui::Context::default();
    escape(&mut app, &ctx);
    assert!(
        matches!(app.actions.as_slice(), [Action::SearchSettings(text)] if text.is_empty())
    );
    app.actions.clear();
    app.settings_search.clear();
    escape(&mut app, &ctx);
    assert!(matches!(
        app.actions.as_slice(),
        [Action::Open(Page::Chats)]
    ));
}

#[test]
fn escape_leaves_the_calls_page() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    app.page = Page::Calls;
    escape(&mut app, &egui::Context::default());
    assert!(matches!(
        app.actions.as_slice(),
        [Action::Open(Page::Chats)]
    ));
}

#[test]
fn escape_closes_the_new_call_list_then_returns_to_the_chats() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    app.page = Page::Calls;
    app.new_call = true;
    app.open_chat = Some("ada@s.whatsapp.net".into());
    app.picked_call = Some(("ada@s.whatsapp.net".into(), "call-1".into()));
    let ctx = egui::Context::default();
    escape(&mut app, &ctx);
    assert!(matches!(
        app.actions.as_slice(),
        [Action::ShowNewCall(false)]
    ));
    app.actions.clear();
    app.new_call = false;
    // Beside the history, the picked chat stays open on the way out.
    escape(&mut app, &ctx);
    assert!(matches!(
        app.actions.as_slice(),
        [Action::Open(Page::Chats)]
    ));
}

/// Escape leaves the call screen rather than the call.
///
/// The window shrinks back first and only the next Escape puts the surface aside, and neither
/// one hangs up: a call the reader stepped away from is still running behind the bar. This is
/// the rule the whole call surface turns on, so it is checked through the real key handler
/// rather than only through the actions it pushes.
#[test]
fn escape_leaves_the_call_screen_without_ending_the_call() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    app.call = Some(crate::calls::CallUpdate {
        generation: 1,
        chat: "1@s.whatsapp.net".to_owned(),
        direction: crate::model::CallDirection::Outgoing,
        video: false,
        phase: crate::calls::CallPhase::Active,
        started: Some(std::time::Instant::now()),
        muted: false,
        camera_on: false,
        remote_video: false,
        video_requested: false,
        outcome: None,
        peer_audio: None,
        lost_devices: Vec::new(),
        microphone: None,
        speaker: None,
        camera: None,
        group: None,
    });
    app.call_fullscreen = true;
    let ctx = egui::Context::default();
    escape(&mut app, &ctx);
    assert!(
        matches!(app.actions.as_slice(), [Action::ToggleCallFullscreen]),
        "the window shrinks back first: {:?}",
        app.actions
    );
    app.actions.clear();
    // The window is back at its normal size, which is what that action does, so the next
    // Escape reaches the surface rather than the full-screen state.
    app.call_fullscreen = false;
    escape(&mut app, &ctx);
    assert!(
        matches!(app.actions.as_slice(), [Action::LeaveCallSurface]),
        "and only then does the surface step aside: {:?}",
        app.actions
    );
    assert!(
        !app.actions
            .iter()
            .any(|action| matches!(action, Action::HangupCall)),
        "neither Escape hangs up"
    );
    assert_eq!(
        app.call.as_ref().map(|call| call.phase),
        Some(crate::calls::CallPhase::Active),
        "Escape never ends the call"
    );
}

/// Copy is for a picture. The header leaves the action out while a clip is
/// on screen, and the shortcut follows the same rule rather than decoding a
/// video as an image and failing.
#[test]
fn ctrl_c_does_not_copy_a_clip_from_the_viewer() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    let ctx = egui::Context::default();
    let copy = |app: &mut App, ctx: &egui::Context| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: Key::C,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::CTRL,
                }],
                ..Default::default()
            },
            |ui| handle(app, ui.ctx()),
        );
        output.textures_delta.clear();
    };
    let showing = |path: &str, message: &str| {
        Some(crate::image_preview::PreviewState::new(
            Some(std::path::PathBuf::from(path)),
            "fixture".into(),
            message.into(),
        ))
    };
    app.image_preview = showing("/cache/photo.png", "m1");
    copy(&mut app, &ctx);
    assert!(matches!(app.actions.as_slice(), [Action::CopyImage(_)]));
    app.actions.clear();
    app.image_preview = showing("/cache/clip.mp4", "m2");
    copy(&mut app, &ctx);
    assert!(app.actions.is_empty(), "a clip is played, not copied");
}

/// Under the cropper, Enter on a focused button the reader can reach
/// presses that button, here one above the cropper, as WhatsappBro's own
/// window buttons are; with focus on a control under the cropper, such
/// as the message field it was opened over, Enter keeps the crop.
#[test]
fn the_croppers_enter_presses_a_reachable_button_and_keeps_the_crop_otherwise() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    let ctx = egui::Context::default();
    let cropper =
        egui::LayerId::new(egui::Order::Foreground, crate::ui::image_editor::area_id());
    let above = egui::Id::new("fixture-window-button");
    let under = egui::Id::new("fixture-field-under");
    let place = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(40.0, 40.0));
    let enter = |app: &mut App, focus: egui::Id| {
        app.actions.clear();
        for events in [
            Vec::new(),
            vec![egui::Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        ] {
            let pressed = !events.is_empty();
            ctx.memory_mut(|memory| memory.request_focus(focus));
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    if pressed {
                        editor_keys(app, ui.ctx());
                    }
                    let ctx = ui.ctx().clone();
                    ctx.memory_mut(|memory| memory.set_modal_layer(cropper));
                    egui::Area::new(egui::Id::new("fixture-under"))
                        .order(egui::Order::Middle)
                        .show(&ctx, |ui| {
                            ui.interact(place, under, egui::Sense::click());
                        });
                    egui::Area::new(egui::Id::new("fixture-above"))
                        .order(egui::Order::Tooltip)
                        .show(&ctx, |ui| {
                            ui.interact(place, above, egui::Sense::click());
                        });
                },
            );
            output.textures_delta.clear();
        }
        std::mem::take(&mut app.actions)
    };
    assert!(
        enter(&mut app, above).is_empty(),
        "the button above the cropper takes Enter"
    );
    assert_eq!(enter(&mut app, under), [Action::ApplyPictureEdit]);
}

fn escape(app: &mut App, ctx: &egui::Context) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| handle(app, ui.ctx()),
    );
    output.textures_delta.clear();
}

#[test]
fn escape_folds_the_day_filter_then_the_search_pane_then_the_chat() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    app.page = Page::Chats;
    app.open_chat = Some("fixture".into());
    app.chat_search_open = true;
    app.chat_search_calendar = true;
    let ctx = egui::Context::default();
    escape(&mut app, &ctx);
    assert!(!app.chat_search_calendar);
    assert!(app.actions.is_empty(), "the pane stays for now");
    escape(&mut app, &ctx);
    assert!(matches!(app.actions.as_slice(), [Action::CloseChatSearch]));
    app.actions.clear();
    // Settings hide the pane, so Escape leaves them instead.
    app.page = Page::Settings;
    escape(&mut app, &ctx);
    assert!(matches!(
        app.actions.as_slice(),
        [Action::Open(Page::Chats)]
    ));
}

#[test]
fn escape_returns_from_the_media_view_then_closes_the_info_panel() {
    use crate::model::{InfoPanel, InfoView, MediaTab};
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    app.page = Page::Chats;
    app.open_chat = Some("fixture".into());
    app.info = Some(InfoPanel {
        chat: "fixture".into(),
        view: InfoView::Media(MediaTab::Links),
    });
    let ctx = egui::Context::default();
    escape(&mut app, &ctx);
    assert!(matches!(
        app.actions.as_slice(),
        [Action::ShowInfo(InfoView::Overview)]
    ));
    app.actions.clear();
    app.info.as_mut().unwrap().view = InfoView::Overview;
    // A group rename in the panel is cancelled before the panel closes.
    app.group_name_edit = Some("Rust".into());
    escape(&mut app, &ctx);
    assert!(matches!(app.actions.as_slice(), [Action::CloseGroupName]));
    app.actions.clear();
    app.group_name_edit = None;
    escape(&mut app, &ctx);
    assert!(matches!(app.actions.as_slice(), [Action::CloseInfo]));
}

/// What the composer is in the middle of goes first: a reply, an edit,
/// staged files and suggestions are cancelled before the panel closes,
/// and a focused composer with nothing to cancel still closes the panel
/// rather than the chat.
#[test]
fn escape_cancels_composer_state_before_closing_the_info_panel() {
    use crate::model::{InfoPanel, InfoView};
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    app.page = Page::Chats;
    app.open_chat = Some("fixture".into());
    app.info = Some(InfoPanel {
        chat: "fixture".into(),
        view: InfoView::Overview,
    });
    let ctx = egui::Context::default();
    app.reply_to = Some("reply".into());
    escape(&mut app, &ctx);
    assert!(matches!(app.actions.as_slice(), [Action::CancelReply]));
    assert!(app.info.is_some(), "the panel stays");
    app.actions.clear();
    app.reply_to = None;
    app.emoji_start = Some(0);
    escape(&mut app, &ctx);
    assert!(matches!(
        app.actions.as_slice(),
        [Action::CloseEmojiSuggestions]
    ));
    app.actions.clear();
    app.emoji_start = None;
    app.stage(crate::app::Pending::File("unsent.png".into()));
    escape(&mut app, &ctx);
    assert!(matches!(app.actions.as_slice(), [Action::ClearPending]));
    app.actions.clear();
    app.pending.clear();
    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("composer-text")));
    escape(&mut app, &ctx);
    assert!(
        matches!(app.actions.as_slice(), [Action::CloseInfo]),
        "the panel, not the chat: {:?}",
        app.actions
    );
}

#[test]
fn escape_cancels_a_contact_rename_and_keeps_the_info_panel() {
    use crate::model::{InfoPanel, InfoView};
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    app.page = Page::Chats;
    app.open_chat = Some("fixture".into());
    app.info = Some(InfoPanel {
        chat: "fixture".into(),
        view: InfoView::Overview,
    });
    app.contact_edit = Some(("Ada".into(), String::new()));
    let ctx = egui::Context::default();
    escape(&mut app, &ctx);
    assert!(matches!(app.actions.as_slice(), [Action::CloseContactEdit]));
}

#[test]
fn focus_input_shortcut_only_targets_an_available_composer() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    let ctx = egui::Context::default();
    for (page, chat, dialog, expected) in [
        (Page::Chats, Some("fixture"), None, true),
        (Page::Chats, None, None, false),
        (Page::Settings, Some("fixture"), None, false),
        (Page::Chats, Some("fixture"), Some(Dialog::Shortcuts), false),
    ] {
        app.page = page;
        app.open_chat = chat.map(str::to_owned);
        app.dialog = dialog;
        app.actions.clear();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: Key::L,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::COMMAND,
                }],
                ..Default::default()
            },
            |ui| handle(&mut app, ui.ctx()),
        );
        output.textures_delta.clear();
        assert_eq!(
            matches!(app.actions.as_slice(), [Action::FocusComposer]),
            expected
        );
    }
}

#[test]
fn escape_returns_from_search_and_reply_before_closing_the_chat() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    app.page = Page::Chats;
    app.open_chat = Some("fixture".into());
    let ctx = egui::Context::default();
    app.reply_to = Some("reply".into());
    escape(&mut app, &ctx);
    assert!(matches!(app.actions.as_slice(), [Action::CancelReply]));
    app.actions.clear();
    app.reply_to = None;
    app.search = "Ada".into();
    escape(&mut app, &ctx);
    assert!(
        matches!(app.actions.as_slice(), [Action::Search(text), Action::FocusComposer] if text.is_empty())
    );
    app.actions.clear();
    app.search.clear();
    escape(&mut app, &ctx);
    assert!(matches!(app.actions.as_slice(), [Action::CloseChat]));
}

#[test]
fn escape_closes_the_update_before_touching_an_unfinished_message() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    app.show_update = true;
    app.page = Page::Settings;
    app.reply_to = Some("reply-fixture".into());
    app.stage(crate::app::Pending::File("unsent.png".into()));
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| handle(&mut app, ui.ctx()),
    );
    output.textures_delta.clear();
    assert!(matches!(app.actions.as_slice(), [Action::CloseUpdate]));
}

fn app_with_chats(count: usize) -> (tempfile::TempDir, App, Vec<String>) {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::headless(
        crate::paths::AppDirs::under(root.path()),
        crate::settings::Settings::default(),
    )
    .0;
    let ids: Vec<String> = (0..count)
        .map(|index| format!("49170000{index:04}@s.whatsapp.net"))
        .collect();
    for (index, id) in ids.iter().enumerate() {
        let mut chat = Chat::new(id.clone(), format!("Chat {index:02}"));
        chat.last_activity = 100 - index as i64;
        app.chats.push(chat);
    }
    app.page = Page::Chats;
    (root, app, ids)
}

/// Runs `handle` on one key press and reports whether the press was left
/// for the views, as every press that is not a shortcut must be.
fn press(app: &mut App, ctx: &egui::Context, key: Key, modifiers: Modifiers) -> bool {
    let mut survived = false;
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        },
        |ui| {
            handle(app, ui.ctx());
            survived = ui.ctx().input(|input| {
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            key: found,
                            pressed: true,
                            ..
                        } if *found == key
                    )
                })
            });
        },
    );
    output.textures_delta.clear();
    survived
}

/// The modifiers a real Ctrl+Shift press carries on Linux and Windows,
/// and a real Cmd+Shift press on macOS.
fn ctrl_shift() -> [Modifiers; 3] {
    [
        Modifiers::COMMAND | Modifiers::SHIFT,
        Modifiers {
            ctrl: true,
            command: true,
            shift: true,
            ..Modifiers::NONE
        },
        Modifiers {
            mac_cmd: true,
            command: true,
            shift: true,
            ..Modifiers::NONE
        },
    ]
}

#[test]
fn bracket_shortcuts_step_to_the_previous_and_next_chat() {
    let (_root, mut app, ids) = app_with_chats(3);
    app.open_chat = Some(ids[1].clone());
    let ctx = egui::Context::default();
    // With Shift held, US-style layouts report the brackets as braces.
    for modifiers in ctrl_shift() {
        for (key, expected) in [
            (Key::CloseBracket, &ids[2]),
            (Key::CloseCurlyBracket, &ids[2]),
            (Key::OpenBracket, &ids[0]),
            (Key::OpenCurlyBracket, &ids[0]),
        ] {
            app.actions.clear();
            app.scroll_chat_into_view = None;
            let survived = press(&mut app, &ctx, key, modifiers);
            assert!(!survived, "{key:?} with {modifiers:?} reached the views");
            assert!(
                app.actions.contains(&Action::OpenChat(expected.clone())),
                "{key:?} with {modifiers:?} opens {expected}: {:?}",
                app.actions
            );
            assert_eq!(app.scroll_chat_into_view.as_ref(), Some(expected));
        }
    }
}

#[test]
fn only_control_alone_counts_as_the_macos_messages_key() {
    assert!(control_alone(Modifiers::CTRL));
    // Command+Control+2 stays Command+2's chat.
    assert!(!control_alone(Modifiers {
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    }));
    assert!(!control_alone(Modifiers {
        ctrl: true,
        mac_cmd: true,
        command: true,
        ..Modifiers::NONE
    }));
    assert!(!control_alone(Modifiers::CTRL | Modifiers::SHIFT));
    assert!(!control_alone(Modifiers::NONE));
}

#[test]
fn numbered_shortcuts_open_each_position_with_platform_command_modifiers() {
    let (_root, mut app, ids) = app_with_chats(9);
    let ctx = egui::Context::default();
    for modifiers in ctrl_shift().map(|modifiers| Modifiers {
        shift: false,
        ..modifiers
    }) {
        for (key, expected) in [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ]
        .into_iter()
        .zip(&ids)
        {
            app.actions.clear();
            app.scroll_chat_into_view = None;
            assert!(!press(&mut app, &ctx, key, modifiers));
            assert!(app.actions.contains(&Action::OpenChat(expected.clone())));
            assert_eq!(app.scroll_chat_into_view.as_ref(), Some(expected));
        }
    }
}

#[test]
fn numbered_shortcuts_follow_pins_filters_search_and_archived_order() {
    let (_root, mut app, ids) = app_with_chats(4);
    let ctx = egui::Context::default();
    app.chats[3].pinned = true;
    app.chats[2].archived = true;
    app.chats[1].locked = true;
    assert!(!press(&mut app, &ctx, Key::Num1, Modifiers::COMMAND));
    assert!(app.actions.contains(&Action::OpenChat(ids[3].clone())));
    app.actions.clear();
    assert!(!press(&mut app, &ctx, Key::Num2, Modifiers::COMMAND));
    assert!(app.actions.contains(&Action::OpenChat(ids[0].clone())));

    app.chat_filter = crate::model::ChatFilter::Unread;
    app.chats[0].unread = 1;
    app.actions.clear();
    press(&mut app, &ctx, Key::Num1, Modifiers::COMMAND);
    assert!(app.actions.contains(&Action::OpenChat(ids[0].clone())));
    assert!(app.actions.contains(&Action::KeepUnread(ids[0].clone())));

    app.search = "Chat 02".into();
    app.search_selected = Some(ids[0].clone());
    app.actions.clear();
    press(&mut app, &ctx, Key::Num9, Modifiers::COMMAND);
    assert!(app.actions.is_empty());
    assert_eq!(app.search_selected.as_ref(), Some(&ids[0]));
    press(&mut app, &ctx, Key::Num1, Modifiers::COMMAND);
    assert_eq!(app.actions, [Action::OpenChat(ids[2].clone())]);
    assert!(app.search_selected.is_none());

    app.search.clear();
    app.show_archived = true;
    app.actions.clear();
    press(&mut app, &ctx, Key::Num1, Modifiers::COMMAND);
    assert_eq!(app.actions, [Action::OpenChat(ids[2].clone())]);
}

#[test]
fn numbered_shortcuts_do_not_wrap_missing_positions_or_change_zero_zoom() {
    let (_root, mut app, ids) = app_with_chats(2);
    let ctx = egui::Context::default();
    app.open_chat = Some(ids[0].clone());
    for key in [Key::Num3, Key::Num9] {
        assert!(!press(&mut app, &ctx, key, Modifiers::COMMAND));
        assert!(app.actions.is_empty());
        assert!(app.scroll_chat_into_view.is_none());
    }
    app.chats.clear();
    press(&mut app, &ctx, Key::Num1, Modifiers::COMMAND);
    assert!(app.actions.is_empty());
    press(&mut app, &ctx, Key::Num0, Modifiers::COMMAND);
    assert_eq!(app.actions, [Action::ResetZoom]);
}

#[test]
fn numbered_shortcuts_leave_plain_and_modified_numbers_alone() {
    let (_root, mut app, _ids) = app_with_chats(2);
    let ctx = egui::Context::default();
    for modifiers in [
        Modifiers::NONE,
        Modifiers::SHIFT,
        Modifiers::ALT,
        Modifiers::COMMAND | Modifiers::ALT,
    ] {
        assert!(press(&mut app, &ctx, Key::Num1, modifiers));
        assert!(app.actions.is_empty());
    }
}

/// Ctrl+Shift+1 and Ctrl+Shift+2 (Cmd on macOS) lead to the rail's
/// Chats and Calls by where the digit sits, whatever symbol the layout
/// puts on it with Shift held; Ctrl+1 and Ctrl+2 still open chats.
#[test]
fn shifted_digits_lead_to_the_chats_and_the_calls() {
    let (_root, mut app, ids) = app_with_chats(2);
    app.link = crate::backend::LinkStatus::Connected;
    let ctx = egui::Context::default();
    let shifted = |app: &mut App, key: Key, physical: Key| {
        app.actions.clear();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: Some(physical),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::COMMAND | Modifiers::SHIFT,
                }],
                ..Default::default()
            },
            |ui| handle(app, ui.ctx()),
        );
        output.textures_delta.clear();
        std::mem::take(&mut app.actions)
    };
    // US layouts report Shift+2 as "@", which egui has no key for, and
    // Shift+1 as "!".
    assert_eq!(
        shifted(&mut app, Key::Num2, Key::Num2),
        [Action::Open(Page::Calls)]
    );
    app.page = Page::Calls;
    assert!(
        shifted(&mut app, Key::Num2, Key::Num2).is_empty(),
        "Calls is not a toggle"
    );
    assert_eq!(
        shifted(&mut app, Key::Exclamationmark, Key::Num1),
        [Action::Open(Page::Chats)]
    );
    app.page = Page::Chats;
    app.show_starred = true;
    assert_eq!(
        shifted(&mut app, Key::Exclamationmark, Key::Num1),
        [Action::ToggleStarred]
    );
    app.show_starred = false;
    assert!(!press(&mut app, &ctx, Key::Num2, Modifiers::COMMAND));
    assert!(app.actions.contains(&Action::OpenChat(ids[1].clone())));
}

#[test]
fn numbered_shortcuts_leave_settings_and_overlays_alone() {
    let (_root, mut app, _ids) = app_with_chats(2);
    let ctx = egui::Context::default();
    app.page = Page::Settings;
    assert!(press(&mut app, &ctx, Key::Num1, Modifiers::COMMAND));
    app.page = Page::Chats;
    app.dialog = Some(Dialog::Shortcuts);
    assert!(press(&mut app, &ctx, Key::Num1, Modifiers::COMMAND));
    app.dialog = None;
    app.show_update = true;
    assert!(press(&mut app, &ctx, Key::Num1, Modifiers::COMMAND));
    app.show_update = false;
    app.reaction_target = Some(("chat-fixture".into(), "message-fixture".into()));
    assert!(press(&mut app, &ctx, Key::Num1, Modifiers::COMMAND));
    assert!(app.actions.is_empty());
}

/// One number on screen and a second linked beside it.
fn app_with_two_numbers() -> (tempfile::TempDir, App) {
    let root = tempfile::tempdir().unwrap();
    let dirs = crate::paths::AppDirs::under(root.path());
    let mut app = App::headless(dirs.clone(), crate::settings::Settings::default()).0;
    let second = crate::account::Account::detached(
        &dirs,
        crate::model::AccountId::parse("2").unwrap(),
        crate::settings::AccountSettings::default(),
    )
    .unwrap()
    .0;
    app.accounts.push(second);
    app.active = 0;
    app.page = Page::Chats;
    (root, app)
}

#[test]
fn ctrl_shift_a_steps_through_linked_numbers_and_wraps() {
    let (_root, mut app) = app_with_two_numbers();
    let ids: Vec<_> = app
        .accounts
        .iter()
        .map(|account| account.id.clone())
        .collect();
    let ctx = egui::Context::default();
    for modifiers in ctrl_shift() {
        for (active, expected) in [(0, &ids[1]), (1, &ids[0])] {
            app.active = active;
            app.actions.clear();
            assert!(!press(&mut app, &ctx, Key::A, modifiers));
            assert_eq!(app.actions, [Action::SwitchAccount(expected.clone())]);
        }
    }
}

#[test]
fn ctrl_shift_a_needs_a_second_number_that_is_not_being_added() {
    let (_root, mut single, _ids) = app_with_chats(1);
    let ctx = egui::Context::default();
    let ctrl_shift_a = Modifiers::COMMAND | Modifiers::SHIFT;
    assert!(press(&mut single, &ctx, Key::A, ctrl_shift_a));
    assert!(
        single.actions.is_empty(),
        "one number has nothing to switch to"
    );
    let (_root, mut app) = app_with_two_numbers();
    app.adding_account = true;
    assert!(press(&mut app, &ctx, Key::A, ctrl_shift_a));
    assert!(
        app.actions.is_empty(),
        "a number being added keeps its Cancel"
    );
}

#[test]
fn ctrl_shift_a_leaves_dialogs_and_other_combinations_alone() {
    let (_root, mut app) = app_with_two_numbers();
    let ctx = egui::Context::default();
    app.dialog = Some(Dialog::Shortcuts);
    assert!(press(
        &mut app,
        &ctx,
        Key::A,
        Modifiers::COMMAND | Modifiers::SHIFT
    ));
    app.dialog = None;
    for modifiers in [Modifiers::NONE, Modifiers::SHIFT, Modifiers::COMMAND] {
        assert!(press(&mut app, &ctx, Key::A, modifiers));
    }
    assert!(
        !app.actions
            .iter()
            .any(|action| matches!(action, Action::SwitchAccount(_))),
        "{:?}",
        app.actions
    );
}

#[test]
fn ctrl_e_archives_and_unarchives_the_open_chat() {
    let (_root, mut app, ids) = app_with_chats(2);
    app.open_chat = Some(ids[1].clone());
    let ctx = egui::Context::default();
    for modifiers in ctrl_shift().map(|modifiers| Modifiers {
        shift: false,
        ..modifiers
    }) {
        app.chats[1].archived = false;
        app.actions.clear();
        assert!(!press(&mut app, &ctx, Key::E, modifiers));
        assert_eq!(app.actions, [Action::SetArchived(ids[1].clone(), true)]);
        app.chats[1].archived = true;
        app.actions.clear();
        assert!(!press(&mut app, &ctx, Key::E, modifiers));
        assert_eq!(app.actions, [Action::SetArchived(ids[1].clone(), false)]);
    }
}

#[test]
fn ctrl_e_needs_an_open_chat_and_no_overlay() {
    let (_root, mut app, ids) = app_with_chats(1);
    let ctx = egui::Context::default();
    assert!(press(&mut app, &ctx, Key::E, Modifiers::COMMAND));
    assert!(app.actions.is_empty(), "no chat is open");
    app.open_chat = Some(ids[0].clone());
    app.dialog = Some(Dialog::Shortcuts);
    assert!(press(&mut app, &ctx, Key::E, Modifiers::COMMAND));
    app.dialog = None;
    app.page = Page::Settings;
    assert!(press(&mut app, &ctx, Key::E, Modifiers::COMMAND));
    app.page = Page::Chats;
    assert!(press(&mut app, &ctx, Key::E, Modifiers::NONE));
    assert!(app.actions.is_empty());
}

#[test]
fn a_bracket_without_ctrl_and_shift_together_stays_typed() {
    let (_root, mut app, ids) = app_with_chats(3);
    app.open_chat = Some(ids[1].clone());
    let ctx = egui::Context::default();
    let typed = [
        Modifiers::NONE,
        Modifiers::SHIFT,
        Modifiers::COMMAND,
        Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        },
        Modifiers {
            mac_cmd: true,
            command: true,
            ..Modifiers::NONE
        },
        Modifiers::ALT,
        Modifiers::ALT | Modifiers::SHIFT,
    ];
    for modifiers in typed {
        for key in [
            Key::OpenBracket,
            Key::OpenCurlyBracket,
            Key::CloseBracket,
            Key::CloseCurlyBracket,
        ] {
            app.actions.clear();
            let survived = press(&mut app, &ctx, key, modifiers);
            assert!(survived, "{key:?} with {modifiers:?} was consumed");
            assert!(
                !app.actions
                    .iter()
                    .any(|action| matches!(action, Action::OpenChat(_))),
                "{key:?} with {modifiers:?} switched chats"
            );
        }
    }
}

#[test]
fn page_keys_scroll_the_open_chat_and_are_consumed() {
    let (_root, mut app, ids) = app_with_chats(1);
    app.open_chat = Some(ids[0].clone());
    let ctx = egui::Context::default();
    for (key, expected) in [
        (Key::PageUp, Action::ScrollPage(Scroll::PageUp)),
        (Key::PageDown, Action::ScrollPage(Scroll::PageDown)),
        (Key::Home, Action::ScrollPage(Scroll::Top)),
        (Key::End, Action::ScrollPage(Scroll::Bottom)),
    ] {
        app.actions.clear();
        let survived = press(&mut app, &ctx, key, Modifiers::NONE);
        assert!(!survived, "{key:?} reached the views");
        assert_eq!(
            app.actions,
            [expected],
            "{key:?} did not push the expected action"
        );
    }
}

/// The focused message list takes the arrows, Home, End and the page
/// keys for its cursor; unfocused, the page keys still scroll.
#[test]
fn a_focused_message_list_takes_the_navigation_keys() {
    use crate::ui::list_nav::Step;
    let (_root, mut app, ids) = app_with_chats(1);
    app.open_chat = Some(ids[0].clone());
    let ctx = egui::Context::default();
    let list = crate::ui::conversation::messages_list_id(&ids[0]);
    for (key, expected) in [
        (Key::ArrowUp, Step::Previous),
        (Key::ArrowDown, Step::Next),
        (Key::Home, Step::First),
        (Key::End, Step::Last),
        (Key::PageUp, Step::PageUp(8)),
        (Key::PageDown, Step::PageDown(8)),
    ] {
        app.actions.clear();
        ctx.memory_mut(|memory| memory.request_focus(list));
        let survived = press(&mut app, &ctx, key, Modifiers::NONE);
        assert!(!survived, "{key:?} reached the views");
        assert_eq!(app.actions, [Action::MessageCursor(expected)], "{key:?}");
    }
    // Shift+Home and the like are not list keys.
    app.actions.clear();
    ctx.memory_mut(|memory| memory.request_focus(list));
    assert!(press(&mut app, &ctx, Key::Home, Modifiers::SHIFT));
    assert!(app.actions.is_empty(), "{:?}", app.actions);
    // Unfocused, PgUp scrolls as before and the arrows are left alone.
    ctx.memory_mut(|memory| memory.surrender_focus(list));
    app.actions.clear();
    assert!(!press(&mut app, &ctx, Key::PageUp, Modifiers::NONE));
    assert_eq!(app.actions, [Action::ScrollPage(Scroll::PageUp)]);
    app.actions.clear();
    assert!(press(&mut app, &ctx, Key::ArrowDown, Modifiers::NONE));
    assert!(app.actions.is_empty());
}

#[test]
fn the_messages_shortcut_focuses_the_list() {
    let (_root, mut app, ids) = app_with_chats(1);
    app.open_chat = Some(ids[0].clone());
    let ctx = egui::Context::default();
    let modifiers = if cfg!(target_os = "macos") {
        Modifiers::CTRL
    } else {
        Modifiers::ALT
    };
    assert!(!press(&mut app, &ctx, Key::Num2, modifiers));
    assert_eq!(app.actions, [Action::FocusMessages]);
    // The call screen covers the list, so the shortcut leaves it be.
    app.actions.clear();
    app.call = Some(crate::calls::CallUpdate {
        generation: 1,
        chat: ids[0].clone(),
        direction: crate::model::CallDirection::Outgoing,
        video: false,
        phase: crate::calls::CallPhase::Active,
        started: Some(std::time::Instant::now()),
        muted: false,
        camera_on: false,
        remote_video: false,
        video_requested: false,
        outcome: None,
        peer_audio: None,
        lost_devices: Vec::new(),
        microphone: None,
        speaker: None,
        camera: None,
        group: None,
    });
    press(&mut app, &ctx, Key::Num2, modifiers);
    assert!(app.actions.is_empty(), "{:?}", app.actions);
    // Stepped away from the call, the chats are back, and so is the key.
    app.call_surface_hidden = true;
    assert!(!press(&mut app, &ctx, Key::Num2, modifiers));
    assert_eq!(app.actions, [Action::FocusMessages]);
}

/// The list's shortcut and the rail's Ctrl+Shift+2 (Cmd on macOS) never
/// take each other's keys, and Shift does not turn one into the other.
#[test]
fn the_messages_shortcut_and_the_rail_keys_stay_apart() {
    let (_root, mut app, ids) = app_with_chats(2);
    app.link = crate::backend::LinkStatus::Connected;
    app.open_chat = Some(ids[0].clone());
    let ctx = egui::Context::default();
    let messages = if cfg!(target_os = "macos") {
        Modifiers::CTRL
    } else {
        Modifiers::ALT
    };
    press(&mut app, &ctx, Key::Num2, messages);
    assert_eq!(app.actions, [Action::FocusMessages]);
    app.actions.clear();
    press(
        &mut app,
        &ctx,
        Key::Num2,
        Modifiers::COMMAND | Modifiers::SHIFT,
    );
    assert_eq!(app.actions, [Action::Open(Page::Calls)]);
    app.actions.clear();
    app.page = Page::Chats;
    press(&mut app, &ctx, Key::Num2, messages | Modifiers::SHIFT);
    assert!(
        !app.actions.contains(&Action::Open(Page::Calls)),
        "{:?}",
        app.actions
    );
    assert!(
        !app.actions.contains(&Action::FocusMessages),
        "{:?}",
        app.actions
    );
}

#[test]
fn page_keys_leave_shift_and_ctrl_combinations_alone() {
    let (_root, mut app, ids) = app_with_chats(1);
    app.open_chat = Some(ids[0].clone());
    let ctx = egui::Context::default();
    for (key, modifiers) in [
        (Key::Home, Modifiers::SHIFT),
        (Key::PageUp, Modifiers::SHIFT),
        (Key::Home, Modifiers::COMMAND),
    ] {
        app.actions.clear();
        let survived = press(&mut app, &ctx, key, modifiers);
        assert!(survived, "{key:?} with {modifiers:?} was consumed");
        assert!(app.actions.is_empty(), "{key:?} with {modifiers:?} acted");
    }
    // Ctrl+End (Cmd+End on macOS) still jumps to the newest message.
    app.actions.clear();
    let survived = press(&mut app, &ctx, Key::End, Modifiers::COMMAND);
    assert!(!survived);
    assert_eq!(app.actions, [Action::ScrollToBottom]);
}

#[test]
fn ctrl_end_and_home_end_leave_a_field_with_text_alone() {
    // No field focused, or an empty composer: the keys scroll the chat.
    assert!(jump_keys_reach_chat(false, false, false));
    assert!(jump_keys_reach_chat(true, true, true));
    // A composer with text, or any other field (search, dialogs): the
    // keys move the text cursor (#456).
    assert!(!jump_keys_reach_chat(true, true, false));
    assert!(!jump_keys_reach_chat(true, false, true));
    assert!(!jump_keys_reach_chat(true, false, false));
}

#[test]
fn page_keys_do_nothing_without_an_open_chat_a_dialog_or_off_the_chats_page() {
    let (_root, mut app, ids) = app_with_chats(1);
    let ctx = egui::Context::default();
    let keys = [Key::PageUp, Key::PageDown, Key::Home, Key::End];
    // No chat open.
    for key in keys {
        app.actions.clear();
        assert!(
            press(&mut app, &ctx, key, Modifiers::NONE),
            "{key:?} survived with no chat open"
        );
        assert!(app.actions.is_empty());
    }
    app.open_chat = Some(ids[0].clone());
    // A dialog is open.
    app.dialog = Some(Dialog::Shortcuts);
    for key in keys {
        app.actions.clear();
        assert!(press(&mut app, &ctx, key, Modifiers::NONE));
        assert!(app.actions.is_empty());
    }
    app.dialog = None;
    // Off the Chats page.
    app.page = Page::Settings;
    for key in keys {
        app.actions.clear();
        assert!(press(&mut app, &ctx, key, Modifiers::NONE));
        assert!(app.actions.is_empty());
    }
}
