use super::*;
use crate::app_lock::{Clock, Form, FormError, FormMode};
use std::sync::{Arc, Mutex};

const PASSWORD: &str = "open-sesame";
const CHAT: &str = "1@s.whatsapp.net";

fn settings(password: Option<&str>) -> Settings {
    Settings {
        app_lock_hash: password.map(crate::app_lock::verifier),
        ..Settings::default()
    }
}

fn app_with(settings: Settings) -> App {
    let root = std::env::temp_dir().join(format!(
        "whatsappbro-app-lock-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    App::headless(AppDirs::under(&root), settings).0
}

/// An app with the lock set but not locked, as after unlocking.
fn unlocked_app() -> App {
    let mut app = app_with(settings(Some(PASSWORD)));
    app.app_lock.release();
    app
}

fn manual_clock(app: &mut App) -> Arc<Mutex<Instant>> {
    let now = Arc::new(Mutex::new(Instant::now()));
    let read = Arc::clone(&now);
    let clock: Clock = Arc::new(move || *read.lock().unwrap());
    app.app_lock.set_clock(clock);
    now
}

fn advance(now: &Mutex<Instant>, by: Duration) {
    *now.lock().unwrap() += by;
}

/// Waits for the password thread and applies its answer.
fn finish(app: &mut App, ctx: &egui::Context) {
    let outcome = app.app_lock.wait().expect("a finished check");
    app.app_lock_outcome(outcome);
    app.apply_actions(ctx);
}

fn try_password(app: &mut App, ctx: &egui::Context, password: &str) {
    app.app_lock.entry = password.into();
    app.apply(Action::UnlockApp, ctx);
    finish(app, ctx);
}

/// A link names a chat the lock hides, and the reader asked for it from
/// outside, so it waits for the unlock rather than being dropped.
#[test]
fn a_link_waits_for_the_unlock() {
    let ctx = egui::Context::default();
    let mut app = app_with(settings(Some(PASSWORD)));
    assert!(app.app_lock.is_locked());
    app.chats = vec![Chat::new(CHAT.into(), "Ada Lovelace".into())];

    app.apply(
        Action::StartChat {
            dismiss_dialog: true,
            id: CHAT.into(),
            name: "+1 555 000 0000".into(),
        },
        &ctx,
    );
    app.apply(
        Action::PrefillComposer {
            chat: CHAT.into(),
            text: "Invoice 123 is attached".into(),
        },
        &ctx,
    );

    assert_eq!(app.open_chat, None, "the lock hides the chat");
    assert!(
        app.composer.is_empty(),
        "and hides the template: {:?}",
        app.composer
    );
    assert_eq!(
        app.app_lock.deferred,
        vec![crate::app_lock::Deferred::Chat(crate::target::Request {
            chat: CHAT.into(),
            text: Some("Invoice 123 is attached".into()),
        })],
        "the request is kept whole"
    );

    try_password(&mut app, &ctx, PASSWORD);

    assert_eq!(
        app.open_chat.as_deref(),
        Some(CHAT),
        "the unlock opens what the link asked for"
    );
    assert_eq!(app.composer, "Invoice 123 is attached");
    assert!(app.app_lock.deferred.is_empty(), "and forgets it");
}

/// A group invite from the command line waits for the unlock too, while
/// any other link stays shut out.
#[test]
fn a_group_invite_waits_for_the_unlock() {
    let ctx = egui::Context::default();
    let mut app = app_with(settings(Some(PASSWORD)));
    assert!(app.app_lock.is_locked());

    app.apply(Action::OpenUrl("https://example.com/".into()), &ctx);
    assert!(app.app_lock.deferred.is_empty(), "other links are dropped");

    app.apply(
        Action::OpenUrl("https://chat.whatsapp.com/AbCdEf1234567890XyZ".into()),
        &ctx,
    );
    assert!(app.invite.is_none(), "the lock hides the invite");
    assert_eq!(
        app.app_lock.deferred,
        vec![crate::app_lock::Deferred::Invite(
            "AbCdEf1234567890XyZ".into()
        )]
    );

    try_password(&mut app, &ctx, PASSWORD);

    assert_eq!(
        app.invite.as_ref().map(|invite| invite.code.as_str()),
        Some("AbCdEf1234567890XyZ"),
        "the unlock shows the invite"
    );
    assert!(app.app_lock.deferred.is_empty(), "and forgets it");
}

/// An invite and a chat asked for while locked open in the order they
/// arrived, so the later one is what the unlock leaves on screen.
#[test]
fn requests_held_by_the_lock_replay_in_the_order_they_arrived() {
    const INVITE: &str = "https://chat.whatsapp.com/AbCdEf1234567890XyZ";
    let ctx = egui::Context::default();

    // The invite first, then the chat: the chat ends up open.
    let mut app = app_with(settings(Some(PASSWORD)));
    app.chats = vec![Chat::new(CHAT.into(), "Ada Lovelace".into())];
    app.apply(Action::OpenUrl(INVITE.into()), &ctx);
    app.apply(
        Action::StartChat {
            id: CHAT.into(),
            name: "+1 555 000 0000".into(),
            dismiss_dialog: true,
        },
        &ctx,
    );
    try_password(&mut app, &ctx, PASSWORD);
    assert_eq!(app.open_chat.as_deref(), Some(CHAT));
    assert!(app.dialog.is_none(), "the chat came after the invite");

    // The chat first, then the invite: the invite stays up over it.
    let mut app = app_with(settings(Some(PASSWORD)));
    app.chats = vec![Chat::new(CHAT.into(), "Ada Lovelace".into())];
    app.apply(
        Action::StartChat {
            id: CHAT.into(),
            name: "+1 555 000 0000".into(),
            dismiss_dialog: true,
        },
        &ctx,
    );
    app.apply(Action::OpenUrl(INVITE.into()), &ctx);
    try_password(&mut app, &ctx, PASSWORD);
    assert_eq!(app.open_chat.as_deref(), Some(CHAT));
    assert_eq!(
        app.invite.as_ref().map(|invite| invite.code.as_str()),
        Some("AbCdEf1234567890XyZ")
    );
    assert!(
        app.dialog == Some(Dialog::JoinGroup),
        "the invite came after the chat"
    );

    // A second request of a kind replaces the first, keeping its turn
    // after everything asked for in between.
    let mut app = app_with(settings(Some(PASSWORD)));
    app.apply(Action::OpenUrl(INVITE.into()), &ctx);
    app.apply(
        Action::StartChat {
            id: CHAT.into(),
            name: "+1 555 000 0000".into(),
            dismiss_dialog: true,
        },
        &ctx,
    );
    app.apply(Action::OpenUrl(INVITE.into()), &ctx);
    assert_eq!(
        app.app_lock.deferred,
        vec![
            crate::app_lock::Deferred::Chat(crate::target::Request {
                chat: CHAT.into(),
                text: None,
            }),
            crate::app_lock::Deferred::Invite("AbCdEf1234567890XyZ".into()),
        ]
    );
}

/// Without a password there is nothing to wait for: the link opens.
#[test]
fn a_link_opens_at_once_when_no_lock_is_set() {
    let ctx = egui::Context::default();
    let mut app = unlocked_app();
    app.chats = vec![Chat::new(CHAT.into(), "Ada Lovelace".into())];

    app.apply(
        Action::StartChat {
            dismiss_dialog: true,
            id: CHAT.into(),
            name: "+1 555 000 0000".into(),
        },
        &ctx,
    );
    app.apply(
        Action::PrefillComposer {
            chat: CHAT.into(),
            text: "Invoice 123 is attached".into(),
        },
        &ctx,
    );

    assert_eq!(app.open_chat.as_deref(), Some(CHAT));
    assert_eq!(app.composer, "Invoice 123 is attached");
}

/// Forgetting the lock forgets what was waiting on it: after unlinking
/// there is no chat left to open.
#[test]
fn forgetting_the_lock_forgets_a_waiting_link() {
    let ctx = egui::Context::default();
    let mut app = app_with(settings(Some(PASSWORD)));
    app.apply(
        Action::StartChat {
            dismiss_dialog: true,
            id: CHAT.into(),
            name: "+1 555 0000".into(),
        },
        &ctx,
    );
    assert!(!app.app_lock.deferred.is_empty());

    app.forget_app_lock();

    assert!(app.app_lock.deferred.is_empty());
}

fn incoming(app: &mut App) -> Message {
    let mut chat = Chat::new(CHAT.into(), "Ada Lovelace".into());
    chat.unread = 1;
    app.chats = vec![chat];
    Message {
        id: "m1".into(),
        chat: CHAT.into(),
        sender: CHAT.into(),
        sender_name: None,
        from_me: false,
        timestamp: crate::util::now(),
        content: Content::text("the engine is ready"),
        status: Delivery::None,
        delivered_at: None,
        read_at: None,
        quoted: None,
        reactions: Vec::new(),
        history_order: None,
        edited: false,
        mentions: Vec::new(),
        forwarded: false,
        thumbnail: None,
    }
}

#[test]
fn it_starts_locked_only_with_a_password() {
    assert!(app_with(settings(Some(PASSWORD))).app_lock.is_locked());
    assert!(!app_with(settings(None)).app_lock.is_locked());
}

#[test]
fn inactivity_locks_after_the_chosen_time_even_while_hidden() {
    let ctx = egui::Context::default();
    let mut app = unlocked_app();
    app.settings.app_lock_after = crate::settings::AutoLock::OneMinute;
    let now = manual_clock(&mut app);
    advance(&now, Duration::from_secs(59));
    app.background_frame(&ctx);
    assert!(!app.app_lock.is_locked());
    // Input restarts the count.
    app.app_lock.note_input();
    advance(&now, Duration::from_secs(59));
    app.background_frame(&ctx);
    assert!(!app.app_lock.is_locked());
    // Hidden in the tray, only the headless loop runs, and it locks.
    app.window_gone();
    advance(&now, Duration::from_secs(2));
    app.background_frame(&ctx);
    assert!(app.app_lock.is_locked());
}

#[test]
fn a_longer_choice_waits_longer_and_no_password_never_locks() {
    let ctx = egui::Context::default();
    let mut app = unlocked_app();
    app.apply(
        Action::SetAutoLock(crate::settings::AutoLock::OneHour),
        &ctx,
    );
    let now = manual_clock(&mut app);
    advance(&now, Duration::from_secs(59 * 60));
    app.background_frame(&ctx);
    assert!(!app.app_lock.is_locked());
    advance(&now, Duration::from_secs(60));
    app.background_frame(&ctx);
    assert!(app.app_lock.is_locked());

    let mut app = app_with(settings(None));
    let now = manual_clock(&mut app);
    advance(&now, Duration::from_secs(24 * 60 * 60));
    app.background_frame(&ctx);
    app.apply(Action::LockApp, &ctx);
    assert!(!app.app_lock.is_locked());
}

#[test]
fn window_input_counts_as_use() {
    let ctx = egui::Context::default();
    let mut app = unlocked_app();
    app.settings.app_lock_after = crate::settings::AutoLock::OneMinute;
    app.attach(&ctx);
    let now = manual_clock(&mut app);
    advance(&now, Duration::from_secs(50));
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: vec![egui::Event::PointerMoved(egui::pos2(10.0, 10.0))],
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    advance(&now, Duration::from_secs(50));
    app.background_frame(&ctx);
    assert!(!app.app_lock.is_locked());
}

#[test]
fn lock_now_stops_media_and_closes_the_locked_folder() {
    let ctx = egui::Context::default();
    let mut app = unlocked_app();
    app.locked_folder = true;
    app.chat_lock_entry = "half typed".into();
    app.window_focused = true;
    app.apply(Action::LockApp, &ctx);
    assert!(app.app_lock.is_locked());
    assert!(!app.locked_folder);
    assert!(app.chat_lock_entry.is_empty());
    assert!(!app.window_focused);
}

#[test]
fn a_right_password_unlocks_and_wrong_ones_back_off() {
    let ctx = egui::Context::default();
    let mut app = app_with(settings(Some(PASSWORD)));
    let now = manual_clock(&mut app);
    for _ in 0..3 {
        try_password(&mut app, &ctx, "not the password");
        assert!(app.app_lock.is_locked());
        assert!(app.app_lock.wrong);
    }
    assert_eq!(app.app_lock.wait_left(), Some(Duration::from_secs(1)));
    // A try during the wait is not made at all.
    app.app_lock.entry = PASSWORD.into();
    app.apply(Action::UnlockApp, &ctx);
    assert!(!app.app_lock.checking());
    advance(&now, Duration::from_secs(1));
    try_password(&mut app, &ctx, PASSWORD);
    assert!(!app.app_lock.is_locked());
    assert!(app.app_lock.entry.is_empty());
}

#[test]
fn while_locked_actions_do_nothing_and_a_clicked_notification_waits() {
    let ctx = egui::Context::default();
    let mut app = app_with(settings(Some(PASSWORD)));
    app.chats = vec![Chat::new(CHAT.into(), "Ada".into())];
    app.open_chat = None;
    app.apply(Action::OpenChat(CHAT.into()), &ctx);
    app.apply(Action::Open(Page::Settings), &ctx);
    app.apply(Action::ShowDialog(Dialog::NewChat), &ctx);
    app.apply(Action::Unlink, &ctx);
    assert_eq!(app.open_chat, None);
    assert_eq!(app.page, Page::Chats);
    assert_eq!(app.dialog, None);

    app.notification_opens
        .lock()
        .unwrap()
        .push(crate::notify::NotificationTarget {
            account: crate::model::AccountId::first(),
            chat: CHAT.into(),
            message: Some("m1".into()),
        });
    app.handle_notification_opens();
    app.apply_actions(&ctx);
    assert_eq!(app.open_chat, None, "not while locked");
    try_password(&mut app, &ctx, PASSWORD);
    assert_eq!(app.open_chat.as_deref(), Some(CHAT), "opened once unlocked");
}

fn attention_requested(ctx: &egui::Context) -> bool {
    ctx.viewport(|viewport| {
        viewport
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::RequestUserAttention(_)))
    })
}

/// A notification highlights the taskbar entry of an open, unfocused
/// window, once; a hidden window has no entry to highlight.
#[cfg(target_os = "linux")]
#[test]
fn a_notification_highlights_an_unfocused_window_in_the_taskbar() {
    let ctx = egui::Context::default();
    let mut app = unlocked_app();
    let message = incoming(&mut app);
    app.window_hidden = false;
    app.window_focused = false;
    app.maybe_notify(CHAT, &message);
    app.request_attention_on(&ctx, false);
    assert!(attention_requested(&ctx));

    let ctx = egui::Context::default();
    app.request_attention_on(&ctx, false);
    assert!(!attention_requested(&ctx), "only once per notification");

    app.window_hidden = true;
    app.maybe_notify(CHAT, &message);
    app.request_attention_on(&ctx, false);
    assert!(!attention_requested(&ctx));
}

/// GNOME shows its own "is ready" notice for a window that asks for
/// attention, on top of the message's notification (#466).
#[cfg(target_os = "linux")]
#[test]
fn gnome_gets_no_attention_request() {
    let ctx = egui::Context::default();
    let mut app = unlocked_app();
    let message = incoming(&mut app);
    app.window_hidden = false;
    app.window_focused = false;
    app.maybe_notify(CHAT, &message);
    app.request_attention_on(&ctx, true);
    assert!(!attention_requested(&ctx));
    // The request is spent, not kept for another desktop later.
    let ctx = egui::Context::default();
    app.request_attention_on(&ctx, false);
    assert!(!attention_requested(&ctx));
}

/// Hyprland is known by its instance signature and the desktop name
/// together, in any entry of the desktop list.
#[test]
fn hyprland_needs_its_signature_and_its_desktop_name() {
    assert!(hyprland(true, Some("Hyprland")));
    assert!(hyprland(true, Some("Hyprland:wlroots")));
    assert!(hyprland(true, Some("hyprland")));
    // A signature left over, or a desktop name alone, is not enough.
    assert!(!hyprland(true, Some("KDE")));
    assert!(!hyprland(true, None));
    assert!(!hyprland(false, Some("Hyprland")));
}

/// Behind the app lock `window_focused` stays false, but a lock screen
/// that has the focus is no window to point at.
#[cfg(target_os = "linux")]
#[test]
fn a_focused_lock_screen_is_not_highlighted() {
    let ctx = egui::Context::default();
    let mut input = egui::RawInput::default();
    input.viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo {
            focused: Some(true),
            ..Default::default()
        },
    );
    ctx.run_ui(input, |_| {}).textures_delta.clear();
    let mut app = unlocked_app();
    let message = incoming(&mut app);
    app.window_hidden = false;
    app.lock_app();
    assert!(!app.window_focused);
    app.maybe_notify(CHAT, &message);
    app.request_attention_on(&ctx, false);
    assert!(!attention_requested(&ctx));
}

#[test]
fn reading_the_chat_asks_for_no_attention() {
    let ctx = egui::Context::default();
    let mut app = unlocked_app();
    let message = incoming(&mut app);
    app.window_hidden = false;
    app.window_focused = true;
    app.page = Page::Chats;
    app.open_chat = Some(CHAT.into());
    app.maybe_notify(CHAT, &message);
    app.request_attention_on(&ctx, false);
    assert!(!attention_requested(&ctx));
}

#[test]
fn notifications_while_locked_carry_no_chat_sender_text_or_picture() {
    let mut app = unlocked_app();
    let message = incoming(&mut app);
    app.chats[0].notification_sound = Some(crate::settings::NotificationSound::Alert);
    app.maybe_notify(CHAT, &message);
    let shown = app.notifications.shown.last().unwrap().clone();
    assert_eq!(shown.title, "Ada Lovelace");
    assert_eq!(shown.body, "the engine is ready");

    app.lock_app();
    app.maybe_notify(CHAT, &message);
    let shown = app.notifications.shown.last().unwrap();
    assert_eq!(shown.title, "WhatsappBro");
    assert_eq!(shown.body, "New message");
    assert_eq!(shown.picture, None);
    assert_eq!(
        shown.sound, app.settings.message_sound,
        "the chat's own sound would name it"
    );
}

#[test]
fn messages_do_not_notify_while_the_display_is_off() {
    let mut app = unlocked_app();
    let message = incoming(&mut app);
    app.power.set_conditions(fastframe_power::Conditions {
        display_off: true,
        ..Default::default()
    });

    app.maybe_notify(CHAT, &message);
    assert!(app.notifications.shown.is_empty());
    assert!(!app.wants_attention);

    app.power.set_conditions(Default::default());
    app.maybe_notify(CHAT, &message);
    assert_eq!(app.notifications.shown.len(), 1);
}

#[test]
fn notifications_without_content_say_only_new_message() {
    let mut app = unlocked_app();
    let message = incoming(&mut app);
    app.chats[0].notification_sound = Some(crate::settings::NotificationSound::Alert);
    app.settings.notification_content = false;
    app.maybe_notify(CHAT, &message);
    let shown = app.notifications.shown.last().unwrap().clone();
    assert_eq!(shown.title, "WhatsappBro");
    assert_eq!(shown.body, "New message");
    assert_eq!(shown.picture, None);
    assert_eq!(shown.sound, app.settings.message_sound);

    app.settings.notification_content = true;
    app.maybe_notify(CHAT, &message);
    let shown = app.notifications.shown.last().unwrap();
    assert_eq!(shown.title, "Ada Lovelace");
    assert_eq!(shown.body, "the engine is ready");
}

#[test]
fn limited_direct_chats_notify_once_until_the_chat_is_opened() {
    let mut app = unlocked_app();
    let message = incoming(&mut app);
    app.maybe_notify(CHAT, &message);
    app.maybe_notify(CHAT, &message);
    assert_eq!(app.notifications.shown.len(), 2, "off by default");

    app.account_mut().settings.limit_notifications = crate::settings::NotificationLimit::Direct;
    app.notifications.shown.clear();
    app.maybe_notify(CHAT, &message);
    app.maybe_notify(CHAT, &message);
    assert_eq!(app.notifications.shown.len(), 1);

    app.open_chat(CHAT.into());
    app.chats[0].unread = 1;
    app.maybe_notify(CHAT, &message);
    assert_eq!(app.notifications.shown.len(), 2, "opening reset the wait");
    app.maybe_notify(CHAT, &message);
    assert_eq!(app.notifications.shown.len(), 2);
}

#[test]
fn a_chat_read_on_another_device_notifies_again() {
    let mut app = unlocked_app();
    let message = incoming(&mut app);
    app.account_mut().settings.limit_notifications = crate::settings::NotificationLimit::Direct;
    app.maybe_notify(CHAT, &message);
    app.maybe_notify(CHAT, &message);
    assert_eq!(app.notifications.shown.len(), 1);

    // An update that leaves the chat unread keeps the wait.
    let still_unread = app.chats[0].clone();
    app.handle_chat_updated(still_unread, true);
    app.maybe_notify(CHAT, &message);
    assert_eq!(app.notifications.shown.len(), 1);

    // The phone reads the chat, and the sync drops its unread count to 0.
    let mut read = app.chats[0].clone();
    read.unread = 0;
    app.handle_chat_updated(read, true);
    app.chats[0].unread = 1;
    app.maybe_notify(CHAT, &message);
    assert_eq!(
        app.notifications.shown.len(),
        2,
        "reading elsewhere reset the wait"
    );
    app.maybe_notify(CHAT, &message);
    assert_eq!(app.notifications.shown.len(), 2);
}

#[test]
fn the_direct_and_group_limits_are_independent() {
    const GROUP: &str = "2@g.us";
    let mut app = unlocked_app();
    let direct = incoming(&mut app);
    let mut group_chat = Chat::new(GROUP.into(), "Engineers".into());
    group_chat.unread = 1;
    app.chats.push(group_chat);
    let group = Message {
        id: "m2".into(),
        chat: GROUP.into(),
        sender: CHAT.into(),
        ..direct.clone()
    };

    app.account_mut().settings.limit_notifications = crate::settings::NotificationLimit::Group;
    app.maybe_notify(CHAT, &direct);
    app.maybe_notify(CHAT, &direct);
    app.maybe_notify(GROUP, &group);
    app.maybe_notify(GROUP, &group);
    assert_eq!(
        app.notifications.shown.len(),
        3,
        "direct chats are unlimited, the group notified once"
    );

    app.account_mut().settings.limit_notifications = crate::settings::NotificationLimit::Direct;
    app.notifications.shown.clear();
    app.maybe_notify(GROUP, &group);
    app.maybe_notify(GROUP, &group);
    app.maybe_notify(CHAT, &direct);
    app.maybe_notify(CHAT, &direct);
    assert_eq!(app.notifications.shown.len(), 3);
}

#[test]
fn mentions_and_replies_to_us_bypass_the_group_limit() {
    const GROUP: &str = "2@g.us";
    let mut app = unlocked_app();
    app.me = Some("15550001111@s.whatsapp.net".into());
    let direct = incoming(&mut app);
    let mut group_chat = Chat::new(GROUP.into(), "Engineers".into());
    group_chat.unread = 1;
    app.chats.push(group_chat);
    let plain = Message {
        id: "m2".into(),
        chat: GROUP.into(),
        sender: CHAT.into(),
        ..direct
    };
    let mut mention = plain.clone();
    mention.mentions = vec![crate::model::MentionRef {
        user: "15550001111".into(),
        id: "15550001111@s.whatsapp.net".into(),
    }];
    let mut reply = plain.clone();
    reply.quoted = Some(crate::model::Quoted {
        labelled: None,
        chat: None,
        id: "earlier".into(),
        sender: "15550001111@s.whatsapp.net".into(),
        sender_name: None,
        summary: "earlier".into(),
        mentions: Vec::new(),
    });

    app.account_mut().settings.limit_notifications = crate::settings::NotificationLimit::Group;
    app.maybe_notify(GROUP, &mention);
    app.maybe_notify(GROUP, &mention);
    app.maybe_notify(GROUP, &reply);
    assert_eq!(app.notifications.shown.len(), 3, "addressed to us");

    // They neither start nor use the wait: the first plain message
    // still notifies, and the second does not.
    app.maybe_notify(GROUP, &plain);
    app.maybe_notify(GROUP, &plain);
    assert_eq!(app.notifications.shown.len(), 4);
    app.maybe_notify(GROUP, &mention);
    assert_eq!(app.notifications.shown.len(), 5, "still addressed to us");
}

#[test]
fn a_limited_chat_is_limited_while_the_app_is_locked_too() {
    let mut app = unlocked_app();
    let message = incoming(&mut app);
    app.account_mut().settings.limit_notifications = crate::settings::NotificationLimit::Direct;
    app.maybe_notify(CHAT, &message);
    app.lock_app();
    app.maybe_notify(CHAT, &message);
    assert_eq!(app.notifications.shown.len(), 1);
}

#[test]
fn messages_arriving_while_locked_stay_unread() {
    let ctx = egui::Context::default();
    let mut app = app_with(settings(Some(PASSWORD)));
    app.open_chat = Some(CHAT.into());
    app.window_focused = true;
    app.background_frame(&ctx);
    let mut chat = Chat::new(CHAT.into(), "Ada".into());
    chat.unread = 1;
    app.handle_chat_updated(chat, true);
    assert_eq!(app.chat(CHAT).unwrap().unread, 1);
}

#[test]
fn setting_changing_and_turning_off_the_password() {
    let ctx = egui::Context::default();
    let mut app = app_with(settings(None));
    // Changing needs a password to change.
    app.apply(Action::AppLockForm(Some(FormMode::Change)), &ctx);
    assert_eq!(app.app_lock.form, None);
    app.apply(Action::AppLockForm(Some(FormMode::Set)), &ctx);
    let form = app.app_lock.form.as_mut().unwrap();
    form.new = "first-password".into();
    form.confirm = "first-password".into();
    app.apply(Action::SubmitAppLockForm, &ctx);
    finish(&mut app, &ctx);
    assert_eq!(app.app_lock.form, None);
    let first = app.settings.app_lock_hash.clone().unwrap();
    assert!(crate::app_lock::verifies(&first, "first-password"));
    assert!(
        !app.app_lock.is_locked(),
        "setting a password does not lock"
    );

    // A second Set cannot replace it without the current password.
    app.apply(Action::AppLockForm(Some(FormMode::Set)), &ctx);
    assert_eq!(app.app_lock.form, None);

    let mut change = Form::new(FormMode::Change);
    change.current = "wrong".into();
    change.new = "second-password".into();
    change.confirm = "second-password".into();
    app.app_lock.form = Some(change.clone());
    app.apply(Action::SubmitAppLockForm, &ctx);
    finish(&mut app, &ctx);
    let form = app.app_lock.form.as_ref().unwrap();
    assert_eq!(form.error, Some(FormError::WrongCurrent));
    assert!(!form.busy);
    assert_eq!(app.settings.app_lock_hash.as_deref(), Some(first.as_str()));

    change.current = "first-password".into();
    app.app_lock.form = Some(change);
    app.apply(Action::SubmitAppLockForm, &ctx);
    finish(&mut app, &ctx);
    let second = app.settings.app_lock_hash.clone().unwrap();
    assert!(crate::app_lock::verifies(&second, "second-password"));

    // Turning off requires the password too.
    app.apply(Action::AppLockForm(Some(FormMode::TurnOff)), &ctx);
    app.app_lock.form.as_mut().unwrap().current = "first-password".into();
    app.apply(Action::SubmitAppLockForm, &ctx);
    finish(&mut app, &ctx);
    assert!(app.settings.app_lock_hash.is_some());
    app.app_lock.form.as_mut().unwrap().current = "second-password".into();
    app.apply(Action::SubmitAppLockForm, &ctx);
    finish(&mut app, &ctx);
    assert_eq!(app.settings.app_lock_hash, None);
    assert_eq!(app.app_lock.form, None);
}

#[test]
fn forgetting_the_password_unlocks_only_after_unlinking() {
    let ctx = egui::Context::default();
    let mut app = app_with(settings(Some(PASSWORD)));
    app.apply(Action::ForgotAppPassword(true), &ctx);
    assert_eq!(
        app.app_lock.forgetting,
        crate::app_lock::Forgetting::Confirming
    );
    app.apply(Action::UnlinkLockedApp, &ctx);
    assert_eq!(
        app.app_lock.forgetting,
        crate::app_lock::Forgetting::Unlinking
    );
    assert!(app.app_lock.is_locked(), "still locked until unlinked");
    app.handle_link(LinkStatus::LoggedOut, true);
    assert!(!app.app_lock.is_locked());
    assert_eq!(app.settings.app_lock_hash, None);
}

#[test]
fn the_lock_shortcut_needs_a_password() {
    let ctx = egui::Context::default();
    let press = |app: &mut App| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::L,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                }],
                ..Default::default()
            },
            |ui| crate::ui::keys::handle(app, ui.ctx()),
        );
        output.textures_delta.clear();
        std::mem::take(&mut app.actions)
    };
    let mut app = unlocked_app();
    let actions = press(&mut app);
    assert!(actions.contains(&Action::LockApp), "{actions:?}");
    assert!(!actions.contains(&Action::FocusComposer));
    let mut app = app_with(settings(None));
    assert!(!press(&mut app).contains(&Action::LockApp));
}

#[test]
fn hatch_bot_display_name_prefers_identity_over_contact_push_name() {
    let mut app = app_with(settings(None));
    let hatch_id = "1807055946647697@bot";
    app.contacts.insert(
        hatch_id.to_owned(),
        crate::model::Contact {
            id: hatch_id.to_owned(),
            full_name: None,
            first_name: None,
            push_name: Some("Meta AI".to_owned()),
        },
    );
    app.chats
        .push(crate::model::Chat::new(hatch_id.to_owned(), "alpha".to_owned()));

    // Persisted chat name wins over generic "~Meta AI" pushname even before ai_bots loads.
    let chat = app.chat(hatch_id).unwrap().clone();
    assert_eq!(app.chat_title(&chat), "alpha");
    assert_eq!(app.display_name(hatch_id), "alpha");

    // Freshly loaded ai_bots entry also wins.
    app.ai_bots.push(crate::model::AiBot {
        jid: hatch_id.to_owned(),
        name: "alpha".to_owned(),
        description: None,
        product: "Muse AI".to_owned(),
        persona_id: None,
        avatar_url: None,
        emoji: None,
        is_muse: true,
    });
    assert_eq!(app.chat_title(&chat), "alpha");
    assert_eq!(app.display_name(hatch_id), "alpha");
}

#[test]
fn status_events_update_state_and_count_unviewed_authors() {
    let mut app = app_with(settings(None));
    let now = crate::util::now();
    let make_status = |id: &str, author: &str, from_me: bool, viewed: bool| {
        crate::model::StatusItem {
            id: id.to_owned(),
            author: author.to_owned(),
            author_name: Some("Friend".to_owned()),
            from_me,
            timestamp: now - 30,
            content: crate::model::Content::Text {
                text: "Hi".to_owned(),
                preview: None,
            },
            background_argb: Some(0xFF1E6E4F),
            font: Some(0),
            thumbnail: None,
            viewed,
        }
    };

    // Two statuses from same author + one own status = 1 unviewed author.
    app.apply_backend_event(
        Event::Statuses(vec![
            make_status("s1", "111@s.whatsapp.net", false, false),
            make_status("s2", "111@s.whatsapp.net", false, false),
            make_status("s-me", "999@s.whatsapp.net", true, true),
        ]),
        true,
    );
    assert_eq!(app.statuses.len(), 3);
    assert_eq!(app.unviewed_status_authors(), 1);

    // Second author adds an unviewed status -> 2 unviewed authors.
    app.apply_backend_event(
        Event::StatusUpdated(make_status("s3", "222@s.whatsapp.net", false, false)),
        true,
    );
    assert_eq!(app.unviewed_status_authors(), 2);

    // Marking s3 viewed drops unviewed authors back to 1.
    app.apply_backend_event(
        Event::StatusUpdated(make_status("s3", "222@s.whatsapp.net", false, true)),
        true,
    );
    assert_eq!(app.unviewed_status_authors(), 1);

    // Removing s1 and s2 clears the first author -> 0 unviewed authors.
    app.apply_backend_event(Event::StatusRemoved("s1".to_owned()), true);
    app.apply_backend_event(Event::StatusRemoved("s2".to_owned()), true);
    assert_eq!(app.unviewed_status_authors(), 0);
}
