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

pub(in crate::demo) fn shared_pack_sample(app: &mut App, open: bool) {
    let id = SAMPLES[0].id;
    let Some(conversation) = app.conversations.get_mut(id) else {
        return;
    };
    let Some(mut row) = conversation.messages.last().cloned() else {
        return;
    };
    row.id = "ada-pack".into();
    row.from_me = false;
    row.sender = id.into();
    row.quoted = None;
    row.reactions.clear();
    row.content = crate::model::Content::StickerPack {
        name: "Ducks".into(),
        publisher: "Ada Lovelace".into(),
        count: 6,
        caption: None,
    };
    conversation.messages.push(row);
    app.scroll_to_bottom = true;
    if open {
        sticker_sample(app, crate::model::StickerShelf::Recent, "");
        app.picker = None;
        let ducks = app.sticker_packs.first().cloned();
        app.sticker_preview = ducks.map(|pack| (pack, "Ada Lovelace".to_owned()));
        app.dialog = Some(Dialog::StickerPack);
    }
}

/// Opens the sticker tab on `shelf` with stock and emoji stickers tagged the
/// way WhatsApp tags them, a Signal-style pack, and a pack made here.
pub(in crate::demo) fn sticker_sample(app: &mut App, shelf: crate::model::StickerShelf, search: &str) {
    let dir = app.dirs.media_cache_dir().join("demo-stickers");
    let _ = std::fs::create_dir_all(&dir);
    let make = |character: char| -> Option<std::path::PathBuf> {
        let path = dir.join(format!("{:x}.webp", character as u32));
        if let Some(sticker) = stock::sticker(character) {
            // A captioned stock sticker, tagged with its emoji as WhatsApp's are.
            let info = crate::sticker_meta::StickerInfo {
                emojis: vec![character.to_string()],
                ..Default::default()
            };
            let tagged = crate::sticker_meta::write(sticker, &info)?;
            return Some(stock::save(
                &dir,
                &format!("{:x}.webp", character as u32),
                &tagged,
            ));
        }
        if !path.exists() {
            let emoji = super::tour::media::emoji_image(character, 150).ok()?;
            let mut tile = image::RgbaImage::new(192, 192);
            image::imageops::overlay(&mut tile, &emoji, 21, 21);
            let mut webp = Vec::new();
            image::codecs::webp::WebPEncoder::new_lossless(&mut webp)
                .encode(&tile, 192, 192, image::ExtendedColorType::Rgba8)
                .ok()?;
            let info = crate::sticker_meta::StickerInfo {
                emojis: vec![character.to_string()],
                ..Default::default()
            };
            std::fs::write(&path, crate::sticker_meta::write(&webp, &info)?).ok()?;
        }
        Some(path)
    };
    let set = |characters: &str| -> Vec<std::path::PathBuf> {
        characters.chars().filter_map(&make).collect()
    };
    app.picker = Some(crate::model::PickerTab::Stickers);
    app.stickers = set("🤣🐸🚀🙅🥱🐶🦉🎉🔥");
    app.stickers_saved = set("❤😍🤣🐱");
    app.stickers_received = set("🐶🌮🎈🦄");
    let ducks = set("🦆🐤🐣🐥🦢🪿");
    let local = set("☕🌅🌻");
    app.sticker_packs = vec![
        crate::model::StickerPack {
            name: "Ducks".to_owned(),
            dir: app.dirs.media_cache_dir().join("Ducks"),
            stickers: ducks,
            local: false,
        },
        crate::model::StickerPack {
            name: "Bom dia".to_owned(),
            dir: app.dirs.media_cache_dir().join("Bom dia"),
            stickers: local,
            local: true,
        },
    ];
    app.sticker_emojis = app
        .stickers
        .iter()
        .chain(&app.stickers_saved)
        .chain(&app.stickers_received)
        .chain(app.sticker_packs.iter().flat_map(|pack| &pack.stickers))
        .filter_map(|path| {
            let emojis = crate::sticker_meta::emojis(&std::fs::read(path).ok()?);
            Some((path.clone(), emojis))
        })
        .collect();
    app.stickers_pending = false;
    app.sticker_shelf = shelf;
    app.sticker_search = search.to_owned();
}

/// Opens the sample group with an own reply quoting another member, beside
/// the member's reply quoting a third.
pub(in crate::demo) fn quote_sample(app: &mut App) {
    let group = SAMPLES[1].id;
    app.open_chat = Some(group.to_owned());
    let Some(conversation) = app.conversations.get_mut(group) else {
        return;
    };
    let quoted = conversation
        .messages
        .iter()
        .position(|row| row.id == "group-reply");
    if let Some(index) = quoted {
        let original = &conversation.messages[index];
        let (sender, sender_name) = (original.sender.clone(), original.sender_name.clone());
        // The quoted reply mentions Jonas, so the quote names him too.
        let (summary, mentions) = (original.summary(), original.mentions.clone());
        let mut reply = message(
            group,
            "quote-own",
            true,
            original.timestamp + 30,
            Content::text("See you there!"),
        );
        reply.quoted = Some(Quoted {
            labelled: None,
            chat: None,
            id: "group-reply".into(),
            sender,
            sender_name,
            summary,
            mentions,
        });
        conversation.messages.insert(index + 1, reply);
    }
}

/// A chat with Meta AI: a question and a rich reply, drawn as the text the
/// worker makes of it (#253).
pub(in crate::demo) fn meta_ai_sample(app: &mut App) {
    let id = "15550100000@s.whatsapp.net";
    let now = crate::util::now();
    let question = message(
        id,
        "meta-ai-question",
        true,
        now - 60,
        Content::text("How do I reverse a string in Rust?"),
    );
    let mut reply = message(
        id,
        "meta-ai-reply",
        false,
        now,
        Content::text(
            "Collect its characters in reverse order:\n\n```\nlet reversed: String = text.chars().rev().collect();\n```\n\nMethod | Handles\nchars().rev() | Unicode scalar values\ngraphemes(true).rev() | Combined emoji and accents",
        ),
    );
    reply.quoted = Some(Quoted {
        labelled: None,
        chat: None,
        id: "meta-ai-question".into(),
        sender: ME.into(),
        sender_name: None,
        summary: "How do I reverse a string in Rust?".into(),
        mentions: Vec::new(),
    });
    let mut chat = Chat::new(id.into(), "Meta AI".into());
    chat.last_activity = now;
    chat.last = Some(crate::model::LastMessage {
        labelled: reply.content.labelled(),
        from_me: false,
        sender: reply.sender.clone(),
        sender_name: None,
        summary: reply.summary(),
        full: reply.content.full_summary(),
        status: reply.status,
    });
    app.chats.insert(0, chat);
    app.conversations.entry(id.into()).or_default().messages = vec![question, reply];
    app.open_chat = Some(id.into());
}

/// A Recent shelf of animated stickers, more frames than the animation cache
/// holds at once, for the picker's paused tiles (#165).
pub(in crate::demo) fn animated_sticker_sample(app: &mut App) {
    sticker_sample(app, crate::model::StickerShelf::Recent, "");
    let dir = app.dirs.media_cache_dir().join("demo-stickers");
    let make = |character: char| -> Option<std::path::PathBuf> {
        let path = dir.join(format!("{:x}-bounce.webp", character as u32));
        if !path.exists() {
            let emoji = super::tour::media::emoji_image(character, 132).ok()?;
            let mut encoder = webp_animation::Encoder::new((192, 192)).ok()?;
            let frames = 30;
            for index in 0..frames {
                let phase = index as f32 / frames as f32 * std::f32::consts::TAU;
                let lift = (phase.sin().abs() * 28.0) as i64;
                let mut tile = image::RgbaImage::new(192, 192);
                image::imageops::overlay(&mut tile, &emoji, 30, 44 - lift);
                encoder.add_frame(&tile, index * 50).ok()?;
            }
            let webp = encoder.finalize(frames * 50).ok()?;
            std::fs::write(&path, &*webp).ok()?;
        }
        Some(path)
    };
    let animated: Vec<_> = "😂🐸🎉👋😎🚀🥳🙏🔥❤😍🤣🐱🦆🐤🐣🐥🦢☕🌅🌻💃🕺🎈🎂"
        .chars()
        .filter_map(make)
        .collect();
    app.stickers = animated.into_iter().chain(app.stickers.clone()).collect();
}

/// Applies the UI state selected by `--demo-page`.
pub(in crate::demo) fn interactive_sample(app: &mut App, with_image: bool) {
    use crate::model::{InteractiveButton, InteractiveCard};
    let id = SAMPLES[0].id;
    let now = crate::util::now();
    let body = if with_image {
        "A little more room for your day. 🌤️\n\nExplore the new *Cedar Mobile* plans, with more data for the things you enjoy."
    } else {
        "Hi! Our *creative workshop* starts tonight at 19:00. 🎨\n\nWe saved a few free places for this session. Choose an option below to find out more."
    };
    let labels = if with_image {
        ["View plans", "Maybe later", "Stop messages"]
    } else {
        ["Tell me more", "Send the invitation", "Stop messages"]
    };
    let mut picture = with_image.then(|| media("image/jpeg", 48_000, Some(900), Some(1200)));
    if let Some(picture) = &mut picture {
        picture.path = Some(sample_files(app).0);
    }
    let text = std::iter::once(body.to_owned())
        .chain(labels.iter().map(|label| format!("• {label}")))
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut messages = vec![message(
        id,
        "interactive-card",
        false,
        now - 180,
        Content::Interactive {
            text,
            card: Some(Box::new(InteractiveCard {
                body: body.into(),
                buttons: labels
                    .iter()
                    .map(|label| InteractiveButton {
                        label: (*label).into(),
                        url: None,
                        action: crate::model::InteractiveAction::Reply,
                    })
                    .collect(),
                image: picture,
                needs_phone: false,
                ..Default::default()
            })),
        },
    )];
    let mut reply = message(
        id,
        "interactive-reply",
        true,
        now - 120,
        Content::Interactive {
            text: labels[0].into(),
            card: None,
        },
    );
    reply.quoted = Some(Quoted {
        labelled: None,
        chat: None,
        id: "interactive-card".into(),
        sender: id.into(),
        sender_name: Some("Cedar Studio".into()),
        summary: body.lines().next().unwrap().into(),
        mentions: Vec::new(),
    });
    messages.push(reply);
    messages.push(message(
        id,
        "interactive-link",
        false,
        now - 60,
        Content::Interactive {
            text: "Here are all the details.\n\n• Visit our website".into(),
            card: Some(Box::new(InteractiveCard {
                body: "Here are all the details.".into(),
                buttons: vec![InteractiveButton {
                    label: "Visit our website".into(),
                    url: Some("https://example.com/".into()),
                    action: crate::model::InteractiveAction::Unavailable,
                }],
                ..Default::default()
            })),
        },
    ));
    if let Some(chat) = app.chats.iter_mut().find(|chat| chat.id == id) {
        chat.name = "Cedar Studio".into();
        let last = messages.last().unwrap();
        chat.last_activity = last.timestamp;
        chat.last = Some(crate::model::LastMessage {
            labelled: last.content.labelled(),
            from_me: last.from_me,
            sender: last.sender.clone(),
            sender_name: None,
            summary: last.summary(),
            full: last.content.full_summary(),
            status: last.status,
        });
    }
    app.conversations.get_mut(id).unwrap().messages = messages;
    app.open_chat = Some(id.into());
    app.typing.clear();
    app.scroll_to_bottom = true;
}

/// The first chat with only its last two messages: a conversation shorter
/// than the view, which sits at its bottom.
pub(in crate::demo) fn short_chat_sample(app: &mut App) {
    let id = SAMPLES[0].id;
    let conversation = app.conversations.get_mut(id).unwrap();
    let keep = conversation.messages.len().saturating_sub(2);
    conversation.messages.drain(..keep);
    conversation.complete = true;
    app.open_chat = Some(id.into());
    app.typing.clear();
    app.scroll_to_bottom = true;
}

pub(in crate::demo) fn interactive_actions_sample(app: &mut App) {
    use crate::model::{InteractiveAction, InteractiveButton, InteractiveCard, InteractiveOption};
    interactive_sample(app, false);
    let source = &mut app.conversations.get_mut(SAMPLES[0].id).unwrap().messages[0];
    let body =
        "Your *creative workshop* is ready. 🎨\n\nChoose a session or copy your invitation code.";
    let buttons = vec![
        InteractiveButton {
            label: "Tell me more".into(),
            url: None,
            action: InteractiveAction::Reply,
        },
        InteractiveButton {
            label: "Choose a session".into(),
            url: None,
            action: InteractiveAction::Select(vec![
                InteractiveOption {
                    section: "Available sessions".into(),
                    title: "Morning ☀️".into(),
                    description: "Tuesday at 10:00. Bring your sketchbook.".into(),
                },
                InteractiveOption {
                    section: "Available sessions".into(),
                    title: "Evening 🎨".into(),
                    description: "Tuesday at 19:00. Materials included.".into(),
                },
            ]),
        },
        InteractiveButton {
            label: "Copy invitation code".into(),
            url: None,
            action: InteractiveAction::Copy("CEDAR20".into()),
        },
        InteractiveButton {
            label: "Open registration form".into(),
            url: None,
            action: InteractiveAction::Unavailable,
        },
    ];
    source.content = Content::Interactive {
        text: std::iter::once(body.to_owned())
            .chain(buttons.iter().map(|b| format!("• {}", b.label)))
            .collect::<Vec<_>>()
            .join("\n\n"),
        card: Some(Box::new(InteractiveCard {
            body: body.into(),
            buttons,
            ..Default::default()
        })),
    };
    if let Some(quote) = &mut app.conversations.get_mut(SAMPLES[0].id).unwrap().messages[1].quoted {
        quote.summary = body.lines().next().unwrap().into();
    }
}

pub(in crate::demo) fn interactive_list_sample(app: &mut App) {
    interactive_actions_sample(app);
    let row = &mut app.conversations.get_mut(SAMPLES[0].id).unwrap().messages[0];
    let Content::Interactive {
        text,
        card: Some(card),
    } = &mut row.content
    else {
        return;
    };
    card.body = "Creative workshops\n\nFind a session that works for you.".into();
    card.buttons = vec![crate::model::InteractiveButton {
        label: "Browse sessions".into(),
        url: None,
        action: crate::model::InteractiveAction::Select(
            [
                (
                    "Drawing",
                    "Sketchbook morning ☀️",
                    "An easy start, materials included",
                ),
                (
                    "Drawing",
                    "Evening illustration",
                    "Bring your favourite ideas",
                ),
                (
                    "Photography",
                    "A walk in the city",
                    "Discover new ways to see familiar places",
                ),
                (
                    "Photography",
                    "Studio portraits",
                    "Light, composition and a little practice",
                ),
            ]
            .into_iter()
            .map(
                |(section, title, description)| crate::model::InteractiveOption {
                    section: section.into(),
                    title: title.into(),
                    description: description.into(),
                },
            )
            .collect(),
        ),
    }];
    *text = card.body.clone();
    app.conversations
        .get_mut(SAMPLES[0].id)
        .unwrap()
        .messages
        .truncate(1);
}

pub(in crate::demo) fn carousel_sample(app: &mut App, count: usize) {
    interactive_sample(app, true);
    let path = sample_files(app).0;
    let cards = [
        (
            "Sketchbook set 🎨",
            "Make room for your next idea.",
            "DRAW20",
        ),
        (
            "Photo workshop 📷",
            "Find a new perspective this weekend.",
            "PHOTO15",
        ),
        ("Evening studio", "Create something together.", "STUDIO10"),
    ]
    .into_iter()
    .take(count)
    .map(|(title, body, code)| {
        let mut picture = media("image/jpeg", 48_000, Some(900), Some(1200));
        picture.path = Some(path.clone());
        crate::model::InteractiveCard {
            body: format!("*{title}*\n{body}"),
            image: Some(picture),
            buttons: vec![
                crate::model::InteractiveButton {
                    label: "Copy code".into(),
                    url: None,
                    action: crate::model::InteractiveAction::Copy(code.into()),
                },
                crate::model::InteractiveButton {
                    label: "View details".into(),
                    url: Some("https://example.com/workshops".into()),
                    action: crate::model::InteractiveAction::Unavailable,
                },
                crate::model::InteractiveButton {
                    label: "Call the studio".into(),
                    url: None,
                    action: crate::model::InteractiveAction::Unavailable,
                },
            ],
            ..Default::default()
        }
    })
    .collect();
    let c = app.conversations.get_mut(SAMPLES[0].id).unwrap();
    c.messages.truncate(1);
    c.messages[0].content = Content::Interactive {
        text: "Explore our creative sessions".into(),
        card: Some(Box::new(crate::model::InteractiveCard {
            body: "Explore our creative sessions".into(),
            carousel: cards,
            ..Default::default()
        })),
    };
}

pub(in crate::demo) fn poll_sample(app: &mut App, voted: bool, results: bool) {
    interactive_sample(app, false);
    let now = crate::util::now();
    let c = app.conversations.get_mut(SAMPLES[0].id).unwrap();
    c.messages.truncate(1);
    c.messages[0].id = "poll-demo".into();
    c.messages[0].content = Content::Poll {
        question: "When would you like to join the workshop?".into(),
        options: vec![
            "Morning (08:00–12:00)".into(),
            "Afternoon (13:00–17:00)".into(),
            "Evening (18:00–22:00)".into(),
        ],
        state: crate::model::PollState {
            selectable: 1,
            can_vote: true,
            history_complete: true,
            voters: if voted { 3 } else { 0 },
            counts: if voted { vec![2, 1, 0] } else { vec![0; 3] },
            selected: if voted { vec![0] } else { vec![] },
            votes: if voted {
                vec![
                    crate::model::PollVoter {
                        id: ME.into(),
                        name: "You".into(),
                        from_me: true,
                        timestamp: now - 20,
                        choices: vec![0],
                    },
                    crate::model::PollVoter {
                        id: SAMPLES[2].id.into(),
                        name: "Grace Hopper".into(),
                        from_me: false,
                        timestamp: now - 90,
                        choices: vec![0],
                    },
                    crate::model::PollVoter {
                        id: SAMPLES[4].id.into(),
                        name: "Katherine Johnson".into(),
                        from_me: false,
                        timestamp: now - 120,
                        choices: vec![1],
                    },
                ]
            } else {
                vec![]
            },
            ..Default::default()
        },
    };
    if results {
        app.dialog = Some(Dialog::PollResults {
            chat: SAMPLES[0].id.into(),
            message: "poll-demo".into(),
        });
    }
}

/// A bigger group's audience for one of our messages: some members read it,
/// some only have it, and the rest have not received it yet.
pub(in crate::demo) fn sample_recipients(now: i64) -> Vec<crate::model::Recipient> {
    let recipient = |id: &str, delivered: Option<i64>, read: Option<i64>| crate::model::Recipient {
        id: id.into(),
        expected: true,
        delivered_at: delivered.map(|minutes| now - minutes * 60),
        read_at: read.map(|minutes| now - minutes * 60),
        played_at: None,
    };
    vec![
        recipient("491701111111@s.whatsapp.net", Some(24), Some(3)),
        recipient("491702222222@s.whatsapp.net", Some(24), Some(11)),
        recipient(SAMPLES[2].id, Some(23), Some(19)),
        recipient("491703333333@s.whatsapp.net", Some(22), None),
        recipient(SAMPLES[4].id, Some(9), None),
        recipient("12025550137@s.whatsapp.net", Some(20), None),
        recipient("491704444444@s.whatsapp.net", None, None),
        recipient("491705555555@s.whatsapp.net", None, None),
        recipient("491706666666@s.whatsapp.net", None, None),
    ]
}

/// "Message info" for our message in a bigger group: some members read it,
/// some only have it, and the rest have not received it yet. Without a saved
/// audience, the dialog explains that earlier receipts are unknown.
pub(in crate::demo) fn message_info_sample(app: &mut App, recorded: bool) {
    let chat = SAMPLES[1].id;
    let now = crate::util::now();
    app.open_chat = Some(chat.into());
    app.typing.clear();
    let c = app.conversations.get_mut(chat).unwrap();
    let message = c
        .messages
        .iter_mut()
        .rev()
        .find(|m| m.from_me && matches!(m.content, Content::Text { .. }))
        .unwrap();
    message.status = crate::model::Delivery::Delivered;
    let id = message.id.clone();
    app.message_receipts = Some(crate::model::MessageReceipts {
        chat: chat.into(),
        message: id.clone(),
        recipients: if recorded {
            sample_recipients(now)
        } else {
            Vec::new()
        },
    });
    app.receipts_watch = Some((chat.into(), id.clone()));
    app.dialog = Some(Dialog::MessageInfo {
        chat: chat.into(),
        message: id,
    });
}

/// Pictures with and without captions, forwarded or not, from both sides,
/// so the forwarded label and the time over a picture can be checked.
pub(in crate::demo) fn photos_sample(app: &mut App) {
    let id = SAMPLES[0].id;
    let now = crate::util::now();
    let dir = app.dirs.media_cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    // Light towards the top; the time sits over the dark of its lower corner.
    let wide = stock::save_photo(&dir, stock::DUSK);
    let photo = |caption: Option<&str>| {
        let mut media = media(
            "image/jpeg",
            stock::DUSK.bytes.len() as u64,
            Some(stock::DUSK.width),
            Some(stock::DUSK.height),
        );
        media.path = Some(wide.clone());
        Content::Image {
            motion: None,
            caption: caption.map(str::to_owned),
            media,
        }
    };
    let mut rows = vec![
        message(
            id,
            "photos-caption",
            true,
            0,
            photo(Some("The launch, from the causeway")),
        ),
        message(id, "photos-in", false, 0, photo(None)),
        message(id, "photos-out", true, 0, photo(None)),
        message(
            id,
            "photos-forwarded-in",
            false,
            0,
            Content::text("Minutes from Tuesday, as promised"),
        ),
        message(
            id,
            "photos-forwarded-out",
            true,
            0,
            Content::text("Passing this along"),
        ),
    ];
    for (index, row) in rows.iter_mut().enumerate() {
        row.timestamp = now - 600 + index as i64 * 100;
        row.forwarded = matches!(
            row.id.as_str(),
            "photos-forwarded-in" | "photos-forwarded-out" | "photos-in"
        );
    }
    app.conversations.entry(id.into()).or_default().messages = rows;
    app.open_chat = Some(id.into());
    app.scroll_to_bottom = true;
}

/// Runs of bubbles from both sides, for the Messages style's balloons and
/// their tails (`bubbles,messages` and `bubbles,messages-light`): single
/// lines, a wrapped paragraph, a message of emoji alone, a quoted reply on
/// our own blue balloon, and a lone photo, which leaves the tail to the text
/// after it. Only each run's last balloon curls a tail. Every row fits
/// a 1280 by 800 window, so all four runs show at once.
pub(in crate::demo) fn bubbles_sample(app: &mut App) {
    let id = SAMPLES[0].id;
    let now = crate::util::now();
    let dir = app.dirs.media_cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let wide = stock::save_photo(&dir, stock::DUSK);
    let photo = || {
        let mut media = media(
            "image/jpeg",
            stock::DUSK.bytes.len() as u64,
            Some(stock::DUSK.width),
            Some(stock::DUSK.height),
        );
        media.path = Some(wide.clone());
        Content::Image {
            motion: None,
            caption: None,
            media,
        }
    };
    let text = Content::text;
    let mut rows = vec![
        message(
            id,
            "bubbles-in-1",
            false,
            0,
            text("Are you around this afternoon?"),
        ),
        message(
            id,
            "bubbles-in-2",
            false,
            0,
            text(
                "The ferry leaves at four, so if we meet at the pier by half past three \
                 there is time for a coffee first and nobody has to run for it.",
            ),
        ),
        message(id, "bubbles-out-1", true, 0, text("Yes!")),
        message(id, "bubbles-out-2", true, 0, text("🎉🙌")),
        message(
            id,
            "bubbles-out-3",
            true,
            0,
            text("Half past three works for me"),
        ),
        message(id, "bubbles-in-3", false, 0, photo()),
        message(
            id,
            "bubbles-in-4",
            false,
            0,
            text("The view from the pier yesterday"),
        ),
        message(id, "bubbles-out-4", true, 0, text("Then coffee is on me")),
    ];
    rows[4].quoted = Some(crate::model::Quoted {
        labelled: None,
        id: "bubbles-in-2".into(),
        sender: id.into(),
        sender_name: None,
        summary: "The ferry leaves at four".into(),
        mentions: Vec::new(),
        chat: None,
    });
    for (index, row) in rows.iter_mut().enumerate() {
        row.timestamp = now - 1200 + index as i64 * 60;
    }
    let conversation = app.conversations.entry(id.into()).or_default();
    conversation.messages = rows;
    conversation.complete = true;
    app.open_chat = Some(id.into());
    app.typing.clear();
    app.scroll_to_bottom = true;
}

/// A motion photo with its clip downloaded. `playing` plays it in the bubble.
pub(in crate::demo) fn motion_sample(app: &mut App, playing: bool) {
    let id = SAMPLES[0].id;
    let dir = app.dirs.media_cache_dir();
    let mut media = media(
        "image/jpeg",
        stock::LAUNCH.bytes.len() as u64,
        Some(stock::LAUNCH.width),
        Some(stock::LAUNCH.height),
    );
    media.path = Some(stock::save_photo(&dir, stock::LAUNCH));
    let photo = Content::Image {
        caption: Some("Liftoff, as it happened".into()),
        media,
        motion: Some(crate::model::Motion {
            path: Some(stock::save(&dir, "demo-video.mp4", stock::VIDEO)),
            ..Default::default()
        }),
    };
    app.conversations.entry(id.into()).or_default().messages = vec![message(
        id,
        "demo-motion",
        false,
        crate::util::now() - 60,
        photo,
    )];
    app.open_chat = Some(id.into());
    app.motion_playing = playing.then(|| (id.into(), "demo-motion".into()));
}

/// Replaces the first chat with videos: a downloaded one, a round video
/// message of our own, and one still on WhatsApp's servers. `play` starts
/// one of them.
pub(in crate::demo) fn video_sample(app: &mut App, play: Option<&str>) {
    let id = SAMPLES[0].id;
    let now = crate::util::now();
    let dir = app.dirs.media_cache_dir();
    let path = stock::save(&dir, "demo-video.mp4", stock::VIDEO);
    let round = stock::save(&dir, "demo-note.mp4", stock::NOTE);
    let clip = |note: bool, downloaded: bool| {
        let (bytes, side, file) = if note {
            (stock::NOTE, (360, 360), &round)
        } else {
            (stock::VIDEO, (640, 360), &path)
        };
        let mut media = media("video/mp4", bytes.len() as u64, Some(side.0), Some(side.1));
        if downloaded {
            media.path = Some(file.clone());
        }
        Content::Video {
            caption: None,
            media,
            seconds: Some(stock::CLIP_SECONDS),
            gif: false,
            note,
        }
    };
    let mut rows = vec![
        message(id, "demo-note-remote", false, 0, clip(true, false)),
        message(id, "demo-video", false, 0, clip(false, true)),
        message(id, "demo-note", true, 0, clip(true, true)),
    ];
    // The one that plays comes last, so it is on screen.
    if let Some(index) = play.and_then(|play| rows.iter().position(|row| row.id == play)) {
        let playing = rows.remove(index);
        rows.push(playing);
    }
    for (index, row) in rows.iter_mut().enumerate() {
        row.thumbnail = Some(stock::thumbnail(stock::LAUNCH));
        row.timestamp = now - 300 + index as i64 * 100;
    }
    app.conversations.entry(id.into()).or_default().messages = rows;
    app.open_chat = Some(id.into());
    // Screenshots stay quiet.
    app.video.silence();
    if let Some(message) = play {
        app.actions.push(crate::model::Action::PlayVideo {
            message: message.into(),
            path: if message == "demo-note" { round } else { path },
        });
    }
}

/// Replaces the first chat with a synthetic four-picture WhatsApp album.
pub(in crate::demo) fn media_album_sample(app: &mut App, grouped: bool) {
    let chat = SAMPLES[0].id;
    let now = crate::util::now();
    // Keep the ordinary album fixture inside today's local date, including at midnight.
    let start = crate::util::day_key(now)
        .and_then(crate::util::day_bounds)
        .map_or(now - 30, |(start, _)| start);
    let at = (now - 30).max(start);
    let rows = (0..4)
        .map(|index| {
            let mut attachment =
                media("image/jpeg", 180_000 + index * 10_000, Some(900), Some(700));
            attachment.album = grouped.then(|| "demo-album".into());
            let mut row = message(
                chat,
                &format!("album-{index}"),
                false,
                at + index as i64,
                Content::Image {
                    motion: None,
                    caption: (index == 0).then(|| "Weekend references, all in one place".into()),
                    media: attachment,
                },
            );
            row.thumbnail = Some(sample_thumbnail(index as u32 + 10));
            row
        })
        .collect();
    app.conversations.entry(chat.into()).or_default().messages = rows;
    app.open_chat = Some(chat.into());
    app.scroll_to_bottom = true;
}

/// The search pane over the sample chat with the most matches for
/// `query`, listing them newest first as the archive would.
pub(in crate::demo) fn chat_search_sample(app: &mut App, query: &str) {
    let matches = |conversation: &crate::app::Conversation| -> Vec<crate::model::Message> {
        conversation
            .messages
            .iter()
            .rev()
            .filter(|message| message.text_matching(query).is_some())
            .cloned()
            .collect()
    };
    let Some((chat, hits)) = app
        .conversations
        .iter()
        .map(|(chat, conversation)| (chat.clone(), matches(conversation)))
        .max_by_key(|(chat, hits)| (hits.len(), std::cmp::Reverse(chat.clone())))
    else {
        return;
    };
    app.open_chat = Some(chat);
    app.chat_search_open = true;
    app.chat_search = query.into();
    app.chat_search_hits = hits;
}

/// Opens the info panel on `chat`, listed from the sample's own messages:
/// the demo has no worker to answer for the archive.
pub(in crate::demo) fn info_sample(app: &mut App, chat: &str, view: InfoView) {
    let rows = app
        .conversations
        .get(chat)
        .map(|conversation| conversation.messages.clone())
        .unwrap_or_default();
    app.info = Some(InfoPanel {
        chat: chat.to_owned(),
        view,
    });
    app.set_info_media(ChatMedia::collect(
        chat.to_owned(),
        rows,
        crate::model::MEDIA_LIST_LIMIT,
    ));
}

/// Three local labels worn by some of the sample chats.
pub(in crate::demo) fn labels_sample(app: &mut App) {
    let label = |id: &str, name: &str, color_hex: &str, created_at| crate::model::Label {
        id: id.to_owned(),
        name: name.to_owned(),
        color_hex: color_hex.to_owned(),
        created_at,
    };
    app.labels = vec![
        label("label-work", "Work", "#3b82f6", 1),
        label("label-family", "Family", "#22c55e", 2),
        label("label-follow-up", "Follow up", "#f97316", 3),
    ];
    let worn: [(usize, &[&str]); 5] = [
        (0, &["label-work", "label-follow-up"]),
        (1, &["label-work"]),
        (2, &["label-follow-up"]),
        (4, &["label-family"]),
        (6, &["label-work"]),
    ];
    for (index, labels) in worn {
        if let Some(chat) = app
            .chats
            .iter_mut()
            .find(|chat| chat.id == SAMPLES[index].id)
        {
            chat.labels = labels.iter().map(|id| (*id).to_owned()).collect();
        }
    }
}

/// A synthetic dusk gradient as the wallpaper image, shown at once. The file
/// is never written: the sample hands the decoded image over directly.
/// Sets the demo password ("demo-password") and locks.
pub(in crate::demo) fn app_lock_sample(app: &mut App) {
    app.settings.app_lock_hash = Some(crate::app_lock::verifier("demo-password"));
    app.lock_app();
}

pub(in crate::demo) fn wallpaper_image_sample(app: &mut App) {
    let (width, height) = (1600usize, 1000usize);
    let pixels = (0..height)
        .flat_map(|y| {
            (0..width).map(move |x| {
                let across = x as f32 / width as f32;
                let down = y as f32 / height as f32;
                let sun =
                    (1.0 - ((across - 0.7).powi(2) + (down - 0.35).powi(2)).sqrt() * 3.0).max(0.0);
                egui::Color32::from_rgb(
                    (40.0 + 150.0 * down + 60.0 * sun) as u8,
                    (50.0 + 60.0 * down + 50.0 * sun) as u8,
                    (110.0 - 40.0 * down + 20.0 * sun) as u8,
                )
            })
        })
        .collect();
    let image = egui::ColorImage::new([width, height], pixels);
    let path = app.dirs.wallpaper_file("png");
    app.wallpaper_image.show_now(&path, image);
    app.account_mut().settings.wallpaper_image = Some(path);
}

/// Sample stars, and the left panel that lists them. `menu` keeps one row's
/// own context menu open, so a screenshot and a layout test can see it.
pub(in crate::demo) fn starred_sample(app: &mut App, menu: Option<&str>) {
    let chat = SAMPLES[0].id.to_owned();
    let starred = app.conversations[&chat]
        .messages
        .iter()
        .find(|row| row.id == "ada-link")
        .cloned()
        .expect("the sample link message");
    app.stars
        .insert(chat.clone(), [starred.id.clone()].into_iter().collect());
    app.starred = vec![crate::archive::Starred {
        message: starred,
        starred_at: crate::util::now(),
    }];
    app.show_starred = true;
    app.open_list_menu = menu.map(|id| (chat, id.to_owned()));
}

/// Configures synthetic offline demo states and appearance for tests and screenshots.
/// Audio fixtures vary voice-note and forwarding metadata independently without playback.

const PHONE_MENU_SAMPLE: &str = "Call +1 (555) 010-2040 to arrange the pickup.";

pub(in crate::demo) fn phone_menu_sample(app: &mut App) {
    let Some(row) = app
        .conversations
        .get_mut(SAMPLES[0].id)
        .and_then(|conversation| conversation.message_mut("ada-link"))
    else {
        return;
    };
    row.content = Content::text(PHONE_MENU_SAMPLE);
    row.from_me = false;
    app.open_chat = Some(SAMPLES[0].id.into());
    app.scroll_to_bottom = true;
}

pub fn phone_menu_popup_id() -> egui::Id {
    let start = PHONE_MENU_SAMPLE.find('+').unwrap();
    let end = start + "+1 (555) 010-2040".len();
    crate::ui::conversation::bubble_id(SAMPLES[0].id, "ada-link")
        .with(("phone-link", start, end, 0usize))
        .with("popup")
}

/// Three pinned messages in the first sample chat: their lines under the
/// header, their marks on the bubbles, and the notice each pin leaves in the
/// transcript. Plain text, a long line that gets cut, and emoji, so one
/// capture covers all three.
pub(in crate::demo) fn pin_sample(app: &mut App) {
    let chat = SAMPLES[0].id;
    let now = crate::util::now();
    // Each pin is made just after the message it names, and the list is handed
    // over newest first, the way `chat_pins` reads it. The notices then belong
    // one above each pinned message, rather than all at the end of the
    // transcript, which is what the ordering bug looked like.
    let sample = [
        (
            "ada-link",
            "btw I made my own Spotify app from scratch! https://spotifast.rocks/",
            2,
        ),
        ("ada-reply", "Listened, agreed on all three points.", 2),
        ("ada-emoji", "😂🎉", 2),
    ];
    let mut rows = Vec::new();
    for (id, text, after) in sample {
        let sent_at = app
            .conversations
            .get(chat)
            .and_then(|conversation| conversation.message(id))
            .map_or(now, |message| message.timestamp);
        app.pins.entry(chat.into()).or_default().insert(id.into());
        rows.push(crate::archive::Pinned {
            chat: chat.into(),
            id: id.into(),
            pinned_at: sent_at + after,
            expires_at: sent_at + 7 * 24 * 60 * 60,
            text: text.into(),
            from_me: true,
            sent_at,
            pinner: crate::archive::Pinner {
                by_me: true,
                sender: String::new(),
            },
        });
    }
    app.chat_pins.insert(chat.into(), rows);
}

/// A request to open `message`'s menu, in the chat that holds it.
pub(in crate::demo) fn message_menu(app: &App, message: &str) -> Option<(crate::model::ChatId, String)> {
    app.conversations
        .iter()
        .find(|(_, conversation)| conversation.message(message).is_some())
        .map(|(chat, _)| (chat.clone(), message.to_owned()))
}

pub(in crate::demo) fn unlink(app: &mut App) {
    app.chats.clear();
    app.conversations.clear();
    app.open_chat = None;
    app.me = None;
}

/// Builds synthetic history rows spanning multiple dates for the scrolling-date demo.
pub(in crate::demo) fn history_date_sample(app: &mut App) {
    let chat = SAMPLES[0].id;
    let base = crate::util::now() - 3 * 86_400;
    let conversation = app.conversations.entry(chat.into()).or_default();
    conversation.messages = (0..90)
        .map(|index| {
            message(
                chat,
                &format!("history-date-{index}"),
                index % 2 == 0,
                base + (index / 30) * 86_400 + (index % 30) * 60,
                Content::text(format!(
                    "Reference note {} for the design review",
                    index + 1
                )),
            )
        })
        .collect();
    conversation.complete = true;
    app.open_chat = Some(chat.into());
    app.scroll_to_bottom = false;
    app.scroll_anchor = Some("history-date-45".into());
}

pub(in crate::demo) fn sample_qr() -> String {
    "2@P0wCq0m3R7bC5w8kJgyEUvE8g4mR6qJ1u5o0dQ+K0nH1Lf6xw1GZrJH9fdQmKX3xJfN0oT2XQ5YV8W2v4u7aV1I=,\
     Q9Y8x7W6v5U4t3S2r1Q0p9O8n7M6l5K4j3I2h1G0f9E8d7C6b5A4z3Y2x1W0=,K8j7H6g5F4d3S2a1Q0w9E8r7T6y5U4i3O2p1L0k9J8h7G6f5D4s3A2z1X0c9V8=,\
     v7B6n5M4k3J2h1G0f9D8s7A6z5X4c3V2b1N0m9L8k7J6h5G4f3D2s1A0q9W8e7R6="
        .to_owned()
}

/// Names of all sample chats.
pub fn sample_ids() -> Vec<&'static str> {
    SAMPLES.iter().map(|sample| sample.id).collect()
}

/// Puts a synthetic call on screen, for the call previews and their layout test.
///
/// Demo mode has no engine, no peer, and no camera, so the surface is handed the same snapshot a
/// real call publishes, filled in by hand: an invented call id, one of the sample chats, and a
/// picture that is plainly a test pattern rather than anybody's room. `incoming` is the call
/// waiting to be accepted; otherwise the call is one that has been up for a few minutes.
/// Calls across the sample chats: answered, missed, declined and unanswered,
/// voice and video, one in a group.
pub(in crate::demo) fn call_entries(now: i64) -> Vec<Message> {
    use crate::model::CallStatus;
    let call = |chat: &str, id: &str, from_me: bool, minutes: i64, video, status, duration| {
        message(
            chat,
            &format!("{}{id}", crate::model::CALL_ENTRY_PREFIX),
            from_me,
            now - minutes * 60,
            Content::Call {
                video,
                status,
                duration,
                group: false,
                participants: None,
            },
        )
    };
    let mut entries = vec![
        call(
            SAMPLES[0].id,
            "ada-1",
            false,
            1,
            false,
            CallStatus::Missed,
            0,
        ),
        // Two missed calls in a row fold into one history row.
        call(
            SAMPLES[0].id,
            "ada-1b",
            false,
            3,
            false,
            CallStatus::Missed,
            0,
        ),
        call(
            SAMPLES[0].id,
            "ada-2",
            true,
            5,
            true,
            CallStatus::Answered,
            754,
        ),
        call(
            SAMPLES[0].id,
            "ada-3",
            false,
            70,
            false,
            CallStatus::Answered,
            221,
        ),
        call(
            SAMPLES[2].id,
            "grace",
            true,
            300,
            false,
            CallStatus::NoAnswer,
            0,
        ),
        call(
            SAMPLES[3].id,
            "katherine",
            false,
            1500,
            true,
            CallStatus::Declined,
            0,
        ),
        call(
            SAMPLES[5].id,
            "margaret",
            true,
            3000,
            false,
            CallStatus::Answered,
            3725,
        ),
    ];
    let mut group = call(
        SAMPLES[1].id,
        "group",
        false,
        600,
        true,
        CallStatus::Missed,
        0,
    );
    group.sender = SAMPLES[2].id.to_owned();
    if let Content::Call {
        group,
        participants,
        ..
    } = &mut group.content
    {
        *group = true;
        // Four people were on it, so the history row shows a count.
        *participants = Some(4);
    }
    entries.push(group);
    for entry in &mut entries {
        entry.status = Delivery::None;
    }
    entries
}

/// Opens Rust Berlin with a run of call entries at its end, one of each
/// kind a group's transcript files, for the `call-bubbles` page. They are
/// the newest messages, so they share one screen.
pub(in crate::demo) fn call_bubbles_sample(app: &mut App) {
    use crate::model::CallStatus;
    let chat = SAMPLES[1].id;
    let now = crate::util::now();
    let entries = [
        // (sender, minutes ago, video, status, seconds)
        (
            Some(("491701111111@s.whatsapp.net", "Jonas")),
            12,
            true,
            CallStatus::Answered,
            2_173,
        ),
        (None, 10, true, CallStatus::NoAnswer, 0),
        (
            Some(("491702222222@s.whatsapp.net", "Mira")),
            8,
            false,
            CallStatus::Answered,
            36,
        ),
        (None, 6, false, CallStatus::Answered, 754),
        (
            Some(("491703333333@s.whatsapp.net", "Tom")),
            4,
            false,
            CallStatus::Missed,
            0,
        ),
        (
            Some(("491701111111@s.whatsapp.net", "Jonas")),
            2,
            true,
            CallStatus::Declined,
            0,
        ),
    ];
    let Some(conversation) = app.conversations.get_mut(chat) else {
        return;
    };
    for (index, (sender, minutes, video, status, duration)) in entries.into_iter().enumerate() {
        let mut entry = message(
            chat,
            &format!("{}bubble-{index}", crate::model::CALL_ENTRY_PREFIX),
            sender.is_none(),
            now - minutes * 60,
            Content::Call {
                video,
                status,
                duration,
                group: true,
                // A chat's own call entry keeps to its title and length.
                participants: None,
            },
        );
        if let Some((id, name)) = sender {
            entry.sender = id.to_owned();
            entry.sender_name = Some(name.to_owned());
        }
        entry.status = Delivery::None;
        conversation.messages.push(entry);
    }
    conversation
        .messages
        .sort_by_key(|message| message.timestamp);
    app.open_chat = Some(chat.to_owned());
    app.scroll_to_bottom = true;
}

pub fn call_sample(app: &mut App, incoming: bool, video: bool) {
    let chat = SAMPLES[0].id;
    app.call = Some(CallUpdate {
        generation: 1,
        chat: chat.to_owned(),
        direction: if incoming {
            CallDirection::Incoming
        } else {
            CallDirection::Outgoing
        },
        video,
        phase: if incoming {
            CallPhase::Incoming
        } else {
            CallPhase::Active
        },
        // A call already up for three minutes and forty-one seconds, so the previews show the
        // duration the way a real one counts it.
        started: (!incoming)
            .then(|| std::time::Instant::now() - std::time::Duration::from_secs(221)),
        muted: false,
        camera_on: video,
        remote_video: video && !incoming,
        video_requested: false,
        outcome: None,
        peer_audio: None,
        lost_devices: Vec::new(),
        microphone: None,
        speaker: None,
        camera: None,
        group: None,
    });
    app.call_account = Some(app.account().id.clone());
    if video && !incoming {
        app.call_remote_frame = Some(std::sync::Arc::new(stock_frame(stock::SPACEWALK, 720)));
        app.call_local_frame = Some(std::sync::Arc::new(stock_frame(stock::DUSK, 320)));
    }
}

/// A call in the Rust Berlin group, started by Jonas: Mira, Tom and Ada are
/// on it, and Grace was asked and has not joined.
pub fn group_call_sample(app: &mut App, incoming: bool, video: bool) {
    call_sample(app, incoming, video);
    let roster = [
        ("491701111111@s.whatsapp.net", true),
        ("491702222222@s.whatsapp.net", true),
        ("491703333333@s.whatsapp.net", true),
        (SAMPLES[0].id, true),
        (SAMPLES[2].id, false),
    ];
    // Who sends a picture on a video call, and which stand-in it is.
    let cameras = [
        (roster[0].0, stock::VENUE),
        (roster[1].0, stock::SPACEWALK),
        (roster[3].0, stock::LAUNCH),
    ];
    let sending = |id: &str| video && cameras.iter().any(|(camera, _)| *camera == id);
    if let Some(call) = app.call.as_mut() {
        call.chat = SAMPLES[1].id.to_owned();
        call.remote_video = false;
        call.group = Some(crate::calls::GroupCall {
            link: false,
            caller: Some(roster[0].0.to_owned()),
            participants: roster
                .iter()
                .map(|(id, joined)| crate::calls::Participant {
                    id: (*id).to_owned(),
                    joined: *joined,
                    video: sending(id),
                })
                .collect(),
        });
    }
    app.call_remote_frame = None;
    if video && !incoming {
        for (id, photo) in cameras {
            app.call_member_frames
                .insert(id.to_owned(), std::sync::Arc::new(stock_frame(photo, 360)));
        }
    }
}

/// A stock picture as a video frame no taller than `height`: the demo's
/// stand-in for a camera, with no person a real call could show.
pub(in crate::demo) fn stock_frame(photo: stock::Photo, height: u32) -> egui::ColorImage {
    let picture = image::load_from_memory(photo.bytes)
        .expect("the demo pictures decode")
        .resize(height * 2, height, image::imageops::FilterType::Triangle)
        .to_rgba8();
    egui::ColorImage::from_rgba_unmultiplied(
        [picture.width() as usize, picture.height() as usize],
        picture.as_raw(),
    )
}
