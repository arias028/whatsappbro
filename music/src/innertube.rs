//! Direct InnerTube `/player` call using the visionOS client.
//!
//! As of Oct 2026 this client returns plain (unciphered) stream URLs that need neither
//! signature deobfuscation nor a PO token, and googlevideo serves every byte range for
//! them; the web clients' streams need a PO token or get cut off after 1 MiB, so this
//! is the path for everyone except signed-in Premium accounts (see `webmusic.rs`).
//! Mirrors yt-dlp's `visionos` client definition; update together if YouTube changes it.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const ANDROID_VR_UA: &str = "com.google.android.apps.youtube.vr.pico/1.73.21 (Linux; U; Android 10; A8110 Build/QKQ1) gzip";
const IOS_UA: &str = "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)";
const TVHTML5_UA: &str = "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/Version";

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum PlayerClient {
    VisionOs,
    AndroidVr,
    Ios,
    TvHtml5,
}

const CLIENT_ORDER: [PlayerClient; 4] = [
    PlayerClient::VisionOs,
    PlayerClient::AndroidVr,
    PlayerClient::Ios,
    PlayerClient::TvHtml5,
];
const CLIENT_COOLDOWN: Duration = Duration::from_secs(10 * 60);

static CLIENT_STATE: LazyLock<Mutex<ClientState>> = LazyLock::new(|| Mutex::new(ClientState::default()));

#[derive(Default)]
struct ClientState {
    last_ok: Option<PlayerClient>,
    failed_at: HashMap<PlayerClient, Instant>,
}

impl PlayerClient {
    fn ua(self) -> &'static str {
        match self {
            Self::VisionOs => UA,
            Self::AndroidVr => ANDROID_VR_UA,
            Self::Ios => IOS_UA,
            Self::TvHtml5 => TVHTML5_UA,
        }
    }

    fn header_name(self) -> &'static str {
        match self {
            Self::VisionOs => "101",
            Self::AndroidVr => "28",
            Self::Ios => "5",
            Self::TvHtml5 => "7",
        }
    }

    fn version(self) -> &'static str {
        match self {
            Self::VisionOs => "1.02",
            Self::AndroidVr => "1.73.21",
            Self::Ios => "20.10.4",
            Self::TvHtml5 => "7.20250319.10.00",
        }
    }

    fn client_json(self, visitor_data: &str) -> Value {
        match self {
            Self::VisionOs => json!({
                "clientName": "VISIONOS",
                "clientVersion": self.version(),
                "deviceMake": "Apple",
                "deviceModel": "RealityDevice17,1",
                "userAgent": self.ua(),
                "osName": "visionOS",
                "osVersion": "26.5.23O471",
                "hl": "en",
                "gl": "US",
                "visitorData": visitor_data,
            }),
            Self::AndroidVr => json!({
                "clientName": "ANDROID_VR",
                "clientVersion": self.version(),
                "deviceMake": "Pico",
                "deviceModel": "A8110",
                "userAgent": self.ua(),
                "osName": "Android",
                "osVersion": "10",
                "androidSdkVersion": 29,
                "hl": "en",
                "gl": "US",
                "visitorData": visitor_data,
            }),
            Self::Ios => json!({
                "clientName": "IOS",
                "clientVersion": self.version(),
                "deviceMake": "Apple",
                "deviceModel": "iPhone16,2",
                "userAgent": self.ua(),
                "osName": "iPhone",
                "osVersion": "18.3.2.22D82",
                "hl": "en",
                "gl": "US",
                "visitorData": visitor_data,
            }),
            Self::TvHtml5 => json!({
                "clientName": "TVHTML5",
                "clientVersion": self.version(),
                "userAgent": self.ua(),
                "hl": "en",
                "gl": "US",
                "visitorData": visitor_data,
            }),
        }
    }
}

fn client_order() -> Vec<PlayerClient> {
    let now = Instant::now();
    let mut state = CLIENT_STATE.lock().unwrap();
    state.failed_at.retain(|_, t| now.duration_since(*t) < CLIENT_COOLDOWN);
    let mut ready = Vec::with_capacity(CLIENT_ORDER.len());
    let mut cooled = Vec::new();
    if let Some(last) = state.last_ok
        && !state.failed_at.contains_key(&last)
    {
        ready.push(last);
    }
    for c in CLIENT_ORDER {
        if ready.contains(&c) {
            continue;
        }
        if state.failed_at.contains_key(&c) {
            cooled.push(c);
        } else {
            ready.push(c);
        }
    }
    ready.extend(cooled);
    ready
}

fn mark_client_ok(client: PlayerClient) {
    let mut state = CLIENT_STATE.lock().unwrap();
    state.last_ok = Some(client);
    state.failed_at.remove(&client);
}

fn mark_client_failed(client: PlayerClient) {
    let mut state = CLIENT_STATE.lock().unwrap();
    state.failed_at.insert(client, Instant::now());
}

pub struct Stream {
    pub url: String,
    pub size: u64,
    pub duration_ms: u64,
    /// dB above YouTube's -14 LUFS loudness target (positive = louder).
    pub loudness_db: Option<f32>,
    /// Opus in WebM; otherwise AAC in MP4.
    pub opus: bool,
    pub user_agent: String,
}

/// A format's loudness relative to YouTube's target, falling back to the track-level
/// figure in `playerConfig.audioConfig`.
pub fn loudness(resp: &Value, format: &Value) -> Option<f32> {
    format["loudnessDb"].as_f64().map(|v| v as f32).or_else(|| {
        let a = &resp["playerConfig"]["audioConfig"];
        let track = a["trackAbsoluteLoudnessLkfs"].as_f64().or_else(|| a["perceptualLoudnessDb"].as_f64())?;
        Some((track - a["loudnessTargetLkfs"].as_f64().unwrap_or(-14.0)) as f32)
    })
}

/// The Android VR client's queue for an album's playlist (`OLAK5uy_…`). Unlike the web
/// clients, which list a track's music video when it has one, it lists the album's songs.
/// Needs no sign-in or PO token. Mirrors Morphe's "Play albums songs" patch
/// (github.com/MorpheApp/morphe-patches, `PlaylistRequest.java`); update together.
pub async fn album_queue(http: &reqwest::Client, playlist_id: &str) -> anyhow::Result<Value> {
    const VERSION: &str = "1.73.21";
    let body = json!({
        "context": {"client": {
            "clientName": "ANDROID_VR",
            "clientVersion": VERSION,
            "deviceMake": "Pico",
            "deviceModel": "A8110",
            "osName": "Android",
            "osVersion": "10",
            "androidSdkVersion": 29,
            // English, so the playlist's title says "Album - …".
            "hl": "en",
            "gl": "US",
        }},
        "playlistId": playlist_id,
        "contentCheckOk": true,
        "racyCheckOk": true,
    });
    Ok(http
        .post("https://youtubei.googleapis.com/youtubei/v1/next?prettyPrint=false")
        .header("User-Agent", format!("com.google.android.apps.youtube.vr.pico/{VERSION} (Linux; U; Android 10; A8110 Build/QKQ1) gzip"))
        .header("X-YouTube-Client-Name", "28")
        .header("X-YouTube-Client-Version", VERSION)
        .timeout(std::time::Duration::from_secs(8))
        .json(&body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}

/// `opus`: Opus (itag 251, about 130-160 kbps) when the song has it, else AAC.
/// Falls back across InnerTube clients (`VISIONOS`, `ANDROID_VR`, `IOS`, `TVHTML5`)
/// with per-client cooldowns (matching ArchiveTune's `buildStreamClientOrder`).
pub async fn audio_stream(http: &reqwest::Client, video_id: &str, visitor_data: &str, opus: bool) -> anyhow::Result<Stream> {
    let itags: &[u64] = if opus { &[251, 140, 139] } else { &[140, 139] };
    let mut last_err = None;
    for client in client_order() {
        let resp = match player_with(http, client, video_id, visitor_data).await {
            Ok(resp) => resp,
            Err(e) => {
                mark_client_failed(client);
                last_err = Some(e);
                continue;
            }
        };
        let formats = resp["streamingData"]["adaptiveFormats"].as_array().map(Vec::as_slice).unwrap_or_default();
        if let Some(stream) = itags.iter().find_map(|itag| {
            let f = formats.iter().find(|f| f["itag"] == *itag)?;
            log::info!("{client:?}: {video_id} itag {itag} ({} kbps)", f["averageBitrate"].as_u64().or(f["bitrate"].as_u64()).unwrap_or(0) / 1000);
            Some(Stream {
                url: f["url"].as_str()?.to_owned(),
                size: f["contentLength"].as_str()?.parse().ok()?,
                duration_ms: f["approxDurationMs"].as_str().and_then(|d| d.parse().ok()).unwrap_or(0),
                loudness_db: loudness(&resp, f),
                opus: *itag == 251,
                user_agent: client.ua().to_owned(),
            })
        }) {
            mark_client_ok(client);
            return Ok(stream);
        }
        mark_client_failed(client);
        last_err = Some(anyhow::anyhow!("no unciphered audio stream in {client:?} player response"));
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("all InnerTube clients failed")))
}

/// The AAC stream as HLS segments: what plays where YouTube cuts the visionOS player's
/// progressive URLs off at 1 MiB without a PO token (see `hls.rs`).
pub struct HlsStream {
    /// Each segment's start (s) and URL.
    pub segments: Vec<(f64, String)>,
    pub duration_ms: u64,
    pub loudness_db: Option<f32>,
}

/// HLS audio: itag 234, the AAC-LC of itag 140. (233, HE-AAC, needs SBR, which
/// Symphonia's decoder doesn't do.)
pub async fn hls_audio(http: &reqwest::Client, video_id: &str, visitor_data: &str) -> anyhow::Result<HlsStream> {
    let resp = player_with(http, PlayerClient::VisionOs, video_id, visitor_data).await?;
    let master_url = resp["streamingData"]["hlsManifestUrl"].as_str().ok_or_else(|| anyhow::anyhow!("no HLS manifest in visionOS player response"))?;
    let get = |url: String| async move {
        let r = http.get(url).header("User-Agent", UA).timeout(std::time::Duration::from_secs(8)).send().await?.error_for_status()?;
        anyhow::Ok(r.text().await?)
    };
    let master = get(master_url.to_owned()).await?;
    let media_url = hls_audio_playlist(&master, "234").ok_or_else(|| anyhow::anyhow!("no AAC audio (234) in the HLS manifest"))?;
    let (segments, listed) = hls_segments(&get(media_url).await?);
    anyhow::ensure!(!segments.is_empty(), "empty HLS audio playlist");
    let formats = resp["streamingData"]["adaptiveFormats"].as_array().map(Vec::as_slice).unwrap_or_default();
    let aac = formats.iter().find(|f| f["itag"] == 140);
    let duration_ms = aac.and_then(|f| f["approxDurationMs"].as_str()?.parse().ok()).unwrap_or((listed * 1000.0) as u64);
    log::info!("visionOS: {video_id} HLS itag 234 ({} segments)", segments.len());
    Ok(HlsStream { segments, duration_ms, loudness_db: loudness(&resp, aac.unwrap_or(&Value::Null)) })
}

/// The URI of an HLS master playlist's audio rendition in `group`.
fn hls_audio_playlist(master: &str, group: &str) -> Option<String> {
    let group = format!("GROUP-ID=\"{group}\"");
    master.lines().filter(|l| l.starts_with("#EXT-X-MEDIA:") && l.contains("TYPE=AUDIO") && l.contains(&group)).find_map(|l| {
        let uri = &l[l.find("URI=\"")? + 5..];
        Some(uri[..uri.find('"')?].to_owned())
    })
}

/// A media playlist's segments, each one's start (s, the `#EXTINF` durations before it)
/// and URL, and their length in all.
fn hls_segments(media: &str) -> (Vec<(f64, String)>, f64) {
    let (mut out, mut at, mut dur) = (Vec::new(), 0.0, 0.0);
    for line in media.lines().map(str::trim) {
        if let Some(d) = line.strip_prefix("#EXTINF:") {
            dur = d.split(',').next().and_then(|d| d.trim().parse().ok()).unwrap_or(0.0);
        } else if !line.is_empty() && !line.starts_with('#') {
            out.push((at, line.to_owned()));
            at += dur;
            dur = 0.0;
        }
    }
    (out, at)
}

/// A video's H.264 in fragmented MP4, the only video this app decodes.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoStream {
    pub url: String,
    pub width: u32,
    pub height: u32,
    /// Last byte of the header.
    pub init_end: u64,
    /// First and last byte of the fragment index.
    pub index: (u64, u64),
}

/// The best of `formats` at most `max_height` tall. Of two as tall, the lower frame rate:
/// a 60 fps video takes twice the decoding, which 720p already can't keep up with.
fn pick_video(formats: &[Value], max_height: u64) -> Option<VideoStream> {
    let range = |v: &Value| Some((v["start"].as_str()?.parse().ok()?, v["end"].as_str()?.parse().ok()?));
    formats
        .iter()
        .filter(|f| f["mimeType"].as_str().is_some_and(|m| m.starts_with("video/mp4") && m.contains("avc1")))
        .filter(|f| f["height"].as_u64().is_some_and(|h| h <= max_height))
        .max_by_key(|f| (f["height"].as_u64(), std::cmp::Reverse(f["fps"].as_u64())))
        .and_then(|f| {
            let (_, init_end) = range(&f["initRange"])?;
            Some(VideoStream { url: f["url"].as_str()?.to_owned(), width: f["width"].as_u64()? as u32, height: f["height"].as_u64()? as u32, init_end, index: range(&f["indexRange"])? })
        })
}

pub async fn video_stream(http: &reqwest::Client, video_id: &str, visitor_data: &str, max_height: u64) -> anyhow::Result<VideoStream> {
    let resp = player_with(http, PlayerClient::VisionOs, video_id, visitor_data).await?;
    let formats = resp["streamingData"]["adaptiveFormats"].as_array().map(Vec::as_slice).unwrap_or_default();
    pick_video(formats, max_height).ok_or_else(|| anyhow::anyhow!("no H.264 video in visionOS player response"))
}

async fn player_with(http: &reqwest::Client, client: PlayerClient, video_id: &str, visitor_data: &str) -> anyhow::Result<Value> {
    let body = json!({
        "context": {"client": client.client_json(visitor_data)},
        "videoId": video_id,
        "contentCheckOk": true,
        "racyCheckOk": true,
    });
    let resp: Value = http
        .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
        .header("User-Agent", client.ua())
        .header("X-YouTube-Client-Name", client.header_name())
        .header("X-YouTube-Client-Version", client.version())
        .header("X-Goog-Visitor-Id", visitor_data)
        .header("Origin", "https://www.youtube.com")
        .timeout(std::time::Duration::from_secs(8))
        .json(&body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let status = &resp["playabilityStatus"];
    if status["status"] != "OK" {
        return Err(Refused {
            status: status["status"].as_str().unwrap_or("UNPLAYABLE").to_owned(),
            reason: status["reason"].as_str().unwrap_or("no reason given").to_owned(),
        }
        .into());
    }
    Ok(resp)
}

/// The player's `playabilityStatus` when it won't play the video: `status` is
/// LOGIN_REQUIRED, UNPLAYABLE, ERROR and so on, `reason` the words it gives.
#[derive(Debug)]
pub struct Refused {
    pub status: String,
    pub reason: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.status, self.reason)
    }
}

impl std::error::Error for Refused {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_is_the_tallest_h264_within_the_limit() {
        let format = |itag: u64, mime: &str, height: u64| json!({"itag": itag, "mimeType": mime, "height": height, "width": height * 16 / 9, "url": format!("u{itag}"), "initRange": {"start": "0", "end": "740"}, "indexRange": {"start": "741", "end": "2000"}});
        let formats = [format(137, "video/mp4; codecs=\"avc1.640028\"", 1080), format(136, "video/mp4; codecs=\"avc1.4D401F\"", 720), format(135, "video/mp4; codecs=\"avc1.4D401E\"", 480), format(247, "video/webm; codecs=\"vp9\"", 720), format(398, "video/mp4; codecs=\"av01.0.05M.08\"", 720)];
        let v = pick_video(&formats, 720).unwrap();
        assert_eq!((v.url.as_str(), v.height, v.init_end, v.index), ("u136", 720, 740, (741, 2000)));
        assert_eq!(pick_video(&formats, 480).unwrap().url, "u135");
        assert_eq!(pick_video(&formats, 100), None);
        assert_eq!(pick_video(&formats[3..], 1080), None);
        // The 30 fps one of the same height, whichever comes first.
        let at = |itag: u64, fps: u64| {
            let mut f = format(itag, "video/mp4; codecs=\"avc1.4D401F\"", 720);
            f["fps"] = json!(fps);
            f
        };
        assert_eq!(pick_video(&[at(298, 60), at(136, 30)], 720).unwrap().url, "u136");
        assert_eq!(pick_video(&[at(136, 30), at(298, 60)], 720).unwrap().url, "u136");
    }
}
