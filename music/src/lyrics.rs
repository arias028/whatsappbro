//! Time-synced lyrics from every source the Better Lyrics extension uses, parsed the way
//! its parsers (`@braccato/parsers`) parse them, so any of them can be shown and the
//! listener can switch between them.
//!
//! - The Better Lyrics API streams its providers as server-sent events: Better Lyrics
//!   (Apple-style TTML), BiniLyrics (TTML), Musixmatch (word-by-word and line LRC), LRCLib
//!   (LRC and plain), Legato (KuGou LRC) and Portato (QQ QRC).
//! - Unison, the community lyrics service, answers a plain GET.
//! - lrc.red answers a plain GET of its own.
//! - The app's own, fetched like ForkChord's do: PaxSenix (Apple Music's timings),
//!   LyricsPlus (community mirrors) and Genius (plain text fallback), plus the two
//!   YouTube sources read straight off the playing video (its captions and its
//!   Lyrics tab, see `ytm.rs`).
//! - LRCLib directly, by the song's bare title, when the stream brought nothing from it.
//!
//! The API needs a JWT, obtained by exchanging a Cloudflare Turnstile token (see
//! turnstile.rs). JWTs last 24 h and are cached on disk.


mod parsers;
use parsers::*;
pub use parsers::{from_stream, parse_lrc, lrc_fixers, parse_plain, parse_qrc, Ttml, ttml_time, parse_ttml};




















































use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;

pub(super) const API: &str = "https://lyrics.api.dacubeking.com/";
pub(super) const UNISON_API: &str = "https://unison.betterlyrics.org/lyrics";
pub(super) const LRCRED_API: &str = "https://lrc.red/";
pub(super) const LRCLIB_SEARCH: &str = "https://lrclib.net/api/search";

/// lrc.red's free API asks callers to identify themselves with a link.
pub(super) const LRCRED_UA: &str = concat!("BitChord/", env!("CARGO_PKG_VERSION"), " (+https://github.com/LoserDenji/Bitchord-Desktop-Revived)");

/// One source of lyrics, in the extension's default priority order (its
/// `PROVIDER_CONFIGS`, without the two YouTube sources; the ones past the stream
/// are fetched by the app itself, like ForkChord's own providers fetch them).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Provider {
    BLyricsRich,
    UnisonRich,
    BinimumRich,
    UnisonWord,
    PortatoRich,
    PaxsenixRich,
    LyricsPlusRich,
    MusixmatchRich,
    LrcredRich,
    BLyricsSynced,
    UnisonSynced,
    BinimumSynced,
    LrclibSynced,
    LegatoSynced,
    MusixmatchSynced,
    LrcredSynced,
    LocalToolsSynced,
    UnisonPlain,
    YoutubeCaptions,
    YoutubePlain,
    LrclibPlain,
    GeniusPlain,
}
/// How finely a provider's lyrics are timed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SyncKind {
    Syllable,
    Word,
    Line,
    Unsynced,
}
impl Provider {
    pub const ALL: [Provider; 22] = [
        Provider::BLyricsRich,
        Provider::UnisonRich,
        Provider::BinimumRich,
        Provider::UnisonWord,
        Provider::PortatoRich,
        Provider::PaxsenixRich,
        Provider::LyricsPlusRich,
        Provider::MusixmatchRich,
        Provider::LrcredRich,
        Provider::BLyricsSynced,
        Provider::UnisonSynced,
        Provider::BinimumSynced,
        Provider::LrclibSynced,
        Provider::LegatoSynced,
        Provider::MusixmatchSynced,
        Provider::LrcredSynced,
        Provider::LocalToolsSynced,
        Provider::UnisonPlain,
        Provider::YoutubeCaptions,
        Provider::YoutubePlain,
        Provider::LrclibPlain,
        Provider::GeniusPlain,
    ];
    /// Whether Unison's: its lyrics carry the credit Unison asks every app to show.
    pub fn is_unison(self) -> bool {
        matches!(self, Provider::UnisonRich | Provider::UnisonWord | Provider::UnisonSynced | Provider::UnisonPlain)
    }
    /// The extension's key for it (also how the order is stored).
    pub fn key(self) -> &'static str {
        match self {
            Provider::BLyricsRich => "bLyrics-richsynced",
            Provider::UnisonRich => "unison-richsynced",
            Provider::BinimumRich => "binimum-richsynced",
            Provider::UnisonWord => "unison-wordsynced",
            Provider::PortatoRich => "portato-richsynced",
            Provider::PaxsenixRich => "paxsenix-richsynced",
            Provider::LyricsPlusRich => "lyricsPlus-richsynced",
            Provider::MusixmatchRich => "musixmatch-richsync",
            Provider::LrcredRich => "lrcred-richsynced",
            Provider::BLyricsSynced => "bLyrics-synced",
            Provider::UnisonSynced => "unison-synced",
            Provider::BinimumSynced => "binimum-synced",
            Provider::LrclibSynced => "lrclib-synced",
            Provider::LegatoSynced => "legato-synced",
            Provider::MusixmatchSynced => "musixmatch-synced",
            Provider::LrcredSynced => "lrcred-synced",
            Provider::LocalToolsSynced => "localtools-synced",
            Provider::UnisonPlain => "unison-plain",
            Provider::YoutubeCaptions => "youtube-captions",
            Provider::YoutubePlain => "youtube-music",
            Provider::LrclibPlain => "lrclib-plain",
            Provider::GeniusPlain => "genius-plain",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }
    pub fn name(self) -> &'static str {
        match self {
            Provider::BLyricsRich | Provider::BLyricsSynced => "Better Lyrics",
            Provider::UnisonRich | Provider::UnisonWord | Provider::UnisonSynced | Provider::UnisonPlain => "Unison",
            Provider::BinimumRich | Provider::BinimumSynced => "BiniLyrics",
            Provider::PortatoRich => "Better Lyrics Portato",
            Provider::PaxsenixRich => "PaxSenix",
            Provider::LyricsPlusRich => "LyricsPlus",
            Provider::MusixmatchRich | Provider::MusixmatchSynced => "Musixmatch",
            Provider::LrclibSynced | Provider::LrclibPlain => "LRCLib",
            Provider::LrcredRich | Provider::LrcredSynced => "lrc.red",
            Provider::LegatoSynced => "Better Lyrics Legato",
            Provider::LocalToolsSynced => "LocalTools",
            Provider::YoutubeCaptions => "YouTube captions",
            Provider::YoutubePlain => "YouTube Music",
            Provider::GeniusPlain => "Genius",
        }
    }
    pub fn sync(self) -> SyncKind {
        match self {
            Provider::BLyricsRich | Provider::UnisonRich | Provider::BinimumRich | Provider::LyricsPlusRich => SyncKind::Syllable,
            Provider::UnisonWord | Provider::PortatoRich | Provider::PaxsenixRich | Provider::MusixmatchRich | Provider::LrcredRich => SyncKind::Word,
            Provider::BLyricsSynced
            | Provider::UnisonSynced
            | Provider::BinimumSynced
            | Provider::LrclibSynced
            | Provider::LegatoSynced
            | Provider::MusixmatchSynced
            | Provider::LrcredSynced
            | Provider::LocalToolsSynced
            | Provider::YoutubeCaptions => SyncKind::Line,
            Provider::UnisonPlain | Provider::YoutubePlain | Provider::LrclibPlain | Provider::GeniusPlain => SyncKind::Unsynced,
        }
    }
}
/// How a set of lines is timed, decided from the lines themselves (`deriveSyncType`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Sync {
    None,
    Line,
    Word,
}
/// A timed piece of a line: a syllable, a word or several words.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub start: i32,
    pub dur: i32,
    pub text: String,
    /// Background vocals, shown on their own row under the line.
    pub bg: bool,
}
#[derive(Clone, Debug, Default)]
pub struct Line {
    pub start: i32,
    pub dur: i32,
    pub text: String,
    /// Empty for line-synced and plain lyrics.
    pub parts: Vec<Part>,
    /// Singer: `v1`, `v2`, … or `v1000` for everyone.
    pub agent: Option<String>,
    /// A gap of more than five seconds nobody sings over.
    pub instrumental: bool,
    /// Translations shipped with the lyrics, by language.
    pub translations: Vec<(String, String)>,
    /// Romanization shipped with the lyrics, and its timing when it has some.
    pub romanization: Option<String>,
    pub timed_roman: Vec<Part>,
}
impl Line {
    pub fn end(&self) -> i32 {
        self.start + self.dur
    }
}
#[derive(Clone, Debug)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    pub sync: Sync,
    pub provider: Provider,
    /// Language the source says the lyrics are in.
    pub language: Option<String>,
    pub songwriters: Vec<String>,
    /// Unison's credit: its song page and who submitted the lyrics.
    pub unison: Option<UnisonCredit>,
}
/// Unison asks every app to credit it and the lyrics' submitter, both linked.
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct UnisonCredit {
    pub video_id: String,
    /// `submitter.displayName` and `submitter.keyId`.
    pub submitter: Option<(String, String)>,
}
impl UnisonCredit {
    pub fn song_url(&self) -> String {
        format!("https://unison.betterlyrics.org/song/{}", self.video_id)
    }
    pub fn submitter_url(key_id: &str) -> String {
        format!("https://unison.betterlyrics.org/curator/{key_id}")
    }
}
impl Lyrics {
    pub(crate) fn new(provider: Provider, lines: Vec<Line>, language: Option<String>, songwriters: Vec<String>) -> Option<Self> {
        if lines.is_empty() {
            return None;
        }
        let sync = derive_sync(&lines);
        Some(Self { lines, sync, provider, language, songwriters, unison: None })
    }
}
/// `deriveSyncType`: richsync if any sung line has a part with a duration.
pub(super) fn derive_sync(lines: &[Line]) -> Sync {
    if lines.iter().any(|l| !l.instrumental && l.parts.iter().any(|p| p.dur != 0)) {
        Sync::Word
    } else if lines.iter().all(|l| l.start == 0) {
        Sync::None
    } else {
        Sync::Line
    }
}
/// Every source that had lyrics for a song, in default priority order.
#[derive(Clone, Debug, Default)]
pub struct LyricsSet {
    pub sources: Vec<Lyrics>,
}
impl LyricsSet {
    pub fn get(&self, p: Provider) -> Option<&Lyrics> {
        self.sources.iter().find(|l| l.provider == p)
    }
}
// ------------------------------------------------------------------- API client
pub struct Client {
    pub(super) http: reqwest::Client,
    pub(super) jwt_file: PathBuf,
    pub(super) webview_profile: PathBuf,
    pub(super) jwt: tokio::sync::Mutex<Option<String>>,
    /// When the Turnstile challenge last failed; it isn't retried for a while, so
    /// every new song doesn't start another WebView2.
    pub(super) challenge_failed: std::sync::Mutex<Option<std::time::Instant>>,
    /// The last few songs' lyrics, for replays and going back. Shared, so a replay or
    /// a racing second ask hands out the same set instead of a copy of it.
    pub(super) recent: std::sync::Mutex<std::collections::VecDeque<(String, std::sync::Arc<LyricsSet>)>>,
    /// Fetches under way, so two asks for the same song (a restored session racing the
    /// one that's playing) share one round of providers instead of each fanning out.
    pub(super) in_flight: tokio::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<tokio::sync::watch::Receiver<Option<FetchResult>>>>>,
    /// Apple's web-player token, scraped once per session for PaxSenix's Apple
    /// lyrics (cleared when it stops working, so the next song tries again).
    pub(super) apple_jwt: tokio::sync::Mutex<Option<String>>,
}
/// What a shared fetch came back with, handed to the asks that waited on it.
pub(super) type FetchResult = Result<std::sync::Arc<LyricsSet>, String>;
pub(super) const CHALLENGE_RETRY: Duration = Duration::from_secs(15 * 60);
pub(super) const RECENT: usize = 8;
pub struct Query<'a> {
    pub video_id: &'a str,
    pub song: &'a str,
    pub artist: &'a str,
    pub album: Option<&'a str>,
    pub duration: Option<u32>,
    /// The title and artist to match by name alone (LRCLib): see `ytm::lyrics_names`.
    pub bare_song: &'a str,
    pub main_artist: &'a str,
}
impl Client {
    pub fn new(http: reqwest::Client, data_dir: &Path) -> Self {
        let jwt_file = data_dir.join("lyrics_jwt");
        let cached = std::fs::read_to_string(&jwt_file).ok().filter(|t| jwt_seconds_left(t) > 3600);
        Self {
            http,
            jwt_file,
            webview_profile: data_dir.join("webview-lyrics"),
            jwt: tokio::sync::Mutex::new(cached),
            challenge_failed: Default::default(),
            recent: Default::default(),
            in_flight: Default::default(),
            apple_jwt: tokio::sync::Mutex::new(None),
        }
    }
    /// The cached set for a song, if it's still around.
    pub fn cached_for(&self, video_id: &str) -> Option<std::sync::Arc<LyricsSet>> {
        self.recent.lock().unwrap().iter().find(|(id, _)| id == video_id).map(|(_, set)| std::sync::Arc::clone(set))
    }
    /// Every source's lyrics for a song: the Better Lyrics stream, Unison, lrc.red,
    /// and the app's own providers (PaxSenix, LyricsPlus, Genius), together. Two asks
    /// for the same song share one round.
    pub async fn fetch(&self, q: &Query<'_>) -> anyhow::Result<std::sync::Arc<LyricsSet>> {
        if let Some(set) = self.cached_for(q.video_id) {
            return Ok(set);
        }
        let mut in_flight = self.in_flight.lock().await;
        if let Some(set) = self.cached_for(q.video_id) {
            return Ok(set);
        }
        if let Some(waiting) = in_flight.get(q.video_id).cloned() {
            drop(in_flight);
            let mut rx = (*waiting).clone();
            return match rx.wait_for(|v| v.is_some()).await {
                Ok(answer) => match answer.clone() {
                    Some(Ok(set)) => Ok(set),
                    Some(Err(e)) => Err(anyhow::anyhow!(e)),
                    None => unreachable!("wait_for only returns when the predicate holds"),
                },
                // The ask that was fetching died without an answer (a panic is the only
                // way out without one); this one doesn't follow it.
                Err(_) => Err(anyhow::anyhow!("the lyrics fetch was abandoned")),
            };
        }
        let (tx, rx) = tokio::sync::watch::channel(None);
        in_flight.insert(q.video_id.to_owned(), std::sync::Arc::new(rx));
        drop(in_flight);
        let res = self.fetch_all(q).await;
        self.in_flight.lock().await.remove(q.video_id);
        match res {
            Ok(set) => {
                tx.send_replace(Some(Ok(set.clone())));
                Ok(set)
            }
            Err(e) => {
                let msg = format!("{e:#}");
                tx.send_replace(Some(Err(msg.clone())));
                Err(anyhow::anyhow!(msg))
            }
        }
    }
    async fn fetch_all(&self, q: &Query<'_>) -> anyhow::Result<std::sync::Arc<LyricsSet>> {
        let (stream, unison, lrcred, paxsenix, lyricsplus, genius) = tokio::join!(
            self.fetch_stream(q),
            self.fetch_unison(q),
            self.fetch_lrcred(q),
            self.fetch_paxsenix(q),
            self.fetch_lyricsplus(q),
            self.fetch_genius(q)
        );
        let mut sources = Vec::new();
        match stream {
            Ok(s) => sources.extend(s),
            Err(e) => log::warn!("better lyrics failed: {e:#}"),
        }
        match unison {
            Ok(s) => sources.extend(s),
            Err(e) => log::info!("unison: {e:#}"),
        }
        match lrcred {
            Ok(s) => sources.extend(s),
            Err(e) => log::info!("lrc.red: {e:#}"),
        }
        sources.extend(paxsenix);
        sources.extend(lyricsplus);
        sources.extend(genius);
        // The stream asks LRCLib by YouTube's own title, which misses "Song (Official
        // Video)" and "Artist - Song"; and when the stream fails, LRCLib still answers.
        if !sources.iter().any(|l| matches!(l.provider, Provider::LrclibSynced | Provider::LrclibPlain)) {
            match self.fetch_lrclib(q).await {
                Ok(s) => sources.extend(s),
                Err(e) => log::info!("lrclib: {e:#}"),
            }
        }
        if sources.is_empty() {
            return Ok(std::sync::Arc::new(LyricsSet::default()));
        }
        sources.sort_by_key(|l| Provider::ALL.iter().position(|p| *p == l.provider));
        let set = std::sync::Arc::new(LyricsSet { sources });
        let mut recent = self.recent.lock().unwrap();
        if recent.len() == RECENT {
            recent.pop_front();
        }
        recent.push_back((q.video_id.to_owned(), set.clone()));
        Ok(set)
    }
    async fn fetch_stream(&self, q: &Query<'_>) -> anyhow::Result<Vec<Lyrics>> {
        let mut jwt = self.token(false).await?;
        for attempt in 0..2 {
            let mut form = vec![("videoId", q.video_id.to_owned())];
            if !q.song.is_empty() {
                form.push(("song", q.song.to_owned()));
            }
            if !q.artist.is_empty() {
                form.push(("artist", q.artist.to_owned()));
            }
            if let Some(d) = q.duration.filter(|d| *d > 0) {
                form.push(("duration", d.to_string()));
            }
            if let Some(a) = q.album {
                form.push(("album", a.to_owned()));
            }
            form.push(("alwaysFetchMetadata", "false".to_owned()));
            form.push(("token", jwt.clone()));
            let resp = self.http.post(format!("{API}v2/lyrics")).form(&form).timeout(Duration::from_secs(20)).send().await?;
            if resp.status() == reqwest::StatusCode::FORBIDDEN && attempt == 0 {
                jwt = self.token(true).await?;
                continue;
            }
            let body = resp.error_for_status()?.text().await?;
            return Ok(from_stream(&body, q));
        }
        unreachable!()
    }
    async fn fetch_unison(&self, q: &Query<'_>) -> anyhow::Result<Vec<Lyrics>> {
        let mut params = vec![("v", q.video_id.to_owned()), ("song", q.song.to_owned()), ("artist", q.artist.to_owned())];
        params.push(("duration", q.duration.unwrap_or(0).to_string()));
        if let Some(a) = q.album {
            params.push(("album", a.to_owned()));
        }
        let resp = self.http.get(UNISON_API).query(&params).timeout(Duration::from_secs(10)).send().await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(vec![]);
        }
        let v: Value = resp.error_for_status()?.json().await?;
        Ok(from_unison(&v["data"], q.video_id, q.duration.unwrap_or(0) as i32 * 1000))
    }
    /// LRCLib's best match by bare title and first artist: within 3 s of the song's length
    /// (names alone could be a cover's), synced lyrics over plain, then the closest.
    async fn fetch_lrclib(&self, q: &Query<'_>) -> anyhow::Result<Vec<Lyrics>> {
        if q.bare_song.is_empty() || q.main_artist.is_empty() || q.duration.is_none_or(|d| d == 0) {
            return Ok(vec![]);
        }
        let hits: Vec<Value> = self
            .http
            .get(LRCLIB_SEARCH)
            .query(&[("track_name", q.bare_song), ("artist_name", q.main_artist)])
            // LRCLib asks clients to say who they are.
            .header(reqwest::header::USER_AGENT, concat!("BitChord/", env!("CARGO_PKG_VERSION"), " (+https://github.com/LoserDenji/Bitchord-Desktop-Revived)"))
            .timeout(Duration::from_secs(10))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(from_lrclib(&hits, q.duration.unwrap_or(0) as i32 * 1000))
    }
    /// lrc.red: find the track in its catalogue, then fetch its TTML (word or line timed).
    async fn fetch_lrcred(&self, q: &Query<'_>) -> anyhow::Result<Vec<Lyrics>> {
        if q.song.trim().is_empty() {
            return Ok(vec![]);
        }
        let query = match q.artist.trim().is_empty() {
            true => q.song.to_owned(),
            false => format!("{} {}", q.song, q.artist),
        };
        let hits: Value = self
            .http
            .get(format!("{LRCRED_API}search.json"))
            .query(&[("q", query)])
            .header(reqwest::header::USER_AGENT, LRCRED_UA)
            .timeout(Duration::from_secs(8))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let Some(hit) = best_lrcred_hit(hits["hits"].as_array().map(Vec::as_slice).unwrap_or_default(), q) else {
            return Ok(vec![]);
        };
        let Some(isrc) = hit["isrc"].as_str().filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())) else {
            return Ok(vec![]);
        };
        let text = self
            .http
            .get(format!("{LRCRED_API}s/{isrc}.ttml"))
            .header(reqwest::header::USER_AGENT, LRCRED_UA)
            .timeout(Duration::from_secs(8))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let t = parse_ttml(&text, q.duration.unwrap_or(0) as i32 * 1000);
        // lrc.red declares its own timing on the root; fall back to the parsed spans.
        let word = if text.contains("lrc:timing=\"Line\"") {
            false
        } else if text.contains("lrc:timing=\"Word\"") || text.contains("lrc:timing=\"Syllable\"") {
            true
        } else {
            t.word_synced
        };
        let p = if word { Provider::LrcredRich } else { Provider::LrcredSynced };
        Ok(Lyrics::new(p, t.lines, t.language, t.songwriters).into_iter().collect())
    }
    /// A valid JWT, from cache or by running the Turnstile challenge.
    async fn token(&self, force_new: bool) -> anyhow::Result<String> {
        let mut slot = self.jwt.lock().await;
        if let Some(t) = slot.as_ref().filter(|t| !force_new && jwt_seconds_left(t) > 60) {
            return Ok(t.clone());
        }
        if self.challenge_failed.lock().unwrap().is_some_and(|at| at.elapsed() < CHALLENGE_RETRY) {
            anyhow::bail!("lyrics verification failed recently; retrying later");
        }
        let profile = self.webview_profile.clone();
        let turnstile = match tokio::task::spawn_blocking(move || crate::turnstile::obtain(profile)).await? {
            Ok(t) => t,
            Err(e) => {
                *self.challenge_failed.lock().unwrap() = Some(std::time::Instant::now());
                return Err(e);
            }
        };
        let resp: Value = self
            .http
            .post(format!("{API}verify-turnstile"))
            .json(&serde_json::json!({ "token": turnstile }))
            .timeout(Duration::from_secs(15))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let jwt = resp["jwt"].as_str().ok_or_else(|| anyhow::anyhow!("no JWT in response"))?.to_owned();
        let _ = std::fs::write(&self.jwt_file, &jwt);
        log::info!("lyrics: new access token ({}h)", jwt_seconds_left(&jwt) / 3600);
        *slot = Some(jwt.clone());
        Ok(jwt)
    }
}
pub(super) fn jwt_seconds_left(jwt: &str) -> i64 {
    use base64::Engine;
    let Some(payload) = jwt.split('.').nth(1) else { return 0 };
    let Ok(bytes) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')) else {
        return 0;
    };
    let exp = serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| v["exp"].as_i64()).unwrap_or(0);
    let now = crate::unix_secs() as i64;
    exp - now
}
// ------------------------------------------------------------------- the app's own providers
//
// The sources past the Better Lyrics stream, fetched the way ForkChord's providers
// fetch them (PaxSenix.kt, LyricsPlus.kt, Genius.kt): Apple's timings through
// PaxSenix's keyless API, LyricsPlus's community mirrors, and Genius as the plain
// fallback. Each answers at most one Lyrics, or nothing.
pub(super) const APPLE_WEB: &str = "https://music.apple.com";
pub(super) const PAXSENIX: &str = "https://lyrics.paxsenix.org";
pub(super) const APPLE_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
/// Apple's web-player token, the same shape apple.rs scrapes for its catalog reads.
pub(super) static APPLE_TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"eyJ[A-Za-z0-9_-]+\.eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+").unwrap());
/// LyricsPlus's mirrors (atomix.one, prjktla.workers.dev and two vercel.app
/// deployments died on 2026-10-17, like ForkChord's list says).
pub(super) const LYRICSPLUS_MIRRORS: &[&str] = &["https://lyricsplus.prjktla.my.id", "https://lyricsplus.binimum.org"];
/// A YouTube title as the lyrics databases indexed it: credits and packaging off,
/// version words kept (`forLyricsSearch`).
pub(super) static CREDITS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        Regex::new(r"(?i)\s*[(\[]\s*(feat|ft|featuring|with)\b[^)\]]*[)\]]").unwrap(),
        Regex::new(r"(?i)\s+(feat|ft|featuring)\.?\s+.*$").unwrap(),
        Regex::new(r"(?i)\s*[(\[]\s*(official\s*)?(music\s*)?(video|audio|visuali[sz]er|lyrics?\s*video|lyrics?|m/?v|hd|hq|4k|full\s*song)\s*[)\]]").unwrap(),
        Regex::new(r"(?i)\s*[(\[]\s*official\s*[)\]]").unwrap(),
    ]
});
/// What Genius itself leaves in its titles (Genius.kt's `GENIUS_NOISE`, plus the
/// music-note characters its pages sprinkle in).
pub(super) static GENIUS_NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*[(\[]\s*(?:from|feat\.?|ft\.?|featuring|with|prod\.?|produced by|official|lyrical|video|audio|remix|music video|visualizer|mv|hd|4k|hq|full song)[^)\]]*[)\]]|\s*\b(?:official\s+(?:music\s+)?(?:video|audio)|lyrical(?:\s+video)?|full\s+song|4k\s+video|hd\s+video|music\s+video)\b").unwrap()
});
/// The cleaned title and artist the outside providers are asked with.
pub(super) fn lyrics_search_terms(q: &Query<'_>) -> (String, String) {
    let mut title = q.song.to_owned();
    for r in CREDITS.iter() {
        title = r.replace_all(&title, " ").into_owned();
    }
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches([',', '-', '–', '—']).trim().to_owned();
    let title = if title.is_empty() { q.song.trim().to_owned() } else { title };
    let artist = q.artist.trim().strip_suffix(" - Topic").unwrap_or(q.artist.trim()).trim().to_owned();
    (title, artist)
}
impl Client {
    /// PaxSenix: Apple Music's own syllable timings through its keyless API. The
    /// recording is found on Apple first (its catalog search, with the web player's
    /// scraped token), then PaxSenix is asked for that recording's lyrics.
    async fn fetch_paxsenix(&self, q: &Query<'_>) -> Vec<Lyrics> {
        if q.song.trim().is_empty() {
            return vec![];
        }
        match self.paxsenix_inner(q).await {
            Ok(l) => l,
            Err(e) => {
                log::info!("paxsenix: {e:#}");
                vec![]
            }
        }
    }
    async fn paxsenix_inner(&self, q: &Query<'_>) -> anyhow::Result<Vec<Lyrics>> {
        let (title, artist) = lyrics_search_terms(q);
        let dur_ms = q.duration.unwrap_or(0) as i32 * 1000;
        let Some(token) = self.apple_web_token().await else { return Ok(vec![]) };
        let search: String = self
            .http
            .get("https://amp-api.music.apple.com/v1/catalog/us/search")
            .query(&[("term", format!("{title} {artist}")), ("types", "songs".to_owned()), ("limit", "10".to_owned()), ("l", "en-US".to_owned())])
            .header("User-Agent", APPLE_UA)
            .bearer_auth(&token)
            .header("Origin", APPLE_WEB)
            .timeout(Duration::from_secs(10))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let v: Value = serde_json::from_str(&search)?;
        let Some(id) = best_candidate(&v, &title, &artist, dur_ms) else { return Ok(vec![]) };
        let body = self
            .http
            .get(format!("{PAXSENIX}/apple-music/lyrics"))
            .query(&[("id", id.as_str()), ("ttml", "true")])
            .timeout(Duration::from_secs(12))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        Ok(pax_response(&body, dur_ms))
    }
    /// Apple's web-player token, read the way the browser gets it: load the player,
    /// find the JS bundle it pulls in, take the token out. Cached for the session;
    /// cleared on failure so the next song scrapes again.
    async fn apple_web_token(&self) -> Option<String> {
        if let Some(t) = self.apple_jwt.lock().await.clone() {
            return Some(t);
        }
        let page = self.http.get(format!("{APPLE_WEB}/us/new")).header("User-Agent", APPLE_UA).timeout(Duration::from_secs(12)).send().await.ok()?.text().await.ok()?;
        let at = page.find("/assets/index~")?;
        let end = at + page[at..].find(['"', '\''])?;
        let script = format!("{APPLE_WEB}{}", &page[at..end]);
        let source = self.http.get(&script).header("User-Agent", APPLE_UA).timeout(Duration::from_secs(12)).send().await.ok()?.text().await.ok()?;
        let token = APPLE_TOKEN.find(&source)?.as_str().to_owned();
        log::info!("lyrics: apple web token scraped");
        *self.apple_jwt.lock().await = Some(token.clone());
        Some(token)
    }
    /// LyricsPlus: syllable-timed lyrics from its community mirrors, all asked at
    /// once and the first usable answer taken (LyricsPlus.kt races them too).
    async fn fetch_lyricsplus(&self, q: &Query<'_>) -> Vec<Lyrics> {
        if q.song.trim().is_empty() {
            return vec![];
        }
        let (title, artist) = lyrics_search_terms(q);
        let params = [
            ("title", title),
            ("artist", artist),
            ("duration", q.duration.unwrap_or(0).to_string()),
            ("album", q.album.unwrap_or_default().to_owned()),
        ];
        let asks = LYRICSPLUS_MIRRORS.iter().map(|host| {
            let url = format!("{host}/v2/lyrics/get");
            let params = params.clone();
            async move { self.http.get(&url).query(&params).timeout(Duration::from_secs(12)).send().await?.error_for_status()?.text().await }
        });
        let answers = futures_util::future::join_all(asks).await;
        for body in answers.into_iter().flatten() {
            let Ok(v) = serde_json::from_str::<Value>(&body) else { continue };
            let lines = from_lyricsplus(&v, q.duration.unwrap_or(0) as i32 * 1000);
            if let Some(l) = Lyrics::new(Provider::LyricsPlusRich, lines, None, vec![]) {
                return vec![l];
            }
        }
        vec![]
    }
    /// Genius: plain text from the biggest catalogue there is, as the last resort.
    /// Its web search is scored like ForkChord's (translations and tracklists down),
    /// then the song page's lyrics container is read out of its HTML.
    async fn fetch_genius(&self, q: &Query<'_>) -> Vec<Lyrics> {
        if q.song.trim().is_empty() {
            return vec![];
        }
        match self.genius_inner(q).await {
            Ok(l) => l,
            Err(e) => {
                log::info!("genius: {e:#}");
                vec![]
            }
        }
    }
    async fn genius_inner(&self, q: &Query<'_>) -> anyhow::Result<Vec<Lyrics>> {
        static BARE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*[\(\[].*?[\)\]]").unwrap());
        let (title, artist) = {
            let (t, a) = lyrics_search_terms(q);
            (genius_clean(&t), genius_clean(&a))
        };
        // The title without its brackets and punctuation: Genius files songs under
        // plainer names than YouTube's titles are (`Genius.kt`).
        let bare = BARE.replace_all(&title, " ").into_owned();
        let bare = bare.split(|c: char| !c.is_alphanumeric() && !c.is_whitespace()).collect::<Vec<_>>().join(" ");
        let bare = bare.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut attempts: Vec<String> = vec![format!("{artist} {title}").trim().to_owned(), format!("{artist} {bare}").trim().to_owned()];
        if !bare.is_empty() {
            attempts.push(bare.clone());
        }
        attempts.dedup();
        for query in attempts {
            let body: String = match self
                .http
                .get("https://genius.com/api/search/multi")
                .query(&[("q", query)])
                .header("User-Agent", APPLE_UA)
                .timeout(Duration::from_secs(10))
                .send()
                .await
            {
                Ok(r) => match r.error_for_status() {
                    Ok(r) => r.text().await?,
                    Err(e) => {
                        log::info!("genius search: {e}");
                        return Ok(vec![]);
                    }
                },
                Err(e) => return Err(e.into()),
            };
            let v: Value = serde_json::from_str(&body)?;
            let hits = v["response"]["sections"]
                .as_array()
                .and_then(|sections| sections.iter().find(|s| s["type"] == "song"))
                .and_then(|s| s["hits"].as_array())
                .map(Vec::as_slice)
                .unwrap_or_default();
            let t = (if bare.is_empty() { title.clone() } else { bare.clone() }).to_lowercase();
            let a = artist.to_lowercase();
            let mut scored: Vec<(i32, String)> = hits
                .iter()
                .filter_map(|hit| {
                    let ht = hit["result"]["title"].as_str()?.trim().to_lowercase();
                    let ha = hit["result"]["artist_names"].as_str()?.trim().to_lowercase();
                    let title_match = !t.is_empty() && (ht == t || ht.contains(&t) || t.contains(&ht));
                    let artist_match = !a.is_empty() && (ha == a || ha.contains(&a) || a.contains(&ha));
                    if !title_match && !artist_match {
                        return None;
                    }
                    let mut score = (ht == t) as i32 * 50 + title_match as i32 * 25 + artist_match as i32 * if ha == a { 40 } else { 20 };
                    let path = hit["result"]["path"].as_str().unwrap_or_default();
                    if path.to_lowercase().contains("translation") && !t.contains("translation") {
                        score -= 30;
                    }
                    if path.to_lowercase().contains("tracklist") || path.to_lowercase().contains("album-art") {
                        score -= 50;
                    }
                    (score > 0).then(|| {
                        let url = hit["result"]["url"].as_str().unwrap_or_default();
                        (score, url.to_owned())
                    })
                })
                .collect();
            scored.sort_by(|x, y| y.0.cmp(&x.0));
            let Some((_, url)) = scored.first() else { continue };
            if url.is_empty() {
                continue;
            }
            let html = self.http.get(url).header("User-Agent", APPLE_UA).timeout(Duration::from_secs(15)).send().await?.error_for_status()?.text().await?;
            let lines = parse_genius_html(&html);
            if let Some(l) = Lyrics::new(Provider::GeniusPlain, lines, None, vec![]) {
                return Ok(vec![l]);
            }
        }
        Ok(vec![])
    }
    /// A set that grew sources after `fetch` cached it (YouTube's own arrive after):
    /// swap it in, so replays keep them.
    pub fn replace_cached(&self, video_id: &str, set: std::sync::Arc<LyricsSet>) {
        let mut recent = self.recent.lock().unwrap();
        if let Some(slot) = recent.iter_mut().find(|(id, _)| id == video_id) {
            slot.1 = set;
        }
    }
}

pub const LOCALTOOLS_API: &str = "https://api-tool.ariasdev.id";

/// Snapshot of an async lyrics-sync job on `api-tool.ariasdev.id`.
#[derive(Clone, Debug)]
pub struct SyncJobStatus {
    pub status: String,
    pub progress: u8,
    pub error: Option<String>,
    pub lrc: Option<String>,
}

/// Checks the shared S3 cache on `api-tool.ariasdev.id` for already-synced lyrics.
pub async fn fetch_localtools_sync(
    http: &reqwest::Client,
    video_id: &str,
    _plain_lyrics: Option<&str>,
    _title: &str,
    _artist: &str,
    duration_s: Option<u32>,
) -> Option<Lyrics> {
    let song_ms = duration_s.map_or(0, |s| s.saturating_mul(1000) as i32);
    let get_url = format!("{LOCALTOOLS_API}/api/v1/lyrics/{video_id}");
    let resp = http.get(&get_url).timeout(Duration::from_secs(6)).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json = resp.json::<Value>().await.ok()?;
    let lrc = json["lrc"].as_str()?;
    let lines = parse_lrc(lrc, song_ms);
    if lines.is_empty() {
        return None;
    }
    log::info!("lyrics: S3 cache hit from api-tool.ariasdev.id for {video_id}");
    Lyrics::new(Provider::LocalToolsSynced, lines, None, Vec::new())
}

fn parse_sync_job(json: &Value) -> SyncJobStatus {
    SyncJobStatus {
        status: json["status"].as_str().unwrap_or("unknown").to_owned(),
        progress: json["progress"].as_u64().unwrap_or(0).min(100) as u8,
        error: json["error"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
        lrc: json["lrc"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
    }
}

/// Starts (or joins) a Whisper lyrics-sync job on `api-tool.ariasdev.id`.
pub async fn start_localtools_sync(
    http: &reqwest::Client,
    video_id: &str,
    plain_lyrics: Option<&str>,
    title: &str,
    artist: &str,
    duration_ms: Option<u64>,
    force: bool,
) -> Result<SyncJobStatus, String> {
    let sync_url = format!("{LOCALTOOLS_API}/api/v1/lyrics/sync");
    let body = serde_json::json!({
        "video_id": video_id,
        "plain_lyrics": plain_lyrics,
        "title": title,
        "artist": artist,
        "duration_ms": duration_ms,
        "force": force,
    });
    let resp = http
        .post(&sync_url)
        .json(&body)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Gagal terhubung ke api-tool.ariasdev.id: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("Server error {status}: {text}"));
    }
    let json = resp
        .json::<Value>()
        .await
        .map_err(|e| format!("Respons tidak valid: {e}"))?;
    Ok(parse_sync_job(&json))
}

/// Polls the live status & percentage of a lyrics-sync job on `api-tool.ariasdev.id`.
pub async fn poll_localtools_sync(
    http: &reqwest::Client,
    video_id: &str,
) -> Result<SyncJobStatus, String> {
    let url = format!("{LOCALTOOLS_API}/api/v1/lyrics/status/{video_id}");
    let resp = http
        .get(&url)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("Gagal cek status sync: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("Status error {status}: {text}"));
    }
    let json = resp
        .json::<Value>()
        .await
        .map_err(|e| format!("Respons status tidak valid: {e}"))?;
    Ok(parse_sync_job(&json))
}

#[cfg(test)]
mod tests;
