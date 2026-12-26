//! In-app playback for video messages and round video notes.
//!
//! One video plays at a time. A thread demuxes the MP4 with `mp4`, decodes
//! its H.264 track with `openh264` (as `animation` does for GIFs), and hands
//! over scaled RGBA frames tagged with their presentation time. The interface
//! thread shows the newest frame that is due and uploads it into a single
//! texture. `mp4` also reads the AAC track, symphonia's AAC decoder decodes
//! it, and rodio plays it; its position steers the clock while it lasts. Other codecs
//! are reported so the video can open in the system player instead.

use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

use egui::{ColorImage, TextureHandle, TextureOptions};

use crate::backend::Waker;

/// Longest side of a decoded frame in pixels: about twice the widest bubble.
const MAX_SIDE: u32 = 720;
/// Longest side of a frame while the video covers the window.
const EXPANDED_SIDE: u32 = 1920;
/// Frames decoded ahead of the clock.
const AHEAD: usize = 4;
/// How far the clock may drift from the sound before it follows it.
const DRIFT: Duration = Duration::from_millis(60);
/// How far ahead of the clock a decoder at another size starts, so its
/// first frames are ready by the time they are due.
const LEAD: Duration = Duration::from_millis(400);
/// How long a playing video may stay off screen before it pauses.
const UNSEEN: Duration = Duration::from_millis(1500);
/// Longest wait between repaints while a video plays, for the progress.
const TICK: Duration = Duration::from_millis(40);
/// How long a video plays silently after its sound output failed before the
/// sound is opened again, doubling up to the longest with each failure.
const SOUND_RETRY: Duration = Duration::from_secs(1);
const SOUND_RETRY_LONGEST: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Waiting for the first frame after starting or seeking.
    Loading,
    Playing,
    Paused,
}

/// Playback state of the video being shown.
#[derive(Clone)]
pub struct Status {
    pub state: State,
    pub position: Duration,
    /// Length of the video, or zero until the file has been read.
    pub total: Duration,
    /// The frame to draw, once one has been decoded.
    pub frame: Option<TextureHandle>,
}

impl Status {
    /// Played fraction, from 0 to 1.
    pub fn fraction(&self) -> f32 {
        if self.total.is_zero() {
            0.0
        } else {
            (self.position.as_secs_f32() / self.total.as_secs_f32()).clamp(0.0, 1.0)
        }
    }
}

/// Something the app has to act on after [`Player::poll`].
#[derive(Debug, PartialEq, Eq)]
pub enum Notice {
    /// WhatsappBro cannot decode this video, so it should open in the system player.
    Unsupported(PathBuf),
}

/// What the decoder thread hands to the interface thread.
enum Delivery {
    /// The movie's length, sent before any frame.
    Length(Duration),
    Frame(Duration, ColorImage),
    /// Every frame has been sent.
    End,
    /// The file is not an H.264 MP4 this player can read.
    Unsupported(String),
}

/// Playback time: wall time, scaled by the playback speed, while no sound
/// steers it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    /// Position when the clock last stopped or jumped.
    anchor: Duration,
    /// When it started running from `anchor`, while it runs.
    since: Option<Instant>,
    /// Video time per wall time in thousandths; 0 is the default 1x.
    permille: u32,
}

impl Clock {
    pub fn position(&self, now: Instant) -> Duration {
        self.anchor
            + self.since.map_or(Duration::ZERO, |since| {
                now.saturating_duration_since(since).mul_f64(self.rate())
            })
    }

    fn rate(&self) -> f64 {
        if self.permille == 0 {
            1.0
        } else {
            f64::from(self.permille) / 1000.0
        }
    }

    /// Runs at `speed` times wall time from here on, without a jump.
    pub fn set_speed(&mut self, speed: f32, now: Instant) {
        self.anchor = self.position(now);
        if self.since.is_some() {
            self.since = Some(now);
        }
        self.permille = (speed.max(0.0) * 1000.0).round() as u32;
    }

    pub fn running(&self) -> bool {
        self.since.is_some()
    }

    pub fn pause(&mut self, now: Instant) {
        self.anchor = self.position(now);
        self.since = None;
    }

    pub fn resume(&mut self, now: Instant) {
        if self.since.is_none() {
            self.since = Some(now);
        }
    }

    /// Jumps to `to`, keeping the clock running or stopped.
    pub fn seek(&mut self, to: Duration, now: Instant) {
        self.anchor = to;
        if self.since.is_some() {
            self.since = Some(now);
        }
    }

    /// Follows the sound's position once it drifts further than 60 ms.
    /// Small differences are left alone: the sound's position advances in
    /// device-sized steps and would make the picture stutter.
    pub fn follow(&mut self, sound: Duration, now: Instant) {
        if sound.abs_diff(self.position(now)) > DRIFT {
            self.seek(sound, now);
        }
    }
}

/// Removes every frame that is due at `position` and returns the newest of
/// them. Frames that were late are skipped rather than shown in a burst.
pub fn take_due<T>(queue: &mut VecDeque<(Duration, T)>, position: Duration) -> Option<T> {
    let mut due = None;
    while queue.front().is_some_and(|(at, _)| *at <= position) {
        due = queue.pop_front().map(|(_, frame)| frame);
    }
    due
}

/// The part of a `width` by `height` picture that fills a circle: its
/// centred square, in texture coordinates.
pub fn square_uv(width: f32, height: f32) -> egui::Rect {
    if width <= 0.0 || height <= 0.0 {
        return egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    }
    let side = width.min(height);
    let (u, v) = (side / width, side / height);
    egui::Rect::from_min_max(
        egui::pos2((1.0 - u) / 2.0, (1.0 - v) / 2.0),
        egui::pos2((1.0 + u) / 2.0, (1.0 + v) / 2.0),
    )
}

/// Points along a circle from twelve o'clock clockwise, covering `fraction`
/// of it: the progress ring around a video note.
pub fn arc(center: egui::Pos2, radius: f32, fraction: f32) -> Vec<egui::Pos2> {
    let fraction = fraction.clamp(0.0, 1.0);
    // About one point every three degrees.
    let steps = ((fraction * 120.0).ceil() as usize).max(1);
    (0..=steps)
        .map(|step| {
            let angle = std::f32::consts::TAU * fraction * step as f32 / steps as f32;
            egui::pos2(
                center.x + radius * angle.sin(),
                center.y - radius * angle.cos(),
            )
        })
        .collect()
}

/// The sound of the playing video on the default output device.
struct Sound {
    device: crate::audio::Output,
    sink: rodio::Player,
    /// Video time the queued sound starts from.
    base: Duration,
    /// Video time per second of queued sound: the playback speed.
    factor: f32,
}

/// A video's sound compressed by its playback speed as it plays, with the
/// voice messages' pitch-keeping stretch, every channel kept: only a few
/// thousand frames are held, never the rest of the track.
struct Stretched {
    stream: crate::timestretch::Stream<AacTrack>,
    channels: rodio::ChannelCount,
    rate: rodio::SampleRate,
    total: Duration,
}

impl Stretched {
    fn new(track: AacTrack, factor: f32) -> Self {
        let channels = rodio::Source::channels(&track);
        let rate = rodio::Source::sample_rate(&track);
        let total = track.total.div_f32(factor);
        Self {
            stream: crate::timestretch::Stream::new(track, usize::from(channels.get()), factor),
            channels,
            rate,
            total,
        }
    }
}

impl Iterator for Stretched {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<rodio::Sample> {
        self.stream.next()
    }
}

impl rodio::Source for Stretched {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        Some(self.total)
    }
}

/// Queues `track` on `sink` at `speed`: as decoded at 1x, streamed through
/// the stretch above it.
fn queue_sound(sink: &rodio::Player, track: AacTrack, speed: f32) {
    if speed > 1.0 {
        sink.append(Stretched::new(track, speed));
    } else {
        sink.append(track);
    }
}

impl Sound {
    /// Opens the file's sound, paused at `from`. A video without a sound
    /// track, or a computer without an output device, plays silently.
    fn open(path: &Path, from: Duration, muted: bool, speed: f32) -> Option<Self> {
        let decoder = sound_decoder(path, from)?;
        let device = match crate::audio::open_output(None) {
            Ok(device) => device,
            Err(error) => {
                log::warn!("video plays without sound: {error}");
                return None;
            }
        };
        let sink = rodio::Player::connect_new(device.mixer());
        sink.pause();
        sink.set_volume(if muted { 0.0 } else { 1.0 });
        queue_sound(&sink, decoder, speed);
        Some(Self {
            device,
            sink,
            base: from,
            factor: speed.max(1.0),
        })
    }

    /// Queues the sound again from `from` at `speed`, paused. A fresh player
    /// keeps the seek off the audio thread, which `Player::try_seek` would
    /// wait for.
    fn restart(&mut self, path: &Path, from: Duration, muted: bool, speed: f32) {
        let sink = rodio::Player::connect_new(self.device.mixer());
        sink.pause();
        sink.set_volume(if muted { 0.0 } else { 1.0 });
        if let Some(decoder) = sound_decoder(path, from) {
            queue_sound(&sink, decoder, speed);
        }
        self.sink = sink;
        self.base = from;
        self.factor = speed.max(1.0);
    }

    /// Position of the sound in the video, while there is sound left.
    fn position(&self) -> Option<Duration> {
        (!self.sink.empty()).then(|| sound_position(self.base, self.sink.get_pos(), self.factor))
    }
}

/// The video time reached after `played` of sound queued from `base` at
/// `factor` times speed: each second heard covers `factor` of the video.
fn sound_position(base: Duration, played: Duration, factor: f32) -> Duration {
    base + played.mul_f32(factor)
}

fn sound_decoder(path: &Path, from: Duration) -> Option<AacTrack> {
    // A video without a sound track stays quiet without a word. A sound
    // track that does not open, such as HE-AAC, is worth naming when a
    // video plays silently.
    let codec = sound_codec(path)?;
    match AacTrack::open(path, from) {
        Ok(track) => Some(track),
        Err(error) => {
            log::debug!("video plays without sound: its {codec} track did not open: {error}");
            None
        }
    }
}

/// The MP4's AAC sound track, read with `mp4` and decoded with symphonia's
/// AAC decoder. rodio's own MP4 reader (symphonia 0.5's isomp4) refuses the
/// sound of the videos WhatsApp sends, whose `esds` carries a custom
/// SLConfigDescriptor (#265), so the track is read the way the picture is.
struct AacTrack {
    mp4: mp4::Mp4Reader<std::io::BufReader<std::fs::File>>,
    track: u32,
    /// The next sample to decode, numbered from 1.
    next: u32,
    count: u32,
    decoder: symphonia::default::codecs::AacDecoder,
    buffer: Option<symphonia::core::audio::SampleBuffer<f32>>,
    /// The decoded packet being played, interleaved, and how far it got.
    pending: Vec<f32>,
    at: usize,
    /// Interleaved samples still to drop to land on the seek target.
    skip: usize,
    channels: rodio::ChannelCount,
    rate: rodio::SampleRate,
    total: Duration,
}

impl AacTrack {
    fn open(path: &Path, from: Duration) -> Result<Self, String> {
        use symphonia::core::codecs::{CODEC_TYPE_AAC, CodecParameters, Decoder, DecoderOptions};

        let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
        let size = file.metadata().map_err(|error| error.to_string())?.len();
        let mp4 = mp4::Mp4Reader::read_header(std::io::BufReader::new(file), size)
            .map_err(|error| error.to_string())?;
        let track = mp4
            .tracks()
            .values()
            .find(|track| track.track_type().ok() == Some(mp4::TrackType::Audio))
            .ok_or("no sound track")?;
        if track.media_type().ok() != Some(mp4::MediaType::AAC) {
            return Err("not AAC".to_owned());
        }
        let config = &track
            .trak
            .mdia
            .minf
            .stbl
            .stsd
            .mp4a
            .as_ref()
            .and_then(|mp4a| mp4a.esds.as_ref())
            .ok_or("no AAC configuration")?
            .es_desc
            .dec_config
            .dec_specific;
        // HE-AAC (SBR, 5) and HE-AACv2 (PS, 29) carry an AAC-LC core at
        // the frequency index given, which is all symphonia decodes. `mp4`
        // reads only the first two bytes, so a config naming SBR or PS would
        // lack the extension symphonia expects after them: name the core.
        let profile = match config.profile {
            5 | 29 => 2,
            profile => profile,
        };
        // The AudioSpecificConfig: five bits of object type, four of
        // sampling frequency index, four of channel configuration.
        let specific = (u16::from(profile) << 11)
            | (u16::from(config.freq_index) << 7)
            | (u16::from(config.chan_conf) << 3);
        let rate = track
            .sample_freq_index()
            .map_err(|error| error.to_string())?
            .freq();
        let mut params = CodecParameters::new();
        params
            .for_codec(CODEC_TYPE_AAC)
            .with_sample_rate(rate)
            .with_extra_data(specific.to_be_bytes().into());
        let decoder =
            symphonia::default::codecs::AacDecoder::try_new(&params, &DecoderOptions::default())
                .map_err(|error| error.to_string())?;
        let timeline = Timeline::of(track);
        // A packet's sound overlaps the one before it, so decoding starts a
        // packet early and drops what comes before `from`.
        let first = timeline.first_sample(from).saturating_sub(1).max(1);
        let start = timeline
            .starts
            .get(first as usize - 1)
            .copied()
            .unwrap_or(0);
        let early = timeline.ticks(from).saturating_sub(start);
        let early_frames = early * u64::from(rate) / timeline.timescale;
        let mut sound = Self {
            track: track.track_id(),
            count: track.sample_count(),
            total: track.duration(),
            mp4,
            next: first,
            decoder,
            buffer: None,
            pending: Vec::new(),
            at: 0,
            skip: 0,
            channels: rodio::ChannelCount::MIN,
            rate: rodio::SampleRate::new(rate).ok_or("no sampling rate")?,
        };
        // The first packet names the channel count rodio is told about.
        if !sound.refill() {
            return Err("no sound in the track".to_owned());
        }
        let channels = sound.channels.get();
        sound.skip = early_frames as usize * usize::from(channels);
        Ok(sound)
    }

    /// Decodes the next packet into `pending`, skipping packets that do not
    /// decode. False once the track is over.
    fn refill(&mut self) -> bool {
        use symphonia::core::codecs::Decoder;

        while self.next <= self.count {
            let sample = match self.mp4.read_sample(self.track, self.next) {
                Ok(Some(sample)) => sample,
                Ok(None) => return false,
                Err(error) => {
                    log::debug!("video sound stopped: a sample did not read: {error}");
                    return false;
                }
            };
            self.next += 1;
            let packet = symphonia::core::formats::Packet::new_from_slice(
                self.track,
                sample.start_time,
                u64::from(sample.duration),
                &sample.bytes,
            );
            let decoded = match self.decoder.decode(&packet) {
                Ok(decoded) => decoded,
                Err(symphonia::core::errors::Error::DecodeError(_)) => continue,
                Err(error) => {
                    log::debug!("video sound stopped: {error}");
                    return false;
                }
            };
            let channels = u16::try_from(decoded.spec().channels.count()).unwrap_or(0);
            self.channels = rodio::ChannelCount::new(channels).unwrap_or(rodio::ChannelCount::MIN);
            let buffer = self.buffer.get_or_insert_with(|| {
                symphonia::core::audio::SampleBuffer::new(
                    decoded.capacity() as u64,
                    *decoded.spec(),
                )
            });
            buffer.copy_interleaved_ref(decoded);
            self.pending.clear();
            self.pending.extend_from_slice(buffer.samples());
            self.at = 0;
            if !self.pending.is_empty() {
                return true;
            }
        }
        false
    }
}

impl Iterator for AacTrack {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<rodio::Sample> {
        loop {
            let left = self.pending.len() - self.at;
            if self.skip >= left && self.skip > 0 {
                self.skip -= left;
                self.at = self.pending.len();
            } else if self.skip > 0 {
                self.at += self.skip;
                self.skip = 0;
            }
            if let Some(&sample) = self.pending.get(self.at) {
                self.at += 1;
                return Some(rodio::Sample::from(sample));
            }
            if !self.refill() {
                return None;
            }
        }
    }
}

impl rodio::Source for AacTrack {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        Some(self.total)
    }
}

/// The codec and profile of the MP4's sound track, such as "aac (SBR)", or
/// `None` when there is no sound track.
fn sound_codec(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let mp4 = mp4::Mp4Reader::read_header(std::io::BufReader::new(file), size).ok()?;
    let track = mp4
        .tracks()
        .values()
        .find(|track| track.track_type().ok() == Some(mp4::TrackType::Audio))?;
    let codec = track
        .media_type()
        .map_or_else(|_| "unknown".to_owned(), |media| media.to_string());
    Some(match track.audio_profile() {
        Ok(profile) => format!("{codec} ({profile})"),
        Err(_) => codec,
    })
}

struct Session {
    message: String,
    path: PathBuf,
    state: State,
    /// Whether playback starts once the first frame arrives.
    resume: bool,
    frames: Receiver<Delivery>,
    queue: VecDeque<(Duration, ColorImage)>,
    /// Every frame of the current decode has arrived.
    decoded: bool,
    texture: Option<TextureHandle>,
    /// The last frame can be uploaded again if the window is replaced.
    last_frame: Option<Arc<ColorImage>>,
    clock: Clock,
    sound: Option<Sound>,
    /// When to open the sound again after its output failed (#507), and how
    /// long the wait after the next failure will be.
    sound_retry: Option<(Instant, Duration)>,
    total: Duration,
    /// Longest side of the frames the decoder in use sends.
    side: u32,
    /// A decoder at another size, taking over once its frames are due.
    resize: Option<Resize>,
}

/// Frames of another size on their way: the video keeps playing the ones it
/// has, sound and all, until these catch up with the clock.
struct Resize {
    side: u32,
    frames: Receiver<Delivery>,
    queue: VecDeque<(Duration, ColorImage)>,
}

impl Session {
    fn pause(&mut self, now: Instant) {
        match self.state {
            State::Loading => self.resume = false,
            State::Playing => {
                self.state = State::Paused;
                self.clock.pause(now);
                if let Some(sound) = &self.sound {
                    sound.sink.pause();
                }
            }
            State::Paused => {}
        }
    }

    fn play(&mut self, now: Instant) {
        match self.state {
            State::Loading => self.resume = true,
            State::Paused => {
                self.state = State::Playing;
                self.clock.resume(now);
                if let Some(sound) = &self.sound {
                    sound.sink.play();
                }
            }
            State::Playing => {}
        }
    }

    /// Drops a sound whose output keeps failing (#507), and opens it again at
    /// the clock's position after a wait that doubles with each failure, so
    /// the video plays on silently in between.
    fn recover_sound(&mut self, now: Instant, muted: bool, speed: f32) {
        if self
            .sound
            .as_ref()
            .is_some_and(|sound| sound.device.failed())
        {
            self.sound = None;
            self.retry_sound(now);
        }
        let Some((at, _)) = self.sound_retry else {
            return;
        };
        if self.sound.is_some() || now < at {
            return;
        }
        self.sound = Sound::open(&self.path, self.clock.position(now), muted, speed);
        match &self.sound {
            Some(sound) if self.state == State::Playing => sound.sink.play(),
            Some(_) => {}
            None => self.retry_sound(now),
        }
    }

    fn retry_sound(&mut self, now: Instant) {
        let wait = self
            .sound_retry
            .map_or(SOUND_RETRY, |(_, wait)| (wait * 2).min(SOUND_RETRY_LONGEST));
        log::warn!("video sound lost; trying again in {wait:?}");
        self.sound_retry = Some((now + wait, wait));
    }

    fn show(&mut self, ctx: &egui::Context, image: ColorImage) {
        let image = Arc::new(image);
        match &mut self.texture {
            Some(texture) => texture.set(Arc::clone(&image), TextureOptions::LINEAR),
            None => {
                self.texture = Some(ctx.load_texture(
                    "video-frame",
                    Arc::clone(&image),
                    TextureOptions::LINEAR,
                ))
            }
        }
        self.last_frame = Some(image);
    }
}

/// Plays one video at a time inside its message.
pub struct Player {
    waker: Waker,
    session: Option<Session>,
    muted: bool,
    /// Whether videos open the sound device. Tests and demo screenshots
    /// play silently.
    audible: bool,
    /// When the playing video's message was last drawn on screen.
    seen: Cell<Instant>,
    /// Longest side frames are decoded to: larger while the video covers
    /// the window.
    side: u32,
    /// Playback speed, kept from one video to the next.
    speed: f32,
}

impl Player {
    /// Re-upload the current frame when the player moves to a new window.
    pub fn attach(&mut self, ctx: &egui::Context) {
        if let Some(session) = &mut self.session {
            session.texture = session.last_frame.as_ref().map(|image| {
                ctx.load_texture("video-frame", Arc::clone(image), TextureOptions::LINEAR)
            });
        }
    }
    pub fn new(waker: Waker) -> Self {
        Self {
            waker,
            session: None,
            muted: false,
            audible: true,
            seen: Cell::new(Instant::now()),
            side: MAX_SIDE,
            speed: 1.0,
        }
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// Plays at the next of 1x, 1.5x and 2x, as the voice message chip does.
    pub fn cycle_speed(&mut self) {
        self.set_speed(crate::audio::next_cycled_speed(self.speed));
    }

    /// Plays at `speed`, carrying on from where the video stands.
    pub fn set_speed(&mut self, speed: f32) {
        let speed = crate::audio::supported_speed(speed);
        if speed == self.speed {
            return;
        }
        self.speed = speed;
        let muted = self.muted;
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let now = Instant::now();
        session.clock.set_speed(speed, now);
        let position = session.clock.position(now);
        if let Some(sound) = &mut session.sound {
            sound.restart(&session.path, position, muted, speed);
            if session.state == State::Playing {
                sound.sink.play();
            }
        }
    }

    /// Plays videos without opening the sound device.
    #[cfg(any(test, feature = "demo"))]
    pub fn silence(&mut self) {
        self.audible = false;
    }

    /// Plays or pauses a message's video, starting it when another one (or
    /// none) is loaded.
    pub fn toggle(&mut self, message: &str, path: &Path) {
        let now = Instant::now();
        match self.session.as_mut() {
            Some(session) if session.message == message && session.path == path => {
                let playing = match session.state {
                    State::Loading => session.resume,
                    State::Playing => true,
                    State::Paused => false,
                };
                if playing {
                    session.pause(now);
                } else {
                    session.play(now);
                }
            }
            _ => self.start(message, path, Duration::ZERO),
        }
    }

    /// Jumps to a fraction from 0 to 1 of the playing video, keeping it
    /// playing or paused.
    pub fn seek(&mut self, message: &str, fraction: f32) {
        let Some(session) = self
            .session
            .as_ref()
            .filter(|session| session.message == message && !session.total.is_zero())
        else {
            return;
        };
        let to = session.total.mul_f32(fraction.clamp(0.0, 1.0));
        self.restart(to);
    }

    /// Decodes again from `to`, keeping the video playing or paused.
    fn restart(&mut self, to: Duration) {
        let (muted, side) = (self.muted, self.side);
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let now = Instant::now();
        session.resume = match session.state {
            State::Loading => session.resume,
            State::Playing => true,
            State::Paused => false,
        };
        session.state = State::Loading;
        session.clock.pause(now);
        session.clock.seek(to, now);
        session.queue.clear();
        session.decoded = false;
        session.side = side;
        session.resize = None;
        session.frames = spawn_decoder(&session.path, to, side, self.waker.clone());
        let speed = self.speed;
        if let Some(sound) = &mut session.sound {
            sound.restart(&session.path, to, muted, speed);
        }
    }

    /// Decodes larger frames while the video covers the window, and the
    /// bubble's size again once it is back in its message. A playing video
    /// carries on without a break: the frames and the sound it has keep
    /// going while the other size catches up.
    pub fn set_expanded(&mut self, expanded: bool) {
        let side = if expanded { EXPANDED_SIDE } else { MAX_SIDE };
        if std::mem::replace(&mut self.side, side) == side {
            return;
        }
        let waker = self.waker.clone();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let position = session.clock.position(Instant::now());
        if session.state != State::Playing {
            // Nothing to interrupt: decode again from where it stands.
            self.restart(position);
        } else if session.side == side {
            // Back to the size still playing: the other one is not needed.
            session.resize = None;
        } else {
            session.resize = Some(Resize {
                side,
                frames: spawn_decoder(&session.path, position + LEAD, side, waker),
                queue: VecDeque::new(),
            });
        }
    }

    /// Whether frames of another size are still on their way.
    #[cfg(test)]
    fn resizing(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.resize.is_some())
    }

    /// Longest side frames are decoded to.
    #[cfg(test)]
    pub fn side(&self) -> u32 {
        self.side
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if let Some(sound) = self
            .session
            .as_ref()
            .and_then(|session| session.sound.as_ref())
        {
            sound.sink.set_volume(if self.muted { 0.0 } else { 1.0 });
        }
    }

    /// Stops playback and releases the decoder, the texture, and the device.
    pub fn stop(&mut self) {
        self.session = None;
    }

    /// Whether a video is playing or about to.
    pub fn is_active(&self) -> bool {
        self.session.as_ref().is_some_and(|session| {
            session.state == State::Playing || (session.state == State::Loading && session.resume)
        })
    }

    /// Plays the loaded video if it is paused.
    pub fn resume(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.play(Instant::now());
        }
    }

    /// Pauses the loaded video without unloading it.
    pub fn pause(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.pause(Instant::now());
        }
    }

    /// The file of the loaded video.
    pub fn path(&self) -> Option<&Path> {
        self.session.as_ref().map(|session| session.path.as_path())
    }

    /// The message whose video is loaded, playing or not.
    pub fn message(&self) -> Option<&str> {
        self.session
            .as_ref()
            .map(|session| session.message.as_str())
    }

    /// Playback state for `message`, if its video is the one loaded.
    pub fn status(&self, message: &str) -> Option<Status> {
        let session = self
            .session
            .as_ref()
            .filter(|session| session.message == message)?;
        let position = session.clock.position(Instant::now());
        Some(Status {
            state: session.state,
            position: if session.total.is_zero() {
                position
            } else {
                position.min(session.total)
            },
            total: session.total,
            frame: session.texture.clone(),
        })
    }

    /// Records that `message` was drawn on screen. A playing video that
    /// goes unseen for a while pauses, such as after scrolling far away.
    pub fn saw(&self, message: &str) {
        if self.message() == Some(message) {
            self.seen.set(Instant::now());
        }
    }

    fn start(&mut self, message: &str, path: &Path, from: Duration) {
        let now = Instant::now();
        self.seen.set(now);
        let mut clock = Clock::default();
        clock.seek(from, now);
        clock.set_speed(self.speed, now);
        self.session = Some(Session {
            message: message.to_owned(),
            path: path.to_owned(),
            state: State::Loading,
            resume: true,
            frames: spawn_decoder(path, from, self.side, self.waker.clone()),
            queue: VecDeque::new(),
            decoded: false,
            texture: None,
            last_frame: None,
            clock,
            sound: self
                .audible
                .then(|| Sound::open(path, from, self.muted, self.speed))
                .flatten(),
            sound_retry: None,
            total: Duration::ZERO,
            side: self.side,
            resize: None,
        });
    }

    /// Takes decoded frames, shows the one that is due, and schedules the
    /// next repaint while the video plays.
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<Notice> {
        let session = self.session.as_mut()?;
        let now = Instant::now();
        if now.saturating_duration_since(self.seen.get()) > UNSEEN {
            session.pause(now);
        }
        // Paused while another size was on its way: that decoder aimed past
        // where the video stopped, so decode again from here instead.
        if session.resize.is_some() && session.state != State::Playing {
            let position = session.clock.position(now);
            self.restart(position);
        }
        let session = self.session.as_mut()?;
        if let Some(resize) = session.resize.as_mut() {
            while resize.queue.len() < AHEAD {
                match resize.frames.try_recv() {
                    Ok(Delivery::Frame(at, image)) => resize.queue.push_back((at, image)),
                    Ok(Delivery::Length(_)) => {}
                    Err(TryRecvError::Empty) => break,
                    // It ended or failed before taking over: keep the frames in use.
                    Ok(Delivery::End | Delivery::Unsupported(_))
                    | Err(TryRecvError::Disconnected) => {
                        if resize.queue.is_empty() {
                            session.resize = None;
                        }
                        break;
                    }
                }
            }
        }
        while session.queue.len() < AHEAD {
            match session.frames.try_recv() {
                Ok(Delivery::Length(total)) => session.total = total,
                Ok(Delivery::Frame(at, image)) => session.queue.push_back((at, image)),
                Ok(Delivery::End) | Err(TryRecvError::Disconnected) => {
                    session.decoded = true;
                    break;
                }
                Ok(Delivery::Unsupported(reason)) => {
                    log::info!("video opens in the system player: {reason}");
                    let path = session.path.clone();
                    self.session = None;
                    return Some(Notice::Unsupported(path));
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        if session.state == State::Loading {
            if let Some((_, image)) = session.queue.pop_front() {
                session.show(ctx, image);
                session.state = State::Paused;
                if session.resume {
                    session.play(now);
                }
            } else if session.decoded {
                // Not one frame decoded: hand the file to the system player.
                let path = session.path.clone();
                self.session = None;
                return Some(Notice::Unsupported(path));
            } else {
                return None;
            }
        }
        session.recover_sound(now, self.muted, self.speed);
        if session.state != State::Playing {
            return None;
        }
        let sound = session.sound.as_ref().and_then(Sound::position);
        if let Some(sound) = sound {
            session.clock.follow(sound, now);
        }
        let position = session.clock.position(now);
        // The other size takes over with its first frame that is due.
        if session
            .resize
            .as_ref()
            .is_some_and(|resize| resize.queue.front().is_some_and(|(at, _)| *at <= position))
            && let Some(resize) = session.resize.take()
        {
            session.frames = resize.frames;
            session.queue = resize.queue;
            session.side = resize.side;
            session.decoded = false;
        }
        if let Some(image) = take_due(&mut session.queue, position) {
            session.show(ctx, image);
        }
        let finished = session.decoded
            && session.queue.is_empty()
            && sound.is_none()
            && position >= session.total;
        if finished {
            // Back to the poster, ready to play again.
            self.session = None;
            ctx.request_repaint();
            return None;
        }
        let next = session
            .queue
            .front()
            .map_or(TICK, |(at, _)| at.saturating_sub(position));
        ctx.request_repaint_after(next.clamp(Duration::from_millis(4), TICK));
        None
    }
}

/// Starts decoding `path` from `from` on its own thread. Dropping the
/// receiver stops the thread at its next frame.
fn spawn_decoder(path: &Path, from: Duration, side: u32, waker: Waker) -> Receiver<Delivery> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(AHEAD);
    let path = path.to_owned();
    let spawned = std::thread::Builder::new()
        .name("video-decode".into())
        .spawn(move || {
            // A decoder panic reports the video as unsupported.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                decode(&path, from, side, &sender, &waker)
            }))
            .unwrap_or_else(|_| Err("the decoder stopped".to_owned()));
            let last = match outcome {
                Ok(()) => Delivery::End,
                Err(reason) => Delivery::Unsupported(reason),
            };
            let _ = sender.send(last);
            waker.wake();
        });
    if let Err(error) = spawned {
        log::warn!("could not start the video decoder: {error}");
    }
    receiver
}

/// A video's frames in order, decoded a few ahead on their own thread, for
/// the demo's call tiles. Waits for the decoder when it is behind, so a
/// frame-by-frame capture always gets the picture its time asks for.
#[cfg(any(test, feature = "demo"))]
pub(crate) struct Frames {
    receiver: Receiver<Delivery>,
    /// The movie's length, once the file has been read.
    pub length: Option<Duration>,
}

#[cfg(any(test, feature = "demo"))]
impl Frames {
    /// Starts decoding `path` from its beginning, at most `side` pixels on
    /// its longest side.
    pub(crate) fn open(path: &Path, side: u32) -> Self {
        Self {
            receiver: spawn_decoder(path, Duration::ZERO, side, Waker::default()),
            length: None,
        }
    }
}

#[cfg(any(test, feature = "demo"))]
impl Iterator for Frames {
    type Item = (Duration, ColorImage);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match self.receiver.recv().ok()? {
                Delivery::Length(length) => self.length = Some(length),
                Delivery::Frame(at, image) => return Some((at, image)),
                Delivery::End => return None,
                Delivery::Unsupported(reason) => {
                    log::warn!("a demo call feed cannot play: {reason}");
                    return None;
                }
            }
        }
    }
}

/// Sample timing of a video track, in the track's own time units.
#[derive(Debug, Default)]
struct Timeline {
    timescale: u64,
    /// Decode time of each sample, in sample order.
    starts: Vec<u64>,
    /// Sample numbers, from 1, that decode on their own. Empty when all do.
    sync: Vec<u32>,
    /// Media time the edit list starts showing from.
    shift: u64,
}

impl Timeline {
    fn of(track: &mp4::Mp4Track) -> Self {
        let stbl = &track.trak.mdia.minf.stbl;
        let limit = track.sample_count() as usize;
        let mut starts = Vec::with_capacity(limit);
        let mut time = 0u64;
        'entries: for entry in &stbl.stts.entries {
            for _ in 0..entry.sample_count {
                if starts.len() >= limit {
                    break 'entries;
                }
                starts.push(time);
                time += u64::from(entry.sample_delta);
            }
        }
        Self {
            timescale: u64::from(track.timescale().max(1)),
            starts,
            sync: stbl
                .stss
                .as_ref()
                .map(|stss| stss.entries.clone())
                .unwrap_or_default(),
            shift: crate::animation::edit_shift(track),
        }
    }

    fn ticks(&self, time: Duration) -> u64 {
        (time.as_nanos() * u128::from(self.timescale) / 1_000_000_000) as u64 + self.shift
    }

    /// Presentation time of a sample's composition time, in video time.
    fn time(&self, ticks: i64) -> Duration {
        let ticks = (ticks - self.shift as i64).max(0) as u64;
        Duration::from_nanos(
            (u128::from(ticks) * 1_000_000_000 / u128::from(self.timescale)) as u64,
        )
    }

    /// The sample to start decoding from to show `time`: the last keyframe
    /// that decodes at or before it.
    fn first_sample(&self, time: Duration) -> u32 {
        let target = self.ticks(time);
        // Samples are numbered from 1.
        let wanted = self.starts.partition_point(|&start| start <= target).max(1) as u32;
        if self.sync.is_empty() {
            return wanted;
        }
        self.sync
            .iter()
            .copied()
            .filter(|&sample| sample <= wanted)
            .max()
            .unwrap_or(1)
    }
}

/// Presentation times of samples sent to the decoder, handed back in
/// display order: H.264 reorders frames, so the decoder returns the
/// earliest pending time next.
#[derive(Default)]
struct Reorder(BinaryHeap<Reverse<i64>>);

impl Reorder {
    fn push(&mut self, time: i64) {
        self.0.push(Reverse(time));
    }

    fn pop(&mut self) -> Option<i64> {
        self.0.pop().map(|Reverse(time)| time)
    }
}

/// How many quarter turns clockwise a track's matrix rotates the picture.
/// The matrix is `[a b; c d]` in 16.16 fixed point.
fn quarter_turns(a: i32, b: i32, c: i32, d: i32) -> u8 {
    match (a.signum(), b.signum(), c.signum(), d.signum()) {
        (0, 1, -1, 0) => 1,
        (-1, 0, 0, -1) => 2,
        (0, -1, 1, 0) => 3,
        _ => 0,
    }
}

/// Size that fits `width` by `height` within `max_side` on its longest side.
fn fitted(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= max_side || longest == 0 {
        return (width, height);
    }
    (
        (u64::from(width) * u64::from(max_side) / u64::from(longest)).max(1) as u32,
        (u64::from(height) * u64::from(max_side) / u64::from(longest)).max(1) as u32,
    )
}

/// Decodes `path` from `from` and sends its frames until they run out or
/// the receiver goes away. Errors name why the file cannot play here.
fn transcode_to_h264(path: &Path) -> Result<PathBuf, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("video");
    let cache_dir = std::env::temp_dir().join("whatsappbro-video");
    let _ = std::fs::create_dir_all(&cache_dir);
    let out = cache_dir.join(format!("{stem}-{}.h264.mp4", meta.len()));
    if out.metadata().is_ok_and(|m| m.len() > 0) {
        return Ok(out);
    }
    let tmp = cache_dir.join(format!("{stem}-{}.tmp.mp4", meta.len()));
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args(["-y", "-i"])
        .arg(path)
        .args([
            "-c:v",
            "libx264",
            "-profile:v",
            "baseline",
            "-level",
            "3.1",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "ultrafast",
            "-crf",
            "23",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
        ])
        .arg(&tmp)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let status = cmd.status().map_err(|_| "not H.264".to_owned())?;
    if !status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err("not H.264".to_owned());
    }
    std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
    Ok(out)
}

fn decode(
    path: &Path,
    from: Duration,
    side: u32,
    frames: &SyncSender<Delivery>,
    waker: &Waker,
) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    let mut mp4 = mp4::Mp4Reader::read_header(std::io::BufReader::new(file), size)
        .map_err(|error| format!("not a readable MP4: {error}"))?;
    let is_h264 = mp4
        .tracks()
        .values()
        .find(|track| track.track_type().ok() == Some(mp4::TrackType::Video))
        .is_some_and(|track| track.media_type().ok() == Some(mp4::MediaType::H264));
    if !is_h264 {
        let h264_path = transcode_to_h264(path)?;
        let file = std::fs::File::open(&h264_path).map_err(|error| error.to_string())?;
        let size = file.metadata().map_err(|error| error.to_string())?.len();
        mp4 = mp4::Mp4Reader::read_header(std::io::BufReader::new(file), size)
            .map_err(|error| format!("not a readable MP4: {error}"))?;
    }
    let (track_id, count, timeline, sps, pps, turns) = {
        let track = mp4
            .tracks()
            .values()
            .find(|track| track.track_type().ok() == Some(mp4::TrackType::Video))
            .ok_or("no video track")?;
        if track.media_type().ok() != Some(mp4::MediaType::H264) {
            return Err("not H.264".to_owned());
        }
        (
            track.track_id(),
            track.sample_count(),
            Timeline::of(track),
            track
                .sequence_parameter_set()
                .map_err(|error| error.to_string())?
                .to_vec(),
            track
                .picture_parameter_set()
                .map_err(|error| error.to_string())?
                .to_vec(),
            {
                let matrix = &track.trak.tkhd.matrix;
                quarter_turns(matrix.a, matrix.b, matrix.c, matrix.d)
            },
        )
    };
    if frames.send(Delivery::Length(mp4.duration())).is_err() {
        return Ok(());
    }
    waker.wake();
    // Flushing after every packet, the default, breaks streams with
    // B-frames: the decoder then gives up at the first one. Reordered frames
    // come out on their own and the rest with `flush_remaining`.
    let mut decoder = openh264::decoder::Decoder::with_api_config(
        openh264::OpenH264API::from_source(),
        openh264::decoder::DecoderConfig::new()
            .flush_after_decode(openh264::decoder::Flush::NoFlush),
    )
    .map_err(|error| error.to_string())?;
    let mut parameters = Vec::new();
    crate::animation::push_annex_b(&mut parameters, &sps);
    crate::animation::push_annex_b(&mut parameters, &pps);
    let _ = decoder.decode(&parameters);
    let mut order = Reorder::default();
    let mut output = Output {
        from,
        turns,
        side,
        held: None,
        frames,
        waker,
    };
    for sample_id in timeline.first_sample(from)..=count {
        let Ok(Some(sample)) = mp4.read_sample(track_id, sample_id) else {
            break;
        };
        order.push(sample.start_time as i64 + i64::from(sample.rendering_offset));
        let mut annex_b = Vec::with_capacity(sample.bytes.len() + 16);
        crate::animation::avcc_to_annex_b(&mut annex_b, &sample.bytes);
        if let Ok(Some(yuv)) = decoder.decode(&annex_b) {
            let at = timeline.time(order.pop().unwrap_or_default());
            if !output.frame(at, &yuv) {
                return Ok(());
            }
        }
    }
    let rest = decoder
        .flush_remaining()
        .map_err(|error| error.to_string())?;
    for yuv in &rest {
        let at = timeline.time(order.pop().unwrap_or_default());
        if !output.frame(at, yuv) {
            return Ok(());
        }
    }
    // A seek past the last frame still shows that frame.
    if let Some(image) = output.held.take() {
        let _ = frames.send(Delivery::Frame(from, image));
    }
    Ok(())
}

/// Frames this close before a seek target are converted, so the picture
/// showing at the target is ready.
const FRAME: Duration = Duration::from_millis(100);

/// Sends decoded frames from a start time on.
struct Output<'a> {
    from: Duration,
    turns: u8,
    /// Longest side of the pictures sent.
    side: u32,
    /// The newest frame before `from`, which shows at `from` until the next
    /// frame is due.
    held: Option<ColorImage>,
    frames: &'a SyncSender<Delivery>,
    waker: &'a Waker,
}

impl Output<'_> {
    /// Sends a frame shown at `at`. Frames before the start only prime the
    /// decoder after a seek. Returns false once nobody is listening.
    fn frame(&mut self, at: Duration, yuv: &openh264::decoder::DecodedYUV<'_>) -> bool {
        if at < self.from {
            if at + FRAME >= self.from {
                self.held = picture(yuv, self.turns, self.side);
            }
            return true;
        }
        if let Some(image) = self.held.take()
            && at > self.from
            && self.frames.send(Delivery::Frame(self.from, image)).is_err()
        {
            return false;
        }
        let Some(image) = picture(yuv, self.turns, self.side) else {
            return true;
        };
        let sent = self.frames.send(Delivery::Frame(at, image)).is_ok();
        self.waker.wake();
        sent
    }
}

/// Converts a YUV 4:2:0 picture to RGB, scaled to `out` when it differs from `size`.
///
/// Shared with the call screen, which has raw camera planes and decoded peer frames rather than a
/// whole file to play. `turns` is quarter turns clockwise to apply while converting; a call passes
/// [`orientation_turns`] of the peer's `device_orientation`, and `out` stays the size the picture
/// has *before* those turns, since the rotation swaps the result's sides.
pub(crate) fn rgb_image(
    y: &[u8],
    u: &[u8],
    v: &[u8],
    strides: (usize, usize, usize),
    size: (usize, usize),
    out: (usize, usize),
    turns: u8,
) -> ColorImage {
    convert(
        &Planes {
            y,
            u,
            v,
            strides,
            size,
        },
        out,
        turns,
    )
}

/// How many quarter turns clockwise a peer's `device_orientation` asks the picture to take.
///
/// WhatsApp's low two bits are a counter-clockwise quarter-turn count, not a clockwise one: the
/// shipped web renderer applies `rotate(Math.PI * (orientation - 1) / 2)`, and whatsapp-rust's own
/// `voip-cli` example undoes the same value with `transpose=cclock` for 1 and `transpose=clock`
/// for 3 (`examples/voip-cli/src/video.rs`). [`convert`] turns clockwise, so the count flips; 2 is
/// its own inverse. Anything else, including the 0 an upright camera reports, is no turn at all.
pub(crate) fn orientation_turns(orientation: u8) -> u8 {
    match orientation & 0x03 {
        1 => 3,
        2 => 2,
        3 => 1,
        _ => 0,
    }
}

/// Turns one decoded frame into an upright picture no larger than `side`
/// on its longest side.
fn picture(yuv: &openh264::decoder::DecodedYUV<'_>, turns: u8, side: u32) -> Option<ColorImage> {
    use openh264::formats::YUVSource;

    let (width, height) = yuv.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let (out_width, out_height) = fitted(width as u32, height as u32, side);
    let planes = Planes {
        y: yuv.y(),
        u: yuv.u(),
        v: yuv.v(),
        strides: yuv.strides(),
        size: (width, height),
    };
    Some(convert(
        &planes,
        (out_width as usize, out_height as usize),
        turns,
    ))
}

/// A YUV 4:2:0 picture as the decoder leaves it.
struct Planes<'a> {
    y: &'a [u8],
    u: &'a [u8],
    v: &'a [u8],
    strides: (usize, usize, usize),
    size: (usize, usize),
}

/// Converts limited-range BT.601 YUV to RGB at `out` size, turned clockwise
/// by `turns` quarter turns. Scaling happens during the conversion, one
/// sample per output pixel, so a large video costs about as much as a small
/// one; when scaling, luma is averaged over the first two by two source
/// pixels each output pixel covers, which keeps downscaled edges smooth.
fn convert(planes: &Planes<'_>, out: (usize, usize), turns: u8) -> ColorImage {
    let (width, height) = planes.size;
    let (out_width, out_height) = out;
    let turned = if turns % 2 == 1 {
        [out_height, out_width]
    } else {
        [out_width, out_height]
    };
    let scaling = out != planes.size;
    let mut pixels = vec![egui::Color32::BLACK; out_width * out_height];
    for oy in 0..out_height {
        let sy = (oy * height / out_height).min(height - 1);
        let below = if scaling {
            (sy + 1).min(height - 1)
        } else {
            sy
        };
        let luma = &planes.y[sy * planes.strides.0..];
        let luma_below = &planes.y[below * planes.strides.0..];
        let u = &planes.u[sy / 2 * planes.strides.1..];
        let v = &planes.v[sy / 2 * planes.strides.2..];
        for ox in 0..out_width {
            let sx = (ox * width / out_width).min(width - 1);
            let right = if scaling { (sx + 1).min(width - 1) } else { sx };
            let y = (u32::from(luma[sx])
                + u32::from(luma[right])
                + u32::from(luma_below[sx])
                + u32::from(luma_below[right])
                + 2)
                / 4;
            let (tx, ty) = match turns {
                1 => (out_height - 1 - oy, ox),
                2 => (out_width - 1 - ox, out_height - 1 - oy),
                3 => (oy, out_width - 1 - ox),
                _ => (ox, oy),
            };
            pixels[ty * turned[0] + tx] = rgb(y as i32, i32::from(u[sx / 2]), i32::from(v[sx / 2]));
        }
    }
    ColorImage::new(turned, pixels)
}

/// One limited-range BT.601 pixel in RGB.
fn rgb(y: i32, u: i32, v: i32) -> egui::Color32 {
    let (c, d, e) = (298 * (y - 16), u - 128, v - 128);
    let channel = |value: i32| ((value + 128) >> 8).clamp(0, 255) as u8;
    egui::Color32::from_rgb(
        channel(c + 409 * e),
        channel(c - 100 * d - 208 * e),
        channel(c + 516 * d),
    )
}

#[cfg(test)]
mod tests;
