use super::*;

/// Attachment metadata, download state, and optional local file. Download keys
/// remain in the archive's raw message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub mime: String,
    pub size: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Parent message id when WhatsApp sent this picture or video as an album.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    /// Decrypted downloaded file.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Non-persisted download state.
    #[serde(skip)]
    pub state: MediaState,
}

impl Media {
    /// Whether the attachment's declared size may download automatically.
    ///
    /// A missing size is represented as zero and is allowed here. The worker
    /// still enforces the limit while streaming an automatic download.
    pub fn is_within_download_limit(&self) -> bool {
        self.size <= ATTACHMENT_DOWNLOAD_LIMIT
    }
}

/// A motion photo's clip. Its download keys stay in the archive.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Motion {
    /// Decrypted downloaded file.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Non-persisted download state.
    #[serde(skip)]
    pub state: MediaState,
}

/// Counts and sizes of the files in an account's media cache, for the
/// storage rows in Settings. The kind comes from each file's extension.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageStats {
    pub images: u64,
    pub image_bytes: u64,
    pub videos: u64,
    pub video_bytes: u64,
    pub stickers: u64,
    pub sticker_bytes: u64,
    pub other: u64,
    pub other_bytes: u64,
}

impl StorageStats {
    /// Counts one cached file of `bytes` under the kind its name says.
    /// Animated GIFs arrive as MP4 videos, so they count with the videos.
    pub fn add(&mut self, path: &std::path::Path, bytes: u64) {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let (count, total) = match extension.as_str() {
            "jpg" | "jpeg" | "png" | "heic" | "heif" | "bmp" | "tif" | "tiff" => {
                (&mut self.images, &mut self.image_bytes)
            }
            "mp4" | "m4v" | "mov" | "3gp" | "3gpp" | "webm" | "mkv" | "gif" => {
                (&mut self.videos, &mut self.video_bytes)
            }
            "webp" => (&mut self.stickers, &mut self.sticker_bytes),
            _ => (&mut self.other, &mut self.other_bytes),
        };
        *count += 1;
        *total = total.saturating_add(bytes);
    }

    /// Every cached byte counted.
    pub fn bytes_total(self) -> u64 {
        self.image_bytes
            .saturating_add(self.video_bytes)
            .saturating_add(self.sticker_bytes)
            .saturating_add(self.other_bytes)
    }

    /// Every cached file counted.
    pub fn files_total(self) -> u64 {
        self.images + self.videos + self.stickers + self.other
    }

    /// Filled width for `bytes` out of `total` on a track of `track` pixels.
    /// Empty when there is nothing to measure, so an empty cache draws no
    /// bar instead of dividing by zero.
    pub fn bar_width(bytes: u64, total: u64, track: f32) -> f32 {
        if total == 0 || track <= 0.0 {
            0.0
        } else {
            track * (bytes as f32 / total as f32)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum MediaState {
    #[default]
    Idle,
    Downloading,
    Failed(String),
}

/// The one ordering point between the reader's cancel and the worker's send.
///
/// The window cancels here directly rather than through a command, which
/// would wait in the same queue as the message it is meant to stop. Exactly
/// one side wins: a cancel means the message is never sent, and a commitment
/// means it is, so the strip never leaves ahead of a message that still goes.
#[derive(Clone, Debug, Default)]
pub struct UploadGate(std::sync::Arc<std::sync::atomic::AtomicU8>);

impl UploadGate {
    const OPEN: u8 = 0;
    const CANCELLED: u8 = 1;
    const COMMITTED: u8 = 2;

    fn settle(&self, outcome: u8) -> bool {
        use std::sync::atomic::Ordering::{AcqRel, Acquire};
        self.0
            .compare_exchange(Self::OPEN, outcome, AcqRel, Acquire)
            .is_ok()
    }

    /// Cancels the send, unless it was already committed. Returns whether it
    /// is cancelled.
    pub fn cancel(&self) -> bool {
        self.settle(Self::CANCELLED) || self.is_cancelled()
    }

    /// Commits to the send, unless it was already cancelled. Returns whether
    /// it may go out.
    pub fn commit(&self) -> bool {
        self.settle(Self::COMMITTED) || !self.is_cancelled()
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire) == Self::CANCELLED
    }
}

/// Kind and local preview source of an outgoing attachment while uploading.
#[derive(Clone, Debug)]
pub enum UploadKind {
    Image {
        path: Option<PathBuf>,
        preview: Option<std::sync::Arc<Vec<u8>>>,
        width: Option<u32>,
        height: Option<u32>,
    },
    Video {
        path: PathBuf,
        width: Option<u32>,
        height: Option<u32>,
        seconds: Option<u32>,
        gif: bool,
        size: u64,
    },
    Document {
        path: PathBuf,
        file_name: String,
        mime: String,
        size: u64,
    },
}

/// Initial metadata delivered on the first upload-progress report (`percent == 0`).
#[derive(Clone, Debug)]
pub struct UploadMeta {
    pub kind: Option<UploadKind>,
    pub caption: Option<String>,
    pub timestamp: i64,
}

/// A file going out, shown in its chat's transcript with an upload loader.
/// An empty name is a pasted picture.
#[derive(Clone, Debug)]
pub struct Upload {
    pub id: u64,
    pub gate: UploadGate,
    pub chat: ChatId,
    pub name: String,
    pub percent: u8,
    /// Roughly how long the rest takes, once the pace is known.
    pub seconds_left: Option<u32>,
    pub kind: Option<UploadKind>,
    pub caption: Option<String>,
    pub timestamp: i64,
}

/// Decoded straight-alpha RGBA image bytes ready for the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: usize,
    pub height: usize,
    pub bytes: Vec<u8>,
}

/// Contact names from app-state sync and message push names.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contact {
    pub id: String,
    pub full_name: Option<String>,
    /// The first name saved with `full_name`, which WhatsApp shows where
    /// space is short, as in a group's member line. It may hold several
    /// words; only a contact saved with a separate first name has one.
    pub first_name: Option<String>,
    pub push_name: Option<String>,
}

impl Contact {
    pub fn display_name(&self) -> Option<&str> {
        self.full_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .or(self.push_name.as_deref().filter(|name| !name.is_empty()))
    }

    /// The saved first name, when the address-book entry has one.
    pub fn first_name(&self) -> Option<&str> {
        self.full_name.as_deref().filter(|name| !name.is_empty())?;
        self.first_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
    }

    /// WhatsApp display name: address-book name or `~`-prefixed push name.
    pub fn label(&self) -> Option<String> {
        if let Some(name) = self.full_name.as_deref().filter(|name| !name.is_empty()) {
            return Some(name.to_owned());
        }
        self.push_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .map(|name| format!("~{name}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    Chats,
    /// Every call of the account, newest first.
    Calls,
    /// 24-hour WhatsApp Status updates from us and our contacts.
    Status,
    /// Embedded BitChord music player.
    Music,
    /// Muse AI and Meta AI assistants available on this account.
    Ai,
    Settings,
    Wallpaper,
}

/// Lifetime of a WhatsApp Status update (24 hours).
pub const STATUS_LIFETIME_SECS: i64 = 24 * 60 * 60;

/// One WhatsApp Status update (24-hour story) from us or a contact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusItem {
    pub id: String,
    /// Canonical author JID (our own JID for "My status").
    pub author: ChatId,
    /// Push name carried by the status broadcast when available.
    pub author_name: Option<String>,
    pub from_me: bool,
    /// Unix timestamp in seconds.
    pub timestamp: i64,
    pub content: Content,
    /// ARGB background color (`0xAARRGGBB`) for text statuses.
    pub background_argb: Option<u32>,
    /// Protocol font enum value for text statuses.
    pub font: Option<i32>,
    /// Inline JPEG preview thumbnail before full media download.
    pub thumbnail: Option<Vec<u8>>,
    /// Whether this status has been viewed locally.
    pub viewed: bool,
}

/// Synced WhatsApp Status privacy audience mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusPrivacyMode {
    #[default]
    Unknown,
    Contacts,
    AllowList,
    DenyList,
}

/// Summary of the account's synced status privacy setting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusPrivacySummary {
    pub mode: StatusPrivacyMode,
    pub list_count: usize,
}

/// Whether `id` names a WhatsApp AI bot (Muse AI, Meta AI, or `@bot` persona).
pub fn is_bot_jid(id: &str) -> bool {
    id.ends_with("@bot")
        || id == "13135550002@s.whatsapp.net"
        || id == "13135550202@s.whatsapp.net"
}

/// One AI assistant returned by WhatsApp's WASS (Muse AI) or bot directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiBot {
    pub jid: ChatId,
    pub name: String,
    pub description: Option<String>,
    /// Server product label (e.g. `"Muse AI"`, `"Meta AI"`).
    pub product: String,
    pub persona_id: Option<String>,
    pub avatar_url: Option<String>,
    pub emoji: Option<String>,
    pub is_muse: bool,
}

/// Which side of a call this account was on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallDirection {
    Incoming,
    Outgoing,
}

/// The tabs of the picker above the composer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerTab {
    Emoji,
    Gifs,
    Stickers,
}

/// How the chat list is drawn. Hiding it can also just collapse it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarDisplayMode {
    /// The full list: names, previews, timestamps.
    #[default]
    Expanded,
    /// Avatars and unread badges only, in a narrow column.
    CollapsedIconsOnly,
}

/// Which list the sticker tab shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum StickerShelf {
    /// Stickers we sent, and the phone's recent list.
    #[default]
    Recent,
    Favorites,
    /// Stickers others sent us, newest first.
    Received,
    /// One pack, by its folder.
    Pack(PathBuf),
    /// Importing packs, starting one, or making a sticker.
    Add,
}

/// A square region of a picture, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StickerCrop {
    pub x: u32,
    pub y: u32,
    pub side: u32,
}

impl StickerCrop {
    /// The largest square in the middle of the picture.
    pub fn centered(width: u32, height: u32) -> Self {
        let side = width.min(height).max(1);
        Self {
            x: width.saturating_sub(side) / 2,
            y: height.saturating_sub(side) / 2,
            side,
        }
    }

    /// The same square kept inside a picture of this size.
    pub fn clamped(self, width: u32, height: u32) -> Self {
        let side = self.side.clamp(1, width.min(height).max(1));
        Self {
            x: self.x.min(width.saturating_sub(side)),
            y: self.y.min(height.saturating_sub(side)),
            side,
        }
    }

    /// The square moved by whole pixels, staying inside the picture.
    pub fn moved(self, dx: i64, dy: i64, width: u32, height: u32) -> Self {
        let shift = |at: u32, by: i64| (i64::from(at) + by).max(0) as u32;
        Self {
            x: shift(self.x, dx),
            y: shift(self.y, dy),
            ..self
        }
        .clamped(width, height)
    }

    /// The square resized around its center, staying inside the picture.
    pub fn resized(self, side: u32, width: u32, height: u32) -> Self {
        let center = |at: u32| i64::from(at) + i64::from(self.side) / 2;
        let half = i64::from(side) / 2;
        Self {
            x: (center(self.x) - half).max(0) as u32,
            y: (center(self.y) - half).max(0) as u32,
            side,
        }
        .clamped(width, height)
    }
}

/// Which part of a crop is being dragged. The edges move one side, a corner
/// moves two, and `Inside` moves the whole region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropEdge {
    Inside,
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl CropEdge {
    /// Whether this part drags the region's left side.
    fn moves_left(self) -> bool {
        matches!(self, Self::Left | Self::TopLeft | Self::BottomLeft)
    }

    /// Whether this part drags the region's right side.
    fn moves_right(self) -> bool {
        matches!(self, Self::Right | Self::TopRight | Self::BottomRight)
    }

    /// Whether this part drags the region's top side.
    fn moves_top(self) -> bool {
        matches!(self, Self::Top | Self::TopLeft | Self::TopRight)
    }

    /// Whether this part drags the region's bottom side.
    fn moves_bottom(self) -> bool {
        matches!(self, Self::Bottom | Self::BottomLeft | Self::BottomRight)
    }
}

/// The smallest crop side, so a drag cannot close the region to nothing.
pub const CROP_MIN_SIDE: u32 = 16;

/// A region of a picture to keep, in its pixels, as the picture is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureCrop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PictureCrop {
    /// The whole picture.
    pub fn full(width: u32, height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width: width.max(1),
            height: height.max(1),
        }
    }

    /// The same region kept inside a picture of this size.
    pub fn clamped(self, width: u32, height: u32) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        let crop_width = self.width.clamp(1, width);
        let crop_height = self.height.clamp(1, height);
        Self {
            x: self.x.min(width - crop_width),
            y: self.y.min(height - crop_height),
            width: crop_width,
            height: crop_height,
        }
    }

    /// The region after one edge or corner is dragged by whole pixels.
    pub fn drag(self, edge: CropEdge, dx: i64, dy: i64, width: u32, height: u32) -> Self {
        let (width, height) = (i64::from(width.max(1)), i64::from(height.max(1)));
        let (mut left, mut top) = (i64::from(self.x), i64::from(self.y));
        let (mut right, mut bottom) = (left + i64::from(self.width), top + i64::from(self.height));
        if edge == CropEdge::Inside {
            return self.moved(dx, dy, width as u32, height as u32);
        }
        if edge.moves_left() {
            left += dx;
        }
        if edge.moves_right() {
            right += dx;
        }
        if edge.moves_top() {
            top += dy;
        }
        if edge.moves_bottom() {
            bottom += dy;
        }
        left = left.clamp(0, width);
        right = right.clamp(0, width);
        top = top.clamp(0, height);
        bottom = bottom.clamp(0, height);
        // A moving edge gives way to the fixed one, so the region keeps a
        // usable size without the picture's own edge being pushed out.
        let least = i64::from(CROP_MIN_SIDE).min(width).min(height);
        if edge.moves_left() {
            left = left.min(right - least).max(0);
        }
        if edge.moves_right() {
            right = right.max(left + least).min(width);
        }
        if edge.moves_top() {
            top = top.min(bottom - least).max(0);
        }
        if edge.moves_bottom() {
            bottom = bottom.max(top + least).min(height);
        }
        Self {
            x: left as u32,
            y: top as u32,
            width: (right - left).max(1) as u32,
            height: (bottom - top).max(1) as u32,
        }
    }

    /// The region moved by whole pixels, staying inside the picture.
    pub fn moved(self, dx: i64, dy: i64, width: u32, height: u32) -> Self {
        let shift = |at: u32, by: i64| (i64::from(at) + by).max(0) as u32;
        Self {
            x: shift(self.x, dx),
            y: shift(self.y, dy),
            ..self
        }
        .clamped(width, height)
    }

    /// The same content after the picture is turned a quarter clockwise. The
    /// picture's former height becomes its width.
    pub fn turned_clockwise(self, old_height: u32) -> Self {
        Self {
            x: old_height.saturating_sub(self.y + self.height),
            y: self.x,
            width: self.height,
            height: self.width,
        }
    }

    /// The same content after the picture is turned a quarter anticlockwise.
    pub fn turned_counter_clockwise(self, old_width: u32) -> Self {
        Self {
            x: self.y,
            y: old_width.saturating_sub(self.x + self.width),
            width: self.height,
            height: self.width,
        }
    }
}

/// Where a picture being edited comes from: a staged file, or a picture that
/// was pasted and only lives in memory.
#[derive(Clone, Debug, PartialEq)]
pub enum PictureSource {
    File(PathBuf),
    /// Straight RGBA rows, as the clipboard gives them.
    Pasted(Arc<Vec<u8>>),
}

/// A staged picture on its way to being cropped and sent.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureEdit {
    /// The staged attachment it replaces, named rather than numbered, so that
    /// removing another attachment cannot point it at a different picture.
    pub target: crate::app::AttachmentId,
    pub source: PictureSource,
    /// The source picture's own size, before any turn.
    pub width: u32,
    pub height: u32,
    pub crop: PictureCrop,
    /// Quarter turns clockwise already applied to the source.
    pub turns: u8,
}

impl PictureEdit {
    /// A whole, unturned picture from a staged attachment.
    pub fn new(
        target: crate::app::AttachmentId,
        source: PictureSource,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            target,
            source,
            width: width.max(1),
            height: height.max(1),
            crop: PictureCrop::full(width, height),
            turns: 0,
        }
    }

    /// The source turned to the side the crop is measured in.
    pub fn displayed_size(&self) -> (u32, u32) {
        if self.turns.is_multiple_of(2) {
            (self.width, self.height)
        } else {
            (self.height, self.width)
        }
    }

    /// Turns the picture, carrying the selection round with it.
    pub fn turned(self, clockwise: bool) -> Self {
        let (width, height) = self.displayed_size();
        let crop = if clockwise {
            self.crop.turned_clockwise(height)
        } else {
            self.crop.turned_counter_clockwise(width)
        };
        Self {
            turns: if clockwise {
                (self.turns + 1) % 4
            } else {
                (self.turns + 3) % 4
            },
            crop,
            ..self
        }
    }

    /// The whole picture again, the way it started: no turn and nothing
    /// cropped away. This is what the editor's Reset does, so it has to undo
    /// the turn as well as the region.
    pub fn reset(self) -> Self {
        Self {
            crop: PictureCrop::full(self.width, self.height),
            turns: 0,
            ..self
        }
    }
}

/// Where a staged picture came from before it was cropped. Keeping it means
/// cropping the same picture again opens on the original with its crop, so a
/// second pass does not stack another lossy generation on the first.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureOrigin {
    pub source: PictureSource,
    pub width: u32,
    pub height: u32,
    pub crop: PictureCrop,
    pub turns: u8,
}

/// A picture on its way to becoming a sticker.
#[derive(Clone, Debug, PartialEq)]
pub struct StickerDraft {
    pub source: PathBuf,
    pub width: u32,
    pub height: u32,
    /// The picture has see-through pixels.
    pub transparent: bool,
    pub crop: StickerCrop,
    /// Keep see-through pixels instead of filling them with white.
    pub keep_transparent: bool,
    /// Emojis typed for search, WhatsApp's suggestions, or both.
    pub emojis: String,
}

/// Sticker pack stored as a folder of WebP files, imported or made here.
#[derive(Clone, Debug, PartialEq)]
pub struct StickerPack {
    pub name: String,
    pub dir: PathBuf,
    pub stickers: Vec<PathBuf>,
    /// Put together in WhatsappBro, so stickers can be filed into it.
    pub local: bool,
}

/// Markup offered for selected composer text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposerFormat {
    Bold,
    Italic,
    Strikethrough,
    Monospace,
}

impl ComposerFormat {
    pub fn marker(self) -> &'static str {
        match self {
            Self::Bold => "*",
            Self::Italic => "_",
            Self::Strikethrough => "~",
            Self::Monospace => "```",
        }
    }
}

/// GIF search failure.
#[derive(Clone, Debug, PartialEq)]
pub struct GifError {
    pub message: String,
    /// GIPHY rejected the API key.
    pub bad_key: bool,
}

/// One page from GIPHY, with an offset based on all returned API entries.
#[derive(Clone, Debug, PartialEq)]
pub struct GifPage {
    pub gifs: Vec<Gif>,
    pub next_offset: Option<usize>,
}

/// A GIF found through GIPHY.
#[derive(Clone, Debug, PartialEq)]
pub struct Gif {
    pub id: String,
    /// Downloaded still-frame path.
    pub still: Option<PathBuf>,
    /// Downloaded animated thumbnail shown while the tile is visible.
    pub animated: Option<PathBuf>,
    /// URL and file extension of the animated thumbnail, downloaded when the
    /// tile first shows.
    pub animated_source: Option<(String, String)>,
    pub mp4: String,
    pub width: u32,
    pub height: u32,
}

/// The tab open in the info panel's media view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaTab {
    Media,
    Docs,
    Links,
}

/// What the info panel shows: the chat's overview, or its media view on one
/// of the tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoView {
    Overview,
    Media(MediaTab),
    /// A group's permissions, for its admins.
    Permissions,
}

/// The info panel beside the conversation. It can show a member of the open
/// group, so its chat is not always the open one.
#[derive(Clone, Debug, PartialEq)]
pub struct InfoPanel {
    pub chat: ChatId,
    pub view: InfoView,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Dialog {
    Shortcuts,
    About,
    ConfirmUnlink,
    ConfirmRemoveAccount(AccountId),
    /// Confirms emptying one account's media cache.
    ConfirmClearMediaCache(AccountId),
    /// Phone number used for pairing-code linking.
    PairWithPhone,
    /// Contacts and the self-chat shortcut.
    NewChat,
    /// Manually entered number for messaging or saving a contact.
    NewContact,
    UnlockLockedChats,
    ConfirmLockChat(ChatId),
    BlockedContacts,
    ConfirmBlock {
        chat: ChatId,
        blocked: bool,
        from_list: bool,
    },
    /// Manages the local labels.
    Labels,
    /// Confirms deleting a chat, which cannot be undone.
    ConfirmDeleteChat(ChatId),
    /// Confirms clearing a chat's messages, which cannot be undone.
    ConfirmClearChat(ChatId),
    ExportChat {
        chat: ChatId,
        include_media: bool,
    },
    /// Leaves a group or channel, optionally archiving the chat.
    ConfirmLeaveGroup(ChatId),
    /// Confirms deleting one message. The archive is the only copy, so a
    /// local delete cannot be undone either.
    ConfirmDeleteMessage {
        chat: ChatId,
        message: String,
        /// Revokes for everyone instead of deleting only this copy.
        for_everyone: bool,
    },
    /// Confirms removing an imported sticker pack from disk.
    ConfirmRemoveStickerPack {
        name: String,
        dir: PathBuf,
    },
    /// Confirms deleting the complete selection, captured when the menu opens.
    ConfirmDeleteSelection {
        chat: ChatId,
        messages: Vec<String>,
        for_everyone: bool,
    },
    /// Chooses a destination for an archived message.
    Forward {
        chat: ChatId,
        /// Message ids, in the order they appear in the chat.
        messages: Vec<String>,
    },
    CreatePoll(ChatId),
    /// Picks the spot to send, from coordinates or a map link.
    SendLocation(ChatId),
    PollResults {
        chat: ChatId,
        message: String,
    },
    InteractiveList {
        chat: ChatId,
        message: String,
        button: usize,
    },
    /// Previews a group invite link before joining.
    JoinGroup,
    /// Confirms setting aside an archive whose key is gone.
    ConfirmStartOver,
    /// The stickers of a pack shared in a chat, with a button to add it.
    StickerPack,
    /// Crops a picture into a sticker.
    StickerMaker,
    /// Who has received and read one of our messages.
    MessageInfo {
        chat: ChatId,
        message: String,
    },
    /// Picks people to add to a group, with New group's check boxes.
    AddGroupMembers(ChatId),
    /// Confirms revoking a group's invite link for a new one.
    ConfirmResetInviteLink(ChatId),
    /// Confirms removing someone from a group.
    ConfirmRemoveMember {
        chat: ChatId,
        member: ChatId,
    },
}

/// One recipient's receipts for one of our group messages.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipient {
    pub id: String,
    /// Named in the audience saved when the message was sent.
    pub expected: bool,
    pub delivered_at: Option<i64>,
    pub read_at: Option<i64>,
    pub played_at: Option<i64>,
}

/// Per-recipient receipts for one of our group messages, as far as they are
/// known. Receipts are only kept from when WhatsappBro began recording them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MessageReceipts {
    pub chat: ChatId,
    pub message: String,
    pub recipients: Vec<Recipient>,
}

impl MessageReceipts {
    /// Whether the message's audience was saved, so that members without a
    /// receipt are known to be waiting rather than simply unrecorded.
    pub fn audience_known(&self) -> bool {
        self.recipients.iter().any(|recipient| recipient.expected)
    }

    /// Recipients who played a voice or video note, most recent first.
    pub fn played(&self) -> Vec<&Recipient> {
        self.newest_first(|recipient| recipient.played_at)
    }

    /// Recipients who read the message without playing it, most recent first.
    pub fn read(&self) -> Vec<&Recipient> {
        self.newest_first(|recipient| recipient.read_at.filter(|_| recipient.played_at.is_none()))
    }

    /// Recipients whose device has the message but who have not read it yet.
    pub fn delivered(&self) -> Vec<&Recipient> {
        self.newest_first(|recipient| {
            recipient
                .delivered_at
                .filter(|_| recipient.read_at.is_none() && recipient.played_at.is_none())
        })
    }

    /// Audience members with no receipt at all.
    pub fn remaining(&self) -> usize {
        self.recipients
            .iter()
            .filter(|recipient| {
                recipient.expected
                    && recipient.delivered_at.is_none()
                    && recipient.read_at.is_none()
                    && recipient.played_at.is_none()
            })
            .count()
    }

    fn newest_first(&self, at: impl Fn(&Recipient) -> Option<i64>) -> Vec<&Recipient> {
        let mut rows: Vec<_> = self
            .recipients
            .iter()
            .filter_map(|recipient| Some((at(recipient)?, recipient)))
            .collect();
        rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
        rows.into_iter().map(|(_, recipient)| recipient).collect()
    }
}

/// A group invite link being previewed or joined.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupInvite {
    pub code: String,
    pub state: InviteState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InviteState {
    Loading,
    Ready(InviteInfo),
    Joining(InviteInfo),
    Failed(String),
}

/// What an invite link says about its group, without joining it.
#[derive(Clone, Debug, PartialEq)]
pub struct InviteInfo {
    pub id: ChatId,
    pub subject: String,
    pub description: Option<String>,
    pub members: usize,
    /// Admins approve new members before they join.
    pub approval: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Error,
}

/// Info toasts fade after a few seconds; errors stay until dismissed so they
/// can be read to the end and copied.
#[derive(Clone, Debug)]
pub struct Toast {
    pub message: String,
    pub kind: ToastKind,
    pub created: Instant,
}

/// A scroll request for the open chat's message list, from the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    /// About one screen toward older messages.
    PageUp,
    /// About one screen toward newer messages.
    PageDown,
    /// The top of the loaded history.
    Top,
    /// The newest message, eased. `Action::ScrollToBottom` (Ctrl+End) jumps
    /// there at once.
    Bottom,
}

/// How many chats a message may be forwarded to at once, as on WhatsApp.
pub const FORWARD_LIMIT: usize = 5;

/// The forwarding limit for messages: one chat when any of them was
/// forwarded many times, [`FORWARD_LIMIT`] otherwise.
pub fn forward_limit(frequently_forwarded: bool) -> usize {
    if frequently_forwarded {
        1
    } else {
        FORWARD_LIMIT
    }
}

/// Actions queued by views and applied after drawing.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    FetchBlocklist,
    SetBlocked {
        chat: ChatId,
        blocked: bool,
    },
    Open(Page),
    /// Opens settings, or closes them when they are already showing.
    ToggleSettings,
    /// Steps back to the previously visited page, chat, or dialog, as a
    /// browser's back button does.
    NavigateBack,
    /// Steps forward again after a back step.
    NavigateForward,
    OpenChat(ChatId),
    /// Starts a voice call with the chat: the person, or everyone in a group.
    StartCall(ChatId),
    /// Starts a video call with the chat: the person, or everyone in a group.
    StartVideoCall(ChatId),
    /// Picks a call history row on the Calls page: its chat opens beside the
    /// list at the call, with the chat's own call buttons in its header.
    /// Carries the row's first call, which picks the row out.
    PickCall {
        chat: ChatId,
        message: String,
    },
    /// Opens the new-call list over the Calls list, or closes it.
    ShowNewCall(bool),
    /// Answers the ringing incoming call.
    AnswerCall,
    /// Declines the ringing incoming call.
    DeclineCall,
    /// Ends the current call.
    HangupCall,
    /// Mutes or unmutes the current call's microphone.
    SetCallMuted(bool),
    /// Turns the current call's camera on or off.
    SetCallCamera(bool),
    /// Rebinds the current call's microphone; `None` is the system default.
    SetCallMicrophone(Option<String>),
    /// Rebinds the current call's speaker; `None` is the system default.
    SetCallSpeaker(Option<String>),
    /// Switches the current call's camera node.
    SetCallCameraDevice(Option<String>),
    /// Steps away from the full call screen without ending the call.
    LeaveCallSurface,
    /// Opens the full call screen again.
    ReturnToCall,
    /// Takes the call surface full screen, or leaves full screen again. The window moves; the call
    /// does not.
    ToggleCallFullscreen,
    /// Creates and opens a chat for a contact without one.
    StartChat {
        id: ChatId,
        name: String,
        dismiss_dialog: bool,
    },
    /// Opens an AI bot chat (Muse AI / Meta AI), keeping the AI list beside it
    /// on wide windows.
    PickAiBot {
        id: ChatId,
        name: String,
    },
    /// Refreshes the Muse AI / Meta AI assistant directory from WhatsApp.
    RefreshAiBots,
    /// Marks a contact's status as viewed locally and sends a read receipt.
    MarkStatusViewed {
        author: ChatId,
        id: String,
    },
    /// Downloads media (image/video) for an incoming status update.
    DownloadStatusMedia {
        id: String,
    },
    /// Posts a new text status update with the chosen color & font.
    PostTextStatus {
        text: String,
        background_argb: u32,
        font: i32,
    },
    /// Posts a photo or video status update from a local file path.
    PostMediaStatus {
        path: PathBuf,
        caption: String,
    },
    /// Deletes (revokes) one of our own active status updates.
    DeleteStatus {
        id: String,
    },
    /// Replies to a contact's status (sends a DM quoting the status).
    ReplyToStatus {
        author: ChatId,
        status_id: String,
        text: String,
    },
    /// Starts inline auto-playback for a downloaded video status inside the
    /// full-screen status viewer.
    PlayStatusVideo {
        id: String,
        path: PathBuf,
    },
    /// Pauses or resumes the currently playing inline status video.
    SetStatusVideoPaused(bool),
    /// Stops any inline status video (when stepping away or closing the viewer).
    StopStatusVideo,
    /// Puts a template in the named chat's composer without sending it, the
    /// way a share link's `text=` asks. Carries the chat it belongs to, since
    /// a chat the app refuses to open must not put its text in another one.
    PrefillComposer {
        chat: ChatId,
        text: String,
    },
    /// Opens a chat at a message search result.
    OpenMessage {
        chat: ChatId,
        message: String,
    },
    /// Opens the search pane beside the open chat, or focuses its field.
    OpenChatSearch,
    /// Closes the pane and drops its query and day.
    CloseChatSearch,
    /// Opens the info panel beside the conversation for a chat or a group
    /// member, on its overview.
    OpenInfo(ChatId),
    CloseInfo,
    /// Moves the open info panel between its overview and its media view.
    ShowInfo(InfoView),
    /// Asks the worker again for the panel's listing after it failed.
    RetryInfoMedia,
    /// Closes the contact name editor without saving.
    CloseContactEdit,
    /// Replaces the query of the open chat's search.
    ChatSearch(String),
    /// Restricts the in-chat search to a local calendar day.
    SetChatSearchDay(Option<jiff::civil::Date>),
    CloseChat,
    SendText {
        chat: ChatId,
        text: String,
        /// Quoted message id.
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Sends a spot as a location message.
    SendLocation {
        chat: ChatId,
        latitude: f64,
        longitude: f64,
        /// Quoted message, in this chat or, for a private reply, in its group.
        quoting: Option<ReplyTarget>,
    },
    ReplyInteractive {
        chat: ChatId,
        message: String,
        button: usize,
        choice: Option<usize>,
    },
    CreatePoll {
        chat: ChatId,
        draft: PollDraft,
    },
    RefreshPoll {
        chat: ChatId,
        message: String,
    },
    VotePoll {
        chat: ChatId,
        message: String,
        choices: Vec<usize>,
    },
    /// Updates our typing state in a chat.
    Composing {
        chat: ChatId,
        composing: bool,
    },
    MarkRead(ChatId),
    /// Marks a read chat unread, here and on the phone; does not invent a
    /// pending count.
    MarkUnread(ChatId),
    /// Pages older messages from the archive, then the phone. `explicit` when
    /// the reader scrolled to the top, rather than a short chat filling its
    /// view: only the reader's own requests report a phone that is silent.
    LoadOlder {
        chat: ChatId,
        explicit: bool,
    },
    /// Requests messages older than the local archive, for the reader.
    FetchOlder(ChatId),
    ReloadHistory {
        chat: ChatId,
        message: String,
    },
    Download {
        /// The reader asked for it (a click, a menu item): exempt from the
        /// automatic download limit.
        manual: bool,
        card: Option<usize>,
        chat: ChatId,
        message: String,
    },
    /// A downloaded picture or sticker at `path` could not be drawn: its file
    /// is gone, and it downloads again like any other attachment, or it does
    /// not decode, and its bubble offers a retry.
    UnreadableMedia {
        chat: ChatId,
        message: String,
        path: PathBuf,
    },
    /// Downloads a motion photo's clip.
    DownloadMotion {
        chat: ChatId,
        message: String,
    },
    /// Plays a motion photo's clip over its photo, downloading it first, or
    /// goes back to the photo.
    ToggleMotion {
        chat: ChatId,
        message: String,
    },
    /// Plays or stops a sound sticker's embedded audio, downloading it first if needed.
    PlayStickerAudio {
        chat: ChatId,
        message: String,
    },
    /// Plays or pauses a downloaded voice or audio message.
    PlayVoice {
        message: String,
        path: PathBuf,
    },
    /// Seeks to a fraction from 0 to 1 and starts playback.
    SeekVoice {
        message: String,
        path: PathBuf,
        fraction: f32,
    },
    /// Plays or pauses the clip in the player from the bar another chat
    /// shows it in.
    ToggleVoice,
    /// Stops the clip in the player.
    StopVoice,
    /// Sets the voice playback speed to one of the supported speeds.
    SetVoiceSpeed(f32),
    /// Plays or pauses a downloaded video inside its message.
    PlayVideo {
        message: String,
        path: PathBuf,
    },
    /// Plays a video in the open chat once its download finishes.
    PlayVideoWhenDownloaded(String),
    /// Jumps to a fraction from 0 to 1 of the playing video.
    SeekVideo {
        message: String,
        fraction: f32,
    },
    /// Mutes or unmutes video playback.
    ToggleVideoSound,
    /// Plays videos at the next of 1x, 1.5x and 2x.
    CycleVideoSpeed,
    /// Plays a downloaded video, or a motion photo's clip (`message` is then
    /// the photo), in the full-window viewer, starting it if it is not the
    /// one loaded. Closing the viewer puts a video back in its message.
    ExpandVideo {
        message: String,
        path: PathBuf,
    },
    /// Starts, cancels, or sends a voice recording.
    StartRecording,
    CancelRecording,
    SendRecording,
    /// Drops a voice message the worker refused to send.
    DiscardUnsentVoice,
    /// Opens a downloaded image in WhatsappBro's native preview. Only the file
    /// extension and existence are checked here, and anything else opens
    /// externally; an image that then fails to decode shows a message with an
    /// Open externally button inside the preview.
    PreviewImage {
        path: PathBuf,
        /// The chat whose album the viewer browses from here.
        chat: ChatId,
        /// The message this picture came from, so the album can be positioned.
        message: String,
        /// Which of an interactive message's pictures, as `MediaItem::card`.
        card: Option<usize>,
    },
    /// Moves the viewer to the next (`1`) or previous (`-1`) item of the album:
    /// the Right and Left arrow keys, and the arrows over the picture.
    ViewerStep(i8),
    /// Shows one item of the album the viewer already has, by message id.
    ViewImage {
        message: String,
        /// Which of an interactive message's pictures, as `MediaItem::card`.
        card: Option<usize>,
    },
    ZoomImageIn,
    /// Scales the previewed image by a factor, as the wheel or a pinch asks.
    ZoomImageBy(f32),
    /// Shows the previewed image at its original size.
    ImageActualSize,
    ZoomImageOut,
    FitImage,
    CloseImagePreview,
    /// Shows a downloaded sticker large, with a favorite toggle.
    PreviewSticker(PathBuf),
    /// Opens a sound sticker large on its own and plays its embedded audio.
    PreviewSoundSticker {
        path: PathBuf,
        chat: ChatId,
        message: String,
    },
    CloseStickerPreview,
    OpenFile(PathBuf),
    /// Opens WhatsappBro's log, or shows it in its folder when no application
    /// takes it, and says so when neither works.
    OpenLog(PathBuf),
    OpenFolder(PathBuf),
    /// Saves a copy of a downloaded attachment where the person chooses.
    ExportChat {
        chat: ChatId,
        include_media: bool,
    },
    CancelChatExport,
    SaveAttachmentAs {
        path: PathBuf,
        name: String,
    },
    /// Saves a group of downloaded album attachments into one chosen folder.
    SaveAttachments {
        files: Vec<(PathBuf, String)>,
    },
    OpenUrl(String),
    CopyText(String),
    CopyImage(PathBuf),
    /// Closes the toast at this index. Only errors wait to be dismissed.
    DismissToast(usize),
    /// Starts a reply to a message in the open chat.
    Reply(String),
    /// Opens the group sender's direct chat with this message quoted.
    ReplyPrivately {
        chat: ChatId,
        message: String,
    },
    CancelReply,
    /// Stops sending the file with this upload id.
    CancelUpload(u64),
    /// Takes away the link preview above the composer, for its link only:
    /// the message goes without one.
    DismissLinkPreview,
    /// Starts selecting messages in the open chat with none picked yet.
    StartSelection,
    /// Adds a chat to the forwarding dialog's recipients or removes it,
    /// within the forwarding limit. Nothing is sent.
    ToggleForwardRecipient(ChatId),
    /// Shows the chosen recipients for confirmation (two or more).
    ReviewForward,
    /// Returns from the confirmation to the recipient list, keeping it.
    BackToForwardSelection,
    /// Forwards to the chosen recipients: one at once, several after
    /// their confirmation.
    ConfirmForward,
    /// Starts selecting messages in the open chat, beginning with this one.
    SelectMessage(String),
    /// Adds a message to the selection or removes it.
    ToggleSelected(String),
    /// Selects every message from the last one clicked to this one.
    SelectRange(String),
    /// Selects the messages a mouse drag has swept, from the row it began on
    /// to the row under the pointer, starting a selection if none was open.
    SweepMessages {
        anchor: String,
        to: String,
    },
    /// The mouse button that swept messages was released.
    EndSweep,
    /// Leaves selection mode.
    CancelSelection,
    /// Loads an outgoing message into the composer for editing.
    Edit(String),
    CancelEdit,
    /// Revokes an outgoing message for everyone. The chat travels with the
    /// message because the reader may switch chats before confirming.
    DeleteForEveryone {
        chat: ChatId,
        id: String,
    },
    /// Deletes a message locally, in the chat it belongs to.
    DeleteForMe {
        chat: ChatId,
        id: String,
    },
    /// Stars or unstars one message from its bubble's menu.
    SetStar {
        chat: ChatId,
        message: String,
        starred: bool,
    },
    /// Opens the attachment picker for the current chat. With `documents`
    /// the picked files go as documents, pictures included.
    Attach {
        documents: bool,
    },
    /// Opens or closes the composer tools menu.
    SetComposerTools(bool),
    SendFiles(Vec<PathBuf>),
    /// Clipboard image as straight-alpha RGBA.
    PasteImage {
        width: usize,
        height: usize,
        rgba: Vec<u8>,
    },
    /// Toggles a picker tab.
    TogglePicker(PickerTab),
    ClosePicker,
    /// Opens the full emoji picker to react to a message. `beside_menu` keeps
    /// the message's context menu open next to it, as when the picker comes
    /// from the menu's "+"; the hover button opens the picker alone.
    /// `from_list`: opened by the message list's E, so closing the picker
    /// returns focus to the list.
    OpenReactionPicker {
        chat: ChatId,
        message: String,
        beside_menu: bool,
        from_list: bool,
    },
    /// Inserts an emoji at the composer cursor.
    InsertEmoji(String),
    /// Replaces an active `:query` with its selected emoji.
    InsertEmojiCompletion {
        emoji: String,
        start: usize,
        end: usize,
    },
    CloseEmojiSuggestions,
    /// Replaces the active `@` query with a selected group member.
    InsertMention {
        id: String,
        name: String,
        start: usize,
        end: usize,
    },
    CloseMentions,
    SendSticker(PathBuf),
    /// Saves a sticker for the picker.
    SaveSticker(PathBuf),
    /// Removes a saved sticker.
    ForgetSticker(PathBuf),
    /// Takes a sticker out of Recent.
    RemoveRecentSticker(PathBuf),
    /// Imports a sticker pack from a signal.art link.
    ImportStickerUrl(String),
    /// Selects and imports a .wastickers or zip file.
    PickStickerArchive,
    /// Deletes a pack directory.
    DeleteStickerPack(PathBuf),
    /// Creates a local sticker pack.
    CreateStickerPack(String),
    /// Shows one list in the sticker tab.
    SelectStickerShelf(StickerShelf),
    /// Opens a sticker pack shared in the open chat.
    ViewStickerPack(String),
    /// Adds the sticker pack being viewed to the packs here.
    AddStickerPack,
    /// Sends a pack to the open chat as a WhatsApp sticker pack.
    ShareStickerPack(PathBuf),
    /// Chooses a picture for the sticker maker.
    PickStickerPicture,
    /// Makes the drafted sticker, then sends it to the open chat or adds it
    /// to favorites.
    MakeSticker {
        send: bool,
    },
    /// Files a sticker into a local pack, or takes it out of it.
    SetStickerPack {
        pack: PathBuf,
        sticker: PathBuf,
        member: bool,
    },
    /// Opens the contact-name editor for `id`, prefilled with `name` and
    /// split as the contact's saved first name says.
    EditContact {
        id: String,
        name: String,
    },
    /// Saves a contact through WhatsApp contact sync. `first` is the short
    /// display name and `last` completes the full name.
    SaveContact {
        id: String,
        first: String,
        last: String,
    },
    /// Checks a number, optionally saves it, and opens its chat.
    /// `to_phone` is the dialog's "Save to phone" choice; `None` uses the
    /// last one.
    NewContact {
        phone: String,
        first: String,
        last: String,
        to_phone: Option<bool>,
    },
    /// Searches GIFs or lists trending results for an empty query.
    SearchGifs(String),
    MoreGifs,
    /// Wraps the selected character range in WhatsApp markup.
    FormatComposer {
        format: ComposerFormat,
        start: usize,
        end: usize,
    },
    /// Fetches one GIF result's animated preview when its tile shows.
    FetchGifAnimation {
        id: String,
        url: String,
        extension: String,
    },
    SendGif(Gif),
    React {
        chat: ChatId,
        message: String,
        emoji: String,
    },
    SetArchived(ChatId, bool),
    /// Leaves a group or a channel. `archive` also hides the chat in Archived.
    LeaveGroup {
        chat: ChatId,
        archive: bool,
    },
    /// Deletes a chat here and on the phone.
    DeleteChat(ChatId),
    /// Clears a chat's messages here and on the phone, keeping the chat.
    ClearChat(ChatId),
    SetPinned(ChatId, bool),
    /// Pins or unpins one message for everyone in the chat.
    SetMessagePinned {
        chat: ChatId,
        message: String,
        pinned: bool,
    },
    /// Marks a chat as a favorite, or removes the mark, here and on the phone.
    SetFavorite(ChatId, bool),
    ShowDialog(Dialog),
    CloseDialog,
    ToggleSidebar,
    SetChatFilter(ChatFilter),
    /// Picks the chip the Calls page's history shows.
    SetCallFilter(CallFilter),
    /// Picks the label the chat list shows; `None` shows every chat.
    SelectLabel(Option<String>),
    /// Replaces the labels worn by one chat.
    SetChatLabels {
        chat: ChatId,
        labels: Vec<String>,
    },
    /// Creates a label from the name and colour in the manager dialog.
    CreateLabel {
        name: String,
        color_hex: String,
    },
    /// Renames and recolours a label.
    UpdateLabel {
        id: String,
        name: String,
        color_hex: String,
    },
    /// Deletes a label and takes it off every chat.
    DeleteLabel(String),
    /// Shows or leaves the archived chats.
    ShowArchived(bool),
    /// Shows or hides the starred messages in the left panel.
    ToggleStarred,
    /// Mutes (`true`) or unmutes every followed channel.
    MuteAllChannels(bool),
    /// Joins the group of the invite being previewed.
    JoinGroup,
    /// Gives the New chat dialog's contacts check boxes, to make a group.
    StartNewGroup,
    /// Picks someone for the new group, or lets them go.
    ToggleNewGroupMember(ChatId),
    /// From choosing the new group's members to naming it.
    NewGroupNext,
    /// One step back: from naming to choosing, from choosing to the list.
    NewGroupBack,
    /// Asks for a photo for the new group.
    PickNewGroupPicture,
    RemoveNewGroupPicture,
    /// Creates the group the New chat dialog put together.
    CreateGroup,
    /// Asks WhatsApp for a group's invite link, for the info panel.
    FetchInviteLink(ChatId),
    /// Copies the group's invite link, once it is known, with a toast.
    CopyInviteLink(ChatId),
    /// Revokes the group's invite link; WhatsApp answers with a new one.
    ResetInviteLink(ChatId),
    /// Adds the people picked in the Add members dialog to its group.
    AddGroupMembers,
    /// Changes one of the group's permissions: `members` true lets every
    /// member, false only admins (for approval: true turns it on).
    SetGroupPermission {
        chat: ChatId,
        permission: crate::group_admin::Permission,
        members: bool,
    },
    /// Makes a member an admin, dismisses one, or removes them.
    ChangeGroupMember {
        chat: ChatId,
        member: ChatId,
        change: crate::group_admin::MemberChange,
    },
    /// A chat opened from the main list, kept there under the Unread filter.
    KeepUnread(ChatId),
    /// Focuses the chat-list search and leaves the open chat alone.
    FocusChatList,
    FocusSearch,
    /// Focuses the search field on the Settings page.
    FocusSettingsSearch,
    /// Filters the Settings page to the rows matching this text.
    SearchSettings(String),
    FocusComposer,
    SetShortcutHints(bool),
    DismissChatLockHint,
    OpenLockedFolder,
    UnlockLockedFolder(String),
    CreateChatLockCode(String),
    MessageYourself,
    CloseLockedFolder,
    SetChatLockCode(Option<String>),
    ScrollToBottom,
    /// Scrolls the open chat by about a page, or to the top of its history.
    ScrollPage(Scroll),
    /// Moves the open chat's current message, from its focused message list.
    MessageCursor(crate::ui::list_nav::Step),
    /// Gives the open chat's message list keyboard focus.
    FocusMessages,
    /// Opens a message's context menu in the open chat, from the keyboard.
    OpenMessageMenu(String),
    /// The menu asked for by `OpenMessageMenu` is open: stop asking, so it
    /// opens once and closes as any menu does.
    MessageMenuOpened,
    /// Scrolls the open chat to a message.
    ScrollTo(String),
    /// Goes to a replied message from the keys: as `ScrollTo`, but the
    /// message list moves only once the message is loaded.
    GoToReplied(String),
    /// Updates chat-list search text.
    Search(String),
    CheckForUpdates,
    ShowUpdate,
    CloseUpdate,
    DownloadUpdate,
    InstallUpdate,
    SetTheme(crate::settings::ThemeChoice),
    /// Draws the interface in the platform's font or in the bundled Inter.
    SetFont(crate::settings::FontChoice),
    /// Windows and Linux: draws WhatsappBro's own title bar and window buttons
    /// (`true`) or the desktop's. Decorations are fixed when a window is
    /// made, so the window is replaced.
    SetCustomTitlebar(bool),
    SetInterfaceLanguage(Option<crate::i18n::Locale>),
    SetCustomTheme(String),
    SetWallpaperColor(crate::settings::WallpaperColor),
    SetWallpaperDoodles(bool),
    /// Asks for an image to use as the chat wallpaper.
    PickWallpaperImage,
    /// Goes back to the wallpaper colour and deletes the copied image.
    RemoveWallpaperImage,
    ReloadThemes,
    OpenThemesFolder,
    SettingsChanged,
    /// Writes one WhatsApp account privacy category on the phone.
    SetAccountPrivacy {
        kind: crate::privacy::PrivacyKind,
        choice: crate::privacy::PrivacyChoice,
    },
    /// Registers or removes the login entry that starts WhatsappBro in the tray.
    SetStartWithSystem(bool),
    /// Sets the sound for mentions and replies to us (`true`) or for
    /// other new messages.
    SetNotificationSound {
        mention: bool,
        sound: crate::settings::NotificationSound,
    },
    /// Asks for an audio file to use as a notification sound.
    PickNotificationSound {
        mention: bool,
    },
    /// Sets a chat's own notification sound; `None` follows Settings.
    SetChatSound {
        chat: ChatId,
        sound: Option<crate::settings::NotificationSound>,
    },
    /// Asks for an audio file for one chat's notifications.
    PickChatSound(ChatId),
    /// Sets a chat's own voice message speed; `None` follows Settings.
    SetChatVoiceSpeed {
        chat: ChatId,
        speed: Option<f32>,
    },
    /// Changes a chat's disappearing-message timer; `0` turns it off.
    SetDisappearingTimer {
        chat: ChatId,
        seconds: u32,
    },
    /// Asks for a folder for new downloads.
    PickDownloadFolder,
    /// Changes our display name and About text; `None` keeps the current one.
    SetProfile {
        name: Option<String>,
        about: Option<String>,
    },
    /// Asks for a picture and makes it our profile picture.
    PickProfilePicture,
    /// Opens the group name editor in the group info dialog, starting from
    /// the current name.
    EditGroupName(String),
    /// Closes the group name editor without renaming.
    CloseGroupName,
    /// Renames a group on WhatsApp; the editor closes.
    SetGroupName {
        chat: ChatId,
        name: String,
    },
    /// Opens the group description editor, holding the current text.
    EditGroupDescription(String),
    /// Closes the group description editor without changing it.
    CloseGroupDescription,
    /// Changes a group's description on WhatsApp; the editor closes. Empty
    /// text removes it.
    SetGroupDescription {
        chat: ChatId,
        description: String,
    },
    /// Asks for a picture and makes it the group's photo.
    PickGroupPicture(ChatId),
    /// Removes the group's photo.
    RemoveGroupPicture(ChatId),
    /// Sets or resets (`None`) the folder for new downloads.
    SetDownloadFolder(Option<PathBuf>),
    /// Keeps archived chats archived when a new message comes, or not.
    SetKeepChatsArchived(bool),
    /// Saves the proxy setting and reconnects. Empty follows the environment.
    SetProxy(String),
    /// Plays a notification sound once, as a preview.
    PreviewSound(crate::settings::NotificationSound),
    ZoomBy(f32),
    ResetZoom,
    /// Requests a pairing code for a phone number.
    PairWithPhone(String),
    /// Unlinks the device remotely and locally.
    Unlink,
    /// Hides everything behind the app lock, when a password is set.
    LockApp,
    /// Tries the password typed on the lock screen.
    UnlockApp,
    /// Opens (`true`) or closes the lock screen's question about unlinking.
    ForgotAppPassword(bool),
    /// Unlinks this computer from the lock screen. The lock lifts, and its
    /// password is forgotten, once WhatsApp has unlinked it.
    UnlinkLockedApp,
    /// Opens a password form in Settings, or closes it with `None`.
    AppLockForm(Option<crate::app_lock::FormMode>),
    /// Submits the Settings password form.
    SubmitAppLockForm,
    /// How long WhatsappBro may go unused before it locks.
    SetAutoLock(crate::settings::AutoLock),
    Reconnect,
    /// Sets aside an archive whose key is gone and links again.
    StartOverArchive,
    Quit,
    /// Shows the window, creating it when running headless.
    ShowWindow,
    /// Closes the window while keeping the app in the tray.
    HideWindow,
    /// Applies the configured close-button behavior.
    CloseWindow,
    /// Shows another linked account in the window.
    SwitchAccount(AccountId),
    /// Moves to the next (`1`) or previous (`-1`) account, wrapping round.
    CycleAccount(i8),
    /// Starts linking another number beside the ones already here.
    AddAccount,
    /// Leaves an account being added before it was linked.
    CancelAddAccount,
    /// Unlinks an account and deletes what is stored here for it.
    RemoveAccount(AccountId),
    /// Deletes one account's cached attachments, never its archive.
    ClearMediaCache(AccountId),
    /// Turns one account's desktop notifications on or off, from the account
    /// switcher, without showing that account. It stays linked either way.
    SetAccountNotifications(AccountId, bool),
    /// Mutes until Unix time, indefinitely with `Some(0)`, or unmutes with `None`.
    SetMuted(ChatId, Option<i64>),
    /// Moves a chat into or out of the locked folder.
    SetLocked(ChatId, bool),
    /// Sends pending attachments with the composer text as caption.
    SendPending {
        /// Account and mentions captured when the composer queues the send.
        account: AccountId,
        chat: ChatId,
        caption: String,
        mentions: Vec<crate::app::ComposerMention>,
    },
    /// Removes one pending attachment.
    RemovePending(usize),
    /// Sends the one eligible staged photo as a WhatsApp view-once message.
    SetPendingViewOnce(bool),
    /// Opens the cropper on a staged picture.
    EditPicture(crate::app::AttachmentId),
    /// Keeps the crop and the turn, replacing the staged picture.
    ApplyPictureEdit,
    /// Closes the cropper, leaving the staged picture as it was.
    CancelPictureEdit,
    /// Removes all pending attachments.
    ClearPending,
}
