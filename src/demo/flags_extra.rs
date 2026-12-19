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
    DEMO_INVITE_LINK, DOROTHY, FAMILY, JONAS, ME, SAMPLES, contacts_by_id, demo_waveform, media,
    message, painted_avatar, sample_files, sample_map, sample_thumbnail, stock,
};
use super::apply_flags;
use super::samples::{
    animated_sticker_sample, app_lock_sample, bubbles_sample, call_bubbles_sample,
    call_sample, carousel_sample, chat_search_sample, group_call_sample, history_date_sample,
    info_sample, interactive_actions_sample, interactive_list_sample, interactive_sample,
    labels_sample, media_album_sample, message_info_sample, message_menu, meta_ai_sample,
    motion_sample, phone_menu_sample, photos_sample, pin_sample, poll_sample, quote_sample,
    sample_qr, shared_pack_sample, short_chat_sample, starred_sample, sticker_sample,
    stock_frame, unlink, video_sample, wallpaper_image_sample,
};

pub(super) fn apply_more_flag(app: &mut App, part: &str) {
    match part {
            "group-info"
            | "group-info-rename"
            | "group-info-locked"
            | "group-info-saving"
            | "disappearing-readonly-group" => {
                // A group whose name and photo we may change, the same with its
                // name being typed or its change on the way, and one locked for us.
                let group = if matches!(part, "group-info-locked" | "disappearing-readonly-group") {
                    "120363011122233344@g.us"
                } else {
                    SAMPLES[1].id
                };
                if part == "disappearing-readonly-group"
                    && let Some(chat) = app.chats.iter_mut().find(|chat| chat.id == group)
                {
                    chat.ephemeral_expiration = Some(86_400);
                }
                app.open_chat = Some(group.to_owned());
                info_sample(app, group, InfoView::Overview);
                if part == "group-info-rename" {
                    app.group_name_edit = Some("Rust Berlin 🦀".to_owned());
                }
                if part == "group-info-saving" {
                    app.group_saving.insert(group.to_owned());
                }
            }
            "disappearing-timer-menu" | "disappearing-timer-menu-direct" => {
                // The timer row's menu held open for a screenshot, on a group
                // and on a one-to-one chat whose timers are known.
                let chat = if part == "disappearing-timer-menu" {
                    SAMPLES[1].id
                } else {
                    SAMPLES[0].id
                };
                let seconds = if part == "disappearing-timer-menu" {
                    86_400
                } else {
                    604_800
                };
                if let Some(row) = app.chats.iter_mut().find(|row| row.id == chat) {
                    row.ephemeral_expiration = Some(seconds);
                }
                app.open_chat = Some(chat.to_owned());
                info_sample(app, chat, InfoView::Overview);
                app.typing.clear();
                app.scroll_to_bottom = true;
                app.open_timer_menu = Some(chat.to_owned());
            }
            "disappearing-saving" | "disappearing-saving-group" => {
                // A direct change awaiting its ack, or a group change awaiting
                // its answer: both keep the timer row disabled with feedback.
                let chat = if part == "disappearing-saving-group" {
                    SAMPLES[1].id
                } else {
                    SAMPLES[0].id
                };
                if let Some(row) = app.chats.iter_mut().find(|row| row.id == chat) {
                    row.ephemeral_expiration = Some(604_800);
                }
                app.open_chat = Some(chat.to_owned());
                info_sample(app, chat, InfoView::Overview);
                app.typing.clear();
                app.scroll_to_bottom = true;
                app.timer_saving.insert(chat.to_owned());
            }
            "forward" | "forward-selected" | "forward-review" | "forward-full" | "forward-once" => {
                app.dialog = app.open_chat.clone().map(|chat| Dialog::Forward {
                    chat,
                    messages: vec!["ada-format".to_owned()],
                });
                app.forward_limit = crate::model::FORWARD_LIMIT;
                match part {
                    "forward-selected" | "forward-review" => {
                        app.forward_recipients =
                            vec![SAMPLES[0].id.to_owned(), SAMPLES[1].id.to_owned()];
                        app.forward_reviewing = part == "forward-review";
                    }
                    // As many recipients as WhatsApp allows, with the note
                    // saying so.
                    "forward-full" => {
                        let writable: Vec<_> = app
                            .chats
                            .iter()
                            .filter(|chat| crate::ui::dialogs::forwardable(chat))
                            .map(|chat| chat.id.clone())
                            .collect();
                        app.forward_recipients = writable
                            .into_iter()
                            .take(crate::model::FORWARD_LIMIT)
                            .collect();
                    }
                    // A message forwarded many times, which goes to one chat.
                    "forward-once" => {
                        app.forward_limit = 1;
                        app.forward_recipients = vec![SAMPLES[0].id.to_owned()];
                    }
                    _ => {}
                }
            }
            "unlink" => app.dialog = Some(Dialog::ConfirmUnlink),
            "clear-media" => {
                app.dialog = Some(Dialog::ConfirmClearMediaCache(app.account().id.clone()));
            }
            "leave-group" => {
                let group = SAMPLES[1].id.to_owned();
                app.open_chat = Some(group.clone());
                app.dialog = Some(Dialog::ConfirmLeaveGroup(group));
            }
            "left-group" => {
                // The chat after the phone confirmed the leave.
                let group = SAMPLES[1].id.to_owned();
                let ours: Vec<String> = app.our_ids().into_iter().map(str::to_owned).collect();
                if let Some(chat) = app.chats.iter_mut().find(|chat| chat.id == group) {
                    chat.left = true;
                    chat.read_only = true;
                    chat.participants.retain(|id| !ours.contains(id));
                }
                app.open_chat = Some(group);
            }
            "leave-channel" => {
                let channel = SAMPLES
                    .iter()
                    .find(|sample| sample.id.ends_with("@newsletter"))
                    .expect("channel sample")
                    .id
                    .to_owned();
                app.open_chat = Some(channel.clone());
                app.dialog = Some(Dialog::ConfirmLeaveGroup(channel));
            }
            "toasts" => {
                app.toast("History loaded");
                app.toast_error(
                    "Could not open the attachment: No application knows how to open \"Notes on the Engine.pdf\" (error -10814)",
                );
            }
            "delete-chat" => {
                app.dialog = app.open_chat.clone().map(Dialog::ConfirmDeleteChat);
            }
            "export-chat" | "export-chat-progress" => {
                app.dialog = app.open_chat.clone().map(|chat| Dialog::ExportChat {
                    chat,
                    include_media: true,
                });
                if part == "export-chat-progress" {
                    app.chat_export = Some((
                        1,
                        crate::archive::chat_export::Counts {
                            messages: 128,
                            files: 12,
                            missing: 2,
                        },
                    ));
                }
            }
            "clear-chat" => {
                app.dialog = app.open_chat.clone().map(Dialog::ConfirmClearChat);
            }
            "select" => {
                if let Some(chat) = app.open_chat.clone() {
                    let ids: Vec<String> = app
                        .conversations
                        .get(&chat)
                        .map(|conversation| {
                            conversation
                                .messages
                                .iter()
                                .rev()
                                .take(3)
                                .step_by(2)
                                .map(|message| message.id.clone())
                                .rev()
                                .collect()
                        })
                        .unwrap_or_default();
                    app.selection = Some((chat, ids));
                }
            }
            "quotes" => {
                quote_sample(app);
                app.scroll_to_bottom = false;
                app.at_bottom = false;
                app.scroll_anchor = Some("quote-own".into());
            }
            "quote-jump" => {
                // A clicked quote has scrolled back to the message it quotes,
                // which flashes.
                quote_sample(app);
                let group = SAMPLES[1].id;
                let target = format!("{group}-3");
                app.scroll_to_bottom = false;
                app.at_bottom = false;
                app.scroll_anchor = Some(target.clone());
                app.jump_highlight = Some(crate::app::JumpHighlight::new(group.to_owned(), target));
            }
            "unread-divider" => {
                let id = SAMPLES[1].id.to_owned();
                app.open_chat = Some(id.clone());
                app.unread_divider = Some(crate::app::UnreadDivider {
                    chat: id,
                    count: 3,
                    placed: false,
                });
                app.scroll_to_bottom = true;
            }
            "invite" => {
                app.invite = Some(crate::model::GroupInvite {
                    code: "DemoInviteCode123".into(),
                    state: crate::model::InviteState::Ready(crate::model::InviteInfo {
                        id: "120363000000000000@g.us".into(),
                        subject: "Analytical Engine Club 🛠️".into(),
                        description: Some(
                            "Notes, diagrams and bad puns about difference engines.".into(),
                        ),
                        members: 42,
                        approval: true,
                    }),
                });
                app.dialog = Some(Dialog::JoinGroup);
            }
            "delete-message" => {
                app.dialog = app
                    .open_chat
                    .clone()
                    .map(|chat| Dialog::ConfirmDeleteMessage {
                        chat,
                        message: "ada-emoji".to_owned(),
                        for_everyone: true,
                    });
            }
            "remove-pack" => {
                apply_flags(app, Some("stickers"));
                app.dialog = Some(Dialog::ConfirmRemoveStickerPack {
                    name: "Happy Frogs".to_owned(),
                    dir: std::path::PathBuf::from("Happy Frogs"),
                });
            }
            "delete-message-mine" => {
                app.dialog = app
                    .open_chat
                    .clone()
                    .map(|chat| Dialog::ConfirmDeleteMessage {
                        chat,
                        message: "ada-format".to_owned(),
                        for_everyone: false,
                    });
            }
            "select-delete" => {
                if let Some(chat) = app.open_chat.clone() {
                    app.selection =
                        Some((chat, vec!["ada-format".to_owned(), "ada-reply".to_owned()]));
                    app.open_selection_delete_menu = true;
                }
            }
            "delete-selection" => {
                if let Some(chat) = app.open_chat.clone() {
                    let messages = vec!["ada-doc".to_owned(), "ada-reply".to_owned()];
                    app.selection = Some((chat.clone(), messages.clone()));
                    app.dialog = Some(Dialog::ConfirmDeleteSelection {
                        chat,
                        messages,
                        for_everyone: false,
                    });
                }
            }
            "new-contact" => app.dialog = Some(Dialog::NewContact),
            // A formatted number with no name: the dialog offers Message.
            "new-contact-number" => {
                app.dialog = Some(Dialog::NewContact);
                app.new_contact_phone = "+1 (555) 010-4477".to_owned();
            }
            // The switcher under our avatar open with the one account.
            "account-menu" => app.account_menu = true,
            // A second number linked beside the first, with unread chats of
            // its own, and the switcher under our avatar open; with
            // `accounts-muted` that number's notifications are off.
            "accounts" | "accounts-closed" | "accounts-muted" => {
                if app.accounts.len() < 2 {
                    let id = crate::model::AccountId::parse("2").expect("demo account");
                    if let Ok((mut work, _)) = crate::account::Account::detached(
                        &app.dirs,
                        id,
                        crate::settings::AccountSettings::default(),
                    ) {
                        work.me = Some("15550002222@s.whatsapp.net".into());
                        work.me_name = Some("Carmine (Studio)".into());
                        work.link = crate::backend::LinkStatus::Connected;
                        for (id, name, unread) in [
                            ("15550003333@s.whatsapp.net", "Grace", 2),
                            ("120363000000000099@g.us", "Studio team", 5),
                        ] {
                            let mut chat = Chat::new(id.into(), name.into());
                            chat.unread = unread;
                            chat.last_activity = crate::util::now();
                            work.chats.push(chat);
                        }
                        app.accounts.push(work);
                    }
                }
                if part == "accounts-muted"
                    && let Some(work) = app.accounts.get_mut(1)
                {
                    work.settings.notifications = false;
                }
                app.account_menu = part != "accounts-closed";
            }
            // One pinned message: its line under the chat header and its mark
            // on the bubble.
            "pinned" => pin_sample(app),
            "light" => {
                app.settings.theme = ThemeChoice::Light;
            }
            "messages" => {
                app.settings.theme = ThemeChoice::Messages;
            }
            // Messages follows the system; this shows its light side anywhere.
            "messages-light" => {
                app.settings.custom_theme = Some("Messages light.json".into());
                app.settings.custom_theme_cache = Some(crate::theme::CustomTheme {
                    filename: "Messages light.json".into(),
                    palette: crate::theme::Palette::messages_light(),
                });
            }
            "login" => {
                unlink(app);
                app.link = LinkStatus::Unlinked {
                    qr: Some(sample_qr()),
                    pair_code: None,
                    pairing_phone: None,
                };
            }
            "pair" => {
                unlink(app);
                app.link = LinkStatus::Unlinked {
                    qr: None,
                    pair_code: Some("FWAP1234".into()),
                    pairing_phone: Some("15550001111".into()),
                };
            }
            "phone" => {
                unlink(app);
                app.link = LinkStatus::Unlinked {
                    qr: Some(sample_qr()),
                    pair_code: None,
                    pairing_phone: None,
                };
                app.dialog = Some(Dialog::PairWithPhone);
            }
            "offline" => {
                app.link = LinkStatus::Disconnected {
                    reason: "stream ended".into(),
                };
            }
            "syncing" => app.syncing = true,
            // Ada shares where she is now.
            "live" => {
                let ada = SAMPLES[0].id;
                let now = crate::util::now();
                let mut row = message(
                    ada,
                    "ada-live-now",
                    false,
                    now - 60 * 12,
                    Content::LiveLocation {
                        latitude: 51.5226,
                        longitude: -0.1571,
                        accuracy_m: Some(12),
                        speed_mps: Some(1.4),
                        heading_deg: Some(90),
                        sequence: 14,
                        ended: false,
                        updated: now - 60,
                        // The phone has posted newer positions this device
                        // cannot read, so the card says where they are.
                        newer_on_phone: true,
                    },
                );
                row.thumbnail = Some(sample_map());
                // Then a plain location of our own, without a preview.
                let pinned = message(
                    ada,
                    "ada-location-now",
                    true,
                    now - 60 * 2,
                    Content::Location {
                        latitude: 51.5226,
                        longitude: -0.1571,
                        name: None,
                        address: None,
                    },
                );
                if let Some(conversation) = app.conversations.get_mut(ada) {
                    conversation.messages.push(row);
                    conversation.messages.push(pinned);
                }
                app.open_chat = Some(ada.to_owned());
                app.scroll_to_bottom = true;
            }
            // Our phone shares a live location in our own chat, masked from
            // linked devices as WhatsApp does.
            "live-phone" => {
                let now = crate::util::now();
                let messages = vec![
                    message(
                        ME,
                        "self-note",
                        true,
                        now - 60 * 5,
                        Content::text("Parking"),
                    ),
                    message(
                        ME,
                        "self-live",
                        true,
                        now - 60 * 2,
                        Content::PhoneOnly {
                            view_once: false,
                            live_location: true,
                            once: None,
                        },
                    ),
                ];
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
                app.typing.clear();
                app.scroll_to_bottom = true;
            }
            "typing" => {
                app.composer = (1..=9)
                    .map(|line| format!("line {line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                app.focus_composer = true;
            }
            // The card above the composer for a link being written, loaded
            // and shown.
            "link-preview" | "link-preview-loading" => {
                const LINK: &str = "https://spotifast.rocks/";
                app.open_chat = Some(SAMPLES[0].id.to_owned());
                app.composer = format!("Have you tried {LINK} yet?");
                app.composer_preview = Some(crate::app::ComposerPreview {
                    account: app.account().id.clone(),
                    chat: SAMPLES[0].id.to_owned(),
                    url: LINK.to_owned(),
                    state: if part == "link-preview" {
                        crate::app::LinkPreviewState::Ready(crate::model::ComposedPreview {
                            preview: LinkPreview {
                                url: LINK.to_owned(),
                                title: Some("spotifast.rocks".into()),
                                description: Some(
                                    "Spotify, native and fast. A lightweight Spotify client written in Rust with egui."
                                        .into(),
                                ),
                            },
                            thumbnail: Some(stock::thumbnail(stock::SPOTIFAST)),
                        })
                    } else {
                        crate::app::LinkPreviewState::Loading
                    },
                });
                app.focus_composer = true;
            }
            "composer-tools" => {
                app.open_chat = Some(SAMPLES[0].id.to_owned());
                app.composer_tools_open = true;
                app.focus_composer = true;
            }
            "mention" => {
                let group = SAMPLES[1].id;
                app.open_chat = Some(group.to_owned());
                app.composer = "@mi".to_owned();
                app.mention_start = Some(0);
                app.mention_selected = 0;
                app.focus_composer = true;
            }
            "mention-everyone" => {
                let group = SAMPLES[1].id;
                app.open_chat = Some(group.to_owned());
                app.composer = "@".to_owned();
                app.mention_start = Some(0);
                app.mention_selected = 0;
                app.focus_composer = true;
            }
            "emoji-complete" => {
                app.composer = "hello :gri".to_owned();
                app.emoji_start = Some(6);
                app.emoji_selected = 0;
                app.focus_composer = true;
            }
            // The strips above the composer: a reply, an edit, and a voice
            // message WhatsApp refused.
            "reply" => {
                app.open_chat = Some(SAMPLES[0].id.to_owned());
                app.reply_to = Some("ada-photo".into());
                app.focus_composer = true;
            }
            "private-reply" | "private-reply-menu" | "private-reply-locked-source" => {
                let group = SAMPLES[1].id;
                app.open_chat = Some(group.into());
                if part == "private-reply-menu" {
                    app.open_message_menu = message_menu(app, "group-photo");
                    app.scroll_to_bottom = false;
                    app.scroll_anchor = Some("group-photo".into());
                } else if part == "private-reply-locked-source" {
                    let recipient = app.conversations[group]
                        .message("group-photo")
                        .unwrap()
                        .sender
                        .clone();
                    if !app.chats.iter().any(|chat| chat.id == recipient) {
                        app.chats.push(Chat::new(
                            recipient.clone(),
                            "Private recipient fixture".into(),
                        ));
                    }
                    app.conversations.entry(recipient.clone()).or_default();
                    app.open_chat = Some(recipient);
                    app.reply_to = Some(crate::model::ReplyTarget {
                        id: "group-photo".into(),
                        chat: Some(group.into()),
                    });
                    app.chats
                        .iter_mut()
                        .find(|chat| chat.id == group)
                        .unwrap()
                        .locked = true;
                } else {
                    app.actions.push(crate::model::Action::ReplyPrivately {
                        chat: group.into(),
                        message: "group-photo".into(),
                    });
                }
            }
            "edit" => {
                let chat = SAMPLES[0].id;
                app.open_chat = Some(chat.to_owned());
                let own =
                    app.conversations.get(chat).and_then(|conversation| {
                        conversation.messages.iter().rev().find_map(|message| {
                            match &message.content {
                                Content::Text { text, .. } if message.from_me => {
                                    Some((message.id.clone(), text.clone()))
                                }
                                _ => None,
                            }
                        })
                    });
                if let Some((id, text)) = own {
                    app.composer = text;
                    app.editing = Some(id);
                }
                app.focus_composer = true;
            }
            // Reading back through the first chat, away from its end: the
            // button back to the newest message shows.
            "scrolled" => {
                let chat = SAMPLES[0].id;
                app.open_chat = Some(chat.to_owned());
                app.scroll_to_bottom = false;
                app.at_bottom = false;
                app.scroll_anchor = app
                    .conversations
                    .get(chat)
                    .and_then(|conversation| conversation.messages.get(4))
                    .map(|message| message.id.clone());
            }
            // The group photo with its reactions, and the day above it.
            "reactions" => {
                app.open_chat = Some(SAMPLES[1].id.to_owned());
                app.scroll_to_bottom = false;
                app.at_bottom = false;
                app.scroll_anchor = Some("group-photo".into());
            }
            "unsent-voice" => {
                let chat = SAMPLES[0].id;
                app.open_chat = Some(chat.to_owned());
                app.unsent_voice =
                    Some((chat.to_owned(), vec![0.0; crate::voice::RATE as usize * 6]));
            }
            // A photo of the album coming in, and a file going out.
            "transfers" => {
                media_album_sample(app, true);
                let chat = SAMPLES[0].id;
                let messages = &mut app.conversations.get_mut(chat).unwrap().messages;
                messages[1].content.media_at_mut(None).unwrap().state =
                    crate::model::MediaState::Downloading;
                app.download_progress
                    .entry(chat.into())
                    .or_default()
                    .insert("album-1".into(), 40);
                app.uploads.push(crate::model::Upload {
                    gate: crate::model::UploadGate::default(),
                    id: 1,
                    chat: chat.into(),
                    name: "Quarterly report.pdf".into(),
                    percent: 62,
                    seconds_left: Some(18),
                    kind: None,
                    caption: None,
                    timestamp: 0,
                });
            }
            // Show two simultaneous group typers.
            "typers" => {
                let group = SAMPLES[1].id;
                app.open_chat = Some(group.to_owned());
                if let Some(chat) = app.chats.iter_mut().find(|chat| chat.id == group) {
                    chat.unread = 0;
                }
                app.typing.insert(
                    group.to_owned(),
                    vec![
                        (
                            "491702222222@s.whatsapp.net".to_owned(),
                            crate::model::ChatActivity::Typing,
                            std::time::Instant::now(),
                        ),
                        (
                            "491703333333@s.whatsapp.net".to_owned(),
                            crate::model::ChatActivity::Typing,
                            std::time::Instant::now(),
                        ),
                    ],
                );
            }
            // A contact recording a voice message instead of typing.
            "voice-presence" => {
                let chat = SAMPLES[0].id;
                app.open_chat = Some(chat.to_owned());
                app.typing.insert(
                    chat.to_owned(),
                    vec![(
                        chat.to_owned(),
                        crate::model::ChatActivity::RecordingAudio,
                        std::time::Instant::now() + std::time::Duration::from_secs(3600),
                    )],
                );
            }
            // The chat list collapsed to avatars with unread badges.
            "nosidebar" | "rail" => app.sidebar_visible = false,
            // A list wide enough for the whole chip row, which scrolls out of
            // sight at the default width.
            "wide" => app.settings.sidebar_width = 560.0,
            "search" => {
                app.search = "do".into();
                let mut hits = Vec::new();
                for (chat, id) in [
                    ("120363012345678901@g.us", "group-reply"),
                    ("120363012345678901@g.us", "group-photo"),
                    ("14155550199@s.whatsapp.net", "14155550199@s.whatsapp.net-1"),
                ] {
                    if let Some(message) = app
                        .conversations
                        .get(chat)
                        .and_then(|conversation| conversation.message(id))
                    {
                        hits.push(message.clone());
                    }
                }
                hits.sort_by_key(|message| std::cmp::Reverse(message.timestamp));
                app.search_hits = hits;
            }
            "audio-types" => {
                let chat = app.open_chat.clone().unwrap_or_default();
                if let Some(conversation) = app.conversations.get_mut(&chat) {
                    let source = conversation
                        .messages
                        .iter()
                        .find(|message| message.id == "ada-voice")
                        .cloned();
                    if let Some(source) = source {
                        conversation.messages = [
                            ("audio-original", true, false, 8),
                            ("audio-file", false, false, 52),
                            ("audio-forwarded", false, true, 52),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(index, (id, voice_note, forwarded, seconds))| {
                            let mut row = source.clone();
                            row.id = id.into();
                            row.timestamp += index as i64;
                            row.forwarded = forwarded;
                            if let Content::Audio {
                                seconds: duration,
                                voice_note: note,
                                ..
                            } = &mut row.content
                            {
                                *duration = Some(seconds);
                                *note = voice_note;
                            }
                            row
                        })
                        .collect();
                    }
                }
            }
            "voice" => {
                // Use a valid clip for playback tests.
                let tone: Vec<f32> = (0..crate::voice::RATE * 6)
                    .map(|i| {
                        let t = i as f32 / crate::voice::RATE as f32;
                        (t * 220.0 * std::f32::consts::TAU).sin() * 0.4 * (t * 1.3).sin().abs()
                    })
                    .collect();
                let path = app.dirs.media_cache_dir().join("demo-voice.ogg");
                if let Ok(bytes) = crate::voice::encode(&tone) {
                    let _ = std::fs::create_dir_all(path.parent().expect("a directory"));
                    let _ = std::fs::write(&path, bytes);
                }
                let waveform = crate::voice::waveform(&tone);
                let open = app.open_chat.clone().unwrap_or_default();
                for id in ["ada-voice", "you-voice"] {
                    if let Some(message) = app
                        .conversations
                        .get_mut(&open)
                        .and_then(|conversation| conversation.message_mut(id))
                        && let crate::model::Content::Audio {
                            media,
                            waveform: bars,
                            seconds,
                            ..
                        } = &mut message.content
                    {
                        media.path = Some(path.clone());
                        *bars = waveform.clone();
                        *seconds = Some(6);
                    }
                }
            }
            "recording" => app.recording = Some(crate::audio::Recorder::rehearsal()),
            // Shows the native image preview over the demo chat.
            "preview" => {
                // Three photos with a text between the second and the third,
                // the viewer open on the second over the chat's album.
                let chat = app.open_chat.clone().expect("demo chat");
                let photos = [stock::ENGINE, stock::LAUNCH, stock::SPACEWALK];
                let now = crate::util::now();
                let mut rows = photos
                    .iter()
                    .enumerate()
                    .map(|(index, photo)| {
                        let mut attachment = media(
                            "image/jpeg",
                            photo.bytes.len() as u64,
                            Some(photo.width),
                            Some(photo.height),
                        );
                        attachment.path =
                            Some(stock::save_photo(&app.dirs.media_cache_dir(), *photo));
                        let mut row = message(
                            &chat,
                            &format!("preview-{index}"),
                            false,
                            now + index as i64 * 2,
                            Content::Image {
                                motion: None,
                                caption: None,
                                media: attachment,
                            },
                        );
                        row.thumbnail = Some(stock::thumbnail(*photo));
                        row
                    })
                    .collect::<Vec<_>>();
                rows.insert(
                    2,
                    message(
                        &chat,
                        "preview-text",
                        false,
                        now + 3,
                        Content::text("One more photo below."),
                    ),
                );
                let selected = rows[1].content.media().unwrap().path.clone();
                app.viewer_media = rows
                    .iter()
                    .flat_map(crate::model::MediaItem::of_message)
                    .collect();
                app.conversations.get_mut(&chat).unwrap().messages = rows;
                app.viewer_media_chat = Some(chat.clone());
                app.image_preview = Some(crate::image_preview::PreviewState::new(
                    selected,
                    chat,
                    "preview-1".to_owned(),
                ));
            }
            "compose-emoji" => {
                app.composer = "Andiamo 😊 con due 👍🏽 e poi testo normale".to_owned();
            }
            "attachment-draft-away" | "attachment-draft-return" => {
                apply_flags(app, Some("staged"));
                app.actions
                    .push(crate::model::Action::OpenChat(SAMPLES[1].id.into()));
                if part == "attachment-draft-return" {
                    app.actions
                        .push(crate::model::Action::OpenChat(SAMPLES[0].id.into()));
                }
            }
            "forward-portuguese" => {
                apply_flags(app, Some("forward"));
                app.locale = crate::i18n::Locale::PortugueseBrazil;
            }
            "view-once" | "view-once-off" => {
                let (photo, _) = sample_files(app);
                app.stage(crate::app::Pending::File(photo));
                app.pending_view_once = part == "view-once";
                app.composer = "One moment, just for you.".into();
            }
            "staged-large" => {
                app.stage(crate::app::Pending::Picture {
                    width: 4096,
                    height: 2048,
                    rgba: std::sync::Arc::new([30, 120, 180, 255].repeat(4096 * 2048)),
                    texture: None,
                });
                app.composer = "Large synthetic pasted photo".into();
            }
            "staged" => {
                let (photo, _) = sample_files(app);
                let side = 48usize;
                let rgba: Vec<u8> = (0..side * side)
                    .flat_map(|index| {
                        let x = (index % side) as u8;
                        let y = (index / side) as u8;
                        [x * 5, 120, 255 - y * 5, 255]
                    })
                    .collect();
                app.stage(crate::app::Pending::Picture {
                    width: side,
                    height: side,
                    rgba: std::sync::Arc::new(rgba),
                    texture: None,
                });
                app.stage(crate::app::Pending::File(photo.clone()));
                // The same picture staged to go as a document shows as a file.
                app.stage(crate::app::Pending::Document(photo));
                app.stage(crate::app::Pending::File("/tmp/notes.pdf".into()));
                app.composer = "Look at these".into();
            }
            // Opens the cropper on a sample picture. The demo has no worker
            // to read a picture's size, so it is read here instead.
            "crop" => {
                let (photo, _) = sample_files(app);
                let (width, height) = image::image_dimensions(&photo).unwrap_or((4, 3));
                // The photo is named by the strip, so another page having
                // staged pictures already cannot point this at the wrong one.
                let target = app.stage(crate::app::Pending::File(photo.clone()));
                app.picture_edit = Some(crate::model::PictureEdit::new(
                    target,
                    crate::model::PictureSource::File(photo),
                    width,
                    height,
                ));
            }
            "archived" => app.show_archived = true,
            "labels" | "label-chips" => labels_sample(app),
            "label-filter" => {
                labels_sample(app);
                app.label_filter = Some("label-work".into());
            }
            "labels-dialog" => {
                labels_sample(app);
                app.dialog = Some(Dialog::Labels);
            }
            "chat-search" => chat_search_sample(app, "engine"),
            // Right-to-left previews with emoji.
            "chat-search-rtl" => chat_search_sample(app, "שלום"),
            // The same pane with the day filter open.
            "chat-search-day" => {
                chat_search_sample(app, "engine");
                app.chat_search_day = app
                    .chat_search_hits
                    .first()
                    .and_then(|hit| crate::util::day_key(hit.timestamp));
                if let Some(day) = app.chat_search_day {
                    app.chat_search_month = day;
                    app.chat_search_hits
                        .retain(|hit| crate::util::day_key(hit.timestamp) == Some(day));
                }
                app.chat_search_calendar = true;
            }
            "unread" => app.chat_filter = crate::model::ChatFilter::Unread,
            "private" => app.chat_filter = crate::model::ChatFilter::Private,
            "favorites" => app.chat_filter = crate::model::ChatFilter::Favorites,
            "groups" => app.chat_filter = crate::model::ChatFilter::Groups,
            "picker" => app.picker = Some(crate::model::PickerTab::Emoji),
            "stickers" => sticker_sample(app, crate::model::StickerShelf::Recent, ""),
            "sticker-favorites" => sticker_sample(app, crate::model::StickerShelf::Favorites, ""),
            "sticker-received" => sticker_sample(app, crate::model::StickerShelf::Received, ""),
            "sticker-pack" => {
                let pack =
                    crate::model::StickerShelf::Pack(app.dirs.media_cache_dir().join("Ducks"));
                sticker_sample(app, pack, "")
            }
            "sticker-search" => sticker_sample(app, crate::model::StickerShelf::Recent, "laugh"),
            "sticker-animated" => animated_sticker_sample(app),
            "sticker-add" => sticker_sample(app, crate::model::StickerShelf::Add, ""),
            // A received sticker shown large, not yet a favorite.
            "sticker-view" => {
                sticker_sample(app, crate::model::StickerShelf::Recent, "");
                app.picker = None;
                app.sticker_view = app
                    .stickers_received
                    .first()
                    .map(|path| crate::image_preview::StickerPreview::new(path.clone()));
            }
            "sticker-maker" => {
                let (photo, _) = sample_files(app);
                let crop = crate::model::StickerCrop::centered(900, 1200).resized(620, 900, 1200);
                app.sticker_draft = Some(crate::model::StickerDraft {
                    source: photo,
                    width: 900,
                    height: 1200,
                    transparent: false,
                    crop: crop.moved(0, 130, 900, 1200),
                    keep_transparent: false,
                    emojis: "🌅 🌊".into(),
                });
                app.dialog = Some(Dialog::StickerMaker);
            }
            "sticker-pack-message" | "sticker-pack-view" => {
                shared_pack_sample(app, part == "sticker-pack-view")
            }
            "gifs" | "gifs-more" => {
                app.gif_next_offset = (part == "gifs-more").then_some(24);
                app.picker = Some(crate::model::PickerTab::Gifs);
                app.settings.giphy_key = "demo".into();
                let (still, animated) = sample_files(app);
                app.gif_results = (0..6)
                    .map(|index| crate::model::Gif {
                        id: format!("demo{index}"),
                        still: Some(still.clone()),
                        animated: Some(animated.clone()),
                        animated_source: None,
                        mp4: String::new(),
                        width: 200,
                        height: if index % 2 == 0 { 150 } else { 200 },
                    })
                    .collect();
            }
            // Show the rejected GIPHY key state.
            "gifs-badkey" => {
                app.picker = Some(crate::model::PickerTab::Gifs);
                app.settings.giphy_key = "demo".into();
                app.gif_error = Some(crate::model::GifError {
                    message: "GIPHY rejected the API key (error 401).".into(),
                    bad_key: true,
                });
            }
            // With "voice": the menu of a playable voice message, which
            // lists every playback speed.
            "voice-menu" => app.open_message_menu = message_menu(app, "ada-voice"),
            "react-menu" => {
                app.open_message_menu = message_menu(app, "ada-link");
                if let Some(row) = app
                    .conversations
                    .get_mut(SAMPLES[0].id)
                    .and_then(|conversation| conversation.message_mut("ada-link"))
                {
                    row.delivered_at = Some(row.timestamp);
                    row.read_at = Some(row.timestamp + 60 * 60 * 7);
                }
            }
            "starred" => starred_sample(app, None),
            "star-menu" => starred_sample(app, Some("ada-link")),
            "react-picker" => {
                let chat = SAMPLES[0].id.to_owned();
                app.reaction_target = Some((chat, "ada-link".into()));
                app.reaction_beside_menu = true;
                app.scroll_to_bottom = false;
                app.scroll_anchor = Some("ada-link".into());
                app.picker_focus = true;
                app.settings.recent_emoji = vec![
                    "👍".into(),
                    "❤️".into(),
                    "😂".into(),
                    "🦀".into(),
                    "🎉".into(),
                    "🔥".into(),
                ];
                app.settings.reaction_emoji = app
                    .settings
                    .recent_emoji
                    .iter()
                    .map(|emoji| (emoji.clone(), 1))
                    .collect();
            }
            "react-picker-empty" => {
                let chat = SAMPLES[0].id.to_owned();
                app.reaction_target = Some((chat, "ada-link".into()));
                app.reaction_beside_menu = true;
                app.scroll_to_bottom = false;
                app.scroll_anchor = Some("ada-link".into());
                app.picker_focus = true;
                app.settings.recent_emoji.clear();
            }
            "react-custom" => {
                if let Some(row) = app
                    .conversations
                    .get_mut(SAMPLES[0].id)
                    .and_then(|conversation| conversation.message_mut("ada-link"))
                {
                    row.reactions.retain(|reaction| !reaction.from_me);
                    row.reactions.push(crate::model::Reaction {
                        sender: ME.into(),
                        from_me: true,
                        emoji: "🦀".into(),
                    });
                }
            }
            "react-other" => {
                let group = SAMPLES[1].id;
                app.open_chat = Some(group.to_owned());
                if let Some(chat) = app.chats.iter_mut().find(|chat| chat.id == group) {
                    chat.unread = 0;
                }
                app.scroll_to_bottom = true;
            }
            other => {
                if app.chat(other).is_some() {
                    app.open_chat = Some(other.to_owned());
                    if let Some(chat) = app.chats.iter_mut().find(|chat| chat.id == other) {
                        chat.unread = 0;
                    }
                } else {
                    log::warn!("unknown demo page {other}");
                }
            }
        }
}

