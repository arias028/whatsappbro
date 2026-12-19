//! Channel bridge between the UI and asynchronous runtime.
//!
//! A dedicated tokio runtime owns the WhatsApp connection, archive, and media
//! work. Commands and events cross channels, and events wake the UI.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::model::{
    Chat, ChatActivity, ChatId, Contact, Gif, GifError, GifPage, Message, PollDraft, StickerPack,
    StorageStats,
};
use crate::paths::AccountDirs;

pub(crate) mod picture_edit;

// Re-exported so the picker can detect pasted Signal pack links.
mod read_sync;
pub(crate) mod sticker_import;
mod sticker_maker;
pub(crate) mod sticker_store;
mod worker;
pub use worker::{PINNED_CHATS, PLUS_PINNED_CHATS, host_owned_presence};

/// Result of a deletion request, without protocol errors crossing the bridge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageRemovalOutcome {
    Accepted,
    /// The library cannot establish whether the write was accepted.
    Uncertain,
}

/// Phone-link state.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkStatus {
    Starting,
    /// Waiting for QR scanning or pairing-code acceptance.
    Unlinked {
        qr: Option<String>,
        pair_code: Option<String>,
        pairing_phone: Option<String>,
    },
    Connecting,
    Connected,
    /// Connection dropped and automatic reconnection is active.
    Disconnected {
        reason: String,
    },
    /// Device unlinked by the phone.
    LoggedOut,
    Failed(String),
}

impl LinkStatus {
    pub fn is_connected(&self) -> bool {
        matches!(self, Self::Connected)
    }

    /// Stable, non-sensitive description suitable for the desktop log.
    pub(crate) fn log_label(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Unlinked { .. } => "unlinked",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Disconnected { .. } => "disconnected",
            Self::LoggedOut => "logged out",
            Self::Failed(_) => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LinkStatus;

    /// Quitting stops waiting for a runtime still busy at the deadline,
    /// and waits for one that ends in time.
    #[test]
    fn quitting_waits_for_the_runtime_only_until_the_deadline() {
        use std::time::{Duration, Instant};
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (mut busy, _) = super::Backend::detached();
        busy.thread = Some(std::thread::spawn(move || {
            let _ = held.recv();
        }));
        assert!(!busy.wait_for_shutdown(Instant::now() + Duration::from_millis(50)));
        release.send(()).unwrap();

        let (mut done, _) = super::Backend::detached();
        done.thread = Some(std::thread::spawn(|| {}));
        assert!(done.wait_for_shutdown(Instant::now() + Duration::from_secs(60)));
        let (mut never_started, _) = super::Backend::detached();
        assert!(never_started.wait_for_shutdown(Instant::now()));
    }

    #[test]
    fn backend_waits_for_window_acknowledgement_before_touching_storage() {
        let directory = tempfile::tempdir().unwrap();
        let dirs = crate::paths::AppDirs::under(directory.path());
        let mut backend = super::Backend::spawn(dirs.as_account(), super::Waker::default());
        assert!(!dirs.session_db().exists());
        assert!(!dirs.archive_db().exists());
        // Closing before a first frame must cancel startup without connecting
        // or hanging while joining the waiting worker.
        backend.shutdown();
        assert!(!dirs.session_db().exists());
        assert!(!dirs.archive_db().exists());
    }

    #[test]
    fn link_logs_redact_pairing_credentials() {
        let qr = "qr-payload-that-links-an-account";
        let code = "12345678";
        let phone = "573001234567";
        let status = LinkStatus::Unlinked {
            qr: Some(qr.into()),
            pair_code: Some(code.into()),
            pairing_phone: Some(phone.into()),
        };

        // The previous Debug formatting leaked every field into whatsappbro.log.
        let previous = format!("link: {status:?}");
        assert!(previous.contains(qr));
        assert!(previous.contains(code));
        assert!(previous.contains(phone));

        let current = format!("link: {}", status.log_label());
        assert_eq!(current, "link: unlinked");
        assert!(!current.contains(qr));
        assert!(!current.contains(code));
        assert!(!current.contains(phone));
    }
}

/// Oldest loaded message timestamp and id used as a page boundary.
pub type PageKey = (i64, String);

#[derive(Clone, Debug)]
pub struct CreatedPoll {
    pub id: String,
    pub secret: Vec<u8>,
    pub creator: String,
    pub recipients: Vec<String>,
}

/// An attachment's place in its chat's line of sends.
/// Emits `Event::UploadEnded` once dropped, so an upload bubble stays visible
/// until `Worker::outbound` archives its real message or the upload aborts.
#[derive(Debug)]
pub struct UploadEnd {
    pub id: u64,
    pub events: std::sync::mpsc::Sender<Event>,
    pub waker: Waker,
}

impl Drop for UploadEnd {
    fn drop(&mut self) {
        let _ = self.events.send(Event::UploadEnded { id: self.id });
        self.waker.wake();
    }
}

#[derive(Debug)]
pub struct SendTurn {
    /// Resolved once the attachment has gone out or failed, so the next one
    /// may follow it.
    pub done: tokio::sync::oneshot::Sender<()>,
    /// The linked session it was staged in: after a sign-out it is dropped,
    /// never archived or sent from the account linked next.
    pub generation: u64,
    /// Settles this attachment's send against the reader's cancel.
    pub gate: crate::model::UploadGate,
    /// Held until `outbound` archives the message so there is no gap between
    /// the uploading placeholder and the archived message.
    pub upload_end: Option<UploadEnd>,
}

mod commands;
pub use commands::Command;

#[derive(Debug)]
pub enum Event {
    Blocklist {
        state: crate::blocking::Blocklist,
        error: Option<crate::blocking::Failure>,
    },
    /// Apply a privacy-id mapping together with its chat locks and blocklist.
    BlocklistMapped {
        from: ChatId,
        to: ChatId,
        chats: Vec<Chat>,
        state: crate::blocking::Blocklist,
    },
    /// The phone's "Disable link previews", sent at start and on every change.
    LinkPreviewsDisabled(bool),
    /// What the page at `url` says about itself, or `None` when it said nothing.
    LinkPreview {
        url: String,
        preview: Option<crate::model::ComposedPreview>,
    },
    InteractiveReplyState {
        chat: ChatId,
        message: String,
        pending: bool,
    },
    PollCreated {
        chat: ChatId,
        error: Option<String>,
    },
    /// How many chats these messages may be forwarded to at once: one when
    /// any of them was forwarded many times, as on WhatsApp.
    ForwardLimit {
        from_chat: ChatId,
        messages: Vec<String>,
        limit: usize,
    },
    PollVoted {
        chat: ChatId,
        message: String,
        error: Option<String>,
    },
    Link(LinkStatus),
    /// Linked account identity.
    Me {
        id: String,
        /// Our privacy id (`@lid`), when known.
        lid: Option<String>,
        name: Option<String>,
        about: Option<String>,
    },
    /// Full chat list, newest first.
    Chats(Vec<Chat>),
    /// Muse AI and Meta AI assistants available to this account.
    AiBots {
        bots: Vec<crate::model::AiBot>,
        loading: bool,
        error: Option<String>,
    },
    /// Active (24-hour) WhatsApp Status updates for this account.
    Statuses(Vec<crate::model::StatusItem>),
    /// One status arrived, was viewed, or finished downloading media.
    StatusUpdated(crate::model::StatusItem),
    /// One status was revoked or deleted.
    StatusRemoved(String),
    /// Synced status privacy audience summary.
    StatusPrivacy(crate::model::StatusPrivacySummary),
    /// Whether a new status update is currently being uploaded/posted.
    StatusPosting(bool),
    /// Every label in creation order. Chats carry the labels they wear.
    Labels(Vec<crate::model::Label>),
    /// Unsent text stored for each chat, sent once at startup.
    Drafts(Vec<(ChatId, String)>),
    /// The starred messages of one chat, for the mark in the conversation.
    Stars {
        chat: ChatId,
        ids: Vec<String>,
    },
    /// A star that changed in the archive: one the server accepted for a
    /// click here (`local`), or one made on the phone or another device.
    StarChanged {
        chat: ChatId,
        message: String,
        starred: bool,
        local: bool,
    },
    /// The starred messages, newest star first.
    StarredList(Vec<crate::archive::Starred>),
    /// Messages in one chat matching a search, newest first, echoing the
    /// query and range asked for so a stale answer can be told apart.
    ChatHits {
        chat: ChatId,
        query: String,
        from: Option<i64>,
        until: Option<i64>,
        messages: Vec<Message>,
        /// Whether the archive held more matches than `messages` carries, so
        /// the pane can say so instead of dropping them silently.
        truncated: bool,
    },
    /// One chat's media, documents and links, newest first, for the info
    /// panel, or why they could not be listed.
    ChatShared {
        request: u64,
        result: Result<crate::model::ChatMedia, String>,
    },
    /// What the info panel lists for a chat changed in the archive: a
    /// picture, a video, a document or a linked text was filed, imported,
    /// edited, revoked or deleted, or the chat was cleared.
    ChatSharedChanged(ChatId),
    /// A page of a chat's photos and playable videos, oldest first, answering
    /// `Command::LoadChatMedia` with the `around` it was asked with.
    ChatMedia {
        chat: ChatId,
        around: Option<String>,
        items: Vec<crate::model::MediaItem>,
    },
    ChatUpdated(Box<Chat>),
    /// Active pins of one chat, for the line under its header.
    Pins {
        chat: ChatId,
        items: Vec<crate::archive::Pinned>,
    },
    /// A pin the server accepted, or refused, for one message.
    PinChanged {
        chat: ChatId,
        message: String,
        pinned: bool,
    },
    /// Chat messages in ascending order. `older` prepends them; `complete`
    /// means the archive has no earlier rows.
    Messages {
        chat: ChatId,
        messages: Vec<Message>,
        older: bool,
        complete: bool,
    },
    /// History toward a message (`Command::LoadUntil`) that could not be
    /// read, and why. It ends the chat's wait for older history as an empty
    /// older page does, and is one event so that the replied-message jump
    /// waiting on it says this error alone, never "not found" before it.
    HistoryUnavailable {
        chat: ChatId,
        error: String,
    },
    MessageUpdated(Box<Message>),
    ChatExportProgress {
        request: u64,
        counts: crate::archive::chat_export::Counts,
    },
    ChatExportFinished {
        request: u64,
        result: Result<Option<(PathBuf, crate::archive::chat_export::Counts)>, String>,
    },
    /// The account's media cache as measured, `None` when it could not be
    /// read. `cleared` says the cache was just emptied, so files the
    /// interface still points into it are gone.
    StorageStats {
        stats: Option<StorageStats>,
        token: u64,
        cleared: bool,
    },
    /// Files selected for the composer, to go as documents when `documents`.
    Picked {
        chat: ChatId,
        paths: Vec<PathBuf>,
        documents: bool,
    },
    /// Live incoming message for desktop notification.
    Incoming {
        chat: ChatId,
        message: Box<Message>,
    },
    Contacts(Vec<Contact>),
    /// Message search results with their query, newest first.
    SearchHits {
        query: String,
        messages: Vec<Message>,
    },
    Typing {
        chat: ChatId,
        sender: String,
        activity: Option<ChatActivity>,
    },
    Presence {
        id: String,
        online: bool,
        last_seen: Option<i64>,
    },
    Avatar {
        id: String,
        full: bool,
        path: Option<PathBuf>,
    },
    MessageDeleted {
        chat: ChatId,
        id: String,
    },
    /// A chat was deleted here or on a linked device.
    ChatRemoved {
        chat: ChatId,
    },
    /// A chat's messages were cleared while the chat itself stays.
    ChatCleared {
        chat: ChatId,
        through: i64,
    },
    /// GIF search results or failure.
    Gifs {
        query: String,
        offset: usize,
        request: u64,
        results: Result<GifPage, GifError>,
    },
    /// A GIF result's animated preview finished downloading.
    GifAnimated {
        id: String,
        path: Option<PathBuf>,
    },
    /// A picture chosen for the sticker maker: its file, size, and whether it
    /// has see-through pixels.
    StickerPicture {
        path: PathBuf,
        width: u32,
        height: u32,
        transparent: bool,
    },
    /// Bounded preview pixels; only the UI uploads the texture.
    PicturePreviewReady {
        target: crate::app::AttachmentId,
        image: Option<egui::ColorImage>,
    },
    /// A staged picture's size, so the cropper can open on it.
    PictureInspected {
        target: crate::app::AttachmentId,
        result: Result<(u32, u32), String>,
    },
    /// An edited picture, ready to replace the staged attachment, or why it
    /// could not be written.
    PictureEdited {
        target: crate::app::AttachmentId,
        result: Result<PathBuf, String>,
    },
    /// A shared sticker pack, ready to view, with its publisher; or why it
    /// could not be opened.
    StickerPackPreview(Result<(StickerPack, String), String>),
    /// Favorite stickers, packs, recent stickers, and stickers others sent,
    /// for the picker, with the emojis each sticker is tagged with.
    Stickers {
        favorites: Vec<PathBuf>,
        packs: Vec<StickerPack>,
        recent: Vec<PathBuf>,
        received: Vec<PathBuf>,
        emojis: std::collections::HashMap<PathBuf, Vec<String>>,
    },
    Media {
        card: Option<usize>,
        chat: ChatId,
        message: String,
        result: Result<PathBuf, String>,
    },
    /// How far an attachment download has got, for its ring.
    DownloadProgress {
        chat: ChatId,
        message: String,
        percent: u8,
    },
    /// How far a file being sent has gone out, for the strip above the
    /// composer, and roughly how many seconds the rest takes. The first one,
    /// at 0, comes before it is prepared.
    UploadProgress {
        id: u64,
        gate: crate::model::UploadGate,
        chat: ChatId,
        name: String,
        percent: u8,
        seconds_left: Option<u32>,
        meta: Option<Box<crate::model::UploadMeta>>,
    },
    /// The upload with this id is over, sent or not.
    UploadEnded {
        id: u64,
    },
    /// A motion photo's clip finished downloading, or failed.
    Motion {
        chat: ChatId,
        message: String,
        result: Result<PathBuf, String>,
    },
    /// A sound sticker's audio track finished downloading, or failed.
    StickerAudio {
        chat: ChatId,
        message: String,
        result: Result<PathBuf, String>,
    },
    /// Link-time history sync state.
    Syncing(bool),
    /// Reported history-sync percentage.
    SyncProgress(u32),
    /// Phone-history result. `more` indicates whether another request may help.
    /// `silent` marks a background page the reader did not ask for, which must
    /// not count against the phone's answers.
    OlderFetched {
        chat: ChatId,
        more: bool,
        silent: bool,
    },
    /// Whether account privacy disables direct-chat read receipts.
    ReceiptsPrivacy {
        disabled: bool,
    },
    /// Account privacy snapshot from the phone, or a failed fetch.
    AccountPrivacy {
        values: Vec<(crate::privacy::PrivacyKind, crate::privacy::PrivacyChoice)>,
        failed: bool,
    },
    /// A confirmed SET for one category.
    AccountPrivacySaved {
        kind: crate::privacy::PrivacyKind,
    },
    /// A failed SET.
    AccountPrivacyFailed {
        kind: crate::privacy::PrivacyKind,
    },
    /// How many chats this account may pin: more with WhatsApp Plus.
    PinLimit(usize),
    /// The followed message's receipts, sent when following starts and
    /// whenever one arrives.
    Receipts(crate::model::MessageReceipts),
    /// An audio file chosen for one chat's notifications.
    ChatSoundPicked {
        chat: ChatId,
        path: std::path::PathBuf,
    },
    /// A folder chosen for new downloads.
    DownloadFolderPicked(std::path::PathBuf),
    /// The copy of a chosen wallpaper image, or why it could not be used.
    WallpaperImagePicked(Result<std::path::PathBuf, String>),
    /// An audio file chosen as a notification sound.
    NotificationSoundPicked {
        mention: bool,
        path: std::path::PathBuf,
    },
    /// The group behind an invite link.
    InvitePreview {
        code: String,
        result: Result<crate::model::InviteInfo, String>,
    },
    /// Joining through an invite finished; `pending` means admins must
    /// approve first.
    InviteJoined {
        code: String,
        result: Result<(ChatId, bool), String>,
    },
    /// A picture picked for a group being created, staged as a JPEG.
    NewGroupPicture(Result<std::path::PathBuf, String>),
    /// A group's invite link, or why it could not be had.
    GroupInviteLink {
        chat: ChatId,
        reset: bool,
        result: Result<crate::group_admin::InviteLink, crate::group_admin::Failure>,
    },
    /// `Command::AddGroupMembers` finished.
    GroupMembersAdded {
        chat: ChatId,
        result: Result<crate::group_admin::Added, crate::group_admin::Failure>,
    },
    /// `Command::SetGroupPermission` finished; on success the chat is
    /// already updated.
    GroupPermissionSaved {
        chat: ChatId,
        permission: crate::group_admin::Permission,
        result: Result<(), crate::group_admin::Failure>,
    },
    /// `Command::ChangeGroupMember` finished.
    GroupMemberChanged {
        chat: ChatId,
        member: ChatId,
        change: crate::group_admin::MemberChange,
        result: Result<(), crate::group_admin::Failure>,
    },
    /// `Command::CreateGroup` finished: the group is filed and can open.
    GroupCreated {
        request: u64,
        result: Result<crate::new_group::Created, crate::new_group::CreateFailure>,
    },
    /// Number lookup failed without opening a chat.
    ContactFailed {
        request: u64,
        error: String,
    },
    /// Number lookup succeeded and its chat can open.
    ContactReady {
        request: u64,
        id: String,
        name: Option<String>,
    },
    /// The current call changed state. The UI renders this and nothing else.
    Call(Box<crate::calls::CallUpdate>),
    /// A group call WhatsappBro cannot join while [`crate::calls::GROUP_CALLS_ENABLED`] is off:
    /// ringing (`phase` is `Incoming`), so the window says who is calling and to answer on the
    /// phone, or over, so that word is taken back. It never takes the call screen.
    PhoneOnlyCall(Box<crate::calls::CallUpdate>),
    /// The devices the call screen can offer.
    CallDevices(Box<crate::calls::DeviceList>),
    /// The account's call entries, newest first, for the Calls page.
    CallLog(Vec<Message>),
    /// One video frame for the call screen: our own preview, the peer's picture, or both.
    CallVideo {
        local: Option<Arc<egui::ColorImage>>,
        remote: Option<Arc<egui::ColorImage>>,
        /// Whose picture `remote` is on a group call, by chat id; `None` for the peer of a
        /// one-to-one call.
        from: Option<String>,
    },
    /// Informational toast message.
    Info(String),
    /// A decoded image ready to be written to the clipboard on the interface thread.
    ClipboardImage(Result<crate::model::DecodedImage, String>),
    /// Result of checking GitHub Releases for a newer version.
    UpdateChecked {
        result: Result<Option<crate::updates::Release>, String>,
        manual: bool,
    },
    UpdateSupport(Result<crate::updates::Installation, String>),
    UpdateProgress {
        received: u64,
        total: u64,
    },
    UpdateDownloaded(Result<Box<crate::updates::Prepared>, String>),
    UpdateInstalling(Result<(), String>),
    /// A send was refused before anything left this computer. It returns
    /// what was being sent so the user loses neither text nor a recording.
    SendRefused {
        chat: ChatId,
        quoting: Option<crate::model::ReplyTarget>,
        unsent: Unsent,
        reason: Refusal,
    },
    /// The account folders were deleted after RemoveAccount.
    AccountRemoved,
    ArchiveFailed {
        archived: bool,
        failure: ArchiveFailure,
    },
    Error(String),
    /// A change to a group's name or photo went to WhatsApp (`saving`), or
    /// WhatsApp answered it.
    GroupSaving {
        chat: ChatId,
        saving: bool,
    },
    /// A disappearing-timer change went to WhatsApp (`saving`), or WhatsApp
    /// answered it, for a direct chat or a group. The chat keeps its current
    /// timer until the answer.
    TimerSaving {
        chat: ChatId,
        saving: bool,
    },
}

/// A change to a group's info, as sent to WhatsApp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupEdit {
    /// The new subject.
    Name(String),
    /// The new description, empty when removed.
    Description(String),
    /// A new photo, or none.
    Picture { removed: bool },
    /// The new disappearing-message duration in seconds; zero turns it off.
    Timer(u32),
}

/// WhatsApp's answer to a group management command, read on the runtime and
/// filed by the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupAnswer {
    Link {
        reset: bool,
        result: Result<crate::group_admin::InviteLink, crate::group_admin::Failure>,
    },
    Added(Result<Vec<MemberAnswer>, crate::group_admin::Failure>),
    Permission {
        permission: crate::group_admin::Permission,
        members: bool,
        result: Result<(), crate::group_admin::Failure>,
    },
    Member {
        member: ChatId,
        change: crate::group_admin::MemberChange,
        result: Result<Vec<MemberAnswer>, crate::group_admin::Failure>,
    },
}

/// What WhatsApp said about one person in a member change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberAnswer {
    /// The person's canonical chat id.
    pub id: ChatId,
    /// WhatsApp's error code for them, such as "403"; `None` when accepted.
    pub error: Option<String>,
}

/// A group WhatsApp created for `Command::CreateGroup`, read on the runtime
/// and filed by the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedGroup {
    /// The group's canonical chat id.
    pub chat: ChatId,
    pub subject: String,
    /// The members under canonical chat ids, ourselves included.
    pub participants: Vec<String>,
    /// Whether we are an admin, as the creator is.
    pub admin: bool,
    pub info_locked: bool,
    pub read_only: bool,
    /// Its permissions and admins.
    pub settings: crate::model::GroupSettings,
    /// When WhatsApp made it, in Unix seconds.
    pub created_at: i64,
    /// The people picked whom WhatsApp did not add. Empty when the members
    /// could not be confirmed.
    pub unadded: Vec<ChatId>,
}

/// Where a channel's picture lives on WhatsApp's media servers, as the
/// channel's metadata names it. Channels have no profile picture a contact
/// lookup would find.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelPicture {
    /// The full-size picture's direct path.
    pub full: Option<String>,
    /// The small preview's direct path.
    pub preview: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveFailure {
    Offline,
    Read,
    Sync,
    Write,
}

/// Why the worker refused a send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Blocked,
    /// There is no WhatsApp connection.
    Offline,
    /// The message being replied to cannot be quoted, because its row or its
    /// original protobuf is missing, unreadable, or deleted (a view-once
    /// message is quoted from its row, without one). Sending anyway
    /// would deliver the reply without its quote.
    QuoteUnavailable,
    /// View-once sends must be one photo, not a document or batch.
    UnsupportedViewOnce,
}

/// The content of a refused send.
#[derive(Clone, Debug, PartialEq)]
pub enum Unsent {
    /// Composer text in wire form, with `@user` mention tokens.
    Text(String),
    /// The spot a location was to send, so the dialog can come back with it.
    Location {
        latitude: f64,
        longitude: f64,
    },
    Voice(Vec<f32>),
    Files {
        paths: Vec<PathBuf>,
        documents: bool,
        view_once: bool,
        caption: Option<String>,
    },
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        view_once: bool,
        caption: Option<String>,
    },
    Sticker,
    Gif,
}

/// Cross-thread window wake handle: repaints whichever window exists.
pub use fastframe_shell::Waker;

/// UI handle to the backend runtime.
pub struct Backend {
    startup: Option<tokio::sync::oneshot::Sender<()>>,
    commands: mpsc::UnboundedSender<Command>,
    events: std::sync::mpsc::Receiver<Event>,
    thread: Option<std::thread::JoinHandle<()>>,
    offline: bool,
    #[cfg(any(test, feature = "demo"))]
    demo_commands: Option<std::sync::Mutex<Vec<Command>>>,
    #[cfg(any(test, feature = "demo"))]
    demo_events: Option<std::sync::mpsc::Sender<Event>>,
    #[cfg(any(test, feature = "demo"))]
    demo_waker: Waker,
}

impl Backend {
    pub fn spawn(dirs: AccountDirs, waker: Waker) -> Self {
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("whatsappbro-runtime")
            .enable_all()
            .build()
            .expect("unable to start the async runtime");
        let worker_commands = command_tx.clone();
        let (startup, started) = tokio::sync::oneshot::channel();
        let thread = std::thread::Builder::new()
            .name("whatsappbro-backend".to_string())
            .spawn(move || {
                runtime.block_on(async move {
                    if started.await.is_ok() {
                        worker::run(dirs, event_tx, worker_commands, command_rx, waker).await;
                    }
                });
                runtime.shutdown_timeout(Duration::from_secs(3));
            })
            .expect("unable to start the backend thread");

        Self {
            startup: Some(startup),
            commands: command_tx,
            events: event_rx,
            thread: Some(thread),
            offline: false,
            #[cfg(any(test, feature = "demo"))]
            demo_commands: None,
            #[cfg(any(test, feature = "demo"))]
            demo_events: None,
            #[cfg(any(test, feature = "demo"))]
            demo_waker: Waker::default(),
        }
    }

    /// Creates a disconnected backend and event sender for demos and tests.
    pub fn detached() -> (Self, std::sync::mpsc::Sender<Event>) {
        let (command_tx, _command_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        (
            Self {
                startup: None,
                commands: command_tx,
                events: event_rx,
                thread: None,
                offline: true,
                #[cfg(any(test, feature = "demo"))]
                demo_commands: None,
                #[cfg(any(test, feature = "demo"))]
                demo_events: Some(event_tx.clone()),
                #[cfg(any(test, feature = "demo"))]
                demo_waker: Waker::default(),
            },
            event_tx,
        )
    }

    /// A detached backend whose startup permit the test can watch.
    #[cfg(test)]
    pub(crate) fn detached_with_startup() -> (Self, tokio::sync::oneshot::Receiver<()>) {
        let (mut backend, _) = Self::detached();
        let (startup, started) = tokio::sync::oneshot::channel();
        backend.startup = Some(startup);
        (backend, started)
    }

    /// Records commands without a runtime or network connection.
    #[cfg(test)]
    pub(crate) fn recording() -> (Self, mpsc::UnboundedReceiver<Command>) {
        let (backend, inbox, _) = Self::recording_with_events();
        (backend, inbox)
    }

    /// Records commands and lets a test deliver events.
    #[cfg(test)]
    pub(crate) fn recording_with_events() -> (
        Self,
        mpsc::UnboundedReceiver<Command>,
        std::sync::mpsc::Sender<Event>,
    ) {
        let (mut backend, events) = Self::detached();
        let (commands, inbox) = mpsc::unbounded_channel();
        backend.commands = commands;
        backend.offline = false;
        (backend, inbox, events)
    }

    /// Disables commands except shutdown.
    pub fn set_offline(&mut self, offline: bool) {
        self.offline = offline;
    }

    pub fn is_offline(&self) -> bool {
        self.offline
    }

    /// Queue runtime work, or handle local preview work in an offline demo.
    pub fn send(&self, command: Command) {
        if self.offline && !matches!(command, Command::Shutdown) {
            #[cfg(any(test, feature = "demo"))]
            if let Command::PreparePicturePreview {
                target,
                width,
                height,
                rgba,
            } = &command
                && let Some(events) = &self.demo_events
            {
                let (target, width, height, rgba) = (*target, *width, *height, Arc::clone(rgba));
                let events = events.clone();
                let waker = self.demo_waker.clone();
                // Offline demos use the same command/event boundary, without a WhatsApp runtime.
                std::thread::Builder::new()
                    .name("demo-picture-preview".into())
                    .spawn(move || {
                        let image = picture_edit::preview(width, height, &rgba);
                        let _ = events.send(Event::PicturePreviewReady { target, image });
                        waker.wake();
                    })
                    .ok();
                return;
            }
            #[cfg(any(test, feature = "demo"))]
            if let Some(commands) = &self.demo_commands {
                commands
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(command);
            }
            return;
        }
        let _ = self.commands.send(command);
    }

    /// Wake an offline demo when its local preview worker finishes.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn attach_demo_window(&self, ctx: &egui::Context) {
        self.demo_waker.attach(ctx);
    }

    /// Captures real UI commands for an offline demo's local responder.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn record_demo_commands(&mut self) {
        assert!(self.offline && self.thread.is_none());
        self.demo_commands = Some(Default::default());
    }

    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn take_demo_commands(&self) -> Vec<Command> {
        self.demo_commands
            .as_ref()
            .map_or_else(Vec::new, |commands| {
                std::mem::take(&mut *commands.lock().unwrap_or_else(|p| p.into_inner()))
            })
    }

    /// Delivers `event` to the window as the worker would, for an offline
    /// demo playing the other side of a call.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn deliver_demo_event(&self, event: Event) {
        if let Some(events) = &self.demo_events {
            let _ = events.send(event);
            self.demo_waker.wake();
        }
    }

    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// Start database migrations only after the first window frame has been
    /// acknowledged by the update helper. Dropping this permit cancels startup.
    pub fn take_startup(&mut self) -> Option<tokio::sync::oneshot::Sender<()>> {
        self.startup.take()
    }

    /// Asks the runtime to stop, without waiting for it.
    pub fn request_shutdown(&mut self) {
        self.startup.take();
        self.send(Command::Shutdown);
    }

    /// Stops the runtime and waits for it, however long that takes, as
    /// removing an account must before deleting its files.
    pub fn shutdown(&mut self) {
        self.request_shutdown();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// Waits for a runtime asked to stop until `deadline`, and leaves it to
    /// end with the process after that. Quitting must not hang on archive
    /// work: the window is gone, and the tray's Show did nothing for as long
    /// as the first sync took (#839). The archive is SQLite, so writes cut
    /// short roll back. False when the runtime was still running.
    pub fn wait_for_shutdown(&mut self, deadline: Instant) -> bool {
        let Some(thread) = self.thread.take() else {
            return true;
        };
        while !thread.is_finished() {
            if Instant::now() >= deadline {
                log::warn!("the backend was still busy when WhatsappBro quit");
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = thread.join();
        true
    }
}
