//! Playback for WhatsApp GIFs, animated WebP and Lottie stickers, and downloaded media posters.
//!
//! Decoding runs off the UI thread. Photos, GIFs, and H.264 MP4 decode in-process;
//! other MP4 codecs use `ffmpeg` when available. Idle animations are removed
//! from memory, and a paused one keeps only its first frame, the poster, until
//! it plays.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{ColorImage, TextureHandle, TextureOptions};

/// Maximum frame width uploaded to the GPU.
const MAX_WIDTH: u32 = 320;
/// Maximum frames kept per animation.
const MAX_FRAMES: usize = 150;
/// Time an unseen animation remains decoded.
const IDLE: Duration = Duration::from_secs(20);
/// A playing animation not drawn within this window has left the viewport.
const VISIBLE: Duration = Duration::from_millis(500);
/// Maximum concurrent full-animation decoders.
const MAX_DECODERS: usize = 4;
/// Separate fast-lane pool for 1-frame posters so first frames never wait
/// behind multi-second full animation decodes.
const MAX_POSTER_DECODERS: usize = 8;
/// Bound source pixels before either poster decoder allocates its full canvas.
const MAX_IMAGE_SIDE: u32 = 4096;
/// Encoded sources and each image decoder use at most this allocation allowance.
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// Global texture-frame budget. Least-recently-used animations are removed first.
const MAX_RESIDENT_FRAMES: usize = 1200;

static DECODING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static POSTER_DECODING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Guard for one decoder slot.
struct DecodeSlot {
    poster: bool,
}

impl Drop for DecodeSlot {
    fn drop(&mut self) {
        let counter = if self.poster {
            &POSTER_DECODING
        } else {
            &DECODING
        };
        counter.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

struct Decoded {
    frames: Vec<(ColorImage, Duration)>,
}

struct Playing {
    frames: Vec<(TextureHandle, Duration)>,
    total: Duration,
    started: Instant,
    last_drawn: Instant,
    animating: bool,
    /// The last pass that drew it playing. A paused draw of the same file in
    /// another place, such as a chat bubble behind the sticker viewer, must
    /// not restart it from the first frame on every pass.
    played_in: u64,
    /// Whether every frame is decoded. Paused animations can fall back to
    /// their poster under the shared budget; playing visible animations keep
    /// their frames until they leave the viewport.
    complete: bool,
    /// A decode of every frame is running for this poster.
    upgrading: bool,
}

enum Entry {
    Decoding,
    Failed,
    Ready(Playing),
}

/// Resident animations plus the bookkeeping the eviction sweep needs.
#[derive(Default)]
struct Animations {
    entries: HashMap<PathBuf, Entry>,
    /// Paths a sweep found idle. A `frame` call for the path clears the mark,
    /// so only an animation that misses a whole sweep interval undrawn is
    /// evicted.
    idle: HashSet<PathBuf>,
    /// When the eviction sweep last ran.
    last_sweep: Option<Instant>,
}

#[derive(Clone, Default)]
struct Cache(Arc<Mutex<Animations>>);

/// Result returned by a decoder thread, and whether it holds every frame
/// rather than only the poster.
type Delivery = (PathBuf, Option<Decoded>, bool);

/// Decoded frames waiting for texture upload.
#[derive(Clone, Default)]
struct Inbox(Arc<Mutex<Vec<Delivery>>>);

fn cache(ctx: &egui::Context) -> Cache {
    cache_for(ctx, egui::Id::new("default"))
}

fn cache_for(ctx: &egui::Context, scope: egui::Id) -> Cache {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Cache>(egui::Id::new(("animations", scope)))
            .clone()
    })
}

#[cfg(test)]
fn inbox(ctx: &egui::Context) -> Inbox {
    inbox_for(ctx, egui::Id::new("default"))
}

fn inbox_for(ctx: &egui::Context, scope: egui::Id) -> Inbox {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Inbox>(egui::Id::new(("animation-inbox", scope)))
            .clone()
    })
}

/// Current display state for a media file.
pub enum Frame {
    /// Current animation frame.
    Ready(TextureHandle),
    /// Decode in progress; show the poster.
    Pending,
    /// Unsupported in-app; show the poster and allow opening the file.
    Unavailable,
}

/// Returns the current frame, starting decoding when needed.
///
/// A visible but paused animation returns its first frame without scheduling
/// another repaint. This keeps animated media idle until playback is wanted.
pub fn frame(ui: &egui::Ui, path: &Path, rect: egui::Rect, animate: bool) -> Frame {
    frame_with_cache(ui, path, rect, animate, egui::Id::new("default"))
}

/// Returns an animation frame from a separate cache.
pub fn frame_with_cache(
    ui: &egui::Ui,
    path: &Path,
    rect: egui::Rect,
    animate: bool,
    scope: egui::Id,
) -> Frame {
    frame_inner(ui, path, rect, animate, scope)
}

fn frame_inner(
    ui: &egui::Ui,
    path: &Path,
    rect: egui::Rect,
    animate: bool,
    scope: egui::Id,
) -> Frame {
    // ScrollArea still lays out clipped rows. They must neither start decoders
    // nor keep the window repainting while their pixels are off screen.
    if !ui.is_rect_visible(rect) {
        return Frame::Pending;
    }
    let ctx = ui.ctx();
    let cache = cache_for(ctx, scope);
    let inbox = inbox_for(ctx, scope);
    // Upload decoded frames on the UI thread. Deliver every 1-frame poster at
    // once so stickers never stall on a placeholder, and pace full multi-frame
    // texture uploads to at most one animation per frame to prevent GPU hitches.
    let arrived: Vec<Delivery> = {
        let mut queue = inbox.0.lock().unwrap_or_else(|p| p.into_inner());
        let mut take = Vec::with_capacity(queue.len());
        let mut defer = Vec::new();
        let mut full_taken = false;
        for item in queue.drain(..) {
            if item.2 && full_taken {
                defer.push(item);
            } else {
                if item.2 {
                    full_taken = true;
                }
                take.push(item);
            }
        }
        if !defer.is_empty() {
            *queue = defer;
            ctx.request_repaint();
        }
        take
    };
    let mut animations = cache.0.lock().unwrap_or_else(|p| p.into_inner());
    let uploaded = !arrived.is_empty();
    for (arrived_path, decoded, complete) in arrived {
        let entry = match decoded {
            Some(_)
                if !complete
                    && matches!(
                        animations.entries.get(&arrived_path),
                        Some(Entry::Ready(playing)) if playing.complete
                    ) =>
            {
                // Every frame is already here; a late poster adds nothing.
                continue;
            }
            Some(decoded) if !decoded.frames.is_empty() => {
                let mut total = Duration::ZERO;
                let frames: Vec<_> = decoded
                    .frames
                    .into_iter()
                    .enumerate()
                    .map(|(index, (image, delay))| {
                        total += delay;
                        let name = format!("{}#{index}", arrived_path.display());
                        (ctx.load_texture(name, image, TextureOptions::LINEAR), delay)
                    })
                    .collect();
                let animating = complete && frames.len() > 1;
                Entry::Ready(Playing {
                    frames,
                    total: total.max(Duration::from_millis(50)),
                    started: Instant::now(),
                    last_drawn: Instant::now(),
                    animating,
                    played_in: 0,
                    complete,
                    upgrading: false,
                })
            }
            _ => match animations.entries.get_mut(&arrived_path) {
                // A poster whose other frames failed stays a still picture
                // instead of asking again on every frame.
                Some(Entry::Ready(playing)) => {
                    playing.upgrading = false;
                    playing.complete = true;
                    continue;
                }
                _ => Entry::Failed,
            },
        };
        animations.entries.insert(arrived_path, entry);
    }
    let now = Instant::now();
    // Refresh the animation being drawn before the sweep: its own `frame` call
    // is the only proof that it is on screen, and a sibling drawn later in this
    // same pass has not had that chance yet.
    if let Some(Entry::Ready(playing)) = animations.entries.get_mut(path) {
        playing.last_drawn = now;
    }
    animations.idle.remove(path);
    // Eviction is rate limited to one sweep per `IDLE` instead of running
    // inside every `frame` call, and a sweep only marks what it finds idle.
    // With vsync off and event-driven repaints a visible, paused animation can
    // sit longer than `IDLE` without being drawn, so a sweep cannot tell "off
    // screen" from "not visited yet in this pass": evicting either would
    // re-decode media that is still on screen and flash the poster. The mark
    // is cleared by the next `frame` call for the path, so only an animation
    // that misses a whole sweep interval undrawn is evicted. That trades up to
    // one extra `IDLE` of resident frames for a stable poster while the media
    // is visible.
    if animations
        .last_sweep
        .is_none_or(|last| now.duration_since(last) >= IDLE)
    {
        animations.last_sweep = Some(now);
        let previously_idle = std::mem::take(&mut animations.idle);
        let mut idle = HashSet::new();
        animations.entries.retain(|entry_path, entry| match entry {
            Entry::Ready(playing) if now.duration_since(playing.last_drawn) >= IDLE => {
                if previously_idle.contains(entry_path) {
                    false
                } else {
                    idle.insert(entry_path.clone());
                    true
                }
            }
            _ => true,
        });
        animations.idle = idle;
        enforce_budget(&mut animations, path, now);
    } else if uploaded {
        // New frames can exceed the budget between sweeps.
        enforce_budget(&mut animations, path, now);
    }
    match animations.entries.get_mut(path) {
        Some(Entry::Ready(playing)) => {
            let pass = ctx.cumulative_frame_nr();
            if !animate {
                if playing.played_in + 1 < pass {
                    playing.animating = false;
                }
                return Frame::Ready(playing.frames[0].0.clone());
            }
            playing.played_in = pass;
            if !playing.complete {
                // Keep showing the poster while the other frames decode.
                if !playing.upgrading {
                    match start_decode(ctx, &inbox, path, true) {
                        Start::Started => playing.upgrading = true,
                        Start::Busy => {
                            ctx.request_repaint_after(Duration::from_millis(150));
                        }
                        Start::Failed => playing.complete = true,
                    }
                }
                return Frame::Ready(playing.frames[0].0.clone());
            }
            if !playing.animating {
                playing.started = now;
                playing.animating = true;
            }
            let elapsed = now.duration_since(playing.started);
            let mut position =
                Duration::from_nanos((elapsed.as_nanos() % playing.total.as_nanos()) as u64);
            let mut chosen = 0;
            let mut until_next = Duration::from_millis(40);
            for (index, (_, delay)) in playing.frames.iter().enumerate() {
                if position < *delay {
                    chosen = index;
                    until_next = *delay - position;
                    break;
                }
                position -= *delay;
            }
            if playing.frames.len() > 1 {
                // The frame shown follows the clock, so a stepped sticker or
                // GIF skips frames rather than slowing down.
                crate::motion::request_frame_after(ctx, until_next.max(Duration::from_millis(10)));
            }
            Frame::Ready(playing.frames[chosen].0.clone())
        }
        Some(Entry::Decoding) => Frame::Pending,
        Some(Entry::Failed) => Frame::Unavailable,
        // Always decode a 1-frame poster first on the fast lane so stickers
        // appear on screen within milliseconds instead of showing a blank box
        // while 150 frames decode; the Ready arm above immediately upgrades
        // visible animated entries to full playback in the background.
        None => match start_decode(ctx, &inbox, path, false) {
            Start::Started => {
                animations
                    .entries
                    .insert(path.to_path_buf(), Entry::Decoding);
                Frame::Pending
            }
            Start::Busy => {
                // Retry shortly when all decoder slots are busy.
                ctx.request_repaint_after(Duration::from_millis(60));
                Frame::Pending
            }
            Start::Failed => {
                animations.entries.insert(path.to_path_buf(), Entry::Failed);
                Frame::Unavailable
            }
        },
    }
}

/// Forgets what is known of `path`, a failure included, so the file there is
/// decoded afresh the next time it is drawn.
pub fn forget(ctx: &egui::Context, path: &Path) {
    let cache = cache(ctx);
    let mut animations = cache.0.lock().unwrap_or_else(|p| p.into_inner());
    animations.entries.remove(path);
    animations.idle.remove(path);
}

/// Drops everything a [`frame_with_cache`] scope holds. The idle sweep runs
/// only inside `frame`, so a scope whose only caller stopped drawing would
/// otherwise keep its textures. A decode still running delivers to the inbox
/// and is dropped by the next call, which is why a closed view calls this on
/// every pass. It takes two uncontended locks when there is nothing to drop.
pub fn release(ctx: &egui::Context, scope: egui::Id) {
    let cache = cache_for(ctx, scope);
    let inbox = inbox_for(ctx, scope);
    let mut animations = cache.0.lock().unwrap_or_else(|p| p.into_inner());
    animations.entries.clear();
    animations.idle.clear();
    inbox.0.lock().unwrap_or_else(|p| p.into_inner()).clear();
}

/// How many files a scope holds, with one placed there first when `seed`.
#[cfg(test)]
pub(crate) fn resident(ctx: &egui::Context, scope: egui::Id, seed: Option<&Path>) -> usize {
    let cache = cache_for(ctx, scope);
    let mut animations = cache.0.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(path) = seed {
        animations.entries.insert(path.to_path_buf(), Entry::Failed);
    }
    animations.entries.len()
}

/// Whether a decoder thread could be started.
enum Start {
    Started,
    /// Every decoder slot is taken; try again shortly.
    Busy,
    Failed,
}

/// Decodes `path` on a thread, every frame when `all` and otherwise only the
/// poster, and delivers the result to `inbox`.
fn start_decode(ctx: &egui::Context, inbox: &Inbox, path: &Path, all: bool) -> Start {
    let poster = !all;
    let (counter, max_slots) = if poster {
        (&POSTER_DECODING, MAX_POSTER_DECODERS)
    } else {
        (&DECODING, MAX_DECODERS)
    };
    if counter.load(std::sync::atomic::Ordering::Acquire) >= max_slots {
        return Start::Busy;
    }
    counter.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    let slot = DecodeSlot { poster };
    let file = path.to_path_buf();
    let ctx = ctx.clone();
    let inbox = inbox.clone();
    let limit = if all { MAX_FRAMES } else { 1 };
    let spawned = std::thread::Builder::new()
        .name("animation-decode".into())
        .spawn(move || {
            let _slot = slot;
            // Convert decoder panics to failed results.
            let decoded =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode(&file, limit)))
                    .unwrap_or(None);
            inbox
                .0
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((file, decoded, all));
            ctx.request_repaint();
        });
    if spawned.is_err() {
        return Start::Failed;
    }
    Start::Started
}

/// MP4 playback is always available because H.264 decodes in-process.
/// Whether a WebP file's header announces an animation, without decoding it.
/// The format requires an animated file to start with a VP8X chunk whose
/// flags carry the animation bit; the ANIM chunk itself can come after a
/// colour profile, far from the start.
pub fn webp_moves(head: &[u8]) -> bool {
    if head.len() < 12 || &head[0..4] != b"RIFF" || &head[8..12] != b"WEBP" {
        return false;
    }
    let flagged = head.len() >= 21 && &head[12..16] == b"VP8X" && head[20] & 0x02 != 0;
    flagged
        || head[..head.len().min(64)]
            .windows(4)
            .any(|window| window == b"ANIM")
}

pub fn can_play_video() -> bool {
    true
}

/// Whether `ffmpeg` is available for other MP4 codecs.
fn ffmpeg_present() -> bool {
    static KNOWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *KNOWN.get_or_init(|| {
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

/// Decodes up to `limit` frames.
fn decode(path: &Path, limit: usize) -> Option<Decoded> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "jpg" | "jpeg" | "png" => decode_still(path),
        "webp" if limit == 1 => {
            decode_image(path, &extension, limit).or_else(|| decode_still(path))
        }
        "webp" | "gif" => decode_image(path, &extension, limit),
        "was" => crate::lottie::decode(path, limit).map(|frames| Decoded { frames }),
        _ => decode_video(path, limit),
    }
}

/// Strict source dimensions plus a decoder allocation allowance, applied before decoding.
fn image_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_IMAGE_BYTES);
    limits
}

/// Read a bounded encoded source even if its file grows while it is being read.
fn image_source(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_IMAGE_BYTES).then_some(bytes)
}

/// Header parsing enforces dimensions before the image or WebP canvas is allocated.
fn image_reader(bytes: &[u8]) -> Option<image::ImageReader<std::io::Cursor<&[u8]>>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.limits(image_limits());
    Some(reader)
}

/// A downloaded photo's small poster, built on the decoder thread, never the UI thread.
fn decode_still(path: &Path) -> Option<Decoded> {
    use image::ImageDecoder;
    let bytes = image_source(path)?;
    let mut decoder = image_reader(&bytes)?.into_decoder().ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut limits = image_limits();
    limits.reserve(decoder.total_bytes()).ok()?;
    decoder.set_limits(limits).ok()?;
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    if image.width() > MAX_WIDTH || image.height() > MAX_WIDTH {
        image = image.thumbnail(MAX_WIDTH, MAX_WIDTH);
    }
    image.apply_orientation(orientation);
    let image = image.to_rgba8();
    Some(Decoded {
        frames: vec![(to_color_image(&image), Duration::ZERO)],
    })
}

/// Decodes animated GIF with the `image` crate.
fn decode_image(path: &Path, extension: &str, limit: usize) -> Option<Decoded> {
    use image::AnimationDecoder;
    if extension != "gif" {
        return decode_webp(path, limit);
    }
    let file = std::fs::File::open(path).ok()?;
    let reader = std::io::BufReader::new(file);
    let frames = image::codecs::gif::GifDecoder::new(reader)
        .ok()?
        .into_frames();
    let mut decoded = Vec::new();
    for frame in frames.take(limit) {
        let frame = frame.ok()?;
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let delay = Duration::from_millis(u64::from(numerator / denominator.max(1)).max(20));
        let image = frame.into_buffer();
        decoded.push((to_color_image(&image), delay));
    }
    Some(Decoded { frames: decoded })
}

/// Decodes animated WebP with libwebp. It returns complete canvas frames,
/// unlike the `image` decoder, which did not apply frame disposal correctly.
fn decode_webp(path: &Path, limit: usize) -> Option<Decoded> {
    let bytes = image_source(path)?;
    let announced = webp_moves(&bytes);
    // libwebp allocates its canvas in Decoder::new, so inspect with the
    // dimension-limited header reader first, including for animated files.
    image_reader(&bytes)?.into_dimensions().ok()?;
    let decoder = webp_animation::Decoder::new(&bytes).ok()?;
    let (width, height) = decoder.dimensions();
    let mut decoded = Vec::new();
    let mut previous = 0i64;
    // When the VP8X header already declares animation, a poster only needs
    // frame 0; otherwise probe a second frame to distinguish animation from still.
    let take_count = if limit == 1 && announced {
        1
    } else {
        limit.max(2)
    };
    for frame in decoder.into_iter().take(take_count) {
        let delay = (i64::from(frame.timestamp()) - previous).max(20) as u64;
        previous = i64::from(frame.timestamp());
        let color = rgba_to_color_image(width, height, frame.data(), limit == 1)?;
        decoded.push((color, Duration::from_millis(delay)));
    }
    // A single frame is a still for the static-image path, unless the file
    // announces an animation: callers draw such a file only through this
    // path, so its one frame shows here.
    if decoded.is_empty() || (decoded.len() < 2 && !announced) {
        return None;
    }
    decoded.truncate(limit);
    Some(Decoded { frames: decoded })
}

/// Fast zero-clone RGBA-to-ColorImage conversion with a tight 2×2 box-average
/// path for standard 512×512 WhatsApp stickers (`512×512 -> 256×256`).
fn rgba_to_color_image(width: u32, height: u32, raw: &[u8], bound_both: bool) -> Option<ColorImage> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if raw.len() < expected {
        return None;
    }
    let needs_scale = if bound_both {
        width > MAX_WIDTH || height > MAX_WIDTH
    } else {
        width > MAX_WIDTH
    };
    if !needs_scale {
        return Some(ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            &raw[..expected],
        ));
    }
    // Exact 2×2 box-average downsample when halving fits within `MAX_WIDTH`
    // (covers every standard 512×512 WhatsApp sticker, ~25× faster than resize).
    let half_w = (width / 2).max(1);
    let half_h = (height / 2).max(1);
    if half_w <= MAX_WIDTH && (!bound_both || half_h <= MAX_WIDTH) {
        let w = width as usize;
        let out_w = half_w as usize;
        let out_h = half_h as usize;
        let mut out = vec![0u8; out_w * out_h * 4];
        for y in 0..out_h {
            let row0 = (y * 2) * w * 4;
            let row1 = (y * 2 + 1).min(height as usize - 1) * w * 4;
            let dst_row = y * out_w * 4;
            for x in 0..out_w {
                let x0 = x * 2 * 4;
                let x1 = (x * 2 + 1).min(w - 1) * 4;
                let i00 = row0 + x0;
                let i10 = row0 + x1;
                let i01 = row1 + x0;
                let i11 = row1 + x1;
                let d = dst_row + x * 4;
                for c in 0..4 {
                    let sum = u32::from(raw[i00 + c])
                        + u32::from(raw[i10 + c])
                        + u32::from(raw[i01 + c])
                        + u32::from(raw[i11 + c]);
                    out[d + c] = ((sum + 2) >> 2) as u8;
                }
            }
        }
        return Some(ColorImage::from_rgba_unmultiplied([out_w, out_h], &out));
    }
    let image = image::RgbaImage::from_raw(width, height, raw[..expected].to_vec())?;
    let image = if bound_both {
        image::DynamicImage::ImageRgba8(image)
            .thumbnail(MAX_WIDTH, MAX_WIDTH)
            .to_rgba8()
    } else {
        image
    };
    Some(to_color_image(&image))
}

fn to_color_image(image: &image::RgbaImage) -> ColorImage {
    if image.width() > MAX_WIDTH {
        let height = (image.height() * MAX_WIDTH / image.width()).max(1);
        let resized = image::imageops::resize(
            image,
            MAX_WIDTH,
            height,
            image::imageops::FilterType::Triangle,
        );
        ColorImage::from_rgba_unmultiplied(
            [resized.width() as usize, resized.height() as usize],
            resized.as_raw(),
        )
    } else {
        ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        )
    }
}

/// Decodes MP4 to scaled RGBA frames with `ffmpeg`.
fn decode_video(path: &Path, limit: usize) -> Option<Decoded> {
    // Decode WhatsApp's H.264 MP4s in-process and use ffmpeg for other codecs.
    decode_mp4(path, limit).or_else(|| decode_with_ffmpeg(path, limit))
}

/// Decodes an MP4 video track in-process.
fn decode_mp4(path: &Path, limit: usize) -> Option<Decoded> {
    let file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    decode_mp4_from(std::io::BufReader::new(file), size, limit)
}

/// Decodes the video track of an MP4 of `size` bytes read from `reader`.
fn decode_mp4_from<R: std::io::Read + std::io::Seek>(
    reader: R,
    size: u64,
    limit: usize,
) -> Option<Decoded> {
    let mut mp4 = mp4::Mp4Reader::read_header(reader, size).ok()?;
    let (track_id, timescale, shift, end, sps, pps, count) = {
        let track = mp4
            .tracks()
            .values()
            .find(|track| track.track_type().ok() == Some(mp4::TrackType::Video))?;
        (
            track.track_id(),
            u64::from(track.timescale().max(1)),
            edit_shift(track) as i64,
            track.duration(),
            track.sequence_parameter_set().ok()?.to_vec(),
            track.picture_parameter_set().ok()?.to_vec(),
            track.sample_count(),
        )
    };
    let end = (end.as_nanos() * u128::from(timescale) / 1_000_000_000) as i64;
    // Flushing after every packet, the default, breaks streams with
    // B-frames: the decoder then gives up at the first one. Reordered frames
    // come out on their own and the rest with `flush_remaining`.
    let mut decoder = openh264::decoder::Decoder::with_api_config(
        openh264::OpenH264API::from_source(),
        openh264::decoder::DecoderConfig::new()
            .flush_after_decode(openh264::decoder::Flush::NoFlush),
    )
    .ok()?;
    let mut images = Vec::new();
    // Presentation times of the samples fed. H.264 returns frames in display
    // order, so sorting these lines them up with the images.
    let mut times: Vec<i64> = Vec::new();
    // Send parameter sets and samples to the decoder in Annex B format.
    let mut parameters = Vec::new();
    push_annex_b(&mut parameters, &sps);
    push_annex_b(&mut parameters, &pps);
    let _ = decoder.decode(&parameters);
    let mut truncated = false;
    for sample_id in 1..=count {
        if images.len() >= limit {
            truncated = true;
            break;
        }
        let Ok(Some(sample)) = mp4.read_sample(track_id, sample_id) else {
            break;
        };
        times.push(sample.start_time as i64 + i64::from(sample.rendering_offset));
        let mut annex_b = Vec::with_capacity(sample.bytes.len() + 16);
        avcc_to_annex_b(&mut annex_b, &sample.bytes);
        if let Ok(Some(yuv)) = decoder.decode(&annex_b)
            && let Some(image) = frame_of(&yuv)
        {
            images.push(image);
        }
    }
    if let Ok(rest) = decoder.flush_remaining() {
        for yuv in &rest {
            if images.len() >= limit {
                truncated = true;
                break;
            }
            if let Some(image) = frame_of(yuv) {
                images.push(image);
            }
        }
    }
    if images.is_empty() {
        return None;
    }
    times.sort_unstable();
    let delay = |ticks: i64| {
        Duration::from_millis(
            (u64::try_from(ticks.max(0)).unwrap_or(0) * 1000 / timescale).clamp(20, 1000),
        )
    };
    let mut frames = Vec::with_capacity(images.len());
    for (index, image) in images.into_iter().enumerate() {
        let delay = if let Some(next) = times.get(index + 1) {
            delay(next - times[index])
        } else if truncated {
            frames
                .last()
                .map_or(Duration::from_millis(20), |(_, delay)| *delay)
        } else {
            delay(end - (times[index] - shift))
        };
        frames.push((image, delay));
    }
    Some(Decoded { frames })
}

/// What an MP4 says about itself, with a picture from its start: what the
/// message sending it carries, so it shows as a video before it is downloaded.
pub(crate) struct Poster {
    /// A frame about a second in (openings are often black), scaled down.
    /// `None` when the codec is not one decoded in-process.
    pub picture: Option<image::RgbImage>,
    pub width: u32,
    pub height: u32,
    pub seconds: u32,
}

/// Reads the size, length, and a poster frame of the MP4 in `bytes`.
pub(crate) fn poster(bytes: &[u8]) -> Option<Poster> {
    let size = bytes.len() as u64;
    let mp4 = mp4::Mp4Reader::read_header(std::io::Cursor::new(bytes), size).ok()?;
    let track = mp4
        .tracks()
        .values()
        .find(|track| track.track_type().ok() == Some(mp4::TrackType::Video))?;
    let (width, height) = (u32::from(track.width()), u32::from(track.height()));
    let seconds = mp4.duration().as_secs_f64().round() as u32;
    // A second in, within what a sixty-frame clip costs to decode.
    let frames = (track.frame_rate().round() as usize).clamp(1, 60);
    let picture = decode_mp4_from(std::io::Cursor::new(bytes), size, frames)
        .and_then(|decoded| decoded.frames.into_iter().last())
        .and_then(|(frame, _)| {
            let [frame_width, frame_height] = frame.size;
            let rgb = frame
                .pixels
                .iter()
                .flat_map(|pixel| {
                    let [r, g, b, _] = pixel.to_srgba_unmultiplied();
                    [r, g, b]
                })
                .collect();
            image::RgbImage::from_raw(frame_width as u32, frame_height as u32, rgb)
        });
    (width > 0 && height > 0).then_some(Poster {
        picture,
        width,
        height,
        seconds,
    })
}

/// Frame `index` of a video (or its last, if shorter), for demo posters.
#[cfg(any(test, feature = "demo"))]
pub(crate) fn video_frame(path: &Path, index: usize) -> Option<ColorImage> {
    decode_video(path, index + 1)?
        .frames
        .pop()
        .map(|(image, _)| image)
}

/// Trims animations until the resident frames fit the budget, sparing the
/// one being drawn and any animation still playing on screen. Paused entries
/// lose their decoded frames; unseen entries are evicted.
fn enforce_budget(animations: &mut Animations, path: &Path, now: Instant) {
    let mut resident: usize = animations
        .entries
        .values()
        .map(|entry| match entry {
            Entry::Ready(playing) => playing.frames.len(),
            _ => 0,
        })
        .sum();
    while resident > MAX_RESIDENT_FRAMES {
        let victim = animations
            .entries
            .iter()
            .filter(|(entry_path, entry)| {
                entry_path.as_path() != path
                    && matches!(entry, Entry::Ready(playing)
                        if !playing.animating
                            || now.duration_since(playing.last_drawn) >= VISIBLE)
            })
            .min_by_key(|(entry_path, entry)| match entry {
                Entry::Ready(playing) => (
                    u8::from(!animations.idle.contains(*entry_path)),
                    u8::from(playing.animating),
                    playing.last_drawn,
                ),
                _ => (1, 1, now),
            })
            .map(|(entry_path, _)| entry_path.clone());
        let Some(victim) = victim else {
            break;
        };
        match animations.entries.get_mut(&victim) {
            Some(Entry::Ready(playing)) if !playing.animating && playing.frames.len() > 1 => {
                resident -= playing.frames.len() - 1;
                playing.total = playing.frames[0].1;
                playing.frames.truncate(1);
                playing.complete = false;
                playing.upgrading = false;
            }
            Some(Entry::Ready(playing)) => {
                resident -= playing.frames.len();
                animations.entries.remove(&victim);
            }
            _ => {
                animations.entries.remove(&victim);
            }
        }
    }
}

/// Converts and scales one decoded frame.
fn frame_of(yuv: &openh264::decoder::DecodedYUV<'_>) -> Option<ColorImage> {
    use openh264::formats::YUVSource;

    let (width, height) = yuv.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let mut rgba = vec![0u8; width * height * 4];
    yuv.write_rgba8(&mut rgba);
    let image = image::RgbaImage::from_raw(width as u32, height as u32, rgba)?;
    let out_width = (width as u32).min(MAX_WIDTH);
    let out_height = ((height as u64 * out_width as u64 / width as u64) as u32).max(1);
    let scaled = if out_width == width as u32 {
        image
    } else {
        image::imageops::resize(
            &image,
            out_width,
            out_height,
            image::imageops::FilterType::Triangle,
        )
    };
    Some(to_color_image(&scaled))
}

/// Media time an MP4's edit list starts showing from, in track time units.
pub(crate) fn edit_shift(track: &mp4::Mp4Track) -> u64 {
    track
        .trak
        .edts
        .as_ref()
        .and_then(|edts| edts.elst.as_ref())
        .and_then(|elst| {
            // An empty edit, a delay before the track starts, has a
            // media time of -1.
            elst.entries
                .iter()
                .map(|entry| entry.media_time)
                .find(|&time| time != u64::from(u32::MAX) && time != u64::MAX)
        })
        .unwrap_or(0)
}

pub(crate) fn push_annex_b(out: &mut Vec<u8>, nal: &[u8]) {
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(nal);
}

/// Converts length-prefixed AVCC NAL units to Annex B start codes.
pub(crate) fn avcc_to_annex_b(out: &mut Vec<u8>, sample: &[u8]) {
    let mut rest = sample;
    while rest.len() >= 4 {
        let length = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        rest = &rest[4..];
        if length == 0 || length > rest.len() {
            break;
        }
        push_annex_b(out, &rest[..length]);
        rest = &rest[length..];
    }
}

fn decode_with_ffmpeg(path: &Path, limit: usize) -> Option<Decoded> {
    if !ffmpeg_present() {
        return None;
    }
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .ok()?;
    let dimensions = String::from_utf8_lossy(&probe.stdout);
    let mut parts = dimensions.trim().split(',');
    let width: u32 = parts.next()?.trim().parse().ok()?;
    let height: u32 = parts.next()?.trim().parse().ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    let out_width = width.min(MAX_WIDTH);
    // Use even dimensions and preserve aspect ratio.
    let out_height = ((height as u64 * out_width as u64 / width as u64) as u32).max(2) & !1;
    let fps = 15u32;
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-an",
            "-vf",
            &format!("fps={fps},scale={out_width}:{out_height}"),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let frame_bytes = (out_width * out_height * 4) as usize;
    let mut frames = Vec::new();
    let delay = Duration::from_millis(1000 / u64::from(fps));
    let mut buffer = vec![0u8; frame_bytes];
    while frames.len() < limit {
        if stdout.read_exact(&mut buffer).is_err() {
            break;
        }
        frames.push((
            ColorImage::from_rgba_unmultiplied([out_width as usize, out_height as usize], &buffer),
            delay,
        ));
    }
    let _ = child.kill();
    let _ = child.wait();
    (!frames.is_empty()).then_some(Decoded { frames })
}

#[cfg(test)]
mod tests;
