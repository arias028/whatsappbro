//! Tokio worker for WhatsApp, the archive, attachments, and profile pictures.
//!
//! Messages are archived before reaching the UI. Privacy ids (`@lid`) are
//! canonicalized to phone-number ids as soon as their mapping is known.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot};
use whatsapp_rust::download::MediaType;
use whatsapp_rust::features::PresencePolicy;
use whatsapp_rust::features::message_edit::{
    SecretEncKind, decrypt_secret_encrypted_with_fallback, extract_envelope,
    extract_secret_encrypted,
};
use whatsapp_rust::media::{
    AudioOptions, DocumentOptions, ImageOptions, VideoOptions, audio_message, document_message,
    image_message, video_message,
};
use whatsapp_rust::pair::NATIVE_CAMERA_DEEP_LINK_PREFIX;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::{
    Bot, BotHandle, Client, Jid, MessageBuilderExt, MessageExt, MessageField, SendOptions, wa,
};
use whatsapp_rust::send::{PinDuration, RevokeType};
use whatsapp_rust::types::events as wa_events;
use whatsapp_rust::types::message::{EncMediaType, MessageInfo, MessageSource};
use whatsapp_rust::types::presence::{ChatActivity, PresenceStatus, ReceiptType};
use whatsapp_rust::upload::UploadOptions;
use whatsapp_rust::wacore::download::{DownloadWriter, Downloadable};
use whatsapp_rust::wacore::history_sync::{HistorySyncStream, MAX_DECOMPRESSED};
use whatsapp_rust::wacore::iq::abprops;
use whatsapp_rust::wacore::store::DevicePropsOverride;
use whatsapp_rust::wacore_binary::jid::JidExt;
use whatsapp_rust::waproto::protobuf::Message as _;
use whatsapp_rust::{MediaRetryResult, MediaReuploadRequest};

mod actions;
mod archive_chats;
mod commands;
mod events;
mod history;
mod ingest;
mod state;
mod backfill;
mod blocking;
mod bot_replies;
mod calls;
mod channel_pictures;
mod classify;
use classify::*;
mod chat_export;
mod contact_names;
mod device_store;
mod disappearing;
mod download_folders;
mod early_events;
use early_events::WaitingReaction;
mod favorite_chats;
mod group_admin;
mod hatch;
mod history_parser;
use history_parser::*;
mod interactive;
mod link_preview;
mod link_preview_setting;
mod link_watch;
mod media;
use media::*;
pub(crate) use media::{clear_media, measure_media};
mod new_group;
mod poll_history;
mod polls;
mod prefetch;
mod send;
use send::*;
mod star_recovery;
mod statuses;
mod sticker_pace;
mod stickers;
#[cfg(test)]
mod write_batching;

use super::{
    Command, Event, GroupEdit, LinkStatus, MessageRemovalOutcome, Refusal, SendTurn, Unsent, Waker,
    read_sync::ReadSync,
};
use crate::app::PAGE;
use crate::archive::Archive;
use crate::model::UploadGate;
use crate::model::{
    ATTACHMENT_DOWNLOAD_LIMIT, Chat, ChatId, ChatKind, Contact, Content, Delivery, Gif, GifError,
    GifPage, LIVE_LOCATION_LIMIT, LinkPreview, Media, MentionRef, Message, Quoted, Reaction,
};
use crate::paths::AccountDirs;
use crate::privacy::{self, PrivacyChoice, PrivacyKind};

/// Delay after the last history chunk before sync is complete.
const SYNC_QUIET: Duration = Duration::from_secs(20);
/// Profile-picture cache lifetime.
const AVATAR_FRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// Phone history-request timeout.
const PHONE_PATIENCE: Duration = Duration::from_secs(30);
/// Phone history-request batch size.
const PHONE_BATCH: i32 = 50;
/// `HistorySync.sync_type` for on-demand history responses.
const ON_DEMAND: i32 = 6;
/// Maximum attachment-preview dimension.
const THUMBNAIL_SIDE: u32 = 96;
/// WhatsApp's profile pictures are 640 pixels square.
const PROFILE_PICTURE_SIDE: u32 = 640;
/// Sticker download batch size for the picker.
const STICKER_FETCH_LIMIT: usize = 40;
/// Picker stickers that arrive between two refreshes of its shelves while
/// more are still on their way. The backlog is paced, two at a time and
/// slower after a rate limit, so waiting for all of it left the shelves
/// stale for minutes; refreshing on every arrival reshuffled Recent under
/// the reader (#165).
const SHELF_REFRESH_EVERY: usize = 4;
/// How many starred messages the list shows.
const STARRED_LIMIT: usize = 200;
const ATTACHMENT_LIMIT_ERROR: &str =
    "This attachment is larger than the 64 MiB automatic download limit";

/// The deadline of a download of unknown or small size.
const ATTACHMENT_TIMEOUT: Duration = Duration::from_secs(120);
/// A GIPHY request or GIF thumbnail download must finish within this time.
const GIF_TIMEOUT: Duration = Duration::from_secs(30);
/// The slowest transfer the deadline allows for beyond that: 128 KiB/s, so a
/// 2 GiB video still has over four hours.
const ATTACHMENT_SLOWEST_RATE: u64 = 128 * 1024;
/// WhatsApp keeps at most three pinned chats without WhatsApp Plus, and
/// replaces an existing pin on the phone when a linked device adds a fourth.
pub const PINNED_CHATS: usize = 3;
/// WhatsApp Plus raises the limit to twenty.
pub const PLUS_PINNED_CHATS: usize = 20;

/// Seven days: the pin length WhatsApp offers for a message pinned in a chat.
const PIN_SECS: i64 = 7 * 24 * 60 * 60;
/// Says in the log whether WhatsApp lets this device start calls, and group
/// calls in particular. WhatsApp Web shows group calling only while the server
/// turns on `enable_web_group_calling` for the account, and a group offer from
/// a device it is off for is refused with 427 ("group call not enabled"). Two
/// flags, no personal data; asked like the pin limit, for want of an event.
fn spawn_calling_gate_log(client: Arc<Client>) {
    tokio::spawn(async move {
        for _ in 0..30 {
            let calling = client
                .ab_prop_enabled(abprops::web::ENABLE_WEB_CALLING)
                .await;
            let group = client
                .ab_prop_enabled(abprops::web::ENABLE_WEB_GROUP_CALLING)
                .await;
            if let (Some(calling), Some(group)) = (calling, group) {
                log::info!("[CALL] web calling enabled={calling} group calling enabled={group}");
                return;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        log::info!("[CALL] web calling flags never arrived");
    });
}

/// Reports how many chats this account may pin. The AB props arrive shortly
/// after connecting and there is no event for them, so this polls briefly.
fn spawn_pin_limit_check(
    client: Arc<Client>,
    events: std::sync::mpsc::Sender<Event>,
    waker: Waker,
) {
    tokio::spawn(async move {
        for _ in 0..30 {
            if let Some(plus) = client
                .ab_prop_enabled(abprops::web::AURA_PINNED_CHATS_BENEFIT_ACTIVE)
                .await
            {
                let limit = if plus {
                    PLUS_PINNED_CHATS
                } else {
                    PINNED_CHATS
                };
                let _ = events.send(Event::PinLimit(limit));
                waker.wake();
                return;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

fn account_allows_receipts(
    settings: &whatsapp_rust::wacore::iq::privacy::PrivacySettingsResponse,
) -> bool {
    use whatsapp_rust::wacore::iq::privacy::{PrivacyCategory, PrivacyValue};
    matches!(
        settings.get_value(&PrivacyCategory::ReadReceipts),
        Some(PrivacyValue::All)
    )
}

/// Fetches the account privacy snapshot and hands it to the interface. A
/// failed fetch is reported as such: the rows stay disabled rather than
/// showing an invented value.
async fn publish_account_privacy(client: &Client, commands: &mpsc::UnboundedSender<Command>) {
    match client.fetch_privacy_settings().await {
        Ok(settings) => {
            let disabled = !account_allows_receipts(&settings);
            let values = privacy::values_from_response(&settings);
            let _ = commands.send(Command::AccountPrivacy {
                values,
                failed: false,
            });
            let _ = commands.send(Command::ReceiptsPrivacy { disabled });
        }
        Err(error) => {
            log::debug!("privacy settings not fetched: {error}");
            let _ = commands.send(Command::AccountPrivacy {
                values: Vec::new(),
                failed: true,
            });
        }
    }
}

/// The library's persisted privacy value is refreshed during connection setup,
/// which can finish after messages arrive and does not track later phone edits.
/// Check the account before disclosing a read/play; an unavailable setting is
/// not permission to send a receipt. Chat-state sync does not use this gate.
async fn receipts_allowed(
    client: &Client,
    jid: &Jid,
    commands: &mpsc::UnboundedSender<Command>,
) -> bool {
    if jid.is_group() {
        return true;
    }
    match client.fetch_privacy_settings().await {
        Ok(settings) => {
            let allowed = account_allows_receipts(&settings);
            let _ = commands.send(Command::ReceiptsPrivacy { disabled: !allowed });
            allowed
        }
        Err(error) => {
            log::debug!("receipt withheld: account privacy unavailable: {error}");
            false
        }
    }
}

/// Whether a played receipt for a direct message goes out. With read
/// receipts on it goes to the sender. With them off WhatsApp still tells our
/// own devices, as `played-self`, so the phone stops marking the voice message
/// unheard (#501); whatsapp-rust sends that form when it knows they are off
/// (`library_hides`). While it does not know yet, nothing goes, so the sender
/// never learns of a play the account hides.
fn played_receipt_goes(account_allows: bool, library_hides: bool) -> bool {
    account_allows || library_hides
}

/// Like `receipts_allowed`, for a played receipt: see `played_receipt_goes`.
async fn played_receipt_allowed(
    client: &Client,
    jid: &Jid,
    commands: &mpsc::UnboundedSender<Command>,
) -> bool {
    if jid.is_group() {
        return true;
    }
    match client.fetch_privacy_settings().await {
        Ok(settings) => {
            let allowed = account_allows_receipts(&settings);
            let _ = commands.send(Command::ReceiptsPrivacy { disabled: !allowed });
            let hides = client
                .persistence_manager()
                .get_device_snapshot()
                .read_receipts_disabled;
            played_receipt_goes(allowed, hides)
        }
        Err(error) => {
            log::debug!("played receipt withheld: account privacy unavailable: {error}");
            false
        }
    }
}

/// A sticker file's size and modification time, with the emojis read from it.
type EmojiStamp = ((u64, Option<std::time::SystemTime>), Vec<String>);

/// Downloadable recent sticker from the phone.
struct PhoneSticker(wa::StickerMetadata);

impl Downloadable for PhoneSticker {
    fn direct_path(&self) -> Option<&str> {
        self.0.direct_path.as_deref()
    }

    fn media_key(&self) -> Option<&[u8]> {
        self.0.media_key.as_deref()
    }

    fn file_enc_sha256(&self) -> Option<&[u8]> {
        self.0.file_enc_sha256.as_deref()
    }

    fn file_sha256(&self) -> Option<&[u8]> {
        self.0.file_sha256.as_deref()
    }

    fn file_length(&self) -> Option<u64> {
        self.0.file_length
    }

    fn app_info(&self) -> MediaType {
        MediaType::Sticker
    }
}

/// The number WhatsApp has an account under, from its answer to a registration check, for the
/// chat to open under. It can differ from the number typed: many Brazilian mobiles are still
/// registered without the ninth digit their numbers gained later, and a chat opened under the
/// typed form reaches nobody. The typed number stands when the answer names no phone number,
/// such as a privacy id with none disclosed.
fn registered_number(typed: &str, jid: &Jid, pn_jid: Option<&Jid>) -> String {
    [Some(jid), pn_jid]
        .into_iter()
        .flatten()
        .find(|jid| {
            jid.is_pn() && !jid.user.is_empty() && jid.user.bytes().all(|b| b.is_ascii_digit())
        })
        .map_or_else(|| typed.to_owned(), |jid| jid.user.to_string())
}

/// The device name shown in WhatsApp's Linked Devices list, with the
/// hostname appended so multiple machines can be told apart (#210).
fn device_name() -> String {
    let host = crate::util::hostname();
    if host.is_empty() {
        "WhatsappBro".to_owned()
    } else {
        format!("WhatsappBro ({host})")
    }
}

/// App version in WhatsApp device-property format.
fn app_version() -> wa::device_props::AppVersion {
    let mut parts = env!("CARGO_PKG_VERSION")
        .split('.')
        .map(|part| part.parse::<u32>().ok());
    {
        let mut proto = wa::device_props::AppVersion::default();
        proto.primary = parts.next().flatten();
        proto.secondary = parts.next().flatten();
        proto.tertiary = parts.next().flatten();
        proto
    }
}

/// Stable sticker hash across messages and the phone's recent list.
fn sticker_hash(sha256: Option<&[u8]>, enc_sha256: Option<&[u8]>) -> Option<String> {
    let bytes = sha256
        .filter(|bytes| !bytes.is_empty())
        .or(enc_sha256.filter(|bytes| !bytes.is_empty()))?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// What a scan does with the commands queued behind it.
struct BehindASearch {
    /// The newest search typed while the scan ran, dropped when the queue
    /// ends the worker.
    pending: Option<String>,
    /// The other commands, in the order they arrived.
    run: Vec<Command>,
    /// A shutdown is waiting behind them.
    shutdown: bool,
    /// The account is being removed behind them.
    removed: bool,
}

/// Sorts what was queued behind a running scan: the newest search replaces
/// the older ones, the other commands keep their order, and a shutdown is
/// reported last so running them cannot be skipped by it. A queue that ends
/// the worker takes the scan with it, since the window joins it while it
/// would run.
fn behind_a_search(queued: Vec<Command>) -> BehindASearch {
    let mut sorted = BehindASearch {
        pending: None,
        run: Vec::new(),
        shutdown: false,
        removed: false,
    };
    for command in queued {
        match command {
            Command::SearchMessages { query } => sorted.pending = Some(query),
            Command::Shutdown => {
                sorted.shutdown = true;
                break;
            }
            Command::RemoveAccount => {
                sorted.removed = true;
                sorted.run.push(Command::RemoveAccount);
            }
            other => sorted.run.push(other),
        }
    }
    if sorted.shutdown || sorted.removed {
        sorted.pending = None;
    }
    sorted
}

/// Runs the protocol worker, receiving commands and waking the interface for emitted events.
pub async fn run(
    dirs: AccountDirs,
    events: std::sync::mpsc::Sender<Event>,
    commands: mpsc::UnboundedSender<Command>,
    mut inbox: mpsc::UnboundedReceiver<Command>,
    waker: Waker,
) {
    let archive = loop {
        let path = dirs.archive_db();
        let opened = tokio::task::spawn_blocking(move || Archive::open(&path)).await;
        match opened {
            Ok(Ok(archive)) => break archive,
            result => {
                let error = match result {
                    Ok(Err(error)) => format!("{error:#}"),
                    Err(_) => "Archive unlock worker failed".to_owned(),
                    Ok(Ok(_)) => unreachable!(),
                };
                log::error!("could not unlock the message archive: {error}");
                let _ = events.send(Event::Link(LinkStatus::Failed(error)));
                waker.wake();
                // Do not connect with a disposable archive: history is replayed
                // only once and would be lost if the keyring were locked.
                loop {
                    match inbox.recv().await {
                        Some(Command::Reconnect) => break,
                        Some(Command::StartOverArchive) => {
                            match set_aside_unreadable_archive(&dirs) {
                                Ok(kept) => log::warn!(
                                    "set aside an unreadable archive as {}",
                                    kept.file_name().unwrap_or_default().to_string_lossy()
                                ),
                                Err(error) => {
                                    let _ = events.send(Event::Link(LinkStatus::Failed(format!(
                                        "Could not set the old archive aside: {error}"
                                    ))));
                                    waker.wake();
                                    continue;
                                }
                            }
                            break;
                        }
                        Some(Command::Shutdown) | None => return,
                        _ => {}
                    }
                }
            }
        }
    };
    let (wa_sender, wa_events) = mpsc::unbounded_channel();
    let privacy_confirmed = archive
        .meta("chat_privacy_ready_v1")
        .ok()
        .flatten()
        .as_deref()
        == Some("complete");
    // Only an archive filled before lock state was mirrored needs its lock
    // state rebuilt from a snapshot; a new link receives it with the first sync.
    let privacy_snapshot =
        !privacy_confirmed && archive.chats().is_ok_and(|chats| !chats.is_empty());
    // A new link receives the phone's favorites and its "Keep chats archived"
    // with its first sync; only an archive filled before WhatsappBro followed
    // them needs them replayed.
    let replayed = [
        stickers::FAVORITES_RECOVERED,
        stickers::UNARCHIVE_SETTING_RECOVERED,
    ];
    let favorites_recovered = replayed
        .iter()
        .all(|key| archive.meta(key).ok().flatten().as_deref() == Some("complete"))
        || (archive.chats().is_ok_and(|chats| chats.is_empty()) && {
            // Every key is written, so one failure does not leave the other
            // unrecorded.
            let mut recorded = true;
            for key in replayed {
                if let Err(error) = archive.set_meta(key, "complete") {
                    log::warn!("could not record the chat settings replay: {error}");
                    recorded = false;
                }
            }
            recorded
        });
    // The phone's own setting, read before the archive moves into the worker.
    let (phone_unarchive_chats, phone_unarchive_unread) = match archive.unarchive_chats() {
        Ok(setting) => (setting, false),
        Err(error) => {
            log::warn!("could not read the phone's Keep chats archived: {error}");
            (None, true)
        }
    };
    let (link_previews_disabled, link_previews_unknown) =
        link_preview_setting::link_previews_at_start(archive.link_previews_disabled());
    // Likewise only contacts synced before first names were kept lack them.
    let first_names_recovered = archive
        .meta(contact_names::FIRST_NAMES_RECOVERED)
        .ok()
        .flatten()
        .as_deref()
        == Some("complete")
        || (archive.chats().is_ok_and(|chats| chats.is_empty())
            && archive
                .set_meta(contact_names::FIRST_NAMES_RECOVERED, "complete")
                .is_ok());
    // Only stars synced before WhatsappBro followed them were consumed unseen.
    let stars_recovered = archive
        .meta(star_recovery::STARS_RECOVERED)
        .ok()
        .flatten()
        .as_deref()
        == Some("complete")
        || (archive.chats().is_ok_and(|chats| chats.is_empty())
            && archive
                .set_meta(star_recovery::STARS_RECOVERED, "complete")
                .is_ok());
    let mut worker = Worker {
        privacy_ready: privacy_confirmed,
        privacy_confirmed,
        privacy_snapshot,
        privacy_reveal_at: (!privacy_confirmed).then(|| Instant::now() + PRIVACY_GRACE),
        privacy_attempts: 0,
        privacy_warned: false,
        privacy_recovering: false,
        privacy_generation: 0,
        blocklist: Default::default(),
        message_removals_in_flight: HashSet::new(),
        contact_generation: 0,
        privacy_retry: Instant::now(),
        star_generation: HashMap::new(),
        star_session: 0,
        archive_requests: HashMap::new(),
        archive_sequence: 0,
        account_session: 0,
        early_acks: HashMap::new(),
        pin_generation: HashMap::new(),
        withheld_pages: Vec::new(),
        dirs,
        events,
        commands,
        waker,
        archive,
        client: None,
        handle: None,
        call: None,
        phone_only_calls: Vec::new(),
        call_devices: crate::calls::DeviceList::default(),
        wa_sender,
        me_pn: None,
        me_lid: None,
        me_name: None,
        me_about: None,
        lid_to_pn: HashMap::new(),
        contacts: HashMap::new(),
        status: LinkStatus::Starting,
        pairing_phone: None,
        pair_code: None,
        qr: None,
        syncing: false,
        sync_deadline: None,
        group_info_requested: HashSet::new(),
        leave_generation: HashMap::new(),
        subject_generation: HashMap::new(),
        settings_generation: HashMap::new(),
        group_pictures_sent: HashMap::new(),
        description_generation: HashMap::new(),
        group_info_generation: HashMap::new(),
        edits: HashMap::new(),
        edit_sequence: 0,
        group_info_queue: std::collections::VecDeque::new(),
        group_info_tries: HashMap::new(),
        group_info_retry: Vec::new(),
        presence_subscribed: HashSet::new(),
        download_folder: None,
        cleaned_download_folders: HashSet::new(),
        keep_chats_archived: true,
        phone_unarchive_chats,
        phone_unarchive_unread,
        link_previews_disabled,
        link_previews_unknown,
        link_previews_reading: false,
        preview_fetch: None,
        online_wanted: false,
        online_changed: Instant::now(),
        online_sent: None,
        presence_in_flight: false,
        presence_refresh_pending: false,
        presence_generation: 0,
        channel_list_generation: 0,
        pending_older: HashMap::new(),
        older_warned: HashSet::new(),
        pending_avatars: HashMap::new(),
        channel_pictures: Default::default(),
        sticker_fetches: HashSet::new(),
        sticker_downloads: HashSet::new(),
        recent_hashes: HashMap::new(),
        emoji_cache: HashMap::new(),
        favorite_fetches: HashSet::new(),
        sticker_pace: Default::default(),
        sticker_failed: HashSet::new(),
        sticker_download_failed: HashSet::new(),
        sticker_resume: false,
        sticker_clicked: HashSet::new(),
        sticker_retried: HashSet::new(),
        sticker_arrivals: 0,
        favorites_pushing: false,
        favorites_again: false,
        favorites_recovered,
        favorites_recovering: false,
        first_names_recovered,
        first_names_recovering: false,
        stars_recovered,
        stars_recovering: false,
        downloads: HashSet::new(),
        read_sync: ReadSync::default(),
        favorite_chats: Default::default(),
        poll_decrypting: 0,
        poll_history: Default::default(),
        poll_sending: HashSet::new(),
        prefetch: prefetch::State::default(),
        chat_export: chat_export::State::default(),
        older_serial: 0,
        late_older: VecDeque::new(),
        older_ids_match: false,
        interactive_sending: HashMap::new(),
        awaiting_ack: HashMap::new(),
        ai_bots: HashMap::new(),
        ai_bots_loading: false,
        wasa_secrets: HashMap::new(),
        hatch_identity: None,
        hatch_bootstrapped: false,
        send_turns: HashMap::new(),
        receipts_watch: None,
        receipts_pruned: Instant::now(),
        early: Default::default(),
        link_watch: Default::default(),
        forward_queue: None,
    };
    worker.load_state();
    worker.backfill();
    worker.backfill_lottie_stickers();
    worker.backfill_sound_stickers();
    worker.backfill_media_albums();
    worker.backfill_video_notes();
    worker.backfill_view_once();
    worker.backfill_motion_photos();
    worker.backfill_hd_copies();
    worker.backfill_direct_hd_copies();
    worker.backfill_hd_statuses();
    worker.backfill_group_status_mentions();
    worker.backfill_interactive();
    worker.backfill_bot_replies();
    worker.adopt_broadcast_lists();
    worker.relocate_media();
    discard_attachment_staging(&worker.dirs.media_cache_dir());
    discard_attachment_staging(&worker.dirs.sticker_cache_dir());
    // Saved stickers are user data, but an interrupted download's staging
    // file never is: a favourite fetched when the process died would
    // otherwise stay there forever, this folder having no other sweep.
    discard_attachment_staging(&worker.dirs.saved_sticker_dir());
    worker.start_bot().await;
    let mut wa_events = wa_events;
    let mut tick = tokio::time::interval(link_watch::CHECK_INTERVAL);
    'commands: loop {
        let deadline = worker.sync_deadline;
        // Cloned before the select so its branches never borrow the worker: a live call is the only
        // thing that gives either of these a receiver.
        let mut call_events = worker.call.as_ref().map(|runtime| runtime.events.clone());
        let mut call_frames = worker
            .call
            .as_ref()
            .and_then(|runtime| runtime.frames.clone());
        tokio::select! {
            command = inbox.recv() => {
                match command {
                    Some(Command::Shutdown) | None => break,
                    Some(Command::SearchMessages { query }) => {
                        // Scanning the archive takes seconds, and everything
                        // else the worker does waits behind it: keep only the
                        // newest query the reader typed, so one scan replaces
                        // the queue. Commands that are not searches run first,
                        // in the order they arrived, and the inbox is read
                        // again afterwards, since a retained command can wait
                        // on the network while the reader types.
                        let mut queued = vec![Command::SearchMessages { query }];
                        let mut pending = None;
                        let mut removed = false;
                        loop {
                            queued.extend(std::iter::from_fn(|| inbox.try_recv().ok()));
                            if queued.is_empty() {
                                break;
                            }
                            let BehindASearch {
                                pending: newest,
                                run,
                                shutdown,
                                removed: gone,
                            } = behind_a_search(std::mem::take(&mut queued));
                            // The removal outlives the pass that reported it:
                            // the logout before it can take a while, and a
                            // search typed meanwhile must not scan the account
                            // the window is waiting to join.
                            removed |= gone;
                            pending = if removed { None } else { newest.or(pending) };
                            // A shutdown behind the search still runs the
                            // commands queued before it: quitting must not
                            // lose a draft.
                            for next in run {
                                worker.handle_command(next).await;
                            }
                            if shutdown {
                                break 'commands;
                            }
                        }
                        if let Some(query) = pending {
                            worker.handle_command(Command::SearchMessages { query }).await;
                        }
                    }
                    Some(command) => worker.handle_command(command).await,
                }
            }
            Some(event) = wa_events.recv() => worker.runtime_events(event, &mut wa_events).await,
            Some(event) = async {
                match call_events.as_mut() {
                    Some(events) => events.recv().await.ok(),
                    None => std::future::pending().await,
                }
            } => worker.call_runtime(event),
            Some(tick) = async {
                match call_frames.as_mut() {
                    Some(frames) => frames.recv().await.ok(),
                    None => std::future::pending().await,
                }
            } => worker.call_frame(tick),
            _ = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                worker.sync_deadline = None;
                worker.set_syncing(false);
                worker.emit_chats();
            }
            _ = tick.tick() => {
                worker.watch_link();
                worker.reveal_unconfirmed_after_grace();
                worker.settle_presence();
                worker.refresh_legacy_preferences();
                worker.expire_older_requests();
                worker.retry_avatars();
                worker.pump_group_info();
                worker.pump_favorite_stickers();
                worker.resume_sticker_fetches();
                worker.pump_read_sync();
                worker.pump_favorite_chats();
                worker.pump_poll_votes();
                worker.pump_poll_history();
                worker.pump_prefetch();
                worker.expire_timer_acks();
                worker.prune_waiting_receipts();
                worker.reconcile_call().await;
            }
        }
    }
    worker.stop_chat_export().await;
    worker.shutdown_call().await;
    worker.stop_bot().await;
}

impl Worker {
    /// Handles `first` and the events already waiting behind it, up to
    /// `EVENT_BATCH` or `EVENT_BATCH_TIME`, with their archive writes
    /// committed together. A first sync brings thousands of deletions and
    /// chat changes at once, and each committed alone rewrote the same
    /// pages (#839).
    async fn runtime_events(
        &mut self,
        first: RuntimeEvent,
        waiting: &mut mpsc::UnboundedReceiver<RuntimeEvent>,
    ) {
        let batched = self.open_batch();
        self.runtime_event(first).await;
        let started = Instant::now();
        for _ in 1..EVENT_BATCH {
            if started.elapsed() >= EVENT_BATCH_TIME {
                break;
            }
            let Ok(event) = waiting.try_recv() else {
                break;
            };
            self.runtime_event(event).await;
        }
        self.close_batch(batched);
    }

    /// Handles one event from the protocol runtime.
    async fn runtime_event(&mut self, event: RuntimeEvent) {
        match event {
            RuntimeEvent::WhatsApp { session, event } => {
                self.whatsapp_event(session, event).await;
            }
            RuntimeEvent::MessageRemoval { generation, event } => {
                self.handle_session_deletion(generation, event).await;
            }
            RuntimeEvent::PreferencesRecovered {
                generation,
                locks,
                complete,
            } => {
                self.preferences_recovered(generation, locks, complete);
            }
            RuntimeEvent::FavoriteChatsRead {
                generation,
                complete,
            } => {
                self.favorite_chats_read(generation, complete);
            }
            RuntimeEvent::LinkPreviewsRead {
                generation,
                complete,
            } => {
                self.link_previews_read(generation, complete);
            }
            RuntimeEvent::PresenceSent {
                generation,
                online,
                succeeded,
            } => self.presence_sent(generation, online, succeeded),
        }
    }
}

/// The most runtime events that commit their archive writes together, and
/// the longest a batch keeps the interface's commands waiting.
const EVENT_BATCH: usize = 500;
const EVENT_BATCH_TIME: Duration = Duration::from_millis(250);

enum RuntimeEvent {
    /// A callback from a connection's event handler, under the session that
    /// started it.
    WhatsApp {
        session: u64,
        event: Arc<wa_events::Event>,
    },
    MessageRemoval {
        generation: u64,
        event: Arc<wa_events::Event>,
    },
    PresenceSent {
        generation: u64,
        online: bool,
        succeeded: bool,
    },
    PreferencesRecovered {
        generation: u64,
        locks: bool,
        complete: bool,
    },
    /// The one-time read of the phone's favorite chats finished.
    FavoriteChatsRead { generation: u64, complete: bool },
    /// The one-time read of the phone's link preview setting finished.
    LinkPreviewsRead { generation: u64, complete: bool },
}

/// Renames an archive whose key is gone, with its SQLite side files, and
/// removes the linked session so the next link replays history into a new
/// archive. Nothing is deleted from the archive: restoring the original
/// keyring and renaming the file back recovers it.
fn set_aside_unreadable_archive(dirs: &AccountDirs) -> std::io::Result<PathBuf> {
    let archive = dirs.archive_db();
    let stamp = jiff::Zoned::now().strftime("%Y%m%d-%H%M%S").to_string();
    let kept = archive.with_file_name(format!("archive-unreadable-{stamp}.db"));
    std::fs::rename(&archive, &kept)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut from = archive.clone().into_os_string();
        from.push(suffix);
        let mut to = kept.clone().into_os_string();
        to.push(suffix);
        match std::fs::rename(&from, &to) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    let session = dirs.session_db();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut path = session.clone().into_os_string();
        path.push(suffix);
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(kept)
}

/// A short explanation for a failed invite lookup or join. Protocol errors
/// can carry identifiers, so only the kind of failure is shown.
fn invite_error(error: &str) -> String {
    let error = error.to_ascii_lowercase();
    if error.contains("401") || error.contains("not-authorized") {
        "This link was reset or you are not allowed to join.".to_owned()
    } else if error.contains("404") || error.contains("item-not-found") || error.contains("invalid")
    {
        "This invite link is invalid or has been reset.".to_owned()
    } else if error.contains("410") || error.contains("gone") {
        "This invite link has expired.".to_owned()
    } else if error.contains("409") || error.contains("conflict") {
        "You are already in this group.".to_owned()
    } else if error.contains("406") || error.contains("full") {
        "This group is full.".to_owned()
    } else {
        "WhatsApp could not open this invite link. Try again later.".to_owned()
    }
}

/// How long private content waits for phone lock state before it is shown
/// unconfirmed. A healthy sync answers well within this.
const PRIVACY_GRACE: Duration = Duration::from_secs(10);

/// How long WhatsappBro stays "available" after the window loses focus.
const PRESENCE_LINGER: Duration = Duration::from_secs(10);

/// The window owns every presence transition (#461). Left at the default
/// `Automatic` policy, the client announces "available" whenever it connects
/// or the push name syncs, so an account whose window sits in the tray still
/// shows online and the phone holds back its own notifications. WhatsappBro
/// announces through `Command::SetOnline` instead.
///
/// Public so the integration test in `tests/presence.rs` drives the same
/// builder step `start_bot` uses.
pub fn host_owned_presence<B, T, H, R>(
    builder: whatsapp_rust::bot::BotBuilder<B, T, H, R>,
) -> whatsapp_rust::bot::BotBuilder<B, T, H, R> {
    builder.with_presence_policy(PresencePolicy::Manual)
}

/// Waits longer after each failed lock-state recovery, so a collection the
/// server keeps refusing is not rebuilt every few seconds.
fn privacy_backoff(attempts: u32) -> Duration {
    Duration::from_secs(30)
        .saturating_mul(1 << attempts.saturating_sub(1).min(5))
        .min(Duration::from_secs(15 * 60))
}

struct UiEvents {
    sender: mpsc::UnboundedSender<RuntimeEvent>,
    generation: u64,
    /// The account session this connection belongs to: its events reach the
    /// worker only while that session is still the worker's.
    session: u64,
}

impl wa_events::EventHandler for UiEvents {
    fn handle_event(&self, event: Arc<wa_events::Event>) {
        let event = if matches!(
            event.as_ref(),
            wa_events::Event::DeleteMessageForMeUpdate(_)
        ) {
            RuntimeEvent::MessageRemoval {
                generation: self.generation,
                event,
            }
        } else {
            RuntimeEvent::WhatsApp {
                session: self.session,
                event,
            }
        };
        let _ = self.sender.send(event);
    }
}

/// A transcript read whose answer was withheld with the rest of the private
/// content, to be read again once content is shown.
#[derive(Clone, Debug, PartialEq)]
enum WithheldPage {
    /// `Command::LoadChat`.
    Page(ChatId, Option<super::PageKey>),
    /// `Command::LoadUntil`.
    Until(ChatId, String, super::PageKey),
    /// `Command::ListChatShared`, with its request.
    Media(ChatId, u64),
}

/// What a deletion did to this account's copy of a message, for the log.
#[derive(Debug, PartialEq)]
enum RemovalHere {
    /// A copy was removed; `revoked` when it already read "This message was
    /// deleted".
    Removed { revoked: bool },
    /// No copy of that message was here.
    NotFound,
    /// The deletion could not be saved or applied.
    Failed,
}

/// A failed attempt cannot settle any earlier attempt whose reply was lost.
fn message_removal_outcome(
    result: Result<(), whatsapp_rust::AppStateError>,
) -> MessageRemovalOutcome {
    match result {
        Ok(()) => MessageRemovalOutcome::Accepted,
        Err(_) => MessageRemovalOutcome::Uncertain,
    }
}

/// See `Worker::edits`.
#[derive(Default)]
struct EditGenerations {
    sent: u64,
    applied: u64,
}

#[derive(Clone, Copy)]
struct FileSendOptions {
    documents: bool,
    view_once: bool,
}

/// What a server ack settles.
#[derive(Clone)]
enum AwaitingAck {
    /// One of our sent messages, not yet placed at the server's time.
    Message(ChatId),
    /// A direct disappearing-timer change, not yet accepted.
    Timer(disappearing::TimerAck),
}

struct Worker {
    /// Private content may reach the UI.
    privacy_ready: bool,
    /// Phone lock state is known to be mirrored in the archive.
    privacy_confirmed: bool,
    /// Lock state must be rebuilt from a snapshot rather than caught up.
    privacy_snapshot: bool,
    /// When content is shown even though lock state is still unconfirmed.
    privacy_reveal_at: Option<Instant>,
    privacy_attempts: u32,
    privacy_warned: bool,
    privacy_recovering: bool,
    privacy_generation: u64,
    blocklist: crate::blocking::Blocklist,
    /// Serializes requests for one message, including across privacy-id mapping.
    message_removals_in_flight: HashSet<(ChatId, String)>,
    contact_generation: u64,
    privacy_retry: Instant,
    /// Latest star or unstar attempt per message. A finished request whose
    /// generation is older than this is dropped.
    star_generation: HashMap<(String, String), u64>,
    /// The account the star requests in flight belong to. A task that keeps
    /// the client of the account that left can finish after the next one has
    /// linked, and the per-message generations start over there, so the
    /// session has to be checked as well.
    star_session: u64,
    archive_requests: HashMap<ChatId, u64>,
    archive_sequence: u64,
    /// Latest pin or unpin attempt per message. A finished request whose
    /// generation is older than this is dropped.
    pin_generation: HashMap<(String, String), u64>,
    /// Transcript pages asked for while private content was withheld. Their
    /// answers never reached the interface, which still waits for them, so
    /// they are read again once content is shown (#180).
    withheld_pages: Vec<WithheldPage>,
    read_sync: ReadSync,
    /// Sending favorite chats to the phone, and reading its list once.
    favorite_chats: favorite_chats::FavoriteChats,
    poll_decrypting: usize,
    poll_history: poll_history::Requests,
    poll_sending: HashSet<(ChatId, String)>,
    interactive_sending: HashMap<(ChatId, String), String>,
    /// Everything WhatsApp has not acknowledged yet, by id: our sent messages,
    /// whose first ack's server time replaces their local stamp, and direct
    /// disappearing-timer changes, which are written only once accepted.
    awaiting_ack: HashMap<String, AwaitingAck>,
    /// Known Muse AI / Meta AI bot profiles keyed by JID.
    ai_bots: HashMap<ChatId, crate::model::AiBot>,
    ai_bots_loading: bool,
    /// Active WASA root secrets keyed by bot JID (e.g. Hatch `1807055946647697@bot`).
    wasa_secrets: HashMap<ChatId, hatch::WasaRootSecret>,
    /// Cached Meta Hatch / Muse identity (real name + encrypted avatar descriptor).
    hatch_identity: Option<hatch::HatchIdentity>,
    /// Whether `channel.bootstrap` has been sent on the current connection.
    hatch_bootstrapped: bool,
    /// Per chat, resolved when the attachment queued last has gone out.
    send_turns: HashMap<ChatId, oneshot::Receiver<()>>,
    /// The group message whose "Message info" is open.
    receipts_watch: Option<(ChatId, String)>,
    /// When receipts that never found their message were last dropped.
    receipts_pruned: Instant,
    /// The phone's reads and reactions waiting for their message.
    early: early_events::EarlyEvents,
    /// Notices a link that stays open after a sleep but carries nothing.
    link_watch: link_watch::LinkWatch,
    /// Serial background phone-history prefetch.
    prefetch: prefetch::State,
    chat_export: chat_export::State,
    /// Numbers phone-history requests, so a send result or a late answer is
    /// matched to the request it belongs to rather than to whichever request
    /// the chat has now.
    older_serial: u64,
    /// Requests that timed out but whose answer may still arrive, oldest
    /// first and bounded. A late answer is matched to one of these instead of
    /// being taken for a newer request of the same chat.
    late_older: VecDeque<LateOlder>,
    /// Whether an answer has carried the id of the request it answers. Until
    /// one has, an answer with an unknown id is still matched by its chat.
    older_ids_match: bool,
    dirs: AccountDirs,
    events: std::sync::mpsc::Sender<Event>,
    commands: mpsc::UnboundedSender<Command>,
    waker: Waker,
    archive: Archive,
    client: Option<Arc<Client>>,
    handle: Option<BotHandle>,
    wa_sender: mpsc::UnboundedSender<RuntimeEvent>,
    me_pn: Option<String>,
    me_lid: Option<String>,
    me_name: Option<String>,
    me_about: Option<String>,
    /// Privacy-id user part to phone-number user part.
    lid_to_pn: HashMap<String, String>,
    contacts: HashMap<String, Contact>,
    status: LinkStatus,
    pairing_phone: Option<String>,
    pair_code: Option<String>,
    qr: Option<String>,
    syncing: bool,
    sync_deadline: Option<Instant>,
    /// Groups queued or already requested. Queries are rate-limited.
    group_info_requested: HashSet<String>,
    /// Pending group metadata queue.
    group_info_queue: std::collections::VecDeque<String>,
    /// Group metadata attempt counts.
    /// Bumped whenever a leave is confirmed. `query_group_info` runs in a
    /// spawned task, so metadata asked for before the leave can land after it;
    /// the snapshot carries the generation it was issued in and a stale one
    /// cannot resurrect the chat.
    leave_generation: HashMap<String, u64>,
    /// Bumped whenever a rename made here is confirmed, for the same reason:
    /// metadata asked for before it must not bring the old subject back.
    subject_generation: HashMap<String, u64>,
    /// Bumped whenever a permission or member change made here is accepted:
    /// metadata asked for before it (the library joins a query already in
    /// flight) must not bring the old permissions or members back.
    settings_generation: HashMap<String, u64>,
    /// The photo each group was last sent, kept until WhatsApp answers so an
    /// accepted one shows at once rather than after a lookup the server may
    /// still answer with the old picture.
    group_pictures_sent: HashMap<ChatId, Vec<u8>>,
    /// Message acks seen before their `TimerSet`, by message id and bounded in
    /// time and count.
    early_acks: HashMap<String, disappearing::EarlyAck>,
    /// Bumped when the account unlinks, so a late completion (a timer's or a
    /// group edit's) or ack from the old session is ignored rather than
    /// written to the next one.
    account_session: u64,
    /// Description notices must outlive metadata requested before they arrived.
    description_generation: HashMap<String, u64>,
    /// Superseded metadata operations cannot update the archive or retry queue.
    group_info_generation: HashMap<String, u64>,
    /// The newest edit sent from here and the newest one applied, per
    /// message. The archive changes only when WhatsApp accepts an edit.
    edits: HashMap<(ChatId, String), EditGenerations>,
    edit_sequence: u64,
    group_info_tries: HashMap<String, u32>,
    /// Next retry time for failed group metadata requests.
    group_info_retry: Vec<(Instant, String)>,
    presence_subscribed: HashSet<String>,
    /// Chosen folder for new downloads, when not the cache.
    download_folder: Option<PathBuf>,
    /// Clean each chosen root once, before this worker can start downloads there.
    cleaned_download_folders: HashSet<PathBuf>,
    /// Settings' "Keep chats archived", for an account whose phone has not
    /// sent its own. Off, a new message unarchives its chat here, as the
    /// phone does; WhatsApp sends no mutation for it.
    keep_chats_archived: bool,
    /// The phone's own "Keep chats archived", inverted as WhatsApp sends it
    /// (`Some(true)`: a new message unarchives). It wins over Settings'.
    phone_unarchive_chats: Option<bool>,
    /// The phone's own "Disable link previews": while on, nothing is fetched
    /// for a link we send. Also on until the phone has said.
    link_previews_disabled: bool,
    /// The phone has not said yet, so its setting is read from a snapshot.
    link_previews_unknown: bool,
    /// That read is running.
    link_previews_reading: bool,
    /// The composer's page fetch in flight; a newer request aborts it.
    preview_fetch: Option<tokio::task::JoinHandle<()>>,
    /// The stored phone setting could not be read at startup; it is read
    /// again when needed, and chats stay archived until it is.
    phone_unarchive_unread: bool,
    /// Whether the window is focused and visible.
    online_wanted: bool,
    /// When `online_wanted` last changed.
    online_changed: Instant,
    /// The presence last confirmed on this connection.
    online_sent: Option<bool>,
    /// A presence request currently awaiting its result.
    presence_in_flight: bool,
    /// Push-name sync can trigger a library-owned availability announcement.
    presence_refresh_pending: bool,
    /// Invalidates completions from an older connection.
    presence_generation: u64,
    /// Bumped by each connection's followed-channel query, so the answer of
    /// an earlier one cannot rename or drop channels after a newer one.
    channel_list_generation: u64,
    /// Pending phone-history requests by chat.
    pending_older: HashMap<ChatId, OlderRequest>,
    /// Chats already told that the phone did not answer; cleared when the
    /// phone sends that chat's history or the link reconnects.
    older_warned: HashSet<ChatId>,
    /// Deferred profile-picture requests and retry counts.
    pending_avatars: HashMap<(String, bool), u32>,
    /// Followed channels' pictures, which no profile-picture lookup finds.
    channel_pictures: channel_pictures::ChannelPictures,
    /// Active recent-sticker downloads by hash.
    sticker_fetches: HashSet<String>,
    /// Active chat-sticker downloads by chat and message id.
    sticker_downloads: HashSet<(ChatId, String)>,
    /// Cancel flags of the files being sent.
    /// Content hashes of the stickers last listed in Recent, by file.
    recent_hashes: HashMap<PathBuf, String>,
    /// Sticker emojis by file, with the size and time they were read at.
    emoji_cache: HashMap<PathBuf, EmojiStamp>,
    /// Favorite stickers being fetched from the phone's list, by hash.
    favorite_fetches: HashSet<String>,
    /// Favorites waiting for their turn, and the pause the server asked for.
    sticker_pace: sticker_pace::Pace,
    /// Recent stickers whose download failed this session, not asked again.
    sticker_failed: HashSet<String>,
    /// Chat stickers whose picker download failed this session, not asked
    /// again.
    sticker_download_failed: HashSet<(ChatId, String)>,
    /// The server paused picker downloads with some left to fetch; the tick
    /// fetches them once the pause is over.
    sticker_resume: bool,
    /// Chat stickers clicked while a picker download of theirs was in
    /// flight, downloaded again, re-upload and all, if that one fails.
    sticker_clicked: HashSet<(ChatId, String)>,
    /// Those clicked stickers downloading again; one that arrives refreshes
    /// the picker's shelves, as a picker download would.
    sticker_retried: HashSet<(ChatId, String)>,
    /// Picker stickers that arrived since the shelves were last sent.
    sticker_arrivals: usize,
    /// Whether favorite changes are on their way to the phone.
    favorites_pushing: bool,
    /// More favorite changes arrived while a push was running.
    favorites_again: bool,
    /// The phone's favorites from before WhatsappBro followed them were replayed.
    favorites_recovered: bool,
    /// That replay is running.
    favorites_recovering: bool,
    /// The phone's contacts from before first names were kept were replayed.
    first_names_recovered: bool,
    /// That replay is running.
    first_names_recovering: bool,
    /// The phone's stars from before WhatsappBro followed them were replayed.
    stars_recovered: bool,
    /// That replay is running.
    stars_recovering: bool,
    /// Active attachment downloads by chat, message id, and carousel card.
    downloads: HashSet<(ChatId, String, Option<usize>)>,
    /// Serial forward in flight. The next send waits for the running one.
    forward_queue: Option<ForwardQueue<ForwardJob>>,
    call: Option<calls::CallRuntime>,
    /// Group calls ringing on the phone that this device does not join while group calls are off
    /// (`calls::GROUP_CALLS_ENABLED`): kept only so each is filed in its group as it ends, as a
    /// call that rang here and was answered elsewhere or missed is. Oldest first, a few at most.
    phone_only_calls: Vec<crate::calls::Call>,
    /// The devices the call screen was last handed, kept so a device that goes away can be named
    /// by the description the user saw in the picker rather than by its node name.
    call_devices: crate::calls::DeviceList,
}

/// A queued forward: where it goes, the protobuf, and its disappearing timer.
type ForwardJob = (ChatId, Jid, wa::Message, Option<u32>);

/// Pure queue behind a serial forward. `T` is one job's payload.
struct ForwardQueue<T> {
    remaining: VecDeque<(String, T)>,
    current: Option<String>,
}

enum ForwardStep<T> {
    /// The ack belongs to something else.
    Ignore,
    Next {
        id: String,
        payload: T,
    },
    Finished,
}

impl<T> ForwardQueue<T> {
    fn new() -> Self {
        Self {
            remaining: VecDeque::new(),
            current: None,
        }
    }

    /// Queues a batch and returns the job to start now, when the queue is idle.
    /// A batch that arrives while one runs waits behind it, in order.
    fn push(&mut self, jobs: Vec<(String, T)>) -> Option<(String, T)> {
        let mut jobs = jobs.into_iter();
        if self.current.is_some() {
            self.remaining.extend(jobs);
            return None;
        }
        let (id, payload) = jobs.next()?;
        self.current = Some(id.clone());
        self.remaining.extend(jobs);
        Some((id, payload))
    }

    fn ack(&mut self, id: &str) -> ForwardStep<T> {
        if self.current.as_deref() != Some(id) {
            return ForwardStep::Ignore;
        }
        match self.remaining.pop_front() {
            Some((next, payload)) => {
                self.current = Some(next.clone());
                ForwardStep::Next { id: next, payload }
            }
            None => {
                self.current = None;
                ForwardStep::Finished
            }
        }
    }
}

/// Decoded history chunk waiting to be canonicalized and archived.
struct ParsedHistory {
    chats: Vec<ParsedChat>,
    push_names: Vec<(String, String)>,
    lids: Vec<(String, String)>,
    /// Recent phone stickers included with history sync.
    stickers: Vec<wa::StickerMetadata>,
}

/// A phone-history request waiting for its chunk.
struct OlderRequest {
    asked: Instant,
    /// The oldest archived message when it was asked.
    before: super::PageKey,
    /// Whether the reader asked by scrolling to the top. Only these report a
    /// phone that does not answer.
    explicit: bool,
    /// Asked by the background prefetch: its answer fills the archive without
    /// moving the view or counting against the phone. A reader who asks for
    /// the same chat while it waits takes it over.
    background: bool,
    /// Tells this request's send result from a later request's.
    serial: u64,
    /// The id the request went out under, once the send returns. The phone's
    /// answer names it, which is how the answer is matched to the request.
    request: Option<String>,
}

/// A request that timed out, kept in case its answer still arrives.
struct LateOlder {
    chat: ChatId,
    serial: u64,
    background: bool,
    request: Option<String>,
}

/// How many timed-out requests are remembered for a late answer.
const LATE_OLDER_LIMIT: usize = 32;

/// The request an on-demand history answer belongs to.
#[derive(Debug, PartialEq)]
enum AnswerOwner {
    /// The chat's request still waiting.
    Pending,
    /// A request that timed out, by its place in `late_older`.
    Late(usize),
    /// No request here asked for it.
    Unclaimed,
}

struct ParsedChat {
    diagnostics: HistoryDiagnostics,
    id: String,
    name: Option<String>,
    unread: Option<u32>,
    /// The phone's unread mark; `None` when the chunk omits it.
    marked_unread: Option<bool>,
    /// `None` means the history chunk omitted archive metadata.
    archived: Option<bool>,
    pinned_at: Option<i64>,
    /// Outer None means the history chunk omitted mute metadata.
    muted_until: Option<Option<i64>>,
    /// `None` means the history chunk omitted lock metadata.
    locked: Option<bool>,
    ephemeral_expiration: Option<u32>,
    ephemeral_setting_timestamp: Option<i64>,
    last_activity: i64,
    pn_jid: Option<String>,
    lid_jid: Option<String>,
    /// Whether the phone reports more available history.
    more_on_phone: Option<bool>,
    messages: Vec<ParsedMessage>,
    revoked: Vec<String>,
    poll_updates: Vec<HistoryPollUpdate>,
    reactions: Vec<HistoryReaction>,
    clips: Vec<HistoryClip>,
    pins: Vec<HistoryPin>,
}

/// A motion photo's clip from history, filed for its photo.
struct HistoryClip {
    parent: String,
    sender: Option<String>,
    from_me: bool,
    raw: Vec<u8>,
}

/// Counts only. Never put message keys, bodies, names, or raw protobufs here:
/// this summary is safe to request from a user's ordinary application log.
#[derive(Debug, Default)]
struct HistoryDiagnostics {
    entries: usize,
    missing_envelope: usize,
    missing_key: usize,
    missing_body: usize,
    ciphertext_stubs: usize,
    futureproof_body: usize,
    edited_wrappers: usize,
    edit_snapshots: usize,
    rekeyed_edit_snapshots: usize,
    invalid_edits: usize,
    edit_without_key: usize,
    edit_without_body: usize,
    encrypted_edits: usize,
    other_protocol: usize,
    unclassified: usize,
}

struct HistoryPollUpdate {
    id: String,
    sender: Option<String>,
    from_me: bool,
    timestamp: i64,
    update: wa::message::PollUpdateMessage,
}

/// A pin or unpin the phone's history carries for one message.
struct HistoryPin {
    target: String,
    pinned: bool,
    duration_secs: u32,
    at: i64,
    /// Who pinned it, for the notice the chat shows.
    pinner: crate::archive::Pinner,
}

/// Standalone reaction from history, applied after the parent row is stored.
struct HistoryReaction {
    target: String,
    sender: Option<String>,
    from_me: bool,
    body: HistoryReactionBody,
    /// When it was sent, in milliseconds.
    sent_at: i64,
}

enum HistoryReactionBody {
    Plain(String),
    Encrypted { payload: Vec<u8>, iv: Vec<u8> },
}

struct ParsedMessage {
    id: String,
    sender: Option<String>,
    from_me: bool,
    push_name: Option<String>,
    timestamp: i64,
    history_order: Option<i64>,
    edited: bool,
    content: Content,
    status: Delivery,
    quoted: Option<Quoted>,
    reactions: Vec<(Option<String>, bool, String)>,
    mentions: Vec<String>,
    forwarded: bool,
    thumbnail: Option<Vec<u8>>,
    raw: Vec<u8>,
    poll_secret: Option<Vec<u8>>,
    poll_votes: Vec<wa::PollUpdate>,
    /// The phone's per-recipient receipts for one of our messages. A group's
    /// list may name only some of its members.
    receipts: Vec<wa::UserReceipt>,
    /// An edit made before linking that history carries encrypted with the
    /// original's secret (#582). The worker opens it before filing, and the
    /// row's body comes from it; one it cannot open is not filed.
    sealed_edit: Option<SealedEdit>,
}

/// An encrypted MESSAGE_EDIT from history, still to be opened. Its message
/// is filed under the edited message's id, as a full snapshot.
struct SealedEdit {
    payload: Vec<u8>,
    iv: Vec<u8>,
    /// The history entry's own message secret, which may be the original's.
    entry_secret: Option<Vec<u8>>,
}

/// How many of a chat's newest messages are searched for one the phone has.
const PHONE_RANGE_LOOKBACK: usize = 20;

/// The range WhatsApp checks before it archives or unarchives a chat on the
/// phone: the chat's newest message. A phone left the chat in place when
/// the change came without one. A row WhatsappBro invented (a local call entry,
/// a disappearing-timer notice) was never sent under that id, so it gives its
/// time but names no message, and a message without a time is treated as
/// none.
fn archive_range(jid: &Jid, last: Option<&Message>) -> whatsapp_rust::SyncActionMessageRange {
    let Some(last) = last.filter(|last| last.timestamp > 0) else {
        return whatsapp_rust::message_range(crate::util::now(), None, Vec::new());
    };
    let participant = (jid.is_group() && !last.from_me)
        .then(|| Worker::jid_of(&last.sender))
        .flatten();
    let key = (!crate::model::local_message_id(&last.id))
        .then(|| whatsapp_rust::MessageId::new(&last.id).ok())
        .flatten()
        .and_then(|id| {
            whatsapp_rust::MessageRef::new(jid, id, participant.as_ref(), last.from_me).ok()
        });
    whatsapp_rust::message_range(last.timestamp, None, key.map(|key| (key, last.timestamp)))
}


#[cfg(test)]
mod tests;
#[cfg(test)]
use tests::receipt_tests;
