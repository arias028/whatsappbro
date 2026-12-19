use super::*;

use super::samples::*;

thread_local! {
    /// The folders of this test's apps, removed when the test's thread
    /// ends (each test runs on a thread of its own).
    pub(super) static ROOTS: std::cell::RefCell<Vec<tempfile::TempDir>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

pub(in crate::demo) fn app() -> App {
    let root = tempfile::Builder::new()
        .prefix("whatsappbro-demo-")
        .tempdir()
        .unwrap();
    let (mut app, _events) = App::headless(AppDirs::under(root.path()), Settings::default());
    ROOTS.with(|roots| roots.borrow_mut().push(root));
    populate(&mut app);
    app
}

/// Lays out several frames without a display to catch view panics.
pub(in crate::demo) fn render(app: &mut App, ctx: &egui::Context) {
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 780.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        });
        // Headless tests must apply font-atlas updates themselves.
        output.textures_delta.clear();
    }
}

/// One frame with a key press, then `render`'s frames to settle.
pub(in crate::demo) fn press_key(
    app: &mut App,
    ctx: &egui::Context,
    key: egui::Key,
    modifiers: egui::Modifiers,
) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 780.0),
            )),
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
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
    render(app, ctx);
}

/// One frame in which `key` is let go of.
pub(super) fn release_key(app: &mut App, ctx: &egui::Context, key: egui::Key) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 780.0),
            )),
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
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
}

/// One frame with `key` still held down, as a keyboard repeats it: the
/// repeated press and the text it types.
pub(super) fn hold_key(app: &mut App, ctx: &egui::Context, key: egui::Key, text: &str) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 780.0),
            )),
            events: vec![
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::Text(text.to_owned()),
            ],
            ..Default::default()
        },
        |ui| {
            let ctx = ui.ctx().clone();
            app.background_frame(&ctx);
            app.frame_ui(ui);
        },
    );
    output.textures_delta.clear();
}

/// Every label and value in the accessibility tree of one frame.
pub(super) fn accessible_labels(app: &mut App, ctx: &egui::Context) -> Vec<String> {
    render(app, ctx);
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
    output
        .platform_output
        .accesskit_update
        .expect("accessibility tree")
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().or_else(|| node.value()))
        .map(str::to_owned)
        .collect()
}

pub(super) fn focus_messages(app: &mut App, ctx: &egui::Context) {
    let chat = app.open_chat.clone().unwrap();
    ctx.memory_mut(|memory| {
        memory.request_focus(crate::ui::conversation::messages_list_id(&chat))
    });
    render(app, ctx);
}

/// Alt+2, or Control+2 on macOS.
pub(super) fn messages_shortcut() -> egui::Modifiers {
    if cfg!(target_os = "macos") {
        egui::Modifiers::CTRL
    } else {
        egui::Modifiers::ALT
    }
}

pub(super) fn long_chat(app: &mut App, count: usize) -> String {
    let chat = app.open_chat.clone().unwrap();
    let conversation = app.conversations.get_mut(&chat).unwrap();
    let template = conversation.messages.last().unwrap().clone();
    conversation.messages = (0..count)
        .map(|index| crate::model::Message {
            id: format!("long-{index}"),
            timestamp: template.timestamp - (count - index) as i64 * 60,
            content: crate::model::Content::text(format!("Fixture line {index}")),
            ..template.clone()
        })
        .collect();
    chat
}

pub(super) fn tree_after(
    app: &mut App,
    ctx: &egui::Context,
    key: Option<egui::Key>,
) -> egui::accesskit::TreeUpdate {
    if let Some(key) = key {
        press_key(app, ctx, key, egui::Modifiers::NONE);
    }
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
    output
        .platform_output
        .accesskit_update
        .expect("accessibility tree")
}

pub(super) fn node(
    tree: &egui::accesskit::TreeUpdate,
    id: egui::accesskit::NodeId,
) -> Option<egui::accesskit::Node> {
    tree.nodes
        .iter()
        .find(|(found, _)| *found == id)
        .map(|(_, node)| node.clone())
}

pub(super) fn bubble_rect(ctx: &egui::Context, chat: &str, message: &str) -> Option<egui::Rect> {
    ctx.data(|data| {
        data.get_temp::<egui::Rect>(
            crate::ui::conversation::bubble_id(chat, message).with("rect"),
        )
    })
}

/// One frame with the window focused or not, as the platform reports it.
pub(super) fn frame_with_window_focus(app: &mut App, ctx: &egui::Context, focused: bool) {
    let mut input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1180.0, 780.0),
        )),
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .focused = Some(focused);
    let mut output = ctx.run_ui(input, |ui| {
        let ctx = ui.ctx().clone();
        app.background_frame(&ctx);
        app.frame_ui(ui);
    });
    output.textures_delta.clear();
}

pub(super) fn channel(app: &App) -> String {
    let id = SAMPLES
        .iter()
        .find(|sample| sample.id.ends_with("@newsletter"))
        .expect("channel sample")
        .id
        .to_owned();
    assert!(!app.chat(&id).unwrap().can_send(), "a read-only chat");
    id
}

/// Opens the read-only demo channel, filled long enough to scroll, by
/// clicking its row in the chat list, after the keyboard had been used
/// in the message list, as a mixed keyboard and mouse user does.
pub(super) fn open_channel_with_the_pointer(app: &mut App, ctx: &egui::Context) -> String {
    let channel = channel(app);
    // Channels are listed under their own filter.
    app.chat_filter = crate::model::ChatFilter::Channels;
    render(app, ctx);
    press_key(app, ctx, egui::Key::Num2, messages_shortcut());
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
    let row = ctx
        .data(|data| {
            data.get_temp::<egui::Id>(crate::ui::chats::chat_row_id(&channel).with("widget"))
        })
        .and_then(|id| ctx.read_response(id))
        .expect("the channel's row is drawn");
    let at = row.rect.center();
    let pointer = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(
        app,
        ctx,
        vec![egui::Event::PointerMoved(at), pointer(true), pointer(false)],
    );
    render(app, ctx);
    render(app, ctx);
    assert_eq!(app.open_chat.as_deref(), Some(channel.as_str()));
    channel
}

pub(super) fn spoke(app: &App, text: &str) -> bool {
    app.announcer.spoken().contains(&text)
}

/// A demo app that records its commands and downloads nothing by itself,
/// with the list focused on a fixture message holding `content`, and the
/// sender of the backend's events, such as a download's result.
pub(super) struct OnAttachment {
    pub(super) app: App,
    pub(super) ctx: egui::Context,
    pub(super) chat: String,
    pub(super) events: std::sync::mpsc::Sender<crate::backend::Event>,
}

pub(super) fn app_on_attachment(content: Content) -> OnAttachment {
    let root = tempfile::Builder::new()
        .prefix("whatsappbro-demo-")
        .tempdir()
        .unwrap();
    let (mut app, events) = App::headless(AppDirs::under(root.path()), Settings::default());
    ROOTS.with(|roots| roots.borrow_mut().push(root));
    populate(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    app.settings.auto_download = false;
    render(&mut app, &ctx);
    let chat = focus_fixture_message(&mut app, &ctx, content);
    app.backend.take_demo_commands();
    OnAttachment {
        app,
        ctx,
        chat,
        events,
    }
}

impl OnAttachment {
    /// A primary click on the bubble's part stored as `part`, in its
    /// middle.
    pub(super) fn click(&mut self, part: Part) {
        let bubble = crate::ui::conversation::bubble_id(&self.chat, "key-fixture");
        let Part::Named(name) = part;
        let id = bubble.with(name);
        let rect = self
            .ctx
            .data(|data| data.get_temp::<egui::Rect>(id))
            .unwrap_or_else(|| panic!("no {part:?} drawn"));
        let at = rect.center();
        let pointer = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(
            &mut self.app,
            &self.ctx,
            vec![egui::Event::PointerMoved(at), pointer(true), pointer(false)],
        );
        render(&mut self.app, &self.ctx);
    }
}

pub(super) fn sample_video() -> std::path::PathBuf {
    std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/video/sample.mp4"
    ))
}

pub(super) fn video_to_fetch() -> Content {
    Content::Video {
        caption: None,
        media: media("video/mp4", 120_000, Some(800), Some(600)),
        seconds: Some(6),
        gif: false,
        note: false,
    }
}

/// Where a test clicks in the fixture's bubble.
#[derive(Clone, Copy, Debug)]
pub(super) enum Part {
    /// The part the bubble stores under this name.
    Named(&'static str),
}

/// The fixture replying to the open chat's oldest loaded message, with
/// the list focused on the fixture. Returns the replied message's id.
pub(super) fn on_a_reply() -> (OnAttachment, String) {
    let mut on = app_on_attachment(Content::text("Agreed"));
    let target = on.app.conversations[&on.chat].messages[0].clone();
    let conversation = on.app.conversations.get_mut(&on.chat).unwrap();
    conversation.message_mut("key-fixture").unwrap().quoted = Some(crate::model::Quoted {
        labelled: None,
        chat: None,
        id: target.id.clone(),
        sender: target.sender.clone(),
        sender_name: None,
        summary: target.summary(),
        mentions: Vec::new(),
    });
    render(&mut on.app, &on.ctx);
    (on, target.id)
}

/// The fixture replying to a message that is not loaded, with the list
/// focused on the fixture. Returns the replied message.
pub(super) fn on_a_reply_not_loaded() -> (OnAttachment, Message) {
    let mut on = app_on_attachment(Content::text("Agreed"));
    let oldest = on.app.conversations[&on.chat].messages[0].timestamp;
    let target = message(
        &on.chat,
        "not-loaded",
        false,
        oldest - 60,
        Content::text("Long ago"),
    );
    let conversation = on.app.conversations.get_mut(&on.chat).unwrap();
    conversation.message_mut("key-fixture").unwrap().quoted = Some(crate::model::Quoted {
        labelled: None,
        chat: None,
        id: target.id.clone(),
        sender: target.sender.clone(),
        sender_name: None,
        summary: target.summary(),
        mentions: Vec::new(),
    });
    render(&mut on.app, &on.ctx);
    (on, target)
}

/// The list's current message: its cursor, or the newest without one.
pub(super) fn current_message(on: &OnAttachment) -> String {
    on.app
        .message_cursor
        .get(&on.chat)
        .cloned()
        .unwrap_or_else(|| {
            on.app.conversations[&on.chat]
                .messages
                .last()
                .unwrap()
                .id
                .clone()
        })
}

/// The page that brings the replied message `target`.
pub(super) fn deliver(on: &mut OnAttachment, messages: Vec<Message>) {
    on.events
        .send(crate::backend::Event::Messages {
            chat: on.chat.clone(),
            messages,
            older: true,
            complete: false,
        })
        .unwrap();
    render(&mut on.app, &on.ctx);
}

/// Points the fixture's quote at the open chat's oldest loaded message
/// and returns that message's id.
pub(super) fn quote_the_oldest(on: &mut OnAttachment) -> String {
    let target = on.app.conversations[&on.chat].messages[0].clone();
    let conversation = on.app.conversations.get_mut(&on.chat).unwrap();
    conversation.message_mut("key-fixture").unwrap().quoted = Some(crate::model::Quoted {
        labelled: None,
        chat: None,
        id: target.id.clone(),
        sender: target.sender.clone(),
        sender_name: None,
        summary: target.summary(),
        mentions: Vec::new(),
    });
    render(&mut on.app, &on.ctx);
    target.id
}

/// The label of the message list's current message, as a screen reader
/// reads it, if the list has focus.
pub(super) fn current_message_label(on: &mut OnAttachment) -> Option<String> {
    let tree = tree_after(&mut on.app, &on.ctx, None);
    let list = crate::ui::conversation::messages_list_id(&on.chat).accesskit_id();
    if tree.focus != list {
        return None;
    }
    let active = node(&tree, list)?.active_descendant()?;
    node(&tree, active).and_then(|node| node.label().map(str::to_owned))
}

/// Opens the focused message's menu from the keyboard and returns the
/// menu's popup id.
pub(super) fn open_menu_by_keys(app: &mut App, ctx: &egui::Context) -> egui::Id {
    render(app, ctx);
    focus_messages(app, ctx);
    let chat = app.open_chat.clone().unwrap();
    let newest = app.conversations[&chat].messages.last().unwrap().id.clone();
    press_key(app, ctx, egui::Key::F10, egui::Modifiers::SHIFT);
    let popup = crate::ui::conversation::bubble_id(&chat, &newest).with("popup");
    assert!(egui::Popup::is_id_open(ctx, popup));
    popup
}

/// The layer of the focused widget, if any.
pub(super) fn focused_layer(ctx: &egui::Context) -> Option<egui::LayerId> {
    ctx.memory(|memory| memory.focused())
        .and_then(|id| ctx.read_response(id))
        .map(|response| response.layer_id)
}

/// The open chat with one fixture message as its newest, the list
/// focused on it.
pub(super) fn focus_fixture_message(app: &mut App, ctx: &egui::Context, content: Content) -> String {
    let chat = app.open_chat.clone().unwrap();
    let conversation = app.conversations.get_mut(&chat).unwrap();
    let newest = conversation.messages.last().unwrap().timestamp + 60;
    conversation
        .messages
        .push(message(&chat, "key-fixture", false, newest, content));
    render(app, ctx);
    focus_messages(app, ctx);
    chat
}

/// Turns the open chat's last `count` messages into one album from
/// another sender, its pictures not downloaded, and returns their ids.
pub(super) fn album_fixture(app: &mut App, count: usize) -> Vec<String> {
    let chat = app.open_chat.clone().unwrap();
    let messages = &mut app.conversations.get_mut(&chat).unwrap().messages;
    let total = messages.len();
    let at = messages[total - count - 1].timestamp + 60;
    for message in &mut messages[total - count..] {
        message.from_me = false;
        message.sender = "album@s.whatsapp.net".into();
        message.timestamp = at;
        message.quoted = None;
        message.content = Content::Image {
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
    messages[total - count..]
        .iter()
        .map(|message| message.id.clone())
        .collect()
}

/// Where fastframe-titlebar draws the caption buttons for a footprint
/// in a window `width` wide: GNOME's round ones from 14 to 42 points
/// down, or Windows' square ones centred in the header's height.
pub(super) fn caption_rects(footprint: fastframe_titlebar::Footprint, width: f32) -> Vec<egui::Rect> {
    let linux = footprint.height < crate::theme::TOP_BAR_HEIGHT;
    let (top, bottom) = if linux {
        (0.0, 42.0)
    } else {
        (0.0, (footprint.height - 36.0) / 2.0 + 2.0 + 36.0)
    };
    let mut rects = Vec::new();
    if footprint.left > 0.0 {
        rects.push(egui::Rect::from_x_y_ranges(
            0.0..=footprint.left,
            top..=bottom,
        ));
    }
    if footprint.right > 0.0 {
        rects.push(egui::Rect::from_x_y_ranges(
            width - footprint.right..=width,
            top..=bottom,
        ));
    }
    rects
}

/// The clickable widgets of the last frame that lie under `rects`,
/// leaving out what catches clicks across a whole screen or panel (the
/// call screen's and the viewer's backdrops).
pub(super) fn widgets_under(ctx: &egui::Context, rects: &[egui::Rect]) -> Vec<(egui::Id, egui::Rect)> {
    let window = ctx.content_rect();
    ctx.viewport(|viewport| {
        viewport
            .prev_pass
            .widgets
            .layers()
            .flat_map(|(_, widgets)| widgets.iter())
            .filter(|widget| {
                widget.enabled
                    && widget.visible
                    && widget.sense.senses_click()
                    && widget.interact_rect.is_positive()
                    && widget.interact_rect.height() < window.height() / 2.0
                    && widget.interact_rect.width() < window.width() * 0.9
                    && rects
                        .iter()
                        .any(|rect| rect.intersects(widget.interact_rect.shrink(0.5)))
            })
            .map(|widget| (widget.id, widget.interact_rect))
            .collect()
    })
}

/// Lays out a few frames of a window `size` points big.
pub(super) fn render_sized(app: &mut App, ctx: &egui::Context, size: egui::Vec2) {
    for _ in 0..4 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
    }
}

/// Runs one frame with input events.
pub(super) fn frame_with(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) {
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
}

/// Runs a copy input and follow-up frame, collecting clipboard writes.
pub(super) fn copied_text(app: &mut App, ctx: &egui::Context, event: egui::Event) -> Vec<String> {
    let mut copied = Vec::new();
    for events in [vec![event], Vec::new()] {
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
        copied.extend(
            output
                .platform_output
                .commands
                .into_iter()
                .filter_map(|command| match command {
                    egui::OutputCommand::CopyText(text) => Some(text),
                    _ => None,
                }),
        );
    }
    copied
}

/// Presses and releases the primary button at `pos`.
pub(super) fn press_at(app: &mut App, ctx: &egui::Context, pos: egui::Pos2) {
    // Twice: the tooltip of the control the pointer left goes first.
    frame_with(app, ctx, vec![egui::Event::PointerMoved(pos)]);
    frame_with(app, ctx, Vec::new());
    for pressed in [true, false] {
        frame_with(
            app,
            ctx,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    render(app, ctx);
}

/// Clicks the accessible node labelled `label` with the role `role`.
pub(super) fn press_labelled(
    app: &mut App,
    ctx: &egui::Context,
    label: &str,
    role: egui::accesskit::Role,
) {
    let nodes = accessible_nodes(app, ctx, Vec::new());
    let pos = nodes
        .iter()
        .find(|(name, found, _)| name == label && *found == role)
        .map(|(_, _, pos)| *pos)
        .unwrap_or_else(|| panic!("no {role:?} {label:?} in {nodes:?}"));
    press_at(app, ctx, pos);
}

pub(super) fn new_group_dialog() -> (App, egui::Context) {
    let mut app = app();
    app.backend.record_demo_commands();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.attach(&ctx);
    apply_flags(&mut app, Some("new-chat"));
    // Let the dialog's opening animation finish.
    for _ in 0..8 {
        render(&mut app, &ctx);
    }
    (app, ctx)
}

pub(super) fn press_member(app: &mut App, ctx: &egui::Context, id: &str) {
    // Only this frame's rows: one scrolled away keeps an old rect.
    let ids: Vec<_> = SAMPLES
        .iter()
        .map(|sample| crate::ui::new_group::member_row_id(sample.id))
        .collect();
    ctx.data_mut(|data| {
        for row in &ids {
            data.remove::<egui::Rect>(*row);
        }
    });
    // The dialog re-centres over a few frames when its height changes.
    for _ in 0..4 {
        frame_with(app, ctx, Vec::new());
    }
    let rect = ctx
        .data(|data| data.get_temp::<egui::Rect>(crate::ui::new_group::member_row_id(id)))
        .unwrap_or_else(|| panic!("{id} has no row"));
    press_at(app, ctx, rect.center());
}

/// Lets an eased key scroll's animation settle: tests advance time by the
/// predicted ~1/60s per frame, and the animation lasts up to 0.3s.
pub(super) fn settle_key_scroll(app: &mut App, ctx: &egui::Context) {
    for _ in 0..10 {
        render(app, ctx);
    }
}

pub(super) fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// Activate a named review control through real pointer events.
pub(super) fn click_review_button(app: &mut App, ctx: &egui::Context, label: &str) {
    let at = accessible_nodes(app, ctx, Vec::new())
        .into_iter()
        .find(|(text, role, _)| text == label && *role == egui::accesskit::Role::Button)
        .unwrap_or_else(|| panic!("missing {label}"))
        .2;
    frame_sized(app, ctx, 780.0, vec![egui::Event::PointerMoved(at)]);
    for pressed in [true, false] {
        frame_sized(
            app,
            ctx,
            780.0,
            vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    render(app, ctx);
}

/// The demo app with the sender of its account's events, and the open
/// chat's sticker moved to the bottom, where it is drawn, with its file
/// at `file`.
pub(super) fn unreadable_sticker(
    file: &str,
    animated: bool,
) -> (
    App,
    egui::Context,
    std::sync::mpsc::Sender<crate::backend::Event>,
    std::path::PathBuf,
) {
    let root = tempfile::Builder::new()
        .prefix("whatsappbro-demo-")
        .tempdir()
        .unwrap();
    let (mut app, events) = App::headless(AppDirs::under(root.path()), Settings::default());
    ROOTS.with(|roots| roots.borrow_mut().push(root));
    populate(&mut app);
    let path = app.dirs.media_cache_dir().join(file);
    let chat = app.open_chat.clone().unwrap();
    let messages = &mut app.conversations.get_mut(&chat).unwrap().messages;
    let at = messages
        .iter()
        .position(|row| row.id == "ada-sticker")
        .expect("the sample has a sticker");
    let mut row = messages.remove(at);
    row.timestamp = messages.last().map_or(0, |last| last.timestamp) + 1;
    if let Content::Sticker {
        media,
        animated: flag,
        ..
    } = &mut row.content
    {
        media.path = Some(path.clone());
        *flag = animated;
    }
    messages.push(row);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.backend.record_demo_commands();
    (app, ctx, events, path)
}

pub(super) fn sticker_media(app: &App) -> crate::model::Media {
    let chat = app.open_chat.clone().unwrap();
    app.conversations[&chat]
        .messages
        .iter()
        .find(|row| row.id == "ada-sticker")
        .and_then(|row| row.content.media().cloned())
        .expect("the sticker is loaded")
}

/// Renders until `done`, collecting the sticker's download commands as
/// their `manual` flags.
pub(super) fn render_until(
    app: &mut App,
    ctx: &egui::Context,
    downloads: &mut Vec<bool>,
    done: impl Fn(&App, &[bool]) -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        render(app, ctx);
        downloads.extend(
            app.backend
                .take_demo_commands()
                .iter()
                .filter_map(|command| match command {
                    crate::backend::Command::Download {
                        message, manual, ..
                    } if message == "ada-sticker" => Some(*manual),
                    _ => None,
                }),
        );
        if done(app, downloads) {
            return true;
        }
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

pub(super) fn long_image_name_scrolls(name: &str, rtl: bool) {
    let mut app = app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let (photo, _) = sample_files(&app);
    let long = photo.with_file_name(name);
    std::fs::copy(&photo, &long).unwrap();
    // A chat with no name, so the viewer's title is the file's name. The
    // viewer shows the open chat's media and closes when it is left.
    app.open_chat = Some("unknown@s.whatsapp.net".into());
    app.actions.push(crate::model::Action::PreviewImage {
        card: None,
        path: long,
        chat: "unknown@s.whatsapp.net".into(),
        message: "long-name".into(),
    });
    let mut narrow = |time: f64| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(360.0, 640.0),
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
    };
    // Where a text was painted, its width, and the rect it was clipped to.
    let find = |shapes: &[egui::epaint::ClippedShape], text: &str| {
        shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(shape) if shape.galley.job.text == text => {
                    Some((shape.pos.x, shape.galley.size().x, clipped.clip_rect))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{text} was not painted"))
    };
    narrow(0.0);
    let shapes = narrow(0.0);
    let (x, width, clip) = find(&shapes, name);
    let (fit, _, _) = find(&shapes, "Fit");
    assert!(clip.right() < fit, "the name runs under the buttons");
    assert!(
        width > clip.width(),
        "the name should not fit in 360 points"
    );
    // Where the name's start and end show when the line rests at either.
    let (start, finish) = (clip.left(), clip.right() - width);
    let (start, finish) = if rtl {
        (finish, start)
    } else {
        (start, finish)
    };
    assert!((x - start).abs() < 0.5, "the name starts at its start");

    let travel = f64::from(width - clip.width()) / 40.0;
    assert_eq!(find(&narrow(2.9), name).0, x, "it rests three seconds");
    let (end, _, end_clip) = find(&narrow(3.0 + travel + 1.0), name);
    assert!(
        (end - finish).abs() < 0.5,
        "the name's end shows at the far edge"
    );
    assert_eq!(end_clip, clip, "the name stays inside its room");
    assert_eq!(find(&narrow(3.0 + travel + 2.9), name).0, end);
    let (back, _, _) = find(&narrow(2.0 * (3.0 + travel) + 0.5), name);
    assert_eq!(back, x, "and it scrolls back to its start");
}

/// Opens the sample photo in the preview and waits for it to decode, so
/// input meets a settled, fitted picture. Returns the fitted scale.
pub(super) fn open_sample_preview(app: &mut App, ctx: &egui::Context) -> f32 {
    app.attach(ctx);
    render(app, ctx);
    let (photo, _) = sample_files(app);
    let uri = crate::util::image_uri(&photo);
    app.actions.push(crate::model::Action::PreviewImage {
        card: None,
        path: photo,
        chat: crate::demo::SAMPLES[0].id.to_owned(),
        message: "ada-photo".to_owned(),
    });
    for _ in 0..200 {
        render(app, ctx);
        if matches!(
            ctx.try_load_texture(
                &uri,
                egui::TextureOptions::default(),
                egui::SizeHint::default(),
            ),
            Ok(egui::load::TexturePoll::Ready { .. })
        ) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    render(app, ctx);
    app.image_preview.as_ref().unwrap().scale()
}

/// Runs one frame and returns where the preview drew its picture.
pub(super) fn preview_frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::Rect {
    picture_rect(&frame_sized(app, ctx, 780.0, events))
}

/// The largest textured shape: the chat behind shows the same file smaller.
pub(super) fn picture_rect(shapes: &[egui::epaint::ClippedShape]) -> egui::Rect {
    shapes
        .iter()
        .filter(|clipped| clipped.shape.texture_id() != egui::TextureId::default())
        .map(|clipped| clipped.shape.visual_bounding_rect())
        .max_by(|a, b| a.area().total_cmp(&b.area()))
        .expect("the preview draws its picture")
}

/// Moves the pointer to `pos` and turns the wheel with `modifiers` held;
/// egui smooths the notch over several frames, so this runs until it has
/// all arrived.
pub(super) fn wheel_at(
    app: &mut App,
    ctx: &egui::Context,
    pos: egui::Pos2,
    unit: egui::MouseWheelUnit,
    delta: f32,
    modifiers: egui::Modifiers,
) {
    preview_frame(
        app,
        ctx,
        vec![
            egui::Event::ModifiersChanged(modifiers),
            egui::Event::PointerMoved(pos),
            egui::Event::MouseWheel {
                unit,
                delta: egui::vec2(0.0, delta),
                modifiers,
                phase: egui::TouchPhase::Move,
            },
        ],
    );
    for _ in 0..40 {
        preview_frame(app, ctx, vec![]);
    }
}

pub(super) fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

pub(super) fn double_click_at(app: &mut App, ctx: &egui::Context, pos: egui::Pos2) {
    preview_frame(
        app,
        ctx,
        vec![egui::Event::PointerMoved(pos), primary(pos, true)],
    );
    preview_frame(app, ctx, vec![primary(pos, false)]);
    preview_frame(app, ctx, vec![primary(pos, true)]);
    preview_frame(app, ctx, vec![primary(pos, false)]);
    render(app, ctx);
}

/// A chat of `count` short text messages, alternating sides from an
/// outgoing first one, opened and drawn at its end.
pub(super) fn sweep_chat(count: u32) -> (App, egui::Context, String) {
    let mut app = app();
    let chat = sample_ids()[0].to_owned();
    app.conversations.get_mut(&chat).unwrap().messages = (0..count)
        .map(|i| {
            message(
                &chat,
                &format!("m{i:03}"),
                i % 2 == 0,
                1_700_000_000 + i64::from(i),
                Content::text(format!("message number {i}")),
            )
        })
        .collect();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    render(&mut app, &ctx);
    (app, ctx, chat)
}

pub(super) fn drawn_rect(ctx: &egui::Context, chat: &str, message: &str, part: &str) -> egui::Rect {
    let id = crate::ui::conversation::bubble_id(chat, message).with(part);
    ctx.data(|data| data.get_temp::<egui::Rect>(id))
        .unwrap_or_else(|| panic!("{message} is on screen"))
}

/// A point in the empty strip beside a message's bubble.
pub(super) fn beside(ctx: &egui::Context, chat: &str, message: &str, from_me: bool) -> egui::Pos2 {
    let rect = drawn_rect(ctx, chat, message, "rect");
    let x = if from_me {
        rect.left() - 100.0
    } else {
        rect.right() + 100.0
    };
    // Where the strip took input last, which a history still settling
    // may have moved from the bubble's last rect.
    let row = ctx
        .read_response(crate::ui::conversation::bubble_id(chat, message).with("row"))
        .map_or(rect, |row| row.rect);
    egui::pos2(x, row.center().y)
}

pub(super) fn selected_ids(app: &App) -> Vec<String> {
    app.selection
        .as_ref()
        .map(|(_, ids)| ids.clone())
        .unwrap_or_default()
}

pub(super) fn text_selected(ctx: &egui::Context) -> bool {
    ctx.plugin_opt::<egui::text_selection::LabelSelectionState>()
        .is_some_and(|plugin| plugin.lock().has_selection())
}

/// Where every copy of a label landed in the last frame.
pub(super) fn painted_label_centers(ctx: &egui::Context, needle: &str) -> Vec<egui::Pos2> {
    let mut found = Vec::new();
    let layers: Vec<_> = ctx.memory(|memory| memory.layer_ids().collect());
    for layer in layers {
        let transform = ctx.layer_transform_to_global(layer).unwrap_or_default();
        ctx.graphics(|graphics| {
            if let Some(list) = graphics.get(layer) {
                for clipped in list.all_entries() {
                    if let egui::Shape::Text(text) = &clipped.shape
                        && text.galley.text() == needle
                    {
                        let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                        found.push(transform * rect.center());
                    }
                }
            }
        });
    }
    found
}

/// Where a label landed in the last frame, read from the shapes egui
/// still holds for this pass.
pub(super) fn painted_label_center(ctx: &egui::Context, needle: &str) -> Option<egui::Pos2> {
    let mut found = None;
    let layers: Vec<_> = ctx.memory(|memory| memory.layer_ids().collect());
    for layer in layers {
        let transform = ctx.layer_transform_to_global(layer).unwrap_or_default();
        ctx.graphics(|graphics| {
            if let Some(list) = graphics.get(layer) {
                for clipped in list.all_entries() {
                    if let egui::Shape::Text(text) = &clipped.shape
                        && text.galley.text() == needle
                    {
                        let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                        found = Some(transform * rect.center());
                    }
                }
            }
        });
    }
    found
}

/// One frame with AccessKit on; returns (label, role, centre) per node.
pub(super) fn accessible_nodes(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::accesskit::Role, egui::Pos2)> {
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
    let scale = ctx.pixels_per_point() as f64;
    output
        .platform_output
        .accesskit_update
        .map(|tree| {
            tree.nodes
                .iter()
                .filter_map(|(_, node)| {
                    let label = node.label().or_else(|| node.value())?.to_owned();
                    let bounds = node.bounds()?;
                    let centre = egui::pos2(
                        ((bounds.x0 + bounds.x1) / 2.0 / scale) as f32,
                        ((bounds.y0 + bounds.y1) / 2.0 / scale) as f32,
                    );
                    Some((label, node.role(), centre))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The label of the node with keyboard focus, as a screen reader gets it.
pub(super) fn focused_label(app: &mut App, ctx: &egui::Context) -> Option<String> {
    let tree = tree_after(app, ctx, None);
    node(&tree, tree.focus).and_then(|node| node.label().map(str::to_owned))
}

/// Down through an open menu until the item named `label` has focus.
pub(super) fn walk_menu_to(app: &mut App, ctx: &egui::Context, label: &str) {
    for _ in 0..30 {
        if focused_label(app, ctx).as_deref() == Some(label) {
            return;
        }
        press_key(app, ctx, egui::Key::ArrowDown, egui::Modifiers::NONE);
    }
    panic!("no menu item {label}");
}

/// Chooses the open menu's item named `label` from the keys: down to it,
/// then Enter.
pub(super) fn choose_menu_item(app: &mut App, ctx: &egui::Context, label: &str) {
    walk_menu_to(app, ctx, label);
    press_key(app, ctx, egui::Key::Enter, egui::Modifiers::NONE);
    render(app, ctx);
}

/// Clicks the centre of the menu entry named `label` and returns what the
/// frames asked the platform to do.
pub(super) fn click_entry(app: &mut App, ctx: &egui::Context, label: &str) -> Vec<egui::OutputCommand> {
    let nodes = accessible_nodes(app, ctx, Vec::new());
    // A card's own button rows carry the same names: the entry is the one
    // that is not at a row's place, in the menu's layer above the chat.
    let rows: Vec<egui::Pos2> = (0..8usize)
        .filter_map(|index| {
            ctx.data(|data| {
                data.get_temp::<egui::Rect>(
                    crate::ui::conversation::bubble_id(SAMPLES[0].id, "interactive-card")
                        .with(("interactive-button", index)),
                )
            })
        })
        .map(|rect| rect.center())
        .collect();
    let (_, _, pos) = nodes
        .iter()
        .find(|(name, _, pos)| {
            name == label
                && !rows.iter().any(|row| row.distance(*pos) < 1.0)
                && ctx
                    .layer_id_at(*pos)
                    .is_some_and(|layer| layer.order == egui::Order::Foreground)
        })
        .unwrap_or_else(|| panic!("no menu entry named {label}"))
        .clone();
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut commands = Vec::new();
    for events in [
        vec![egui::Event::PointerMoved(pos), press(true)],
        vec![press(false)],
        // The app applies the click's actions at the start of a frame.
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
        commands.extend(output.platform_output.commands);
    }
    commands
}

/// Pushes `count` short synthetic messages onto the open sample chat so
/// its message list needs several pages to scroll through.
pub(super) fn lengthen_chat(app: &mut App, chat: &str, count: i32, prefix: &str) {
    let when = crate::util::now();
    let conversation = app.conversations.get_mut(chat).expect("open chat");
    for n in 0..count {
        conversation.messages.push(message(
            chat,
            &format!("{prefix}-{n}"),
            n % 2 == 0,
            when - i64::from(count - n),
            Content::text(format!("Line {n}")),
        ));
    }
}

/// Goes to the top and back to the end, so every row has been measured.
/// A page step also carries the offset along with rows above the
/// viewport that grow when first measured, so exact offset checks need
/// them measured first.
pub(super) fn measure_all_rows(app: &mut App, ctx: &egui::Context) {
    for end in [egui::Key::Home, egui::Key::End] {
        frame_with(app, ctx, vec![key(end, egui::Modifiers::NONE)]);
        settle_key_scroll(app, ctx);
    }
}

/// The open chat's message list scroll offset and viewport height, as
/// stashed by `conversation::scroll_metrics_id`.
pub(super) fn scroll_metrics(ctx: &egui::Context, chat: &str) -> (f32, f32) {
    ctx.data(|data| data.get_temp(crate::ui::conversation::scroll_metrics_id(&chat.to_owned())))
        .expect("the message list has drawn")
}

/// Inserts a voted poll at `index`, whose "Show votes" button is a real
/// focusable control inside its bubble's rect (a message bubble itself
/// uses `Sense::CLICK`, which egui never focuses).
pub(super) fn insert_poll_message(app: &mut App, chat: &str, index: usize, id: &str, when: i64) {
    let conversation = app.conversations.get_mut(chat).expect("open chat");
    let poll = message(
        chat,
        id,
        false,
        when,
        Content::Poll {
            question: "Pizza tonight?".into(),
            options: vec!["Yes".into(), "No".into()],
            state: crate::model::PollState {
                voters: 1,
                ..Default::default()
            },
        },
    );
    conversation.messages.insert(index, poll);
}

/// Gives a poll's "Show votes" button keyboard focus, the way real Tab
/// navigation does (see `track_keyboard_focus` in `ui/mod.rs`).
pub(super) fn focus_bubble(ctx: &egui::Context, chat: &str, message_id: &str) {
    let target = crate::ui::conversation::bubble_id(chat, message_id).with("poll-results");
    ctx.data_mut(|data| data.insert_temp(crate::theme::keyboard_focus_id(), true));
    ctx.memory_mut(|memory| memory.request_focus(target));
}

/// Presses a plain key, then lets one more frame run so the key scroll
/// it queued starts and moves part of the way.
pub(super) fn press_and_step(app: &mut App, ctx: &egui::Context, key_pressed: egui::Key) {
    frame_with(app, ctx, vec![key(key_pressed, egui::Modifiers::NONE)]);
    render(app, ctx);
}

/// A chat long enough to scroll, open, whose contact is typing below its
/// newest message, its message list focused from the keys, and the
/// sender for the backend's events.
pub(super) fn typing_long_chat() -> (
    App,
    egui::Context,
    String,
    std::sync::mpsc::Sender<crate::backend::Event>,
) {
    let root = tempfile::Builder::new()
        .prefix("whatsappbro-demo-")
        .tempdir()
        .unwrap();
    let (mut app, events) = App::headless(AppDirs::under(root.path()), Settings::default());
    ROOTS.with(|roots| roots.borrow_mut().push(root));
    populate(&mut app);
    let ctx = egui::Context::default();
    app.attach(&ctx);
    // As with a screen reader attached, the case these keys are for.
    ctx.enable_accesskit();
    let chat = sample_ids()[0].to_owned();
    assert_eq!(app.open_chat.as_deref(), Some(chat.as_str()));
    lengthen_chat(&mut app, &chat, 60, "true-bottom");
    // The contact types for the whole test. The bubble goes away
    // `TYPING_TIMEOUT` after this instant by the wall clock, and a loaded
    // parallel run can take longer than that, dropping the bubble between
    // two measurements. An instant an hour ahead keeps it drawn however
    // long the run takes: the age of a later instant saturates to zero.
    app.typing.insert(
        chat.clone(),
        vec![(
            chat.clone(),
            crate::model::ChatActivity::Typing,
            std::time::Instant::now() + std::time::Duration::from_secs(3600),
        )],
    );
    render(&mut app, &ctx);
    press_key(&mut app, &ctx, egui::Key::Num2, messages_shortcut());
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(crate::ui::conversation::messages_list_id(&chat)),
        "Alt+2 focused the message list"
    );
    (app, ctx, chat, events)
}

/// Whether the floating return-to-bottom button is drawn, found by its
/// name in the accessibility tree.
pub(super) fn return_to_bottom_shown(app: &mut App, ctx: &egui::Context) -> bool {
    tree_after(app, ctx, None).nodes.iter().any(|(_, node)| {
        node.role() == egui::accesskit::Role::Button && node.label() == Some("Newest message")
    })
}

/// Where the pointer's return-to-bottom button takes the list: the same
/// action as its click, from the offset the keys left.
pub(super) fn offset_after_the_button(app: &mut App, ctx: &egui::Context, chat: &str) -> f32 {
    app.actions.push(crate::model::Action::ScrollToBottom);
    settle_key_scroll(app, ctx);
    scroll_metrics(ctx, chat).0
}

/// Arrows the list's cursor up past the top of the view and back down
/// to the message before the newest, as a reader does: each step down
/// shows its message at the view's lower edge, short of the newest
/// message and the typing bubble below it.
pub(super) fn short_of_the_end(app: &mut App, ctx: &egui::Context, chat: &str) {
    for _ in 0..25 {
        press_key(app, ctx, egui::Key::ArrowUp, egui::Modifiers::NONE);
    }
    settle_key_scroll(app, ctx);
    assert!(!app.at_bottom, "Up left the end");
    for _ in 0..24 {
        press_key(app, ctx, egui::Key::ArrowDown, egui::Modifiers::NONE);
    }
    settle_key_scroll(app, ctx);
    let messages = &app.conversations[chat].messages;
    assert_eq!(
        app.message_cursor.get(chat),
        Some(&messages[messages.len() - 2].id)
    );
    assert!(!app.at_bottom, "set up short of the end");
    assert!(
        return_to_bottom_shown(app, ctx),
        "the button is drawn, and named, away from the end"
    );
}

/// The view is where the return-to-bottom button would take it, with
/// the list's cursor on the newest message.
pub(super) fn at_the_true_bottom(app: &mut App, ctx: &egui::Context, chat: &str, how: &str) {
    let newest = app.conversations[chat].messages.last().unwrap().id.clone();
    assert_eq!(app.message_cursor.get(chat), Some(&newest), "{how}");
    assert!(app.at_bottom, "{how} reached the end");
    assert!(
        !return_to_bottom_shown(app, ctx),
        "{how}: no button at the end"
    );
    let (offset, _) = scroll_metrics(ctx, chat);
    let button = offset_after_the_button(app, ctx, chat);
    assert!(
        (button - offset).abs() < 0.5,
        "{how} left the view at {offset}, the button at {button}: short of the typing bubble"
    );
}

/// Runs one frame with input events at an explicit input time.
pub(super) fn frame_at(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>, time: f64) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 780.0),
            )),
            time: Some(time),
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
}

/// Runs `frames` frames 1/60 s apart, each with `events`, and returns
/// the message list offset after each.
pub(super) fn frames_at_60(
    app: &mut App,
    ctx: &egui::Context,
    chat: &str,
    time: &mut f64,
    frames: usize,
    events: &[egui::Event],
) -> Vec<f32> {
    (0..frames)
        .map(|_| {
            *time += 1.0 / 60.0;
            frame_at(app, ctx, events.to_vec(), *time);
            scroll_metrics(ctx, chat).0
        })
        .collect()
}

/// Opens a chat with one text and one deleted message, double-clicks the
/// point chosen from the named bubble's rect and its body, and returns the
/// message being replied to.
pub(super) fn reply_after_double_click(
    id: &str,
    point: impl Fn(egui::Rect, Option<egui::Rect>) -> egui::Pos2,
) -> Option<String> {
    let mut app = app();
    let chat = sample_ids()[0].to_owned();
    app.conversations.get_mut(&chat).unwrap().messages = vec![
        message(&chat, "text", false, 100, Content::text("Double-click me")),
        message(&chat, "gone", false, 200, Content::Revoked),
    ];
    let ctx = egui::Context::default();
    app.attach(&ctx);
    for _ in 0..3 {
        render(&mut app, &ctx);
    }
    let key = crate::ui::conversation::bubble_id(&chat, id);
    let rect = ctx
        .data(|data| data.get_temp::<egui::Rect>(key.with("rect")))
        .expect("the bubble is on screen");
    let body = ctx.data(|data| data.get_temp::<egui::Rect>(key.with("body")));
    let pos = point(rect, body);
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for events in [
        vec![egui::Event::PointerMoved(pos), press(true)],
        vec![press(false)],
        vec![press(true)],
        vec![press(false)],
        vec![],
    ] {
        frame_with(&mut app, &ctx, events);
    }
    app.reply_to.map(|target| target.id)
}

/// Whether AccessKit reports the button with this label as disabled.
pub(super) fn button_disabled(app: &mut App, ctx: &egui::Context, label: &str) -> bool {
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
    let tree = output
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    tree.nodes
        .iter()
        // The composer field is also labelled "Message"; match buttons only.
        .find(|(_, node)| {
            node.role() == egui::accesskit::Role::Button && node.label() == Some(label)
        })
        .unwrap_or_else(|| panic!("no {label} button"))
        .1
        .is_disabled()
}

/// Checks that the group context menu opens the sender draft without dispatching a message.
#[test]
pub(super) fn the_group_menu_opens_a_private_reply_without_sending() {
    for light in [false, true] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = app();
        apply_flags(
            &mut app,
            Some(if light {
                "private-reply-menu,light"
            } else {
                "private-reply-menu"
            }),
        );
        app.attach(&ctx);
        render(&mut app, &ctx);
        app.backend.record_demo_commands();
        let original = app
            .conversations
            .get(SAMPLES[1].id)
            .unwrap()
            .message("group-photo")
            .unwrap()
            .clone();
        let nodes = accessible_nodes(&mut app, &ctx, Vec::new());
        let (_, _, position) = nodes
            .iter()
            .find(|(label, _, _)| label == "Reply privately")
            .expect("the group menu offers private replies");
        let position = *position;
        let press = |pressed| egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        accessible_nodes(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(position), press(true)],
        );
        accessible_nodes(&mut app, &ctx, vec![press(false)]);
        render(&mut app, &ctx);
        assert_eq!(app.open_chat.as_deref(), Some(original.sender.as_str()));
        assert_eq!(
            app.reply_to.as_ref().unwrap().chat.as_deref(),
            Some(SAMPLES[1].id)
        );
        assert!(
            ctx.data(
                |data| data.get_temp::<egui::Rect>(crate::ui::conversation::reply_strip_id())
            )
            .is_some(),
            "the source-group quote remains visible in the DM"
        );
        assert!(
            !app.backend
                .take_demo_commands()
                .iter()
                .any(|command| matches!(command, crate::backend::Command::SendText { .. })),
            "opening the private reply sends nothing"
        );
    }
}
/// Checks that evicting a source page keeps the private quote target rather than silently clearing it.
#[test]
pub(super) fn a_private_reply_keeps_its_quote_when_the_source_page_is_missing() {
    let ctx = egui::Context::default();
    let mut app = app();
    apply_flags(&mut app, Some("private-reply"));
    app.attach(&ctx);
    render(&mut app, &ctx);
    let target = app.reply_to.clone().unwrap();
    app.conversations.remove(target.chat.as_ref().unwrap());
    render(&mut app, &ctx);
    assert_eq!(app.reply_to, Some(target));
}

/// A locked group's cached quote must not appear in the direct-chat composer.
#[test]
pub(super) fn a_private_reply_hides_cached_locked_source_content() {
    for theme in [
        "private-reply-locked-source",
        "private-reply-locked-source,light",
    ] {
        let ctx = egui::Context::default();
        let mut app = app();
        apply_flags(&mut app, Some(theme));
        let target = app.reply_to.clone().unwrap();
        let source = target.chat.as_ref().unwrap();
        let original = app
            .conversations
            .get_mut(source)
            .unwrap()
            .messages
            .iter_mut()
            .find(|message| message.id == target.id)
            .unwrap();
        original.content = Content::text("Hidden source fixture sentinel");
        original.sender_name = Some("Hidden sender fixture sentinel".into());
        app.attach(&ctx);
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
        let mut stack: Vec<_> = output.shapes.iter().map(|shape| &shape.shape).collect();
        let mut texts = Vec::new();
        while let Some(shape) = stack.pop() {
            match shape {
                egui::Shape::Text(text) => texts.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => stack.extend(shapes),
                _ => {}
            }
        }
        assert!(
            texts
                .iter()
                .any(|text| text == "Original group message unavailable"),
            "{texts:?}"
        );
        assert!(!texts.iter().any(|text| text.contains("fixture sentinel")));
        assert_eq!(app.reply_to, Some(target));
    }
}
