
pub(super) use super::*;
pub(super) use crate::backend::{Backend, Event, LinkStatus, Refusal, Unsent};
pub(super) use crate::model::{ChatFilter, Contact, InfoView, Label, SidebarDisplayMode};
pub(super) use crate::settings::ThemeChoice;
pub(super) use crate::model::{ChatKind, Content, Dialog, Media, MediaState, ReplyTarget, ToastKind};


pub(super) fn composer_undo_boundary_frame(
    app: &mut App,
    ctx: &egui::Context,
    time: f64,
    events: Vec<egui::Event>,
) {
    let id = egui::Id::new("composer-text");
    ctx.memory_mut(|memory| memory.request_focus(id));
    if time == 0.0 {
        app.attach(ctx);
    }
    app.link = crate::backend::LinkStatus::Connected;
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 780.0),
            )),
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
}

pub(super) fn composer_undo_key() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Z,
        physical_key: Some(egui::Key::Z),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }
}

pub(super) fn app() -> App {
    let root = std::env::temp_dir().join(format!("whatsappbro-app-{}", std::process::id()));
    App::headless(AppDirs::under(&root), Settings::default()).0
}

/// Two accounts sharing `chat`: the first on screen, with `chat` opened
/// and Settings over it, and the second's event channel.
pub(super) fn two_accounts_on_settings(
    directory: &std::path::Path,
    chat: &str,
) -> (App, std::sync::mpsc::Sender<crate::backend::Event>) {
    let ctx = egui::Context::default();
    let dirs = AppDirs::under(directory);
    let mut app = App::headless(dirs.clone(), Settings::default()).0;
    let (second, events) = Account::detached(
        &dirs,
        AccountId::parse("2").unwrap(),
        crate::settings::AccountSettings::default(),
    )
    .unwrap();
    app.accounts.push(second);
    app.active = 0;
    app.chats.push(Chat::new(chat.into(), "Ada".into()));
    app.accounts[1]
        .chats
        .push(Chat::new(chat.into(), "Ada".into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::OpenChat(chat.into()));
    app.apply_actions(&ctx);
    app.actions.push(Action::Open(Page::Settings));
    app.apply_actions(&ctx);
    (app, events)
}

/// The recipients of each forward the app asked for, skipping the
/// forwarding-limit questions that opening the dialog sends.
pub(super) fn sent_forwards(
    commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>,
) -> Vec<(String, Vec<String>, Vec<String>)> {
    std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::Forward {
                from_chat,
                messages,
                to_chats,
            } => Some((from_chat, messages, to_chats)),
            _ => None,
        })
        .collect()
}

pub(super) fn forward_dialog(messages: &[&str]) -> Dialog {
    Dialog::Forward {
        chat: "source".into(),
        messages: messages.iter().map(|id| (*id).to_owned()).collect(),
    }
}

/// Two accounts, the second with a recording backend; the first on screen.
pub(super) fn two_accounts(
    directory: &std::path::Path,
) -> (App, tokio::sync::mpsc::UnboundedReceiver<Command>) {
    let dirs = AppDirs::under(directory);
    let mut app = App::headless(dirs.clone(), Settings::default()).0;
    let mut second = Account::detached(
        &dirs,
        AccountId::parse("2").unwrap(),
        crate::settings::AccountSettings::default(),
    )
    .unwrap()
    .0;
    let (backend, commands) = Backend::recording();
    second.backend = backend;
    second.link = LinkStatus::Connected;
    app.accounts.push(second);
    app.active = 0;
    (app, commands)
}

pub(super) fn local_pack(name: &str, dir: &str) -> StickerPack {
    StickerPack {
        name: name.into(),
        dir: PathBuf::from(dir),
        stickers: Vec::new(),
        local: true,
    }
}

pub(super) fn stickers_event(packs: Vec<StickerPack>) -> Event {
    Event::Stickers {
        favorites: Vec::new(),
        packs,
        recent: Vec::new(),
        received: Vec::new(),
        emojis: std::collections::HashMap::new(),
    }
}

pub(super) fn paste_release() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::V,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }
}

pub(super) fn clipboard_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    image: bool,
) -> usize {
    clipboard_frame_with_files(app, ctx, events, None, image).0
}

/// Runs a frame whose clipboard holds `files` and, if `image`, a picture.
/// Returns how often the clipboard and its picture were read.
pub(super) fn clipboard_frame_with_files(
    app: &mut App,
    ctx: &egui::Context,
    mut events: Vec<egui::Event>,
    files: Option<Vec<PathBuf>>,
    image: bool,
) -> (usize, usize) {
    let mut reads = 0;
    let mut image_reads = 0;
    if !events
        .iter()
        .any(|event| matches!(event, egui::Event::ModifiersChanged(_)))
    {
        events.insert(0, egui::Event::ModifiersChanged(egui::Modifiers::COMMAND));
    }
    let mut output = ctx.run_ui(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ui| {
            app.take_clipboard_paste(ui.ctx(), || {
                reads += 1;
                clipboard_contents(
                    || files.clone().ok_or_else(|| "no fixture files".to_owned()),
                    || {
                        image_reads += 1;
                        image
                            .then(|| (2, 2, vec![200; 16]))
                            .ok_or_else(|| "no fixture picture".to_owned())
                    },
                )
                .ok()
            });
            ui.add(
                egui::TextEdit::singleline(&mut app.composer)
                    .id(egui::Id::new("composer-text")),
            );
            app.apply_actions(ui.ctx());
        },
    );
    output.textures_delta.clear();
    (reads, image_reads)
}

pub(super) fn clipboard_app() -> (App, egui::Context) {
    let mut app = app();
    app.open_chat = Some("fixture".into());
    app.chats
        .push(Chat::new("fixture".into(), "Fixture".into()));
    app.composer = "caption".into();
    let ctx = egui::Context::default();
    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("composer-text")));
    clipboard_frame(&mut app, &ctx, vec![], false);
    (app, ctx)
}

/// Runs clipboard frames at the given input times, returning how often
/// the clipboard was read.
pub(super) fn timed_clipboard_frames(
    app: &mut App,
    ctx: &egui::Context,
    frames: Vec<(f64, Vec<egui::Event>)>,
) -> usize {
    let mut reads = 0;
    for (time, events) in frames {
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                app.take_clipboard_paste(ui.ctx(), || {
                    reads += 1;
                    Some(ClipboardPaste::Image {
                        width: 2,
                        height: 2,
                        rgba: vec![200; 16],
                    })
                });
            },
        );
        output.textures_delta.clear();
    }
    reads
}

pub(super) fn bare_v_release() -> egui::Event {
    let mut release = paste_release();
    if let egui::Event::Key { modifiers, .. } = &mut release {
        *modifiers = egui::Modifiers::NONE;
    }
    release
}

/// A chat whose album holds `count` pictures.
pub(super) fn app_with_album(count: usize) -> App {
    let mut app = app();
    let chat = "1@s.whatsapp.net".to_owned();
    app.chats.push(Chat::new(chat.clone(), "Ada".into()));
    app.viewer_media = (0..count)
        .map(|index| crate::model::MediaItem {
            card: None,
            id: format!("m{index}"),
            timestamp: index as i64,
            video: false,
            path: Some(PathBuf::from(format!("/fixture/{index}.png"))),
            thumbnail: None,
        })
        .collect();
    app.viewer_media_chat = Some(chat);
    app
}

/// Opens the viewer on one item of that album.
pub(super) fn open_viewer(app: &mut App, index: usize) {
    app.image_preview = Some(PreviewState::new(
        Some(PathBuf::from(format!("/fixture/{index}.png"))),
        "1@s.whatsapp.net".into(),
        format!("m{index}"),
    ));
}

pub(super) fn label(id: &str, name: &str) -> Label {
    Label {
        id: id.to_owned(),
        name: name.to_owned(),
        color_hex: "#3b82f6".to_owned(),
        created_at: 1,
    }
}

pub(super) fn labeled(id: &str, unread: u32, labels: &[&str]) -> Chat {
    let mut chat = Chat::new(id.to_owned(), id.to_owned());
    chat.unread = unread;
    chat.labels = labels.iter().map(|label| (*label).to_owned()).collect();
    chat.last_activity = i64::from(unread) + 1;
    chat
}

/// One pinned row, as the archive hands it over.
pub(super) fn pinned_row(chat: &str, id: &str) -> crate::archive::Pinned {
    crate::archive::Pinned {
        chat: chat.to_owned(),
        id: id.to_owned(),
        pinned_at: 1,
        expires_at: i64::MAX,
        text: format!("message {id}"),
        from_me: false,
        sent_at: 1,
        pinner: crate::archive::Pinner {
            by_me: true,
            sender: String::new(),
        },
    }
}

/// Builds a synthetic voice message fixture without reading the user archive.
pub(super) fn voice(chat: &str, id: &str, timestamp: i64, path: Option<&str>) -> Message {
    let mut row = message(chat, id, timestamp);
    row.content = Content::Audio {
        media: Media {
            mime: "audio/ogg".into(),
            size: 1,
            width: None,
            height: None,
            album: None,
            path: path.map(PathBuf::from),
            state: MediaState::Idle,
        },
        seconds: Some(3),
        voice_note: true,
        waveform: Vec::new(),
    };
    row
}

pub(super) fn message(chat: &str, id: &str, timestamp: i64) -> Message {
    Message {
        id: id.into(),
        chat: chat.into(),
        sender: chat.into(),
        sender_name: None,
        from_me: false,
        timestamp,
        content: Content::text(id),
        status: Delivery::None,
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

/// Builds a synthetic send refusal without accessing the user archive.
pub(super) fn refused(chat: &str, quoting: Option<&str>, unsent: Unsent, reason: Refusal) -> Event {
    Event::SendRefused {
        chat: chat.into(),
        quoting: quoting.map(crate::model::ReplyTarget::from),
        unsent,
        reason,
    }
}

pub(super) fn error_toasts(app: &App) -> Vec<String> {
    app.toasts
        .iter()
        .filter(|toast| toast.kind == ToastKind::Error)
        .map(|toast| toast.message.clone())
        .collect()
}

pub(super) const PREVIEW_CHAT: &str = "fixture@s.whatsapp.net";
pub(super) const PREVIEW_URL: &str = "https://ex.com/a";

/// An app with [`PREVIEW_CHAT`] open, on a backend that records
/// commands and delivers the events the test sends.
pub(super) fn composer_preview_app() -> (
    App,
    tokio::sync::mpsc::UnboundedReceiver<Command>,
    std::sync::mpsc::Sender<Event>,
) {
    let mut app = app();
    let (backend, commands, events) = Backend::recording_with_events();
    app.backend = backend;
    app.chats
        .push(Chat::new(PREVIEW_CHAT.into(), "Fixture".into()));
    app.open_chat = Some(PREVIEW_CHAT.into());
    (app, commands, events)
}

pub(super) fn composed_preview(url: &str) -> crate::model::ComposedPreview {
    crate::model::ComposedPreview {
        preview: crate::model::LinkPreview {
            url: url.into(),
            title: Some("Fixture title".into()),
            description: Some("Fixture description".into()),
        },
        thumbnail: None,
    }
}

pub(super) fn preview_fetches(
    commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>,
) -> Vec<String> {
    std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::FetchLinkPreview { url } => Some(url),
            _ => None,
        })
        .collect()
}

/// Types `text` at `at` and lets it rest past the pause.
pub(super) fn rest_on(app: &mut App, text: &str, at: f64) {
    app.composer = text.into();
    app.watch_link_preview(at);
    app.watch_link_preview(at + 0.6);
}

/// Sends the composer the way its Send key does.
pub(super) fn send_composer(app: &mut App) {
    let text = std::mem::take(&mut app.composer);
    app.apply(
        Action::SendText {
            chat: PREVIEW_CHAT.into(),
            text,
            quoting: None,
        },
        &egui::Context::default(),
    );
}

pub(super) fn sent_preview(
    commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>,
) -> Option<Option<crate::model::ComposedPreview>> {
    std::iter::from_fn(|| commands.try_recv().ok()).find_map(|command| match command {
        Command::SendText { preview, .. } => Some(preview),
        _ => None,
    })
}

/// The listings the info panel asked the worker for: each chat and the
/// request it carries.
pub(super) fn media_requests(
    commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>,
) -> Vec<(String, u64)> {
    std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::ListChatShared { chat, request } => Some((chat, request)),
            _ => None,
        })
        .collect()
}

/// The worker's answer to `request`, listing `ids` as the pictures of
/// `chat`.
pub(super) fn media_listing(request: u64, chat: &str, ids: &[&str]) -> Event {
    Event::ChatShared {
        request,
        result: Ok(crate::model::ChatMedia {
            chat: chat.into(),
            media: ids.iter().map(|id| message(chat, id, 1)).collect(),
            ..Default::default()
        }),
    }
}

/// Delivers one event through the app's channel.
pub(super) fn events_for(app: &mut App, event: Event) {
    let (backend, events) = Backend::detached();
    let recording = std::mem::replace(&mut app.backend, backend);
    events.send(event).unwrap();
    app.handle_events();
    app.backend = recording;
}

pub(super) fn group_chat(members: usize) -> Chat {
    let mut chat = Chat::new("123@g.us".into(), "Group".into());
    chat.participants = (0..members)
        .map(|index| format!("{index}@s.whatsapp.net"))
        .collect();
    chat
}

mod part_1;
mod part_2;
mod part_3;
mod part_4;
mod part_5;
mod part_6;
mod part_7;
mod part_8;
#[cfg(test)]
mod native_clipboard_tests;
#[cfg(test)]
mod name_tests;
#[cfg(test)]
mod app_lock_tests;
