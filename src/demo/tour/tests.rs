use super::*;

use super::*;
use crate::model::{Dialog, Page, PickerTab};

fn frame(app: &mut App, tour: &mut Tour, ctx: &egui::Context, events: Vec<Event>) {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1180.0, 780.0))),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        app.background_frame(ctx);
        app.frame_ui(ui);
        tour.observe(app, ctx);
    });
    output.textures_delta.clear();
}
fn click(app: &mut App, tour: &mut Tour, ctx: &egui::Context, label: &str) {
    let pos = *tour
        .labels
        .get(label)
        .unwrap_or_else(|| panic!("missing {label}"));
    for pressed in [true, false] {
        frame(
            app,
            tour,
            ctx,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    frame(app, tour, ctx, Vec::new());
}

/// The starred panel lists the message itself, and the open chat knows
/// which messages are starred, which is what its footer paints from.
#[test]
fn the_starred_list_shows_the_message_and_the_mark() {
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    frame(&mut app, &mut tour, &ctx, Vec::new());
    let chat = app.open_chat.clone().expect("a chat is open");
    let source = app.conversations[&chat]
        .messages
        .first()
        .expect("the chat has messages")
        .clone();
    let body = source.content.full_summary();
    // The star reaches the open chat: this is what the footer paints from.
    app.stars
        .insert(chat.clone(), [source.id.clone()].into_iter().collect());
    app.show_starred = true;
    app.starred = vec![crate::archive::Starred {
        message: source.clone(),
        starred_at: crate::util::now(),
    }];
    frame(&mut app, &mut tour, &ctx, Vec::new());
    // The header's title shows only where it fits beside its buttons, as
    // every list title does, so the row is what names where the star is.
    assert!(
        tour.labels.contains_key(&app.chat_title_of(&chat)),
        "the row names the chat by its title"
    );
    assert!(
        tour.labels.contains_key(&body),
        "the row shows the starred message itself"
    );
    assert!(
        app.stars[&chat].contains(&source.id),
        "the open chat knows which messages are starred"
    );
}

#[test]
fn the_chat_search_pane_lists_hits_and_opens_one() {
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    let open = super::super::sample_ids()[0].to_owned();
    let other = super::super::sample_ids()[1].to_owned();
    app.actions.push(crate::model::Action::OpenChat(open));
    frame(&mut app, &mut tour, &ctx, Vec::new());
    app.actions.push(crate::model::Action::OpenChatSearch);
    frame(&mut app, &mut tour, &ctx, Vec::new());
    app.chat_search = "engine".into();
    // Hits from another chat, so their text is painted only in the pane
    // and the click lands on the row rather than on a bubble.
    app.chat_search_hits = app
        .conversations
        .get(&other)
        .map(|conversation| conversation.messages.clone())
        .unwrap_or_default();
    for _ in 0..3 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    // The pane's copy is translated, and the interface language follows
    // the system when Settings carries no choice of its own.
    let title = crate::i18n::gettext(app.locale, "Search messages").to_string();
    assert!(tour.labels.contains_key(&title), "the pane names itself");
    let hit = app.chat_search_hits.first().cloned().expect("a hit");
    // The row previews the line the query matched, not the message's first
    // line, so that is the text the click lands on.
    let preview = hit.text_matching("engine").unwrap_or_else(|| hit.summary());
    click(&mut app, &mut tour, &ctx, &preview);
    assert_eq!(
        app.open_chat.as_deref(),
        Some(hit.chat.as_str()),
        "clicking a hit opens the chat it belongs to"
    );
    // The jump is consumed by the frame that scrolls to it, so the flash
    // it leaves behind is what says the message was the one asked for.
    assert_eq!(
        app.jump_highlight
            .as_ref()
            .map(|jump| (jump.chat.as_str(), jump.message.as_str())),
        Some((hit.chat.as_str(), hit.id.as_str())),
        "and brings that message into view"
    );
}

#[test]
fn the_keyboard_walks_the_chat_search_results_and_escape_closes_the_pane() {
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    let open = super::super::sample_ids()[0].to_owned();
    app.actions
        .push(crate::model::Action::OpenChat(open.clone()));
    frame(&mut app, &mut tour, &ctx, Vec::new());
    app.actions.push(crate::model::Action::OpenChatSearch);
    frame(&mut app, &mut tour, &ctx, Vec::new());
    app.chat_search = "e".into();
    // Newest first, as the archive answers.
    app.chat_search_hits = app.conversations[&open]
        .messages
        .iter()
        .rev()
        .take(3)
        .cloned()
        .collect();
    assert_eq!(app.chat_search_hits.len(), 3);
    frame(&mut app, &mut tour, &ctx, Vec::new());
    let field = egui::Id::new("chat-message-search");
    assert!(ctx.memory(|memory| memory.has_focus(field)));
    let key = |key: egui::Key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame(&mut app, &mut tour, &ctx, vec![key(egui::Key::ArrowDown)]);
    frame(&mut app, &mut tour, &ctx, vec![key(egui::Key::ArrowDown)]);
    frame(&mut app, &mut tour, &ctx, vec![key(egui::Key::ArrowDown)]);
    frame(&mut app, &mut tour, &ctx, vec![key(egui::Key::ArrowDown)]);
    assert_eq!(app.chat_search_selected, Some(2), "stops at the last");
    frame(&mut app, &mut tour, &ctx, vec![key(egui::Key::ArrowUp)]);
    frame(&mut app, &mut tour, &ctx, vec![key(egui::Key::Enter)]);
    frame(&mut app, &mut tour, &ctx, Vec::new());
    let second = app.chat_search_hits[1].id.clone();
    assert_eq!(
        app.jump_highlight
            .as_ref()
            .map(|jump| jump.message.as_str()),
        Some(second.as_str()),
        "Enter jumps to the result reached"
    );
    assert!(
        ctx.memory(|memory| memory.has_focus(field)),
        "and the field keeps the keyboard for the next one"
    );
    assert!(app.chat_search_open);
    frame(&mut app, &mut tour, &ctx, vec![key(egui::Key::Escape)]);
    frame(&mut app, &mut tour, &ctx, Vec::new());
    assert!(!app.chat_search_open, "Escape closes the pane");
    assert_eq!(
        app.open_chat.as_deref(),
        Some(open.as_str()),
        "not the chat"
    );
    assert!(app.chat_search.is_empty());
}

#[test]
fn a_narrow_window_lays_the_search_pane_over_the_chat_and_folds_it_on_a_pick() {
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    let narrow = |app: &mut App, tour: &mut Tour, events: Vec<Event>| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760.0, 600.0))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            app.background_frame(&ctx);
            app.frame_ui(ui);
            tour.observe(app, &ctx);
        });
        output.textures_delta.clear();
    };
    let open = super::super::sample_ids()[0].to_owned();
    app.actions
        .push(crate::model::Action::OpenChat(open.clone()));
    narrow(&mut app, &mut tour, Vec::new());
    app.actions.push(crate::model::Action::OpenChatSearch);
    narrow(&mut app, &mut tour, Vec::new());
    app.chat_search = "e".into();
    app.chat_search_hits = app.conversations[&open]
        .messages
        .iter()
        .rev()
        .take(2)
        .cloned()
        .collect();
    narrow(&mut app, &mut tour, Vec::new());
    // The chat list leaves too little room to share, so the pane lies
    // over the conversation rather than squeezing it.
    let overlay = ctx.memory(|memory| {
        memory
            .layer_ids()
            .any(|layer| layer.id == egui::Id::new("chat-search-overlay"))
    });
    assert!(overlay, "the pane is laid over the chat");
    let enter = Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    narrow(&mut app, &mut tour, vec![enter]);
    narrow(&mut app, &mut tour, Vec::new());
    let newest = app.chat_search_hits[0].id.clone();
    assert_eq!(
        app.jump_highlight
            .as_ref()
            .map(|jump| jump.message.as_str()),
        Some(newest.as_str())
    );
    assert!(!app.chat_search_open, "folded so the message shows");
    assert_eq!(app.chat_search, "e", "with the search kept for later");
    app.actions.push(crate::model::Action::OpenChatSearch);
    narrow(&mut app, &mut tour, Vec::new());
    assert!(app.chat_search_open);
    assert_eq!(app.chat_search_hits.len(), 2, "as it was");
}

/// A frame at `size` that also reports the address the frame asked the
/// browser to open, if any.
fn frame_sized(
    app: &mut App,
    tour: &mut Tour,
    ctx: &egui::Context,
    size: egui::Vec2,
    events: Vec<Event>,
) -> Option<String> {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        app.background_frame(ctx);
        app.frame_ui(ui);
        tour.observe(app, ctx);
    });
    output.textures_delta.clear();
    output
        .platform_output
        .commands
        .into_iter()
        .find_map(|command| match command {
            egui::OutputCommand::OpenUrl(open) => Some(open.url),
            _ => None,
        })
}

/// Presses and releases the pointer on the painted `label`, and reports
/// the address the frames asked the browser to open, if any.
fn click_sized(
    app: &mut App,
    tour: &mut Tour,
    ctx: &egui::Context,
    size: egui::Vec2,
    label: &str,
) -> Option<String> {
    let pos = *tour
        .labels
        .get(label)
        .unwrap_or_else(|| panic!("missing {label}"));
    let mut opened = None;
    for pressed in [true, false] {
        opened = opened.or(frame_sized(
            app,
            tour,
            ctx,
            size,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        ));
    }
    opened.or(frame_sized(app, tour, ctx, size, Vec::new()))
}

/// Every way in opens the panel beside the chat, never a modal: the chat
/// header, the header menu's Info, a sender's name in a group, and the
/// chat list's Info, which also opens that chat.
#[test]
fn every_entry_opens_the_info_panel_beside_the_chat() {
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    let ada = super::super::sample_ids()[0].to_owned();
    let group = super::super::sample_ids()[1].to_owned();
    let shown = |app: &App| app.info.as_ref().map(|info| info.chat.clone());
    app.actions
        .push(crate::model::Action::OpenChat(ada.clone()));
    for _ in 0..3 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    // The header's name is painted after the chat list's, so the click
    // lands on the header.
    click(&mut app, &mut tour, &ctx, "Ada Lovelace");
    assert_eq!(shown(&app), Some(ada.clone()), "the header opens it");
    assert!(app.dialog.is_none(), "as a panel, not a modal");
    app.actions.push(crate::model::Action::CloseInfo);
    frame(&mut app, &mut tour, &ctx, Vec::new());
    app.open_header_menu = Some(ada.clone());
    for _ in 0..3 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    click(&mut app, &mut tour, &ctx, "Info");
    assert_eq!(shown(&app), Some(ada.clone()), "the header menu opens it");
    app.open_header_menu = None;
    app.actions
        .push(crate::model::Action::OpenChat(group.clone()));
    for _ in 0..3 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    assert_eq!(shown(&app), None, "another chat closes it");
    // Mira's name over her message in the group opens her own panel,
    // over the group that stays open.
    let mira = "491702222222@s.whatsapp.net";
    click(&mut app, &mut tour, &ctx, "Mira");
    assert_eq!(shown(&app), Some(mira.to_owned()), "a sender opens theirs");
    assert_eq!(app.open_chat.as_deref(), Some(group.as_str()));
    // The chat list's Info opens that chat and its panel together.
    app.open_chat_menu = Some(ada.clone());
    for _ in 0..3 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    click(&mut app, &mut tour, &ctx, "Info");
    assert_eq!(app.open_chat.as_deref(), Some(ada.as_str()));
    assert_eq!(shown(&app), Some(ada), "the chat list's Info opens both");
}

/// The panel shares the search pane's docking: beside the chat when the
/// window has room, over it when the chat list leaves too little.
#[test]
fn the_info_panel_takes_a_column_and_is_a_page_in_a_narrow_window() {
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    let ada = super::super::sample_ids()[0].to_owned();
    app.actions
        .push(crate::model::Action::OpenChat(ada.clone()));
    frame(&mut app, &mut tour, &ctx, Vec::new());
    app.actions.push(crate::model::Action::OpenInfo(ada));
    let docked = |ctx: &egui::Context| {
        ctx.data(|data| data.get_temp::<bool>(crate::ui::info::docked_id()))
    };
    for _ in 0..2 {
        frame_sized(&mut app, &mut tour, &ctx, vec2(1180.0, 780.0), Vec::new());
    }
    assert_eq!(docked(&ctx), Some(true), "docked in a wide window");
    // Too tight for the list, the conversation and the panel: the list
    // steps aside and the panel keeps its own column.
    for _ in 0..2 {
        frame_sized(&mut app, &mut tour, &ctx, vec2(760.0, 600.0), Vec::new());
    }
    assert_eq!(docked(&ctx), Some(true), "still a column of its own");
    // The narrow window mode shows it as a page over the chat.
    for _ in 0..2 {
        frame_sized(&mut app, &mut tour, &ctx, vec2(560.0, 600.0), Vec::new());
    }
    assert_eq!(docked(&ctx), Some(false), "a page in a narrow window");
    assert!(app.info.is_some());
    app.actions.push(crate::model::Action::CloseInfo);
    frame_sized(&mut app, &mut tour, &ctx, vec2(560.0, 600.0), Vec::new());
    assert_eq!(docked(&ctx), None, "gone with the panel");
}

/// The overview's media row opens the media view, whose tabs list the
/// chat's pictures, documents and links; a document goes to its message
/// and a link opens in the browser.
#[test]
fn the_media_row_opens_the_media_view_with_its_tabs_and_items() {
    use crate::model::{InfoView, MediaTab};
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    let size = vec2(1280.0, 800.0);
    let ada = super::super::sample_ids()[0].to_owned();
    app.actions
        .push(crate::model::Action::OpenChat(ada.clone()));
    frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    super::super::apply_flags(&mut app, Some("info"));
    for _ in 0..3 {
        frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    }
    let view = |app: &App| app.info.as_ref().map(|info| info.view);
    // The panel's copy is translated, and the interface language
    // follows the system when Settings carries no choice of its own.
    let locale = app.locale;
    let media_title = crate::i18n::gettext(locale, "Media, links and docs").to_string();
    click_sized(&mut app, &mut tour, &ctx, size, &media_title);
    assert_eq!(view(&app), Some(InfoView::Media(MediaTab::Media)));
    let docs = crate::ui::info::tab_label(&app, MediaTab::Docs);
    click_sized(&mut app, &mut tour, &ctx, size, &docs);
    assert_eq!(view(&app), Some(InfoView::Media(MediaTab::Docs)));
    // The bubble under the panel paints the same file name and title, so
    // the clicks land on the rows' detail lines, which carry the day.
    let doc = app.conversations[&ada]
        .message("ada-doc")
        .cloned()
        .expect("the sample document");
    let crate::model::Content::Document { media, pages, .. } = &doc.content else {
        panic!("a document");
    };
    let pages = pages.expect("pages");
    let detail = format!(
        "{} · {} · {}",
        crate::i18n::ngettext(locale, "{} page", "{} pages", pages)
            .replace("{}", &pages.to_string()),
        crate::util::bytes(media.size),
        crate::util::chat_stamp(locale, doc.timestamp)
    );
    click_sized(&mut app, &mut tour, &ctx, size, &detail);
    assert_eq!(
        app.jump_highlight
            .as_ref()
            .map(|jump| jump.message.as_str()),
        Some("ada-doc"),
        "a document goes to its message"
    );
    assert!(app.info.is_some(), "and the panel stays");
    let links = crate::ui::info::tab_label(&app, MediaTab::Links);
    click_sized(&mut app, &mut tour, &ctx, size, &links);
    assert_eq!(view(&app), Some(InfoView::Media(MediaTab::Links)));
    // The newest link the listing found, whichever the tour's sample
    // put there.
    let link = app
        .info_media
        .as_ref()
        .and_then(|media| media.links.first())
        .cloned()
        .expect("a link in the sample");
    let detail = format!(
        "{} · {}",
        crate::ui::info::domain(&link.url),
        crate::util::chat_stamp(app.locale, link.timestamp)
    );
    let opened = click_sized(&mut app, &mut tour, &ctx, size, &detail);
    // The safety check hands the browser a normalised address.
    assert_eq!(
        opened.as_deref().map(|url| url.trim_end_matches('/')),
        Some(link.url.trim_end_matches('/')),
        "a link opens in the browser"
    );
    // Escape walks back: the overview first, then the panel closes.
    let escape = Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame_sized(&mut app, &mut tour, &ctx, size, vec![escape.clone()]);
    assert_eq!(view(&app), Some(InfoView::Overview));
    frame_sized(&mut app, &mut tour, &ctx, size, vec![escape]);
    assert!(app.info.is_none());
}

/// The Tab key stays inside the panel's name fields while one is being
/// typed in: the main cycle would otherwise jump to the composer.
#[test]
fn tab_moves_from_the_first_name_to_the_surname() {
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    let size = vec2(1280.0, 800.0);
    let ada = super::super::sample_ids()[0].to_owned();
    app.actions
        .push(crate::model::Action::OpenChat(ada.clone()));
    frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    super::super::apply_flags(&mut app, Some("info"));
    app.actions.push(crate::model::Action::EditContact {
        id: ada,
        name: "Ada Lovelace".into(),
    });
    for _ in 0..3 {
        frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    }
    let first = egui::Id::new("contact-first");
    let last = egui::Id::new("contact-last");
    ctx.memory_mut(|memory| memory.request_focus(first));
    frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    assert!(ctx.memory(|memory| memory.has_focus(first)));
    let tab = Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame_sized(&mut app, &mut tour, &ctx, size, vec![tab]);
    frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    assert!(
        ctx.memory(|memory| memory.has_focus(last)),
        "Tab reaches the surname, focus is on {:?}",
        ctx.memory(|memory| memory.focused())
    );
    assert!(app.contact_edit.is_some(), "the edit is still open");
}

/// Enter on the "Media, links and docs" row opens the media view with
/// the keyboard on Back, and Back puts it back on the row.
#[test]
fn enter_on_the_media_row_keeps_the_keyboard_in_the_panel() {
    use crate::model::{InfoView, MediaTab};
    use crate::ui::focus::{Stop, control};
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    let size = vec2(1280.0, 800.0);
    let ada = super::super::sample_ids()[0].to_owned();
    app.actions.push(crate::model::Action::OpenChat(ada));
    frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    super::super::apply_flags(&mut app, Some("info"));
    for _ in 0..3 {
        frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    }
    let row = control(&ctx, Stop::InfoControl(crate::ui::info::MEDIA_ROW_STOP))
        .expect("the media row is a stop");
    ctx.memory_mut(|memory| memory.request_focus(row));
    let enter = || Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame_sized(&mut app, &mut tour, &ctx, size, vec![enter()]);
    for _ in 0..2 {
        frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    }
    assert_eq!(
        app.info.as_ref().map(|info| info.view),
        Some(InfoView::Media(MediaTab::Media))
    );
    let back = control(&ctx, Stop::InfoClose).expect("the Back button");
    assert!(
        ctx.memory(|memory| memory.has_focus(back)),
        "Back has the keyboard, not {:?}",
        ctx.memory(|memory| memory.focused())
    );
    frame_sized(&mut app, &mut tour, &ctx, size, vec![enter()]);
    for _ in 0..2 {
        frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    }
    assert_eq!(
        app.info.as_ref().map(|info| info.view),
        Some(InfoView::Overview)
    );
    let row = control(&ctx, Stop::InfoControl(crate::ui::info::MEDIA_ROW_STOP))
        .expect("the media row again");
    assert!(ctx.memory(|memory| memory.has_focus(row)));
}

/// Over a narrow chat the panel would hide the message an item goes
/// to, so it closes, as the search pane folds.
#[test]
fn an_item_opened_from_the_overlay_closes_the_panel() {
    use crate::model::{InfoView, MediaTab};
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    let size = vec2(560.0, 600.0);
    let ada = super::super::sample_ids()[0].to_owned();
    app.actions
        .push(crate::model::Action::OpenChat(ada.clone()));
    frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    super::super::apply_flags(&mut app, Some("info-docs"));
    for _ in 0..3 {
        frame_sized(&mut app, &mut tour, &ctx, size, Vec::new());
    }
    assert_eq!(
        app.info.as_ref().map(|info| info.view),
        Some(InfoView::Media(MediaTab::Docs))
    );
    let locale = app.locale;
    let doc = app.conversations[&ada]
        .message("ada-doc")
        .cloned()
        .expect("the sample document");
    let crate::model::Content::Document { media, pages, .. } = &doc.content else {
        panic!("a document");
    };
    let pages = pages.expect("pages");
    let detail = format!(
        "{} · {} · {}",
        crate::i18n::ngettext(locale, "{} page", "{} pages", pages)
            .replace("{}", &pages.to_string()),
        crate::util::bytes(media.size),
        crate::util::chat_stamp(locale, doc.timestamp)
    );
    click_sized(&mut app, &mut tour, &ctx, size, &detail);
    assert_eq!(
        app.jump_highlight
            .as_ref()
            .map(|jump| jump.message.as_str()),
        Some("ada-doc")
    );
    assert!(
        app.info.is_none(),
        "the panel folds away over a narrow chat"
    );
}

/// A member whose private chat is locked shows who they are, and no
/// media section: what was shared with them stays in the locked folder.
#[test]
fn a_locked_members_panel_has_no_media_section() {
    use crate::backend::Command;
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    let mut tour = Tour::new(None, None);
    let group = super::super::sample_ids()[1].to_owned();
    let mira = "491702222222@s.whatsapp.net";
    let mut private = crate::model::Chat::new(mira.into(), "Mira".into());
    private.locked = true;
    app.chats.push(private);
    app.actions.push(crate::model::Action::OpenChat(group));
    for _ in 0..3 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    app.backend.take_demo_commands();
    click(&mut app, &mut tour, &ctx, "Mira");
    for _ in 0..2 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    assert_eq!(app.info.as_ref().map(|info| info.chat.as_str()), Some(mira));
    let title = crate::i18n::gettext(app.locale, "Media, links and docs").to_string();
    assert!(
        !tour.labels.contains_key(&title),
        "no media section for a locked chat"
    );
    assert!(
        !app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(command, Command::ListChatShared { .. })),
        "and nothing is asked for it"
    );
}

#[test]
fn leaving_is_offered_for_a_group_and_for_a_channel() {
    for (index, leave, title, archive) in [
        (
            1usize,
            "Leave group",
            "Leave this group?",
            "Leave group and archive",
        ),
        (
            9usize,
            "Leave channel",
            "Leave this channel?",
            "Leave channel and archive",
        ),
    ] {
        let mut app = super::super::tests::app();
        prepare(&mut app);
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let mut tour = Tour::new(None, None);
        let id = super::super::sample_ids()[index].to_owned();
        app.open_chat = Some(id.clone());
        app.info = Some(crate::model::InfoPanel {
            chat: id.clone(),
            view: crate::model::InfoView::Overview,
        });
        for _ in 0..3 {
            frame(&mut app, &mut tour, &ctx, Vec::new());
        }
        // Leave closes the panel's list: scroll to its end, past a
        // group's members, link and Add members, as a reader would.
        let over_panel = Pos2::new(1100.0, 400.0);
        for _ in 0..4 {
            frame(
                &mut app,
                &mut tour,
                &ctx,
                vec![
                    Event::PointerMoved(over_panel),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0.0, -2000.0),
                        modifiers: Modifiers::NONE,
                        phase: egui::TouchPhase::Move,
                    },
                ],
            );
        }
        for _ in 0..3 {
            frame(&mut app, &mut tour, &ctx, Vec::new());
        }
        // The controls are announced in the interface language, which
        // follows the system when Settings carries no choice of its own.
        let locale = app.locale;
        let leave = crate::i18n::gettext(locale, leave).to_string();
        let title = crate::i18n::gettext(locale, title).to_string();
        let archive = crate::i18n::gettext(locale, archive).to_string();
        assert!(tour.labels.contains_key(&leave), "chat info offers {leave}");
        click(&mut app, &mut tour, &ctx, &leave);
        assert!(
            matches!(
                app.dialog,
                Some(crate::model::Dialog::ConfirmLeaveGroup(ref open)) if *open == id
            ),
            "the button opens the confirm dialog for {id}"
        );
        for _ in 0..3 {
            frame(&mut app, &mut tour, &ctx, Vec::new());
        }
        assert!(tour.labels.contains_key(&title), "the dialog asks {title}");
        assert!(
            tour.labels.contains_key(&leave),
            "the dialog offers {leave}"
        );
        assert!(
            tour.labels.contains_key(&archive),
            "the dialog offers archiving in the same step"
        );
        // Cancelling leaves the chat alone.
        let cancel = crate::i18n::gettext(locale, "Cancel").to_string();
        click(&mut app, &mut tour, &ctx, &cancel);
        assert!(app.dialog.is_none(), "cancel closes the dialog");
        let chat = app.chat(&id).expect("chat");
        assert!(!chat.read_only, "cancelling does not leave the chat");
        assert!(chat.can_leave(&app.our_ids()), "and it stays leaveable");
    }
}

#[test]
fn polls_are_created_and_voted_through_real_controls() {
    let mut app = super::super::tests::app();
    app.backend.record_demo_commands();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    let chat = app.open_chat.clone().unwrap();
    for multiple in [false, true] {
        app.actions
            .push(crate::model::Action::ShowDialog(Dialog::CreatePoll(
                chat.clone(),
            )));
        frame(&mut app, &mut tour, &ctx, Vec::new());
        app.poll_draft = crate::model::PollDraft {
            question: "Lunch?".into(),
            options: vec!["Pizza".into(), "Pasta".into()],
            multiple,
        };
        for _ in 0..3 {
            frame(&mut app, &mut tour, &ctx, Vec::new());
        }
        click(&mut app, &mut tour, &ctx, "Send poll");
        assert!(app.dialog.is_none());
        assert!(!app.poll_creating);
        for _ in 0..3 {
            frame(&mut app, &mut tour, &ctx, Vec::new());
        }
        click(&mut app, &mut tour, &ctx, "Pizza");
        click(&mut app, &mut tour, &ctx, "Pasta");
        let Content::Poll { state, .. } =
            &app.conversations[&chat].messages.last().unwrap().content
        else {
            panic!("poll")
        };
        assert_eq!(state.selected, if multiple { vec![0, 1] } else { vec![1] });
        assert_eq!(state.voters, 1);
        click(&mut app, &mut tour, &ctx, "Pasta");
        if multiple {
            click(&mut app, &mut tour, &ctx, "Pizza");
        }
        let Content::Poll { state, .. } =
            &app.conversations[&chat].messages.last().unwrap().content
        else {
            panic!("poll")
        };
        assert!(state.selected.is_empty());
        assert_eq!(state.counts, vec![0, 0]);
        assert_eq!(state.voters, 0);
        assert!(app.poll_voting.is_empty());
    }
}

#[test]
fn the_settings_search_finds_account_privacy_rows() {
    let mut app = super::super::tests::app();
    app.page = Page::Settings;
    app.settings_search = "profile photo".into();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    for _ in 0..3 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    assert!(tour.labels.contains_key("Profile photo"));
    assert!(!tour.labels.contains_key("Last seen"));
    assert!(!tour.labels.contains_key("Enter sends"));
    // The section title keeps every row in it.
    app.settings_search = "privacy".into();
    for _ in 0..3 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    assert!(tour.labels.contains_key("Last seen"));
    assert!(tour.labels.contains_key("Send read receipts"));
}

#[test]
fn receipts_and_typing_sit_in_settings_privacy() {
    let mut app = super::super::tests::app();
    app.page = Page::Settings;
    // The section headings are translated, so pin the interface language
    // rather than reading whatever this machine is set to.
    app.settings.interface_language = Some(crate::i18n::Locale::English);
    app.locale = crate::i18n::Locale::English;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    for _ in 0..3 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    // Privacy sits below the fold. How far below depends on the platform's
    // own rows, so scroll until the section is on screen instead of by a
    // fixed distance: a few points too far and the heading leaves the top
    // of the view again, and `labels` only holds what a frame painted.
    let wheel = |delta: f32| {
        vec![
            Event::PointerMoved(pos2(590.0, 400.0)),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, delta),
                modifiers: Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            },
        ]
    };
    // The heading and the first category it writes, with both switches
    // between them, have to share one frame for the order to mean
    // anything.
    let on_screen = |tour: &Tour| {
        [
            "Privacy",
            "Send read receipts",
            "Show when you are typing",
            "Last seen",
        ]
        .iter()
        .all(|label| tour.labels.contains_key(*label))
    };
    let mut frames = 0;
    while !on_screen(&tour) && frames < 40 {
        frame(&mut app, &mut tour, &ctx, wheel(-160.0));
        frames += 1;
    }
    assert!(
        on_screen(&tour),
        "the Privacy section and its switches are on screen"
    );
    let privacy = *tour.labels.get("Privacy").expect("Privacy section");
    let last_seen = *tour.labels.get("Last seen").expect("account last seen");
    let receipts = *tour
        .labels
        .get("Send read receipts")
        .expect("read receipts");
    let typing = *tour.labels.get("Show when you are typing").expect("typing");
    // Both switches belong to the account, so they sit inside the Privacy
    // section, between its heading and the first category it writes.
    assert!(
        privacy.y < receipts.y && receipts.y < last_seen.y,
        "receipts at {receipts:?} should sit between Privacy {privacy:?} and Last seen {last_seen:?}"
    );
    assert!(
        privacy.y < typing.y && typing.y < last_seen.y,
        "typing at {typing:?} should sit between Privacy {privacy:?} and Last seen {last_seen:?}"
    );
}

#[test]
fn the_theme_dropdown_selects_spotifast_palettes_and_returns_to_follow_system() {
    let mut app = super::super::tests::app();
    // Keep Follow system unique to the open menu while scrolling its choices.
    app.settings.theme = ThemeChoice::Dark;
    app.page = Page::Settings;
    app.custom_themes =
        crate::theme::Catalog::preview(crate::theme::presets().collect(), false);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    for _ in 0..3 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    click(&mut app, &mut tour, &ctx, "Dark");
    let menu_pos = tour.labels["Nord"];
    for name in [
        "Follow system",
        "Light",
        "Dark",
        "Catppuccin Latte",
        "Catppuccin",
        "Nord",
        "Ristretto",
        "Tokyo Night",
        "Rose Pine",
        "Rose Pine Moon",
        "Rose Pine Dawn",
    ] {
        // The bundled choices now exceed the popup's visible height.
        // Scroll over the menu, as a user would, to reveal later entries.
        for _ in 0..20 {
            if tour.labels.contains_key(name) {
                break;
            }
            frame(
                &mut app,
                &mut tour,
                &ctx,
                vec![
                    Event::PointerMoved(menu_pos),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0.0, -30.0),
                        modifiers: Modifiers::NONE,
                        phase: egui::TouchPhase::Move,
                    },
                ],
            );
        }
        assert!(
            tour.labels.contains_key(name),
            "missing theme choice {name}"
        );
    }
    for _ in 0..20 {
        if tour.labels.contains_key("Follow system") {
            break;
        }
        frame(
            &mut app,
            &mut tour,
            &ctx,
            vec![
                Event::PointerMoved(menu_pos),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, 30.0),
                    modifiers: Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                },
            ],
        );
    }
    click(&mut app, &mut tour, &ctx, "Nord");
    assert_eq!(app.settings.custom_theme.as_deref(), Some("Nord.json"));
    assert_eq!(
        app.palette.window,
        egui::Color32::from_rgb(0x2e, 0x34, 0x40)
    );
    click(&mut app, &mut tour, &ctx, "Nord");
    click(&mut app, &mut tour, &ctx, "Follow system");
    assert!(app.settings.custom_theme.is_none());
    assert_eq!(app.settings.theme, ThemeChoice::System);
}

#[test]
fn the_whats_new_tour_reaches_every_feature_through_real_input() {
    let mut app = super::super::tests::app();
    Script::WhatsNew.prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::scripted(Script::WhatsNew, None, None, None);
    let features = [
        "plus menu",
        "poll dialog",
        "chat search results",
        "day calendar",
        "day filter",
        "jump to a result",
        "photo preview",
        "zoomed photo",
        "video in its bubble",
        "round video message",
        "favorite stickers",
        "sticker pack",
        "sticker search by emoji",
        "sticker search by pack",
        "message info with receipts",
        "favorites chip",
        "label chip",
        "chat menu with labels",
        "voice recorder",
        "sent voice message",
        "playback speed",
        "avatar rail",
        "hover reply control",
        "multi-select",
        "forward dialog",
        "language list",
        "settings search",
        "light theme",
    ];
    let mut seen = [false; 28];
    let duration = Script::WhatsNew.duration().as_secs_f32();
    let group = super::super::SAMPLES[1].id;
    for frame in 0..=((duration + 1.0) * 60.0) as usize {
        let at = frame as f32 / 60.0;
        // The recorder hears in real time; give it three real seconds.
        if (55.9..59.1).contains(&at) {
            std::thread::sleep(Duration::from_millis(16));
        }
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
            time: Some(at as f64),
            ..Default::default()
        };
        if frame > 0 {
            tour.input_at(&mut app, &ctx, &mut input, at);
        }
        let mut output = ctx.run_ui(input, |ui| {
            app.background_frame(&ctx);
            app.frame_ui(ui);
            tour.observe(&mut app, &ctx);
            let hovered = Tour::bubble(&app, &ctx, "group-reply")
                .is_some_and(|rect| rect.contains(tour.pointer));
            let checks = [
                app.composer_tools_open,
                matches!(app.dialog, Some(Dialog::CreatePoll(_))),
                app.chat_search_open && app.chat_search_hits.len() >= 3,
                app.chat_search_calendar,
                app.chat_search_day.is_some() && !app.chat_search_hits.is_empty(),
                app.jump_highlight.is_some(),
                app.image_preview.is_some(),
                app.image_preview
                    .as_ref()
                    .is_some_and(|preview| !preview.is_fit()),
                app.video.status(whats_new::VIDEO).is_some(),
                app.video.status(whats_new::NOTE).is_some(),
                app.picker == Some(PickerTab::Stickers)
                    && app.sticker_shelf == StickerShelf::Favorites,
                app.picker == Some(PickerTab::Stickers)
                    && matches!(app.sticker_shelf, StickerShelf::Pack(_)),
                app.sticker_search == "🐸",
                app.sticker_search == "bom dia",
                matches!(app.dialog, Some(Dialog::MessageInfo { .. }))
                    && app.message_receipts.is_some(),
                app.chat_filter == crate::model::ChatFilter::Favorites,
                app.label_filter.as_deref() == Some("label-work"),
                tour.labels.contains_key("Mark as unread")
                    && tour.labels.contains_key("Follow up")
                    && egui::Popup::is_any_open(&ctx),
                app.recording.is_some(),
                app.conversations[group].message("tour-voice").is_some(),
                app.player.speed() == 1.75,
                app.sidebar_mode() == crate::model::SidebarDisplayMode::CollapsedIconsOnly,
                hovered && app.selection.is_none(),
                app.selection
                    .as_ref()
                    .is_some_and(|(_, selected)| selected.len() >= 2),
                matches!(app.dialog, Some(Dialog::Forward { .. })),
                app.page == Page::Settings && tour.labels.contains_key("Русский"),
                app.settings_search == "privacy" && tour.labels.contains_key("Last seen"),
                app.settings.theme == ThemeChoice::Light,
            ];
            for (seen, check) in seen.iter_mut().zip(checks) {
                *seen |= check;
            }
        });
        output.textures_delta.clear();
        assert!(
            !tour.failed,
            "missing target at {at:.2}s, cue {}",
            tour.next
        );
    }
    let missing: Vec<_> = features
        .iter()
        .zip(seen)
        .filter(|(_, seen)| !seen)
        .map(|(feature, _)| *feature)
        .collect();
    assert!(missing.is_empty(), "never shown: {missing:?}");
    // It ends in the light theme, back in the chats, in English, with
    // nothing left open.
    assert_eq!(app.page, Page::Chats);
    assert_eq!(app.open_chat.as_deref(), Some(group));
    assert_eq!(app.settings.theme, ThemeChoice::Light);
    assert_eq!(
        app.settings.interface_language,
        Some(crate::i18n::Locale::English)
    );
    assert!(app.dialog.is_none());
    assert!(app.selection.is_none());
    assert!(app.recording.is_none());
    assert!(app.image_preview.is_none());
    assert!(app.backend.is_offline());
}

/// A click on the info panel's timer row opens its choices, and one
/// picked asks for that timer.
#[test]
fn a_click_opens_the_disappearing_timer_menu() {
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    let mut tour = Tour::new(None, None);
    let ada = super::super::sample_ids()[0].to_owned();
    app.actions
        .push(crate::model::Action::OpenChat(ada.clone()));
    frame(&mut app, &mut tour, &ctx, Vec::new());
    app.actions
        .push(crate::model::Action::OpenInfo(ada.clone()));
    for _ in 0..3 {
        frame(&mut app, &mut tour, &ctx, Vec::new());
    }
    let row = crate::i18n::gettext(app.locale, "Disappearing messages").to_string();
    click(&mut app, &mut tour, &ctx, &row);
    let week = crate::i18n::gettext(app.locale, "7 days").to_string();
    assert!(tour.labels.contains_key(&week), "the choices show");
    click(&mut app, &mut tour, &ctx, &week);
    assert_eq!(
        app.chat(&ada).and_then(|chat| chat.ephemeral_expiration),
        Some(604_800),
        "the pick goes out and the reply sets it"
    );
}

/// Plays `script` at 60 frames a second at the capture's size, calling
/// `each` after every frame, and fails at the first missing target.
fn play(script: Script, mut each: impl FnMut(&mut App, &Tour, &egui::Context)) -> App {
    let mut app = super::super::tests::app();
    script.prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::scripted(script, None, None, None);
    let duration = script.duration().as_secs_f32();
    for frame in 0..=((duration + 1.0) * 60.0) as usize {
        let at = frame as f32 / 60.0;
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1180.0, 780.0))),
            time: Some(at as f64),
            ..Default::default()
        };
        if frame > 0 {
            tour.input_at(&mut app, &ctx, &mut input, at);
        }
        let mut output = ctx.run_ui(input, |ui| {
            app.background_frame(&ctx);
            app.frame_ui(ui);
            tour.observe(&mut app, &ctx);
        });
        output.textures_delta.clear();
        each(&mut app, &tour, &ctx);
        assert!(
            !tour.failed,
            "missing target at {at:.2}s, cue {}",
            tour.next
        );
    }
    app
}

/// Reports which of `features` `checks` never saw.
fn never_shown(features: &[&str], seen: &[bool]) {
    let missing: Vec<_> = features
        .iter()
        .zip(seen)
        .filter(|(_, seen)| !**seen)
        .map(|(feature, _)| *feature)
        .collect();
    assert!(missing.is_empty(), "never shown: {missing:?}");
}

#[test]
fn the_calls_tour_places_answers_and_hangs_up_through_real_input() {
    use crate::calls::CallPhase;
    let features = [
        "placing",
        "calling",
        "ringing",
        "video call with both pictures",
        "muted",
        "device pickers",
        "entry in the chat",
        "incoming voice call",
        "voice call answered",
        "everyone invited",
        "group video call, three cameras and Tom without",
        "call history",
    ];
    let mut seen = [false; 12];
    let ada = super::super::SAMPLES[0].id;
    let grace = super::super::SAMPLES[2].id;
    let group = super::super::SAMPLES[1].id;
    let filed = |app: &App, chat: &str| {
        app.conversations[chat]
            .messages
            .iter()
            .any(|row| row.id.starts_with(calls::ENTRY))
    };
    let app = play(Script::Calls, |app, _, _| {
        let call = app.call.as_ref();
        let phase = call.map(|call| call.phase);
        let group_call = call.and_then(|call| call.group.as_ref());
        let checks = [
            phase == Some(CallPhase::Placing),
            phase == Some(CallPhase::Dialing) && app.call_local_frame.is_some(),
            phase == Some(CallPhase::Ringing),
            phase == Some(CallPhase::Active)
                && group_call.is_none()
                && app.call_remote_frame.is_some()
                && app.call_local_frame.is_some(),
            call.is_some_and(|call| call.muted),
            app.call_devices_open,
            app.call.is_none() && filed(app, ada),
            phase == Some(CallPhase::Incoming) && call.is_some_and(|call| call.chat == grace),
            phase == Some(CallPhase::Active)
                && call.is_some_and(|call| !call.video && call.chat == grace),
            group_call.is_some_and(|group| {
                !group.participants.is_empty()
                    && group.participants.iter().all(|person| !person.joined)
            }),
            group_call.is_some_and(|group| {
                group.participants.iter().all(|person| person.joined)
                    && group
                        .participants
                        .iter()
                        .filter(|person| person.video)
                        .count()
                        == 3
            }) && app.call_member_frames.len() == 3
                && app.call_local_frame.is_some(),
            app.page == Page::Calls
                && app
                    .call_log
                    .iter()
                    .filter(|row| row.id.starts_with(calls::ENTRY))
                    .count()
                    == 3,
        ];
        for (seen, check) in seen.iter_mut().zip(checks) {
            *seen |= check;
        }
    });
    never_shown(&features, &seen);
    assert!(app.call.is_none(), "every call hung up");
    assert!(filed(&app, grace) && filed(&app, group));
    assert!(!app.call_devices_open);
    assert!(app.backend.is_offline());
}

#[test]
fn the_whats_new_21_tour_reaches_every_feature_through_real_input() {
    use crate::model::Content;
    let features = [
        "link card above the field",
        "link card on the sent bubble",
        "two photos under review",
        "caption typed",
        "two upload strips",
        "one upload cancelled",
        "photo sent",
        "who reacted",
        "format menu",
        "bold word sent",
        "GIF results",
        "more GIFs loaded",
        "disappearing messages on",
        "contact blocked",
        "export dialog",
        "attachments ticked and unticked",
        "account muted",
    ];
    let mut seen = [false; 17];
    let ada = super::super::SAMPLES[0].id;
    let group = super::super::SAMPLES[1].id;
    let katherine = super::super::SAMPLES[3].id;
    let mut first_gifs = None;
    let mut exports = [false; 2];
    let app = play(Script::WhatsNew21, |app, tour, ctx| {
        let last_text = |chat: &str| {
            app.conversations[chat]
                .messages
                .last()
                .map(|row| row.content.full_summary())
                .unwrap_or_default()
        };
        let gifs = app.gif_results.len();
        if app.picker == Some(PickerTab::Gifs) {
            first_gifs.get_or_insert(gifs);
        }
        if let Some(Dialog::ExportChat { include_media, .. }) = &app.dialog {
            exports[usize::from(*include_media)] = true;
        }
        let reactions =
            crate::ui::conversation::bubble_id(group, "group-photo").with("reaction-list");
        let checks = [
            matches!(
                app.composer_preview.as_ref().map(|preview| &preview.state),
                Some(crate::app::LinkPreviewState::Ready(_))
            ),
            app.conversations[ada].messages.iter().any(|row| {
                row.id.starts_with("tour-")
                    && matches!(
                        &row.content,
                        Content::Text {
                            preview: Some(_),
                            ..
                        }
                    )
            }),
            // Files on disk, so the review shows the pictures.
            app.pending.len() == 2
                && app.pending.iter().all(|staged| {
                    matches!(&staged.item, crate::app::Pending::File(path) if path.is_file())
                }),
            app.pending.len() == 2 && app.composer == whats_new_21::CAPTION,
            app.uploads.len() == 2,
            app.uploads.len() == 1 && app.uploads[0].percent >= 71,
            app.conversations[ada].message("tour-photo").is_some(),
            egui::Popup::is_id_open(ctx, reactions),
            tour.labels.contains_key("Bold")
                && tour.labels.contains_key("Monospace")
                && egui::Popup::is_any_open(ctx),
            last_text(group).contains("*tonight*"),
            app.picker == Some(PickerTab::Gifs) && gifs > 0,
            first_gifs.is_some_and(|first| gifs > first)
                && app.gif_results.iter().all(|gif| {
                    gif.animated.as_ref().is_some_and(|path| path.is_file())
                })
                && app.gif_results[..6]
                    .iter()
                    .map(|gif| gif.animated.clone())
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    == 6,
            app.chat(katherine)
                .and_then(|chat| chat.ephemeral_expiration)
                == Some(604_800),
            app.blocklist.contains(katherine),
            exports.iter().any(|seen| *seen),
            exports == [true; 2],
            app.accounts.len() > 1 && !app.accounts[1].settings.notifications,
        ];
        for (seen, check) in seen.iter_mut().zip(checks) {
            *seen |= check;
        }
    });
    never_shown(&features, &seen);
    assert_eq!(app.page, Page::Chats);
    assert_eq!(app.open_chat.as_deref(), Some(katherine));
    assert!(app.dialog.is_none());
    assert!(app.uploads.is_empty());
    assert!(app.backend.is_offline());
}

#[test]
fn real_input_opens_menus_completes_text_and_sends_offline_media() {
    let mut app = super::super::tests::app();
    prepare(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut tour = Tour::new(None, None);
    let mut seen = [false; 7];
    for frame in 0..=42 * 60 {
        let at = frame as f32 / 60.0;
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
            time: Some(at as f64),
            ..Default::default()
        };
        // Give the first screen a frame to establish its hit targets.
        if frame > 0 {
            tour.input_at(&mut app, &ctx, &mut input, at);
        }
        let mut output = ctx.run_ui(input, |ui| {
            app.background_frame(&ctx);
            app.frame_ui(ui);
            tour.observe(&mut app, &ctx);
            seen[0] |= egui::Popup::is_any_open(&ctx);
            seen[1] |= app.reply_to.is_some();
            seen[2] |= app.picker == Some(PickerTab::Gifs);
            seen[3] |= app.picker == Some(PickerTab::Stickers);
            seen[4] |= app.info.is_some();
            seen[5] |= matches!(app.dialog, Some(Dialog::Shortcuts));
            seen[6] |= app.settings.theme == ThemeChoice::Light;
        });
        output.textures_delta.clear();
        assert!(
            !tour.failed,
            "missing target at {at:.2}s, cue {}",
            tour.next
        );
    }
    assert_eq!(
        seen, [true; 7],
        "every advertised interaction must be visible"
    );
    let ada = &app.conversations[super::super::SAMPLES[0].id];
    let sent: Vec<_> = ada
        .messages
        .iter()
        .filter(|row| row.id.starts_with("tour-"))
        .collect();
    assert_eq!(
        sent.len(),
        2,
        "reply and still sticker through real send commands"
    );
    assert!(sent[0].quoted.is_some());
    assert!(matches!(&sent[0].content, Content::Text { text, .. }
        if text.starts_with("See you tonight! ") && !text.contains(':')));
    assert!(
        matches!(&sent[1].content, Content::Sticker { animated: false, media, .. }
        if media.path.as_ref().unwrap().is_file())
    );
    for row in &ada.messages {
        assert!(!matches!(
            row.content,
            Content::Sticker { animated: true, .. }
        ));
    }
    let group = &app.conversations[super::super::SAMPLES[1].id];
    assert_eq!(group.messages.last().unwrap().mentions.len(), 1);
    assert_eq!(app.settings.theme, ThemeChoice::Dark);
    assert!(app.backend.is_offline());
    assert!(app.composer.is_empty());
    assert!(app.dialog.is_none());

    let mut input = egui::RawInput::default();
    input.events.push(Event::Key {
        key: Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    input.events.push(Event::Text(" ".into()));
    tour.input(&mut app, &ctx, &mut input);
    assert_eq!(tour.next, 1, "replay immediately runs the first shortcut");
    assert!(
        app.conversations[super::super::SAMPLES[0].id]
            .messages
            .iter()
            .all(|row| !row.id.starts_with("tour-"))
    );
}
