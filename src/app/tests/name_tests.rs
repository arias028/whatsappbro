use super::*;
use crate::model::{Contact, Content, Delivery, MentionRef};

fn app() -> App {
    let root = std::env::temp_dir().join(format!("whatsappbro-names-{}", std::process::id()));
    let (mut app, _events) = App::headless(AppDirs::under(&root), Settings::default());
    app.me = Some("15550001111@s.whatsapp.net".into());
    app.me_name = Some("Carmine".into());
    app.contacts.insert(
        "1@s.whatsapp.net".into(),
        Contact {
            id: "1@s.whatsapp.net".into(),
            full_name: Some("Ada Lovelace".into()),
            first_name: None,
            push_name: Some("Ada".into()),
        },
    );
    app.contacts.insert(
        "2@s.whatsapp.net".into(),
        Contact {
            id: "2@s.whatsapp.net".into(),
            full_name: None,
            first_name: None,
            push_name: Some("Bob".into()),
        },
    );
    app
}

/// WhatsApp masks the number of someone not in the contacts, and history
/// files that as the chat's name (#627, #408).
#[test]
fn a_masked_name_gives_way_to_the_number_the_id_carries() {
    let mut app = app();
    let masked = "+233\u{2219}\u{2219}\u{2219}\u{2219}\u{2219}\u{2219}42";
    let known = "233201234542@s.whatsapp.net";
    app.chats.push(Chat::new(known.into(), masked.into()));
    assert_eq!(app.display_name(known), crate::util::phone("233201234542"));
    // The number is all WhatsApp gave for a privacy id: the mask stays.
    let hidden = "167650256810092@lid";
    app.chats.push(Chat::new(hidden.into(), masked.into()));
    assert_eq!(app.display_name(hidden), masked);
}

#[test]
fn group_members_go_by_their_whole_saved_first_name() {
    let mut app = app();
    let mut chat = Chat::new("fixture@g.us".into(), "Group".into());
    for (index, full_name, first_name) in [
        (0, "My Dih", Some("My Dih")),
        (1, "Grace Hopper", Some("Grace")),
        (2, "Mary Ann Evans", None),
        (3, "Stray Name", Some("")),
    ] {
        let id = format!("1555000001{index}@s.whatsapp.net");
        app.contacts.insert(
            id.clone(),
            Contact {
                id: id.clone(),
                full_name: Some(full_name.into()),
                first_name: first_name.map(Into::into),
                push_name: None,
            },
        );
        chat.participants.push(id);
    }
    // Without a saved first name (a profile name, or a contact synced
    // before first names were kept) the line keeps the first word.
    chat.participants.push("2@s.whatsapp.net".into());
    app.contacts.get_mut("2@s.whatsapp.net").unwrap().push_name = Some("Bob Builder".into());
    assert_eq!(
        app.participant_names(&chat),
        "Bob, Grace, Mary, My Dih, Stray"
    );
    // The sender before a group's last message goes by the same name.
    assert_eq!(
        app.short_name("15550000010@s.whatsapp.net", "My Dih"),
        "My Dih"
    );
    assert_eq!(
        app.short_name("15550000011@s.whatsapp.net", "Grace Hopper"),
        "Grace"
    );
    assert_eq!(app.short_name("2@s.whatsapp.net", "~Bob Builder"), "~Bob");
    assert_eq!(
        app.short_name("3@s.whatsapp.net", "+1 555 0100"),
        "+1 555 0100"
    );
    let me = app.me.clone().unwrap();
    assert_eq!(app.short_name(&me, "You"), "You");
}

#[test]
fn the_contact_editor_opens_with_the_saved_first_name_whole() {
    let mut app = app();
    let ctx = egui::Context::default();
    let saved = |app: &mut App, id: &str, full: &str, first: Option<&str>| {
        app.contacts.insert(
            id.into(),
            Contact {
                id: id.into(),
                full_name: Some(full.into()),
                first_name: first.map(Into::into),
                push_name: None,
            },
        );
    };
    let edit = |app: &mut App, id: &str, name: &str| {
        app.apply(
            Action::EditContact {
                id: id.into(),
                name: name.into(),
            },
            &ctx,
        );
        app.contact_edit.take().expect("the editor opens")
    };
    let pair = |first: &str, last: &str| (first.to_owned(), last.to_owned());
    // #314: a first name of two words, without and with a last name.
    saved(
        &mut app,
        "15550000020@s.whatsapp.net",
        "first second",
        Some("first second"),
    );
    assert_eq!(
        edit(&mut app, "15550000020@s.whatsapp.net", "first second"),
        pair("first second", "")
    );
    saved(
        &mut app,
        "15550000021@s.whatsapp.net",
        "first second third",
        Some("first second"),
    );
    assert_eq!(
        edit(&mut app, "15550000021@s.whatsapp.net", "first second third"),
        pair("first second", "third")
    );
    // Without a saved first name the whole name stays first, so saving
    // it unchanged cannot shorten the first name to one word.
    saved(&mut app, "15550000022@s.whatsapp.net", "My Dih", None);
    assert_eq!(
        edit(&mut app, "15550000022@s.whatsapp.net", "My Dih"),
        pair("My Dih", "")
    );
    assert_eq!(
        compose_name("My Dih", ""),
        (Some("My Dih".into()), Some("My Dih".into()))
    );
}

#[test]
fn unnamed_and_cached_group_titles_share_counted_participant_names() {
    let mut app = app();
    let mut chat = Chat::new("fixture@g.us".into(), "Group".into());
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
                full_name: Some((*name).into()),
                first_name: name.split(' ').next().map(Into::into),
                push_name: Some((*name).into()),
            },
        );
        chat.participants.push(id);
    }
    // Duplicate entries for the same identity must not inflate the count.
    chat.participants.push(chat.participants[0].clone());
    chat.participants.push(app.me.clone().unwrap());
    assert_eq!(app.participant_names(&chat), "Andrea x3, Giacomo, You");
    assert_eq!(app.chat_title(&chat), app.participant_names(&chat));
    chat.name.clear();
    assert_eq!(app.chat_title(&chat), app.participant_names(&chat));
    chat.name = "Group".into();
    chat.group_subject_known = true;
    assert_eq!(
        app.chat_title(&chat),
        "Group",
        "an authoritative title is not a placeholder"
    );
    chat.name = "Weekend plans".into();
    assert_eq!(app.chat_title(&chat), "Weekend plans");
    chat.name.clear();
    chat.participants.clear();
    assert_eq!(
        app.chat_title(&chat),
        "Group",
        "no invented members while metadata is missing"
    );
}

/// A starred message names its chat by the chat's title: a group without
/// a subject is named after its members, as in the chat list, not
/// "Unknown" as a person lookup of a group id would have it.
#[test]
fn a_chat_is_titled_by_id_as_the_chat_list_titles_it() {
    let mut app = app();
    let mut chat = Chat::new("fixture@g.us".into(), String::new());
    let id = "15550000001@s.whatsapp.net".to_owned();
    app.contacts.insert(
        id.clone(),
        Contact {
            id: id.clone(),
            full_name: Some("Ada Lovelace".into()),
            first_name: Some("Ada".into()),
            push_name: None,
        },
    );
    chat.participants.push(id);
    chat.participants.push(app.me.clone().unwrap());
    app.chats.push(chat.clone());
    assert_eq!(app.display_name(&chat.id), "Unknown");
    assert_eq!(app.chat_title_of(&chat.id), app.participant_names(&chat));
    assert_eq!(app.chat_title_of(&chat.id), "Ada, You");
    assert_eq!(app.chat_title_of("gone@g.us"), "Unknown");
}

#[test]
fn saved_names_come_first_and_profile_names_fill_in() {
    let app = app();
    assert_eq!(app.display_name("1@s.whatsapp.net"), "Ada Lovelace");
    assert_eq!(app.display_name("2@s.whatsapp.net"), "~Bob");
    assert_eq!(
        app.display_name_or("3@s.whatsapp.net", Some("Cy")),
        "~Cy",
        "a name the message carried, for someone unknown"
    );
}

/// Checks that mention names and preview tokens resolve consistently in synthetic messages.
#[test]
fn mentions_use_our_own_name_and_previews_resolve_tokens() {
    let app = app();
    assert_eq!(app.mention_name("15550001111@s.whatsapp.net"), "Carmine");
    assert_eq!(app.display_name("15550001111@s.whatsapp.net"), "You");
    assert_eq!(
        app.resolve_mention_tokens("palestra oggi? @15550001111 e @1 ?"),
        "palestra oggi? @Carmine e @1 ?",
        "a short number is not a mention"
    );
    let message = Message {
        id: "m".into(),
        chat: "1@s.whatsapp.net".into(),
        sender: "1@s.whatsapp.net".into(),
        sender_name: None,
        from_me: false,
        timestamp: 0,
        content: Content::text("ciao @15550001111"),
        status: Delivery::None,
        delivered_at: None,
        read_at: None,
        quoted: None,
        reactions: Vec::new(),
        history_order: None,
        edited: false,
        mentions: vec![MentionRef {
            user: "15550001111".into(),
            id: "15550001111@s.whatsapp.net".into(),
        }],
        forwarded: false,
        thumbnail: None,
    };
    assert_eq!(app.message_text(&message), "ciao @Carmine");

    // A caption mentioning a privacy id is named through the message's
    // mentions, which carry the canonical id, in notifications and
    // search results alike.
    let photo = Message {
        content: Content::Image {
            motion: None,
            caption: Some("@987654321012345 looks sharp".into()),
            media: Media {
                mime: "image/jpeg".into(),
                size: 100,
                width: None,
                height: None,
                path: None,
                state: MediaState::Idle,
                album: None,
            },
        },
        mentions: vec![MentionRef {
            user: "987654321012345".into(),
            id: "15550001111@s.whatsapp.net".into(),
        }],
        ..message
    };
    assert_eq!(app.message_text(&photo), "Photo: @Carmine looks sharp");
    assert_eq!(
        app.preview_line("@987654321012345 looks sharp", &photo),
        "@Carmine looks sharp"
    );
}
