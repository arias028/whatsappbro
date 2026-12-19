use super::*;


/// Copy belongs to egui when the selected IDs or conversation are gone;
/// available messages consume native and raw shortcuts with one write.
#[test]
fn selected_messages_consume_copy_only_when_loaded_text_exists() {
    for missing in [None, Some("messages"), Some("conversation")] {
        for copy in [
            vec![egui::Event::Copy],
            vec![key(egui::Key::C, egui::Modifiers::COMMAND)],
            vec![key(egui::Key::C, egui::Modifiers::CTRL)],
            vec![
                egui::Event::Copy,
                key(egui::Key::C, egui::Modifiers::COMMAND),
            ],
        ] {
            let (mut app, ctx, chat) = sweep_chat(2);
            let id = if missing == Some("messages") {
                "deleted-message"
            } else {
                "m001"
            };
            app.selection = Some((chat.clone(), vec![id.into()]));
            if missing == Some("conversation") {
                app.conversations.remove(&chat);
            }
            let mut events = copy;
            events.push(egui::Event::Text("unrelated input".into()));
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: events.clone(),
                    ..Default::default()
                },
                |ui| {
                    crate::ui::keys::handle(&mut app, ui.ctx());
                    ui.ctx().input(|input| {
                        if missing.is_some() {
                            assert_eq!(input.events, events, "{missing:?}");
                        } else {
                            assert_eq!(input.events, events[events.len() - 1..]);
                        }
                    });
                },
            );
            output.textures_delta.clear();
            if missing.is_some() {
                assert!(app.actions.is_empty(), "no selected text to copy");
            } else {
                assert!(matches!(
                    app.actions.as_slice(),
                    [crate::model::Action::CopyText(text)]
                        if text.ends_with("message number 1")
                ));
            }
        }
    }
}

/// Whole-message exports resolve mentions and retain captions and media labels.
#[test]
fn selected_messages_copy_mentions_captions_and_media_labels() {
    let mut app = app();
    let chat = sample_ids()[0].to_owned();
    let conversation = app.conversations.get_mut(&chat).unwrap();
    let doc = conversation
        .messages
        .iter_mut()
        .find(|m| m.id == "ada-doc")
        .unwrap();
    if let Content::Document { caption, .. } = &mut doc.content {
        *caption = Some("*Notes* for @12345 🎉".into());
    }
    doc.mentions = vec![crate::model::MentionRef {
        user: "12345".into(),
        id: chat.clone(),
    }];
    app.selection = Some((chat, vec!["ada-voice".into(), "ada-doc".into()]));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let copied = copied_text(&mut app, &ctx, egui::Event::Copy);
    assert_eq!(copied.len(), 1);
    assert!(
        copied[0].contains("[document: Notes on the Engine.pdf] Notes for @Ada Lovelace 🎉"),
        "{}",
        copied[0]
    );
    assert!(
        copied[0].ends_with("[voice message, 0:42]"),
        "{}",
        copied[0]
    );
}

/// Visible text-field selections retain their normal clipboard handling.
#[test]
fn selected_messages_leave_copy_available_to_focused_search_text() {
    let (mut app, ctx, chat) = sweep_chat(2);
    app.selection = Some((chat, vec!["m001".into()]));
    app.search = "Ada".into();
    app.actions.push(crate::model::Action::FocusSearch);
    render(&mut app, &ctx);
    assert!(ctx.text_edit_focused());
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::A, egui::Modifiers::COMMAND)],
    );
    let copied = copied_text(&mut app, &ctx, egui::Event::Copy);
    assert_eq!(copied, ["Ada"], "copy belongs to the focused text field");
}

/// Dialogs and another chat must not export selected messages.
#[test]
fn selected_messages_do_not_copy_through_dialogs_or_other_chats() {
    let (mut app, ctx, chat) = sweep_chat(2);
    app.selection = Some((chat, vec!["m001".into()]));
    app.dialog = Some(crate::model::Dialog::Shortcuts);
    render(&mut app, &ctx);
    assert!(copied_text(&mut app, &ctx, egui::Event::Copy).is_empty());
    app.dialog = None;
    app.selection = Some(("another-chat".into(), vec!["m001".into()]));
    render(&mut app, &ctx);
    assert!(copied_text(&mut app, &ctx, egui::Event::Copy).is_empty());
}

/// Pasted transcript text in other messages must not add duplicate headers.
#[test]
fn selected_messages_copy_does_not_annotate_a_transcript_twice() {
    let (mut app, ctx, chat) = sweep_chat(4);
    let name = app.display_name(&chat);
    let first = format!("[{}] {name}: first", crate::util::copy_stamp(1_700_000_000));
    let second = format!(
        "[{}] {name}: second",
        crate::util::copy_stamp(1_700_000_001)
    );
    // Unselected messages contain a previously pasted transcript. The
    // text-selection annotator must not mistake our export for their text.
    app.conversations.get_mut(&chat).unwrap().messages = [
        Content::text("first"),
        Content::text("second"),
        Content::text(&first),
        Content::text(&second),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, content)| {
        message(
            &chat,
            &format!("m{i:03}"),
            false,
            1_700_000_000 + i as i64,
            content,
        )
    })
    .collect();
    app.selection = Some((chat, vec!["m000".into(), "m001".into()]));
    render(&mut app, &ctx);
    assert_eq!(
        copied_text(&mut app, &ctx, egui::Event::Copy),
        [format!("{first}\n{second}")]
    );
}

/// A newly hidden composer's stale focus must not delay copying the selection.
#[test]
fn selected_messages_copy_immediately_after_hiding_a_focused_composer() {
    let (mut app, ctx, _) = sweep_chat(2);
    app.composer = "unsent draft".into();
    app.actions.push(crate::model::Action::FocusComposer);
    render(&mut app, &ctx);
    assert!(ctx.text_edit_focused());
    app.actions
        .push(crate::model::Action::SelectMessage("m001".into()));
    let copied = copied_text(&mut app, &ctx, egui::Event::Copy);
    assert_eq!(copied.len(), 1, "a hidden composer must not swallow Copy");
    assert!(copied[0].ends_with("message number 1"));
    assert_eq!(app.composer, "unsent draft");
}

#[test]
/// Checks recipient selection and review both use the localized singular forwarding heading.
fn singular_forward_headings_use_the_forwarding_translation_in_both_steps() {
    for page in ["forward", "forward-review"] {
        let mut app = app();
        app.locale = crate::i18n::Locale::PortugueseBrazil;
        apply_flags(&mut app, Some(page));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let labels = accessible_labels(&mut app, &ctx);
        assert!(
            labels.iter().any(|label| label == "Encaminhar mensagem"),
            "{page}: {labels:?}"
        );
        if page == "forward-review" {
            assert!(labels.iter().any(|label| label == "Voltar"), "{labels:?}");
            assert!(
                labels.iter().any(|label| label == "Encaminhar"),
                "{labels:?}"
            );
        }
    }
}

#[test]
/// Measures actual modal, list, close and footer rectangles, without sending.
fn forward_layout_fits_small_viewports_and_preserves_profile_search() {
    for size in [
        egui::vec2(360.0, 240.0),
        egui::vec2(360.0, 600.0),
        egui::vec2(1180.0, 780.0),
    ] {
        for page in [
            "forward",
            "forward-selected",
            "forward-once",
            "forward-full",
            "forward-review",
        ] {
            let mut app = app();
            app.backend.record_demo_commands();
            let ctx = egui::Context::default();
            app.attach(&ctx);
            app.locale = crate::i18n::Locale::PortugueseBrazil;
            apply_flags(&mut app, Some(page));
            let selected = app.forward_recipients.clone();
            let limit = app.forward_limit;
            for i in 0..12 {
                app.chats.push(Chat::new(
                    format!("{}@s.whatsapp.net", 100 + i),
                    "Fixture".into(),
                ));
            }
            render_sized(&mut app, &ctx, size);
            let viewport = ctx.content_rect();
            for part in ["modal", "footer", "list", "close"] {
                let rect = ctx
                    .data(|data| {
                        data.get_temp::<egui::Rect>(egui::Id::new(("forward-layout", part)))
                    })
                    .expect(part);
                assert!(
                    rect.is_positive() && viewport.expand(1.0).contains_rect(rect),
                    "{page} {size:?} {part}: {rect:?} outside {viewport:?}"
                );
            }
            let list = ctx
                .data(|data| {
                    data.get_temp::<egui::Rect>(egui::Id::new(("forward-layout", "list")))
                })
                .unwrap();
            let footer = ctx
                .data(|data| {
                    data.get_temp::<egui::Rect>(egui::Id::new(("forward-layout", "footer")))
                })
                .unwrap();
            assert!(
                list.bottom() <= footer.top() + 1.0,
                "list overlaps footer: {page} {size:?}"
            );
            assert!(
                list.height() >= 16.0,
                "recipient list collapsed: {page} {size:?}"
            );
            assert_eq!(app.forward_recipients, selected);
            assert_eq!(app.forward_limit, limit);
            assert!(
                !app.backend
                    .take_demo_commands()
                    .iter()
                    .any(|command| matches!(command, crate::backend::Command::Forward { .. }))
            );
        }
    }
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("forward"));
    let id = SAMPLES[0].id;
    app.contacts.insert(
        id.into(),
        Contact {
            id: id.into(),
            push_name: Some("Profile Fixture".into()),
            ..Contact::default()
        },
    );
    app.forward_search = "profile fixture".into();
    assert_eq!(app.chat_title(app.chat(id).unwrap()), "~Profile Fixture");
    render_sized(&mut app, &ctx, egui::vec2(360.0, 240.0));
    assert!(
        ctx.data(|data| data.get_temp::<egui::Rect>(egui::Id::new(("forward-recipient", id))))
            .is_some()
    );
}

#[test]
fn forward_uses_large_windows_and_keeps_room_when_search_changes() {
    for size in [egui::vec2(1180.0, 780.0), egui::vec2(1920.0, 1080.0)] {
        for page in [
            "forward",
            "forward-selected",
            "forward-full",
            "forward-review",
        ] {
            for search in ["", "Ada", "no-fixture-matches"] {
                let mut app = app();
                app.backend.record_demo_commands();
                let ctx = egui::Context::default();
                app.attach(&ctx);
                apply_flags(&mut app, Some(page));
                app.forward_search = search.into();
                let selected = app.forward_recipients.clone();
                render_sized(&mut app, &ctx, size);
                let part = |name| {
                    ctx.data(|data| {
                        data.get_temp::<egui::Rect>(egui::Id::new(("forward-layout", name)))
                    })
                    .unwrap()
                };
                let modal = part("modal");
                let list = part("list");
                let footer = part("footer");
                let viewport = ctx.content_rect();
                assert!(viewport.expand(1.0).contains_rect(modal));
                assert!(
                    modal.width() >= (size.x * 0.55).min(700.0),
                    "modal remains narrow on a large window: {size:?} {page} {search:?}: {modal:?}"
                );
                assert!(
                    modal.height() >= (size.y * 0.75).min(760.0),
                    "modal remains short on a large window: {size:?} {page}: {modal:?}"
                );
                assert!(
                    (0.0..=12.0).contains(&(footer.top() - list.bottom())),
                    "recipient list shrinks instead of filling the modal: {size:?} {page} {search:?}: {list:?} {footer:?}"
                );
                assert_eq!(app.forward_recipients, selected);
                assert!(!app.backend.take_demo_commands().iter().any(|command| {
                    matches!(command, crate::backend::Command::Forward { .. })
                }));
            }
        }
    }
}

#[test]
/// Checks real row and checkbox clicks toggle recipients without dispatching a forward command.
fn forward_row_and_checkbox_clicks_select_without_sending() {
    for light in [false, true] {
        let mut app = app();
        app.backend.record_demo_commands();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.attach(&ctx);
        apply_flags(
            &mut app,
            Some(if light { "forward,light" } else { "forward" }),
        );
        for _ in 0..3 {
            render(&mut app, &ctx);
        }
        app.backend.take_demo_commands();
        let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
        let title = app.chat_title(app.chat(SAMPLES[0].id).unwrap());
        assert!(
            nodes.iter().filter(|(label, _, _)| label == &title).count() >= 2,
            "both row and checkbox have accessible labels"
        );
        let id = egui::Id::new(("forward-recipient", SAMPLES[0].id));
        let rect = ctx.data(|data| data.get_temp::<egui::Rect>(id)).unwrap();
        for pos in [
            rect.center(),
            egui::pos2(rect.right() - 18.0, rect.center().y),
        ] {
            for pressed in [true, false] {
                frame_with(
                    &mut app,
                    &ctx,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            assert!(app.dialog.is_some());
            assert!(
                !app.backend
                    .take_demo_commands()
                    .iter()
                    .any(|command| matches!(command, crate::backend::Command::Forward { .. }))
            );
            if pos == rect.center() {
                assert_eq!(app.forward_recipients, [SAMPLES[0].id]);
            } else {
                assert!(
                    app.forward_recipients.is_empty(),
                    "checkbox toggles exactly once"
                );
            }
        }
    }
}

/// New chat's New group row gives the contacts check boxes; picked people
/// become chips, Next asks for the name, and Create sends the group.
#[test]
fn a_group_is_chosen_named_and_created_from_new_chat() {
    use crate::new_group::Stage;
    use egui::accesskit::Role;
    let (mut app, ctx) = new_group_dialog();
    let labels = accessible_labels(&mut app, &ctx);
    for row in ["New group", "Add contact"] {
        assert!(labels.iter().any(|label| label == row), "{labels:?}");
    }
    press_labelled(&mut app, &ctx, "New group", Role::Button);
    assert_eq!(
        app.new_group.as_ref().map(|draft| draft.stage),
        Some(Stage::Choosing)
    );
    assert_eq!(app.dialog, Some(Dialog::NewChat), "the same dialog");

    press_member(&mut app, &ctx, SAMPLES[0].id);
    press_member(&mut app, &ctx, SAMPLES[3].id);
    assert_eq!(
        app.new_group.as_ref().unwrap().members,
        [SAMPLES[0].id, SAMPLES[3].id]
    );
    // The chip lets its person go again.
    let chip = format!("Remove {}", SAMPLES[3].name);
    press_labelled(&mut app, &ctx, &chip, Role::Button);
    assert_eq!(app.new_group.as_ref().unwrap().members, [SAMPLES[0].id]);

    press_labelled(&mut app, &ctx, "Next", Role::Button);
    assert_eq!(app.new_group.as_ref().unwrap().stage, Stage::Naming);
    render(&mut app, &ctx);
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::new_group::name_field_id()),
        "the name field takes the keyboard"
    );
    frame_with(&mut app, &ctx, vec![egui::Event::Text("Book club".into())]);
    assert_eq!(app.new_group.as_ref().unwrap().name, "Book club");
    app.backend.take_demo_commands();
    press_labelled(&mut app, &ctx, "Create", Role::Button);
    let sent: Vec<_> = app
        .backend
        .take_demo_commands()
        .into_iter()
        .filter_map(|command| match command {
            crate::backend::Command::CreateGroup {
                subject, members, ..
            } => Some((subject, members)),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        [("Book club".to_owned(), vec![SAMPLES[0].id.to_owned()])]
    );
    assert!(app.new_group.as_ref().unwrap().creating);
}

/// Back steps out one stage at a time, unchecking everyone leaves the
/// choice, and Escape closes the dialog as before.
#[test]
fn back_unchecking_and_escape_leave_the_new_group() {
    use crate::new_group::Stage;
    use egui::accesskit::Role;
    let (mut app, ctx) = new_group_dialog();
    press_labelled(&mut app, &ctx, "New group", Role::Button);
    press_member(&mut app, &ctx, SAMPLES[0].id);
    press_member(&mut app, &ctx, SAMPLES[0].id);
    assert!(app.new_group.is_none(), "nobody picked: the plain list");
    assert_eq!(app.dialog, Some(Dialog::NewChat));

    press_labelled(&mut app, &ctx, "New group", Role::Button);
    press_member(&mut app, &ctx, SAMPLES[0].id);
    press_labelled(&mut app, &ctx, "Next", Role::Button);
    // The pill, not the header's arrow: both say Back.
    let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
    let back = nodes
        .iter()
        .filter(|(label, role, _)| label == "Back" && *role == Role::Button)
        .map(|(_, _, pos)| *pos)
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap();
    press_at(&mut app, &ctx, back);
    assert_eq!(app.new_group.as_ref().unwrap().stage, Stage::Choosing);
    assert_eq!(app.new_group.as_ref().unwrap().members, [SAMPLES[0].id]);
    // The header's arrow, beside the heading.
    let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
    let heading = nodes
        .iter()
        .find(|(label, _, _)| label == "Add group members")
        .map(|(_, _, pos)| *pos)
        .unwrap();
    let arrow = nodes
        .iter()
        .filter(|(label, role, _)| label == "Back" && *role == Role::Button)
        .map(|(_, _, pos)| *pos)
        .min_by(|a, b| a.distance(heading).total_cmp(&b.distance(heading)))
        .unwrap();
    press_at(&mut app, &ctx, arrow);
    assert!(app.new_group.is_none());

    press_labelled(&mut app, &ctx, "New group", Role::Button);
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    render(&mut app, &ctx);
    assert_eq!(app.dialog, None);
    assert!(app.new_group.is_none());
}

/// The choosing step's search narrows the list, and checking someone
/// clears it for the next name.
#[test]
fn checking_someone_clears_the_search_for_the_next_name() {
    let (mut app, ctx) = new_group_dialog();
    press_labelled(&mut app, &ctx, "New group", egui::accesskit::Role::Button);
    frame_with(&mut app, &ctx, vec![egui::Event::Text("katherine".into())]);
    render(&mut app, &ctx);
    assert_eq!(app.new_chat_search, "katherine");
    let listed = |ctx: &egui::Context, id: &str| {
        ctx.data(|data| data.get_temp::<egui::Rect>(crate::ui::new_group::member_row_id(id)))
    };
    ctx.data_mut(|data| {
        data.remove::<egui::Rect>(crate::ui::new_group::member_row_id(SAMPLES[0].id))
    });
    render(&mut app, &ctx);
    assert!(listed(&ctx, SAMPLES[0].id).is_none(), "Ada is not a match");
    press_member(&mut app, &ctx, SAMPLES[3].id);
    assert!(app.new_chat_search.is_empty());
    assert_eq!(app.new_group.as_ref().unwrap().members, [SAMPLES[3].id]);
}

/// Resting the pointer on a chat row's cut-short preview shows the whole
/// last message, sender first in a group; a preview that already fits
/// shows nothing more, and neither does a row showing typing or a row
/// whose menu is open.
#[test]
fn hovering_a_cut_short_preview_shows_the_whole_last_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let group = SAMPLES[4].id;
    let direct = SAMPLES[2].id;
    // The sample has someone typing here, which the row shows instead.
    let typing = SAMPLES[1].id;
    let long = "The venue moved to the courtyard because the hall is being painted, \
                bring a jacket since it gets cold after sunset and the tail marker";
    let sender = "4930111222333@s.whatsapp.net";
    for chat in app.chats.iter_mut() {
        if chat.id == group || chat.id == typing {
            chat.last = Some(crate::model::LastMessage {
                labelled: false,
                from_me: false,
                sender: sender.into(),
                sender_name: Some("Linus Example".into()),
                summary: long.into(),
                full: long.into(),
                status: Delivery::Read,
            });
        } else if chat.id == direct {
            chat.last = Some(crate::model::LastMessage {
                labelled: false,
                from_me: false,
                sender: direct.into(),
                sender_name: None,
                summary: "Short one".into(),
                full: "Short one".into(),
                status: Delivery::Read,
            });
        }
    }
    let name = app.display_name_or(sender, Some("Linus Example"));
    let prefix = format!("{}: ", name.split_whitespace().next().unwrap());
    render(&mut app, &ctx);
    let long_area = ctx
        .read_response(crate::ui::chats::preview_id(group))
        .expect("a cut-short preview registers its hover area")
        .rect;
    assert!(
        ctx.read_response(crate::ui::chats::preview_id(direct))
            .is_none(),
        "a preview that fits registers none"
    );
    assert!(
        ctx.read_response(crate::ui::chats::preview_id(typing))
            .is_none(),
        "a row showing typing offers no tooltip"
    );
    // Rests the pointer on the preview line of `chat` past the tooltip
    // delay and returns every text painted in the last frame.
    let clock = std::cell::Cell::new(10.0);
    let rest_on = |app: &mut App, chat: &str| -> Vec<String> {
        let index = |id: &str| app.chats.iter().position(|row| row.id == id).unwrap();
        let offset = (index(chat) as f32 - index(group) as f32) * crate::theme::ROW_HEIGHT;
        let pos = long_area.left_center() + egui::vec2(20.0, offset);
        let mut shapes = Vec::new();
        for step in 0..6 {
            clock.set(clock.get() + 0.3);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1180.0, 780.0),
                    )),
                    time: Some(clock.get()),
                    events: if step == 0 {
                        vec![egui::Event::PointerMoved(pos)]
                    } else {
                        Vec::new()
                    },
                    ..Default::default()
                },
                |ui| {
                    let ctx = ui.ctx().clone();
                    app.background_frame(&ctx);
                    app.frame_ui(ui);
                },
            );
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        shapes
            .into_iter()
            .filter_map(|clipped| match clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    };

    // A galley keeps its whole text however much of it shows, so the
    // row's own preview counts once and the tooltip adds a second.
    let count = |texts: &[String], needle: &str| {
        texts.iter().filter(|text| text.contains(needle)).count()
    };
    let texts = rest_on(&mut app, group);
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with(&prefix) && text.contains("tail marker")),
        "the tooltip shows the whole message after the group sender: {texts:?}"
    );

    let texts = rest_on(&mut app, direct);
    assert_eq!(
        count(&texts, "Short one"),
        1,
        "a preview that fits shows no tooltip"
    );
    assert_eq!(
        count(&texts, "tail marker"),
        1,
        "only the group row shows it"
    );

    app.open_chat_menu = Some(group.into());
    let texts = rest_on(&mut app, group);
    assert_eq!(
        count(&texts, "tail marker"),
        1,
        "an open menu hides the tooltip"
    );
}

/// The panel says when a contact was last seen as the chat header does:
/// with the day and the time, in the reader's language.
#[test]
fn the_panel_says_when_a_contact_was_last_seen_as_the_header_does() {
    fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
            _ => {}
        }
    }
    let mut app = app();
    apply_flags(&mut app, Some("info"));
    let chat = app.open_chat.clone().expect("a chat");
    let seen = jiff::Timestamp::now().as_second() - 86_400;
    app.presence.insert(
        chat,
        crate::app::Presence {
            online: false,
            last_seen: Some(seen),
        },
    );
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut shapes = Vec::new();
    for _ in 0..3 {
        shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    }
    let mut drawn = Vec::new();
    for clipped in &shapes {
        texts(&clipped.shape, &mut drawn);
    }
    let line = crate::util::last_seen(app.locale, seen);
    assert_eq!(
        drawn.iter().filter(|text| **text == line).count(),
        2,
        "the header and the panel both say {line:?}"
    );
}

/// The info pages open the panel on the sample chat, listed from the
/// sample's own messages: the overview, and each tab of the media view,
/// with something to show on every one.
#[test]
fn info_pages_open_the_panel_on_each_view_with_content() {
    use crate::model::{InfoView, MediaTab};
    for (page, view) in [
        ("info", InfoView::Overview),
        ("info-media", InfoView::Media(MediaTab::Media)),
        ("info-docs", InfoView::Media(MediaTab::Docs)),
        ("info-links", InfoView::Media(MediaTab::Links)),
    ] {
        let mut app = app();
        apply_flags(&mut app, Some(page));
        let info = app
            .info
            .as_ref()
            .unwrap_or_else(|| panic!("{page} opens the panel"));
        assert_eq!(info.view, view, "{page}");
        assert_eq!(info.chat, app.open_chat.clone().expect("a chat"), "{page}");
        let listing = app.info_media.as_ref().expect("the sample is listed");
        assert!(listing.media.len() >= 3, "{page}: pictures and a video");
        assert!(
            listing
                .media
                .iter()
                .any(|row| matches!(row.content, Content::Video { .. })),
            "{page}: a video"
        );
        assert!(!listing.docs.is_empty(), "{page}: a document");
        assert!(!listing.links.is_empty(), "{page}: a link");
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        assert_eq!(
            ctx.data(|data| data.get_temp::<bool>(crate::ui::info::docked_id())),
            Some(true),
            "{page}: the panel is drawn beside the chat"
        );
    }
    // The group has media of its own to show.
    let mut app = app();
    apply_flags(&mut app, Some("group-info"));
    let listing = app.info_media.as_ref().expect("the group is listed");
    assert!(!listing.media.is_empty(), "the group's photo");
}

/// The info panel's header ends where the chat header beside it ends, so
/// their edges meet in one line (#639), in the plain themes and the
/// vibrant ones.
#[test]
fn the_info_panel_header_ends_level_with_the_chat_header() {
    for page in ["group-info", "light,group-info", "messages,group-info"] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some(page));
        render(&mut app, &ctx);
        let chat = ctx
            .data(|data| data.get_temp::<egui::Rect>(crate::ui::conversation::header_rect_id()))
            .expect("the chat header");
        let edge = ctx
            .data(|data| data.get_temp::<f32>(crate::ui::info::header_edge_id()))
            .expect("the info header");
        assert_eq!(edge, chat.bottom(), "{page}");
    }
}

/// The group dialog offers the pencil and the photo menu only when we may
/// change the group's info, and not while a change is on its way.
#[test]
fn group_info_offers_editing_only_when_allowed() {
    use crate::ui::info::{group_name_button_id, group_photo_id};
    for (page, offered) in [
        ("group-info", true),
        ("group-info-locked", false),
        ("group-info-saving", false),
    ] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some(page));
        render(&mut app, &ctx);
        let drawn = |id| ctx.data(|data| data.get_temp::<egui::Rect>(id)).is_some();
        assert_eq!(drawn(group_name_button_id()), offered, "{page}: the pencil");
        assert_eq!(drawn(group_photo_id()), offered, "{page}: the photo menu");
    }
}

/// The panel offers each part of running a group to whoever may use it:
/// everything to an admin, adding and the link to members of a group
/// that lets them, and nothing to members of one that does not.
#[test]
fn group_management_is_offered_by_role() {
    use crate::ui::info::{
        add_members_row_id, invite_link_id, member_menu_id, permissions_row_id, reset_link_id,
    };
    for (page, permissions, add, link, reset, menus) in [
        ("group-admin", true, true, true, true, true),
        ("group-info", false, true, true, false, false),
        ("group-info-locked", false, false, false, false, false),
    ] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some(page));
        if page != "group-admin" {
            // The link the member's panel asks for, as WhatsApp answers.
            let chat = app.open_chat.clone().unwrap();
            app.info_invite = Some((
                chat,
                crate::group_admin::LinkState::Known(
                    crate::group_admin::InviteLink::new(DEMO_INVITE_LINK.into()).unwrap(),
                ),
            ));
        }
        render(&mut app, &ctx);
        let drawn = |id| ctx.data(|data| data.get_temp::<egui::Rect>(id)).is_some();
        assert_eq!(
            drawn(permissions_row_id()),
            permissions,
            "{page}: permissions"
        );
        assert_eq!(drawn(add_members_row_id()), add, "{page}: add members");
        assert_eq!(drawn(invite_link_id()), link, "{page}: the link");
        assert_eq!(drawn(reset_link_id()), reset, "{page}: reset");
        assert_eq!(drawn(member_menu_id(JONAS)), menus, "{page}: member menus");
        assert!(
            !drawn(member_menu_id(ME)),
            "{page}: never a menu for ourselves"
        );
    }
}

/// The panel asks for the link once, and a member of a group that keeps
/// it for admins never asks.
#[test]
fn the_invite_link_is_asked_for_once_and_only_when_shared() {
    use crate::backend::Command;
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    apply_flags(&mut app, Some("group-admin"));
    app.info_invite = None;
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let asked = app
        .backend
        .take_demo_commands()
        .into_iter()
        .filter(|command| {
            matches!(command, Command::GroupInviteLink { chat, reset: false } if chat == FAMILY)
        })
        .count();
    assert_eq!(asked, 1);
    assert_eq!(
        app.info_invite,
        Some((FAMILY.to_owned(), crate::group_admin::LinkState::Loading))
    );

    let mut app = self::app();
    app.backend.record_demo_commands();
    apply_flags(&mut app, Some("group-info-locked"));
    app.attach(&ctx);
    let chat = app.open_chat.clone().unwrap();
    app.actions
        .push(crate::model::Action::FetchInviteLink(chat));
    render(&mut app, &ctx);
    assert!(
        !app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(command, Command::GroupInviteLink { .. })),
        "the group keeps its link for admins"
    );
}

/// Copy link puts the link on the clipboard and says so; Reset link asks
/// first, then revokes it.
#[test]
fn the_invite_link_is_copied_and_reset_from_the_panel() {
    use crate::backend::Command;
    use crate::ui::info::{copy_link_id, reset_link_id};
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    apply_flags(&mut app, Some("group-admin"));
    render(&mut app, &ctx);
    let mut copied = Vec::new();
    let mut click =
        |app: &mut App, id: egui::Id| {
            let pos = ctx
                .data(|data| data.get_temp::<egui::Rect>(id))
                .expect("the control is on screen")
                .center();
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            for events in [
                vec![egui::Event::PointerMoved(pos), press(true)],
                vec![press(false)],
                Vec::new(),
            ] {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1180.0, 780.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let ctx = ui.ctx().clone();
                        app.background_frame(&ctx);
                        app.frame_ui(ui);
                    },
                );
                output.textures_delta.clear();
                copied.extend(output.platform_output.commands.into_iter().filter_map(
                    |command| match command {
                        egui::OutputCommand::CopyText(text) => Some(text),
                        _ => None,
                    },
                ));
            }
        };
    click(&mut app, copy_link_id());
    click(&mut app, reset_link_id());
    assert_eq!(copied, [DEMO_INVITE_LINK]);
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message == "Invite link copied"),
        "the copy is announced"
    );
    assert_eq!(
        app.dialog,
        Some(Dialog::ConfirmResetInviteLink(FAMILY.to_owned())),
        "a reset asks first"
    );
    assert!(
        !app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(command, Command::GroupInviteLink { reset: true, .. })),
        "nothing is revoked before the answer"
    );
    app.actions
        .push(crate::model::Action::ResetInviteLink(FAMILY.to_owned()));
    render(&mut app, &ctx);
    assert!(app.dialog.is_none());
    assert!(
        app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(
                command,
                Command::GroupInviteLink { chat, reset: true } if chat == FAMILY
            ))
    );
}

/// Turning a permission's switch asks WhatsApp; the switch itself waits
/// for the answer. Every one of WhatsApp's four is there.
#[test]
fn a_permission_switch_sends_the_change() {
    use crate::backend::Command;
    use crate::group_admin::Permission;
    use crate::ui::info::permission_switch_id;
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    apply_flags(&mut app, Some("group-permissions"));
    render(&mut app, &ctx);
    for permission in Permission::ALL {
        assert!(
            ctx.data(|data| data.get_temp::<egui::Rect>(permission_switch_id(permission)))
                .is_some(),
            "{permission:?} is drawn"
        );
    }
    let pos = ctx
        .data(|data| {
            data.get_temp::<egui::Rect>(permission_switch_id(Permission::SendMessages))
        })
        .unwrap()
        .center();
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(pos), press(true)],
    );
    frame_with(&mut app, &ctx, vec![press(false)]);
    render(&mut app, &ctx);
    let sent = app.backend.take_demo_commands();
    assert!(
        sent.iter().any(|command| matches!(
            command,
            Command::SetGroupPermission {
                chat,
                permission: Permission::SendMessages,
                members: false,
            } if chat == FAMILY
        )),
        "only admins may send now: {sent:?}"
    );
    assert_eq!(
        Permission::SendMessages.value(app.chat(FAMILY).unwrap()),
        Some(true),
        "nothing changes before WhatsApp accepts it"
    );
}

/// Add members offers only people outside the group, and Add sends the
/// picked ones.
#[test]
fn add_members_offers_outsiders_and_sends_the_picked() {
    use crate::backend::Command;
    use crate::ui::new_group::member_row_id;
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    apply_flags(&mut app, Some("group-add-members"));
    render(&mut app, &ctx);
    let drawn = |id: &str| {
        ctx.data(|data| data.get_temp::<egui::Rect>(member_row_id(id)))
            .is_some()
    };
    assert!(drawn(DOROTHY), "someone outside the group");
    assert!(!drawn(JONAS), "a member is not offered");
    app.actions.push(crate::model::Action::AddGroupMembers);
    render(&mut app, &ctx);
    assert!(app.backend.take_demo_commands().iter().any(|command| matches!(
        command,
        Command::AddGroupMembers { chat, members } if chat == FAMILY && members == &[DOROTHY.to_owned()]
    )));
    assert!(app.new_group.as_ref().is_some_and(|draft| draft.creating));
}

/// The member menu offers what the member may be made: Mira is an admin,
/// Jonas is not. Remove asks first.
#[test]
fn the_member_menu_follows_each_members_role() {
    use crate::group_admin::{MemberChange, member_changes};
    fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
            _ => {}
        }
    }
    let mut app = app();
    apply_flags(&mut app, Some("group-admin-menu"));
    let chat = app.chat(FAMILY).unwrap().clone();
    let mira = "491702222222@s.whatsapp.net";
    assert_eq!(
        member_changes(&chat, JONAS, &[ME]),
        [MemberChange::Promote, MemberChange::Remove]
    );
    assert_eq!(
        member_changes(&chat, mira, &[ME]),
        [MemberChange::Demote, MemberChange::Remove]
    );
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let shapes = (0..3)
        .map(|_| frame_sized(&mut app, &ctx, 780.0, Vec::new()))
        .last()
        .unwrap();
    let mut drawn = Vec::new();
    for clipped in &shapes {
        texts(&clipped.shape, &mut drawn);
    }
    for label in ["Make group admin", "Remove from group", "Group admin"] {
        assert!(drawn.iter().any(|text| text == label), "{label}: {drawn:?}");
    }
}

/// The timer line says what WhatsApp says: a duration for a chat with one,
/// "Off" for a chat the phone turned it off for, and nothing at all for a
/// chat nobody has mentioned a timer for, which includes a frame where the
/// row was drawn a moment ago and the chat changed under it.
#[test]
fn chat_info_says_the_timer_and_hides_what_it_does_not_know() {
    use crate::ui::dialogs::disappearing_timer_id;
    for (page, expected) in [
        (
            "disappearing,group-info",
            Some("Disappearing messages: 24 hours"),
        ),
        (
            "disappearing-direct,info",
            Some("Disappearing messages: 7 days"),
        ),
        ("disappearing-off,info", Some("Disappearing messages: Off")),
        // A chat whose timer nobody has mentioned still offers the choice,
        // labelled without a value rather than guessing "Off".
        ("group-info", Some("Disappearing messages")),
        ("info", Some("Disappearing messages")),
        // A group we have left takes no new settings, so no row.
        ("disappearing,left-group,group-info", None),
        // An uneditable group with no known timer has nothing to show.
        ("disappearing,group-info-locked", None),
        (
            "disappearing-readonly-group",
            Some("Disappearing messages: 24 hours"),
        ),
    ] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some(page));
        render(&mut app, &ctx);
        let drawn = ctx
            .data(|data| {
                data.get_temp::<Option<crate::ui::dialogs::TimerRow>>(disappearing_timer_id())
            })
            .flatten();
        assert_eq!(
            drawn.as_ref().map(|row| row.text.as_str()),
            expected,
            "{page}: the timer row"
        );
        let Some(row) = drawn else { continue };
        // The row stays inside the dialog, whatever a translation measures.
        let width = ctx.content_rect().width();
        assert!(
            row.rect.width() <= width,
            "{page}: {} wider than the window",
            row.rect.width()
        );
        assert!(row.rect.height() > 0.0, "{page}: drawn with no height");
    }
}

#[test]
fn timer_notices_can_be_reached_with_keyboard_navigation() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("disappearing-notice-group"));
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let notice = "whatsappbro-timer-demo-group";
    app.message_cursor.insert(chat.clone(), notice.into());
    app.reveal_cursor = true;
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    let notice_ring = ring(&ctx).expect("the current notice has a focus ring");
    assert!(notice_ring.is_positive());
    press_key(&mut app, &ctx, egui::Key::ArrowUp, egui::Modifiers::NONE);
    assert_ne!(
        app.message_cursor.get(&chat).map(String::as_str),
        Some(notice)
    );
    press_key(&mut app, &ctx, egui::Key::ArrowDown, egui::Modifiers::NONE);
    assert_eq!(
        app.message_cursor.get(&chat).map(String::as_str),
        Some(notice)
    );
    assert_eq!(ring(&ctx), Some(notice_ring));
}

#[test]
fn timer_controls_remain_read_only_when_group_editing_is_unavailable() {
    for seconds in [0, 86_400] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some("group-info-locked"));
        let chat = app.open_chat.clone().unwrap();
        app.chats
            .iter_mut()
            .find(|row| row.id == chat)
            .unwrap()
            .ephemeral_expiration = Some(seconds);
        // Even a held-open demo menu must not bypass the permissions.
        app.open_timer_menu = Some(chat.clone());
        for _ in 0..3 {
            render(&mut app, &ctx);
        }
        let row = ctx
            .data(|data| {
                data.get_temp::<Option<crate::ui::dialogs::TimerRow>>(
                    crate::ui::dialogs::disappearing_timer_id(),
                )
            })
            .flatten()
            .expect("a known timer remains visible");
        assert_eq!(
            row.text,
            crate::util::disappearing_line(app.locale, Some(seconds)).unwrap()
        );
        let control = egui::Id::new(("disappearing-timer-control", chat.as_str()));
        assert!(!ctx.read_response(control).unwrap().sense.senses_click());
        assert!(!egui::Popup::is_id_open(&ctx, control.with("popup")));
        assert!(
            !app.actions.iter().any(|action| matches!(
                action,
                crate::model::Action::SetDisappearingTimer { .. }
            ))
        );
    }
}

#[test]
fn timer_changes_show_saving_for_direct_and_group_chats() {
    for page in ["disappearing-saving", "disappearing-saving-group"] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some(page));
        let chat = app.open_chat.clone().unwrap();
        let mut shapes = Vec::new();
        for _ in 0..3 {
            shapes = frame_sized(&mut app, &ctx, 1000.0, Vec::new());
        }
        fn says_saving(shape: &egui::Shape) -> bool {
            match shape {
                egui::Shape::Text(text) => text.galley.text() == "Saving…",
                egui::Shape::Vec(shapes) => shapes.iter().any(says_saving),
                _ => false,
            }
        }
        assert!(
            shapes.iter().any(|shape| says_saving(&shape.shape)),
            "{page}: saving feedback"
        );
        let control = egui::Id::new(("disappearing-timer-control", chat.as_str()));
        assert!(
            !ctx.read_response(control).unwrap().sense.senses_click(),
            "{page}: disabled while saving"
        );
        app.timer_saving.remove(&chat);
        for _ in 0..3 {
            shapes = frame_sized(&mut app, &ctx, 1000.0, Vec::new());
        }
        assert!(
            !shapes.iter().any(|shape| says_saving(&shape.shape)),
            "{page}: saving cleared"
        );
        assert!(
            ctx.read_response(control).unwrap().sense.senses_click(),
            "{page}: editable again"
        );
    }
}

/// A chat whose timer is not known draws no row, even in the same context
/// that just drew one: the marker records each frame, so the last frame's
/// row cannot be read back as this frame's.
#[test]
fn the_timer_row_does_not_outlive_its_chat() {
    use crate::ui::dialogs::disappearing_timer_id;
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("disappearing-off,info"));
    render(&mut app, &ctx);
    let drawn = |ctx: &egui::Context| {
        ctx.data(|data| {
            data.get_temp::<Option<crate::ui::dialogs::TimerRow>>(disappearing_timer_id())
        })
        .flatten()
    };
    assert_eq!(
        drawn(&ctx).map(|row| row.text),
        Some("Disappearing messages: Off".to_owned())
    );

    // The same panel, now a chat whose timer nobody has mentioned: the
    // row is redrawn for it without a value, never carrying the old one.
    app.open_chat = Some(SAMPLES[3].id.to_owned());
    info_sample(&mut app, SAMPLES[3].id, InfoView::Overview);
    render(&mut app, &ctx);

    assert_eq!(
        drawn(&ctx).map(|row| row.text),
        Some("Disappearing messages".to_owned()),
        "the previous chat's row is still marked"
    );
}

#[test]
fn group_description_is_shown_in_group_info() {
    let mut app = app();
    apply_flags(&mut app, Some("group-info"));
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut shapes = Vec::new();
    for _ in 0..3 {
        shapes = frame_sized(&mut app, &ctx, 800.0, Vec::new());
    }
    fn has_heading(shape: &egui::Shape) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.text() == "Description",
            egui::Shape::Vec(shapes) => shapes.iter().any(has_heading),
            _ => false,
        }
    }
    assert!(shapes.iter().any(|shape| has_heading(&shape.shape)));
}

#[test]
fn group_description_layout_handles_absent_and_long_text_in_both_themes() {
    fn description_shape(shape: &egui::Shape) -> Option<&egui::epaint::TextShape> {
        match shape {
            egui::Shape::Text(text)
                if text.galley.text().starts_with("Description fixture") =>
            {
                Some(text)
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(description_shape),
            _ => None,
        }
    }
    fn has_heading(shape: &egui::Shape) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.text() == "Description",
            egui::Shape::Vec(shapes) => shapes.iter().any(has_heading),
            _ => false,
        }
    }
    let long = (0..40)
        .map(|line| format!("Description fixture line {line} 🦀"))
        .collect::<Vec<_>>()
        .join("\n");
    for page in ["group-info", "group-info,light"] {
        for (width, height) in [(1280.0, 800.0), (900.0, 600.0)] {
            for description in [
                None,
                Some(""),
                Some("Description fixture first 🦀\nSecond line\nThird line"),
                Some(long.as_str()),
            ] {
                let mut app = app();
                apply_flags(&mut app, Some(page));
                app.chats
                    .iter_mut()
                    .find(|chat| chat.id == SAMPLES[1].id)
                    .unwrap()
                    .group_description = description.map(str::to_owned);
                let ctx = egui::Context::default();
                app.attach(&ctx);
                let mut shapes = Vec::new();
                for _ in 0..3 {
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, height),
                            )),
                            ..Default::default()
                        },
                        |ui| {
                            app.background_frame(ui.ctx());
                            app.frame_ui(ui);
                        },
                    );
                    shapes = std::mem::take(&mut output.shapes);
                    output.textures_delta.clear();
                }
                assert_eq!(
                    shapes.iter().any(|shape| has_heading(&shape.shape)),
                    description.is_some_and(|text| !text.is_empty()),
                    "{page}, {width}x{height}"
                );
                if description.is_some_and(|text| !text.is_empty()) {
                    fn footer(shape: &egui::Shape) -> Option<&egui::epaint::TextShape> {
                        match shape {
                            egui::Shape::Text(text) if text.galley.text() == "Archive" => {
                                Some(text)
                            }
                            egui::Shape::Vec(shapes) => shapes.iter().find_map(footer),
                            _ => None,
                        }
                    }
                    let footer = shapes
                        .iter()
                        .find_map(|shape| footer(&shape.shape))
                        .expect("the panel actions are drawn");
                    assert!(
                        footer.pos.y >= 0.0
                            && footer.pos.y + footer.galley.rect.max.y <= height,
                        "the panel actions stay on screen: {page}, {width}x{height}"
                    );
                    let (clipped, text) = shapes
                        .iter()
                        .find_map(|clipped| {
                            description_shape(&clipped.shape).map(|text| (clipped, text))
                        })
                        .expect("the description is drawn");
                    if description == Some(long.as_str()) {
                        assert!(
                            text.galley.text().contains("line 39"),
                            "all lines remain available to scroll"
                        );
                        assert!(text.galley.rows.len() >= 40);
                    }
                    assert!(
                        clipped.clip_rect.height() <= 121.0,
                        "description scroll area stays bounded"
                    );
                    assert!(
                        clipped.clip_rect.min.y >= 0.0 && clipped.clip_rect.max.y <= height
                    );
                }
            }
        }
    }
}

#[test]
fn group_description_can_be_selected_and_copied_with_line_breaks_and_emoji() {
    let mut app = app();
    apply_flags(&mut app, Some("group-info"));
    let description = "Description fixture 🦀\nSecond line";
    app.chats
        .iter_mut()
        .find(|chat| chat.id == SAMPLES[1].id)
        .unwrap()
        .group_description = Some(description.into());
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let draw = |app: &mut App, events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                app.background_frame(ui.ctx());
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
        output
    };
    let mut output = draw(&mut app, Vec::new());
    for _ in 0..2 {
        output = draw(&mut app, Vec::new());
    }
    fn find(shape: &egui::Shape) -> Option<&egui::epaint::TextShape> {
        match shape {
            egui::Shape::Text(text)
                if text.galley.text().starts_with("Description fixture") =>
            {
                Some(text)
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
            _ => None,
        }
    }
    let text = output
        .shapes
        .iter()
        .find_map(|shape| find(&shape.shape))
        .expect("description label");
    let start = text.pos
        + text
            .galley
            .rows
            .first()
            .unwrap()
            .rect()
            .left_center()
            .to_vec2()
        + egui::vec2(1.0, 0.0);
    let end = text.pos
        + text
            .galley
            .rows
            .last()
            .unwrap()
            .rect()
            .right_center()
            .to_vec2()
        + egui::vec2(4.0, 0.0);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    draw(
        &mut app,
        vec![egui::Event::PointerMoved(start), button(start, true)],
    );
    draw(&mut app, vec![egui::Event::PointerMoved(end)]);
    draw(&mut app, vec![button(end, false)]);
    let copied = draw(&mut app, vec![egui::Event::Copy]);
    assert!(copied.platform_output.commands.iter().any(
        |command| matches!(command, egui::OutputCommand::CopyText(text) if text == description)
    ));
}

/// The pencil opens the name editor; Enter renames the group on WhatsApp,
/// an unchanged name sends nothing, and Escape cancels without closing the
/// dialog. The photo opens its menu.
#[test]
fn a_group_is_renamed_from_its_info_dialog() {
    use crate::backend::Command;
    use crate::ui::info::{group_name_button_id, group_photo_id};
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    apply_flags(&mut app, Some("group-info"));
    render(&mut app, &ctx);
    let group = SAMPLES[1].id;
    let click = |app: &mut App, id: egui::Id| {
        let pos = ctx
            .data(|data| data.get_temp::<egui::Rect>(id))
            .expect("the control is on screen")
            .center();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(app, &ctx, vec![egui::Event::PointerMoved(pos), press(true)]);
        frame_with(app, &ctx, vec![press(false)]);
        render(app, &ctx);
    };
    let enter = |app: &mut App| {
        frame_with(
            app,
            &ctx,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        render(app, &ctx);
        app.backend.take_demo_commands()
    };

    click(&mut app, group_name_button_id());
    assert_eq!(app.group_name_edit.as_deref(), Some("Rust Berlin"));
    // Unchanged: the editor closes and nothing is sent.
    let sent = enter(&mut app);
    assert!(app.group_name_edit.is_none());
    assert!(
        !sent
            .iter()
            .any(|command| matches!(command, Command::SetGroupName { .. })),
        "an unchanged name is not sent"
    );

    click(&mut app, group_name_button_id());
    app.group_name_edit = Some("  Rust Berlin meetups ".into());
    render(&mut app, &ctx);
    let sent = enter(&mut app);
    assert!(
        sent.iter().any(|command| matches!(command,
            Command::SetGroupName { chat, name }
                if chat == group && name == "Rust Berlin meetups")),
        "Enter renames the group, trimmed"
    );
    assert!(app.group_name_edit.is_none());
    assert_eq!(
        app.chat(group).map(|chat| chat.name.as_str()),
        Some("Rust Berlin"),
        "the name waits for WhatsApp to accept it"
    );

    click(&mut app, group_name_button_id());
    assert!(app.group_name_edit.is_some());
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);
    assert!(app.group_name_edit.is_none(), "Escape cancels the rename");
    assert!(app.info.is_some(), "and keeps the panel");

    click(&mut app, group_photo_id());
    assert!(egui::Popup::is_any_open(&ctx), "the photo opens its menu");
    app.actions
        .push(crate::model::Action::RemoveGroupPicture(group.into()));
    render(&mut app, &ctx);
    assert!(
        app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(
                command,
                Command::SetGroupPicture { chat, jpeg: None } if chat == group
            )),
        "Remove photo asks WhatsApp to remove it"
    );
}

#[test]
fn the_speed_chip_cycles_and_the_menu_offers_every_speed() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    // The speed row only appears for a downloaded clip, so give the open
    // sample chat one voice message that carries a media path.
    let chat = sample_ids()[0].to_owned();
    let mut clip = media("audio/ogg; codecs=opus", 12_000, None, None);
    clip.path = Some(std::path::PathBuf::from("demo/voice.ogg"));
    app.conversations.get_mut(&chat).unwrap().messages = vec![message(
        &chat,
        "voice-speed",
        false,
        100,
        Content::Audio {
            media: clip,
            seconds: Some(5),
            voice_note: true,
            waveform: demo_waveform(),
        },
    )];
    render(&mut app, &ctx);
    let click = |app: &mut App, id: egui::Id, button: egui::PointerButton| {
        let pos = ctx
            .data(|data| data.get_temp::<egui::Rect>(id))
            .expect("the speed control is on screen")
            .center();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(app, &ctx, vec![egui::Event::PointerMoved(pos), press(true)]);
        frame_with(app, &ctx, vec![press(false)]);
        // Draw once more so a menu opened by the click is laid out.
        frame_with(app, &ctx, Vec::new());
    };
    let chip = crate::ui::conversation::speed_chip_id(&chat, "voice-speed");
    // The chip cycles 1x, 1.5x, and 2x, as on the phone.
    for expected in [1.5, 2.0, 1.0] {
        click(&mut app, chip, egui::PointerButton::Primary);
        assert_eq!(app.player.speed(), expected);
        assert_eq!(app.settings.voice_speed, expected);
    }
    // Right-clicking it opens the message menu, which lists every speed.
    for option in crate::audio::SPEEDS.into_iter().rev() {
        click(&mut app, chip, egui::PointerButton::Secondary);
        let choice = crate::ui::conversation::speed_button_id(&chat, "voice-speed", option);
        click(&mut app, choice, egui::PointerButton::Primary);
        assert_eq!(
            app.settings.voice_speed, option,
            "choosing {option}x from the menu reaches App and settings"
        );
    }
}

/// In a chat with its own speed, the chip and the message menu change
/// that chat's speed and leave the one in Settings alone.
#[test]
fn a_chat_with_its_own_speed_changes_only_its_own() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.settings.voice_speed = 2.0;
    let chat = sample_ids()[0].to_owned();
    app.chat_mut(&chat).unwrap().voice_speed = Some(1.0);
    let mut clip = media("audio/ogg; codecs=opus", 12_000, None, None);
    clip.path = Some(std::path::PathBuf::from("demo/voice.ogg"));
    app.conversations.get_mut(&chat).unwrap().messages = vec![message(
        &chat,
        "voice-speed",
        false,
        100,
        Content::Audio {
            media: clip,
            seconds: Some(5),
            voice_note: true,
            waveform: demo_waveform(),
        },
    )];
    render(&mut app, &ctx);
    let click = |app: &mut App, id: egui::Id, button: egui::PointerButton| {
        let pos = ctx
            .data(|data| data.get_temp::<egui::Rect>(id))
            .expect("the speed control is on screen")
            .center();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(app, &ctx, vec![egui::Event::PointerMoved(pos), press(true)]);
        frame_with(app, &ctx, vec![press(false)]);
        frame_with(app, &ctx, Vec::new());
    };
    // The chip starts from the chat's 1x, not the 2x in Settings.
    let chip = crate::ui::conversation::speed_chip_id(&chat, "voice-speed");
    click(&mut app, chip, egui::PointerButton::Primary);
    assert_eq!(app.chat(&chat).unwrap().voice_speed, Some(1.5));
    assert_eq!(app.player.speed(), 1.5);
    assert_eq!(app.settings.voice_speed, 2.0);
    click(&mut app, chip, egui::PointerButton::Secondary);
    let choice = crate::ui::conversation::speed_button_id(&chat, "voice-speed", 1.25);
    click(&mut app, choice, egui::PointerButton::Primary);
    assert_eq!(app.chat(&chat).unwrap().voice_speed, Some(1.25));
    assert_eq!(app.settings.voice_speed, 2.0);
}
