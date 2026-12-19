use std::collections::HashMap;

use crate::app::{App, Conversation, Presence};
use crate::backend::LinkStatus;
use crate::calls::{CallPhase, CallUpdate};
use crate::model::CallDirection;
use crate::model::{
    Chat, ChatMedia, Contact, Content, Delivery, Dialog, InfoPanel, InfoView, LinkPreview, Media,
    MediaTab, MentionRef, Message, Page, Quoted, Reaction,
};
use crate::settings::ThemeChoice;
use super::{
    DEMO_INVITE_LINK, DOROTHY, FAMILY, JONAS, ME, RTL_NUMBERS, RTL_SELF_CHAT, SAMPLES,
    contacts_by_id, demo_waveform, media, message, painted_avatar, sample_files, sample_map,
    sample_thumbnail, stock,
};
use super::samples::{
    animated_sticker_sample, app_lock_sample, bubbles_sample, call_bubbles_sample,
    call_entries, call_sample, carousel_sample, chat_search_sample, group_call_sample,
    history_date_sample, info_sample, interactive_actions_sample, interactive_list_sample,
    interactive_sample, labels_sample, media_album_sample, message_info_sample, message_menu,
    meta_ai_sample, motion_sample, phone_menu_sample, photos_sample, pin_sample, poll_sample,
    quote_sample, sample_qr, shared_pack_sample, short_chat_sample, starred_sample,
    sticker_sample, stock_frame, unlink, video_sample, wallpaper_image_sample,
};

pub fn apply_flags(app: &mut App, page: Option<&str>) {
    let Some(page) = page else {
        return;
    };
    for part in page.split(',').map(str::trim) {
        match part {
            "history-date" => history_date_sample(app),
            "chat" | "" => {}
            "blocked" | "blocked-contacts" | "block-confirm" => {
                app.blocklist.ids = Some(if part == "block-confirm" {
                    Default::default()
                } else {
                    [SAMPLES[0].id.into(), DOROTHY.into()].into()
                });
                if part == "blocked-contacts" {
                    app.dialog = Some(Dialog::BlockedContacts);
                }
                if part == "block-confirm" {
                    app.dialog = Some(Dialog::ConfirmBlock {
                        chat: SAMPLES[0].id.into(),
                        blocked: true,
                        from_list: false,
                    });
                }
            }
            "phone-menu" => phone_menu_sample(app),
            "short-chat" => short_chat_sample(app),
            "chat-menu" => app.open_chat_menu = Some(app.chats[0].id.clone()),
            "archive-failed" => {
                let (backend, events) = crate::backend::Backend::detached();
                app.backend = backend;
                app.page = Page::Chats;
                app.show_archived = false;
                app.show_starred = false;
                let chat = SAMPLES[0].id.to_owned();
                app.open_chat = Some(chat.clone());
                app.actions
                    .push(crate::model::Action::SetArchived(chat, true));
                app.background_frame(&egui::Context::default());
                app.backend.record_demo_commands();
                let _ = events.send(crate::backend::Event::ArchiveFailed {
                    archived: true,
                    failure: crate::backend::ArchiveFailure::Sync,
                });
            }
            "chat-header-menu" => app.open_header_menu = app.open_chat.clone(),
            "interactive-actions" => interactive_actions_sample(app),
            "interactive-list" => interactive_list_sample(app),
            "interactive-list-dialog" => {
                interactive_list_sample(app);
                app.dialog = Some(Dialog::InteractiveList {
                    chat: SAMPLES[0].id.into(),
                    message: "interactive-card".into(),
                    button: 0,
                });
            }
            "carousel" => carousel_sample(app, 3),
            "carousel-pair" => carousel_sample(app, 2),
            // A carousel card's picture in the viewer, among the chat's album.
            "carousel-viewer" => {
                carousel_sample(app, 3);
                let chat = SAMPLES[0].id.to_owned();
                let card = app.conversations[&chat].messages[0].clone();
                app.viewer_media = crate::model::MediaItem::of_message(&card);
                app.viewer_media_chat = Some(chat.clone());
                let path = app.viewer_media.get(1).and_then(|item| item.path.clone());
                app.image_preview = Some(
                    crate::image_preview::PreviewState::new(path, chat, card.id).with_card(Some(1)),
                );
            }
            "poll-empty" => poll_sample(app, false, false),
            "poll-voted" => poll_sample(app, true, false),
            "poll-results" => poll_sample(app, true, true),
            "photos" => photos_sample(app),
            "bubbles" => bubbles_sample(app),
            "drafts" => {
                // Unsent text in two chats besides the open one, whose
                // draft is in the composer.
                app.drafts
                    .insert(SAMPLES[3].id.into(), "Bring the spare HDMI adapter".into());
                app.drafts.insert(
                    SAMPLES[2].id.into(),
                    "Sounds good, see you at\nthe station".into(),
                );
                app.composer = "Still typing this one".into();
            }
            "motion" => motion_sample(app, false),
            "motion-playing" => motion_sample(app, true),
            "motion-preview" => {
                motion_sample(app, false);
                app.actions.push(crate::model::Action::PreviewImage {
                    path: app.dirs.media_cache_dir().join(stock::LAUNCH.name),
                    chat: SAMPLES[0].id.into(),
                    message: "demo-motion".into(),
                    card: None,
                });
            }
            // The motion photo's clip playing over the photo in the viewer.
            "motion-viewer" => {
                motion_sample(app, false);
                app.actions.push(crate::model::Action::ExpandVideo {
                    message: "demo-motion".into(),
                    path: app.dirs.media_cache_dir().join("demo-video.mp4"),
                });
            }
            "video" => video_sample(app, None),
            "video-playing" => video_sample(app, Some("demo-video")),
            "video-expanded" => {
                video_sample(app, None);
                app.actions.push(crate::model::Action::ExpandVideo {
                    message: "demo-video".into(),
                    path: app.dirs.media_cache_dir().join("demo-video.mp4"),
                });
            }
            "media-album" => media_album_sample(app, true),
            "media-album-replies" => {
                app.settings.theme = ThemeChoice::Dark;
                media_album_sample(app, true);
                let messages = &mut app.conversations.get_mut(SAMPLES[0].id).unwrap().messages;
                for message in messages {
                    message.quoted = Some(crate::model::Quoted {
                        labelled: Some(false),
                        id: "synthetic-quoted-message".into(),
                        sender: SAMPLES[0].id.into(),
                        sender_name: Some("Alex".into()),
                        summary: "A reference for the album".into(),
                        mentions: Vec::new(),
                        chat: None,
                    });
                }
            }
            "media-album-failed" => {
                media_album_sample(app, true);
                let messages = &mut app.conversations.get_mut(SAMPLES[0].id).unwrap().messages;
                for message in &mut *messages {
                    message.from_me = true;
                    message.status = Delivery::Sent;
                }
                messages[1].status = Delivery::Failed;
            }
            "media-album-partial" => {
                media_album_sample(app, true);
                let (saved, _) = sample_files(app);
                let messages = &mut app.conversations.get_mut(SAMPLES[0].id).unwrap().messages;
                messages[3].content.media_at_mut(None).unwrap().path = Some(saved);
                messages[2].quoted = Some(crate::model::Quoted {
                    labelled: None,
                    id: "synthetic-quoted-message".into(),
                    sender: SAMPLES[0].id.into(),
                    sender_name: Some("Alex".into()),
                    summary: "A reference for the album".into(),
                    mentions: Vec::new(),
                    chat: None,
                });
            }
            "media-album-oversized" => {
                media_album_sample(app, true);
                let chat = SAMPLES[0].id;
                let messages = &mut app.conversations.get_mut(chat).unwrap().messages;
                messages[1].content.media_at_mut(None).unwrap().size =
                    crate::model::ATTACHMENT_DOWNLOAD_LIMIT + 1;
                let downloads: Vec<_> = messages
                    .iter()
                    .map(|message| crate::model::Action::Download {
                        // As automatic downloads would: the page shows the
                        // limit's failure on the oversized member.
                        manual: false,
                        card: None,
                        chat: chat.into(),
                        message: message.id.clone(),
                    })
                    .collect();
                app.actions.extend(downloads);
            }
            "media-album-midnight" => {
                media_album_sample(app, true);
                let midnight = crate::util::day_key(crate::util::now())
                    .and_then(crate::util::day_bounds)
                    .unwrap()
                    .0;
                for (message, offset) in app
                    .conversations
                    .get_mut(SAMPLES[0].id)
                    .unwrap()
                    .messages
                    .iter_mut()
                    .zip([-2, -1, 1, 2])
                {
                    message.timestamp = midnight + offset;
                }
            }
            "media-album-before" => media_album_sample(app, false),
            "shared-contact" => {
                let chat = SAMPLES[0].id;
                let now = crate::util::now();
                app.conversations
                    .entry(chat.into())
                    .or_default()
                    .messages
                    .push(message(
                        chat,
                        "shared-contact",
                        false,
                        now,
                        Content::Contact {
                            display_name: "Contact from sender".into(),
                            vcard: "BEGIN:VCARD\nVERSION:3.0\nFN:Jordan Rivera\nTEL;TYPE=CELL;waid=15550002222:+1 555-000-2222\nEND:VCARD".into(),
                        },
                    ));
                app.open_chat = Some(chat.into());
            }
            "note-playing" => video_sample(app, Some("demo-note")),
            "interactive" | "interactive-media" => {
                interactive_sample(app, part == "interactive-media")
            }
            "empty" => app.open_chat = None,
            "channel" => {
                let id = "fixture@newsletter";
                let mut chat = Chat::new(id.into(), "Demo announcements".into());
                chat.last_activity = crate::util::now();
                app.chats.insert(0, chat);
                app.conversations.entry(id.into()).or_default().messages = vec![message(
                    id,
                    "channel-fixture",
                    false,
                    crate::util::now(),
                    Content::text("A synthetic announcement from a read-only channel."),
                )];
                app.open_chat = Some(id.into());
            }
            "meta-ai" => meta_ai_sample(app),
            "locked" => {
                app.chats[0].locked = true;
                app.open_chat = None;
            }
            "locked-prompt" => {
                app.chats[0].locked = true;
                app.settings.set_chat_lock_code(Some("demo-code"));
                app.dialog = Some(crate::model::Dialog::UnlockLockedChats);
                app.open_chat = None;
            }
            "locked-setup" => app.dialog = Some(crate::model::Dialog::UnlockLockedChats),
            // The app lock's screen, over the sample chats it hides.
            "app-lock" => app_lock_sample(app),
            "app-lock-wrong" => {
                app_lock_sample(app);
                // Enough wrong tries for an eight-second wait.
                for _ in 0..6 {
                    app.app_lock.unlocked(false);
                }
            }
            "app-lock-forgot" => {
                app_lock_sample(app);
                app.app_lock.forgetting = crate::app_lock::Forgetting::Confirming;
            }
            // Settings with a password set and the form to change it open.
            "app-lock-settings" => {
                app.settings.app_lock_hash = Some(crate::app_lock::verifier("demo-password"));
                app.page = Page::Settings;
                app.settings_search = "app lock".into();
                app.app_lock.form = Some(crate::app_lock::Form::new(
                    crate::app_lock::FormMode::Change,
                ));
            }
            "app-lock-setup" => {
                app.page = Page::Settings;
                app.settings_search = "app lock".into();
                let mut form = crate::app_lock::Form::new(crate::app_lock::FormMode::Set);
                form.new = "short".into();
                form.error = Some(crate::app_lock::FormError::TooShort);
                app.app_lock.form = Some(form);
            }
            "new-chat" => app.dialog = Some(crate::model::Dialog::NewChat),
            // New group: two people picked and a third being looked for,
            // then the group being named.
            "new-group" | "new-group-name" | "new-group-creating" => {
                app.dialog = Some(crate::model::Dialog::NewChat);
                // Opened from the chat list, with no chat behind the dialog.
                app.open_chat = None;
                let mut draft = crate::new_group::Draft {
                    members: vec![SAMPLES[0].id.to_owned(), SAMPLES[3].id.to_owned()],
                    ..Default::default()
                };
                if part == "new-group" {
                    app.new_chat_search = "gr".into();
                } else {
                    draft.stage = crate::new_group::Stage::Naming;
                    draft.name = "Weekend in Lisbon".into();
                    draft.creating = part == "new-group-creating";
                }
                app.new_group = Some(draft);
            }
            "unnamed-group" => {
                app.typing.clear();
                let mut ids = Vec::new();
                for (index, name) in [
                    "Andrea North",
                    "Andrea South",
                    "Andrea West",
                    "Giacomo East",
                ]
                .iter()
                .enumerate()
                {
                    let id = format!("1555000000{index}@s.whatsapp.net");
                    app.contacts.insert(
                        id.clone(),
                        Contact {
                            id: id.clone(),
                            full_name: Some((*name).to_owned()),
                            first_name: None,
                            push_name: None,
                        },
                    );
                    ids.push(id);
                }
                ids.push(ME.to_owned());
                if let Some(chat) = app.chats.iter_mut().find(|chat| chat.is_group()) {
                    chat.name = "Group".to_owned();
                    chat.group_subject_known = false;
                    chat.participants = ids;
                    app.open_chat = Some(chat.id.clone());
                }
            }
            "locked-open" => {
                app.chats[0].locked = true;
                app.settings.set_chat_lock_code(Some("demo-code"));
                app.open_chat = None;
                app.actions
                    .push(crate::model::Action::UnlockLockedFolder("demo-code".into()));
                app.actions
                    .push(crate::model::Action::OpenChat(app.chats[0].id.clone()));
            }
            "keyring" => {
                unlink(app);
                app.link = LinkStatus::Failed("The archive is encrypted but its OS keyring key is missing. Restore the original keyring; the archive has not been changed".into());
            }
            "receipts-off" => {
                app.account_receipts_off = true;
            }
            "receipts-played" => {
                let conversation = app.conversations.get_mut(SAMPLES[0].id).unwrap();
                let message = conversation
                    .messages
                    .iter_mut()
                    .find(|message| {
                        message.from_me && matches!(message.content, Content::Audio { .. })
                    })
                    .unwrap();
                message.status = crate::model::Delivery::Played;
            }
            "message-info" => message_info_sample(app, true),
            "message-info-unknown" => message_info_sample(app, false),
            "message-info-partial" => {
                message_info_sample(app, true);
                // One reader, from receipts kept before the audience was.
                if let Some(receipts) = &mut app.message_receipts {
                    receipts.recipients.truncate(1);
                    receipts.recipients[0].expected = false;
                }
            }
            "message-info-direct" => {
                let chat = SAMPLES[0].id;
                let c = app.conversations.get_mut(chat).unwrap();
                let message = c
                    .messages
                    .iter_mut()
                    .rev()
                    .find(|m| m.from_me && matches!(m.content, Content::Text { .. }))
                    .unwrap();
                message.status = crate::model::Delivery::Read;
                message.delivered_at = Some(message.timestamp + 4);
                message.read_at = Some(message.timestamp + 3 * 60);
                app.dialog = Some(Dialog::MessageInfo {
                    chat: chat.into(),
                    message: message.id.clone(),
                });
            }
            "disappearing" => {
                let chat = app
                    .chats
                    .iter_mut()
                    .find(|chat| chat.id == SAMPLES[1].id)
                    .unwrap();
                chat.ephemeral_expiration = Some(86_400);
                app.open_chat = Some(chat.id.clone());
                app.typing.clear();
                app.scroll_to_bottom = true;
            }
            "disappearing-direct" => {
                // A one-to-one chat with its own duration, so the timer shows
                // in the contact details as well as the group's.
                let chat = app
                    .chats
                    .iter_mut()
                    .find(|chat| chat.id == SAMPLES[0].id)
                    .unwrap();
                chat.ephemeral_expiration = Some(604_800);
                app.open_chat = Some(chat.id.clone());
                app.typing.clear();
                app.scroll_to_bottom = true;
            }
            "disappearing-off" => {
                // A chat whose timer the phone turned off: the details say so
                // rather than staying quiet about it.
                let chat = app
                    .chats
                    .iter_mut()
                    .find(|chat| chat.id == SAMPLES[2].id)
                    .unwrap();
                chat.ephemeral_expiration = Some(0);
                app.open_chat = Some(chat.id.clone());
                app.typing.clear();
                app.scroll_to_bottom = true;
            }
            "disappearing-notice" => {
                // A chat showing the in-conversation notice a timer change
                // leaves, as the phone files it: a centred system row.
                let chat = SAMPLES[0].id.to_owned();
                let now = crate::util::now();
                if let Some(conversation) = app.conversations.get_mut(&chat) {
                    conversation.messages.push(message(
                        &chat,
                        "whatsappbro-timer-demo",
                        false,
                        now - 30,
                        Content::DisappearingTimer { seconds: 604_800 },
                    ));
                }
                app.open_chat = Some(chat);
                app.typing.clear();
                app.scroll_to_bottom = true;
            }
            "disappearing-notice-group" => {
                // The same notice in a group: the chip names the member who
                // changed the timer, not the group.
                let chat = SAMPLES[1].id.to_owned();
                let now = crate::util::now();
                if let Some(conversation) = app.conversations.get_mut(&chat) {
                    // Messages by the same member on either side of a system
                    // notice must still start separate sender/bubble runs.
                    for (id, timestamp, content) in [
                        (
                            "timer-before",
                            now - 31,
                            Content::text("Let's keep new messages for a day."),
                        ),
                        (
                            "whatsappbro-timer-demo-group",
                            now - 30,
                            Content::DisappearingTimer { seconds: 86_400 },
                        ),
                        (
                            "timer-after",
                            now - 29,
                            Content::text("The timer is set. See you tonight!"),
                        ),
                    ] {
                        let mut row = message(&chat, id, false, timestamp, content);
                        row.sender = "491702222222@s.whatsapp.net".to_owned();
                        row.sender_name = Some("Mira".to_owned());
                        conversation.messages.push(row);
                    }
                }
                app.open_chat = Some(chat);
                app.typing.clear();
                app.scroll_to_bottom = true;
            }
            "arabic-reply" => {
                let chat = SAMPLES[0].id;
                let now = crate::util::now();
                let original = message(
                    chat,
                    "arabic-original",
                    false,
                    now - 120,
                    Content::text("مساء الخير"),
                );
                let mut messages = vec![original];
                for (id, own) in [("arabic-incoming", false), ("arabic-outgoing", true)] {
                    let mut reply =
                        message(chat, id, own, now - 60, Content::text("Reply preview test"));
                    reply.quoted = Some(Quoted {
                        labelled: None,
                        chat: None,
                        id: "arabic-original".into(),
                        sender: chat.into(),
                        sender_name: Some("Demo contact".into()),
                        summary: "مساء الخير".into(),
                        mentions: Vec::new(),
                    });
                    messages.push(reply);
                }
                app.conversations.get_mut(chat).unwrap().messages = messages;
                app.open_chat = Some(chat.into());
                app.reply_to = Some("arabic-original".into());
                app.typing.clear();
                app.scroll_to_bottom = true;
            }
            "rtl" => {
                let id = SAMPLES[1].id;
                let now = crate::util::now();
                let messages = vec![
                    message(
                        id,
                        "rtl-hebrew",
                        false,
                        now - 120,
                        Content::text("הכלב הגדול קפץ 🐕"),
                    ),
                    message(
                        id,
                        "rtl-arabic",
                        false,
                        now - 60,
                        Content::text("مرحبا بالعالم الجميل 🌍"),
                    ),
                    {
                        let mut reply =
                            message(id, "rtl-reply", true, now, Content::text("שלום עולם"));
                        reply.quoted = Some(Quoted {
                            labelled: None,
                            chat: None,
                            id: "rtl-hebrew".into(),
                            sender: SAMPLES[0].id.into(),
                            sender_name: Some("שלום עולם".into()),
                            summary: "הכלב הגדול קפץ 🐕".into(),
                            mentions: Vec::new(),
                        });
                        reply
                    },
                    // Numbers keep their left-to-right order inside
                    // right-to-left text, and alone (#184).
                    message(id, "rtl-numbers", false, now, Content::text(RTL_NUMBERS)),
                    message(id, "rtl-digits", true, now, Content::text("٤٥")),
                    {
                        let text = Content::text("עולה 3.14 ש״ח");
                        let mut reply = message(id, "rtl-digits-reply", false, now, text);
                        reply.quoted = Some(Quoted {
                            labelled: None,
                            chat: None,
                            id: "rtl-digits".into(),
                            sender: ME.into(),
                            sender_name: None,
                            summary: "٤٥".into(),
                            mentions: Vec::new(),
                        });
                        reply
                    },
                ];
                if let Some(chat) = app.chats.iter_mut().find(|chat| chat.id == id) {
                    chat.name = "שלום יזמות ונדל\"ן".into();
                    if let Some(last) = &mut chat.last {
                        last.summary = "٤٥".into();
                    }
                }
                app.conversations.get_mut(id).expect("demo group").messages = messages;
                app.composer = "١٢:٣٠".into();
                app.open_chat = Some(id.into());
                app.typing.clear();
                app.scroll_to_bottom = true;
            }
            "rtl-self" => {
                let now = crate::util::now();
                let count = RTL_SELF_CHAT.len() as i64;
                let messages: Vec<Message> = RTL_SELF_CHAT
                    .iter()
                    .enumerate()
                    .map(|(index, text)| {
                        let timestamp = now - (count - index as i64) * 60 * 5;
                        let id = format!("rtl-self-{index}");
                        message(ME, &id, true, timestamp, Content::text(*text))
                    })
                    .collect();
                let mut chat = Chat::new(ME.into(), "You".into());
                chat.last_activity = now;
                chat.last = messages.last().map(|last| crate::model::LastMessage {
                    labelled: last.content.labelled(),
                    from_me: true,
                    sender: last.sender.clone(),
                    sender_name: None,
                    summary: last.summary(),
                    full: last.content.full_summary(),
                    status: last.status,
                });
                app.chats.insert(0, chat);
                app.conversations.insert(
                    ME.into(),
                    Conversation {
                        messages,
                        complete: true,
                        requested: true,
                        phone_exhausted: true,
                        ..Default::default()
                    },
                );
                app.open_chat = Some(ME.into());
                // A draft that wraps and ends in Latin, where the caret has
                // to stay beside the last letter typed.
                app.composer =
                    "נדבר מחר ב-10:00 על ה-release החדש, אני אשלח לך את ה-link לפגישה ברגע שנסיים את ה-code review"
                        .into();
                app.typing.clear();
                app.scroll_to_bottom = true;
            }
            "settings" => app.page = Page::Settings,
            choice if choice.starts_with("settings-search=") => {
                app.page = Page::Settings;
                app.settings_search = choice["settings-search=".len()..].to_owned();
            }
            "wallpaper" => app.page = Page::Wallpaper,
            // The call surface itself: the incoming call waiting to be answered, and a call that
            // has been up for a few minutes.
            "call" => call_sample(app, true, false),
            "call-active" => call_sample(app, false, false),
            // The other states of a call: dialing, muted with the device
            // pickers open and a headset gone, its farewell, and the strip a
            // call keeps while the reader is in a chat.
            "call-outgoing" => {
                call_sample(app, false, false);
                if let Some(call) = app.call.as_mut() {
                    call.phase = CallPhase::Ringing;
                    call.started = None;
                }
            }
            // A call whose button was just pressed: on screen at once, before
            // its offer has gone out.
            "call-connecting" => {
                call_sample(app, false, false);
                if let Some(call) = app.call.as_mut() {
                    call.phase = CallPhase::Placing;
                    call.started = None;
                }
            }
            // A call that could not be placed, saying so before it goes.
            "call-failed" => {
                call_sample(app, false, false);
                if let Some(call) = app.call.as_mut() {
                    call.phase = CallPhase::Failed;
                    call.started = None;
                    call.outcome = Some(crate::calls::CallOutcome::Failed);
                }
            }
            "call-devices" => {
                call_sample(app, false, false);
                app.call_devices = crate::calls::DeviceList {
                    microphones: vec![crate::calls::AudioDevice {
                        id: "studio-mic".into(),
                        label: "Studio Microphone".into(),
                    }],
                    speakers: vec![crate::calls::AudioDevice {
                        id: "desk-speakers".into(),
                        label: "Desk Speakers".into(),
                    }],
                    cameras: vec![crate::calls::CameraDevice {
                        id: "0".into(),
                        label: "Integrated Camera".into(),
                    }],
                };
                app.call_devices_open = true;
                if let Some(call) = app.call.as_mut() {
                    call.muted = true;
                    call.speaker = Some("desk-speakers".into());
                    call.lost_devices = vec![crate::calls::LostDevice {
                        kind: crate::calls::DeviceKind::Microphone,
                        name: "Wireless Headset".into(),
                    }];
                }
            }
            "call-ended" => {
                call_sample(app, false, false);
                if let Some(call) = app.call.as_mut() {
                    call.phase = CallPhase::Ended;
                    call.outcome = Some(crate::calls::CallOutcome::Answered);
                }
            }
            // A group's call: ringing with who started it and who is on it, and
            // up with a tile for each member, one of them only asked to it.
            "call-group" => group_call_sample(app, true, false),
            "call-group-active" => group_call_sample(app, false, false),
            // A group's video call: three members' cameras on, Tom's off, and
            // ours in the corner.
            "call-group-video" => group_call_sample(app, false, true),
            // A call we started in the group: nobody has joined yet, so
            // everyone on it reads Invited while it rings.
            "call-group-calling" => {
                group_call_sample(app, false, false);
                if let Some(call) = app.call.as_mut() {
                    call.direction = crate::model::CallDirection::Outgoing;
                    call.phase = CallPhase::Dialing;
                    call.started = None;
                    if let Some(group) = call.group.as_mut() {
                        group.caller = None;
                        for person in &mut group.participants {
                            person.joined = false;
                        }
                    }
                }
            }
            // While group calls are off (`calls::GROUP_CALLS_ENABLED`), a group
            // call to us does not take the screen: the window says who is
            // calling the group and to answer on the phone.
            "call-group-on-phone" => {
                group_call_sample(app, true, false);
                if let Some(update) = app.call.take() {
                    app.call_account = None;
                    app.handle_phone_only_call(update);
                }
            }
            // The same call with our microphone muted: our own tile says so.
            "call-group-muted" => {
                group_call_sample(app, false, false);
                if let Some(call) = app.call.as_mut() {
                    call.muted = true;
                }
            }
            // A call link from a message, while the call service lets us in.
            "call-link" => {
                call_sample(app, false, false);
                if let Some(call) = app.call.as_mut() {
                    call.chat = String::new();
                    call.phase = CallPhase::Connecting;
                    call.started = None;
                    call.group = Some(crate::calls::GroupCall {
                        link: true,
                        ..crate::calls::GroupCall::default()
                    });
                }
            }
            "call-strip" => {
                call_sample(app, false, false);
                app.call_surface_hidden = true;
            }
            "call-entries" => {
                // Calls among the open chat's messages, as WhatsApp files them.
                let open = app.open_chat.clone().unwrap_or_default();
                let entries: Vec<Message> = call_entries(crate::util::now())
                    .into_iter()
                    .filter(|entry| entry.chat == open)
                    .collect();
                if let Some(conversation) = app.conversations.get_mut(&open) {
                    conversation.messages.extend(entries);
                    conversation
                        .messages
                        .sort_by_key(|message| message.timestamp);
                }
                app.scroll_to_bottom = true;
            }
            // Every kind of call entry in a group: answered with a length,
            // unanswered, missed and declined, voice and video, ours and
            // members' (whose names head their bubbles).
            "call-bubbles" => call_bubbles_sample(app),
            // The Calls tab: with no chat open, its start pane; with the
            // chat that was open, that chat beside the history; with a row
            // picked, that row's chat at the call.
            // The Missed chip picked, and with no missed call to show.
            "calls" | "calls-chat" | "calls-info" | "new-call" | "calls-missed"
            | "calls-missed-none" | "calls-link" => {
                app.page = Page::Calls;
                if part != "calls-chat" {
                    app.open_chat = None;
                }
                let mut log = call_entries(crate::util::now());
                if part == "calls-link" {
                    // A video call joined through a link half an hour ago,
                    // which no chat holds.
                    log.push(message(
                        crate::model::CALL_LINK_CHAT,
                        &format!("{}link-1", crate::model::CALL_ENTRY_PREFIX),
                        true,
                        crate::util::now() - 30,
                        Content::Call {
                            video: true,
                            status: crate::model::CallStatus::Answered,
                            duration: 1_260,
                            group: true,
                            participants: Some(5),
                        },
                    ));
                }
                if part.starts_with("calls-missed") {
                    app.call_filter = crate::model::CallFilter::Missed;
                }
                if part == "calls-missed-none" {
                    log.retain(|message| {
                        !crate::ui::calls::Entry::of(message).is_some_and(|entry| entry.missed())
                    });
                }
                log.sort_by_key(|message| std::cmp::Reverse(message.timestamp));
                if part == "calls-info" {
                    // The newest row, Ada's two missed calls, picked: her
                    // chat opens at the call, filed among its messages.
                    let (chat, id) = (log[0].chat.clone(), log[0].id.clone());
                    if let Some(conversation) = app.conversations.get_mut(&chat) {
                        conversation
                            .messages
                            .extend(log.iter().filter(|entry| entry.chat == chat).cloned());
                        conversation
                            .messages
                            .sort_by_key(|message| message.timestamp);
                    }
                    app.actions
                        .push(crate::model::Action::PickCall { chat, message: id });
                }
                app.new_call = part == "new-call";
                app.call_log = log;
                app.call_log_loaded = true;
            }
            "call-video" => call_sample(app, false, true),
            "call-video-incoming" => call_sample(app, true, true),
            "call-video-off" => {
                call_sample(app, false, true);
                if let Some(call) = app.call.as_mut() {
                    call.remote_video = false;
                    call.camera_on = false;
                }
                app.call_remote_frame = None;
                app.call_local_frame = None;
            }
            "wallpaper-image" => wallpaper_image_sample(app),
            "omarchy" | "omarchy-light" => {
                let mut themes: Vec<_> = crate::theme::presets().collect();
                let filename = if part == "omarchy-light" {
                    "Catppuccin Latte.json"
                } else {
                    "Catppuccin.json"
                };
                let mut system = themes
                    .iter()
                    .find(|t| t.filename == filename)
                    .unwrap()
                    .clone();
                system.filename = "omarchy.json".into();
                app.settings.theme = crate::settings::ThemeChoice::System;
                app.settings.custom_theme = None;
                app.settings.system_theme_cache = Some(system.clone());
                themes.push(system);
                app.custom_themes = crate::theme::Catalog::preview(themes, true);
            }
            choice if choice.starts_with("theme=") => {
                let themes: Vec<_> = crate::theme::presets().collect();
                if let Some(theme) = themes
                    .iter()
                    .find(|theme| Some(theme.filename.as_str()) == choice.strip_prefix("theme="))
                {
                    app.settings.custom_theme = Some(theme.filename.clone());
                    app.settings.custom_theme_cache = Some(theme.clone());
                }
                app.custom_themes = crate::theme::Catalog::preview(themes, false);
            }
            "themes" => {
                use crate::theme::{Catalog, CustomTheme};
                let mut palette = crate::theme::Palette::dark();
                palette.accent = egui::Color32::from_rgb(137, 180, 250);
                palette.bubble_out = egui::Color32::from_rgb(41, 57, 84);
                let theme = CustomTheme {
                    filename: "Moonlight 🌙.json".into(),
                    palette,
                };
                let mut themes: Vec<_> = crate::theme::presets().collect();
                themes.push(theme.clone());
                app.custom_themes = Catalog::preview(themes, false);
                app.settings.custom_theme = Some(theme.filename.clone());
                app.settings.custom_theme_cache = Some(theme);
                app.page = Page::Settings;
            }
            "update" | "update-downloading" | "update-ready" | "update-failed"
            | "update-managed" => {
                use crate::updates::{DownloadState, Installation, Kind, Prepared};
                app.update = Some(crate::updates::Release {
                    version: "99.0.0".to_owned(),
                    url: "https://github.com/Yuu5758/whatsappbro/releases/latest".to_owned(),
                    published_at: None,
                });
                app.show_update = true;
                let installation = Installation {
                    executable: "/demo/whatsappbro".into(),
                    kind: Kind::Portable,
                };
                app.update_support = Some(Ok(installation.clone()));
                app.update_download = match part {
                    "update-downloading" => DownloadState::Downloading {
                        received: 8_000_000,
                        total: 20_000_000,
                    },
                    "update-ready" => {
                        DownloadState::Ready(Box::new(Prepared::sample(installation, "99.0.0")))
                    }
                    "update-failed" => DownloadState::Failed(
                        "The download could not be verified. Try downloading it again.".into(),
                    ),
                    _ => DownloadState::Idle,
                };
                if part == "update-managed" {
                    app.update_support = Some(Err(
                        "Update this installation through your package manager or software center."
                            .into(),
                    ));
                }
            }
            "poll" => {
                app.open_chat = Some(SAMPLES[1].id.into());
                app.scroll_to_bottom = true;
                app.typing.clear();
            }
            "poll-create" => {
                app.dialog = app.open_chat.clone().map(Dialog::CreatePoll);
                app.poll_draft = crate::model::PollDraft {
                    question: "Pizza after the talks? 🍕".into(),
                    options: vec!["Yes".into(), "Only if it’s Neapolitan".into(), "No".into()],
                    multiple: false,
                };
            }
            // The location dialog, with a spot pasted in.
            "location" => {
                app.dialog = app.open_chat.clone().map(Dialog::SendLocation);
                app.location_draft = "-23.5505, -46.6333".into();
            }
            "shortcuts" => app.dialog = Some(Dialog::Shortcuts),
            "about" => app.dialog = Some(Dialog::About),
            "failed" => {
                // The newest outgoing message in the open chat failed to send.
                if let Some(message) = app
                    .open_chat
                    .clone()
                    .and_then(|chat| app.conversations.get_mut(&chat))
                    .and_then(|conversation| {
                        conversation
                            .messages
                            .iter_mut()
                            .rev()
                            .find(|message| message.from_me)
                    })
                {
                    message.status = crate::model::Delivery::Failed;
                }
            }
            "info" | "info-media" | "info-docs" | "info-links" => {
                let view = match part {
                    "info-media" => InfoView::Media(MediaTab::Media),
                    "info-docs" => InfoView::Media(MediaTab::Docs),
                    "info-links" => InfoView::Media(MediaTab::Links),
                    _ => InfoView::Overview,
                };
                if let Some(chat) = app.open_chat.clone() {
                    info_sample(app, &chat, view);
                }
            }
            "group-admin"
            | "group-admin-menu"
            | "group-permissions"
            | "group-add-members"
            | "group-reset-link"
            | "group-remove-member" => {
                // Family, which we run: its invite link, its permissions, a
                // member's menu, and the dialogs its actions open.
                let group = FAMILY;
                app.open_chat = Some(group.to_owned());
                let view = if part == "group-permissions" {
                    InfoView::Permissions
                } else {
                    InfoView::Overview
                };
                info_sample(app, group, view);
                app.info_invite = Some((
                    group.to_owned(),
                    crate::group_admin::LinkState::Known(
                        crate::group_admin::InviteLink::new(DEMO_INVITE_LINK.to_owned())
                            .expect("a WhatsApp link"),
                    ),
                ));
                match part {
                    "group-admin-menu" => app.open_member_menu = Some(JONAS.to_owned()),
                    "group-add-members" => {
                        let existing = app
                            .chat(group)
                            .map(|chat| chat.participants.clone())
                            .unwrap_or_default();
                        let mut draft = crate::new_group::Draft::adding(group.to_owned(), existing);
                        draft.toggle(DOROTHY);
                        app.new_group = Some(draft);
                        app.dialog = Some(Dialog::AddGroupMembers(group.to_owned()));
                    }
                    "group-reset-link" => {
                        app.dialog = Some(Dialog::ConfirmResetInviteLink(group.to_owned()))
                    }
                    "group-remove-member" => {
                        app.dialog = Some(Dialog::ConfirmRemoveMember {
                            chat: group.to_owned(),
                            member: JONAS.to_owned(),
                        })
                    }
                    _ => {}
                }
            }
            _ => super::flags_extra::apply_more_flag(app, part),
        }
    }
}
