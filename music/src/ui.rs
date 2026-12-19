//! The application UI: state, playback logic and the per-frame layout.
//!
//! Layout: animated album-art background (shader.rs) → sidebar, top bar and page
//! content → player bar → now-playing overlay (slides up) → toasts.


mod window;
pub(super) use window::*;
mod app_frame;
mod types;
use types::*;
pub use types::{Action, Selection, HomeState, Reco, HomeRows, Channels, RecentSearch, MotionView};
mod actions;
mod arrive;
mod bar_swipe;
mod collections;
mod comments;
mod dev;
mod dialogs;
mod glyphs;
mod hero;
mod integrations;
mod jam;
mod karaoke;
mod keybinds;
mod lists;
mod lyric_prefs;
mod mini;
mod notes;
mod nowplaying;
mod pace;
mod pages;
mod palette;
mod playback;
mod presence;
mod queue;
mod ratings;
mod responses;
mod resume;
mod row_drag;
mod seek_wheel;
mod shell;
mod sorts;
mod storage;
mod titlebar;
mod transfer;
mod recognize;
mod undo;
mod wheel;
mod widgets;



























mod account;
pub use mini::{init_pill, set_hwnd as set_mini_hwnd};
pub use titlebar::{custom as custom_titlebar, drop_caption, init as init_titlebar, inset as titlebar_inset, set_hwnd as set_titlebar_hwnd};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use crossbeam_channel::Receiver;
use egui::{Color32, Ui};
use crate::media::MediaControlEvent;
use crate::audio::{AudioEvent, AudioHandle};
use crate::backend::{ArtistPage, Backend, Explore, Library, Req, Resp, SearchResults};
use crate::link::Link;
use crate::lyrics::LyricsSet;
use crate::media::Media;
use crate::model::{Card, Chip, Shelf, Target, Track};
use crate::shader::Background;
use crate::theme;
use lists::{LIBRARY_SONGS, LIKED_MUSIC, Lists};
use queue::Queue;
use dev::{dev_script, dev_screenshot, dev_var};
use dialogs::text_field;
use playback::MiniSweep;
pub use queue::Repeat;
#[derive(Clone, PartialEq, Hash, Debug)]
pub enum Page {
    Home,
    New,
    /// A Moods & genres category, by its browse params.
    Mood(String),
    Library(LibTab),
    Search(String),
    Downloads,
    Album(String),
    Playlist(String),
    Artist(String),
    /// One of an artist's shelves with all of it (a Show all): `artist` is the artist's
    /// id and `title` names the shelf (Albums / Singles / Songs).
    ArtistShelf { artist: String, title: String },
    Settings,
    /// Transfer from Spotify.
    Transfer,
    /// Listen together.
    Jam,
}
#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum LibTab {
    Playlists,
    /// Every song saved to the library (`LIBRARY_SONGS`), as the website's Songs.
    Saved,
    /// Liked songs: the Liked Music playlist.
    Songs,
    Albums,
    /// Subscribed artists.
    Artists,
    /// Saved podcast shows (with Settings › Playback › Show podcasts on).
    Podcasts,
    History,
    Uploads,
}
#[derive(Clone, Copy, PartialEq)]
pub enum NpTab {
    Lyrics,
    UpNext,
    Comments,
    /// Neither panel: just the artwork.
    Art,
}
/// An artist shelf opened with Show all: everything the artist has for one kind of
/// release (or every song the page listed, when YouTube named no playlist for it).
pub struct ShelfPage {
    /// The artist's id and the shelf's name, what the page is keyed by.
    pub key: (String, String),
    /// The shelf as its header says it ("Singles & EPs" keeps its own name).
    pub title: String,
    /// The artist, as the page's strap.
    pub artist_name: String,
    /// The releases, when the shelf is one of releases.
    pub cards: Vec<Card>,
    /// The songs, when the shelf is the artist's songs.
    pub tracks: Option<Vec<Track>>,
    /// The discography request is out and nothing is here yet.
    pub loading: bool,
}
/// The shelf-page keys, as the artist page's Show-all buttons open them.
pub(super) const SONGS_SHELF: &str = "Songs";
pub(super) const SINGLES_SHELF: &str = "Singles";
/// What a shelf page is headed: the artist page's own name for the shelf when it has
/// one, else the key.
pub(super) fn shelf_title(key: &str) -> String {
    match key {
        SONGS_SHELF => "Songs".to_owned(),
        SINGLES_SHELF => "Singles & EPs".to_owned(),
        other => other.to_owned(),
    }
}
/// User intents collected while drawing; applied after the frame's UI pass.
pub struct App {
    pub(super) backend: Backend,
    pub(super) audio: AudioHandle,
    pub(super) ch: Channels,
    pub(super) media: Option<Media>,
    pub(super) discord: Option<crate::discord::Discord>,
    pub(super) discord_enabled: bool,
    /// Last card sent to Discord, to send only real changes.
    pub(super) discord_sent: Option<crate::discord::Card>,
    pub(super) discord_updates: crate::discord::Updates,
    pub(super) discord_edit: Option<(crate::discord::Prefs, std::time::Instant)>,
    pub(super) discord_applied: Option<crate::discord::Prefs>,
    pub(super) discord_artwork: crate::discord_artwork::Artwork,
    /// How the card reads: one wording for both paths, the plain IPC card and the
    /// linked account's gateway one.
    pub(super) discord_prefs: crate::discord::Prefs,
    /// The linked Discord account ("Discord via link"): its gateway service, the
    /// token (kept in the vault), and who the account is, for the settings row.
    pub(super) discord_link: Option<Arc<crate::discord_link::Service>>,
    pub(super) discord_link_token: Option<String>,
    pub(super) discord_link_user: Option<crate::discord_link::User>,
    /// A Discord sign-in window is up; its outcome lands in between.
    pub(super) discord_link_busy: bool,
    /// The Last.fm account scrobbles go to; a sign-in in progress and its outcome.
    pub(super) lastfm_user: Option<String>,
    pub(super) lastfm_busy: Arc<AtomicBool>,
    pub(super) lastfm_result: Arc<std::sync::Mutex<Option<Result<String, String>>>>,
    /// The play generation Last.fm last heard about, and whether it was scrobbled.
    pub(super) scrobble: Option<(u64, bool)>,
    /// Last session's song, restored paused: Play starts it from here.
    pub(super) resume_at: Option<Duration>,
    /// That song came from another device's queue, so playing it here is a new play.
    pub(super) resume_counts: bool,
    /// Song picked on a music video's switch while it was paused: Play starts its song
    /// version, as the switch does while it plays.
    pub(super) resume_as_song: bool,
    /// When something last played here (unix seconds), to tell whether another
    /// device has played since. When the cross-device queue was last asked for (`now`).
    pub(super) listened_at: u64,
    pub(super) queue_checked: Option<f64>,
    /// When Liked Music was last asked for on the window regaining focus (see
    /// `sync_server_queue`): likes changed elsewhere show, at most every ten minutes.
    pub(super) liked_checked: Option<f64>,
    pub(super) was_focused: bool,
    /// Album / playlist / artist the queue was started from, so its card shows pause.
    pub(super) queue_source: Option<Target>,
    /// The name of a source played straight from its card, which isn't kept (see `playing_from`).
    pub(super) played_title: Option<(Target, String)>,
    /// Asked to play (shuffled?) before its songs are here: a playlist's first page, or
    /// an album's or artist's songs (`Req::PlayCollection`).
    pub(super) play_pending: Option<(Target, bool)>,
    /// The last link to play or open whose answer (`Req::Link`) isn't here yet.
    pub(super) link_pending: Option<Link>,
    /// The last song link in the search box that was looked up: its song, or why there's none.
    pub(super) link_preview: Option<(Link, Result<Track, String>)>,
    pub(super) bg: Option<Background>,
    // navigation
    pub(super) page: Page,
    pub(super) back: Vec<Page>,
    pub(super) forward: Vec<Page>,
    pub(super) page_changed: f64,
    pub(super) loading: bool,
    /// The current page's request failed with nothing cached: show a retry, not a skeleton.
    pub(super) load_failed: bool,
    pub(super) search_text: String,
    /// The route query the box was last filled from, so clearing it isn't undone.
    pub(super) search_synced: String,
    /// Past searches, newest first, for the search landing.
    pub(super) recent_searches: Vec<RecentSearch>,
    /// A search whose results are on screen, waiting for the first result to be opened.
    pub(super) search_pending: bool,
    /// What was typed, the search terms for it, and the songs, artists and albums it
    /// most likely means.
    pub(super) suggestions: (String, Vec<crate::ytm::Suggestion>, Vec<Card>),
    /// Up to 32 query results, oldest first, scoped to the current suggestion round.
    pub(super) suggest_cache: VecDeque<(String, Vec<crate::ytm::Suggestion>, Vec<Card>)>,
    /// The suggestion picked with the arrow keys, which Enter searches (or, past the
    /// terms, plays or opens).
    pub(super) suggest_sel: Option<usize>,
    /// Bumped when a past search is removed or the account changes: suggestions
    /// requested before that are dropped when they arrive, rather than bring it back.
    pub(super) suggest_round: u64,
    /// Removals sent and not yet confirmed: the list is asked for again once they're done.
    pub(super) forgets_pending: u32,
    pub(super) suggest_due: Option<f64>,
    // page data
    pub(super) home: Option<HomeState>,
    pub(super) home_loading: bool,
    /// The Home last asked for is a mood's, not the plain feed (kept for the next launch).
    pub(super) home_mood: bool,
    /// Home's recommendation rows, grown from the listening history.
    pub(super) reco: Reco,
    /// When they were last asked for (app time, s), to pace the re-asks.
    pub(super) reco_asked: Option<f64>,
    /// Home's local rows, off the same listening (rebuilt with the asks).
    pub(super) home_rows: HomeRows,
    /// The hero pager: which card is showing, and when it was switched to.
    pub(super) hero_page: usize,
    pub(super) hero_at: f64,
    /// A gacha roll under way (see `hero::Gacha`).
    pub(super) gacha: Option<hero::Gacha>,
    /// The song the last gacha roll landed on: the card's cover between rolls, so it
    /// keeps saying what played instead of showing the pool's first song.
    pub(super) last_roll: Option<Track>,
    /// The songs a gacha rolls from, rebuilt with the local rows.
    pub(super) gacha_pool: Vec<Track>,
    /// The hero's discoveries: what each grew from and what it found.
    pub(super) discover: Vec<(Track, Track)>,
    /// "All time hits", the charts page's most played, as cards.
    pub(super) all_time_hits: Vec<Card>,
    /// "From the community": playlists off the artists you play, not YouTube's own.
    pub(super) community: Vec<Card>,
    /// "Live shows" and "Music videos for you", off the same artists' pages.
    pub(super) live_shows: Vec<Card>,
    pub(super) videos_for_you: Vec<Card>,
    pub(super) explore: Option<Explore>,
    /// The Moods & genres category last opened.
    pub(super) mood: Option<crate::ytm::MoodPage>,
    pub(super) search: Option<SearchResults>,
    /// Where a search looks: all of YouTube Music, or just your library or your uploads.
    pub(super) search_scope: crate::ytm::Scope,
    /// Albums and playlists opened lately, so going back to one shows it at once (and
    /// refreshes it quietly), and their loads under way.
    pub(super) lists: Lists,
    /// Each list's chosen order, remembered.
    pub(super) sorts: sorts::ListSorts,
    /// Playlists a sort was asked of, until they load in that order (or it fails).
    pub(super) sorting: HashMap<String, lists::SortWait>,
    pub(super) artist: Option<ArtistPage>,
    /// Subscribes and unsubscribes: the one under way, and what they settled.
    pub(super) subscriptions: actions::Subscriptions,
    /// The artist shelf page that's open (a Show all): its key, title, artist's name,
    /// and either the cards or the songs it lists. One at a time — opening another
    /// artist's shelf replaces it, like `artist` does for artist pages.
    pub(super) shelf: Option<ShelfPage>,
    /// A shelf page waiting for its artist page to come in (it wasn't kept), so the
    /// discography request can carry the shelf's More link.
    pub(super) shelf_pending: Option<(String, String)>,
    pub(super) library: Option<Library>,
    /// When the library was last requested; the sidebar spinner gives up after a while.
    pub(super) library_requested: std::time::Instant,
    pub(super) history: Option<Vec<Track>>,
    pub(super) uploads: Option<Vec<Track>>,
    /// The Library's local music (see [`crate::local`]), read when the page opens or
    /// the index changes under it.
    pub(super) local: Vec<Track>,
    /// The local index as this page last read it (`local::revision`).
    pub(super) local_seen: u64,
    /// How many songs the last local add brought in, for a toast (set on the picker's thread).
    pub(super) local_added: Arc<std::sync::Mutex<Option<usize>>>,
    /// The Downloads page, read from the download index when the page opens.
    pub(super) downloads: Option<Vec<Track>>,
    /// How many of this session's saves `downloads` has (`downloads::saved_since`).
    pub(super) downloads_seen: usize,
    /// Albums, playlists and selections downloading now.
    pub(super) download_runs: Vec<crate::backend::DownloadRun>,
    /// Whether a collection's songs are all downloaded, by its id, as its page last
    /// found (with how many songs it had then); cleared when a download finishes.
    pub(super) all_downloaded: HashMap<String, (u64, bool)>,
    /// Files chosen in the upload dialog, handed over from its thread.
    pub(super) picked_uploads: Arc<std::sync::Mutex<Option<Vec<std::path::PathBuf>>>>,
    pub(super) liked: HashSet<String>,
    pub(super) ratings: ratings::Ratings,
    pub(super) rating_settings: ratings::Settings,
    pub(super) selection: Selection,
    pub(super) account_name: Option<String>,
    pub(super) account_avatar: Option<String>,
    /// The signed-in account's channels and which one is used, once Settings asked.
    pub(super) channels: Option<crate::backend::Channels>,
    /// When they were last asked for (`ui.input` time).
    pub(super) channels_asked: Option<f64>,
    /// The channel being switched to, named for the toast once it's done.
    pub(super) switching_to: Option<String>,
    /// Last launch's playlists, shown in the sidebar until the library arrives.
    pub(super) sidebar_cache: Option<Vec<Card>>,
    // playback
    /// Where long tracks (podcast episodes, mixes) were left, to pick up from there.
    pub(super) resume: resume::Points,
    /// The track playing, once it has started, for where it's left to be noted when another starts.
    pub(super) left_from: Option<String>,
    /// The track about to start was picked (clicked, a list played, one jumped to in the
    /// queue), rather than come to by Next, the queue running on or radio: only then
    /// does a long one pick up where it was left.
    pub(super) picked: bool,
    pub(super) queue: Queue,
    pub(super) generation: u64,
    /// Monotonic counter for assigning play and staged-gapless generation numbers without collisions.
    pub(super) gen_counter: u64,
    /// Next song staged into the audio engine ahead of the current track's end for gapless playback.
    pub(super) staged: Option<StagedNext>,
    pub(super) buffering: bool,
    /// Unplayable songs skipped in a row; a run of them stops playback instead of
    /// racing through the queue.
    pub(super) skip_streak: u32,
    /// Times the current song was reopened after its download failed.
    pub(super) recoveries: u32,
    pub(super) autoplay: bool,
    /// What was played, skipped, banned and liked, kept between launches — the
    /// signal Home's local rows and recommendation rows grow from.
    pub(super) listening: crate::listening::Listening,
    /// Which account's (or the signed-out) store `listening` is: the one-way key of
    /// the signed-in session it was loaded for, swapped with it at each sign-in and
    /// sign-out (see `responses.rs`), so the writes land in that scope's own file.
    pub(super) listening_scope: Option<String>,
    /// The song being watched for its event, and how much of it has actually played
    /// (pauses and buffering don't count), for [`App::watch_listening`].
    pub(super) watched: Option<Watched>,
    pub(super) watched_frame: f64,
    /// The level volume normalization brings songs to.
    pub(super) normalize: crate::audio::Normalize,
    pub(super) log_volume: bool,
    /// Pausing and playing again fade, rather than cut off and start at once.
    pub(super) pause_fade: bool,
    /// Songs end where they go silent for good.
    pub(super) skip_silence: bool,
    pub(super) high_quality: bool,
    pub(super) backup_stream: bool,
    /// Settings › Playback › Find speakers on your network, which network speakers need.
    pub(super) local_network: bool,
    pub(super) backup_prompt: BackupPrompt,
    pub(super) reveal_backup_setting: bool,
    pub(super) backup_setting_highlight_until: f64,
    /// Play an official music video as its song version when one is found.
    pub(super) play_songs: bool,
    /// Show music videos moving, playing their own audio to stay in time.
    pub(super) show_video: bool,
    /// The tallest a music video plays at, one of [`VIDEO_QUALITIES`].
    pub(super) video_quality: u32,
    /// The video on show or on its way, by id.
    pub(super) video: Option<(String, Option<crate::video::Player>)>,
    pub(super) video_frame: Option<egui::TextureHandle>,
    /// Full screen fills the screen with the video, past the black bars that came with it.
    pub(super) video_fill: bool,
    /// The video's picture inside those bars, as a fraction of the frame, widened frame by
    /// frame, and when it was last looked at.
    pub(super) video_content: Option<egui::Rect>,
    pub(super) video_content_at: f64,
    /// The glow around a video, from its colours.
    pub(super) ambient_light: bool,
    pub(super) glow: Option<nowplaying::Glow>,
    pub(super) hide_search_videos: bool,
    /// Leave explicit songs out of lists and the queue.
    pub(super) hide_explicit: bool,
    /// Podcast shows and episodes on Home, in search and in the library.
    pub(super) show_podcasts: bool,
    /// Now playing's Comments panel. Off by default.
    pub(super) show_comments: bool,
    /// With them, ask YouTube for its Restricted Mode too.
    pub(super) restricted_mode: bool,
    /// The song version playing in place of the current music video.
    pub(super) playing_as: Option<PlayingAs>,
    /// Songs' music videos, for the Song/Video switch: looked up once each (`None`: it has
    /// none, or the answer hasn't come yet).
    pub(super) music_videos: HashMap<String, Option<crate::ytm::MusicVideo>>,
    /// Where the music plays ("Play on"), and its name, for when it's not there; and the
    /// sound cards last listed there.
    pub(super) destination: crate::destination::Destination,
    pub(super) destination_name: String,
    pub(super) output_devices: Vec<crate::audio::OutputDevice>,
    pub(super) radio_pending: bool,
    /// Radio seeds this session's autoplay has already grown from, so the queue
    /// drifts forward rather than orbiting one station (not kept: a fresh session
    /// may want the same station back).
    pub(super) used_radio_seeds: std::collections::VecDeque<String>,
    /// When autoplay may ask again after an answer that landed nothing — a dead
    /// station must not become a request a frame.
    pub(super) radio_retry_at: Option<std::time::Instant>,
    pub(super) seek_drag: Option<f32>,
    /// The mouse wheel over a seek bar: where it's seeking to until it rests.
    pub(super) seek_wheel: seek_wheel::SeekWheel,
    // visuals
    pub(super) art_key: Option<String>,
    /// `art_key`'s song got no cover: asked again next time, in case it was the network.
    pub(super) art_uncovered: bool,
    pub(super) art_changed: f64,
    /// The animated cover found for each song asked this session, per song id. Filled
    /// by Apple's lookup (ytm-rs's `canvas`, which remembers its answers on disk) or
    /// Spotify's canvas fallback.
    pub(super) canvas_covers: std::collections::HashMap<String, String>,
    /// Songs whose Apple lookup is done, found or not: a miss hands the song to
    /// Spotify's canvas.
    pub(super) canvas_apple_done: std::collections::HashSet<String>,
    /// Apple animated-cover lookups already in flight.
    pub(super) canvas_apple_waiting: std::collections::HashSet<String>,
    /// Songs Spotify had nothing for when last asked, and when: asked again after a
    /// while, since a lookup can fail on a network hiccup rather than for good.
    pub(super) canvas_missed: std::collections::HashMap<String, std::time::Instant>,
    /// Spotify canvas lookups already in flight.
    pub(super) canvas_waiting: std::collections::HashSet<String>,
    /// Decoders for the animated covers on screen.
    pub(super) motion_views: std::collections::HashMap<String, MotionView>,
    /// Settings › Artist pages: the listener's own signature service, or empty.
    pub(super) signature_api: String,
    /// Signatures already uploaded, by name key (`artist_signature::key`).
    pub(super) signature_tex: std::collections::HashMap<String, egui::TextureHandle>,
    /// Signatures fetched but not yet uploaded, keyed the same way.
    pub(super) signature_images: std::collections::HashMap<String, (usize, usize, Vec<u8>)>,
    /// Names the service had nothing for, and when: asked again after a minute.
    pub(super) signature_missed: std::collections::HashMap<String, std::time::Instant>,
    /// Signature lookups already in flight.
    pub(super) signature_waiting: std::collections::HashSet<String>,
    /// Settings › Music sources: the listener's Bitchord addon links, in the order given.
    pub(super) hires_sources: Vec<String>,
    /// Each addon's on/off switch, parallel to [`Self::hires_sources`].
    pub(super) hires_enabled: Vec<bool>,
    /// The "+ Add a source" row is open.
    pub(super) hires_adding: bool,
    /// What's typed in that row, before it's added.
    pub(super) hires_draft: String,
    /// Focus the draft row as soon as it opens.
    pub(super) hires_focus: bool,
    /// Each source's Test (by the link as typed), the way the proxy test runs: a slot
    /// the check's thread fills while the page draws — `None` not run, `Some(None)`
    /// running, `Some(Some(..))` the verdict. Keyed by the link, so edits start fresh.
    pub(super) hires_tests: HashMap<String, Arc<std::sync::Mutex<SourceTest>>>,
    /// Ask the addons for Dolby Atmos renditions.
    pub(super) prefer_atmos: bool,
    /// Settings › Music sources: whether the whole Bitchord addons row is on, and the
    /// providers ported from Mochy-Music. Monochrome's built-in streamer and the servers
    /// the listener added are separate rows in the sources' priority list.
    pub(super) addons_on: bool,
    pub(super) mono_servers_on: bool,
    pub(super) youtube_on: bool,
    /// The sources' priority: which is tried before which, as the rows list them.
    pub(super) source_order: Vec<crate::backend::MusicSource>,
    /// Settings › Music sources: the providers ported from Mochy-Music are on, and the
    /// stream quality JioSaavn's row picked.
    pub(super) jiosaavn: bool,
    pub(super) jiosaavn_quality: crate::providers::SaavnQuality,
    pub(super) monochrome: bool,
    /// The "+ Add a custom provider" row is open.
    pub(super) provider_adding: bool,
    /// What's typed in that row, before it's added.
    pub(super) provider_draft: String,
    /// Focus the draft row as soon as it opens.
    pub(super) provider_focus: bool,
    /// Each link's add-probe (both formats at once), by the link as typed: a slot the
    /// check's threads fill while the page draws.
    pub(super) provider_tests: HashMap<String, Arc<std::sync::Mutex<Option<Option<ProviderVerdicts>>>>>,
    /// What the last add found, so it stays on the page after the row closes.
    pub(super) provider_last: Option<ProviderVerdicts>,
    /// Monochrome's added servers, one link per line (the built-in streamer isn't here).
    pub(super) mono_servers: Vec<String>,
    /// Each Monochrome server's Test (by the link as typed), the way the hi-res sources'
    /// run: a slot the check's thread fills while the page draws. JioSaavn has one too.
    pub(super) mono_tests: HashMap<String, Arc<std::sync::Mutex<SourceTest>>>,
    pub(super) saavn_test: Arc<std::sync::Mutex<SourceTest>>,
    /// The built-in Monochrome streamer's Test, the same run JioSaavn's takes.
    pub(super) monochrome_test: Arc<std::sync::Mutex<SourceTest>>,
    /// What the playing stream is (codec, rate, depth, size), when a hi-res source
    /// supplied it, with the generation it belongs to.
    pub(super) audio_info: Option<(u64, crate::hires::Info)>,
    /// Stats for nerds: show the codec, sample rate and bitrate of what's playing at
    /// the foot of the cover in Now playing, whatever the source.
    pub(super) show_nerd_stats: bool,
    /// What `generation`'s decoder is being fed, whatever the source.
    pub(super) stream_stats: Option<(u64, crate::stream::Stats)>,
    /// A background upgrade from YouTube to a hi-res copy is under way.
    pub(super) upgrading_quality: bool,
    /// The player's "Upgrade quality" was pressed and no hi-res stream has answered yet:
    /// the difference between a search that ran and found nothing and one never started.
    pub(super) upgrade_asked: bool,
    /// Play YouTube first and upgrade to hi-res in the background, instead of waiting
    /// for the addons before the song starts.
    pub(super) disable_direct_stream: bool,
    pub(super) accent: Color32,
    /// The still cover of the song playing, as the accent and background were last set
    /// from it (`art_key` says whose it is).
    pub(super) track_art: Option<crate::art::Art>,
    /// First-frame colours by song, kept when a decoder goes away.
    pub(super) clip_art: std::collections::HashMap<String, crate::art::Art>,
    /// The frame just drawn had the playing song's animated cover up.
    pub(super) clip_shown: bool,
    /// The song whose visible clip supplies the accent and background.
    pub(super) clip_leads: Option<String>,
    /// Selected theme preset (see `preset.rs`).
    pub(super) theme_id: String,
    /// Preset whose chrome (glass, corner radius) is installed in the egui style.
    pub(super) chrome_applied: Option<String>,
    /// Light or dark pages (the ytm-rs theme's; see `light_pages`).
    pub(super) appearance: theme::Appearance,
    pub(super) anim_bg: bool,
    pub(super) reactive_bg: bool,
    pub disable_blur: bool,
    /// The play button and volume slider in the accent colour, like the progress line.
    pub(super) accent_controls: bool,
    /// The time left in place of the song's length beside a running time (click the time).
    pub(super) time_left: bool,
    /// Skip the parts of music videos SponsorBlock marks as not music.
    pub(super) sponsorblock: bool,
    /// Play consecutive songs without a pause between them (Settings › Playback).
    pub(super) gapless: bool,
    /// Crossfade between songs, and over how many seconds.
    pub(super) crossfade: bool,
    /// DJ-style handoff: the next song eases in under the last one (see `audio::Ramp`).
    pub(super) automix: bool,
    pub(super) crossfade_secs: u32,
    /// The equalizer: whether it's on, its bands (dB) and whether it keeps clear of clipping.
    pub(super) eq_on: bool,
    pub(super) eq_gains: crate::audio::eq::Gains,
    pub(super) eq_no_clip: bool,
    /// Playback speed: whether it's on (saved, and it puts a button in the player bar),
    /// and the speed (not saved: 1× each launch).
    pub(super) tempo_on: bool,
    pub(super) speed: f32,
    /// Speed changes the tempo only, not the pitch (saved; on unless switched off).
    pub(super) keep_pitch: bool,
    /// The next song starts because this one is ending: crossfade into it.
    pub(super) handoff: bool,
    /// The handoff just begun, for the play that starts the next song to pick up.
    pub(super) pending_mix: Option<MixFrom>,
    /// The song an Automix handoff came from, shown until the next one is louder.
    pub(super) mix_from: Option<MixFrom>,
    /// Last natural finish, for radio continuation and Discord presence.
    pub(super) finished_generation: Option<u64>,
    /// This generation must not advance automatically after its sleep timer fires.
    pub(super) sleep_blocked_generation: Option<u64>,
    /// The sleep timer, when it's set (not saved).
    pub(super) sleep: Option<Sleep>,
    /// SponsorBlock segments for a video, and when one was last skipped.
    pub(super) segments: Option<(String, Vec<crate::sponsorblock::Segment>)>,
    pub(super) segment_skipped: f64,
    /// Background animation clock: advances only while music plays, so pausing
    /// freezes the motion instead of jumping when resumed.
    pub(super) bg_time: f64,
    pub(super) last_frame: f64,
    pub(super) search_rect: Option<egui::Rect>,
    pub(super) search_focused: bool,
    /// Give the search box its focus back (removing a past search takes it away).
    pub(super) search_refocus: bool,
    /// A past search was removed during the current press: the rows below slide up
    /// under the held pointer, and must not go too.
    pub(super) forget_held: bool,
    /// The past search being removed (its token) and when: it folds away first.
    pub(super) forgetting: Option<(String, f64)>,
    /// Smooth scrolling: wheel distance still to be scrolled, or a touchpad coast.
    pub(super) wheel: wheel::Glide,
    // now playing
    pub(super) np_open: bool,
    pub(super) np_anim_visible: bool,
    pub(super) np_tab: NpTab,
    /// Settings › Appearance: the backdrop now playing uses, when it isn't the theme's
    /// own (`None`), without editing a theme.
    pub(super) np_bg: Option<crate::preset::BgMode>,
    /// Settings › Appearance: Now playing's edge volume as the half disc pressed on
    /// the window's border, rather than the bar (the default) the view grew up with.
    pub(super) np_vol_dial: bool,
    /// A queue row being dragged to a new place (see `row_drag`).
    pub(super) row_drag: Option<row_drag::RowDrag>,
    /// Settings › Appearance: the covers Apple Music moves (where it has a clip for the
    /// song or its album) move here too, in Now playing and on artist pages.
    pub(super) animated_covers: bool,
    /// Settings › Appearance › Visual preset: which bundle set the visual settings, so
    /// the dropdown can say so until one of them is changed by hand.
    pub(super) visual: theme::VisualPreset,
    /// Settings › Appearance: no UI transition takes time — panels, hovers and the
    /// now-playing slide land at once, and a record cover doesn't spin.
    pub(super) reduce_motion: bool,
    /// Settings › Appearance: the shadow and glow under the cover in Now playing.
    pub(super) cover_fx: bool,
    /// Settings › Appearance: the theme's blur and glow on the lyrics in Now playing.
    pub(super) lyric_fx: bool,
    /// Settings › Appearance: the light lyrics renderer (Sonora's) — whole words, a
    /// clipped sweep, one eased scroll, no per-letter work. Barebones sets it.
    pub(super) lyric_light: bool,
    /// The active preset's lyrics with the effects off (see `lyric_fx`): kept here so
    /// its address is stable — the karaoke view caches its layout by it.
    pub(super) plain_style: Option<(String, crate::preset::LyricStyle)>,
    /// The keyboard shortcuts, and one being picked in Settings (see `keybinds`).
    pub(super) keybinds: keybinds::State,
    pub(super) queue_open: bool,
    /// The side Up next's width, as its left edge was last dragged to.
    pub(super) queue_w: f32,
    pub(super) fullscreen: bool,
    /// Full screen is the video alone, its controls showing while the pointer moves.
    pub(super) video_full: bool,
    /// The mini player: the window shrunk to a strip.
    pub(super) mini: mini::Mini,
    /// Every source's lyrics for the current song (by video ID).
    pub(super) lyrics: Option<(String, Arc<LyricsSet>)>,
    /// Romanization/translation for one source's lines: (video ID, source key, language, extras).
    pub(super) lyrics_extras: Option<Arc<(String, String, String, crate::translate::Extras)>>,
    /// The lyrics' decoration key with the identity it was hashed at (see `synced`).
    pub(super) decorations_key: Option<(u64, u64)>,
    /// The extras last asked for, so each is requested once.
    pub(super) extras_asked: Option<(String, String, String)>,
    pub(super) show_roman: bool,
    pub(super) show_trans: bool,
    /// Synced lyrics animate at the screen's refresh rate rather than 60 fps.
    pub(super) lyrics_full_rate: bool,
    pub(super) lyric_prefs: lyric_prefs::Prefs,
    pub(super) lyric_view: karaoke::View,
    pub(super) lyric_clock: lyric_prefs::Clock,
    /// Rotation of a "record" cover (radians); advances only while playing.
    pub(super) record_angle: f64,
    // account / misc
    pub(super) logged_in: bool,
    /// The Spotify transfer, running on the network runtime.
    pub(super) transfer: Arc<crate::transfer::Transfer>,
    pub(super) xfer: transfer::Setup,
    /// Recognize song (Shazam): what it's doing or found.
    pub(super) recognize: Arc<crate::recognize::Recognizer>,
    /// It paused our playback to listen; play again once it has.
    pub(super) recognizing: recognize::Recognizing,
    /// Whether the window runs under Wayland, refreshed each frame (it can't be raised
    /// or focused there; the recognize card brings the app back without a frame at hand).
    pub(super) wayland: bool,
    /// Listen together: the room we're in, if any.
    pub(super) jam: jam::Session,
    /// Listen together: the relay to use; empty for the app's own.
    pub(super) jam_server: String,
    /// This device's ids on the relay. They are derived from the data directory the first
    /// time and kept, so a reconnect joins as the same member rather than a stranger.
    pub(super) jam_user: String,
    pub(super) jam_device: String,
    pub(super) signing_in: Arc<AtomicBool>,
    pub(super) toast: Option<(String, f64)>,
    /// What the toast up now can undo.
    pub(super) undo: Option<undo::Undo>,
    // updates
    pub(super) updater: Option<crate::update::Updater>,
    /// What Settings › Storage measures and clears.
    pub(super) storage: crate::cache::Storage,
    /// Updates from the nightly channel rather than stable.
    pub(super) update_nightly: bool,
    /// When the last automatic update check ran (app time, s).
    pub(super) update_checked: Option<f64>,
    pub(super) update_announced: std::collections::HashSet<String>,
    /// The newest .deb version whose "update is out" dialog was shown, so it isn't
    /// re-announced on every check (the sidebar keeps saying so until it's installed).
    pub(super) update_seen: Option<String>,
    /// Release notes dialog (update ready, or "See all notes").
    pub(super) notes_dialog: Option<notes::NotesDialog>,
    /// Version whose "Updated to" card is showing, on the first launch after an update.
    pub(super) whats_new: Option<String>,
    /// The user picked "Restart to update": install on exit, then relaunch.
    pub(super) restart_for_update: bool,
    /// Settings › Network: the saved proxy setting (`proxy::active()` is this run's),
    /// the mode picked on the page, the custom address being typed, its error, and
    /// the last connection test (`Some(None)` while one runs).
    pub(super) proxy_saved: crate::proxy::Setting,
    pub(super) proxy_mode: crate::proxy::Setting,
    pub(super) proxy_url: String,
    pub(super) proxy_error: Option<String>,
    pub(super) proxy_test: Arc<std::sync::Mutex<ProxyTest>>,
    /// Close and start again (the proxy changed).
    pub(super) restart_app: bool,
    /// The media controls' cover as a local file (video id, `file://` path), fetched
    /// through the proxy: Windows would otherwise download the URL itself, directly.
    pub(super) media_cover: Arc<std::sync::Mutex<Option<(String, String)>>>,
    // window
    /// Clicking × hides the window to the tray instead of quitting.
    pub(super) close_to_tray: bool,
    /// Linux, Wayland session: an X11 window from the next start, so the mini player can
    /// stay above other windows.
    pub(super) mini_x11: bool,
    /// Launch at login, read from the OS once at startup and written through
    /// `crate::autostart` (the OS keeps the truth; see `autostart.rs`).
    pub(super) launch_at_login: bool,
    /// Settings › Window: draw with wgpu (Vulkan) from the next start (renderer.rs).
    pub(super) wgpu_renderer: bool,
    /// The app icon (`appicon::ALL` id) shown on the window and in the tray.
    pub(super) app_icon: &'static str,
    /// The tray icon, up from the first frame (ForkChord's tray: Open, transport,
    /// Launch at login, Quit). None when it couldn't be had, or the session is --no-tray.
    pub(super) tray: Option<crate::tray::Tray>,
    /// When the tray icon was last registered (Windows re-registers it now and then).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) tray_registered_at: Option<std::time::Instant>,
    /// After a failed icon registration, don't try again until then (one attempt per
    /// re-register interval, not per frame).
    pub(super) tray_retry_at: Option<std::time::Instant>,
    /// What the tray's Play/Pause label last said, so it only changes with the player.
    /// This session runs without any tray icon (--no-tray): × quits for real.
    pub(super) tray_off: bool,
    /// Why the tray can't work on this system (`tray::Unsupported`), shown under the
    /// setting.
    pub(super) tray_error: Option<String>,
    /// Frames left to keep re-asserting a show (some shells drop the first one).
    pub(super) show_asserts: u8,
    /// When this copy started, so a close that arrives moments later can be told
    /// apart from a user's click on ×.
    pub(super) started_at: std::time::Instant,
    /// Closing for real (Quit from the tray, restart to update): don't hide.
    pub(super) exiting: bool,
    /// Minimized, or hidden in the tray: the window's geometry isn't worth saving.
    pub(super) window_hidden: bool,
    /// Settings › Window: a notification for each new song while the window is in the background.
    pub(super) song_notifications: bool,
    /// Made when first needed.
    pub(super) notifier: Option<crate::notify::Notifier>,
    /// The playback generation last looked at for a notification, and its song.
    pub(super) notified: Option<(u64, String)>,
    /// The window is behind the tray icon (a close with "Close to tray" on).
    pub(super) hidden_to_tray: bool,
    /// eframe's saved window geometry ("window") from the last time it was visible.
    pub(super) good_window: Option<String>,
    /// The sidebar is a narrow icon rail.
    pub(super) sidebar_collapsed: bool,
    /// The sidebar playlists' order (by id), and the ones hidden from it.
    pub(super) playlist_order: Vec<String>,
    pub(super) hidden_playlists: HashSet<String>,
    /// Playlists kept at the top of the sidebar and Library › Playlists, last pinned first.
    pub(super) pinned: Vec<String>,
    /// The collection page whose inline search is open, and what's typed in it.
    pub(super) coll_search: Option<(String, String)>,
    /// What's typed into Settings' own search box, which hides the rows it doesn't
    /// match. Session-only: a new visit starts clean.
    pub(super) settings_search: String,
    /// The category Settings shows, one at a time (a search shows them all).
    pub(super) settings_tab: pages::SettingsTab,
    /// The command palette (Ctrl+K).
    pub(super) palette: palette::Palette,
    pub(super) actions: Vec<Action>,
    pub(super) dialog: Option<Dialog>,
    pub(super) share_pending: Option<String>,
    pub(super) smoke: Option<String>,
    /// The one part of egui's memory that's saved (see `save`).
    pub(super) zoom: f32,
}
/// Longest crossfade offered, in seconds.
pub(super) const CROSSFADE_MAX: u32 = 12;
/// The equalizer's bands as saved: ten comma-separated dB values.
pub(super) fn parse_gains(s: &str) -> Option<crate::audio::eq::Gains> {
    let mut out = [0.0; 10];
    let mut parts = s.split(',');
    for g in &mut out {
        *g = parts.next()?.trim().parse::<f32>().ok().filter(|v| v.is_finite())?.clamp(-crate::audio::eq::MAX_DB, crate::audio::eq::MAX_DB);
    }
    parts.next().is_none().then_some(out)
}
/// The song an Automix handoff came from. Its last stretch is still what you hear
/// while the next one eases in, so the player keeps showing it (with its art and
/// lyrics) until the next song is the louder of the two rather than switching at
/// the first beat of the blend.
pub(super) struct MixFrom {
    pub(super) track: Track,
    /// Its length and the handoff's length, in seconds.
    pub(super) total: f32,
    pub(super) mix: f32,
    /// The audio thread has taken the handoff: the position reads the next song's again.
    pub(super) started: bool,
    /// The player has handed the screen to the next song. The mix keeps running after
    /// that, with this song's tail under it, so the "Mixing" caption stays until its end.
    pub(super) released: bool,
}

#[cfg(test)]
mod tests;
