//! Offline sample data for screenshots, recorded tours, and headless UI tests.

pub mod stock;
mod flags;
mod flags_extra;
mod samples;
pub mod tour;

pub use flags::apply_flags;
pub use samples::{call_sample, group_call_sample, phone_menu_popup_id, sample_ids};
pub(super) use samples::*;

#[cfg(test)]
mod focus_trace;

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

pub(super) const ME: &str = "15550001111@s.whatsapp.net";
/// Family, the sample group we run.
pub(super) const FAMILY: &str = "120363098765432109@g.us";
/// A member of every sample group.
pub(super) const JONAS: &str = "491701111111@s.whatsapp.net";
/// A contact in no group, offered by Add members.
pub(super) const DOROTHY: &str = "12025550137@s.whatsapp.net";
/// A made-up invite link for the sample group.
pub(super) const DEMO_INVITE_LINK: &str = "https://chat.whatsapp.com/DemoFamilyInvite2026";

pub(super) struct Sample {
    id: &'static str,
    name: &'static str,
    minutes_ago: i64,
    unread: u32,
    pinned: bool,
    muted: bool,
    archived: bool,
    locked: bool,
    lines: &'static [(bool, &'static str)],
}

/// A small JPEG attachment preview: one of the stock pictures, by `seed`.
pub fn sample_thumbnail(seed: u32) -> Vec<u8> {
    stock::thumbnail_for(seed)
}

/// A small street-map picture standing in for a location's map preview.
pub(super) fn sample_map() -> Vec<u8> {
    let (width, height) = (208u32, 120u32);
    let image = image::RgbImage::from_fn(width, height, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let river = (y - (60 + (x - 104) * (x - 104) / 180)).abs() < 5;
        let park = (130..185).contains(&x) && (12..44).contains(&y);
        let road = (x - 70).abs() < 3 || (y - 88).abs() < 3 || (x + y - 190).abs() < 3;
        let street = x % 34 == 0 || y % 26 == 0;
        image::Rgb(if road {
            [250, 214, 120]
        } else if river {
            [158, 196, 230]
        } else if park {
            [190, 222, 170]
        } else if street {
            [255, 255, 255]
        } else {
            [236, 232, 222]
        })
    });
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 85);
    let _ = encoder.encode_image(&image);
    bytes
}

pub(super) const SAMPLES: &[Sample] = &[
    Sample {
        id: "393331234567@s.whatsapp.net",
        name: "Ada Lovelace",
        minutes_ago: 3,
        unread: 2,
        pinned: true,
        muted: false,
        archived: false,
        locked: false,
        lines: &[
            (false, "Did the analytical engine build finish?"),
            (true, "Yes! It compiles on stable now, no nightly needed."),
            (
                false,
                "That is wonderful news. Send me the branch when you can.",
            ),
            (
                false,
                "Also: https://en.wikipedia.org/wiki/Analytical_engine for the bedtime reading 😄",
            ),
        ],
    },
    Sample {
        id: "120363012345678901@g.us",
        name: "Rust Berlin",
        minutes_ago: 25,
        unread: 14,
        pinned: false,
        muted: true,
        archived: false,
        locked: false,
        lines: &[
            (false, "Anyone at the meetup tonight?"),
            (true, "I'll be there around 19:00"),
            (false, "Same. Bringing the egui demo"),
            (false, "Save me a seat 🙏"),
        ],
    },
    Sample {
        id: "441632960123@s.whatsapp.net",
        name: "Grace Hopper",
        minutes_ago: 90,
        unread: 0,
        pinned: false,
        muted: false,
        archived: false,
        locked: false,
        lines: &[
            (true, "Found the bug. It was a moth."),
            (false, "Literally?"),
            (true, "Literally. Taped it into the logbook."),
        ],
    },
    Sample {
        id: "4915112345678@s.whatsapp.net",
        name: "Katherine Johnson",
        minutes_ago: 60 * 26,
        unread: 0,
        pinned: false,
        muted: false,
        archived: false,
        locked: false,
        lines: &[
            (false, "Talk is cheap. Show me the code."),
            (true, "Pushed 😌"),
        ],
    },
    Sample {
        id: "120363098765432109@g.us",
        name: "Family",
        minutes_ago: 60 * 50,
        unread: 0,
        pinned: false,
        muted: false,
        archived: false,
        locked: false,
        lines: &[
            (false, "Dinner on Sunday at 13:00?"),
            (true, "We'll be there"),
            (false, "Bring the good bread 🥖"),
        ],
    },
    Sample {
        id: "14155550199@s.whatsapp.net",
        name: "Margaret Hamilton",
        minutes_ago: 60 * 24 * 4,
        unread: 0,
        pinned: false,
        muted: false,
        archived: false,
        locked: false,
        lines: &[
            (false, "The landing software held up."),
            (true, "Never doubted it."),
        ],
    },
    Sample {
        id: "120363011122233344@g.us",
        name: "Section 8 Berlin",
        minutes_ago: 60 * 5,
        unread: 0,
        pinned: false,
        muted: false,
        archived: false,
        locked: false,
        lines: &[
            (
                false,
                "*ARTIST CARE Timetable*\n\n20:00 – 21:00 @491701111111 (no pronouns)\n21:00 – 23:00 Melissa (she/they)\n23:00 – 07:00 @491703333333 (she/her)",
            ),
            (
                false,
                "We'd really appreciate if you could take 3 minutes to check out our *vision & values*. It helps set the tone for a smooth and healthy collaboration 💜\nsection8berlin.com\n\nIn the next days we will drop some more information🔥\n* Guestlist\n* Dresscode\n* Coatcheck",
            ),
        ],
    },
    Sample {
        id: "972501234567@s.whatsapp.net",
        name: "Yael",
        minutes_ago: 60 * 3,
        unread: 1,
        pinned: false,
        muted: false,
        archived: false,
        locked: true,
        lines: &[(false, "הכלב הגדול קפץ"), (true, "OK הכלב end")],
    },
    Sample {
        id: "33612345678@s.whatsapp.net",
        name: "Dentist",
        minutes_ago: 60 * 24 * 12,
        unread: 0,
        pinned: false,
        muted: false,
        archived: true,
        locked: false,
        lines: &[(false, "Reminder: your appointment is on Tuesday at 9:30.")],
    },
    Sample {
        id: "120363055566677788@newsletter",
        name: "Rust Weekly",
        minutes_ago: 60 * 8,
        unread: 0,
        pinned: false,
        muted: false,
        archived: false,
        locked: false,
        lines: &[(false, "A new client build is out.")],
    },
];

/// Builds synthetic attachment metadata for media-state and album regression tests.
pub(super) fn media(mime: &str, size: u64, width: Option<u32>, height: Option<u32>) -> Media {
    Media {
        mime: mime.to_owned(),
        size,
        width,
        height,
        album: None,
        path: None,
        state: Default::default(),
    }
}

/// Generates a speech-like demo waveform.
pub(super) fn demo_waveform() -> Vec<u8> {
    (0..crate::voice::BARS)
        .map(|index| {
            let t = index as f32 * 0.55;
            (18.0 + 70.0 * (t.sin() * (t * 0.37).cos()).abs()) as u8
        })
        .collect()
}

/// Synthetic mixed-direction lines for the `rtl-self` page, one message each.
///
/// They cover neutrals, numbers, brackets, embedded Latin, a repeated-letter
/// word pair, bold, a link, emoji inside Hebrew and Arabic paragraphs,
/// Arabic lam ligatures in a line long enough to wrap, and Hebrew sentences,
/// one of them with Latin and numbers in it, that wrap too.
pub const RTL_SELF_CHAT: [&str; 4] = [
    "בדיקת RTL בלבד\nסער + מירון = ❤️\nשלום ❤️ עולם\nשלום (test 123) עולם!\nשלום 12:34, מחיר 50₪.\nHello שלום עולם world ❤️\nمرحبا بالعالم ❤️ (123)\nשלום 👨‍👩‍👧‍👦 עולם",
    "שלום!\nשלום 123\nHello שלום עולם end\nאב גד בא\nשלום (עולם)\nשלום *עולם* !\nשלום https://example.com עולם",
    "إلى السطر التالي\nالله أكبر، لا بأس 🌙\nهذا نص عربي طويل يختبر ترتيب الأسطر عندما تلتف الكلمات داخل فقاعة رسالة ضيقة إلى السطر التالي",
    "הכלב הגדול קפץ מעל החתול והמשיך לרוץ לאורך כל הרחוב עד שהגיע אל הגינה השקטה שליד הבית, ושם נשכב לנוח בצל העץ\nקבענו ב-18:30 ליד ה-Central Park, אל תשכח להביא את ה-laptop ואת המטען כי הפגישה תהיה ארוכה",
];

/// Numbers inside right-to-left text on the `rtl` page: Arabic-Indic and
/// European digits, a time, and a phone number, each reading left to right.
const RTL_NUMBERS: &str = "لدي ٤٥ رسالة، الساعة ١٢:٣٠\nعندي 45 رسالة\nاتصل على +00 (00) 00000-0000";

pub(super) fn message(chat: &str, id: &str, from_me: bool, timestamp: i64, content: Content) -> Message {
    Message {
        id: id.to_owned(),
        chat: chat.to_owned(),
        sender: if from_me {
            ME.to_owned()
        } else {
            chat.to_owned()
        },
        sender_name: None,
        from_me,
        timestamp,
        content,
        status: if from_me {
            Delivery::Read
        } else {
            Delivery::None
        },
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

/// Writes sample attachments and generated profile pictures to disk.
fn plant_avatars(app: &mut App) {
    let dir = app.dirs.avatar_cache_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let mut everyone: Vec<String> = sample_ids().iter().map(|id| (*id).to_owned()).collect();
    everyone.push(ME.to_owned());
    everyone.extend(app.contacts.keys().cloned());
    for chat in &app.chats {
        everyone.extend(chat.participants.iter().cloned());
    }
    for id in everyone {
        let kind = if id.ends_with("@g.us") {
            "group"
        } else {
            "person"
        };
        let name = format!("demo-{kind}-{}.jpg", crate::util::hue(&id) as u32);
        if let Some(picture) = stock::avatar(&id) {
            app.adopt_avatar(&id, stock::save(&dir, &name, picture));
            continue;
        }
        let path = dir.join(name);
        if !path.exists() {
            let picture = painted_avatar(&id);
            if picture.save(&path).is_err() {
                continue;
            }
        }
        app.adopt_avatar(&id, path);
    }
}

/// Generates one 128-pixel id-colored profile picture, for the chats
/// without a stock one.
pub(super) fn painted_avatar(id: &str) -> image::RgbImage {
    let hue = crate::util::hue(id);
    let motif = (crate::util::hue(&format!("motif-{id}")) as u32) % 4;
    let side = 128u32;
    image::RgbImage::from_fn(side, side, |px, py| {
        let x = px as f32 / side as f32;
        let y = py as f32 / side as f32;
        match motif {
            0 => {
                // Landscape.
                let sky = tint(hue, 0.35, 0.92 - y * 0.25);
                let sun = ((x - 0.68) * (x - 0.68) + (y - 0.30) * (y - 0.30)).sqrt() < 0.13;
                let near = y > 0.62 + (x - 0.30).abs() * 0.9;
                let far = y > 0.55 + (x - 0.75).abs() * 1.1;
                if near {
                    tint(hue, 0.45, 0.35)
                } else if far {
                    tint(hue, 0.40, 0.5)
                } else if sun {
                    tint(hue + 40.0, 0.55, 0.95)
                } else {
                    sky
                }
            }
            1 => {
                // Portrait silhouette.
                let head = ((x - 0.5) * (x - 0.5) + (y - 0.40) * (y - 0.40)).sqrt() < 0.17;
                let shoulders = {
                    let dx = (x - 0.5) / 0.34;
                    let dy = (y - 1.02) / 0.42;
                    dx * dx + dy * dy < 1.0
                };
                if head || shoulders {
                    tint(hue, 0.40, 0.38)
                } else {
                    tint(hue, 0.30, 0.88 - y * 0.15)
                }
            }
            2 => {
                // Overlapping circles.
                let a = ((x - 0.35) * (x - 0.35) + (y - 0.38) * (y - 0.38)).sqrt() < 0.26;
                let b = ((x - 0.66) * (x - 0.66) + (y - 0.62) * (y - 0.62)).sqrt() < 0.30;
                match (a, b) {
                    (true, true) => tint(hue + 60.0, 0.55, 0.55),
                    (true, false) => tint(hue + 30.0, 0.50, 0.70),
                    (false, true) => tint(hue - 20.0, 0.50, 0.62),
                    _ => tint(hue, 0.28, 0.90),
                }
            }
            _ => {
                // Leaf silhouette.
                let leaf = {
                    let dx = (x - 0.5) / 0.24;
                    let dy = (y - 0.48) / 0.36;
                    let lean = dx + dy * 0.5;
                    lean * lean + dy * dy < 1.0
                };
                let stem = (x - 0.52).abs() < 0.02 && y > 0.45 && y < 0.92;
                if leaf || stem {
                    tint(hue + 90.0, 0.45, 0.45)
                } else {
                    tint(hue, 0.25, 0.90 - y * 0.10)
                }
            }
        }
    })
}

/// Converts HSV to pixel color.
fn tint(hue: f32, saturation: f32, value: f32) -> image::Rgb<u8> {
    let hue = hue.rem_euclid(360.0) / 60.0;
    let chroma = value * saturation;
    let second = chroma * (1.0 - (hue % 2.0 - 1.0).abs());
    let (r, g, b) = match hue as u32 {
        0 => (chroma, second, 0.0),
        1 => (second, chroma, 0.0),
        2 => (0.0, chroma, second),
        3 => (0.0, second, chroma),
        4 => (second, 0.0, chroma),
        _ => (chroma, 0.0, second),
    };
    let base = value - chroma;
    image::Rgb([
        ((r + base) * 255.0) as u8,
        ((g + base) * 255.0) as u8,
        ((b + base) * 255.0) as u8,
    ])
}

pub(super) fn sample_files(app: &App) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = app.dirs.media_cache_dir();
    let photo = stock::save_photo(&dir, stock::SPACEWALK);
    let sticker = stock::save(&dir, "demo-sticker.webp", stock::ANIMATED_STICKER);
    (photo, sticker)
}

/// Loads the sample account and opens its first chat.
pub fn populate(app: &mut App) {
    app.backend.set_offline(true);
    // With no backend to answer them, the interface's commands are answered
    // here instead.
    app.backend.record_demo_commands();
    // Demo mode has no backend to handle downloads.
    app.account_mut().settings.auto_download = false;
    app.link = LinkStatus::Connected;
    app.blocklist.ids = Some(Default::default());
    app.me = Some(ME.to_owned());
    app.me_name = Some("Carmine".to_owned());
    app.chats.clear();
    app.conversations.clear();
    let now = crate::util::now();
    let group_members = [
        ("491701111111@s.whatsapp.net", "Jonas"),
        ("491702222222@s.whatsapp.net", "Mira"),
        ("491703333333@s.whatsapp.net", "Tom"),
    ];
    for (id, name) in group_members {
        app.contacts.insert(
            id.to_owned(),
            Contact {
                id: id.to_owned(),
                full_name: Some(name.to_owned()),
                first_name: None,
                push_name: None,
            },
        );
    }
    // Include a contact without a chat for search results.
    app.contacts.insert(
        "12025550137@s.whatsapp.net".to_owned(),
        Contact {
            id: "12025550137@s.whatsapp.net".to_owned(),
            full_name: Some("Dorothy Vaughan".to_owned()),
            first_name: None,
            push_name: None,
        },
    );
    for sample in SAMPLES {
        let mut chat = Chat::new(sample.id.to_owned(), sample.name.to_owned());
        chat.last_activity = now - sample.minutes_ago * 60;
        chat.unread = sample.unread;
        // Two favorites, in the phone's order rather than by recency.
        chat.favorite = matches!(sample.name, "Ada Lovelace" | "Margaret Hamilton");
        chat.favorite_position = u32::from(sample.name == "Ada Lovelace");
        // One chat carries the empty dot, so the sample shows both marks.
        chat.marked_unread = sample.name == "Grace Hopper";
        chat.pinned = sample.pinned;
        chat.pinned_at = if sample.pinned {
            (now - sample.minutes_ago * 60) * 1000
        } else {
            0
        };
        chat.muted_until = sample.muted.then_some(0);
        chat.archived = sample.archived;
        chat.locked = sample.locked;
        // Someone in Rust Berlin mentioned us among its unread messages.
        if sample.name == "Rust Berlin" {
            chat.unread_mention = Some(format!("{}-2", sample.id));
        }
        let mut conversation = Conversation {
            complete: true,
            requested: true,
            // Demo mode has no phone connection.
            phone_exhausted: true,
            ..Default::default()
        };
        let count = sample.lines.len() as i64;
        for (index, (from_me, text)) in sample.lines.iter().enumerate() {
            let timestamp = chat.last_activity - (count - index as i64 - 1) * 60 * 7;
            let mut row = message(
                sample.id,
                &format!("{}-{index}", sample.id),
                *from_me,
                timestamp,
                Content::text(*text),
            );
            if chat.is_group() && !from_me {
                let (sender, name) = group_members[index % group_members.len()];
                row.sender = sender.to_owned();
                row.sender_name = Some(name.to_owned());
                row.mentions = group_members
                    .iter()
                    .map(|(id, _)| MentionRef {
                        user: id.split('@').next().unwrap_or_default().to_owned(),
                        id: (*id).to_owned(),
                    })
                    .collect();
            }
            conversation.messages.push(row);
        }
        if chat.is_group() {
            chat.participants = group_members
                .iter()
                .map(|(id, _)| (*id).to_owned())
                .chain(std::iter::once(ME.to_owned()))
                .collect();
            chat.read_only = sample.name == "Section 8 Berlin";
            // Rust Berlin lets every member edit its info, Family is locked
            // but we are an admin, and Section 8 Berlin is locked for us.
            chat.info_locked = Some(sample.name != "Rust Berlin");
            chat.admin = sample.name == "Family";
            // Family is ours to run, with Mira as a second admin; Rust Berlin
            // lets its members add people and share its link; Section 8
            // Berlin is Tom's announcement group.
            chat.group_settings = Some(match sample.name {
                "Family" => crate::model::GroupSettings {
                    approval: true,
                    admins: vec![ME.to_owned(), group_members[1].0.to_owned()],
                    super_admins: vec![ME.to_owned()],
                    ..Default::default()
                },
                "Rust Berlin" => crate::model::GroupSettings {
                    members_add: true,
                    members_share_link: true,
                    admins: vec![group_members[0].0.to_owned()],
                    super_admins: vec![group_members[0].0.to_owned()],
                    ..Default::default()
                },
                _ => crate::model::GroupSettings {
                    announce: true,
                    admins: vec![group_members[2].0.to_owned()],
                    super_admins: vec![group_members[2].0.to_owned()],
                    ..Default::default()
                },
            });
            chat.group_description = Some(if sample.name == "Rust Berlin" {
                "Rust meetups in Berlin 🦀\nShare projects, ask questions, and help each other learn.\nNext meetup: Thursday at 19:00.".to_owned()
            } else {
                String::new()
            });
        }
        chat.last = conversation
            .messages
            .last()
            .map(|last| crate::model::LastMessage {
                labelled: last.content.labelled(),
                from_me: last.from_me,
                sender: last.sender.clone(),
                sender_name: last.sender_name.clone(),
                summary: last.summary(),
                full: last.content.full_summary(),
                status: last.status,
            });
        app.conversations.insert(sample.id.to_owned(), conversation);
        app.chats.push(chat);
    }

    plant_avatars(app);
    // Cover every supported bubble type in the first chat.
    let (photo, sticker) = sample_files(app);
    let ada = SAMPLES[0].id;
    let base = app.chats[0].last_activity;
    let older = base - 60 * 60 * 30;
    // Put representative messages at the end for screenshots.
    let latest = vec![
        {
            let mut row = message(
                ada,
                "ada-photo",
                false,
                base + 30,
                Content::Image {
                    motion: None,
                    caption: Some("The difference engine, finally assembled".into()),
                    media: media(
                        "image/jpeg",
                        1_843_201,
                        Some(stock::ENGINE.width),
                        Some(stock::ENGINE.height),
                    ),
                },
            );
            row.thumbnail = Some(stock::thumbnail(stock::ENGINE));
            row.reactions.push(Reaction {
                sender: ME.into(),
                from_me: true,
                emoji: "❤️".into(),
            });
            row.reactions.push(Reaction {
                sender: ada.into(),
                from_me: false,
                emoji: "😂".into(),
            });
            row
        },
        message(
            ada,
            "ada-doc",
            true,
            base + 60,
            Content::Document {
                media: media("application/pdf", 482_113, None, None),
                file_name: "Notes on the Engine.pdf".into(),
                caption: None,
                pages: Some(12),
            },
        ),
        {
            let mut row = message(
                ada,
                "ada-voice",
                false,
                base + 90,
                Content::Audio {
                    media: media("audio/ogg; codecs=opus", 71_002, None, None),
                    seconds: Some(42),
                    voice_note: true,
                    waveform: demo_waveform(),
                },
            );
            // The reply below says it was heard.
            row.status = Delivery::Played;
            row
        },
        message(
            ada,
            "you-voice",
            true,
            base + 95,
            Content::Audio {
                media: media("audio/ogg; codecs=opus", 24_113, None, None),
                seconds: Some(11),
                voice_note: true,
                waveform: demo_waveform(),
            },
        ),
        {
            let mut row = message(
                ada,
                "ada-reply",
                true,
                base + 120,
                Content::text("Listened, agreed on *all three* points."),
            );
            row.quoted = Some(Quoted {
                labelled: None,
                chat: None,
                id: "ada-voice".into(),
                sender: ada.into(),
                sender_name: Some("Ada Lovelace".into()),
                summary: "Voice message (0:42)".into(),
                mentions: Vec::new(),
            });
            row.edited = true;
            row.status = Delivery::Delivered;
            row
        },
        {
            let mut row = message(
                ada,
                "ada-link",
                true,
                base + 150,
                Content::Text {
                    text: "btw I made my own Spotify app from scratch! https://spotifast.rocks/".into(),
                    preview: Some(LinkPreview {
                        url: "https://spotifast.rocks/".into(),
                        title: Some("spotifast.rocks".into()),
                        description: Some("Spotify, native and fast. A lightweight Spotify client written in Rust with egui.".into()),
                    }),
                },
            );
            row.thumbnail = Some(stock::thumbnail(stock::SPOTIFAST));
            row
        },
    ];
    let extra = vec![
        {
            let mut row = message(
                ada,
                "ada-video",
                true,
                older + 60,
                Content::Video {
                    caption: None,
                    media: media("video/mp4", 820_000, Some(1280), Some(720)),
                    seconds: Some(5),
                    gif: false,
                    note: false,
                },
            );
            row.thumbnail = Some(stock::thumbnail(stock::LAUNCH));
            row
        },
        message(
            ada,
            "ada-format",
            false,
            older + 60 * 16,
            Content::text(
                "_Reading list_ for the weekend:\n* ~Babbage's memoirs~ done\n* `sketch.rs` from the repo\n> and the essay you sent 🙏\nMail me at ada@analytical.engine or see engine.rocks",
            ),
        ),
        message(
            ada,
            "ada-emoji",
            true,
            older + 60 * 17,
            Content::text("😂🎉"),
        ),
        {
            let mut row = message(
                ada,
                "ada-tall",
                false,
                older + 60 * 18,
                Content::Image {
                    motion: None,
                    caption: None,
                    media: media(
                        "image/jpeg",
                        stock::SPACEWALK.bytes.len() as u64,
                        Some(stock::SPACEWALK.width),
                        Some(stock::SPACEWALK.height),
                    ),
                },
            );
            row.forwarded = true;
            if let Content::Image { media, .. } = &mut row.content {
                media.path = Some(photo.clone());
            }
            row
        },
        {
            let mut row = message(
                ada,
                "ada-sticker",
                true,
                older + 60 * 19,
                Content::Sticker {
                    media: media(
                        "image/webp",
                        stock::ANIMATED_STICKER.len() as u64,
                        Some(256),
                        Some(256),
                    ),
                    animated: true,
                    audio: None,
                },
            );
            if let Content::Sticker { media, .. } = &mut row.content {
                media.path = Some(sticker.clone());
            }
            row
        },
        message(
            ada,
            "ada-location",
            false,
            older + 60 * 20,
            Content::Location {
                latitude: 51.5237,
                longitude: -0.1585,
                name: Some("Ada's place".into()),
                address: Some("12 St James's Square, London".into()),
            },
        ),
        {
            let mut row = message(
                ada,
                "ada-live",
                false,
                older + 60 * 21,
                Content::LiveLocation {
                    latitude: 51.5074,
                    longitude: -0.1278,
                    accuracy_m: Some(24),
                    speed_mps: Some(1.4),
                    heading_deg: Some(90),
                    sequence: 1,
                    ended: false,
                    updated: 0,
                    newer_on_phone: false,
                },
            );
            row.thumbnail = Some(sample_map());
            row
        },
        // A photo sent to be viewed once, which opens only on the phone.
        message(
            ada,
            "ada-view-once",
            false,
            older + 60 * 22,
            Content::PhoneOnly {
                view_once: true,
                live_location: false,
                once: Some(crate::model::OnceMedia::Photo),
            },
        ),
        message(ada, "ada-deleted", false, older + 60 * 25, Content::Revoked),
    ];
    let conversation = app.conversations.get_mut(ada).expect("sample chat");
    conversation.messages.splice(0..0, extra);
    conversation.messages.extend(latest);

    // Cover a group image, mentioned reply, and poll.
    let group = SAMPLES[1].id;
    let group_base = app.chats[1].last_activity;
    let (jonas, mira, tom) = (group_members[0], group_members[1], group_members[2]);
    let group_extra = vec![
        {
            let mut row = message(
                group,
                "group-photo",
                false,
                group_base + 60,
                Content::Image {
                    motion: None,
                    caption: Some("Tonight's venue, doors at 18:30".into()),
                    media: media(
                        "image/jpeg",
                        1_204_551,
                        Some(stock::VENUE.width),
                        Some(stock::VENUE.height),
                    ),
                },
            );
            row.sender = tom.0.to_owned();
            row.sender_name = Some(tom.1.to_owned());
            row.thumbnail = Some(stock::thumbnail(stock::VENUE));
            row.reactions.push(Reaction {
                sender: jonas.0.into(),
                from_me: false,
                emoji: "🔥".into(),
            });
            row.reactions.push(Reaction {
                sender: mira.0.into(),
                from_me: false,
                emoji: "🏆".into(),
            });
            row.reactions.push(Reaction {
                sender: ME.into(),
                from_me: true,
                emoji: "🔥".into(),
            });
            row
        },
        {
            let mut row = message(
                group,
                "group-reply",
                false,
                group_base + 120,
                Content::text(format!(
                    "@{} will do, front row",
                    jonas.0.split('@').next().unwrap_or_default()
                )),
            );
            row.sender = mira.0.to_owned();
            row.sender_name = Some(mira.1.to_owned());
            row.quoted = Some(Quoted {
                labelled: None,
                chat: None,
                id: format!("{group}-3"),
                sender: jonas.0.into(),
                sender_name: Some(jonas.1.into()),
                summary: "Save me a seat 🙏".into(),
                mentions: Vec::new(),
            });
            row.mentions = vec![MentionRef {
                user: jonas.0.split('@').next().unwrap_or_default().to_owned(),
                id: jonas.0.to_owned(),
            }];
            row
        },
        {
            let mut row = message(
                group,
                "group-everyone",
                true,
                group_base + 165,
                Content::text("Heading over @all"),
            );
            row.mentions = vec![crate::mentions::everyone_ref()];
            row
        },
        message(
            group,
            "group-poll",
            true,
            group_base + 180,
            Content::Poll {
                question: "Pizza after the talks?".into(),
                state: crate::model::PollState {
                    selectable: 1,
                    counts: vec![3, 2, 0],
                    selected: vec![0],
                    voters: 5,
                    can_vote: true,
                    history_complete: true,
                    ..Default::default()
                },
                options: vec!["Yes".into(), "Only if it's Neapolitan".into(), "No".into()],
            },
        ),
    ];
    app.conversations
        .get_mut(group)
        .expect("sample group")
        .messages
        .extend(group_extra);

    // Sync chat-row previews with each conversation's last message.
    // chats and conversations live on Account; Deref would treat a joint
    // borrow as one exclusive lock, so the previews are collected first.
    let previews: Vec<(crate::model::ChatId, i64, crate::model::LastMessage)> = app
        .chats
        .iter()
        .filter_map(|chat| {
            app.conversations
                .get(&chat.id)
                .and_then(|conversation| conversation.messages.last())
                .map(|last| {
                    (
                        chat.id.clone(),
                        last.timestamp,
                        crate::model::LastMessage {
                            labelled: last.content.labelled(),
                            from_me: last.from_me,
                            sender: last.sender.clone(),
                            sender_name: last.sender_name.clone(),
                            summary: last.summary(),
                            full: last.content.full_summary(),
                            status: last.status,
                        },
                    )
                })
        })
        .collect();
    for (id, activity, last) in previews {
        if let Some(chat) = app.chats.iter_mut().find(|chat| chat.id == id) {
            chat.last_activity = activity;
            chat.last = Some(last);
        }
    }
    app.typing.insert(
        SAMPLES[1].id.to_owned(),
        vec![(
            group_members[1].0.to_owned(),
            crate::model::ChatActivity::Typing,
            std::time::Instant::now(),
        )],
    );
    app.presence.insert(
        ada.to_owned(),
        Presence {
            online: true,
            last_seen: None,
        },
    );
    app.open_chat = Some(ada.to_owned());
    // Mark the open chat as read.
    if let Some(chat) = app.chats.iter_mut().find(|chat| chat.id == ada) {
        chat.unread = 0;
    }
    // The privacy rows read like a linked account, so the sample shows them
    // filled instead of disabled.
    app.account_privacy = crate::privacy::Snapshot::demo();
    // The storage rows read like a cache in use, not an empty one.
    app.storage_stats = Some(crate::model::StorageStats {
        images: 12,
        image_bytes: 8_388_608,
        videos: 3,
        video_bytes: 25_165_824,
        stickers: 18,
        sticker_bytes: 2_097_152,
        other: 4,
        other_bytes: 524_288,
    });
    app.scroll_to_bottom = true;
    app.focus_composer = false;
}

/// A WhatsApp sticker pack shared by Ada, and with `open`, its stickers in
/// the dialog that adds it.

#[allow(dead_code)]
pub(super) fn contacts_by_id(app: &App) -> HashMap<&str, &Contact> {
    app.contacts
        .iter()
        .map(|(id, contact)| (id.as_str(), contact))
        .collect()
}

#[cfg(test)]
mod tests;
