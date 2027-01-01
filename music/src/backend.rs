//! Network side: a small tokio runtime talking to YouTube Music (`ytmapi`/`ytm`).
//!
//! The UI sends `Req`s and drains `Resp`s once per frame; every response wakes the UI.
//! Playback resolution also lives here: resolve stream → start progressive download →
//! build the decoder on a blocking thread → hand it to the audio engine.


mod actions;
mod helpers;
mod worker;
use helpers::*;
pub use helpers::{MusicSource, art_uri, art_url, compact};






















































use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::Context;
use crossbeam_channel::Sender;
use tokio::runtime::Runtime;

use crate::art::Art;
use crate::audio::{AudioCmd, AudioHandle};
use crate::link::Link;
use crate::lyrics::{self, LyricsSet};
use crate::model::{self, Card, Target, Thumb, Track, sized};
use crate::stream::{self, Shared};
use crate::{hires, innertube, jsc, providers, webmusic, ytdlp, ytm, ytmapi};

pub enum Req {
    /// Home feed, optionally filtered by a mood chip's params.
    Home(Option<String>),
    HomeMore(String),
    MoreQuickPicks(String),
    /// The account's history and its fifty newest likes, to start the local taste
    /// from on a first run (see `crate::listening`).
    SeedTaste,
    /// Home's "Because you like <song>" rows: each seed song's radio, picked. The
    /// taste parts travel along — the picking runs here, the listening lives on
    /// the UI thread.
    BecauseYouLike { seeds: Vec<Track>, taste: crate::recommend::TasteLite },
    /// Home's "More like <artist>" rows: each artist's radio minus the artist,
    /// one song per act. `artists`: (browse id, name), three of the top eight.
    MoreLike { artists: Vec<(String, String)>, taste: crate::recommend::TasteLite },
    /// Home's genre rows: the ones your top artists are filed under — iTunes knows
    /// a genre, YouTube doesn't — and a few you don't play yet. `artists`:
    /// (name, seconds listened) of the top twelve.
    GenreRows { artists: Vec<(String, u64)>, taste: crate::recommend::TasteLite },
    /// This year's and last's releases from the artists you play most, their ids.
    NewFromArtists(Vec<String>),
    /// The hero's discoveries: one unheard song (if there is one) off each seed
    /// song's radio, with what grew it.
    DailyDiscover { seeds: Vec<Track>, taste: crate::recommend::TasteLite },
    /// "All time hits": the charts page's most played.
    AllTimeHits,
    /// "From the community": playlists off the pages of `artists` — (browse id,
    /// name), three of the top ten — that aren't YouTube's own.
    CommunityPlaylists(Vec<(String, String)>),
    /// "Live shows" and "Music videos for you": the video shelves off the pages
    /// of `artists` — (browse id, name), the six most listened.
    ArtistVideos(Vec<(String, String)>),
    Explore(Vec<String>),
    /// A Moods & genres category, by its browse params.
    Mood(String),
    Search(String),
    /// A search of only your library or only your uploads.
    SearchIn { query: String, scope: ytm::Scope },
    /// Suggestions for a query; `round` comes back with them, so stale ones can be dropped.
    Suggest { query: String, round: u64 },
    /// What a pasted link (a `Link::Song` or `Link::Resolve`) stands for.
    Link { link: Link, to: LinkUse },
    /// Remove a past search (its token) from the account's history.
    ForgetSearch(String),
    /// `load` comes back with the album, so an older answer can't replace a newer one.
    Album { id: String, load: u64 },
    Artist(String),
    /// A shelf's Show all: the artist's full discography for that shelf, as YouTube
    /// lists it behind its own More button (browseId and its params). `artist` and
    /// `title` come back with the answer, so a stale one can't fill a newer shelf.
    ArtistShelf { browse_id: String, params: String, artist: String, title: String },
    /// `stream`: send the first page as soon as it's in and the rest as they come,
    /// rather than all of it at the end.
    Playlist { id: String, load: u64, stream: bool },
    Library,
    History,
    /// Songs the account uploaded to YouTube Music.
    Uploads,
    /// The signed-in account's name and photo.
    Account,
    /// The channels the signed-in Google account can act as.
    Channels,
    /// Act as another of them from now on: a brand channel's page id, or `None` for the
    /// account's own channel. `epoch`: the list's, picked from.
    SwitchChannel { page_id: Option<String>, epoch: u64 },
    /// The queue another device left off with (YouTube Music's own cross-device queue).
    ServerQueue,
    /// The signed-in account's current rating of a song.
    SongRating { video_id: String, round: u64 },
    /// Upload audio files to the account's library.
    Upload(Vec<PathBuf>),
    /// Save a song's audio to the downloads folder. `for_video`: the music video it's the
    /// song version of, which then plays it from the file (offline too).
    Download { track: Track, for_video: Option<String> },
    /// Download the songs of an album or playlist (`target`; fetched whole when `tracks`
    /// is `None`) or of a selection (`target` `None`). Songs already downloaded are
    /// skipped. More than `LARGE_DOWNLOAD` to go asks first (`Resp::ConfirmDownload`)
    /// unless `confirmed`.
    DownloadMany { target: Option<Target>, title: String, tracks: Option<Vec<Track>>, confirmed: bool },
    Lyrics(Track),
    /// SponsorBlock's parts of a video to skip.
    Segments { video_id: String },
    /// Romanization and translation for the lyric lines of one source.
    LyricsExtras { video_id: String, source: String, lines: Vec<String>, lang: Option<String>, target: String },
    /// Explicitly trigger Whisper lyrics sync on `api-tool.ariasdev.id` and poll progress.
    SyncLyrics { video_id: String, plain_lyrics: Option<String>, title: String, artist: String, duration_ms: Option<u64>, force: bool },
    /// Process cover art for the background; `key` is echoed back. `None`: the song has
    /// no cover (answered at once, with none).
    Art { key: String, url: Option<String> },
    /// The animated cover of a song, the way ytm-rs finds it: Apple Music's clip for
    /// its release, with the lookup and its answer cached on disk.
    Canvas { track: Track },
    /// Spotify's canvas for the playing song; `key` is what the UI asked for.
    SpotifyCanvas { key: String, title: String, artist: String, duration_ms: Option<u64> },
    /// A handwritten signature for `name` from the service at `endpoint`; `key` is
    /// what the UI asked for.
    ArtistSignature { key: String, endpoint: String, name: String },
    /// Radio seeded from a track (`seed`, its id); appended to the queue. `song_of`: the
    /// track, when it's a music video to play as its song: the song's radio is asked for.
    /// The taste travels along — what the listening has ruled out never lines up around
    /// a song the listener chose, though the choice itself plays whatever it is.
    Radio { seed: String, song_of: Option<Track>, taste: crate::recommend::TasteLite },
    /// The queue topping itself up at its end: the same fetch and cascade as `Radio`,
    /// but picked rather than kept in order — autoplay grows from the taste the way
    /// Home's rows do, and what it serves is noted back into it.
    AutoRadio { seed: String, song_of: Option<Track>, taste: crate::recommend::TasteLite, album: Option<(String, usize)> },
    /// A song's first page of comments (now playing's Comments panel).
    Comments { video_id: String },
    /// The next page of a comments list (more comments, a comment's replies, another
    /// sort), from its `next` continuation token.
    CommentsPage { token: String },
    /// A comment call as the account: `comment/create_comment`, `comment/create_comment_reply`
    /// or `comment/perform_comment_action` (like, unlike). `tag` comes back as the
    /// `CommentsPage` token.
    CommentAction { endpoint: String, body: serde_json::Value, tag: String },
    /// Fetch an album/playlist and play it from the start.
    PlayCollection { target: Target },
    /// `at`: start position (non-zero when resuming last session's song). `report`: tell
    /// YouTube about the play (not when picking up a song already counted). `song_of`:
    /// the track, when it's a music video to play as its song version if one is found.
    /// `song`: the song version already playing for the music video `video_id` (picked up
    /// mid-song): played without a lookup, and the video if it won't. `track`: the song as
    /// the UI lists it, for a hi-res source's search.
    Play { video_id: String, generation: u64, at: std::time::Duration, report: bool, song_of: Option<Track>, song: Option<Track>, track: Option<Track> },
    /// Resolve and download a track ahead of time so skipping to it is instant.
    Prefetch { video_id: String, song_of: Option<Track>, track: Option<Track> },
    /// Open and queue the next track's decoder ahead of the current song's end for gapless playback.
    StageNext { video_id: String, after: u64, generation: u64, song_of: Option<Track>, fallback_duration_ms: u64, track: Option<Track> },
    /// A staged gapless track began playing: promote its buffer to `current` and report the play.
    GaplessStarted { track: Track, generation: u64 },
    /// A video's stream, for showing it: the tallest at most `max_height`.
    VideoStream { video_id: String, max_height: u32 },
    /// A song's music video, for Now playing's Song/Video switch.
    MusicVideo(Track),
    Like { video_id: String, like: bool },
    /// Take away just this like, not the other half's.
    Unlike(String),
    /// Several likes (or unlikes) one after another, for a selection.
    LikeMany { video_ids: Vec<String>, like: bool },
    CreatePlaylist { title: String, video_ids: Vec<String> },
    EditPlaylist { id: String, title: String, description: String, privacy: Option<String> },
    AddToPlaylist { playlist_id: String, tracks: Vec<Track>, duplicates: ytm::Duplicates },
    /// `(videoId, setVideoId)` entries to take out of the playlist.
    RemoveFromPlaylist { playlist_id: String, items: Vec<(String, String)> },
    DeletePlaylist(String),
    /// A playlist's collaboration settings and invite link.
    Collaboration(String),
    SetCollaboration { info: ytm::Collaboration, change: ytm::CollabChange },
    SaveCollection { id: String, save: bool },
    /// Save one of your playlist's sort orders to it ([`PlaylistSort::actions`]).
    SortPlaylist { id: String, actions: serde_json::Value },
    Subscribe { channel_id: String, on: bool },
    SetCookie(String),
    Logout,
}
impl Req {
    fn name(&self) -> &'static str {
        match self {
            Req::Home(_) | Req::HomeMore(_) => "Loading home",
            Req::MoreQuickPicks(_) => "Loading more picks",
            Req::SeedTaste => "Loading your taste",
            Req::BecauseYouLike { .. } => "Growing your song rows",
            Req::MoreLike { .. } => "Growing your artist rows",
            Req::GenreRows { .. } => "Growing your genre rows",
            Req::NewFromArtists(_) => "Loading new releases",
            Req::DailyDiscover { .. } => "Growing the hero's picks",
            Req::AllTimeHits => "Loading all-time hits",
            Req::CommunityPlaylists(_) => "Finding community playlists",
            Req::ArtistVideos(_) => "Finding live shows and videos",
            Req::Explore(_) => "Loading new",
            Req::Mood(_) => "Loading the category",
            Req::Search(_) | Req::SearchIn { .. } => "Search",
            Req::Suggest { .. } => "Suggest",
            Req::ForgetSearch(_) => "Removing the search",
            Req::Album { .. } => "Loading album",
            Req::Artist(_) => "Loading artist",
            Req::ArtistShelf { .. } => "Loading the artist's releases",
            Req::Playlist { .. } => "Loading playlist",
            Req::Library => "Loading library",
            Req::History => "Loading history",
            Req::Uploads => "Loading uploads",
            Req::Account => "Account",
            Req::Channels => "Channels",
            Req::SwitchChannel { .. } => "Switching channel",
            Req::ServerQueue => "Queue from other devices",
            Req::SongRating { .. } => "Song rating",
            Req::Upload(_) => "Upload",
            Req::Download { .. } | Req::DownloadMany { .. } => "Download",
            Req::Lyrics(_) => "Lyrics",
            Req::Segments { .. } => "SponsorBlock",
            Req::LyricsExtras { .. } => "Translation",
            Req::SyncLyrics { .. } => "Sync lyrics",
            Req::Art { .. } => "Art",
            Req::Canvas { .. } => "Animated cover",
            Req::SpotifyCanvas { .. } => "Spotify canvas",
            Req::ArtistSignature { .. } => "Artist signature",
            Req::Radio { .. } | Req::AutoRadio { .. } => "Loading radio",
            Req::Comments { .. } | Req::CommentsPage { .. } | Req::CommentAction { .. } => "Comments",
            Req::Link { .. } => "Open link",
            Req::PlayCollection { .. } => "Playback",
            Req::Play { .. } => "Playback",
            Req::Prefetch { .. } | Req::StageNext { .. } | Req::GaplessStarted { .. } => "Prefetch",
            Req::VideoStream { .. } | Req::MusicVideo(_) => "Video",
            Req::Like { .. } | Req::LikeMany { .. } | Req::Unlike(_) => "Like",
            Req::CreatePlaylist { .. } => "Create playlist",
            Req::EditPlaylist { .. } => "Edit playlist",
            Req::AddToPlaylist { .. } => "Add to playlist",
            Req::RemoveFromPlaylist { .. } => "Remove from playlist",
            Req::DeletePlaylist(_) => "Delete playlist",
            Req::Collaboration(_) => "Loading collaboration",
            Req::SetCollaboration { .. } => "Collaboration",
            Req::SaveCollection { .. } => "Save to library",
            Req::SortPlaylist { .. } => "Sort playlist",
            Req::Subscribe { .. } => "Subscribe",
            Req::SetCookie(_) => "Sign in",
            Req::Logout => "Sign out",
        }
    }
    /// Background requests fail quietly (logged, no toast).
    fn quiet(&self) -> bool {
        matches!(self, Req::Suggest { .. } | Req::Account | Req::Channels | Req::ServerQueue | Req::SongRating { .. } | Req::Art { .. } | Req::Canvas { .. } | Req::SpotifyCanvas { .. } | Req::ArtistSignature { .. } | Req::Prefetch { .. } | Req::StageNext { .. } | Req::GaplessStarted { .. } | Req::HomeMore(_) | Req::SeedTaste | Req::BecauseYouLike { .. } | Req::MoreLike { .. } | Req::GenreRows { .. } | Req::NewFromArtists(_) | Req::DailyDiscover { .. } | Req::AllTimeHits | Req::CommunityPlaylists(_) | Req::ArtistVideos(_) | Req::MusicVideo(_) | Req::AutoRadio { .. } | Req::Lyrics(_) | Req::Segments { .. } | Req::LyricsExtras { .. } | Req::Comments { .. } | Req::CommentsPage { .. } | Req::CommentAction { .. })
    }
}
/// What a link is looked up for.
#[derive(Clone, Copy, PartialEq)]
pub enum LinkUse {
    Open,
    /// Its song goes to the queue's end.
    Queue,
    /// Its song shows under the search box.
    Preview,
}
/// What a link turned out to be.
pub enum LinkTo {
    Page(Target),
    Song(Track),
    /// The song at this place in the album or playlist the link names.
    InList(Target, Vec<Track>, usize),
}
pub struct Explore {
    pub new_albums: Vec<Card>,
    pub charts: Vec<Card>,
    pub top: Vec<Track>,
    /// Moods & genres: the categories it opens.
    pub moods: Vec<ytm::MoodGroup>,
}
pub struct SearchResults {
    pub query: String,
    /// All of YouTube Music, or just your library or your uploads.
    pub scope: ytm::Scope,
    pub tracks: Vec<Track>,
    /// Videos, including uploads that have no song version (remixes, live sets).
    pub videos: Vec<Track>,
    pub albums: Vec<Card>,
    pub artists: Vec<Card>,
    pub playlists: Vec<Card>,
    /// Playlists made by YouTube Music's listeners.
    pub community: Vec<Card>,
    /// Podcast shows and episodes, when podcasts are shown.
    pub podcasts: Vec<Card>,
    pub episodes: Vec<Track>,
}
/// An album or playlist page.
pub struct Collection {
    pub id: String,
    pub is_album: bool,
    /// Album's playlist ID for saving it to the account library.
    pub save_id: Option<String>,
    pub title: String,
    pub subtitle: String,
    /// Album artists / playlist owner named in the subtitle, clickable.
    pub artists: Vec<model::Link>,
    pub description: Option<String>,
    pub thumbs: Vec<Thumb>,
    pub tracks: Vec<Track>,
    /// Each track's playlist entry id (`setVideoId`), for removing it; empty for albums.
    pub set_ids: Vec<Option<String>>,
    /// How many songs the playlist's header counts (unplayable ones too, so it can be more
    /// than `tracks`); kept in step with removals and unlikes made here.
    pub count: Option<u64>,
    /// The account's own playlist (editable), not one saved from someone else.
    pub owned: bool,
    /// Your own playlist's sort orders, from YouTube Music's menu. Empty for anything else.
    pub sorts: Vec<PlaylistSort>,
}
/// One of YouTube Music's orders for your own playlist. Picking one saves it to the
/// playlist, as YouTube Music does, so it loads in that order everywhere. Manual ordering
/// brings the custom order back as it was.
pub struct PlaylistSort {
    pub name: String,
    /// The order it loads in now.
    pub on: bool,
    /// The custom order, the one songs can be dragged around in.
    pub manual: bool,
    /// What picking it sends to `browse/edit_playlist`.
    pub actions: serde_json::Value,
}
impl Collection {
    /// A podcast show: its page lists episodes.
    pub fn is_show(&self) -> bool {
        ytm::list_id(&self.id) != self.id
    }
    /// "songs", or what this lists instead.
    pub fn things(&self) -> &'static str {
        if self.is_show() { "episodes" } else { "songs" }
    }
    /// The subtitle, with the song count for a playlist.
    pub fn byline(&self) -> String {
        let things = self.things();
        match self.count {
            Some(n) if self.subtitle.is_empty() => format!("{n} {things}"),
            Some(n) => format!("{} • {n} {things}", self.subtitle),
            None => self.subtitle.clone(),
        }
    }
    /// Take rows out (sorted indices), and out of the count.
    pub fn remove_rows(&mut self, rows: &[usize]) {
        for &i in rows.iter().rev() {
            if i < self.tracks.len() {
                self.tracks.remove(i);
                if i < self.set_ids.len() {
                    self.set_ids.remove(i);
                }
                self.count = self.count.map(|n| n.saturating_sub(1));
            }
        }
    }
}
pub struct ArtistPage {
    pub id: String,
    pub name: String,
    pub banner: Vec<Thumb>,
    /// The channel's own square picture (the microformat's), for the About card.
    pub avatar: Vec<Thumb>,
    pub subscribers: Option<u64>,
    /// The account subscribes to it (false signed out).
    pub subscribed: bool,
    /// What subscribing takes; it isn't always the page's id.
    pub channel_id: Option<String>,
    /// When it was asked for: a subscribe change answered since outranks `subscribed`.
    pub asked: std::time::Instant,
    pub description: Option<String>,
    pub top: Vec<Track>,
    /// "Top songs" playlist behind the shelf's Show all button.
    pub top_playlist: Option<String>,
    pub albums: Vec<Card>,
    /// Their songs in your library ("From your library"); signed in only.
    pub library: Vec<Card>,
    /// The "Singles & EPs" shelf, kept apart from the albums since BitChord's
    /// artist page gives each its own Show all.
    pub singles: Vec<Card>,
    pub playlists: Vec<Card>,
    pub similar: Vec<Card>,
    /// The videos and live performances shelves' cards (music videos and other
    /// uploads), for Home's "Live shows" and "Music videos for you" rows.
    pub videos: Vec<Card>,
    /// Where a shelf's Show all goes: YouTube's own discography browse for that
    /// shelf (browseId with its params), which lists everything the artist has.
    pub albums_more: Option<ShelfLink>,
    pub singles_more: Option<ShelfLink>,
}
/// A shelf's More button, as its navigation endpoint carries it.
#[derive(Clone, Debug, PartialEq)]
pub struct ShelfLink {
    pub browse_id: String,
    pub params: String,
}
pub struct Library {
    pub playlists: Vec<Card>,
    pub albums: Vec<Card>,
    /// Saved podcast shows, when podcasts are shown.
    pub podcasts: Vec<Card>,
    /// Subscribed artists.
    pub artists: Vec<Card>,
    /// That part didn't load (YouTube Music refused it, say): the one shown stays.
    pub playlists_failed: bool,
    pub albums_failed: bool,
    pub artists_failed: bool,
}
/// The signed-in account's channels.
pub struct Channels {
    pub list: Vec<ytm::Channel>,
    /// The page id of the one requests go as (`None`: the account's own).
    pub current: Option<String>,
    /// [`ytmapi::Api::epoch`] when listed: a switch picked from here applies only then.
    pub epoch: u64,
}
pub enum Resp {
    ForListening(Option<String>, Box<Resp>),
    Home(ytm::HomePage),
    HomeMore(ytm::HomePage),
    QuickPicksMore { seed: String, tracks: Vec<Track> },
    Explore(Explore),
    Mood(ytm::MoodPage),
    Search(SearchResults),
    /// A search of your library or your uploads (`SearchResults::scope`).
    SearchIn(SearchResults),
    /// `None`: this video can't be shown; the picture stays.
    VideoStream { video_id: String, max_height: u32, stream: Option<innertube::VideoStream> },
    Suggest { query: String, round: u64, terms: Vec<ytm::Suggestion>, hits: Vec<Card> },
    /// An album or playlist; `more`: the rest of its songs follow in `CollectionMore`.
    Collection { load: u64, c: Collection, more: bool },
    /// The next page of a playlist sent as `Collection` with the same `load`.
    CollectionMore { id: String, load: u64, tracks: Vec<Track>, set_ids: Vec<Option<String>>, more: bool },
    Artist(ArtistPage),
    /// What a `Req::ArtistShelf` brought back: the shelf's cards, all of them.
    ArtistShelf { artist: String, title: String, cards: Vec<Card> },
    Library(Library),
    History(Vec<Track>),
    /// The account's history and newest likes, to seed the local taste from.
    SeedTaste { history: Vec<Track>, liked: Vec<Track> },
    /// Rows for Home, grown from the listening (see `crate::recommend`); a failed
    /// fetch answers with nothing, and the rows already on screen stay.
    RecoRows(Vec<crate::recommend::Row>),
    /// "New from your artists": this year's and last's releases, at least three
    /// of them (fewer answered nothing, and the row stays off).
    NewFromArtists(Vec<Card>),
    /// The hero's discoveries, and what each grew from; a failure answers with
    /// nothing, keeping what's already showing.
    DailyDiscover(Vec<(Track, Track)>),
    /// "All time hits" as song cards, and the community playlists and the live/
    /// music-video rows; failures keep what's already on screen.
    AllTimeHits(Vec<Card>),
    CommunityPlaylists(Vec<Card>),
    ArtistVideos { live: Vec<Card>, videos: Vec<Card> },
    Uploads(Vec<Track>),
    Account { name: Option<String>, photo: Option<String> },
    Channels(Channels),
    /// A `Req::SwitchChannel` is done (requests go as `epoch` now), or `error` says why it isn't.
    SwitchedChannel { page_id: Option<String>, epoch: u64, error: Option<String> },
    ServerQueue(ytm::ServerQueue),
    /// Upload finished: how many files went up, and which failed.
    Uploaded { done: usize, failed: Vec<String> },
    Downloaded { title: String, path: PathBuf },
    /// Every album, playlist or selection being downloaded, after one of them moved on.
    /// A finished one (`DownloadRun::finished`) is listed this once.
    Downloads(Vec<DownloadRun>),
    /// More than `LARGE_DOWNLOAD` songs (`count`) aren't downloaded yet: asked before
    /// sending the same `Req::DownloadMany` again, `confirmed`.
    ConfirmDownload { target: Option<Target>, title: String, tracks: Vec<Track>, count: usize },
    /// Every source's lyrics for a song (empty when nobody has them).
    Lyrics { video_id: String, lyrics: std::sync::Arc<LyricsSet> },
    Segments { video_id: String, segments: Vec<crate::sponsorblock::Segment> },
    /// Romanization/translation for one source's lines, arriving after them.
    LyricsExtras { video_id: String, source: String, target: String, extras: crate::translate::Extras },
    /// Live progress/completion/error for a Whisper lyrics-sync job on `api-tool.ariasdev.id`.
    LyricsSyncProgress { video_id: String, progress: u8, stage: String, lyrics: Option<crate::lyrics::Lyrics>, error: Option<String> },
    /// `None`: there's no cover to take colours from (the song has none, or it couldn't
    /// be fetched).
    Art { key: String, art: Option<Art> },
    /// The animated cover found for a song (`None`: Apple has none); the UI hands the
    /// song to Spotify's canvas then.
    CanvasUrl { id: String, url: Option<String> },
    /// Spotify's canvas for the playing song; `key` is what the UI asked it for.
    SpotifyCanvas { key: String, url: Option<String> },
    /// A signature for an artist, already whitened for the header.
    ArtistSignature { key: String, signature: Option<crate::artist_signature::Signature> },
    Radio { seed: String, tracks: Vec<Track>, autoplay: bool },
    /// A comments response (`Req::Comments`, `CommentsPage` or `CommentAction`) by its tag;
    /// `None`: it failed.
    CommentsPage { token: String, page: Option<serde_json::Value> },
    /// What a pasted link stood for, or why it can't be opened.
    Link { link: Link, to: LinkUse, found: Result<LinkTo, String> },
    /// What was asked to play (a `Req::PlayCollection`), its name, and its songs.
    PlayQueue { target: Target, title: String, tracks: Vec<Track> },
    Liked { video_id: String, like: bool },
    SongRating { video_id: String, round: u64, rating: Result<Option<ytm::SongRating>, ()> },
    /// A run of likes or unlikes: `done` of `total` tried.
    LikeProgress { done: usize, total: usize, like: bool },
    /// The songs YouTube Music took, and the ones it refused.
    LikedMany { video_ids: Vec<String>, failed: Vec<String>, like: bool },
    /// The song `song`'s music video (`None`: it has none, or none was sure).
    MusicVideo { song: String, video: Option<ytm::MusicVideo> },
    /// A subscribe or unsubscribe went through (`ok`), or didn't.
    Subscribed { channel_id: String, on: bool, ok: bool },
    PlaylistCreated { id: String, songs: usize },
    PlaylistChanged { id: String, message: &'static str },
    /// None of `tracks` went in: some are in the playlist already ([`ytm::Duplicates::Ask`]).
    AlreadyInPlaylist { id: String, tracks: Vec<Track> },
    /// A playlist wasn't deleted, though it's left the library here already.
    DeleteFailed { error: String },
    Collaboration(ytm::Collaboration),
    /// Playback for `generation` failed before reaching the audio engine.
    PlayError { generation: u64, msg: String, offer_backup_at: Option<std::time::Duration> },
    /// What `generation` is playing from a hi-res source (codec, rate, depth, size).
    AudioInfo { generation: u64, info: crate::hires::Info },
    /// Whether `generation` is actively attempting to upgrade quality from hi-res addons.
    UpgradingQuality { generation: u64, active: bool },
    /// What `generation`'s decoder is being fed, whatever the source (stats for nerds).
    StreamStats { generation: u64, stats: stream::Stats },
    /// Play `generation` is the song version of the music video that was asked for
    /// (`None`: that song wouldn't start, and the music video plays after all).
    PlayingAs { generation: u64, listed: String, song: Option<Track> },
    LoggedIn(bool),
    /// A past search left the account's history; the list already shows it gone.
    SearchForgotten,
    Error(String),
}
impl Resp {
    /// An answer that belongs to the signed-in account and channel it was asked as.
    fn is_account_scoped(&self) -> bool {
        matches!(
            self,
            Resp::Home(_)
                | Resp::HomeMore(_)
                | Resp::QuickPicksMore { .. }
                | Resp::Suggest { .. }
                | Resp::Library(_)
                | Resp::History(_)
                | Resp::SeedTaste { .. }
                | Resp::RecoRows(_)
                | Resp::NewFromArtists(_)
                | Resp::DailyDiscover(_)
                | Resp::AllTimeHits(_)
                | Resp::CommunityPlaylists(_)
                | Resp::ArtistVideos { .. }
                | Resp::Uploads(_)
                | Resp::Account { .. }
                | Resp::Channels(_)
                | Resp::ServerQueue(_)
                | Resp::SearchIn(_)
                | Resp::Liked { .. }
                | Resp::SongRating { .. }
                | Resp::LikeProgress { .. }
                | Resp::LikedMany { .. }
                | Resp::AlreadyInPlaylist { .. }
                | Resp::Artist(_)
                | Resp::Link { .. }
                | Resp::Subscribed { .. }
        )
    }
    /// An album or playlist load that ends without more songs: also sent when it fails,
    /// so the page stops waiting for it.
    fn ended(id: String, load: u64) -> Self {
        Resp::CollectionMore { id, load, tracks: Vec::new(), set_ids: Vec::new(), more: false }
    }
}
/// Likes and unlikes go one after another, this far apart. YouTube Music answers faster
/// ones as taken and then drops many: on a test account 9 of 20 unlikes sent back to back
/// stayed liked, against 1 of 20 sent 400 ms apart; on a limited account 576 of 1,296
/// likes sent back to back were dropped, and liking those again took as long as pacing.
pub const LIKE_GAP: std::time::Duration = std::time::Duration::from_millis(400);
/// One run of many likes at a time (a selection here, or a Spotify transfer): run side by
/// side, one undoes the other (a transfer skips songs as liked that an unlike run then
/// takes out).
pub static LIKES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// How long one like or unlike may take. Taken ones answer in about a quarter second;
/// ones YouTube Music refuses while it limits the account are held 8–9 s before the 403
/// (two of ten unlikes cost 17 of 27 s; in a transfer one like in six or so hangs).
/// Sending it again is harmless (liking a liked song changes nothing) and usually goes
/// straight through.
pub const LIKE_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);
/// Like or unlike one song; whether YouTube Music took it. Refusals are retried by the
/// API (after its shared pause while the account is limited); one that hangs or fails is
/// sent again, up to three times in all.
pub(super) async fn like_one(api: &ytmapi::Api, id: &str, like: bool) -> bool {
    for tries in 0..3 {
        match tokio::time::timeout(LIKE_WAIT, ytm::set_like(api, id, like)).await {
            Ok(Ok(())) => return true,
            Ok(Err(e)) => log::debug!("like={like} {id}: {e:#}"),
            // Not refused yet: again right away.
            Err(_) => {
                log::debug!("like={like} {id}: no answer in {LIKE_WAIT:?}; sending it again");
                continue;
            }
        }
        if tries < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    }
    false
}
/// Like or unlike a selection, one at a time (paced, see `LIKE_GAP`), then check
/// Liked Music and try again what didn't take. `progress(taken, tried)` after each song.
/// Returns the ones taken and the ones refused; unlikes still listed once checking stops
/// getting anywhere count as refused, likes don't (songs that can't be played are liked but not listed).
/// One run at a time, transfers included (`LIKES`); `progress(None, 0)` while waiting its turn.
pub async fn like_many(api: &ytmapi::Api, ids: Vec<String>, like: bool, mut progress: impl FnMut(Option<&str>, usize)) -> (Vec<String>, Vec<String>) {
    let epoch = api.epoch();
    let _turn = match LIKES.try_lock() {
        Ok(turn) => turn,
        Err(_) => {
            progress(None, 0);
            LIKES.lock().await
        }
    };
    // A channel switch went first: these were picked in the other channel's lists.
    if api.epoch() != epoch {
        log::info!("likes: {} not sent, the account or channel changed while they waited", ids.len());
        return (Vec::new(), ids);
    }
    let total = ids.len();
    let mut failed = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let taken = like_one(api, id, like).await;
        if !taken {
            failed.push(id.clone());
        }
        progress(taken.then_some(id.as_str()), i + 1);
        tokio::time::sleep(LIKE_GAP).await;
    }
    // Check and try again while it gets anywhere: a throttled account takes a few rounds.
    let (mut before, mut stuck) = (usize::MAX, 0);
    for round in 0..10 {
        if total < 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let listed: std::collections::HashSet<String> = match ytm::playlist(api, "LM", true, None).await {
            Ok(lm) => lm.tracks.into_iter().map(|t| t.id).collect(),
            Err(e) => {
                log::warn!("checking likes: {e:#}");
                break;
            }
        };
        let left: Vec<String> = ids.iter().filter(|id| listed.contains(*id) != like && !failed.contains(*id)).cloned().collect();
        log::debug!("like={like} check {round}: Liked Music lists {}, {} of {total} not taken yet", listed.len(), left.len());
        if left.is_empty() {
            break;
        }
        stuck = if left.len() < before { 0 } else { stuck + 1 };
        before = left.len();
        if stuck == 2 || round == 9 {
            if !like {
                failed.extend(left);
            }
            break;
        }
        // The second go is paced either way.
        for id in &left {
            like_one(api, id, like).await;
            tokio::time::sleep(LIKE_GAP).await;
        }
    }
    let done: Vec<String> = ids.into_iter().filter(|id| !failed.contains(id)).collect();
    (done, failed)
}
/// Songs of an album or playlist downloaded at once (each over `stream::WORKERS`
/// connections, behind the playing song).
pub(super) const DOWNLOADS_AT_ONCE: usize = 2;
/// More songs than this to download in one go are asked about first.
pub const LARGE_DOWNLOAD: usize = 100;
/// An album, playlist or selection being downloaded.
#[derive(Clone, Debug, Default)]
pub struct DownloadRun {
    /// The album's or playlist's id, or `selection-N` for a selection.
    pub key: String,
    /// Empty for a selection.
    pub title: String,
    /// All its songs (those downloaded already count as done from the start), and how many are through.
    pub total: usize,
    pub done: usize,
    pub saved: usize,
    /// Already downloaded (or already on the way for another run).
    pub skipped: usize,
    /// Titles of the songs that couldn't be downloaded.
    pub failed: Vec<String>,
    /// Their ids, in the same order: queued again, the run tries them again.
    pub failed_ids: Vec<String>,
    pub cancelled: bool,
}
impl DownloadRun {
    pub fn finished(&self) -> bool {
        self.done >= self.total
    }
}
/// Songs waiting to download, one queue for every run, worked through by up to
/// `DOWNLOADS_AT_ONCE` tasks.
#[derive(Default)]
pub(super) struct DownloadQueue {
    pub(super) waiting: std::collections::VecDeque<Track>,
    /// Each song waiting or downloading, with the keys of the runs that want it: it
    /// downloads once, for all of them.
    pub(super) wanted: std::collections::HashMap<String, Vec<String>>,
    /// Unfinished runs.
    pub(super) runs: Vec<DownloadRun>,
    pub(super) workers: usize,
    /// Songs being saved now, by any download.
    pub(super) saving: std::collections::HashSet<String>,
    /// Selections queued this session, for their keys.
    pub(super) selections: usize,
}
impl DownloadQueue {
    /// Every run as it stands; a finished one is listed this once.
    fn snapshot(&mut self) -> Resp {
        let runs = self.runs.clone();
        self.runs.retain(|r| !r.finished());
        Resp::Downloads(runs)
    }
    /// Queue the songs `todo` of a list of `listed` songs (the others are downloaded
    /// already) for the run `key`, or a new selection's. One on its way for another run
    /// already downloads for this one too; one on its way for this run isn't queued
    /// twice. Queued again, a run takes on just the songs it didn't have, and tries again
    /// the ones that failed (they're its songs already: not counted twice). Returns the
    /// run's key and how many songs were queued for it.
    fn add(&mut self, key: Option<String>, title: String, listed: usize, todo: Vec<Track>) -> (String, usize) {
        let skipped = listed.saturating_sub(todo.len());
        let key = key.unwrap_or_else(|| {
            self.selections += 1;
            format!("selection-{}", self.selections)
        });
        let at = self.runs.iter().position(|r| r.key == key);
        let (mut queued, mut added) = (0, 0);
        for t in todo {
            match self.wanted.get_mut(&t.id) {
                Some(keys) if keys.contains(&key) => continue,
                Some(keys) => keys.push(key.clone()),
                None => {
                    self.wanted.insert(t.id.clone(), vec![key.clone()]);
                    self.waiting.push_back(t.clone());
                }
            }
            queued += 1;
            let run = at.map(|i| &mut self.runs[i]);
            match run.and_then(|r| Some((r.failed_ids.iter().position(|id| *id == t.id)?, r))) {
                Some((n, run)) => {
                    run.failed_ids.remove(n);
                    run.failed.remove(n);
                    run.done -= 1;
                }
                None => added += 1,
            }
        }
        // The ones on disk already count as done, so the progress (and the cover's veil)
        // starts from how much of the list is there.
        match at.map(|i| &mut self.runs[i]) {
            Some(run) => {
                run.total += added;
                run.cancelled = false;
            }
            None => self.runs.push(DownloadRun { key: key.clone(), title, total: added + skipped, done: skipped, skipped, ..Default::default() }),
        }
        (key, queued)
    }
    /// The next song to download, or none: then the worker asking stops.
    fn next(&mut self) -> Option<Track> {
        let next = self.waiting.pop_front();
        if next.is_none() {
            self.workers -= 1;
        }
        next
    }
    /// How many more workers to start for the songs waiting.
    fn more_workers(&mut self) -> usize {
        let start = DOWNLOADS_AT_ONCE.min(self.workers + self.waiting.len()).saturating_sub(self.workers);
        self.workers += start;
        start
    }
    /// A song is through, for every run that wanted it: `saved`, there already
    /// (`Ok(false)`), or failed.
    fn finish<E>(&mut self, t: &Track, result: &Result<bool, E>) {
        for key in self.wanted.remove(&t.id).unwrap_or_default() {
            let Some(run) = self.runs.iter_mut().find(|r| r.key == key) else { continue };
            run.done += 1;
            match result {
                Ok(true) => run.saved += 1,
                Ok(false) => run.skipped += 1,
                Err(_) => {
                    run.failed.push(t.title.clone());
                    run.failed_ids.push(t.id.clone());
                }
            }
        }
    }
    /// Stop the run `key`: its waiting songs are dropped (unless another run wants them
    /// too); the ones downloading now finish. False when there's no such run.
    fn cancel(&mut self, key: &str) -> bool {
        let mut dropped = 0;
        let DownloadQueue { waiting, wanted, .. } = self;
        waiting.retain(|t| {
            let Some(keys) = wanted.get_mut(&t.id) else { return true };
            let before = keys.len();
            keys.retain(|k| k != key);
            dropped += before - keys.len();
            let keep = !keys.is_empty();
            if !keep {
                wanted.remove(&t.id);
            }
            keep
        });
        let Some(run) = self.runs.iter_mut().find(|r| r.key == key) else { return false };
        run.total -= dropped;
        run.cancelled = true;
        true
    }
}
/// A song claimed for saving (`DownloadQueue::saving`), let go when dropped.
pub(super) struct Saving(Arc<std::sync::Mutex<DownloadQueue>>, String);
impl Drop for Saving {
    fn drop(&mut self) {
        self.0.lock().unwrap().saving.remove(&self.1);
    }
}
/// The song's file if it's downloaded already (and then, given `for_video`, that music
/// video plays it too): disk work, off the async workers.
pub(super) async fn reuse_download(song_id: &str, for_video: Option<String>) -> Option<PathBuf> {
    let id = song_id.to_owned();
    tokio::task::spawn_blocking(move || crate::downloads::reuse(&id, for_video.as_deref())).await.ok().flatten()
}
/// Downloaded already: the song, or a music video's song version.
pub fn is_downloaded(t: &Track) -> bool {
    crate::downloads::path(&t.id).is_some() || (t.music_video && crate::downloads::song_for(&t.id).is_some())
}
/// A video id and its stream buffer.
pub(super) type StreamSlot = Arc<std::sync::Mutex<Option<(String, Arc<Shared>)>>>;
pub(super) struct StagedTrack {
    pub(super) generation: u64,
    pub(super) video_id: String,
    pub(super) shared: Arc<Shared>,
    // Keep the download and its head window alive even if audio drops its queued decoder.
    pub(super) reader: stream::StreamReader,
    pub(super) backup_revision: u64,
}
impl StagedTrack {
    fn new(generation: u64, video_id: String, shared: Arc<Shared>, backup_revision: u64) -> Self {
        let reader = stream::StreamReader::new(shared.clone());
        Self { generation, video_id, shared, reader, backup_revision }
    }
}
pub(super) type StagedSlot = Arc<std::sync::Mutex<Option<StagedTrack>>>;
pub(super) type SongCell = Arc<tokio::sync::OnceCell<Option<Track>>>;
/// A music video's stream opened while its song was looked up. Left unused, it stops.
pub(super) struct EarlyVideo(Option<tokio::task::JoinHandle<anyhow::Result<Opened>>>);
pub(super) type DeferredAddons = Option<(Vec<Arc<hires::Client>>, Track)>;
pub(super) type Opened = (Arc<Shared>, DeferredAddons);
pub(super) type PrefetchSlot = Arc<std::sync::Mutex<Option<(String, Opened)>>>;
impl Drop for EarlyVideo {
    fn drop(&mut self) {
        if let Some(open) = self.0.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move {
                if let Ok(Ok((s, _))) = open.await {
                    s.cancel();
                }
            });
        }
    }
}
/// How long a play waits for a music video's song version before playing the video.
pub(super) const PLAY_SONG_WAIT: std::time::Duration = std::time::Duration::from_millis(2500);
/// A lookup still going after this starts the music video's own stream alongside, so
/// it's ready to play when no song turns up.
pub(super) const EARLY_VIDEO_AFTER: std::time::Duration = std::time::Duration::from_millis(200);
/// A prefetch has until the song before it ends.
pub(super) const PREFETCH_SONG_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
/// How deep one radio fetch goes; the queue's own pick keeps pace with it.
pub(super) const RADIO_FETCH: usize = 50;
/// Fewer usable songs than this from a source, and the next one is asked (Mochy's
/// rows drop under four; a shorter queue than that barely tops anything up).
pub(super) const RADIO_MIN: usize = 4;
/// How long playback waits for the hi-res sources before falling back to YouTube. Every
/// source is asked at once and a miss is quick (the addon answers its search fast); this
/// bounds the ones that are slow, not the ones that don't have the track. It matches the
/// Android app's five-second play budget: past that the listener is better on YouTube
/// with an upgrade in the background than waiting on a cold addon resolve.
pub(super) const HIRES_WAIT: std::time::Duration = std::time::Duration::from_secs(8);
/// The background upgrade runs with sound already playing, so it can afford the slower
/// window a cold addon resolve needs; nothing waits on this but the swap itself.
pub(super) const UPGRADE_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
/// The addon upgrade's own window, past the provider one: a manifest rendition is
/// fetched whole on this pass, and a self-hosted addon paces that download for
/// its origin's sake (three lanes, not six — see `dash`), so the window has to
/// cover a ~35 MB rendition walked at that pace, not just a cold resolve.
pub(super) const UPGRADE_ADDON_WAIT: std::time::Duration = std::time::Duration::from_secs(45);
#[derive(Clone)]
pub struct Backend {
    pub(super) rt: Arc<Runtime>,
    pub(super) api: Arc<ytmapi::Api>,
    pub(super) tx: Sender<Resp>,
    pub(super) audio: AudioHandle,
    pub(super) wake: Arc<dyn Fn() + Send + Sync>,
    pub(super) data_dir: PathBuf,
    pub(super) lyrics: Arc<lyrics::Client>,
    pub(super) translate: Arc<crate::translate::Client>,
    /// The upcoming track, resolved and downloading ahead of time.
    pub(super) prefetched: PrefetchSlot,
    /// A track staged into the audio engine for gapless handoff.
    pub(super) staged: StagedSlot,
    /// The stream most recently started, kept so a replay of a fully downloaded song
    /// (repeat one, restart) doesn't download it again.
    pub(super) current: StreamSlot,
    pub(super) jsc: Arc<jsc::Solver>,
    /// Whether the signed-in account has Premium; checked once per sign-in. A failed
    /// check is retried no sooner than `PREMIUM_RETRY` later.
    pub(super) premium: Arc<tokio::sync::Mutex<Result<bool, Option<std::time::Instant>>>>,
    /// High quality: with Premium, every song goes through the signed-in web player
    /// for its 256 kbps stream instead of the anonymous 128 kbps one.
    pub(super) hq: Arc<std::sync::atomic::AtomicBool>,
    /// The backup stream is on: a bot-check refusal offers Safari's HLS (Settings › Network).
    pub(super) backup_stream: Arc<std::sync::atomic::AtomicBool>,
    pub(super) backup_stream_revision: Arc<std::sync::atomic::AtomicU64>,
    /// Explicit songs are hidden: a music video's song version has to be clean.
    pub(super) clean: Arc<std::sync::atomic::AtomicBool>,
    /// The visionOS player's file URLs were refused past 1 MiB this session (YouTube
    /// wants a PO token for them on this network): songs play from its HLS segments.
    pub(super) visionos_hls: Arc<std::sync::atomic::AtomicBool>,
    /// The listener's hi-res addons, in the order their links were given.
    pub(super) hires: Arc<std::sync::RwLock<Vec<Arc<hires::Client>>>>,
    /// Music providers, ported from Mochy-Music: Monochrome's FLAC and JioSaavn's AAC.
    pub(super) monochrome: Arc<providers::Monochrome>,
    pub(super) jiosaavn: Arc<providers::JioSaavn>,
    /// The sources before YouTube, in the order Settings › Music sources lists them,
    /// with each one's switch: the first one that has the song plays its copy.
    pub(super) sources: Arc<std::sync::RwLock<Vec<(MusicSource, bool)>>>,
    /// Ask the addons for Dolby Atmos renditions when they offer one.
    pub(super) atmos: Arc<std::sync::atomic::AtomicBool>,
    /// Play YouTube first and upgrade to hi-res in the background (see
    /// `set_disable_direct_stream`): the addons are still asked, but only once the
    /// song is already playing, and their copy takes over in place when one answers.
    pub(super) disable_direct: Arc<std::sync::atomic::AtomicBool>,
    /// Songs the listener sent back to YouTube audio: no addon copy until they leave.
    pub(super) reverted: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    /// Song versions of music videos looked up this session (`None`: there's none), by
    /// video and whether the account has Premium (which gets YouTube's own pairs). One
    /// cell each, so a prefetch and the play of the same video share a lookup.
    pub(super) songs: Arc<std::sync::Mutex<std::collections::HashMap<String, SongCell>>>,
    /// Albums and playlists being downloaded.
    pub(super) batch: Arc<std::sync::Mutex<DownloadQueue>>,
    /// Spotify's web-player client for canvas lookups, kept for the sign-in it was built
    /// with: its tokens and query hashes cost several round trips.
    pub(super) canvas_spotify: Arc<tokio::sync::Mutex<Option<(String, Arc<crate::transfer::spotify::Client>)>>>,
    /// Canvas answers per song (`None`: Spotify has none, or nobody's signed in),
    /// shedding the oldest when full rather than everything at once.
    pub(super) canvas_cache: Arc<tokio::sync::Mutex<CanvasCache>>,
}
/// Spotify canvas answers by song, remembering arrival order so a full cache sheds its
/// oldest entries (a clear-all refetched the whole recent room's worth at once).
#[derive(Default)]
pub(super) struct CanvasCache {
    pub(super) answers: std::collections::HashMap<String, (Option<String>, std::time::Instant)>,
    pub(super) order: std::collections::VecDeque<String>,
}
pub(super) const CANVAS_CACHE: usize = 128;
impl CanvasCache {
    fn get(&self, key: &str) -> Option<&Option<String>> {
        self.answers.get(key).filter(|(url, at)| url.is_some() || at.elapsed() < std::time::Duration::from_secs(120)).map(|(url, _)| url)
    }
    fn insert(&mut self, key: &str, answer: Option<String>) {
        if !self.answers.contains_key(key) {
            self.order.push_back(key.to_owned());
            while self.order.len() > CANVAS_CACHE {
                if let Some(oldest) = self.order.pop_front() {
                    self.answers.remove(&oldest);
                }
            }
        }
        self.answers.insert(key.to_owned(), (answer, std::time::Instant::now()));
    }
}

#[cfg(test)]
mod tests;
