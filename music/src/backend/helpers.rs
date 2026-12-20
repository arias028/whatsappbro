use super::*;

pub(super) fn reports_plays() -> bool {
    std::env::var_os("YTM_BACKGROUND").is_none() || std::env::var_os("YTM_REPORT_PLAYS").is_some()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Source {
    VisionOs,
    /// The visionOS player's HLS segments: where its file URLs are cut off at 1 MiB.
    VisionOsHls,
    WebMusic,
    /// An RSS podcast episode's file, which the web player finds without Premium.
    Feed,
    YtDlp,
    /// The file stream behind a bot-check refusal: its 403s are the backup stream's cue.
    YtDlpAfterBotCheck,
    /// Safari's HLS, the backup stream: AAC in MPEG-TS video segments.
    SafariHls,
    /// The listener's own addon server (see `hires`).
    HiRes,
    /// A music provider (see `providers`): Monochrome or JioSaavn.
    Provider,
}

pub(super) async fn playback_decoder(shared: Arc<Shared>, at: std::time::Duration) -> anyhow::Result<crate::audio::TrackDecoder> {
    // Reading the container header blocks on the download. Mid-song starts
    // also need the seekable decoder, which waits for every fragment header.
    tokio::task::spawn_blocking(move || {
        let seek = !at.is_zero();
        let mut decoder = stream::decoder(shared, seek)?;
        if seek {
            rodio::Source::try_seek(&mut decoder, at).map_err(|e| anyhow::anyhow!("seek: {e}"))?;
        }
        Ok(decoder)
    }).await?
}

pub(super) enum Found {
    Saved(Arc<Shared>),
    Url(Source, ResolvedStream),
}

/// The music sources a song can play from before YouTube, as Settings › Music sources
/// orders them. The first one that has the song plays its own copy; when none does,
/// YouTube plays as usual.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicSource {
    /// The listener's Bitchord addon servers, shared as links (see `hires`).
    Addons,
    /// Monochrome-format servers the listener added (see `providers::Monochrome`).
    MonoServers,
    /// Monochrome's own track streamer, which needs no setup.
    Monochrome,
    /// JioSaavn's catalog, AAC up to 320 kbps.
    JioSaavn,
    /// YouTube Music itself: the fallback everything ends at.
    Youtube,
}

impl MusicSource {
    pub const ALL: [MusicSource; 5] = [Self::Addons, Self::MonoServers, Self::Monochrome, Self::JioSaavn, Self::Youtube];

    /// The row's saved key.
    pub fn key(self) -> &'static str {
        match self {
            Self::Addons => "addons",
            Self::MonoServers => "mono_servers",
            Self::Monochrome => "mono",
            Self::JioSaavn => "jiosaavn",
            Self::Youtube => "youtube",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    /// The row's name, as Settings shows it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Addons => "MusicBro addons",
            Self::MonoServers => "Monochrome servers",
            Self::Monochrome => "Monochrome",
            Self::JioSaavn => "JioSaavn",
            Self::Youtube => "YouTube Music",
        }
    }
}

/// The order and switches a fresh install starts with: the addons on, Monochrome and
/// JioSaavn off until they're wanted, YouTube under everything.
pub const DEFAULT_SOURCES: [(MusicSource, bool); 5] =
    [(MusicSource::Addons, true), (MusicSource::MonoServers, false), (MusicSource::Monochrome, false), (MusicSource::JioSaavn, false), (MusicSource::Youtube, true)];

/// A provider's answer, as the playback pipeline takes it: their CDN takes byte ranges
/// by header, and the quality the player shows comes from the `Info` they build.
pub(super) fn provider_stream(found: providers::Found) -> ResolvedStream {
    ResolvedStream {
        media: stream::Media::File(found.url),
        starts: None,
        size: found.size,
        duration_ms: found.duration_ms,
        user_agent: found.user_agent.to_owned(),
        loudness_db: None,
        format: found.format,
        info: Some(found.info),
        ranging: stream::Ranging::Header,
        data: None,
        selection: Some(RefreshSelection::Provider(found.selection)),
    }
}

#[derive(Clone)]
pub(super) enum RefreshSelection {
    Provider(providers::Selection),
    Addon(hires::Selection),
}

pub(super) struct ResolvedStream {
    pub(super) media: stream::Media,
    /// HLS: each segment's start (s).
    pub(super) starts: Option<Vec<f64>>,
    /// Bytes (a file; 0 for segments).
    pub(super) size: u64,
    pub(super) duration_ms: u64,
    pub(super) user_agent: String,
    pub(super) loudness_db: Option<f32>,
    pub(super) format: stream::Format,
    /// What the player can say about a hi-res stream (codec, rate, depth, size).
    pub(super) info: Option<hires::Info>,
    /// How this source takes byte ranges.
    pub(super) ranging: stream::Ranging,
    /// Already-decoded audio (Dolby Atmos out of DASH): no download to run.
    pub(super) data: Option<Vec<u8>>,
    pub(super) selection: Option<RefreshSelection>,
}

impl ResolvedStream {
    /// A buffer laid out for this stream. `head_only`: a prefetch's.
    pub(super) fn buffer(&self, head_only: bool) -> Arc<Shared> {
        match (&self.starts, &self.media) {
            (Some(starts), _) => Shared::segmented(starts.clone(), self.duration_ms, self.loudness_db, head_only),
            (None, stream::Media::Feed(_)) => Shared::feed(self.size, self.duration_ms, head_only),
            (None, _) => Shared::new(self.size, self.duration_ms, self.loudness_db, self.format.clone(), self.info.clone(), head_only),
        }
    }

    /// For the log.
    pub(super) fn kind(&self) -> &'static str {
        match (&self.media, &self.format) {
            (stream::Media::Feed(_), _) => "podcast feed file",
            (_, stream::Format::Opus) => "Opus",
            _ => "AAC",
        }
    }
}

/// The anonymous visionOS player refused because the song needs an account:
/// age-restricted (LOGIN_REQUIRED) or Music Premium only.
pub(super) fn needs_account(e: &anyhow::Error) -> bool {
    let msg = e.to_string();
    msg.contains("LOGIN_REQUIRED") || msg.contains("Premium")
}

/// Whether YouTube's answer is the bot check the backup stream is for.
pub(super) fn bot_check(e: &anyhow::Error) -> bool {
    e.downcast_ref::<innertube::Refused>().is_some_and(|r| {
        r.status == "LOGIN_REQUIRED" && r.reason.to_ascii_lowercase().contains("not a bot")
    })
}

/// Whether a refreshed stream's segments fit the buffer. The download checks their
/// count. A Safari playlist can be cut differently each time, and each block holds
/// one segment's audio, so its start times must match too.
pub(super) fn same_segments(source: Source, old: Option<&[f64]>, new: Option<&[f64]>) -> bool {
    source != Source::SafariHls || old == new
}

/// The anonymous visionOS player says the video isn't there ("ERROR: This video is not
/// available"), which is also its answer for an episode of a podcast added by RSS.
/// Nothing in that answer tells the two apart.
#[cfg(test)]
pub(super) fn not_available(e: &anyhow::Error) -> bool {
    e.downcast_ref::<innertube::Refused>().is_some_and(|r| matches!(r.status.as_str(), "ERROR" | "UNPLAYABLE"))
}

/// Keep the signed-in release feed's order, using US charts and the user's home artists.
pub(super) fn popular_new_albums(albums: &[Card], ranked_artists: &[String], preferred_artists: &[String]) -> Vec<Card> {
    let chart_ids: std::collections::HashSet<&str> = ranked_artists.iter().chain(preferred_artists).map(String::as_str).collect();
    let mut seen = std::collections::HashSet::new();
    albums
        .iter()
        .filter(|album| album.links.iter().any(|a| a.id.as_deref().is_some_and(|id| chart_ids.contains(id))))
        .filter(|album| seen.insert(match &album.target {
            Target::Album(id) => id.as_str(),
            _ => album.title.as_str(),
        }))
        .take(16)
        .cloned()
        .collect()
}

/// iTunes' main genre for an artist, the way Mochy's `ListeningGenres` finds it:
/// the same name first, otherwise the top hit. YouTube never says what genre
/// anything is; Apple does.
pub(super) async fn itunes_genre(http: &reqwest::Client, name: &str) -> Option<String> {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("term", name.trim())
        .append_pair("media", "music")
        .append_pair("entity", "musicArtist")
        .append_pair("limit", "5")
        .finish();
    let body: serde_json::Value = http
        .get(format!("https://itunes.apple.com/search?{query}"))
        .header("User-Agent", "Mozilla/5.0")
        .timeout(std::time::Duration::from_secs(8))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    let results = body["results"].as_array()?;
    if results.is_empty() {
        return None;
    }
    let found = results
        .iter()
        .find(|r| r["artistName"].as_str().is_some_and(|a| a.trim().eq_ignore_ascii_case(name.trim())))
        .unwrap_or(&results[0]);
    found["primaryGenreName"].as_str().map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned)
}

/// A release card's year, as its subtitle spells it out ("Album • Artist • 2024").
pub(super) fn card_year(c: &Card) -> Option<u64> {
    c.subtitle.split([' ', '•', ',']).find_map(|t| t.trim().parse::<u64>().ok().filter(|y| (1950..=2100).contains(y)))
}

/// Whether `author` names one of the seed artists.
pub(super) fn authors_matches(artists: &[(String, String)], author: &str) -> bool {
    artists.iter().any(|(_, name)| name.eq_ignore_ascii_case(author))
}

/// Lists dealt out one item at a time — an artist at a time — up to `limit`, with
/// no doubles. Mochy's `ArtistVideos.interleave`.
pub(super) fn interleave<I: Iterator<Item = Card>>(lists: Vec<I>, limit: usize) -> Vec<Card> {
    let mut rows: Vec<std::collections::VecDeque<Card>> = lists.into_iter().map(|l| l.collect()).collect();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    while out.len() < limit && rows.iter().any(|r| !r.is_empty()) {
        for row in &mut rows {
            if out.len() >= limit {
                break;
            }
            if let Some(c) = row.pop_front() {
                let id = match &c.target {
                    Target::Album(i) | Target::Playlist(i) | Target::Artist(i) => Some(i.clone()),
                    Target::Song(t) => Some(t.id.clone()),
                };
                if id.map_or(true, |id| seen.insert(id)) {
                    out.push(c);
                }
            }
        }
    }
    out
}

/// "Episodes for later" is listed even when empty; hide it then.
pub(super) fn saved_playlist_visible(card: &Card) -> bool {
    card.target != Target::Playlist("SE".into()) || card.subtitle.split_whitespace().any(|w| w.parse::<u64>().is_ok_and(|n| n > 0))
}

pub fn compact(n: u64) -> String {
    if n < 1_000 {
        return n.to_string();
    }
    let units = [(1e3, "K"), (1e6, "M"), (1e9, "B")];
    // The unit the number rounds into: 999,950 is "1M", not "1000K".
    let mut at = match n {
        1_000..1_000_000 => 0,
        1_000_000..1_000_000_000 => 1,
        _ => 2,
    };
    let rounded = |at: usize| {
        let v = n as f64 / units[at].0;
        // "6M", not "6.0M"; three significant figures and up need no decimal.
        if v >= 99.95 { format!("{v:.0}") } else { format!("{v:.1}") }
    };
    let mut s = rounded(at);
    if at + 1 < units.len() && s.parse::<f64>().is_ok_and(|v| v >= 1000.0) {
        at += 1;
        s = rounded(at);
    }
    format!("{}{}", s.strip_suffix(".0").unwrap_or(&s), units[at].1)
}

// Larger art URL for the background / now-playing view. Only what can be fetched:
// Discord and the OS's own fetchers take a URL, and a local song's cover isn't one.
pub fn art_url(t: &Track) -> Option<String> {
    let u = model::pick(&t.thumbs, 120)?;
    (u.starts_with("https://") || u.starts_with("http://")).then(|| sized(u, 544))
}

/// The art for the background and the accent, wherever it comes from: a fetch, or a
/// local song's cover file (see `local.rs`).
pub fn art_uri(t: &Track) -> Option<String> {
    model::pick(&t.thumbs, 120).map(|u| sized(u, 544))
}

