use super::*;


#[test]
fn blocking_confirmations_route_clicks_and_keep_the_last_confirmed_state() {
    use egui::accesskit::Role;
    for (page, label, blocked, from_list) in [
        ("info", "Block contact", true, false),
        ("blocked-contacts", "Unblock", false, true),
    ] {
        for light in [false, true] {
            let mut app = app();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            app.attach(&ctx);
            apply_flags(
                &mut app,
                Some(&format!("{page}{}", if light { ",light" } else { "" })),
            );
            let target = if from_list { DOROTHY } else { SAMPLES[0].id };
            if from_list {
                // Exercise unblocking someone who has no local chat.
                app.blocklist.ids = Some([target.into()].into());
                assert!(app.chat(target).is_none());
            }
            render(&mut app, &ctx);
            app.backend.take_demo_commands();
            let confirmation = Dialog::ConfirmBlock {
                chat: target.into(),
                blocked,
                from_list,
            };
            let parent = from_list.then_some(Dialog::BlockedContacts);
            let positive = if blocked { "Block" } else { "Unblock" };
            press_labelled(&mut app, &ctx, label, Role::Button);
            assert_eq!(app.dialog, Some(confirmation.clone()));
            // A refresh arriving while the confirmation is open disables
            // its write, but Cancel must remain usable.
            app.blocklist.loading = true;
            press_labelled(&mut app, &ctx, positive, Role::Button);
            assert_eq!(app.dialog, Some(confirmation));
            press_labelled(&mut app, &ctx, "Cancel", Role::Button);
            assert_eq!(app.dialog, parent);
            assert!(
                !app.backend
                    .take_demo_commands()
                    .iter()
                    .any(|command| matches!(
                        command,
                        crate::backend::Command::SetBlocked { .. }
                    ))
            );
            app.blocklist.loading = false;
            render(&mut app, &ctx);
            press_labelled(&mut app, &ctx, label, Role::Button);
            assert_eq!(
                app.dialog,
                Some(Dialog::ConfirmBlock {
                    chat: target.into(),
                    blocked,
                    from_list,
                }),
                "{page}, light={light}: reopen confirmation"
            );
            press_labelled(&mut app, &ctx, positive, Role::Button);
            let writes: Vec<_> = app
                .backend
                .take_demo_commands()
                .into_iter()
                .filter_map(|command| match command {
                    crate::backend::Command::SetBlocked { chat, blocked } => {
                        Some((chat, blocked))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                writes,
                [(target.to_owned(), blocked)],
                "{page}, light={light}: dialog={:?}, connected={}, editable={}",
                app.dialog,
                app.is_connected(),
                app.blocklist.editable()
            );
            assert_eq!(app.dialog, parent);
            assert_eq!(
                app.blocklist.contains(target),
                !blocked,
                "clicking cannot change the state before the server answers"
            );
        }
    }
}

#[test]
fn blocking_navigation_only_refreshes_when_the_blocked_list_opens() {
    let reads = |app: &App| {
        app.backend
            .take_demo_commands()
            .iter()
            .filter(|command| matches!(command, crate::backend::Command::FetchBlocklist))
            .count()
    };
    for page in ["chat-menu", "chat-header-menu"] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        reads(&app);
        for _ in 0..2 {
            apply_flags(&mut app, Some(page));
            render(&mut app, &ctx);
            assert_eq!(reads(&app), 0, "{page} uses the confirmed cache");
            render(&mut app, &ctx);
            assert_eq!(reads(&app), 0, "{page} must not poll while idle");
            app.open_chat_menu = None;
            app.open_header_menu = None;
            egui::Popup::close_all(&ctx);
            render(&mut app, &ctx);
        }
        let chat = SAMPLES[2].id.to_owned();
        for action in [
            crate::model::Action::OpenChat(chat.clone()),
            crate::model::Action::OpenInfo(chat),
            crate::model::Action::Open(Page::Settings),
        ] {
            app.actions.push(action);
            render(&mut app, &ctx);
            assert_eq!(reads(&app), 0, "navigation must not query the server");
        }
        app.actions
            .push(crate::model::Action::ShowDialog(Dialog::BlockedContacts));
        render(&mut app, &ctx);
        assert_eq!(reads(&app), 1, "opening the list refreshes its contents");
        render(&mut app, &ctx);
        assert_eq!(reads(&app), 0, "the open list must not poll");
    }
}

/// With our read receipts off, WhatsApp shows no read ticks in a
/// one-to-one chat (#458): the label reads the ticks the bubble shows,
/// delivered, not read.
#[test]
fn an_own_read_message_reads_delivered_while_receipts_are_off() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = app();
    app.attach(&ctx);
    let chat = app.open_chat.clone().unwrap();
    let last = app
        .conversations
        .get_mut(&chat)
        .unwrap()
        .messages
        .last_mut()
        .unwrap();
    last.from_me = true;
    last.status = crate::model::Delivery::Read;
    last.content = crate::model::Content::text("Receipts fixture");
    render(&mut app, &ctx);
    let label = |app: &mut App| {
        accessible_nodes(app, &ctx, Vec::new())
            .into_iter()
            .map(|(text, _, _)| text)
            .find(|text| text.starts_with("You, Receipts fixture"))
            .expect("the message's label")
    };
    let read = label(&mut app);
    assert!(read.contains(", read"), "{read}");
    app.account_receipts_off = true;
    let delivered = label(&mut app);
    assert!(delivered.contains(", delivered"), "{delivered}");
    assert!(!delivered.contains(", read"), "{delivered}");
}

#[test]
fn every_message_row_reads_as_one_labelled_node() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    ctx.enable_accesskit();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 780.0),
            )),
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    let tree = output
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    let chat = app.current_chat().unwrap().clone();
    let last = app.conversations[&chat.id].messages.last().unwrap().clone();
    let time = crate::util::clock(last.timestamp);
    // The message list's items only: the chat list's row for the chat
    // reads the same message and time.
    let node = |id: egui::accesskit::NodeId| {
        tree.nodes
            .iter()
            .find(|(found, _)| *found == id)
            .map(|(_, node)| node)
    };
    let list = node(crate::ui::conversation::messages_list_id(&chat.id).accesskit_id())
        .expect("the message list");
    let labels: Vec<&str> = list
        .children()
        .iter()
        .filter_map(|id| node(*id)?.label())
        .collect();
    let row = labels
        .iter()
        .find(|label| label.contains(&time) && label.contains(&last.summary()))
        .unwrap_or_else(|| {
            panic!("no row label with the last message's time and text: {labels:?}")
        });
    assert!(!last.from_me || row.starts_with("You, "), "{row}");
}

/// An album is one row (#286), and so one item: its label counts the
/// pictures, reads the caption and its last member's footer, star and
/// pin marks included, after the notice of the pin drawn above it.
#[test]
fn an_album_reads_as_one_row_with_its_notices_and_marks() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = app();
    app.attach(&ctx);
    let chat = app.open_chat.clone().unwrap();
    let messages = &mut app.conversations.get_mut(&chat).unwrap().messages;
    let count = messages.len();
    let at = messages[count - 4].timestamp + 60;
    for (index, message) in messages[count - 3..].iter_mut().enumerate() {
        message.from_me = false;
        message.sender = "album@s.whatsapp.net".into();
        message.timestamp = at;
        message.reactions.clear();
        message.quoted = None;
        message.edited = false;
        message.forwarded = false;
        message.content = crate::model::Content::Image {
            motion: None,
            caption: (index == 0).then(|| "Album fixture caption".to_owned()),
            media: crate::model::Media {
                mime: "image/jpeg".into(),
                size: 1,
                width: Some(640),
                height: Some(480),
                album: Some("album-fixture".into()),
                path: None,
                state: crate::model::MediaState::Idle,
            },
        };
    }
    let last = messages[count - 1].id.clone();
    app.stars
        .entry(chat.clone())
        .or_default()
        .insert(last.clone());
    app.pins
        .entry(chat.clone())
        .or_default()
        .insert(last.clone());
    app.chat_pins.insert(
        chat.clone(),
        vec![crate::archive::Pinned {
            chat: chat.clone(),
            id: last,
            pinned_at: at - 30,
            expires_at: at + 7 * 24 * 60 * 60,
            text: String::new(),
            from_me: false,
            sent_at: at,
            pinner: crate::archive::Pinner {
                by_me: true,
                sender: String::new(),
            },
        }],
    );
    render(&mut app, &ctx);
    let labels: Vec<String> = accessible_nodes(&mut app, &ctx, Vec::new())
        .into_iter()
        .map(|(text, _, _)| text)
        .filter(|text| text.contains(", 3 photos, "))
        .collect();
    let [row] = labels.as_slice() else {
        panic!("the album is not one labelled row: {labels:?}");
    };
    assert!(row.contains("You pinned a message, "), "{row}");
    assert!(row.contains("3 photos, Album fixture caption, "), "{row}");
    assert!(row.contains(", starred, pinned"), "{row}");
}

/// A reply reads the quoted sender's name as its quote block draws it:
/// "You" for our own message, a saved contact name before the name the
/// quote carries.
#[test]
fn a_reply_reads_the_quoted_sender_as_its_quote_draws_it() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = app();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let reply_of = |app: &mut App| -> String {
        accessible_nodes(app, &ctx, Vec::new())
            .into_iter()
            .map(|(text, _, _)| text)
            .find(|text| text.starts_with("You, Listened, agreed on all three points., "))
            .expect("the reply's label")
    };
    fn quoted<'a>(app: &'a mut App, chat: &str) -> &'a mut crate::model::Quoted {
        app.conversations
            .get_mut(chat)
            .unwrap()
            .messages
            .iter_mut()
            .find(|message| message.id == "ada-reply")
            .unwrap()
            .quoted
            .as_mut()
            .unwrap()
    }
    let ada = quoted(&mut app, &chat).sender.clone();
    app.contacts.insert(
        ada.clone(),
        Contact {
            id: ada,
            full_name: Some("Ada King".to_owned()),
            first_name: None,
            push_name: None,
        },
    );
    let label = reply_of(&mut app);
    assert!(label.contains(", replying to Ada King: "), "{label}");
    let quote = quoted(&mut app, &chat);
    quote.sender = ME.to_owned();
    quote.sender_name = Some("Abdulaziz".to_owned());
    let label = reply_of(&mut app);
    assert!(label.contains(", replying to You: "), "{label}");
}

/// A reply reads the quoted summary in the interface language, as its
/// quote block draws it (#527): "Voice message" in a German interface
/// reads "Sprachnachricht".
#[test]
fn a_reply_reads_the_quoted_summary_in_the_interface_language() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = app();
    app.locale = crate::i18n::Locale::German;
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let quoted = app.conversations[&chat]
        .message("ada-reply")
        .and_then(|message| message.quoted.clone())
        .expect("the demo's reply");
    let english = quoted.summary.clone();
    let german = quoted.summary_in(app.locale).into_owned();
    assert_ne!(german, english, "the catalog translates the label");
    let label = accessible_nodes(&mut app, &ctx, Vec::new())
        .into_iter()
        .map(|(text, _, _)| text)
        .find(|text| {
            text.contains("Listened, agreed on all three points.")
                && text.contains(", replying to ")
        })
        .expect("the reply's label");
    assert!(label.contains(&format!(": {german}")), "{label}");
    assert!(!label.contains(&english), "{label}");
}

/// The hover-only React and Reply controls are pointer conveniences: the
/// message menu and its keys reach the same actions, so they stay out of
/// Tab order and out of the accessibility tree.
#[test]
fn hover_reaction_controls_are_not_focusable_or_exposed() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().expect("demo opens a chat");
    let message = app.conversations[&chat].messages.last().unwrap().id.clone();
    let bubble = crate::ui::conversation::bubble_id(&chat, &message);
    let controls = [bubble.with("react"), bubble.with("reply")];
    let labels = accessible_labels(&mut app, &ctx);
    assert!(
        !labels
            .iter()
            .any(|label| label.starts_with("React to") || label == "Reply"),
        "hover controls exposed: {labels:?}"
    );
    // No node at all, labelled or not, may exist for the controls' ids.
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 780.0),
            )),
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    let tree = output
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    for control in controls {
        assert!(
            !tree.nodes.iter().any(|(id, _)| id.0 == control.value()),
            "node exposed for hover control {control:?}"
        );
    }
    for control in controls {
        ctx.memory_mut(|memory| memory.request_focus(control));
        render(&mut app, &ctx);
        assert_ne!(ctx.memory(|memory| memory.focused()), Some(control));
    }
}

#[test]
fn message_list_is_a_labelled_listbox_with_an_active_item() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    ctx.enable_accesskit();
    let mut output = ctx.run_ui(Default::default(), |ui| app.frame_ui(ui));
    output.textures_delta.clear();
    let tree = output.platform_output.accesskit_update.unwrap();
    let chat = app.open_chat.clone().unwrap();
    let list_id = crate::ui::conversation::messages_list_id(&chat).accesskit_id();
    let list = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == list_id)
        .unwrap()
        .1
        .clone();
    assert_eq!(list.role(), egui::accesskit::Role::ListBox);
    assert_eq!(list.label(), Some("Messages with Ada Lovelace"));
    let total = app.conversations[&chat].messages.len();
    assert_eq!(list.size_of_set(), Some(total));
    let active = list.active_descendant().expect("an active message");
    let item = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == active)
        .unwrap()
        .1
        .clone();
    assert_eq!(item.role(), egui::accesskit::Role::ListBoxOption);
    assert_eq!(
        item.position_in_set(),
        Some(total - 1),
        "starts on the newest"
    );
    assert_eq!(item.size_of_set(), Some(total));
    assert_eq!(item.is_selected(), None, "messages never carry selected");
    assert!(
        list.children().contains(&active),
        "rows are the list's items"
    );
    assert_eq!(tree.focus, list_id);
}

#[test]
fn a_group_message_list_is_named_after_the_group() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.open_chat = Some(SAMPLES[1].id.into());
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    ctx.enable_accesskit();
    let mut output = ctx.run_ui(Default::default(), |ui| app.frame_ui(ui));
    output.textures_delta.clear();
    let tree = output.platform_output.accesskit_update.unwrap();
    let list_id = crate::ui::conversation::messages_list_id(SAMPLES[1].id).accesskit_id();
    let list = &tree.nodes.iter().find(|(id, _)| *id == list_id).unwrap().1;
    assert_eq!(list.label(), Some("Messages in Rust Berlin"));
}

/// A message whose file is not simply there ends its label with why: not
/// downloaded yet, downloading, or the error the bubble shows.
#[test]
fn a_message_label_ends_with_its_attachment_state() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = app();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let limit = "This attachment is larger than the 64 MiB download limit";
    // Auto-download is off in the demo, so the document waits for a
    // click and reads as not downloaded.
    let label_of = |app: &mut App, start: &str| -> String {
        let nodes = accessible_nodes(app, &ctx, Vec::new());
        nodes
            .into_iter()
            .map(|(text, _, _)| text)
            .find(|text| text.starts_with(start))
            .unwrap_or_else(|| panic!("no message label starting {start}"))
    };
    let document = "You, Document, Notes on the Engine.pdf, ";
    assert!(
        label_of(&mut app, document).ends_with(", not downloaded"),
        "{}",
        label_of(&mut app, document)
    );
    for (state, ending) in [
        (crate::model::MediaState::Downloading, ", downloading"),
        (crate::model::MediaState::Failed(limit.into()), limit),
    ] {
        let message = app
            .conversations
            .get_mut(&chat)
            .unwrap()
            .messages
            .iter_mut()
            .find(|message| message.id == "ada-doc")
            .unwrap();
        message.content.media_mut().unwrap().state = state;
        let label = label_of(&mut app, document);
        assert!(label.ends_with(ending), "{label}");
        assert!(!label.contains("Click to retry"), "{label}");
    }
    let message = app
        .conversations
        .get_mut(&chat)
        .unwrap()
        .messages
        .iter_mut()
        .find(|message| message.id == "ada-doc")
        .unwrap();
    message.content.media_mut().unwrap().path = Some("notes.pdf".into());
    message.content.media_mut().unwrap().state = Default::default();
    let label = label_of(&mut app, document);
    assert!(!label.contains("download"), "{label}");
}

#[test]
fn arrows_home_and_end_move_the_active_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let ids: Vec<String> = app.conversations[&chat]
        .messages
        .iter()
        .map(|m| m.id.clone())
        .collect();
    for (key, expected) in [
        (egui::Key::ArrowUp, ids[ids.len() - 2].clone()),
        (egui::Key::Home, ids[0].clone()),
        (egui::Key::ArrowDown, ids[1].clone()),
        (egui::Key::End, ids[ids.len() - 1].clone()),
    ] {
        press_key(&mut app, &ctx, key, egui::Modifiers::NONE);
        assert_eq!(app.message_cursor.get(&chat), Some(&expected), "{key:?}");
        assert_eq!(
            ctx.memory(|memory| memory.focused()),
            Some(crate::ui::conversation::messages_list_id(&chat)),
            "focus stays on the list"
        );
    }
}

/// An album is drawn as one row (#286), so it is one item of the
/// list: the arrows step over its later pictures, which have no row and
/// no node, and the list counts it once.
#[test]
fn the_arrows_step_over_an_album_as_one_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = app.open_chat.clone().unwrap();
    let messages = &mut app.conversations.get_mut(&chat).unwrap().messages;
    let count = messages.len();
    let at = messages[count - 4].timestamp + 60;
    for message in &mut messages[count - 3..] {
        message.from_me = false;
        message.sender = "album@s.whatsapp.net".into();
        message.timestamp = at;
        message.content = crate::model::Content::Image {
            motion: None,
            caption: None,
            media: crate::model::Media {
                mime: "image/jpeg".into(),
                size: 1,
                width: Some(640),
                height: Some(480),
                album: Some("album-fixture".into()),
                path: None,
                state: crate::model::MediaState::Idle,
            },
        };
    }
    let ids: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    // The newest item is the album, which its first picture draws.
    press_key(&mut app, &ctx, egui::Key::End, egui::Modifiers::NONE);
    assert_eq!(app.message_cursor.get(&chat), Some(&ids[count - 3]));
    press_key(&mut app, &ctx, egui::Key::ArrowUp, egui::Modifiers::NONE);
    assert_eq!(app.message_cursor.get(&chat), Some(&ids[count - 4]));
    press_key(&mut app, &ctx, egui::Key::ArrowDown, egui::Modifiers::NONE);
    assert_eq!(app.message_cursor.get(&chat), Some(&ids[count - 3]));
    press_key(&mut app, &ctx, egui::Key::ArrowDown, egui::Modifiers::NONE);
    assert_eq!(
        app.message_cursor.get(&chat),
        Some(&ids[count - 3]),
        "the album is the last item"
    );
    // The list counts rows, and its active item is the album's.
    ctx.enable_accesskit();
    let mut output = ctx.run_ui(Default::default(), |ui| app.frame_ui(ui));
    output.textures_delta.clear();
    let tree = output.platform_output.accesskit_update.unwrap();
    let node = |id: egui::accesskit::NodeId| {
        tree.nodes
            .iter()
            .find(|(node, _)| *node == id)
            .map(|(_, node)| node.clone())
            .unwrap()
    };
    let list = node(crate::ui::conversation::messages_list_id(&chat).accesskit_id());
    assert_eq!(list.size_of_set(), Some(count - 2));
    let active = node(list.active_descendant().expect("an active message"));
    assert_eq!(active.position_in_set(), Some(count - 3));
    assert!(
        active
            .label()
            .is_some_and(|label| label.contains("3 photos")),
        "{:?}",
        active.label()
    );
    // A cursor left on a later picture, as a jump to it leaves it,
    // stands on the album's row.
    app.message_cursor
        .insert(chat.clone(), ids[count - 1].clone());
    press_key(&mut app, &ctx, egui::Key::ArrowUp, egui::Modifiers::NONE);
    assert_eq!(app.message_cursor.get(&chat), Some(&ids[count - 4]));
}

/// The message list's node hangs from the conversation around it, never
/// from the window, and always as a list. Its name used to be worked out
/// before the list was laid out, which made its node under the window.
#[test]
fn the_message_list_node_hangs_from_the_conversation() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    ctx.enable_accesskit();
    let root = egui::accesskit_root_id().accesskit_id();
    let first = app.open_chat.clone().unwrap();
    let second = app.visible_chats()[1].id.clone();
    let mut lists_seen = 0;
    // From the first frame, whose passes lay the list out hidden once,
    // then on to another chat.
    for frame in 0..8 {
        let events = if frame == 4 {
            vec![egui::Event::Key {
                key: egui::Key::Num2,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }]
        } else {
            Vec::new()
        };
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
        let tree = output
            .platform_output
            .accesskit_update
            .expect("accessibility tree");
        for chat in [&first, &second] {
            let list = crate::ui::conversation::messages_list_id(chat).accesskit_id();
            let Some((_, node)) = tree.nodes.iter().find(|(id, _)| *id == list) else {
                continue;
            };
            lists_seen += 1;
            assert_eq!(
                node.role(),
                egui::accesskit::Role::ListBox,
                "frame {frame}: no list node without its role"
            );
            let parent = tree
                .nodes
                .iter()
                .find(|(_, node)| node.children().contains(&list))
                .map(|(id, node)| (*id, node.role()));
            assert!(
                parent.is_some_and(|(id, _)| id != root),
                "frame {frame}: the list hangs from {parent:?}, not the window"
            );
        }
    }
    assert_eq!(app.open_chat.as_ref(), Some(&second));
    assert!(lists_seen > 0, "the list was in the tree");
}

#[test]
fn cursor_far_from_view_never_names_a_missing_active_descendant() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = long_chat(&mut app, 400);
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    let list_id = crate::ui::conversation::messages_list_id(&chat).accesskit_id();
    for key in [egui::Key::Home, egui::Key::End, egui::Key::Home] {
        let tree = tree_after(&mut app, &ctx, Some(key));
        let list = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == list_id)
            .unwrap()
            .1
            .clone();
        if let Some(active) = list.active_descendant() {
            assert!(
                tree.nodes.iter().any(|(id, _)| *id == active),
                "{key:?}: active descendant {active:?} is not in this update"
            );
        }
    }
    assert_eq!(
        app.message_cursor.get(&chat).map(String::as_str),
        Some("long-0")
    );
}

/// Home far above the view still lands: the oldest message is laid out,
/// scrolled to and becomes the active descendant.
#[test]
fn home_far_above_the_view_reaches_the_oldest_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = long_chat(&mut app, 400);
    app.conversations.get_mut(&chat).unwrap().complete = true;
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    let tree = tree_after(&mut app, &ctx, Some(egui::Key::Home));
    let list_id = crate::ui::conversation::messages_list_id(&chat).accesskit_id();
    let list = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == list_id)
        .unwrap()
        .1
        .clone();
    let active = list.active_descendant().expect("the oldest is active");
    let item = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == active)
        .unwrap()
        .1
        .clone();
    assert_eq!(item.position_in_set(), Some(0));
    assert!(
        item.label()
            .is_some_and(|label| label.contains("Fixture line 0")),
        "{:?}",
        item.label()
    );
}

#[test]
fn cursor_survives_deleted_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = long_chat(&mut app, 10);
    render(&mut app, &ctx);
    app.message_cursor.insert(chat.clone(), "long-3".into());
    app.conversations
        .get_mut(&chat)
        .unwrap()
        .messages
        .retain(|message| message.id != "long-3");
    focus_messages(&mut app, &ctx);
    let tree = tree_after(&mut app, &ctx, None);
    let list_id = crate::ui::conversation::messages_list_id(&chat).accesskit_id();
    let list = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == list_id)
        .unwrap()
        .1
        .clone();
    let active = list
        .active_descendant()
        .expect("falls back to an existing message");
    let item = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == active)
        .unwrap()
        .1
        .clone();
    assert_eq!(item.position_in_set(), Some(8), "newest of the 9 remaining");
}

/// Pointer users never see the list: no ring until the keyboard reaches
/// it, and then a ring around the current message only.
#[test]
fn the_list_rings_only_the_current_message_and_only_after_the_keyboard() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let list = crate::ui::conversation::messages_list_id(&chat);
    // At rest the composer has focus, and its own ring; the list has
    // neither.
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(egui::Id::new("composer-text"))
    );
    let at_rest = ring(&ctx);
    assert!(
        app.conversations[&chat]
            .messages
            .iter()
            .all(|message| bubble_rect(&ctx, &chat, &message.id) != at_rest),
        "no message is ringed at rest"
    );
    // Focus without keyboard navigation draws nothing.
    ctx.memory_mut(|memory| memory.request_focus(list));
    render(&mut app, &ctx);
    assert_eq!(ctx.memory(|memory| memory.focused()), Some(list));
    assert_eq!(ring(&ctx), None, "no ring without the keyboard");
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&chat))
    );
    let newest = app.conversations[&chat].messages.last().unwrap().id.clone();
    let bubble = bubble_rect(&ctx, &chat, &newest).expect("newest bubble drawn");
    assert_eq!(ring(&ctx), Some(bubble), "the ring is the newest bubble's");
    press_key(&mut app, &ctx, egui::Key::ArrowUp, egui::Modifiers::NONE);
    let messages = &app.conversations[&chat].messages;
    let previous = messages[messages.len() - 2].id.clone();
    let bubble = bubble_rect(&ctx, &chat, &previous).expect("previous bubble drawn");
    assert_eq!(ring(&ctx), Some(bubble), "the ring follows the cursor");
}

/// A focused list whose current message is not laid out draws no ring
/// at all, not one around the whole list.
#[test]
fn a_focused_list_without_its_current_message_draws_no_ring() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = long_chat(&mut app, 400);
    render(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    assert!(ring(&ctx).is_some(), "rings the newest message");
    // Far above the view, and not revealed.
    app.message_cursor.insert(chat.clone(), "long-0".into());
    render(&mut app, &ctx);
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&chat))
    );
    assert_eq!(ring(&ctx), None);
}

#[test]
fn the_messages_shortcut_without_an_open_chat_says_so() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.open_chat = None;
    render(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    assert!(
        app.announcer.spoken().contains(&"No chat open"),
        "{:?}",
        app.announcer.spoken()
    );
}

/// The Calls tab keeps the open chat beside its history. Alt+2 moves to
/// that chat's list there and leaves the history on screen, the list's
/// keys walk it as on the chats' page, and Escape returns to the chats
/// with the list still focused. A narrow window showing only the history
/// goes to the chat itself.
#[test]
fn the_message_list_works_beside_the_call_history() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = app.open_chat.clone().unwrap();
    let list = crate::ui::conversation::messages_list_id(&chat);
    app.page = crate::model::Page::Calls;
    render(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    assert_eq!(app.page, crate::model::Page::Calls, "the history stays");
    assert_eq!(ctx.memory(|memory| memory.focused()), Some(list));
    press_key(&mut app, &ctx, egui::Key::ArrowUp, egui::Modifiers::NONE);
    let messages = &app.conversations[&chat].messages;
    let previous = messages[messages.len() - 2].id.clone();
    assert_eq!(app.message_cursor.get(&chat), Some(&previous));
    press_key(&mut app, &ctx, egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(app.page, crate::model::Page::Chats);
    assert_eq!(ctx.memory(|memory| memory.focused()), Some(list));

    // Narrow, the Calls tab shows only its history beside a chat that
    // was not picked from it.
    app.page = crate::model::Page::Calls;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(500.0, 780.0),
            )),
            events: vec![egui::Event::Key {
                key: egui::Key::Num2,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: messages_shortcut(),
            }],
            ..Default::default()
        },
        |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        },
    );
    output.textures_delta.clear();
    assert_eq!(app.page, crate::model::Page::Chats, "the chat itself");
    assert!(app.focus_messages || ctx.memory(|memory| memory.has_focus(list)));
}

/// A quote jump moves the current message with the view, and reveals it
/// when the list has focus.
#[test]
fn a_jump_to_a_message_moves_the_current_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let target = app.conversations[&chat].messages[1].id.clone();
    app.actions
        .push(crate::model::Action::ScrollTo(target.clone()));
    render(&mut app, &ctx);
    assert_eq!(app.message_cursor.get(&chat), Some(&target));
}

/// A new window asks for the focus once, on its first frame (#755).
#[test]
fn a_new_window_asks_for_the_focus_once() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let mut asks = || {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        });
        output.textures_delta.clear();
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::Focus)
    };
    assert!(asks());
    assert!(!asks());
}

/// A clip playing on from another chat keeps a bar of controls there.
#[test]
fn the_voice_bar_draws_over_another_chat_and_goes_with_the_clip() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let open = app.open_chat.clone().expect("the sample opens a chat");
    let other = app
        .chats
        .iter()
        .map(|chat| chat.id.clone())
        .find(|id| *id != open)
        .expect("another chat");
    app.player.hold_paused("clip");
    app.play_clip_from(&other);
    render(&mut app, &ctx);
    assert_eq!(app.voice_elsewhere(), Some((other, "clip".to_owned())));
    app.actions.push(crate::model::Action::StopVoice);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    assert_eq!(app.voice_elsewhere(), None);
}

/// Coming back to the window (Alt+Tab, a screen reader dialog) leaves a
/// reader in the message list where they were, not in the message field.
#[test]
fn returning_to_the_window_keeps_focus_in_the_message_list() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let list = crate::ui::conversation::messages_list_id(&chat);
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    press_key(&mut app, &ctx, egui::Key::ArrowUp, egui::Modifiers::NONE);
    let cursor = app.message_cursor.get(&chat).cloned();
    app.backend.take_demo_commands();
    frame_with_window_focus(&mut app, &ctx, false);
    frame_with_window_focus(&mut app, &ctx, true);
    render(&mut app, &ctx);
    assert_eq!(ctx.memory(|memory| memory.focused()), Some(list));
    assert_eq!(app.message_cursor.get(&chat).cloned(), cursor);
    assert!(
        !app.backend
            .take_demo_commands()
            .iter()
            .any(|command| { matches!(command, crate::backend::Command::FetchBlocklist) }),
        "returning to the window must not query the blocklist"
    );
}

/// A notification for the open chat, clicked while the reader is in its
/// message list, moves the list to that message and keeps focus there.
#[test]
fn opening_a_message_in_the_open_chat_keeps_focus_in_its_list() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let list = crate::ui::conversation::messages_list_id(&chat);
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    let target = app.conversations[&chat].messages[2].id.clone();
    app.actions.push(crate::model::Action::OpenMessage {
        chat: chat.clone(),
        message: target.clone(),
    });
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    assert_eq!(ctx.memory(|memory| memory.focused()), Some(list));
    assert_eq!(app.message_cursor.get(&chat), Some(&target));
    assert_eq!(
        ring(&ctx),
        bubble_rect(&ctx, &chat, &target),
        "the ring is on the message opened"
    );
    assert!(ring(&ctx).is_some());
}

/// A long read-only chat opened from the keyboard for the first time
/// shows its newest messages in the first frame it is drawn, never its
/// oldest (#357), and its message list has the focus.
#[test]
fn a_long_read_only_chat_opened_from_the_keyboard_shows_its_end_at_once() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    let channel = channel(&app);
    let conversation = app.conversations.get_mut(&channel).unwrap();
    let template = conversation.messages.last().unwrap().clone();
    conversation.messages = (0..60)
        .map(|index| crate::model::Message {
            id: format!("channel-{index}"),
            timestamp: template.timestamp - (60 - index) as i64 * 60,
            content: crate::model::Content::text(format!("Announcement {index}")),
            ..template.clone()
        })
        .collect();
    app.actions
        .push(crate::model::Action::OpenChat(channel.clone()));
    // The first frame that draws any of the channel's messages.
    let mut first = None;
    for _ in 0..4 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
        // The text the reader sees: drawn inside its clip rect.
        let shown: Vec<String> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text)
                    if clipped.clip_rect.intersects(text.visual_bounding_rect()) =>
                {
                    Some(text.galley.text().to_owned())
                }
                _ => None,
            })
            .filter(|text| text.starts_with("Announcement "))
            .collect();
        if !shown.is_empty() {
            first = Some(shown);
            break;
        }
    }
    let shown = first.expect("the channel's messages are drawn");
    assert!(
        shown.iter().any(|text| text == "Announcement 59"),
        "the newest message is in view at once: {shown:?}"
    );
    assert!(
        !shown.iter().any(|text| text == "Announcement 0"),
        "the oldest never flashes: {shown:?}"
    );
    render(&mut app, &ctx);
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&channel))
    );
}

/// A chat without a message field gives its message list the focus the
/// field would have had: switching chats from the list never lands on
/// nothing.
#[test]
fn switching_to_a_read_only_chat_from_the_list_focuses_its_list() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    let channel = channel(&app);
    app.actions
        .push(crate::model::Action::OpenChat(channel.clone()));
    render(&mut app, &ctx);
    let list = crate::ui::conversation::messages_list_id(&channel);
    assert_eq!(ctx.memory(|memory| memory.focused()), Some(list));
    let tree = tree_after(&mut app, &ctx, None);
    assert_eq!(tree.focus, list.accesskit_id());
    assert!(
        tree.nodes.iter().any(|(id, _)| *id == tree.focus),
        "focus names a node in the tree"
    );
}

/// Opened with the pointer, a read-only chat opens as it did before the
/// list existed: at its newest message, pinned there for new posts, with
/// nothing focused and no ring.
#[test]
fn a_read_only_chat_opened_with_the_pointer_opens_at_its_newest_message() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let channel = open_channel_with_the_pointer(&mut app, &ctx);
    assert_ne!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&channel)),
        "the pointer does not focus the list"
    );
    assert!(app.at_bottom, "at the newest message");
    assert!(
        app.scroll_to_bottom,
        "still pinned there, as any chat opened with the pointer"
    );
    assert_eq!(ring(&ctx), None);
    // A new post keeps the view at the newest message.
    let conversation = app.conversations.get_mut(&channel).unwrap();
    let mut post = conversation.messages.last().unwrap().clone();
    post.id = "channel-new".into();
    post.timestamp += 60;
    post.content = crate::model::Content::text("A new announcement\nover\nseveral lines");
    conversation.messages.push(post);
    render(&mut app, &ctx);
    assert!(app.at_bottom, "still at the newest message");
}

/// In a read-only chat opened with the pointer, PgUp still eases the
/// view up a page, as before the list existed: no current message
/// moves and no ring appears.
#[test]
fn page_keys_in_a_pointer_opened_channel_still_scroll() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let channel = open_channel_with_the_pointer(&mut app, &ctx);
    let offset = |ctx: &egui::Context| {
        ctx.data(|data| {
            data.get_temp::<(f32, f32)>(crate::ui::conversation::scroll_metrics_id(&channel))
        })
        .unwrap()
        .0
    };
    let before = offset(&ctx);
    press_key(&mut app, &ctx, egui::Key::PageUp, egui::Modifiers::NONE);
    assert!(offset(&ctx) < before, "PgUp scrolled the view up");
    assert_eq!(app.message_cursor.get(&channel), None, "no cursor moved");
    assert!(!app.reveal_cursor);
    assert_ne!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&channel))
    );
    assert_eq!(ring(&ctx), None);
}

/// The message field's focus request, declined in a read-only chat
/// opened with the pointer, is dropped: a later Tab moves focus as it
/// always did and leaves the view where the reader scrolled it.
#[test]
fn tab_after_a_pointer_opened_channel_does_not_scroll_it() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let channel = open_channel_with_the_pointer(&mut app, &ctx);
    assert!(!app.focus_composer, "the declined request is dropped");
    let offset = |ctx: &egui::Context| {
        ctx.data(|data| {
            data.get_temp::<(f32, f32)>(crate::ui::conversation::scroll_metrics_id(&channel))
        })
        .unwrap()
        .0
    };
    // Read further up, and let the eased scroll finish.
    press_key(&mut app, &ctx, egui::Key::PageUp, egui::Modifiers::NONE);
    for _ in 0..30 {
        render(&mut app, &ctx);
    }
    let before = offset(&ctx);
    assert!(!app.at_bottom, "scrolled up to read");
    press_key(&mut app, &ctx, egui::Key::Tab, egui::Modifiers::NONE);
    assert_eq!(offset(&ctx), before, "Tab left the view where it was");
    let list = crate::ui::conversation::messages_list_id(&channel);
    assert_ne!(ctx.memory(|memory| memory.focused()), Some(list));
    let first = crate::ui::focus::stops(&ctx)[0].1;
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(first),
        "Tab reached the first stop, as before the list existed"
    );
}

/// Alt+Down is keyboard navigation even straight after launch, before
/// any Tab: into a chat without a message field it lands on the chat's
/// message list, not on nothing.
#[test]
fn switching_chats_by_keyboard_from_the_field_focuses_a_read_only_chats_list() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(egui::Id::new("composer-text"))
    );
    assert!(
        !ctx.data(|data| data
            .get_temp::<bool>(crate::theme::keyboard_focus_id())
            .unwrap_or(false)),
        "launch state: no keyboard navigation yet"
    );
    let channel = channel(&app);
    // The open chat is not a channel, so the first channel is next.
    app.chat_filter = crate::model::ChatFilter::Channels;
    render(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::ArrowDown, egui::Modifiers::ALT);
    assert_eq!(app.open_chat.as_deref(), Some(channel.as_str()));
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&channel))
    );
}

/// Ctrl+2 (Command+2 on macOS), upstream's shortcut for the second chat
/// in the list, works from the focused message list as from the message
/// field, and lands where Alt+Down lands: the new chat's message field.
/// A numbered chat without a message field, such as a channel, lands on
/// its message list instead.
#[test]
fn a_numbered_chat_shortcut_works_from_the_message_list() {
    let digits = [
        egui::Key::Num1,
        egui::Key::Num2,
        egui::Key::Num3,
        egui::Key::Num4,
        egui::Key::Num5,
        egui::Key::Num6,
        egui::Key::Num7,
        egui::Key::Num8,
        egui::Key::Num9,
    ];
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&chat))
    );
    let second = app.visible_chats()[1].id.clone();
    assert_ne!(second, chat);
    assert!(
        app.chat(&second).unwrap().can_send(),
        "the second chat has a message field"
    );
    press_key(&mut app, &ctx, egui::Key::Num2, egui::Modifiers::COMMAND);
    render(&mut app, &ctx);
    assert_eq!(app.open_chat.as_ref(), Some(&second));
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(egui::Id::new("composer-text"))
    );
    let (index, read_only) = app
        .visible_chats()
        .iter()
        .take(digits.len())
        .enumerate()
        .find(|(_, chat)| !chat.can_send())
        .map(|(index, chat)| (index, chat.id.clone()))
        .expect("a chat without a message field among the first nine");
    focus_messages(&mut app, &ctx);
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&second))
    );
    press_key(&mut app, &ctx, digits[index], egui::Modifiers::COMMAND);
    render(&mut app, &ctx);
    assert_eq!(app.open_chat.as_ref(), Some(&read_only));
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&read_only))
    );
}

/// A list focus deferred past a hidden pass belongs to its chat: drawn
/// for another chat, it is dropped, and that chat's field keeps focus.
#[test]
fn a_deferred_list_focus_is_dropped_for_another_chat() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(egui::Id::new("composer-text"))
    );
    app.list_focus_deferred = Some("15550009999@s.whatsapp.net".into());
    render(&mut app, &ctx);
    assert!(app.list_focus_deferred.is_none(), "dropped");
    assert_ne!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&chat))
    );
}

/// In background mode a new window reuses the app. A message list that
/// had focus in the window that closed must not keep the new window's
/// message field from taking focus.
#[test]
fn a_new_window_focuses_the_message_field_after_the_list_had_focus() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    assert!(app.messages_focused);
    let reopened = egui::Context::default();
    app.attach(&reopened);
    render(&mut app, &reopened);
    assert_eq!(
        reopened.memory(|memory| memory.focused()),
        Some(egui::Id::new("composer-text"))
    );
}

#[test]
fn letters_type_in_the_composer_not_actions() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("composer-text")));
    render(&mut app, &ctx);
    for key in [
        egui::Key::R,
        egui::Key::E,
        egui::Key::C,
        egui::Key::F,
        egui::Key::S,
        egui::Key::M,
        egui::Key::G,
    ] {
        app.actions.clear();
        press_key(&mut app, &ctx, key, egui::Modifiers::NONE);
        assert!(
            app.reply_to.is_none() && app.reaction_target.is_none(),
            "{key:?} acted"
        );
    }
}

#[test]
fn r_replies_to_the_focused_message_and_moves_to_the_composer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    focus_messages(&mut app, &ctx);
    let chat = app.open_chat.clone().unwrap();
    let newest = app.conversations[&chat].messages.last().unwrap().id.clone();
    press_key(&mut app, &ctx, egui::Key::R, egui::Modifiers::NONE);
    assert_eq!(app.reply_to.as_deref(), Some(newest.as_str()));
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
}

/// G on a reply whose quoted message is not loaded keeps the list on the
/// reply, says it is loading, and moves there once history brings it.
#[test]
fn g_waits_for_a_replied_message_that_is_not_loaded() {
    let (mut on, target) = on_a_reply_not_loaded();
    press_key(&mut on.app, &on.ctx, egui::Key::G, egui::Modifiers::NONE);
    assert_eq!(
        current_message(&on),
        "key-fixture",
        "the list keeps its place"
    );
    assert!(
        spoke(&on.app, "Loading the replied message"),
        "{:?}",
        on.app.announcer.spoken()
    );
    assert!(
        on.app
            .backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(
                command,
                crate::backend::Command::LoadUntil { id, .. } if id == "not-loaded"
            )),
        "older history is asked for"
    );
    on.events
        .send(crate::backend::Event::Messages {
            chat: on.chat.clone(),
            messages: vec![target],
            older: true,
            complete: true,
        })
        .unwrap();
    render(&mut on.app, &on.ctx);
    assert_eq!(
        on.app.message_cursor.get(&on.chat).map(String::as_str),
        Some("not-loaded")
    );
}

/// G held down asks once and keeps waiting: its repeats, and the text
/// they type, are not a key after it, so the replied message still moves
/// the list once it arrives, and "Loading" is not said again.
#[test]
fn holding_g_keeps_waiting_for_the_replied_message() {
    let (mut on, target) = on_a_reply_not_loaded();
    press_key(&mut on.app, &on.ctx, egui::Key::G, egui::Modifiers::NONE);
    assert!(spoke(&on.app, "Loading the replied message"));
    on.app.announcer = Default::default();
    for _ in 0..3 {
        hold_key(&mut on.app, &on.ctx, egui::Key::G, "g");
    }
    render(&mut on.app, &on.ctx);
    assert!(
        !spoke(&on.app, "Loading the replied message"),
        "{:?}",
        on.app.announcer.spoken()
    );
    assert_eq!(current_message(&on), "key-fixture", "still waiting");
    deliver(&mut on, vec![target]);
    assert_eq!(current_message(&on), "not-loaded");
}

/// History that comes without the replied message says it is not there,
/// and the list stays where it was.
#[test]
fn g_says_when_the_replied_message_is_not_found() {
    let (mut on, _) = on_a_reply_not_loaded();
    press_key(&mut on.app, &on.ctx, egui::Key::G, egui::Modifiers::NONE);
    on.app.announcer = Default::default();
    on.events
        .send(crate::backend::Event::Messages {
            chat: on.chat.clone(),
            messages: Vec::new(),
            older: true,
            complete: false,
        })
        .unwrap();
    render(&mut on.app, &on.ctx);
    assert!(
        spoke(&on.app, "Replied message not found"),
        "{:?}",
        on.app.announcer.spoken()
    );
    assert_eq!(current_message(&on), "key-fixture");
}

/// A page that completes the chat's history without the replied message
/// ends the wait at once: no older history can bring it, so nothing more
/// is asked for, it is said not to be found, and the list stays.
#[test]
fn the_end_of_history_without_the_replied_message_says_it_is_not_found() {
    let (mut on, target) = on_a_reply_not_loaded();
    // A page already on its way: G waits for it before asking its own.
    on.app
        .conversations
        .get_mut(&on.chat)
        .unwrap()
        .loading_older = true;
    press_key(&mut on.app, &on.ctx, egui::Key::G, egui::Modifiers::NONE);
    on.app.backend.take_demo_commands();
    on.app.announcer = Default::default();
    let other = message(
        &on.chat,
        "older-page",
        false,
        target.timestamp + 1,
        Content::text("Older"),
    );
    on.events
        .send(crate::backend::Event::Messages {
            chat: on.chat.clone(),
            messages: vec![other],
            older: true,
            complete: true,
        })
        .unwrap();
    render(&mut on.app, &on.ctx);
    assert!(
        spoke(&on.app, "Replied message not found"),
        "{:?}",
        on.app.announcer.spoken()
    );
    assert!(
        !on.app
            .backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(command, crate::backend::Command::LoadUntil { .. })),
        "nothing more to ask for"
    );
    assert_eq!(current_message(&on), "key-fixture");
    deliver(&mut on, vec![target]);
    assert_eq!(current_message(&on), "key-fixture", "the wait is over");
}

/// Once the reader moves on, a replied message still loading never takes
/// the list back, and nothing more is said about it: after an arrow,
/// after G on a reply whose quote is loaded, after a click on a quote,
/// and after a search result.
#[test]
fn a_reply_still_loading_ends_when_the_reader_moves_on() {
    for way in ["arrow", "g", "click", "search"] {
        let (mut on, target) = on_a_reply_not_loaded();
        press_key(&mut on.app, &on.ctx, egui::Key::G, egui::Modifiers::NONE);
        assert!(spoke(&on.app, "Loading the replied message"), "{way}");
        match way {
            "arrow" => press_key(
                &mut on.app,
                &on.ctx,
                egui::Key::ArrowUp,
                egui::Modifiers::NONE,
            ),
            "g" => {
                quote_the_oldest(&mut on);
                // Let go of the first G, or egui takes the second for
                // the key held down, which jumps only once.
                release_key(&mut on.app, &on.ctx, egui::Key::G);
                press_key(&mut on.app, &on.ctx, egui::Key::G, egui::Modifiers::NONE);
            }
            "click" => {
                quote_the_oldest(&mut on);
                on.click(Part::Named("quote"));
            }
            _ => {
                let oldest = on.app.conversations[&on.chat].messages[0].id.clone();
                on.app.actions.push(crate::model::Action::OpenMessage {
                    chat: on.chat.clone(),
                    message: oldest,
                });
                render(&mut on.app, &on.ctx);
            }
        }
        let place = current_message(&on);
        assert_ne!(place, "key-fixture", "{way}: the reader moved");
        on.app.announcer = Default::default();
        deliver(&mut on, vec![target.clone()]);
        assert_eq!(current_message(&on), place, "{way}: the list stays");
        assert!(
            on.app
                .announcer
                .spoken()
                .iter()
                .all(|spoken| spoken.is_empty()),
            "{way}: {:?}",
            on.app.announcer.spoken()
        );
    }
}

/// With an older page already on its way, G asks for its own once that
/// page is in, and says nothing about a page that was not its answer.
#[test]
fn a_reply_still_loading_asks_for_its_own_history() {
    let (mut on, target) = on_a_reply_not_loaded();
    on.app
        .conversations
        .get_mut(&on.chat)
        .unwrap()
        .loading_older = true;
    press_key(&mut on.app, &on.ctx, egui::Key::G, egui::Modifiers::NONE);
    let asked = |on: &OnAttachment| {
        on.app.backend.take_demo_commands().iter().any(|command| {
            matches!(
                command,
                crate::backend::Command::LoadUntil { id, .. } if id == "not-loaded"
            )
        })
    };
    assert!(!asked(&on), "a page is already on its way");
    on.app.announcer = Default::default();
    let other = message(
        &on.chat,
        "older-page",
        false,
        target.timestamp + 1,
        Content::text("Older"),
    );
    deliver(&mut on, vec![other]);
    assert!(asked(&on), "its own request once that page is in");
    assert!(
        !on.app
            .announcer
            .spoken()
            .iter()
            .any(|spoken| spoken.contains("not found")),
        "{:?}",
        on.app.announcer.spoken()
    );
    deliver(&mut on, vec![target]);
    assert_eq!(current_message(&on), "not-loaded");
}

/// When the archive says the replied message is not stored, that error
/// is the one thing said.
/// The same for an archive that cannot be read: the worker answers with
/// the error, the error alone is said, in the frame that drains it and
/// in every frame after it, and the wait is over, so a later page does
/// not move the list.
#[test]
fn the_archives_error_replaces_replied_message_not_found() {
    for error in [
        "This message is not stored on this computer",
        "Could not read the chat: fixture",
    ] {
        let (mut on, target) = on_a_reply_not_loaded();
        press_key(&mut on.app, &on.ctx, egui::Key::G, egui::Modifiers::NONE);
        on.app.announcer = Default::default();
        on.events
            .send(crate::backend::Event::HistoryUnavailable {
                chat: on.chat.clone(),
                error: error.into(),
            })
            .unwrap();
        // Frame by frame: "not found" would come in a frame after the
        // error's, from a wait the error did not end.
        let mut spoken = String::new();
        for _ in 0..3 {
            render(&mut on.app, &on.ctx);
            spoken.push_str(&on.app.announcer.spoken().concat());
        }
        assert!(spoken.contains(error), "{spoken}");
        assert!(!spoken.contains("Replied message not found"), "{spoken}");
        assert_eq!(current_message(&on), "key-fixture");
        deliver(&mut on, vec![target]);
        assert_eq!(
            current_message(&on),
            "key-fixture",
            "{error}: the wait ended"
        );
    }
}

/// An error that is not the answer to G's own request, such as a failed
/// send, leaves the wait alone: the page that brings the replied message
/// still moves the list there.
#[test]
fn an_unrelated_error_leaves_the_replied_message_wait() {
    let (mut on, target) = on_a_reply_not_loaded();
    press_key(&mut on.app, &on.ctx, egui::Key::G, egui::Modifiers::NONE);
    on.events
        .send(crate::backend::Event::Error("Not connected".into()))
        .unwrap();
    render(&mut on.app, &on.ctx);
    assert_eq!(current_message(&on), "key-fixture", "still waiting");
    deliver(&mut on, vec![target]);
    assert_eq!(current_message(&on), "not-loaded");
}
