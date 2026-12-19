use super::*;


/// A refused voice message waits above its own chat's composer, where
/// Enter in the empty composer sends it again and the strip's X discards
/// it; other chats neither show nor send it.
#[test]
fn a_refused_voice_message_is_offered_only_in_its_chat() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    let own = SAMPLES[0].id.to_owned();
    let other = SAMPLES[2].id.to_owned();
    let clip = vec![0.25; crate::voice::RATE as usize * 6];
    app.actions.push(crate::model::Action::OpenChat(other));
    render(&mut app, &ctx);
    app.unsent_voice = Some((own.clone(), clip.clone()));
    let discard = |ctx: &egui::Context| {
        ctx.data(|data| data.get_temp::<egui::Rect>(egui::Id::new("unsent-voice-discard")))
    };
    let enter = |app: &mut App| {
        app.focus_composer = true;
        render(app, &ctx);
        frame_with(
            app,
            &ctx,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        render(app, &ctx);
        app.backend.take_demo_commands()
    };
    let sent = enter(&mut app);
    assert!(
        !sent
            .iter()
            .any(|command| matches!(command, crate::backend::Command::SendVoice { .. })),
        "another chat does not send the clip"
    );
    assert!(discard(&ctx).is_none(), "another chat does not show it");
    assert!(app.unsent_voice.is_some());
    app.actions
        .push(crate::model::Action::OpenChat(own.clone()));
    render(&mut app, &ctx);
    assert!(
        discard(&ctx).is_some(),
        "its own chat shows the unsent clip"
    );
    let sent = enter(&mut app);
    assert!(
        sent.iter().any(|command| matches!(command,
            crate::backend::Command::SendVoice { chat, samples, .. }
                if *chat == own && samples.len() == clip.len())),
        "Enter sends the clip again"
    );
    assert!(app.unsent_voice.is_none());
    // The strip's X discards a clip without sending it.
    app.unsent_voice = Some((own, clip));
    render(&mut app, &ctx);
    let pos = discard(&ctx).unwrap().center();
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(pos), click(true)],
    );
    frame_with(&mut app, &ctx, vec![click(false)]);
    render(&mut app, &ctx);
    assert!(app.unsent_voice.is_none());
    assert!(
        !app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(command, crate::backend::Command::SendVoice { .. }))
    );
}

/// Actual composer input leaves the list steady; parking or discarding
/// that draft changes its priority only after leaving the conversation.
#[test]
fn typing_and_clearing_a_draft_do_not_reorder_the_chat_list() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let ids = |app: &App| -> Vec<String> {
        app.visible_chats()
            .iter()
            .map(|chat| chat.id.clone())
            .collect()
    };
    let original = ids(&app);
    let draft = SAMPLES[3].id;
    let pinned = SAMPLES[0].id;
    app.actions
        .push(crate::model::Action::OpenChat(draft.into()));
    app.focus_composer = true;
    render(&mut app, &ctx);
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::Text("Synthetic unfinished reply".into())],
    );
    assert_eq!(app.composer, "Synthetic unfinished reply");
    assert_eq!(ids(&app), original, "typing cannot promote the open chat");
    app.actions
        .push(crate::model::Action::OpenChat(pinned.into()));
    frame_with(&mut app, &ctx, vec![]);
    let parked = ids(&app);
    assert_eq!(parked[0], pinned, "the pin stays first");
    assert_eq!(parked[1], draft, "the parked draft follows the pin");
    app.actions
        .push(crate::model::Action::OpenChat(draft.into()));
    app.focus_composer = true;
    render(&mut app, &ctx);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::A, egui::Modifiers::COMMAND)],
    );
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Backspace, egui::Modifiers::NONE)],
    );
    assert!(app.composer.is_empty());
    assert_eq!(ids(&app), parked, "clearing cannot demote the open chat");
    app.actions
        .push(crate::model::Action::OpenChat(pinned.into()));
    frame_with(&mut app, &ctx, vec![]);
    assert_eq!(ids(&app), original, "leaving drops the cleared draft");
}

/// A file going out shows above its own chat's composer only, and its X
/// stops it.
#[test]
fn an_upload_shows_above_its_own_chat_only() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let own = SAMPLES[0].id.to_owned();
    let other = SAMPLES[2].id.to_owned();
    let gate = crate::model::UploadGate::default();
    app.uploads.push(crate::model::Upload {
        id: 1,
        gate: gate.clone(),
        chat: own.clone(),
        name: "report.pdf".into(),
        percent: 40,
        seconds_left: Some(75),
        kind: None,
        caption: None,
        timestamp: 0,
    });
    let strip = |ctx: &egui::Context| {
        ctx.data(|data| data.get_temp::<egui::Rect>(egui::Id::new(("upload-strip", 1_u64))))
    };
    app.actions.push(crate::model::Action::OpenChat(other));
    render(&mut app, &ctx);
    assert!(strip(&ctx).is_none(), "another chat does not show it");
    app.actions.push(crate::model::Action::OpenChat(own));
    render(&mut app, &ctx);
    assert!(strip(&ctx).is_some(), "its own chat shows it");
    // A chat that turns read-only mid-upload keeps the strip and its X.
    for row in app.chats.iter_mut().filter(|row| row.id == SAMPLES[0].id) {
        row.read_only = true;
    }
    ctx.data_mut(|data| data.remove::<egui::Rect>(egui::Id::new(("upload-strip", 1_u64))));
    render(&mut app, &ctx);
    assert!(strip(&ctx).is_some(), "a read-only chat still shows it");
    // Selecting messages swaps the composer for the selection bar, but
    // the strip and its X stay.
    app.selection = Some((SAMPLES[0].id.into(), Vec::new()));
    ctx.data_mut(|data| data.remove::<egui::Rect>(egui::Id::new(("upload-strip", 1_u64))));
    render(&mut app, &ctx);
    assert!(app.selection.is_some(), "the selection bar is up");
    assert!(strip(&ctx).is_some(), "selecting messages still shows it");
    app.selection = None;
    let pos = ctx
        .data(|data| data.get_temp::<egui::Rect>(egui::Id::new(("upload-cancel", 1_u64))))
        .expect("a cancel button")
        .center();
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(pos), click(true)],
    );
    frame_with(&mut app, &ctx, vec![click(false)]);
    render(&mut app, &ctx);
    assert!(app.uploads.is_empty(), "the X takes the strip away");
    assert!(gate.is_cancelled(), "the X stops it");
}

#[test]
fn enter_sends_and_shift_enter_breaks_the_line() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.focus_composer = true;
    render(&mut app, &ctx);
    frame_with(&mut app, &ctx, vec![egui::Event::Text("hello".into())]);
    assert_eq!(app.composer, "hello");
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::SHIFT)],
    );
    assert_eq!(app.composer, "hello\n", "Shift+Enter adds a line");
    frame_with(&mut app, &ctx, vec![egui::Event::Text("there".into())]);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert_eq!(app.composer, "", "Enter sends");
}

#[test]
fn shift_insert_pastes_the_clipboard_text() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.focus_composer = true;
    render(&mut app, &ctx);
    // The fixture keeps the test away from the system clipboard.
    ctx.data_mut(|data| {
        data.insert_temp(
            egui::Id::new("fixture-clipboard-text"),
            "ñandú ✓".to_owned(),
        );
    });
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Insert, egui::Modifiers::SHIFT)],
    );
    assert_eq!(app.composer, "ñandú ✓");
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Insert, egui::Modifiers::NONE)],
    );
    assert_eq!(app.composer, "ñandú ✓", "Insert alone inserts nothing");
}

#[test]
fn shift_insert_paste_keeps_its_place_among_the_frame_events() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.focus_composer = true;
    render(&mut app, &ctx);
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::new("fixture-clipboard-text"), "ab".to_owned());
    });
    frame_with(
        &mut app,
        &ctx,
        vec![
            key(egui::Key::Insert, egui::Modifiers::SHIFT),
            egui::Event::Text("!".into()),
        ],
    );
    assert_eq!(app.composer, "ab!", "the paste comes before later text");
}

#[test]
fn plain_text_paste_keeps_table_text_in_the_composer() {
    for modifiers in [
        egui::Modifiers::CTRL | egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Modifiers::MAC_CMD
            | egui::Modifiers::COMMAND
            | egui::Modifiers::SHIFT
            | egui::Modifiers::ALT,
    ] {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.focus_composer = true;
        render(&mut app, &ctx);
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new("fixture-clipboard-image"),
                (2_usize, 2_usize, vec![200_u8; 16]),
            );
        });
        frame_with(
            &mut app,
            &ctx,
            vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::Paste("Name\tCount\nñandú\t2".into()),
            ],
        );
        assert_eq!(app.composer, "Name\tCount\nñandú\t2");
        assert!(app.pending.is_empty());
        assert!(
            ctx.data(|data| data
                .get_temp::<(usize, usize, Vec<u8>)>(egui::Id::new("fixture-clipboard-image"))
                .is_some()),
            "plain paste never reads the picture"
        );
    }
}

#[test]
fn clicking_empty_conversation_space_returns_focus_to_the_composer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = app.open_chat.clone().expect("the demo opens a chat");
    let conversation = app.conversations.get_mut(&chat).unwrap();
    conversation.messages.clear();
    conversation.complete = true;
    conversation.phone_exhausted = true;
    app.focus_composer = true;
    render(&mut app, &ctx);
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));

    let viewport = app
        .selection_view
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .expect("the message viewport is on screen");
    let at = viewport.center();
    let pointer = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(at), pointer(true), pointer(false)],
    );
    render(&mut app, &ctx);

    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("composer-text"))));
}

/// Most empty space in a chat is the strip beside a bubble, which takes
/// clicks before the background does; a click there refocuses too.
#[test]
fn clicking_beside_a_message_returns_focus_to_the_composer() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = app.open_chat.clone().expect("the demo opens a chat");
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let viewport = app
        .selection_view
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .expect("the message viewport is on screen");
    let bubble = app.conversations[&chat]
        .messages
        .iter()
        .rev()
        .find_map(|message| {
            let id = crate::ui::conversation::bubble_id(&chat, &message.id).with("rect");
            let rect = ctx.data(|data| data.get_temp::<egui::Rect>(id))?;
            (viewport.contains_rect(rect) && rect.right() < viewport.right() - 60.0)
                .then_some(rect)
        })
        .expect("an incoming bubble with room beside it");
    let composer = egui::Id::new("composer-text");
    ctx.memory_mut(|memory| memory.surrender_focus(composer));
    render(&mut app, &ctx);
    assert!(!ctx.memory(|memory| memory.has_focus(composer)));

    let at = egui::pos2(viewport.right() - 20.0, bubble.center().y);
    let pointer = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(at), pointer(true), pointer(false)],
    );
    render(&mut app, &ctx);
    assert!(ctx.memory(|memory| memory.has_focus(composer)));
}

/// Our time or ticks open "Message info"; an incoming time opens nothing.
#[test]
fn clicking_the_time_or_ticks_opens_message_info() {
    // A fresh app per click: a dialog just closed still covers the next frame.
    fn click_footer(from_me: bool, inset: f32) -> (String, String, Option<Dialog>) {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let chat = app.open_chat.clone().expect("the demo opens a chat");
        render(&mut app, &ctx);
        render(&mut app, &ctx);
        let viewport = app
            .selection_view
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .expect("the message viewport is on screen");
        let (id, footer) = app.conversations[&chat]
            .messages
            .iter()
            .rev()
            .filter(|message| message.from_me == from_me)
            .filter(|message| {
                !from_me
                    || matches!(
                        message.status,
                        Delivery::Delivered | Delivery::Read | Delivery::Played
                    )
            })
            .find_map(|message| {
                let id = crate::ui::conversation::footer_id(&chat, &message.id);
                let rect = ctx.data(|data| data.get_temp::<egui::Rect>(id))?;
                viewport
                    .contains_rect(rect)
                    .then(|| (message.id.clone(), rect))
            })
            .expect("a message with its footer on screen");
        let at = egui::pos2(footer.right() - inset, footer.center().y);
        frame_with(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(at),
                primary(at, true),
                primary(at, false),
            ],
        );
        render(&mut app, &ctx);
        (chat, id, app.dialog)
    }

    let (_, _, dialog) = click_footer(false, 7.5);
    assert!(dialog.is_none(), "an incoming time is not a button");

    for (part, inset) in [("ticks", 7.5), ("time", 25.0)] {
        let (chat, id, dialog) = click_footer(true, inset);
        assert!(
            matches!(
                &dialog,
                Some(Dialog::MessageInfo { chat: shown, message }) if *shown == chat && *message == id
            ),
            "the {part} open that message's info: {dialog:?}"
        );
    }
}

/// Scrolling within a day keeps its date at the top of the transcript,
/// and the date fades away once the transcript stops moving.
#[test]
fn scrolling_inside_a_day_keeps_its_date_visible() {
    fn shapes_at(
        app: &mut App,
        ctx: &egui::Context,
        time: f64,
    ) -> Vec<egui::epaint::ClippedShape> {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                time: Some(time),
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
        output.shapes
    }
    fn date_on_top(shapes: &[egui::epaint::ClippedShape], label: &str) -> bool {
        shapes.iter().any(|shape| {
            matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.text() == label
                && text.pos.y >= shape.clip_rect.top()
                && text.pos.y < shape.clip_rect.top() + 40.0)
        })
    }
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let chat = app.open_chat.clone().unwrap();
    let conversation = app.conversations.get_mut(&chat).unwrap();
    let template = conversation.messages.last().unwrap().clone();
    conversation.messages = (0..120)
        .map(|index| {
            let mut row = template.clone();
            row.id = format!("date-fixture-{index}");
            row.timestamp = 1_700_000_000 + (index / 60) * 86_400 + (index % 60) * 60;
            row.content = Content::text(format!("History row {index}"));
            row
        })
        .collect();
    conversation.complete = true;
    for index in [90, 30] {
        app.actions.push(crate::model::Action::OpenMessage {
            chat: chat.clone(),
            message: format!("date-fixture-{index}"),
        });
        render(&mut app, &ctx);
        render(&mut app, &ctx);
        // Jumping to a message is not scrolling; turning the wheel is.
        let label = crate::util::day_label(
            app.locale,
            app.conversations[&chat].messages[index].timestamp,
        );
        let still = ctx.input(|input| input.time) + 2.0;
        assert!(!date_on_top(&shapes_at(&mut app, &ctx, still), &label));
        frame_with(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(egui::pos2(800.0, 400.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, 60.0),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                },
            ],
        );
        render(&mut app, &ctx);
        let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
        assert!(
            date_on_top(&shapes, &label),
            "the date remains at the top when its separator is off screen: {label}"
        );
        let now = ctx.input(|input| input.time);
        assert!(
            date_on_top(&shapes_at(&mut app, &ctx, now + 0.5), &label),
            "the date stays a moment after scrolling stops"
        );
        // The wheel's easing may still move the view on the frames above.
        shapes_at(&mut app, &ctx, now + 1.1);
        shapes_at(&mut app, &ctx, now + 2.2);
        assert!(
            !date_on_top(&shapes_at(&mut app, &ctx, now + 3.0), &label),
            "the date fades once the transcript has been still"
        );
    }
}

/// File selection keeps cropping bound to the chosen photo; cancellation drops the complete draft.
#[test]
fn attachment_review_switches_files_preserves_cropping_and_discards_caption() {
    let mut app = app();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    apply_flags(&mut app, Some("staged"));
    app.backend.record_demo_commands();
    render(&mut app, &ctx);
    let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    assert!(
        picture_rect(&shapes).area() > 100_000.0,
        "the selected picture is large"
    );
    assert!(
        app.copy_rows.lock().unwrap().is_empty(),
        "the transcript is replaced"
    );
    assert_eq!(app.composer, "Look at these");
    let original = app.pending[0].id;
    let photo = app.pending[1].id;
    click_review_button(&mut app, &ctx, "Add attachments");
    assert!(
        app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(command, crate::backend::Command::PickFiles { .. }))
    );
    let name = match &app.pending[1].item {
        crate::app::Pending::File(path) => {
            path.file_name().unwrap().to_string_lossy().into_owned()
        }
        _ => unreachable!(),
    };
    click_review_button(&mut app, &ctx, &format!("Attachment 2: {name}"));
    click_review_button(&mut app, &ctx, "Edit picture");
    assert_eq!(
        app.picture_inspecting,
        Some(photo),
        "editing follows the selected file"
    );
    app.actions.push(crate::model::Action::CancelPictureEdit);
    render(&mut app, &ctx);
    click_review_button(&mut app, &ctx, &format!("Attachment 3: {name}"));
    let labels = accessible_labels(&mut app, &ctx);
    assert!(
        !labels.iter().any(|label| label == "Edit picture"),
        "a document is never cropped"
    );
    click_review_button(&mut app, &ctx, "Remove attachment");
    assert_eq!(app.pending.len(), 3);
    assert_eq!(
        app.pending[0].id, original,
        "removing the selected document keeps the other files"
    );
    assert_eq!(app.composer, "Look at these");
    click_review_button(&mut app, &ctx, "Discard attachments");
    assert!(app.pending.is_empty());
    assert!(app.composer.is_empty(), "Close discards the caption");
    render(&mut app, &ctx);
    assert!(
        !app.copy_rows.lock().unwrap().is_empty(),
        "the transcript returns"
    );
    app.composer = "Another caption".into();
    app.stage(crate::app::Pending::Picture {
        width: 2,
        height: 2,
        rgba: std::sync::Arc::new(vec![200; 16]),
        texture: None,
    });
    render(&mut app, &ctx);
    frame_sized(
        &mut app,
        &ctx,
        780.0,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    assert!(app.pending.is_empty(), "Escape cancels the review too");
    assert!(app.composer.is_empty(), "Escape discards the caption");
}

/// A large paste renders without resizing; bounded backend pixels are uploaded on a later frame.
#[test]
fn attachment_review_large_paste_waits_for_backend_pixels() {
    let mut app = app();
    let (backend, mut commands, _) = crate::backend::Backend::recording_with_events();
    app.account_mut().backend = backend;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("staged-large"));
    render(&mut app, &ctx);
    assert!(
        matches!(
            app.pending[0].item,
            crate::app::Pending::Picture { texture: None, .. }
        ),
        "rendering did not copy or resize the full buffer"
    );
    let command = std::iter::from_fn(|| commands.try_recv().ok())
        .find(|command| {
            matches!(
                command,
                crate::backend::Command::PreparePicturePreview { .. }
            )
        })
        .unwrap();
    let crate::backend::Command::PreparePicturePreview {
        target,
        width,
        height,
        rgba,
    } = command
    else {
        unreachable!()
    };
    app.pending[0].preview =
        std::thread::spawn(move || crate::backend::picture_edit::preview(width, height, &rgba))
            .join()
            .unwrap()
            .map(std::sync::Arc::new);
    assert_eq!(app.pending[0].id, target);
    render(&mut app, &ctx);
    let crate::app::Pending::Picture {
        texture: Some(texture),
        ..
    } = &app.pending[0].item
    else {
        panic!("uploaded bounded preview")
    };
    assert_eq!(texture.size(), [1024, 512]);
    let new_ctx = egui::Context::default();
    app.attach(&new_ctx);
    render(&mut app, &new_ctx);
    let crate::app::Pending::Picture {
        texture: Some(texture),
        ..
    } = &app.pending[0].item
    else {
        panic!("preview reuploaded to the new window")
    };
    assert_eq!(texture.size(), [1024, 512]);
    assert!(new_ctx.tex_manager().read().meta(texture.id()).is_some());
}

/// Tab reaches review controls and Space activates the focused close button.
#[test]
fn attachment_review_controls_join_the_keyboard_cycle() {
    use crate::ui::focus::{self, Stop};
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("staged"));
    render(&mut app, &ctx);
    let stops = [
        Stop::ReviewFile(1),
        Stop::ReviewAdd,
        Stop::ReviewEdit,
        Stop::ReviewClose,
    ];
    let mut seen = std::collections::HashSet::new();
    for _ in 0..60 {
        frame_sized(
            &mut app,
            &ctx,
            780.0,
            vec![key(egui::Key::Tab, egui::Modifiers::NONE)],
        );
        if let Some(id) = ctx.memory(|memory| memory.focused()) {
            seen.insert(id);
        }
    }
    for stop in stops {
        assert!(
            seen.contains(&focus::control(&ctx, stop).expect("review control")),
            "Tab missed {stop:?}"
        );
    }
    let close = focus::control(&ctx, Stop::ReviewClose).unwrap();
    ctx.memory_mut(|memory| memory.request_focus(close));
    frame_sized(
        &mut app,
        &ctx,
        780.0,
        vec![key(egui::Key::Space, egui::Modifiers::NONE)],
    );
    assert!(
        app.pending.is_empty(),
        "Space activates the focused close control"
    );
}

/// The review Send button forwards the original caption through the existing attachment path.
#[test]
fn attachment_review_send_button_uses_the_existing_caption_send_path() {
    use crate::backend::Command;
    let mut app = app();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    apply_flags(&mut app, Some("staged"));
    app.pending.truncate(2);
    app.backend.record_demo_commands();
    render(&mut app, &ctx);
    app.backend.take_demo_commands();
    click_review_button(&mut app, &ctx, "Send");
    let commands = app.backend.take_demo_commands();
    assert!(commands.iter().any(|command| matches!(command, Command::SendImage { caption: Some(caption), .. } if caption == "Look at these")));
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, Command::SendFiles { .. }))
    );
    assert!(app.pending.is_empty());
    assert!(app.composer.is_empty());
}

#[test]
fn the_send_shortcut_submits_newly_staged_images_and_files_before_message_controls() {
    for image in [false, true] {
        for enter_sends in [false, true] {
            let mut app = app();
            app.settings.enter_sends = enter_sends;
            app.backend.record_demo_commands();
            let ctx = egui::Context::default();
            app.attach(&ctx);
            render(&mut app, &ctx);
            app.backend.take_demo_commands();
            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("fixture-message")));
            if image {
                ctx.data_mut(|data| {
                    data.insert_temp(
                        egui::Id::new("fixture-clipboard-image"),
                        (2_usize, 2_usize, vec![200_u8; 16]),
                    )
                });
            } else {
                let (photo, _) = sample_files(&app);
                ctx.data_mut(|data| {
                    data.insert_temp(egui::Id::new("fixture-clipboard-files"), vec![photo])
                });
            }
            let modifiers = if enter_sends {
                egui::Modifiers::NONE
            } else {
                egui::Modifiers::COMMAND
            };
            app.actions
                .push(crate::model::Action::Open(crate::model::Page::Settings));
            // Bypass background_frame and stage through the real clipboard path.
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1180.0, 780.0),
                    )),
                    events: vec![
                        egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
                        egui::Event::Key {
                            key: egui::Key::V,
                            physical_key: None,
                            pressed: false,
                            repeat: false,
                            modifiers: egui::Modifiers::COMMAND,
                        },
                        key(egui::Key::Enter, modifiers),
                    ],
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
            let commands = app.backend.take_demo_commands();
            assert!(
                commands.iter().any(|command| matches!(
                    command,
                    crate::backend::Command::SendImage { .. }
                        | crate::backend::Command::SendFiles { .. }
                )),
                "image={image}, enter_sends={enter_sends}"
            );
            assert!(app.pending.is_empty());
            assert!(app.image_preview.is_none());
        }
    }
}

#[test]
fn view_once_photo_toggle_supports_click_keyboard_and_send() {
    use crate::ui::focus::{Stop, control};
    let mut app = app();
    apply_flags(&mut app, Some("view-once-off"));
    app.backend.record_demo_commands();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    render(&mut app, &ctx);

    press_labelled(&mut app, &ctx, "View once", egui::accesskit::Role::CheckBox);
    assert!(app.pending_view_once);
    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("composer-text")));
    frame_with(&mut app, &ctx, tab());
    assert_eq!(focused_stop(&ctx), Some(Stop::ViewOnce));
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Space, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);
    assert!(
        !app.pending_view_once,
        "Space switches the selected icon off"
    );

    press_labelled(&mut app, &ctx, "View once", egui::accesskit::Role::CheckBox);
    app.backend.take_demo_commands();
    press_labelled(&mut app, &ctx, "Send", egui::accesskit::Role::Button);
    assert!(
        app.backend
            .take_demo_commands()
            .iter()
            .any(|command| matches!(command,
        crate::backend::Command::SendFiles { view_once: true, caption: Some(caption), .. }
            if caption == "One moment, just for you."))
    );
    assert!(app.pending.is_empty());
    assert!(!app.pending_view_once);
    assert!(control(&ctx, Stop::ViewOnce).is_none());
}

/// View-once stays beside the caption while Send fits in the strip, in both themes and narrow layouts.
#[test]
fn view_once_photo_control_fits_the_caption_in_both_themes_and_narrow_windows() {
    use crate::ui::focus::{Stop, control};
    for page in ["view-once", "view-once,light"] {
        for width in [380.0, 640.0, 1180.0] {
            let mut app = app();
            apply_flags(&mut app, Some(page));
            apply_flags(&mut app, Some("nosidebar"));
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            app.attach(&ctx);
            for _ in 0..4 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 780.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        let ctx = ui.ctx().clone();
                        app.background_frame(&ctx);
                        app.frame_ui(ui);
                    },
                );
                let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                let toggle = tree
                    .nodes
                    .iter()
                    .map(|(_, node)| node)
                    .find(|node| node.label() == Some("View once"))
                    .expect("the icon has a readable name");
                assert_eq!(toggle.role(), egui::accesskit::Role::CheckBox);
                assert_eq!(toggle.toggled(), Some(egui::accesskit::Toggled::True));
                output.textures_delta.clear();
            }
            let toggle = ctx
                .read_response(control(&ctx, Stop::ViewOnce).unwrap())
                .unwrap()
                .rect;
            let send = ctx
                .read_response(control(&ctx, Stop::Send).unwrap())
                .unwrap()
                .rect;
            let caption = ctx
                .read_response(egui::Id::new("composer-text"))
                .unwrap()
                .rect;
            let pill = ctx
                .data(|data| {
                    data.get_temp::<egui::Rect>(crate::ui::conversation::composer_pill_id())
                })
                .unwrap();
            assert!(caption.right() <= toggle.left(), "{page} {width}");
            assert!(pill.contains_rect(toggle), "{page} {width}");
            assert!(
                send.top() >= pill.bottom(),
                "Send is below the caption: {page} {width}"
            );
            assert!(
                ctx.content_rect().contains_rect(send),
                "Send fits: {page} {width}"
            );
        }
    }
}

#[test]
fn view_once_toggle_is_hidden_for_documents_batches_and_edits() {
    use crate::ui::focus::{Stop, control};
    for kind in ["document", "batch", "video", "edit"] {
        let mut app = app();
        apply_flags(&mut app, Some("view-once-off"));
        let path = match &app.pending[0].item {
            crate::app::Pending::File(path) => path.clone(),
            _ => unreachable!(),
        };
        match kind {
            "document" => app.pending[0].item = crate::app::Pending::Document(path),
            "video" => {
                app.pending[0].item = crate::app::Pending::File("/fixture/clip.mp4".into())
            }
            "batch" => {
                app.stage(crate::app::Pending::File(path));
            }
            "edit" => apply_flags(&mut app, Some("edit")),
            _ => unreachable!(),
        }
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
        assert!(control(&ctx, Stop::ViewOnce).is_none(), "{kind}");
    }
}

/// New contact with a blank name messages a formatted number without
/// saving it, and refuses a number that formatting cannot explain.
#[test]
fn new_contact_messages_a_formatted_number_left_unnamed() {
    let mut app = app();
    app.backend.record_demo_commands();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.actions
        .push(crate::model::Action::ShowDialog(Dialog::NewContact));
    render(&mut app, &ctx);
    app.backend.take_demo_commands();
    let submit = |app: &mut App, phone: &str| {
        app.new_contact_phone = phone.into();
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("new-contact-phone")));
        render(app, &ctx);
        frame_with(
            app,
            &ctx,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        app.backend.take_demo_commands()
    };
    for refused in ["123", "+1 555 123 4567 ext. 89", "+1 (555 123-4567"] {
        assert!(
            !submit(&mut app, refused)
                .iter()
                .any(|command| matches!(command, crate::backend::Command::NewContact { .. })),
            "{refused}"
        );
    }
    assert!(
        submit(&mut app, "+1 (555) 123-4567")
            .iter()
            .any(|command| matches!(command,
        crate::backend::Command::NewContact { phone, full_name, first_name, .. }
            if phone == "15551234567" && full_name.is_none() && first_name.is_none()))
    );
    assert!(app.new_contact_pending);
}

/// Checks that navigation to an individual album member scrolls its grouped row into view.
#[test]
fn a_jump_to_an_album_member_reaches_the_group_and_finishes() {
    let mut app = app();
    media_album_sample(&mut app, true);
    let chat = app.open_chat.clone().unwrap();
    let conversation = app.conversations.get_mut(&chat).unwrap();
    let album = std::mem::take(&mut conversation.messages);
    let at = album[0].timestamp;
    let rows = |after: bool| {
        let chat = &chat;
        (0..80).map(move |index| {
            message(
                chat,
                &format!("album-context-{after}-{index}"),
                false,
                at + if after { 100 + index } else { -100 + index },
                Content::text(format!("Surrounding history {index}")),
            )
        })
    };
    conversation.messages = rows(false).chain(album).chain(rows(true)).collect();
    conversation.complete = true;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    app.actions.push(crate::model::Action::OpenMessage {
        chat,
        message: "album-2".into(),
    });
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    assert!(
        app.scroll_anchor.is_none(),
        "a member jump resolves at its album row"
    );
    let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    assert!(
        shapes
            .iter()
            .any(|shape| matches!(&shape.shape, egui::Shape::Text(text)
        if text.galley.text().contains("Weekend references")
            && shape.clip_rect.contains(text.pos + egui::vec2(1.0, 1.0))))
    );
}

/// A right-click on one album tile opens the menu for that member, so
/// Reply quotes the picture under the pointer rather than the first.
#[test]
fn the_menu_of_an_album_tile_acts_on_that_member() {
    let mut app = app();
    media_album_sample(&mut app, true);
    let chat = app.open_chat.clone().unwrap();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let tile = ctx
        .data(|data| {
            data.get_temp::<egui::Rect>(crate::ui::conversation::album_tile_id(
                &chat, "album-2",
            ))
        })
        .expect("the third member's tile was drawn");
    let press = |pressed| egui::Event::PointerButton {
        pos: tile.center(),
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(tile.center()), press(true)],
    );
    frame_with(&mut app, &ctx, vec![press(false)]);
    let popup = crate::ui::conversation::bubble_id(&chat, "album-0").with("popup");
    assert!(
        egui::Popup::is_id_open(&ctx, popup),
        "the album's menu opened"
    );
    let reply = accessible_nodes(&mut app, &ctx, Vec::new())
        .into_iter()
        .find(|(label, _, _)| label == "Reply")
        .expect("the menu offers Reply")
        .2;
    for pressed in [true, false] {
        frame_with(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(reply),
                egui::Event::PointerButton {
                    pos: reply,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    render(&mut app, &ctx);
    assert_eq!(app.reply_to.as_deref(), Some("album-2"));
}

/// Our own albums lay their tiles out in reading order even though an
/// own bubble lays out from the right.
#[test]
fn our_album_tiles_keep_reading_order() {
    let mut app = app();
    media_album_sample(&mut app, true);
    let chat = app.open_chat.clone().unwrap();
    for row in &mut app.conversations.get_mut(&chat).unwrap().messages {
        row.from_me = true;
        row.status = crate::model::Delivery::Read;
    }
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let tile = |id: &str| {
        ctx.data(|data| {
            data.get_temp::<egui::Rect>(crate::ui::conversation::album_tile_id(&chat, id))
        })
        .expect("the tile was drawn")
    };
    assert!(tile("album-0").left() < tile("album-1").left());
    assert!(tile("album-2").left() < tile("album-3").left());
    assert!(tile("album-1").bottom() <= tile("album-2").top());
}

/// A reaction to a later member shows under the album row, which
/// otherwise carried only the first member's reactions.
#[test]
fn album_rows_show_every_members_reactions() {
    let mut app = app();
    media_album_sample(&mut app, true);
    let chat = app.open_chat.clone().unwrap();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    let bare = app.conversations[&chat].rows["album-0"].height;
    app.conversations.get_mut(&chat).unwrap().messages[2]
        .reactions
        .push(Reaction {
            sender: "fixture@s.whatsapp.net".into(),
            from_me: false,
            emoji: "👍".into(),
        });
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    assert!(app.conversations[&chat].rows["album-0"].height > bare);
}

/// Checks that grouped album members remain independently selectable and actionable.
#[test]
fn selecting_messages_keeps_every_album_member_individually_accessible() {
    let mut app = app();
    media_album_sample(&mut app, true);
    let chat = app.open_chat.clone().unwrap();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    assert_eq!(app.conversations[&chat].rows["album-1"].height, 0.0);
    app.selection = Some((chat.clone(), vec!["album-1".into()]));
    render(&mut app, &ctx);
    for index in 0..4 {
        assert!(app.conversations[&chat].rows[&format!("album-{index}")].height > 0.0);
    }
}

/// Download all is asked for, so it fetches every missing member whatever
/// its size, and leaves active or saved members alone.
#[test]
fn album_download_all_fetches_oversized_members_and_skips_active_or_saved_ones() {
    use crate::model::MediaState;
    let mut app = app();
    media_album_sample(&mut app, true);
    let chat = app.open_chat.clone().unwrap();
    let (saved, _) = sample_files(&app);
    let messages = &mut app.conversations.get_mut(&chat).unwrap().messages;
    messages[1].content.media_at_mut(None).unwrap().size =
        crate::model::ATTACHMENT_DOWNLOAD_LIMIT + 1;
    messages[2].content.media_at_mut(None).unwrap().state = MediaState::Downloading;
    messages[3].content.media_at_mut(None).unwrap().path = Some(saved.clone());
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    render(&mut app, &ctx);
    app.backend.record_demo_commands();
    for first_click in [true, false] {
        let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
        assert!(nodes.iter().any(|(label, _, _)| label == "Save all…"));
        let Some(pos) = nodes
            .iter()
            .find(|(label, _, _)| label == "Download all")
            .map(|(_, _, pos)| *pos)
        else {
            // Every member is downloading or saved: nothing is left to ask for.
            assert!(!first_click, "the first frame offers Download all");
            break;
        };
        for pressed in [true, false] {
            accessible_nodes(
                &mut app,
                &ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        render(&mut app, &ctx);
        let commands = app.backend.take_demo_commands();
        let downloads: Vec<_> = commands
            .iter()
            .filter_map(|command| match command {
                crate::backend::Command::Download {
                    message,
                    manual: true,
                    ..
                } => Some(message.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            downloads,
            if first_click {
                vec!["album-0", "album-1"]
            } else {
                vec![]
            }
        );
        let rows = &app.conversations[&chat].messages;
        assert!(matches!(
            rows[1].content.media().unwrap().state,
            MediaState::Downloading
        ));
        assert!(matches!(
            rows[2].content.media().unwrap().state,
            MediaState::Downloading
        ));
        assert_eq!(rows[3].content.media().unwrap().path.as_ref(), Some(&saved));
    }
}

/// With automatic downloads on, album members download as they come into
/// view, as single photos do (#977): never one over the size limit or one
/// that failed, and none at all with the setting off.
#[test]
fn album_members_download_by_themselves_under_the_automatic_download_rules() {
    use crate::model::MediaState;
    for auto_download in [true, false] {
        let mut app = app();
        media_album_sample(&mut app, true);
        app.account_mut().settings.auto_download = auto_download;
        let chat = app.open_chat.clone().unwrap();
        let messages = &mut app.conversations.get_mut(&chat).unwrap().messages;
        messages[1].content.media_at_mut(None).unwrap().size =
            crate::model::ATTACHMENT_DOWNLOAD_LIMIT + 1;
        messages[2].content.media_at_mut(None).unwrap().state =
            MediaState::Failed("Synthetic download error".into());
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.backend.record_demo_commands();
        render(&mut app, &ctx);
        render(&mut app, &ctx);
        let downloads: Vec<_> = app
            .backend
            .take_demo_commands()
            .into_iter()
            .filter_map(|command| match command {
                crate::backend::Command::Download {
                    message, manual, ..
                } => Some((message, manual)),
                _ => None,
            })
            .collect();
        let expected: Vec<(String, bool)> = if auto_download {
            vec![("album-0".into(), false), ("album-3".into(), false)]
        } else {
            vec![]
        };
        assert_eq!(downloads, expected, "auto_download {auto_download}");
    }
}

/// Album buttons expose their media kind and download state, including failures.
#[test]
fn album_tiles_name_each_download_state_for_screen_readers() {
    for video in [false, true] {
        let mut app = app();
        media_album_sample(&mut app, true);
        let chat = app.open_chat.clone().unwrap();
        let rows = &mut app.conversations.get_mut(&chat).unwrap().messages;
        for (index, row) in rows.iter_mut().enumerate() {
            let mut media = row.content.media().unwrap().clone();
            media.state = match index {
                1 => crate::model::MediaState::Downloading,
                2 => crate::model::MediaState::Failed("Synthetic download error".into()),
                _ => crate::model::MediaState::Idle,
            };
            if index == 3 {
                // A synthetic local path exercises the Open label without real media.
                media.path = Some(std::path::PathBuf::from("synthetic-album-file"));
            }
            row.content = if video {
                Content::Video {
                    caption: None,
                    media,
                    seconds: Some(1),
                    gif: false,
                    note: false,
                }
            } else {
                Content::Image {
                    motion: None,
                    caption: None,
                    media,
                }
            };
            row.thumbnail = None;
        }
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
        let kind = if video { "Video" } else { "Photo" };
        for state in [
            "Download",
            "Downloading",
            "Failed: Synthetic download error",
            "Open",
        ] {
            let label = format!("{kind}, {state}");
            assert!(
                nodes
                    .iter()
                    .any(|(name, role, _)| name == &label
                        && *role == egui::accesskit::Role::Button),
                "{label}"
            );
        }
    }
}

/// Earlier outgoing failures stay visible even when the album's final member was sent.
#[test]
fn albums_show_each_members_delivery_failure() {
    for flags in ["media-album-failed", "media-album-failed,light"] {
        let mut app = app();
        apply_flags(&mut app, Some(flags));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.attach(&ctx);
        render(&mut app, &ctx);
        let shapes = frame_sized(&mut app, &ctx, 560.0, Vec::new());
        assert!(
            shapes
                .iter()
                .any(|shape| matches!(&shape.shape, egui::Shape::Text(text)
            if text.galley.text() == "Not sent"))
        );
        let chat = app.open_chat.as_deref().unwrap();
        assert!(ctx.data(|data| {
            data.get_temp::<egui::Rect>(crate::ui::conversation::footer_id(chat, "album-1"))
                .is_some()
        }));
        let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
        assert!(
            nodes
                .iter()
                .any(|(label, _, _)| label.contains("will not retry it"))
        );
    }
}

/// A reply repeated on every photo belongs to the grouped album once.
#[test]
fn album_replies_show_a_shared_quote_once() {
    for light in [false, true] {
        for own in [false, true] {
            let mut app = app();
            apply_flags(
                &mut app,
                Some(if light {
                    "media-album-replies,light"
                } else {
                    "media-album-replies"
                }),
            );
            let chat = app.open_chat.clone().unwrap();
            for (index, message) in app
                .conversations
                .get_mut(&chat)
                .unwrap()
                .messages
                .iter_mut()
                .enumerate()
            {
                message.from_me = own;
                if index % 2 == 1 {
                    message.quoted.as_mut().unwrap().chat = Some(chat.clone());
                }
            }
            let ctx = egui::Context::default();
            app.attach(&ctx);
            render(&mut app, &ctx);
            let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
            assert_eq!(app.palette.dark, !light, "light={light}, own={own}");
            let quotes = shapes.iter().filter(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == "A reference for the album"
            )).count();
            assert_eq!(quotes, 1, "light={light}, own={own}");
        }
    }
}

/// Identical-looking quotes can name different messages, chats or
/// participants; none of those distinct targets may be hidden.
#[test]
fn album_replies_keep_distinct_quote_targets() {
    let mut app = app();
    apply_flags(&mut app, Some("media-album-replies"));
    let chat = app.open_chat.clone().unwrap();
    let messages = &mut app.conversations.get_mut(&chat).unwrap().messages;
    messages[1].quoted.as_mut().unwrap().id = "another-message".into();
    messages[2].quoted.as_mut().unwrap().chat = Some(SAMPLES[1].id.into());
    messages[3].quoted.as_mut().unwrap().sender = ME.into();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    assert_eq!(
        shapes
            .iter()
            .filter(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == "A reference for the album"
            ))
            .count(),
        4,
    );
}

/// A later copy can supply the missing quoted text without moving its
/// target behind another reply. All-empty copies still keep one preview.
#[test]
fn album_replies_prefer_available_quote_content() {
    for missing in ["", "   "] {
        for available in [true, false] {
            let mut app = app();
            apply_flags(&mut app, Some("media-album-replies"));
            let chat = app.open_chat.clone().unwrap();
            let messages = &mut app.conversations.get_mut(&chat).unwrap().messages;
            for message in &mut *messages {
                message.quoted.as_mut().unwrap().summary = missing.into();
            }
            let other = messages[1].quoted.as_mut().unwrap();
            other.id = "another-quoted-message".into();
            other.summary = "Another reply target".into();
            if available {
                messages[2].quoted.as_mut().unwrap().summary = "Available quoted text".into();
            }
            let ctx = egui::Context::default();
            app.attach(&ctx);
            render(&mut app, &ctx);
            let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
            assert_eq!(
                shapes
                    .iter()
                    .filter(|shape| matches!(&shape.shape,
                        egui::Shape::Text(text) if text.galley.text() == "Available quoted text"
                    ))
                    .count(),
                usize::from(available),
            );
            let rects: Vec<_> = (0..4)
                .map(|index| {
                    ctx.data(|data| {
                        data.get_temp::<egui::Rect>(
                            crate::ui::conversation::bubble_id(
                                &chat,
                                &format!("album-{index}"),
                            )
                            .with("quote"),
                        )
                    })
                })
                .collect();
            let source = if available { 2 } else { 0 };
            assert_eq!(rects.iter().flatten().count(), 2);
            assert!(rects[source].unwrap().top() < rects[1].unwrap().top());
        }
    }
}

/// Quotes on later album members remain visible alongside partial-download actions.
#[test]
fn partially_downloaded_albums_keep_member_quotes() {
    let mut app = app();
    apply_flags(&mut app, Some("media-album-partial"));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
    assert!(nodes.iter().any(|(label, _, _)| label == "Save all…"));
    assert!(nodes.iter().any(|(label, _, _)| label == "Download all"));
    let shapes = frame_sized(&mut app, &ctx, 780.0, Vec::new());
    assert!(
        shapes
            .iter()
            .any(|shape| matches!(&shape.shape, egui::Shape::Text(text)
        if text.galley.text().contains("A reference for the album")))
    );
}

/// Both local-date dividers and both grouped rows survive an album spanning midnight.
#[test]
fn albums_crossing_midnight_keep_both_date_dividers() {
    for light in [false, true] {
        let mut app = app();
        apply_flags(
            &mut app,
            Some(if light {
                "media-album-midnight,light"
            } else {
                "media-album-midnight"
            }),
        );
        let chat = app.open_chat.clone().unwrap();
        let messages = &app.conversations[&chat].messages;
        let expected = [messages[0].timestamp, messages[2].timestamp]
            .map(|timestamp| crate::util::day_label(app.locale, timestamp));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        render(&mut app, &ctx);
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
        let mut labels = std::collections::HashSet::new();
        /// Collects painted labels, including date chips drawn directly by the painter.
        fn visit(shape: &egui::epaint::Shape, labels: &mut std::collections::HashSet<String>) {
            match shape {
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        visit(shape, labels);
                    }
                }
                egui::epaint::Shape::Text(text) => {
                    labels.insert(text.galley.job.text.clone());
                }
                _ => {}
            }
        }
        for shape in &output.shapes {
            visit(&shape.shape, &mut labels);
        }
        for date in expected {
            assert!(labels.contains(&date), "missing {date}: {labels:?}");
        }
        let rows = &app.conversations[&chat].rows;
        assert!(rows["album-0"].height > 0.0);
        assert_eq!(rows["album-1"].height, 0.0);
        assert!(rows["album-2"].height > 0.0);
        assert_eq!(rows["album-3"].height, 0.0);
    }
}

/// The composer keeps its draft while the preview is open: Enter does not
/// send it, and Tab and Enter reach the preview's own controls instead.
#[test]
fn the_image_preview_owns_the_keyboard() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.focus_composer = true;
    render(&mut app, &ctx);
    frame_with(&mut app, &ctx, vec![egui::Event::Text("draft".into())]);
    assert_eq!(app.composer, "draft");

    let (photo, _) = sample_files(&app);
    app.actions.push(crate::model::Action::PreviewImage {
        card: None,
        path: photo,
        chat: crate::demo::SAMPLES[0].id.to_owned(),
        message: "ada-photo".to_owned(),
    });
    // Enter in the very frame the preview opens, before egui knows about
    // the modal layer.
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);
    assert_eq!(app.composer, "draft", "Enter must not send the draft");
    assert!(app.image_preview.is_some());

    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Tab, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);
    let focused = ctx
        .memory(|memory| memory.focused())
        .and_then(|id| ctx.read_response(id))
        .expect("Tab focuses a preview control");
    assert_eq!(focused.layer_id.id, egui::Id::new("image-preview"));

    // The first control is Close; Enter activates it.
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    render(&mut app, &ctx);
    assert!(app.image_preview.is_none(), "Enter activates Close");
    assert_eq!(app.composer, "draft");
}

#[test]
fn preview_arrows_browse_photos_without_touching_the_draft() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    apply_flags(&mut app, Some("preview"));
    app.composer = "unsent draft".into();
    render(&mut app, &ctx);
    let initial = app
        .image_preview
        .as_ref()
        .unwrap()
        .path()
        .map(std::path::Path::to_owned);
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::ArrowRight, egui::Modifiers::NONE)],
    );
    assert_ne!(
        app.image_preview
            .as_ref()
            .unwrap()
            .path()
            .map(std::path::Path::to_owned),
        initial
    );
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::ArrowLeft, egui::Modifiers::NONE)],
    );
    assert_eq!(
        app.image_preview
            .as_ref()
            .unwrap()
            .path()
            .map(std::path::Path::to_owned),
        initial
    );
    frame_with(
        &mut app,
        &ctx,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    assert!(app.image_preview.is_none());
    assert_eq!(app.composer, "unsent draft");
}
