//! Application state and the frame loop.
//!
//! Views queue [`Action`]s while drawing. The app applies them after the frame
//! and processes backend events.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::account::Account;
use crate::audio::{Player, Recorder};
use crate::backend::{Backend, Command, Event, LinkStatus, Refusal, Unsent, Waker};
use crate::i18n::Locale;
use crate::image_preview::PreviewState;
use crate::model::{
    AccountId, Action, Chat, ChatFilter, ChatId, ChatMedia, Contact, Content, Delivery, Dialog,
    Gif, GifError, InfoPanel, InfoView, Label, Media, MediaState, Message, Page, PickerTab, Scroll,
    SidebarDisplayMode, StickerPack, StickerShelf, Toast, ToastKind,
};
use crate::nav::{History, Location};
use crate::paths::AppDirs;
use crate::settings::{AccountRoster, NotificationSound, Settings, ThemeChoice};
use crate::single_instance::{ControlCommand, Guard};
use crate::theme::{self, Palette};

/// The notice a failed attachment download shows, in the chat bubble and in
/// the viewer alike: an expired file has a name of its own.
fn download_notice(error: String) -> String {
    if error.contains("403") || error.contains("404") {
        "No longer available on WhatsApp's servers".to_owned()
    } else {
        error
    }
}

/// Initial and incremental message-page size.
pub const PAGE: usize = 60;
/// Minimum delay between phone history requests.
const PHONE_COOLDOWN: Duration = Duration::from_secs(6);
/// WhatsApp message-edit window.
pub const EDIT_WINDOW: Duration = Duration::from_secs(15 * 60);
/// WhatsApp revoke-for-everyone window.
pub const REVOKE_WINDOW: Duration = Duration::from_secs(2 * 24 * 60 * 60);

/// Pause, in seconds, after which a trackpad gesture ends and a new one
/// picks its own pane, as fastframe-scroll ends one. Measured on the frame's
/// input clock (`InputState::time`), not on the wall clock, so a slow frame
/// is not taken for a pause and tests can run it at their pace.
const SCROLL_GESTURE_GAP: f64 = 0.15;
/// How long a finished call's outcome stays on screen before the surface goes away, about what
/// WhatsApp's own clients show "Call ended" for. A call the reader hung up or declined here goes at
/// once instead: they know how it ended.
const CALL_FAREWELL: Duration = Duration::from_millis(1500);

/// A video call's picture on the GPU, and the frame it was last filled from.
pub struct CallTexture {
    pub texture: egui::TextureHandle,
    pub frame: std::sync::Arc<egui::ColorImage>,
}

/// A pane that scrolls on its own, which a scroll gesture stays with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPane {
    /// The chat list, or the rail's avatars while the list is hidden.
    Chats,
    /// The open chat's messages.
    Messages,
}

/// Keeps a scroll gesture, glide included, with the pane it began over
/// (#274). egui scrolls whichever scroll area is under the pointer, so a
/// gesture that drifted over the other pane moved that one instead, and so
/// did the rest of its glide. The panes say where they are each frame; while
/// a gesture lasts, vertical scrolling with the pointer away from its pane is
/// taken from egui and handed to that pane, which applies it itself.
#[derive(Default)]
pub struct ScrollRoute {
    /// Where each pane was drawn in the last frame.
    placed: Vec<(ScrollPane, egui::Rect)>,
    /// Where each pane is drawn in this frame. Behind a lock so a view can
    /// record it while other parts of the app are borrowed.
    placing: std::sync::Mutex<Vec<(ScrollPane, egui::Rect)>>,
    /// The pane the gesture under way began over.
    owner: Option<ScrollPane>,
    /// When the gesture last had input, in egui input time.
    last_input: Option<f64>,
    /// Whether the gesture's fingers lifted: new input starts another.
    lifted: bool,
    /// Scrolling taken for the owner this frame.
    carry: Option<(ScrollPane, f32)>,
}

impl ScrollRoute {
    /// Records where `pane` is drawn this frame.
    pub fn place(&self, pane: ScrollPane, rect: egui::Rect) {
        self.placing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((pane, rect));
    }

    /// Whether a gesture that began over a pane is still under way, so a
    /// wheel reaching something else only passes over it.
    pub fn busy(&self) -> bool {
        self.owner.is_some()
    }

    /// The vertical scrolling taken for `pane` from over another place this
    /// frame, for the pane to apply with `Ui::scroll_with_delta`.
    pub fn take(&mut self, pane: ScrollPane) -> f32 {
        match self.carry {
            Some((to, delta)) if to == pane => {
                self.carry = None;
                delta
            }
            _ => 0.0,
        }
    }

    /// Picks the gesture's pane and takes its scrolling from elsewhere.
    /// `moved` is whether wheel input arrived this frame, `lifted` whether
    /// the fingers left the trackpad, and `gliding` whether fastframe-scroll's
    /// glide is still adding to the scroll.
    fn route(&mut self, ctx: &egui::Context, moved: bool, lifted: bool, gliding: bool) {
        self.placed = std::mem::take(self.placing.get_mut().unwrap_or_else(|p| p.into_inner()));
        self.carry = None;
        let now = ctx.input(|input| input.time);
        // Floating layers, such as menus and dialogs, are no pane.
        let under = ctx
            .input(|input| input.pointer.hover_pos())
            .filter(|pos| {
                ctx.layer_id_at(*pos)
                    .is_none_or(|layer| layer.order == egui::Order::Background)
            })
            .and_then(|pos| {
                self.placed
                    .iter()
                    .find(|(_, rect)| rect.contains(pos))
                    .map(|(pane, _)| *pane)
            });
        let recent = self
            .last_input
            .is_some_and(|at| now - at < SCROLL_GESTURE_GAP);
        if moved {
            if self.lifted || !recent {
                self.owner = under;
            }
            self.last_input = Some(now);
            self.lifted = false;
        }
        self.lifted |= lifted;
        let settling = ctx.input(|input| input.smooth_scroll_delta != egui::Vec2::ZERO);
        if !moved && !gliding && !settling && !recent {
            self.owner = None;
        }
        let Some(owner) = self.owner else {
            return;
        };
        if under != Some(owner) && self.placed.iter().any(|(pane, _)| *pane == owner) {
            let delta = ctx.input_mut(|input| std::mem::take(&mut input.smooth_scroll_delta.y));
            if delta != 0.0 {
                self.carry = Some((owner, delta));
            }
        }
    }
}
/// Delay after the last keystroke before clearing typing state.
const COMPOSING_TIMEOUT: Duration = Duration::from_secs(4);
/// How long an info toast stays, including its fade.
pub const INFO_TOAST_LIFETIME: Duration = Duration::from_millis(3200);
/// Error toasts kept on screen at once; older ones give way to newer ones.
const MAX_ERROR_TOASTS: usize = 3;
/// Typing-state timeout when no stop event arrives.
const TYPING_TIMEOUT: Duration = Duration::from_secs(12);
/// How long the chat list's search waits after the last keystroke before it
/// scans the archive, which takes seconds on a long history.
const SEARCH_DELAY: Duration = Duration::from_millis(250);
/// How long other apps' media stays paused while the next voice message of a
/// run downloads. A stalled download must not keep music paused for good.
const VOICE_FETCH_HOLD: Duration = Duration::from_secs(10);

/// Loaded chat history and paging state.
#[derive(Default)]
pub struct Conversation {
    pub messages: Vec<Message>,
    /// Whether the local archive has no earlier messages.
    pub complete: bool,
    pub loading_older: bool,
    /// Whether the initial page was requested.
    pub requested: bool,
    /// Whether a phone history request is active.
    pub fetching_phone: bool,
    /// Whether the active phone request is the reader's own (see
    /// [`Command::FetchOlder`]).
    pub phone_explicit: bool,
    /// Whether phone history is exhausted or unavailable.
    pub phone_exhausted: bool,
    /// Last phone response time for request throttling.
    pub phone_answered: Option<Instant>,
    /// Consecutive empty phone responses used for backoff.
    pub phone_misses: u32,
    /// Whether messages arrived after the latest phone request.
    pub phone_delivered: bool,
    /// The height each row last took, keyed by message id, so the transcript
    /// can skip rows far from the viewport instead of laying them out.
    pub(crate) rows: HashMap<String, RowHeight>,
    /// The keyboard page, Home, or End scroll under way in the message list.
    pub(crate) key_scroll: Option<KeyScroll>,
}

/// A keyboard scroll the message list eases through, one instant step per
/// frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct KeyScroll {
    pub kind: Scroll,
    /// For PgUp/PgDn, the signed `scroll_with_delta` distance still to cover.
    pub remaining: f32,
    /// `ui.input().time` when it started.
    start: f64,
    duration: f32,
    /// The eased progress already applied, from 0 to 1.
    progress: f32,
}

impl KeyScroll {
    pub fn new(kind: Scroll, remaining: f32, start: f64, duration: f32) -> Self {
        Self {
            kind,
            remaining,
            start,
            duration,
            progress: 0.0,
        }
    }

    /// Advances the easing to `now` and returns the share of the distance
    /// still to cover that this frame moves: all of it once time is up. A
    /// pass redone in the same frame gets 0.
    pub fn advance(&mut self, now: f64) -> f32 {
        let t = ((now - self.start) / f64::from(self.duration)).clamp(0.0, 1.0) as f32;
        if t >= 1.0 || self.progress >= 1.0 {
            self.progress = 1.0;
            return 1.0;
        }
        // Ease out: a scroll a held key restarts still moves at once.
        let eased = egui::emath::easing::cubic_out(t);
        let fraction = (eased - self.progress) / (1.0 - self.progress);
        self.progress = eased;
        fraction
    }

    pub fn done(&self) -> bool {
        self.progress >= 1.0
    }
}

/// A transcript row's height as last laid out or estimated.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RowHeight {
    pub height: f32,
    /// The egui pass the row was last laid out in; `None` for an estimate.
    pub pass: Option<u64>,
}

impl Conversation {
    fn merge(&mut self, incoming: Vec<Message>, older: bool) {
        // Prepend new older rows, but refresh duplicates too: on-demand
        // history can supply edits and phone ordering absent from our archive.
        let old_len = self.messages.len();
        let mut positions: HashMap<String, usize> = self
            .messages
            .iter()
            .enumerate()
            .map(|(index, message)| (message.id.clone(), index))
            .collect();
        for message in incoming {
            match positions.get(&message.id) {
                Some(&index) => {
                    let existing = &mut self.messages[index];
                    let media = existing
                        .content
                        .media()
                        .map(|media| (media.state.clone(), media.path.clone()));
                    *existing = message;
                    // Keep downloads in flight and files absent from a freshly
                    // classified copy. An incoming path takes precedence.
                    if let (Some((state, path)), Some(media)) =
                        (media, existing.content.media_mut())
                        && media.path.is_none()
                    {
                        media.state = state;
                        media.path = path;
                    }
                }
                None => {
                    positions.insert(message.id.clone(), self.messages.len());
                    self.messages.push(message);
                }
            }
        }
        if older {
            let added = self.messages.len() - old_len;
            self.messages.rotate_right(added);
        }
        self.sort();
    }

    fn sort(&mut self) {
        self.messages
            .sort_by_key(|message| (message.timestamp, message.history_order.unwrap_or(i64::MAX)));
    }

    pub fn message_mut(&mut self, id: &str) -> Option<&mut Message> {
        self.messages.iter_mut().find(|message| message.id == id)
    }

    pub fn message(&self, id: &str) -> Option<&Message> {
        self.messages.iter().find(|message| message.id == id)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Presence {
    pub online: bool,
    pub last_seen: Option<i64>,
}

/// Messages swept by dragging over them (#246): everything from the row
/// the drag began on to the row under the pointer joins what was selected
/// before, by the chat's order, so rows the list skipped count too.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sweep {
    pub chat: ChatId,
    pub anchor: String,
    /// The row under the pointer when the sweep last moved.
    pub to: String,
    base: Vec<String>,
}

/// Whether a message can join a selection, matching `Worker::forward_job`.
pub(crate) fn can_select(content: &Content) -> bool {
    !matches!(
        content,
        Content::Revoked
            | Content::PhoneOnly { .. }
            | Content::Unsupported { .. }
            | Content::Poll { .. }
            | Content::Interactive { .. }
            | Content::Call { .. }
            | Content::DisappearingTimer { .. }
    )
}

/// Adds the messages from `anchor` to `to` to a selection, in either
/// direction, keeping the chat's order and skipping content that cannot
/// be forwarded.
fn add_range(messages: &[Message], ids: &mut Vec<String>, anchor: &str, to: &str) {
    let position = |id: &str| messages.iter().position(|message| message.id == id);
    let (Some(from), Some(to)) = (position(anchor), position(to)) else {
        return;
    };
    let (from, to) = (from.min(to), from.max(to));
    for message in &messages[from..=to] {
        if can_select(&message.content) && !ids.contains(&message.id) {
            ids.push(message.id.clone());
        }
    }
    ids.sort_by_key(|id| position(id).unwrap_or(usize::MAX));
}

/// The info panel control the keyboard moves to after a view change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InfoFocus {
    /// The Back button, after the media row opened the media view.
    Back,
    /// The media row, after Back returned to the overview.
    MediaRow,
}

/// The "unread messages" divider of the open chat. It stays until another
/// chat opens, like on the phone.
#[derive(Clone, Debug, PartialEq)]
pub struct UnreadDivider {
    pub chat: ChatId,
    /// Unread incoming messages when the chat was opened.
    pub count: u32,
    /// The transcript has scrolled to it once.
    pub placed: bool,
}

/// A replied message the keys asked to go to while it was not loaded. It
/// ends quietly as soon as the reader moves on, as Alt+3's jump does.
#[derive(Clone)]
struct PendingFollow {
    chat: ChatId,
    message: String,
    /// The widget focused when it was asked: focus moved elsewhere ends it.
    focus: Option<egui::Id>,
    /// The frame it was asked in. A key or text in a later one ends it.
    frame: u64,
    /// Whether its own request for history toward the message is on its
    /// way. Only that request's answer can say the message is not there.
    asked: bool,
    /// That answer came empty: "Replied message not found" follows. A
    /// request that failed answers with its error instead
    /// (`Event::HistoryUnavailable`), and ends the wait.
    answered: bool,
}

/// How long the composer's text rests before its link is previewed.
const PREVIEW_PAUSE: f64 = 0.5;

/// The link preview for the message being written, with the account, chat
/// and link it was asked for. It shows only while all three are still the
/// ones on screen.
#[derive(Clone, Debug, PartialEq)]
pub struct ComposerPreview {
    pub account: AccountId,
    pub chat: ChatId,
    pub url: String,
    pub state: LinkPreviewState,
}

impl ComposerPreview {
    /// The preview, once it has come and was not dismissed.
    pub fn ready(&self) -> Option<&crate::model::ComposedPreview> {
        match &self.state {
            LinkPreviewState::Ready(preview) => Some(preview),
            LinkPreviewState::Loading | LinkPreviewState::Dismissed => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkPreviewState {
    /// Asked for; the card says it is loading.
    Loading,
    /// Shown above the composer, and sent with the message.
    Ready(crate::model::ComposedPreview),
    /// Taken away with its X, or nothing usable came back: no card, and
    /// this link is not asked for again.
    Dismissed,
}

/// The composer's link that a preview would be made for.
fn composer_link(text: &str) -> Option<String> {
    crate::safety::first_link(text).filter(|url| crate::safety::preview_url(url).is_some())
}

pub struct App {
    pub dirs: AppDirs,
    pub settings: Settings,
    /// Writes settings and the account roster on a thread of its own, so
    /// a save never stalls the window; flushed at exit and before a suspend.
    pub files: fastframe_file::Writer,
    /// Reads through the current window's native clipboard when available.
    clipboard_reader: ClipboardReader,
    /// Resolved interface language, from the setting or the system locale.
    pub locale: Locale,
    settings_dirty: bool,
    last_settings_save: Instant,
    pub roster: AccountRoster,
    pub accounts: Vec<Account>,
    pub active: usize,
    pub adding_account: bool,
    /// The account on screen when "Add account" was chosen, for Cancel.
    account_before_adding: Option<AccountId>,
    /// Whether the account switcher under our own avatar is open.
    pub account_menu: bool,
    pub palette: Palette,
    pub custom_themes: theme::Catalog,
    applied_dark: Option<bool>,
    /// Reveals a new palette from the middle of the window outwards.
    theme_transition: fastframe_theme::Transition,
    /// Whether palette changes are revealed. Off in tests, whose frames send
    /// no screenshots and would hold the old palette.
    pub reveal_theme_changes: bool,
    zoom_applied: bool,
    /// The wallpaper image named in the settings, decoded off this thread.
    pub wallpaper_image: crate::wallpaper::CustomImage,

    /// A sent message moves its chat up, so the chat list goes to the top,
    /// if it is near the top already (the list decides, from its offset).
    pub scroll_chats_to_top: bool,
    /// Image URIs whose file changed under them, for egui to read afresh on
    /// the next frame: it caches a picture by its URI for as long as it is
    /// on screen, and a chat's picture keeps one file name across changes.
    stale_images: Vec<String>,
    pub composer: String,
    composer_mentions: Vec<ComposerMention>,
    /// The link preview above the composer.
    pub composer_preview: Option<ComposerPreview>,
    /// egui time of the last composer change, while its pause runs.
    preview_typed_at: Option<f64>,
    /// The account, chat and composer text the preview watch saw last, to
    /// tell when it changes.
    preview_seen: Option<(AccountId, Option<ChatId>, String)>,
    /// Whether attachments were staged when the watch last saw a change, so
    /// staging or removing them makes it look again.
    preview_staged: bool,
    /// Byte offset of the `:` starting the active emoji query.
    pub emoji_start: Option<usize>,
    /// Keyboard-highlighted emoji in suggestions or the full picker.
    pub emoji_selected: usize,
    /// Byte offset of the `@` starting the active mention query.
    pub mention_start: Option<usize>,
    /// Keyboard-highlighted member in the mention suggestions.
    pub mention_selected: usize,
    /// Private quotes kept with their direct chat while switching conversations.
    /// Deletion tombstones prevent refused private sends from reviving a replacement chat.
    /// Account baseline, advanced on unlink without reusing an old destination lifetime.
    /// Reply target in the open chat.
    pub reply_to: Option<crate::model::ReplyTarget>,
    /// Outgoing message being edited.
    pub editing: Option<String>,
    composing: bool,
    last_keystroke: Option<Instant>,
    /// The search pane beside the open chat: its query, day filter and the
    /// matches it lists.
    pub chat_search_open: bool,
    pub chat_search: String,
    /// Matches in the open chat, newest first.
    pub chat_search_hits: Vec<Message>,
    /// Whether the archive held more matches than the pane lists.
    pub chat_search_truncated: bool,
    /// Whether an answer for the current query and day is still due.
    pub chat_search_pending: bool,
    /// The result the arrow keys have reached, if any.
    pub chat_search_selected: Option<usize>,
    /// Local day the in-chat search is limited to, if any.
    pub chat_search_day: Option<jiff::civil::Date>,
    /// Month the day filter shows.
    pub chat_search_month: jiff::civil::Date,
    pub chat_search_calendar: bool,
    /// Whether the pane's field should take focus.
    pub focus_chat_search: bool,
    /// The info panel beside the conversation, when open.
    pub info: Option<InfoPanel>,
    /// The listing of the panel's chat, once the worker has answered.
    pub info_media: Option<ChatMedia>,
    /// Whether a listing is on its way from the worker.
    pub info_media_pending: bool,
    /// Whether the chat changed while a listing was on its way, so it is
    /// asked for again once that one is in.
    info_media_stale: bool,
    /// The thumbnails the panel has registered with egui, freed when it
    /// closes or a listing drops them, rather than when they fall out of
    /// the resident window.
    pub(crate) info_textures: HashSet<String>,
    /// The texture name of each listed picture, in the listing's order.
    pub(crate) info_uris: Vec<String>,
    /// Texture names a new listing or another chat's left out, freed on
    /// the panel's next frame though the panel stays open.
    pub(crate) info_released: Vec<String>,
    /// The request the panel is waiting for; an earlier one's answer is
    /// ignored.
    info_media_request: u64,
    /// Whether the worker could not make the listing asked for last.
    pub info_media_failed: bool,
    /// The shown group's members in display order, sorted once per change
    /// rather than every frame.
    pub(crate) info_members: Option<(ChatId, Vec<(String, String)>)>,
    /// The shown group's invite link, asked for when its row is drawn and
    /// dropped with the panel: it is a secret, never kept longer.
    pub info_invite: Option<(ChatId, crate::group_admin::LinkState)>,
    /// The panel control that takes the keyboard on the next frame.
    pub(crate) info_focus: Option<InfoFocus>,
    /// Whether the locked-chats folder is open.
    pub locked_folder: bool,
    /// The verifier authenticated for this window session, never the code.
    chat_lock_session: Option<String>,
    pub chat_lock_entry: String,
    pub chat_lock_confirm: String,
    pub chat_lock_error: bool,
    pub new_chat_search: String,
    /// Last answer from the slow code verifier, keyed by what was checked.
    chat_lock_check: std::cell::RefCell<Option<(String, Option<String>, bool)>>,
    /// Receipts of the message whose "Message info" is open.
    pub message_receipts: Option<crate::model::MessageReceipts>,
    /// The group message the backend is following receipts for.
    pub(crate) receipts_watch: Option<(ChatId, String)>,
    /// The group invite link being previewed or joined.
    pub invite: Option<crate::model::GroupInvite>,
    /// Where the unread messages began when the open chat was opened.
    pub unread_divider: Option<UnreadDivider>,
    /// Messages selected in a chat, in the chat's order.
    pub selection: Option<(ChatId, Vec<String>)>,
    /// The message a Shift-click range starts from.
    selection_anchor: Option<String>,
    /// Messages being swept with the mouse held down, if any.
    pub(crate) sweep: Option<Sweep>,
    /// Whether files are being dragged over the window.
    pub dropping: bool,
    /// Where the Ctrl/Cmd+V shortcut stands across frames.
    paste_keys: PasteKeys,
    /// Open emoji, GIF, or sticker picker tab.
    pub picker: Option<PickerTab>,
    /// Picker anchor at the composer button.
    pub picker_anchor: Option<egui::Rect>,
    pub picker_search: String,
    /// Recent emoji as they stood when the emoji picker opened. The row keeps
    /// that order while the picker is open, so the same emoji can be sent
    /// again from where it was; it catches up the next time it opens (#294).
    pub picker_recent: Option<Vec<String>>,
    /// Whether the newly opened picker should focus search.
    pub picker_focus: bool,
    /// Message the full emoji reaction picker is targeting.
    pub reaction_target: Option<(ChatId, String)>,
    /// Control that opened the reaction picker.
    pub reaction_anchor: Option<egui::Rect>,
    /// The reaction picker came from a message's context menu, which stays
    /// open beside it.
    pub reaction_beside_menu: bool,
    /// One-shot: open this message's context menu, by chat and message id,
    /// when its bubble is next drawn. Set by the message list's keys that
    /// open it, and by demo pages; the menu then stays open until it is
    /// closed. A chat or page change drops a request not yet drawn.
    pub open_message_menu: Option<(ChatId, String)>,
    /// The reaction picker came from the message list's E: closing it
    /// returns focus to the list.
    pub reaction_from_list: bool,
    /// Demo/test: keep this chat row's context menu open.
    #[cfg(any(test, feature = "demo"))]
    pub open_chat_menu: Option<ChatId>,
    /// Demo/test: keep the open chat's header menu open.
    #[cfg(any(test, feature = "demo"))]
    pub open_header_menu: Option<ChatId>,
    /// Demo/test: keep this group member's menu open in the info panel.
    #[cfg(any(test, feature = "demo"))]
    pub open_member_menu: Option<ChatId>,
    /// Demo/test: keep the info panel's disappearing-timer menu open.
    #[cfg(any(test, feature = "demo"))]
    pub open_timer_menu: Option<ChatId>,
    /// Demo/test: keep the selection bar's delete menu open.
    #[cfg(any(test, feature = "demo"))]
    pub open_selection_delete_menu: bool,
    /// Emoji-grid header to scroll into view.
    pub emoji_jump: Option<&'static str>,
    /// Attachments pending in the composer.
    pub pending: Vec<Staged>,
    /// Whether the single staged photo will be sent as view-once media.
    pub(crate) pending_view_once: bool,
    /// The next identity to give a staged attachment.
    next_pending_id: AttachmentId,
    /// Whether the composer plus menu is open or closing.
    pub composer_tools_open: bool,
    /// In-chat audio player.
    pub player: Player,
    /// In-chat video player.
    pub video: crate::video::Player,
    /// Chat of the loaded video; leaving it stops the video.
    video_chat: Option<ChatId>,
    /// Video to play once its download finishes.
    video_wanted: Option<(ChatId, String)>,
    /// The replied message the keys asked to go to while it was not loaded:
    /// the list moves to it once history brings it, and stays put until then.
    pending_follow: Option<PendingFollow>,
    /// Chat whose voice messages carry on into the next unheard one when a
    /// clip ends. Leaving the chat, or playing a video, ends the run.
    voice_chat: Option<ChatId>,
    /// Chat of the clip in the player, whose speed it plays at. Unlike
    /// `voice_chat` it outlives a chat switch, as the clip keeps playing.
    voice_clip_chat: Option<ChatId>,
    /// Next voice message of a run, playing once its download finishes, and
    /// when the download began. Media stays paused for a short while meanwhile.
    voice_wanted: Option<(ChatId, String, Instant)>,
    /// Active voice recorder.
    pub recording: Option<Recorder>,
    /// A voice message the worker refused, kept with its chat so it can be
    /// sent again from that chat or discarded.
    pub(crate) unsent_voice: Option<(ChatId, Vec<f32>)>,
    /// Keeps other apps' music paused while recording or playing audio.
    media_hold: Option<crate::media_pause::Hold>,
    /// Only the real app pauses other apps' media, never tests or demos.
    pauses_media: bool,
    /// Image currently shown in the native preview.
    pub image_preview: Option<PreviewState>,
    /// The motion photo whose clip plays over it: its chat and message.
    pub motion_playing: Option<(ChatId, String)>,
    /// Sound sticker waiting on its audio download before auto-playing.
    sticker_audio_wanted: Option<(ChatId, String)>,
    /// Sticker currently shown large.
    pub sticker_view: Option<crate::image_preview::StickerPreview>,
    /// Photos and playable videos of the open chat, oldest first, as the viewer
    /// album lists them. Loaded when the viewer opens.
    pub viewer_media: Vec<crate::model::MediaItem>,
    /// Chat whose album `viewer_media` belongs to, so a late answer for another
    /// chat is dropped instead of shown.
    pub viewer_media_chat: Option<ChatId>,
    /// What each viewer item's download is doing, keyed by message id. The
    /// album reaches messages the transcript has not paged in, so their
    /// progress and their failure have nowhere else to live.
    pub viewer_media_state: HashMap<String, MediaState>,
    /// Message bodies registered for transcript copy formatting.
    pub copy_rows: std::sync::Arc<std::sync::Mutex<Vec<crate::transcript::Row>>>,
    /// Previous message-list rect used by the selection hook.
    pub selection_view: std::sync::Arc<std::sync::Mutex<Option<egui::Rect>>>,
    pub gif_query: String,
    pub gif_results: Vec<Gif>,
    pub gif_next_offset: Option<usize>,
    gif_request: u64,
    /// GIF ids whose animated preview was requested for the current results.
    pub gif_requested: HashSet<String>,
    /// Whether a GIF search is active.
    pub gif_pending: bool,
    pub gif_error: Option<GifError>,
    /// The list the sticker tab shows.
    pub sticker_shelf: StickerShelf,
    /// Text in the sticker search field.
    pub sticker_search: String,
    /// Emojis each listed sticker is tagged with.
    pub sticker_emojis: std::collections::HashMap<PathBuf, Vec<String>>,
    /// Text in the "New pack" field.
    pub sticker_pack_name: String,
    /// The picture being made into a sticker.
    pub sticker_draft: Option<crate::model::StickerDraft>,
    /// The staged picture being cropped, while the cropper is open.
    pub picture_edit: Option<crate::model::PictureEdit>,
    /// The staged picture whose size was asked for, and whose cropper that
    /// answer may still open. A size that arrives for anything else has been
    /// overtaken by a cancellation or by another picture, and opening the
    /// cropper on it would take the window off whoever has it now.
    pub picture_inspecting: Option<AttachmentId>,
    /// Whether the cropper asked for follows focus: asked for from the keys
    /// or with a screen reader, as `ui::overlay::followed` says at the time
    /// of asking. A file opens the cropper only once its size is read, in a
    /// later frame that no longer knows how it was asked for.
    pub picture_edit_followed: Option<bool>,
    /// Where the picture being written came from, by the attachment it will
    /// replace, so two edits in flight cannot swap their origins.
    pub picture_applying: std::collections::HashMap<AttachmentId, crate::model::PictureOrigin>,
    /// Where each cropped staged picture came from, by the attachment it
    /// replaced. Cropping it again starts from that original, and two pictures
    /// that happen to be written to the same file keep their own answer.
    pub picture_origins: std::collections::HashMap<AttachmentId, crate::model::PictureOrigin>,
    /// The pixels of a pasted picture being cropped again, keyed by the buffer
    /// they came from. Cropping a pasted picture leaves a file where the strip
    /// had the pixels, so the cropper has to draw from the buffer itself.
    pub picture_texture: Option<(usize, egui::TextureHandle)>,
    /// A pack shared in a chat, being viewed: the pack and its publisher.
    pub sticker_preview: Option<(StickerPack, String)>,
    /// Whether the viewed pack is still downloading.
    pub sticker_preview_pending: bool,
    /// A pack just created here, selected once the backend lists it.
    sticker_pack_created: Option<String>,
    /// The wheel step, and on Linux the touchpad's scale, glide and axis
    /// lock.
    pub(crate) scrolling: fastframe_scroll::Scrolling,
    /// Keeps a scroll gesture with the pane it began over.
    pub scroll_route: ScrollRoute,

    pub page: Page,
    pub dialog: Option<Dialog>,
    /// Places visited in this window, for the mouse's back and forward
    /// buttons. Cleared when the account on screen changes.
    nav_history: History,
    /// Chat filter in the forwarding destination dialog.
    pub forward_search: String,
    /// Recipients chosen in the forwarding dialog, all chats of the account
    /// on screen, in the order they were picked.
    pub forward_recipients: Vec<ChatId>,
    /// Whether the forwarding dialog shows its recipients for confirmation.
    pub forward_reviewing: bool,
    /// How many recipients the forwarding dialog's messages may have.
    pub forward_limit: usize,
    /// The group name being typed in the group info dialog.
    pub group_name_edit: Option<String>,
    /// The group description being typed in the info panel.
    pub group_description_edit: Option<String>,
    /// The new-contact dialog's "Save to phone" box.
    pub new_contact_to_phone: bool,
    pub sidebar_visible: bool,
    /// Demo/test: keep this starred row's context menu open.
    #[cfg(any(test, feature = "demo"))]
    pub open_list_menu: Option<(ChatId, String)>,
    /// Name typed in the label manager.
    pub label_name: String,
    /// Colour the manager will use for the next label.
    pub label_color: String,
    /// Label being renamed, with the name being typed.
    pub label_editing: Option<(String, String)>,
    /// Label the chat list shows; `None` shows every chat.
    pub label_filter: Option<String>,
    /// Chats opened from the Unread list, kept there until the filter changes.
    unread_kept: HashSet<ChatId>,
    pub toasts: Vec<Toast>,
    pub actions: Vec<Action>,
    /// Invalidates editor history when a composer closes and reopens before
    /// another frame, including a new session reusing the same account id.
    composer_undo_epoch: u64,
    /// Text a link put in the composer, with the chat it belongs to. Text the
    /// reader never changed is not their draft, so a chat they leave does not
    /// store it in place of the one they wrote.
    prefilled: Option<(ChatId, String)>,
    /// Actions queued by a backend event, applied on that account after the frame.
    deferred_account_actions: Vec<(AccountId, Action)>,
    /// Set while the events of an account that is not on screen are being
    /// applied: they update that account only, never the window's composer,
    /// dialogs, playback, or read state.
    events_hidden: bool,
    /// A newer release than this build, once GitHub has said so.
    pub update: Option<crate::updates::Release>,
    last_update_check: Option<Instant>,
    notified_update_version: Option<String>,
    update_notification_clicked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub show_update: bool,
    pub update_checking: bool,
    pub update_download: crate::updates::DownloadState,
    pub update_support: Option<Result<crate::updates::Installation, String>>,
    update_inspecting: bool,
    pub update_arguments: Vec<String>,
    /// Whether to scroll the conversation to its newest message.
    pub scroll_to_bottom: bool,
    /// One-shot: an explicit jump (Ctrl+End, or the return-to-bottom button)
    /// must reach the bottom even while a message bubble retains keyboard
    /// focus, unlike `scroll_to_bottom` set for other reasons (opening a
    /// chat, sending a message), which still defers to that focus so it is
    /// not pulled out from under a keyboard-navigating reader.
    pub scroll_to_bottom_forced: bool,
    /// A pending page-relative scroll for the open chat, consumed by its
    /// message list on the next frame.
    pub scroll_page: Option<Scroll>,
    /// Whether the conversation was at the bottom last frame.
    pub at_bottom: bool,
    /// Message id to scroll into view.
    pub scroll_anchor: Option<String>,
    /// A message reached from a quote or a search result, which flashes
    /// once it is in view so the eye finds it.
    pub jump_highlight: Option<JumpHighlight>,
    /// The current message of each chat's message list, by id: where the
    /// arrows move from and what a screen reader reads. A chat without one
    /// starts on its newest message.
    pub message_cursor: HashMap<ChatId, String>,
    /// The newest message the keys took the list's cursor to, with its chat,
    /// at the true bottom. While the cursor stays on it, the list holds the
    /// view at the bottom as the return-to-bottom button does, so messages
    /// arriving after it are followed.
    pub cursor_followed: Option<(ChatId, String)>,
    /// One-shot: scroll the open chat's current message into view.
    pub reveal_cursor: bool,
    /// Whether the open chat's message list had keyboard focus in the last
    /// frame drawn. Actions cannot see egui focus, so the list records it.
    pub messages_focused: bool,
    /// One-shot: give the open chat's message list keyboard focus when it is
    /// next drawn.
    pub focus_messages: bool,
    /// A read-only chat's message list asked for focus in a pass that drew
    /// it hidden: the chat it was for, which a later visible pass of that
    /// chat honours, and no other chat.
    pub(crate) list_focus_deferred: Option<ChatId>,
    pub focus_composer: bool,
    pub focus_search: bool,
    /// What the Settings page is filtered by.
    pub settings_search: String,
    pub focus_settings_search: bool,
    pub quit_requested: bool,
    pub window_focused: bool,
    /// A notification went out this frame: highlight the taskbar entry of a
    /// window that is open but not focused.
    wants_attention: bool,
    /// The live call, or the outcome of the one that just ended. One call at
    /// a time across every account: there is one microphone.
    pub call: Option<crate::calls::CallUpdate>,
    /// The account the call is on, which need not be the one on screen.
    pub call_account: Option<AccountId>,
    /// When a finished call's surface should disappear.
    call_surface_until: Option<Instant>,
    /// The microphones and speakers the call screen offers.
    pub call_devices: crate::calls::DeviceList,
    /// Whether the call screen shows its device pickers.
    pub call_devices_open: bool,
    /// Whether the full call screen is put aside so a chat can be read while
    /// the call runs. The call itself is untouched; a bar offers the way back.
    pub call_surface_hidden: bool,
    /// Whether the call surface has taken the whole screen. A window state:
    /// leaving it never touches the call, and a call that ends puts the
    /// window back itself.
    pub call_fullscreen: bool,
    /// The incoming call the desktop was told about, so its notification can
    /// be taken back once it is answered or given up.
    call_notified: Option<u64>,
    /// The incoming call (by generation) whose notification may sound, so
    /// its ringtone plays: notifications on, a sound chosen, and a chat that
    /// is not muted, archived or locked.
    call_rings: Option<u64>,
    /// The incoming call (by generation) whose Accept was clicked. Answering
    /// takes seconds, and the call keeps ringing on screen until it is up, so
    /// Accept stays disabled meanwhile and a second click is not sent.
    call_answering: Option<u64>,
    /// The ringback and ringtone, played on the default output in the real
    /// app and only tracked in tests and demos.
    call_tones: crate::call_tones::Tones,
    /// The call the reader hung up or declined here: it left the screen at
    /// once, and the worker's last updates about it are not drawn again.
    call_dismissed: Option<u64>,
    /// Set when the reader hangs up a call still being placed, so the worker
    /// does not send its offer.
    call_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// When the call on screen was placed here, while the worker has not
    /// said anything about it yet.
    call_placed: Option<Instant>,
    /// The newest camera preview and peer picture of a video call.
    pub call_local_frame: Option<std::sync::Arc<egui::ColorImage>>,
    pub call_remote_frame: Option<std::sync::Arc<egui::ColorImage>>,
    /// The textures those pictures are drawn through, updated in place rather
    /// than made afresh for every frame.
    pub call_local_texture: Option<CallTexture>,
    pub call_remote_texture: Option<CallTexture>,
    /// The newest picture of each group member whose video is arriving, by chat id, and the
    /// texture each is drawn through.
    pub call_member_frames: HashMap<String, std::sync::Arc<egui::ColorImage>>,
    pub call_member_textures: HashMap<String, CallTexture>,
    /// Whether WhatsappBro starts at login, when this installation supports it.
    pub start_with_system: Option<bool>,
    /// The read or change of the login item running on its thread.
    login_item: crate::autostart::LoginItem,
    /// Cross-thread window repaint handle.
    waker: Waker,
    tray: Option<fastframe_tray::Tray>,
    /// Whether this run may have a tray item at all (`AppOptions::tray`).
    tray_allowed: bool,
    /// The tray item could not be made while the setting wants one.
    tray_failed: bool,
    /// Dock clicks on macOS, which bring a closed window back with or without
    /// a menu-bar item. `None` elsewhere, and in tests and demos.
    dock: Option<fastframe_tray::Dock>,
    /// The unread level the tray icon shows (`util::tray_badge_level`).
    tray_badge: u32,
    /// A new window asks for the focus with its first frame.
    wants_focus: bool,
    /// When the wheel last switched account.
    account_wheeled: Option<Instant>,
    /// When the panel's light or dark style was last read.
    tray_colour_checked: Option<Instant>,
    /// Sleep and wake as the system reports them. Tests and demo runs get a
    /// fixed one that reads nothing from the machine.
    power: fastframe_power::Power,
    /// The desktop portal's light or dark preference, which winit does not
    /// report on Linux. Tests and demo runs read none.
    #[cfg(target_os = "linux")]
    system_appearance: Option<crate::appearance::SystemAppearance>,
    /// Stands in for whether a panel shows the tray item, which tests cannot
    /// spawn.
    #[cfg(test)]
    test_tray_shown: Option<bool>,
    /// Stands in for the compositor raising the window, so tests never run
    /// its command line tool.
    #[cfg(test)]
    test_raised: bool,
    /// Whether the tray menu offers "Lock WhatsappBro": whether an app lock
    /// password was set when it last changed.
    tray_lockable: bool,
    /// Whether the app is running without a window.
    pub window_hidden: bool,
    /// Whether window close should keep the process running.
    pub hide_intent: bool,
    /// Whether a headless app should create a window.
    pub wants_show: bool,
    /// A hidden start whose tray item no panel shows yet waits until then
    /// for one to appear, and shows the window if none has (#429).
    tray_wait: Option<Instant>,
    /// The last click on the Windows tray icon that did something.
    tray_clicked: Option<Instant>,
    /// Whether the window has the desktop's focus, as of the last frame.
    has_focus: bool,
    /// When the window last lost the focus.
    focus_left: Option<Instant>,
    /// Whether this session draws through Wayland, where a compositor ignores
    /// a programmatic focus or unminimize request and the window is closed and
    /// reopened instead.
    wayland: bool,
    /// Whether the current window close should reopen a fresh one at once
    /// (`Closed::Reopen`) rather than stop drawing.
    reopen: bool,
    /// Requests received from later launches.
    control_commands: Option<std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>>>,
    /// Chats and messages from clicked notifications.
    notification_opens: std::sync::Arc<std::sync::Mutex<Vec<crate::notify::NotificationTarget>>>,
    notifications: crate::notify::Notifications,
    /// Unread count on the taskbar icon, where the desktop reads it. `None`
    /// for demo and test runs, which must not touch the real taskbar.
    badge: Option<crate::notify::Badge>,
    /// The app lock: whether the window shows only the lock screen, the
    /// inactivity count, and the Settings password form.
    pub app_lock: crate::app_lock::AppLock,
    /// Spoken announcements for screen readers, emitted every frame.
    pub announcer: crate::announcer::Announcer,
    /// Whether "Connection lost" was announced, so the way back is announced
    /// too while the startup connection stays silent.
    announced_offline: bool,
    /// "Connecting" is spoken once per offline episode, not on every retry.
    announced_connecting: bool,
    /// Embedded BitChord music player (`None` in headless tests).
    music: Option<whatsappbro_music::MusicHost>,
}

/// A message that flashes after a jump to it, as WhatsApp does.
#[derive(Clone, Debug, PartialEq)]
pub struct JumpHighlight {
    pub chat: ChatId,
    pub message: String,
    /// When the message came into view, in egui's input time; `None` until
    /// then.
    pub since: Option<f64>,
}

impl JumpHighlight {
    /// How long the flash lasts, in seconds.
    pub const DURATION: f64 = 2.0;

    pub fn new(chat: ChatId, message: String) -> Self {
        Self {
            chat,
            message,
            since: None,
        }
    }

    /// The flash's strength `elapsed` seconds after the message came into
    /// view: a quick rise, a hold, then a fade to nothing.
    pub fn strength(elapsed: f64) -> f32 {
        const RISE: f64 = 0.15;
        const HOLD: f64 = 0.9;
        let strength = if elapsed < 0.0 {
            0.0
        } else if elapsed < RISE {
            elapsed / RISE
        } else if elapsed < HOLD {
            1.0
        } else {
            1.0 - (elapsed - HOLD) / (Self::DURATION - HOLD)
        };
        strength.clamp(0.0, 1.0) as f32
    }
}

/// Attachments and their quote belong to one chat in one account.
#[derive(Default)]
pub(crate) struct AttachmentDraft {
    /// Kept with their names, so what is remembered about a picture survives
    /// a switch and cropping it again still starts from its original rather
    /// than from the crop that came out of it.
    pub(crate) pending: Vec<Staged>,
    pub(crate) view_once: bool,
    quoting: Option<crate::model::ReplyTarget>,
}

/// Localizes known number-lookup failures while preserving unknown failure details.
fn contact_failure_message(locale: crate::i18n::Locale, error: &str) -> String {
    match error {
        "Could not check the number. Please try again." => {
            crate::i18n::gettext(locale, "Could not check the number. Please try again.")
                .into_owned()
        }
        "This number is not on WhatsApp" => {
            crate::i18n::gettext(locale, "This number is not on WhatsApp").into_owned()
        }
        "Not connected to WhatsApp" => {
            crate::i18n::gettext(locale, "Not connected to WhatsApp").into_owned()
        }
        "Enter a valid international phone number" => {
            crate::i18n::gettext(locale, "Enter a valid international phone number").into_owned()
        }
        _ => error.to_owned(),
    }
}

/// Attachment pending in the composer.
pub enum Pending {
    /// Clipboard image as straight-alpha RGBA and optional preview.
    Picture {
        width: usize,
        height: usize,
        rgba: std::sync::Arc<Vec<u8>>,
        texture: Option<egui::TextureHandle>,
    },
    File(PathBuf),
    /// A file to send as a document with its own bytes, even a picture.
    Document(PathBuf),
}

/// What names a staged attachment. It is handed out when the attachment is
/// staged and never changes afterwards, so work that finishes later can say
/// which attachment it belongs to instead of which place in the strip it sat
/// in when the work started.
pub type AttachmentId = u64;

/// One attachment in the strip, with the identity it keeps while it is staged.
pub struct Staged {
    pub id: AttachmentId,
    pub item: Pending,
    /// Bounded pixels retained so a replacement window can upload them again.
    pub preview: Option<std::sync::Arc<egui::ColorImage>>,
}

impl App {
    /// Stages an attachment and answers with the identity the backend names
    /// when it is done with it.
    pub fn stage(&mut self, item: Pending) -> AttachmentId {
        let staged = self.prepare_staged(item);
        let id = staged.id;
        self.pending.push(staged);
        id
    }

    /// Give a new attachment its identity and queue any expensive preview work.
    fn prepare_staged(&mut self, item: Pending) -> Staged {
        let id = self.next_attachment_id();
        if let Pending::Picture {
            width,
            height,
            rgba,
            texture: None,
        } = &item
            && (*width > crate::backend::picture_edit::PREVIEW_SIDE
                || *height > crate::backend::picture_edit::PREVIEW_SIDE)
        {
            self.backend.send(Command::PreparePicturePreview {
                target: id,
                width: *width,
                height: *height,
                rgba: std::sync::Arc::clone(rgba),
            });
        }
        Staged {
            id,
            item,
            preview: None,
        }
    }

    /// Whether exactly one staged photo can be sent with WhatsApp's view-once
    /// restriction. Documents and batches cannot carry this option.
    pub(crate) fn pending_supports_view_once(&self) -> bool {
        matches!(
            self.pending.as_slice(),
            [Staged {
                item: Pending::Picture { .. },
                ..
            }]
        ) || matches!(
            self.pending.as_slice(),
            [Staged { item: Pending::File(path), .. }]
                if Pending::is_view_once_photo_file(path)
        )
    }

    fn set_pending_view_once(&mut self, view_once: bool) {
        self.pending_view_once = view_once && self.pending_supports_view_once();
    }

    /// The identity for the next attachment, whether it lands in the composer
    /// or in a chat's draft.
    fn next_attachment_id(&mut self) -> AttachmentId {
        let id = self.next_pending_id;
        self.next_pending_id += 1;
        id
    }

    /// Where a staged attachment sits now, if it is still staged at all. Where
    /// it sits moves when another attachment is removed, so nothing holds on to
    /// the answer.
    pub fn staged_at(&self, id: AttachmentId) -> Option<usize> {
        self.pending.iter().position(|staged| staged.id == id)
    }

    /// Forgets what was remembered about attachments that are no longer staged,
    /// so neither map keeps an entry for every picture ever cropped, and a
    /// removed picture's original does not outlive it. Attachments waiting in
    /// a chat's draft are still kept, so what is remembered about them stays
    /// with them until that draft goes. What is remembered is shared by every
    /// account, while drafts are not, so all of them are looked at rather than
    /// the one on screen: a picture waiting in another account is still a
    /// picture, and coming back to it must still know where it came from.
    pub fn forget_unstaged_pictures(&mut self) {
        let mut live: Vec<AttachmentId> = self.pending.iter().map(|staged| staged.id).collect();
        for account in &self.accounts {
            for draft in account.attachment_drafts.values() {
                live.extend(draft.pending.iter().map(|staged| staged.id));
            }
        }
        self.picture_origins.retain(|id, _| live.contains(id));
        self.picture_applying.retain(|id, _| live.contains(id));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// A display-name mention selected in the composer and captured with a send.
pub struct ComposerMention {
    id: String,
    name: String,
}

impl Pending {
    /// Whether the composer can preview the file as an image.
    pub fn is_picture_file(path: &std::path::Path) -> bool {
        mime_guess2::from_path(path)
            .first()
            .is_some_and(|mime| mime.type_() == "image")
    }

    /// Whether the composer can preview the file as a video.
    pub fn is_video_file(path: &std::path::Path) -> bool {
        crate::model::gallery_kind_for_path(path) == Some(crate::model::GalleryKind::Video)
            || mime_guess2::from_path(path)
                .first()
                .is_some_and(|mime| mime.type_() == "video")
    }

    /// Whether this file can be decoded and sent as a WhatsApp view-once photo.
    pub fn is_view_once_photo_file(path: &std::path::Path) -> bool {
        mime_guess2::from_path(path)
            .first_raw()
            .is_some_and(|mime| matches!(mime, "image/jpeg" | "image/png" | "image/webp"))
    }
}

/// Whether this session draws through Wayland, where a compositor ignores an
/// app's request to focus or unminimize one of its own windows: winit's
/// Wayland `focus_window` is a no-op and `set_minimized(false)` only warns.
/// Mirrors winit's own choice: Wayland when either variable is non-empty.
#[cfg(target_os = "linux")]
fn wayland_session() -> bool {
    ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
        .into_iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// Wayland is Linux-only; elsewhere a window focuses and restores normally.
#[cfg(not(target_os = "linux"))]
fn wayland_session() -> bool {
    false
}

/// The app outlives its window: closing it with "keep running" on hides
/// WhatsappBro, and the tray, a notification or another launch brings it back.
impl fastframe_shell::Resident for App {
    fn closed(&self) -> fastframe_shell::Closed {
        if self.quit_requested {
            fastframe_shell::Closed::Quit
        } else if self.reopen {
            // The window was closed only to make a fresh one, which is how a
            // Wayland session brings a minimized or covered window forward.
            fastframe_shell::Closed::Reopen
        } else if self.hide_intent {
            fastframe_shell::Closed::Hide
        } else {
            fastframe_shell::Closed::Quit
        }
    }

    fn window_gone(&mut self) {
        App::window_gone(self);
    }

    fn headless_frame(&mut self, ctx: &egui::Context) -> fastframe_shell::Headless {
        self.background_frame(ctx);
        self.check_tray_wait(Instant::now());
        if self.quit_requested {
            fastframe_shell::Headless::Quit
        } else if self.wants_show {
            fastframe_shell::Headless::Show
        } else {
            fastframe_shell::Headless::Wait
        }
    }

    /// Without a tray there is no way back to a hidden window, so show it.
    /// A tray item no panel shows yet may only be early: a start at login
    /// can beat the desktop's tray watcher (GNOME's AppIndicator extension
    /// loads after the session's autostart apps), so the window waits
    /// `TRAY_WAIT` for a panel before it shows.
    fn start_hidden(&mut self) -> bool {
        if !self.has_tray() || !self.settings.keep_running_in_background {
            return false;
        }
        if !self.tray_shown() {
            self.tray_wait = Some(Instant::now() + TRAY_WAIT);
        }
        App::start_hidden(self);
        true
    }

    fn shutdown(&mut self) {
        App::shutdown(self);
    }
}

/// The least time between two switches of account by the wheel.
const ACCOUNT_WHEEL_REST: Duration = Duration::from_millis(250);

/// The index `step` along from `active` among `len` accounts, wrapping round,
/// when there is another account to go to.
fn cycled(active: usize, len: usize, step: i8) -> Option<usize> {
    (len > 1).then(|| (active + len).wrapping_add_signed(step.signum() as isize) % len)
}

/// How long a hidden start waits for a panel to show the tray item.
const TRAY_WAIT: Duration = Duration::from_secs(30);

/// How long quitting waits for the accounts' runtimes to finish their
/// work and disconnect.
const QUIT_WAIT: Duration = Duration::from_secs(10);

const TRAY_SHOW: &str = "show";
const TRAY_LOCK: &str = "lock";
const TRAY_QUIT: &str = "quit";

/// Whether the tray's `Event::Show` is a click on the tray icon, which should
/// toggle the window as Linux's left click does. Windows only: on macOS it is
/// a Dock click, which only ever shows it.
const TRAY_CLICK_TOGGLES: bool = cfg!(windows);
/// Pressing the Windows tray icon takes the focus from the window before the
/// release reports the click, so a window that lost it this recently counts
/// as in front.
const TRAY_FOCUS_GRACE: Duration = Duration::from_millis(600);
/// Windows reports each release of a double-click, one on either side of a
/// new window: the second one must not undo the first.
const TRAY_DOUBLE_CLICK: Duration = Duration::from_millis(500);

/// What a tray click asks for: a left click on Linux, or the menu's first
/// entry, toggles the window, and a left click on Windows does through
/// [`App::tray_click`]; a Dock click on macOS shows it. Clicking the macOS
/// menu-bar icon opens its menu.
fn tray_action(event: fastframe_tray::Event, window_hidden: bool) -> Option<Action> {
    use fastframe_tray::Event;
    Some(match event {
        Event::Show => Action::ShowWindow,
        Event::Toggle | Event::Menu(TRAY_SHOW) if window_hidden => Action::ShowWindow,
        Event::Toggle | Event::Menu(TRAY_SHOW) => Action::HideWindow,
        Event::Menu(TRAY_LOCK) => Action::LockApp,
        Event::Menu(TRAY_QUIT) => Action::Quit,
        Event::Menu(_) => return None,
    })
}

/// The tray item: WhatsappBro's icon, and a menu to show or hide the window,
/// to lock it while an app lock password is set, and to quit. The title and
/// the menu never name a chat, so they are safe while locked.
///
/// "Lock WhatsappBro" is always in the menu, hidden without a password;
/// `App::sync_tray` shows or hides it as the password is set or removed.
fn tray_config(lockable: bool) -> fastframe_tray::Config {
    use fastframe_tray::MenuItem;
    fastframe_tray::Config {
        id: "whatsappbro",
        title: "WhatsappBro".into(),
        icon: crate::util::app_icon_rgba,
        template_icon: Some(crate::util::tray_template_rgba),
        // The icon changes with the unread count, which a host that has the
        // installed icon's name would draw instead.
        themed_icon: false,
        menu: vec![
            MenuItem::action(TRAY_SHOW, "Show or hide WhatsappBro"),
            MenuItem::action(TRAY_LOCK, "Lock WhatsappBro").visible(lockable),
            MenuItem::Separator,
            MenuItem::action(TRAY_QUIT, "Quit"),
        ],
    }
}

/// Whether the tray item should be made now. Turning the setting off leaves
/// an item already made until the next start: fastframe-tray removes one only
/// on Windows, and an item dropped elsewhere stays with a dead menu.
fn wants_tray_item(allowed: bool, keep_running: bool, exists: bool) -> bool {
    allowed && keep_running && !exists
}

/// Whether closing the window keeps WhatsappBro running. On macOS the Dock
/// brings the window back, so closing it keeps WhatsappBro running as other Mac
/// apps do, and the setting decides only the menu-bar item. Elsewhere only a
/// tray item a panel shows can bring it back.
fn closing_keeps_running(dock: bool, tray_shown: bool, keep_running: bool) -> bool {
    dock || (tray_shown && keep_running)
}

/// How often the panel's light or dark style is read again.
const TRAY_COLOUR_EVERY: Duration = Duration::from_secs(3);

/// The tray icon's colour on a panel that is dark or light. An unknown panel
/// keeps the app's own full-colour icon, which reads on either; so does the
/// macOS menu bar, where it is the template the bar recolours.
fn tray_colour(panel_dark: Option<bool>) -> fastframe_tray::IconColour {
    use fastframe_tray::IconColour;
    match panel_dark {
        Some(true) => IconColour::White,
        Some(false) => IconColour::Black,
        None => IconColour::Original,
    }
}

/// Process-level app services.
#[derive(Clone, Copy, Debug)]
pub struct AppOptions {
    /// Registers the system-tray item.
    pub tray: bool,
}

impl Default for AppOptions {
    fn default() -> Self {
        Self { tray: true }
    }
}

impl std::ops::Deref for App {
    type Target = Account;

    fn deref(&self) -> &Account {
        &self.accounts[self.active]
    }
}

impl std::ops::DerefMut for App {
    fn deref_mut(&mut self) -> &mut Account {
        &mut self.accounts[self.active]
    }
}


fn compose_name(first: &str, last: &str) -> (Option<String>, Option<String>) {
    let first = first.trim();
    let last = last.trim();
    if first.is_empty() && last.is_empty() {
        return (None, None);
    }
    let full = if last.is_empty() {
        first.to_owned()
    } else if first.is_empty() {
        last.to_owned()
    } else {
        format!("{first} {last}")
    };
    let short = (!first.is_empty()).then(|| first.to_owned());
    (Some(full), short)
}

fn contains_mention_token(text: &str, user: &str) -> bool {
    let token = format!("@{user}");
    let mut rest = text;
    while let Some(at) = rest.find(&token) {
        let after = &rest[at + token.len()..];
        if after
            .chars()
            .next()
            .is_none_or(|character| !character.is_ascii_digit())
        {
            return true;
        }
        rest = &rest[at + 1..];
    }
    false
}

fn find_named_mention(text: &str, token: &str) -> Option<usize> {
    text.match_indices(token).find_map(|(at, _)| {
        let after = &text[at + token.len()..];
        after
            .chars()
            .next()
            .is_none_or(|character| !character.is_alphanumeric())
            .then_some(at)
    })
}

fn mention_refs(ids: &[String]) -> Vec<crate::model::MentionRef> {
    ids.iter()
        .filter_map(|id| {
            let user = id.split('@').next()?.to_owned();
            (!user.is_empty()).then(|| crate::model::MentionRef {
                user,
                id: id.clone(),
            })
        })
        .collect()
}

/// How long after Ctrl/Cmd goes up a V release still completes the paste
/// shortcut: a quick tap often lets go of the modifier first (#494).
const PASTE_RELEASE_GRACE: f64 = 0.5;

/// Follows the Ctrl/Cmd+V shortcut across frames.
///
/// egui-winit swallows the shortcut's key press and sends a `Paste` event
/// only when the clipboard holds text, so on Linux and Windows a picture or
/// file paste shows up only as the V release. That release carries the
/// modifiers of its own moment, which no longer include Ctrl when a quick tap
/// lets go of Ctrl first. So a V release is the shortcut when no V press of
/// its own reached us (a delivered press is typing) and Ctrl/Cmd was down at
/// most [`PASTE_RELEASE_GRACE`] before. macOS's Edit menu sends `Paste` for
/// Cmd+V whatever the clipboard holds, and its release is then ignored.
#[derive(Debug, Default)]
struct PasteKeys {
    /// Ctrl/Cmd is down, as of the last event that said.
    command: bool,
    /// When Ctrl/Cmd was last seen down.
    command_at: Option<f64>,
    /// Shift is down, as of the last modifier event.
    shift: bool,
    /// When Ctrl/Cmd+Shift was last held, for an image-only clipboard's
    /// swallowed press whose modifiers may be released before V.
    plain_at: Option<f64>,
    /// A V press reached us since the last V release: typing, not a paste.
    typed_v: bool,
    /// This shortcut's `Paste` event was handled, so its release must not
    /// read the clipboard again, including after a plain-text paste.
    handled: bool,
}

impl PasteKeys {
    /// Reads one frame's events, in order, and says whether they ask for an
    /// attachment paste: an unshifted `Paste` event, or the release of a
    /// swallowed Ctrl/Cmd+V. Ctrl/Cmd+Shift+V leaves text for its field,
    /// including the native macOS Option+Shift+Cmd+V combination.
    fn read(&mut self, input: &egui::InputState) -> bool {
        let now = input.time;
        if !input.focused {
            *self = Self::default();
            return false;
        }
        if self.command {
            // Still held when this frame's events arrived.
            self.command_at = Some(now);
            if self.shift {
                self.plain_at = Some(now);
            }
        }
        let recent = |at: Option<f64>| at.is_some_and(|at| now - at <= PASTE_RELEASE_GRACE);
        let mut requested = false;
        for event in &input.events {
            match event {
                egui::Event::WindowFocused(_) => *self = Self::default(),
                egui::Event::ModifiersChanged(modifiers) => self.set_modifiers(*modifiers, now),
                egui::Event::Paste(_) => {
                    // egui-winit supplies text for Ctrl/Cmd+Shift+V too.
                    // Leave it for the text field instead of staging pixels.
                    requested |= !(self.command && self.shift);
                    // A menu paste has no key release to wait for. The Edit
                    // menu's Cmd+V may arrive after Cmd is already up.
                    self.handled = recent(self.command_at);
                }
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } => {
                    self.set_modifiers(*modifiers, now);
                    if *key != egui::Key::V {
                        continue;
                    }
                    if *pressed {
                        self.typed_v = true;
                        continue;
                    }
                    requested |= !self.typed_v
                        && !self.handled
                        && recent(self.command_at)
                        && !recent(self.plain_at);
                    self.typed_v = false;
                    self.handled = false;
                    self.plain_at = None;
                    if !self.command {
                        // The next release needs a Ctrl/Cmd of its own.
                        self.command_at = None;
                    }
                }
                _ => {}
            }
        }
        requested
    }

    fn set_modifiers(&mut self, modifiers: egui::Modifiers, now: f64) {
        let down = modifiers.command;
        if down {
            if !self.command {
                // A new press starts another shortcut, including after a
                // menu paste that had no V release.
                self.handled = false;
                self.plain_at = None;
            }
            self.command_at = Some(now);
            if modifiers.shift {
                self.plain_at = Some(now);
            }
        }
        self.command = down;
        self.shift = modifiers.shift;
    }
}

/// What a paste into the composer stages.
#[derive(Debug)]
enum ClipboardPaste {
    /// Files copied in a file manager, staged like dropped files.
    Files(Vec<PathBuf>),
    /// Picture data as width, height, and straight-alpha RGBA.
    Image {
        width: usize,
        height: usize,
        rgba: Vec<u8>,
    },
}

#[derive(Clone, Default)]
struct ClipboardReader {
    #[cfg(target_os = "linux")]
    wayland: Option<winit::platform::wayland::Clipboard>,
}

impl ClipboardReader {
    fn files(&self) -> Result<Vec<PathBuf>, String> {
        #[cfg(target_os = "linux")]
        if let Some(clipboard) = &self.wayland {
            let bytes = clipboard
                .load_bytes("text/uri-list")
                .map_err(|error| error.to_string())?;
            return native_clipboard_files(&bytes);
        }
        clipboard_files()
    }

    fn image(&self) -> Result<(usize, usize, Vec<u8>), String> {
        #[cfg(target_os = "linux")]
        if let Some(clipboard) = &self.wayland {
            let bytes = clipboard
                .load_bytes("image/png")
                .map_err(|error| error.to_string())?;
            return native_clipboard_image(&bytes);
        }
        clipboard_image()
    }
}

#[cfg(any(target_os = "linux", test))]
fn native_clipboard_files(bytes: &[u8]) -> Result<Vec<PathBuf>, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "the clipboard's file list is not UTF-8".to_owned())?;
    Ok(text
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let url = reqwest::Url::parse(line).ok()?;
            if url.host_str().is_some_and(|host| host != "localhost") {
                return None;
            }
            url.to_file_path().ok()
        })
        .collect())
}

#[cfg(any(target_os = "linux", test))]
fn native_clipboard_image(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?
        .to_rgba8();
    Ok((
        image.width() as usize,
        image.height() as usize,
        image.into_raw(),
    ))
}

fn notification_eligible(chat: &Chat, now: i64, message_at: i64) -> bool {
    if chat.archived || chat.unread == 0 || chat.muted(now) || chat.locked {
        return false;
    }
    now - message_at <= 60
}

mod accounts;
mod actions;
mod actions_extra;
mod calls;
mod events;
mod media_ui;
mod queries;
mod runtime;
mod state;
pub use calls::CallPerson;

/// The character ranges of `text` to wrap in `format`'s markers for a
/// selection. Markup does not close a marker after a space and reads one line
/// at a time, so each range stops short of the whitespace at its edges, and a
/// selection over several lines gets a range per line that has text. Monospace
/// is one range, since its marker is not limited to a line on the phone.
fn composer_format_spans(
    text: &str,
    start: usize,
    end: usize,
    format: crate::model::ComposerFormat,
) -> Vec<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let trim = |from: usize, to: usize| {
        let lead = chars[from..to].iter().position(|c| !c.is_whitespace())?;
        let trail = chars[from..to].iter().rposition(|c| !c.is_whitespace())?;
        Some((from + lead, from + trail + 1))
    };
    if matches!(format, crate::model::ComposerFormat::Monospace) {
        return trim(start, end).into_iter().collect();
    }
    let mut from = start;
    let mut spans = Vec::new();
    for line in chars[start..end].split(|c| *c == '\n') {
        spans.extend(trim(from, from + line.len()));
        from += line.len() + 1;
    }
    spans
}

/// Prefers the clipboard's file list over its picture: Finder, Explorer and
/// Linux file managers offer the file's icon as an image alongside the path,
/// so a copied PDF or ZIP would otherwise arrive as its icon (#285).
///
/// Says why when there is neither, without naming any file, so a paste that
/// stages nothing leaves its reason in the log (#404).
fn clipboard_contents(
    read_files: impl FnOnce() -> Result<Vec<PathBuf>, String>,
    read_image: impl FnOnce() -> Result<(usize, usize, Vec<u8>), String>,
) -> Result<ClipboardPaste, String> {
    let listed = read_files();
    let files: Vec<PathBuf> = listed
        .as_ref()
        .map(|paths| {
            paths
                .iter()
                .filter_map(|path| {
                    // text/uri-list lines end in CRLF, and arboard splits only on LF.
                    let path = match path.to_str() {
                        Some(text) if text.ends_with('\r') => {
                            PathBuf::from(text.trim_end_matches('\r'))
                        }
                        _ => path.clone(),
                    };
                    path.exists().then_some(path)
                })
                .collect()
        })
        .unwrap_or_default();
    if !files.is_empty() {
        return Ok(ClipboardPaste::Files(files));
    }
    let files = match &listed {
        Ok(paths) => format!("{} copied files, none found on disk", paths.len()),
        Err(why) => format!("no copied files ({why})"),
    };
    match read_image() {
        Ok((width, height, rgba)) => Ok(ClipboardPaste::Image {
            width,
            height,
            rgba,
        }),
        Err(why) => Err(format!("{files}, no picture ({why})")),
    }
}

/// The clipboard's text, if it holds any.
fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

/// Files copied to the clipboard by a file manager.
fn clipboard_files() -> Result<Vec<PathBuf>, String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|error| error.to_string())?;
    clipboard
        .get()
        .file_list()
        .map_err(|error| error.to_string())
}

/// Clipboard image as width, height, and straight-alpha RGBA.
fn clipboard_image() -> Result<(usize, usize, Vec<u8>), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|error| error.to_string())?;
    let image = clipboard.get_image().map_err(|error| error.to_string())?;
    if image.width == 0 || image.height == 0 {
        return Err("the picture is empty".to_owned());
    }
    Ok((image.width, image.height, image.bytes.into_owned()))
}

/// Writes decoded straight-alpha RGBA image bytes to the system clipboard.
///
/// The handle stays open: on X11 the copying process serves the data, and
/// dropping arboard's last handle leaves the image only to a clipboard
/// manager, if there is one.
fn write_clipboard_image(image: &crate::model::DecodedImage) -> Result<(), String> {
    thread_local! {
        static CLIPBOARD: std::cell::RefCell<Option<arboard::Clipboard>> =
            const { std::cell::RefCell::new(None) };
    }
    CLIPBOARD.with_borrow_mut(|slot| {
        let clipboard = match slot {
            Some(clipboard) => clipboard,
            None => slot.insert(arboard::Clipboard::new().map_err(|error| error.to_string())?),
        };
        clipboard
            .set_image(arboard::ImageData {
                width: image.width,
                height: image.height,
                bytes: std::borrow::Cow::Borrowed(&image.bytes),
            })
            .map_err(|error| error.to_string())
    })
}

impl Delivery {
    /// Whether an outgoing message is still pending.
    pub fn in_flight(self) -> bool {
        matches!(self, Delivery::Pending)
    }
}

/// Whether an incoming message in this chat warrants a desktop notification.
///
/// Archived chats stay silent, direct and group alike, and speak up again once
/// they are unarchived. Muted and locked chats give no signal that one arrived,
/// and delayed reconnect backlogs are not news.
/// The sound a notification plays. A chat's own sound wins, even for
/// mentions, so a chat set to no sound stays silent. Otherwise a group message
/// that mentions or answers us plays the mention sound, and other group
/// messages stay silent while group sounds are off.
fn notification_sound(
    settings: &Settings,
    chat_sound: Option<NotificationSound>,
    is_group: bool,
    for_us: bool,
) -> NotificationSound {
    match chat_sound {
        Some(sound) => sound,
        None if for_us => settings.mention_sound.clone(),
        None if is_group && !settings.group_sounds => NotificationSound::None,
        None => settings.message_sound.clone(),
    }
}

/// What may still happen while the app lock is on: the lock screen's own
/// actions, the window and the tray, and settings results that show
/// nothing. Everything else would show or change what the lock hides.
fn allowed_while_locked(action: &Action) -> bool {
    matches!(
        action,
        Action::UnlockApp
            | Action::LockApp
            | Action::ForgotAppPassword(_)
            | Action::UnlinkLockedApp
            | Action::ShowWindow
            | Action::HideWindow
            | Action::CloseWindow
            | Action::Quit
            | Action::ReloadThemes
            | Action::ZoomBy(_)
            | Action::ResetZoom
            | Action::SettingsChanged
            | Action::SetChatSound { .. }
            | Action::SetNotificationSound { .. }
            | Action::SetDownloadFolder(_)
    )
}

/// Whether an input event is someone using the window, which restarts the
/// app lock's inactivity count. Focus changes and the pointer leaving are
/// the desktop's doing, not the person's.
fn is_user_input(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key { .. }
            | egui::Event::Text(_)
            | egui::Event::Copy
            | egui::Event::Cut
            | egui::Event::Paste(_)
            | egui::Event::PointerMoved(_)
            | egui::Event::MouseMoved(_)
            | egui::Event::PointerButton { .. }
            | egui::Event::MouseWheel { .. }
            | egui::Event::Zoom(_)
            | egui::Event::Touch { .. }
            | egui::Event::Ime(_)
    )
}

/// Whether the session is Hyprland, when both its instance signature and the
/// desktop name say so, since either alone can be left over from another
/// session (the rule `backdrop` uses). On Wayland an attention request is an
/// xdg-activation request, and Hyprland focuses the window for it when
/// `misc:focus_on_activate` is on, as Omarchy sets it: a window in a special
/// workspace then opens that workspace over what the user is doing (#530).
fn hyprland(signature: bool, desktop: Option<&str>) -> bool {
    signature
        && desktop.is_some_and(|desktop| {
            desktop
                .split(':')
                .any(|name| name.trim().eq_ignore_ascii_case("Hyprland"))
        })
}


#[cfg(test)]
mod tests;
