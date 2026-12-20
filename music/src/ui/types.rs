use super::*;

pub enum Action {
    Play(Vec<Track>, usize),
    /// Start the found songs as the whole queue, even if the first is already playing.
    PlayFound(Vec<Track>),
    PlayCollection(Target, bool),
    /// Click on a card: songs start a radio, everything else opens its page.
    Open(Target),
    /// A pasted link: a song plays (with true, it goes to the queue's end), the rest opens.
    OpenLink(Link, bool),
    PlayNext(Track),
    Enqueue(Track),
    Radio(Track),
    Go(Page),
    QueueJump(usize),
    QueueRemove(usize),
    /// Everything in the queue but the song playing goes.
    QueueClear,
    /// Take back what the toast up now says was done.
    Undo,
    /// A dragged row landed: move the song from one queue place to another, if the song
    /// `id` is still at `from` (see `Queue::move_track`).
    QueueMove { from: usize, gap: usize, id: String },
    /// A song dragged in from another list, let go at the gap between songs `gap` (see
    /// `Queue::insert_at`).
    QueueInsert { gap: usize, track: Track },
    /// Open up next (the player's) or the queue drawer (the bar's).
    ViewQueue,
    Seek(f32),
    /// Moving video or the picture, for music videos.
    ToggleVideo,
    /// The Song/Video switch on a song: its music video in its place (`true`), or the
    /// song again.
    SongVideo(bool),
    Like(Track, bool),
    /// Like (or unlike) a selection of songs.
    LikeMany(Vec<Track>, bool),
    Share(Target),
    /// Keep a playlist at the top of the sidebar and Library › Playlists (true), or not.
    Pin(String, bool),
    AddToPlaylist(Vec<Track>),
    /// Rows (indices into the open playlist) to take out of it.
    RemoveFromPlaylist(Vec<usize>),
    Download(Track),
    /// Download an album or playlist (fetched whole when the songs are `None`), or a
    /// selection (no target), by its name.
    DownloadMany(Option<Target>, String, Option<Vec<Track>>),
    /// Stop a download of many songs, by its `DownloadRun::key`.
    CancelDownload(String),
    NewPlaylist(Vec<Track>),
    EditPlaylist,
    /// Save one of your playlist's sort orders to it: (playlist id, what to send).
    SortPlaylist(String, serde_json::Value),
    /// The open playlist's collaboration settings.
    Collaborate,
    DeletePlaylist,
    SaveCollection(String, bool),
    /// Subscribe to the open artist (true), or unsubscribe.
    Subscribe(bool),
    OpenNowPlaying(bool),
    /// Into the mini player (true) or back to the full window.
    Mini(bool),
    /// Play/pause what's already loaded (a card's button on the playing item).
    TogglePlay,
    /// Drop the hi-res stream and replay the current song from YouTube at the same spot.
    RevertQuality,
    /// Clear a quality revert and replay, asking hi-res sources again.
    UpgradeQuality,
    /// A song chosen on the search page as the Spotify transfer's match.
    TransferPick(Track),
    /// Keep this song out of what Home grows from what you play (see `listening`).
    NotRecommended(Track),
}

pub(crate) enum Dialog {
    /// `query` narrows the list down to the playlists whose names have its words.
    PickPlaylist { tracks: Vec<Track>, query: String },
    NewPlaylist { title: String, tracks: Vec<Track> },
    EditPlaylist { id: String, title: String, description: String, privacy: Option<String> },
    ConfirmDelete { id: String, title: String },
    /// Clearing the cache (Settings › Storage), asked about first.
    ConfirmClearCache,
    /// Removing every download (Settings › Storage), asked about first.
    ConfirmRemoveDownloads,
    /// A large download (`count` songs to go) asked about before it starts.
    ConfirmDownload { target: Option<Target>, title: String, tracks: Vec<Track>, count: usize },
    /// An add YouTube Music refused, as some of `tracks` are in the playlist already:
    /// add them anyway, skip those, or not. `duplicates` names them, by title, when known.
    ConfirmAddDuplicates { playlist_id: String, playlist_title: String, tracks: Vec<Track>, duplicates: Vec<String> },
    /// `info` until it loads; `busy` while a change is on its way; `confirm_off` asks
    /// before turning collaboration off (that removes the collaborators).
    Collaborate { id: String, info: Option<crate::ytm::Collaboration>, busy: bool, confirm_off: bool },
    /// The artist page's About, from the card on the banner: the channel's picture and
    /// the full description, which the card only previews.
    ArtistAbout { name: String, description: String, avatar: Option<String>, subscribers: Option<u64> },
}

/// The backup-stream prompt's state: hidden until a bot-checked stream is refused,
/// dismissed once the listener answers it (either way).
#[derive(Default, PartialEq, Eq)]
pub(crate) enum BackupPrompt {
    #[default]
    Hidden,
    Open,
    Dismissed,
}

/// Songs picked in a list for a batch action: Ctrl-click toggles one, Shift-click a range,
/// or the Select button makes every click pick.
#[derive(Default)]
pub struct Selection {
    /// The page the picks belong to; on any other page there are none.
    pub page: Option<Page>,
    /// Row indices into that page's list.
    pub rows: std::collections::BTreeSet<usize>,
    pub anchor: Option<usize>,
    /// Select mode: a plain click picks instead of playing.
    pub active: bool,
}

impl Selection {
    pub fn on(&self, page: &Page) -> bool {
        self.page.as_ref() == Some(page) && (self.active || !self.rows.is_empty())
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Start select mode on `page` with nothing picked yet.
    pub fn start(&mut self, page: &Page) {
        *self = Self { page: Some(page.clone()), active: true, ..Self::default() };
    }

    /// Toggle row `i`, or with `range` pick every row from the last one toggled to it, as
    /// they're `shown` (a list sorted; `None` is the whole list in its order).
    pub fn pick(&mut self, page: &Page, i: usize, range: bool, shown: Option<&[usize]>) {
        if self.page.as_ref() != Some(page) {
            *self = Self { page: Some(page.clone()), ..Self::default() };
        }
        match self.anchor.filter(|_| range) {
            Some(a) => self.rows.extend(sorts::run(shown, a, i)),
            None => {
                if !self.rows.remove(&i) {
                    self.rows.insert(i);
                }
                self.anchor = Some(i);
            }
        }
    }
}

pub struct HomeState {
    pub chips: Vec<Chip>,
    pub shelves: Vec<Shelf>,
    pub continuation: Option<String>,
    /// When the next shelves were requested (app time, s), while they load.
    pub loading_more: Option<f64>,
    pub picks_loading: bool,
    pub picks_expanded: bool,
}

/// Home's recommendation rows, grown from the listening history (the
/// HomeRecommender port): what landed per kind, and the arranged order the page
/// draws. A fetch that answers with nothing keeps what's already on screen.
#[derive(Default)]
pub struct Reco {
    pub(super) because: Vec<crate::recommend::Row>,
    pub(super) more_like: Vec<crate::recommend::Row>,
    pub(super) your_genres: Vec<crate::recommend::Row>,
    pub(super) new_genres: Vec<crate::recommend::Row>,
    /// The rows as Home draws them: a song row, an artist row and a genre row in
    /// turn, new genres last (see `recommend::arrange`).
    pub rows: Vec<crate::recommend::Row>,
    /// "New from your artists", slotted in after the first round of rows.
    pub new_from: Vec<Card>,
}

impl Reco {
    /// Rows landed (one request's worth): into their kinds, then the whole lot
    /// arranged again.
    pub(super) fn land(&mut self, rows: Vec<crate::recommend::Row>) {
        for r in rows {
            match r.kind {
                crate::recommend::Kind::BecauseYouLike => self.because.push(r),
                crate::recommend::Kind::MoreLike => self.more_like.push(r),
                crate::recommend::Kind::YourGenre => self.your_genres.push(r),
                crate::recommend::Kind::NewGenre => self.new_genres.push(r),
            }
        }
        self.arrange();
    }

    pub(super) fn arrange(&mut self) {
        self.rows = crate::recommend::arrange(self.because.clone(), self.more_like.clone(), self.your_genres.clone(), self.new_genres.clone());
    }
}

/// Home's local rows, straight off the listening history — Mochy's local half,
/// with its songs and albums (this fork keeps no playlists of its own to show
/// there, and artists' cards would come without covers).
#[derive(Default)]
pub struct HomeRows {
    /// The last songs played, as cards.
    pub recently_played: Vec<Card>,
    /// The most played of the last month, ranked.
    pub most_played: Vec<Track>,
    /// Old favourites drifted from.
    pub forgotten: Vec<Track>,
    /// What to pick back up: songs past the top of the fortnight and their albums.
    pub keep: Vec<Card>,
}

impl HomeRows {
    /// Whether anything of the local rows has anything to show.
    pub(super) fn is_empty(&self) -> bool {
        self.recently_played.is_empty() && self.most_played.is_empty() && self.forgotten.is_empty() && self.keep.is_empty()
    }
}

pub struct Channels {
    pub resp_rx: Receiver<Resp>,
    pub audio_rx: Receiver<AudioEvent>,
    pub media_rx: Receiver<MediaControlEvent>,
}

/// Settings › Network's connection test: not run (`None`), running (`Some(None)`), or
/// its answer (works, message).
pub(super) type ProxyTest = Option<Option<(bool, String)>>;

/// A hi-res source's Test: the same shape as a [`ProxyTest`], with the probe's verdict
/// (there and usable, or the reason it isn't) once it's in.
pub(super) type SourceTest = Option<Option<(bool, String)>>;

/// What the one-button custom provider add learned about a link: each format's verdict
/// once its probe answers (`None` while it runs), so both show on their own lines.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProviderVerdicts {
    /// The Bitchord addon format (manifest + search + stream).
    pub bitchord: Option<(bool, String)>,
    /// The Monochrome protocol (search + track streamer or relay).
    pub mono: Option<(bool, String)>,
}

/// A thing opened from a search, shown on the search landing with its artwork.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct RecentSearch {
    /// The search it was clicked from.
    pub query: String,
    /// What was opened; `None` for entries saved by an earlier version, which only kept
    /// the query and open the search again.
    #[serde(default)]
    pub target: Option<Target>,
    pub title: String,
    pub subtitle: String,
    pub thumb: Option<String>,
    /// An artist, whose picture is round.
    pub round: bool,
}

/// A decoded animated cover, uploaded to a texture as frames arrive.
pub struct MotionView {
    pub(super) motion: std::sync::Arc<crate::motion::Motion>,
    pub(super) tex: Option<egui::TextureHandle>,
    pub(super) seen: u64,
    /// The width this decoder was started at: a larger view replaces it once.
    pub(super) width: u32,
    /// When this view was last asked for: the least recently used one makes way at
    /// the cap, and one nothing has asked for lately is dropped outright.
    pub(super) last_used: std::time::Instant,
}

impl MotionView {
    pub(super) fn new(motion: std::sync::Arc<crate::motion::Motion>, width: u32) -> Self {
        Self { motion, tex: None, seen: 0, width, last_used: std::time::Instant::now() }
    }

    /// Whether the clip's clock runs: paused, the sleeve holds its last frame.
    pub(super) fn set_playing(&self, on: bool) {
        self.motion.set_playing(on);
    }

    /// The newest frame as a texture, once one has been decoded, and the colours of its
    /// first frame — taken unless the song's are kept already (`known`). `None`: no
    /// frame yet.
    pub(super) fn texture(&mut self, ctx: &egui::Context, known: bool) -> Option<(&egui::TextureHandle, Option<crate::art::Art>)> {
        let mut colours = None;
        if let Some((version, frame)) = self.motion.latest()
            && version != self.seen
        {
            self.seen = version;
            let image = egui::ColorImage::from_rgba_unmultiplied([frame.w, frame.h], &frame.rgba);
            // The clip is what's on screen, and a song's single and album covers can
            // differ: its first frame sets the colours (kept for the song). They stay
            // put while it plays: each theme decides whether its background moves.
            if !known
                && self.tex.is_none()
                && let Some(art) = crate::art::from_cover_frame(&image)
            {
                colours = Some(art);
            }
            match &mut self.tex {
                Some(tex) => nowplaying::overwrite(tex, image),
                None => self.tex = Some(ctx.load_texture("motion-cover", image, egui::TextureOptions::LINEAR)),
            }
        }
        self.tex.as_ref().map(|t| (t, colours))
    }
}

impl Drop for MotionView {
    fn drop(&mut self) {
        // Off screen: the decoder stops at its next frame instead of looping on.
        self.motion.stop();
    }
}

