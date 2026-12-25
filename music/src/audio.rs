//! Audio engine: one thread owns the output device and a rodio `Player`.
//!
//! The UI talks to it through `AudioHandle`; status flows back through `AudioStatus`
//! (lock-free reads for the progress bar) plus a `Finished` event for auto-advance.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::mixer::{Mixer, MixerSource};
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player};

use crate::destination::{self, Destination, Kind};
use crate::stream::{self, Shared};

pub use crate::stream::TrackDecoder;

pub mod eq;
pub mod limiter;
mod engine;
use engine::*;
pub use engine::{OutputDevice, output_devices, spawn};
pub mod tempo;

pub struct GaplessMetadata {
    pub song: Option<crate::model::Track>,
    pub stats: stream::Stats,
    pub info: Option<crate::hires::Info>,
}

pub enum AudioCmd {
    /// A decoder is ready for playback generation `generation`; stale generations are dropped.
    /// A decoder started mid-song (`at` > 0) is the seekable kind.
    Start { generation: u64, decoder: TrackDecoder, shared: Arc<Shared>, at: Duration },
    /// Queue the next song's pre-warmed `Tempo` source directly behind `after` for gapless playback.
    QueueNext { after: u64, generation: u64, tempo: Box<tempo::Tempo<TrackDecoder>>, song_ms: Arc<AtomicU64>, shared: Arc<Shared>, fallback_duration_ms: u64, metadata: Box<GaplessMetadata> },
    /// Drop any queued gapless next track that hasn't started yet (queue/settings changed).
    ClearNext,
    /// Internal: the queued gapless track `generation` just started pulling samples.
    GaplessStarted(u64),
    /// A decoder positioned at `at`, replacing the current one; only the latest seek's lands.
    Replace { generation: u64, seek: u64, decoder: TrackDecoder, at: Duration, seekable: bool },
    /// A seek failed before replacing the decoder; release the held output.
    SeekFailed { generation: u64, seek: u64, event: AudioEvent },
    /// Seamlessly upgrade the current stream to hi-res in place: same generation, same
    /// song, a better copy of it. Sent by the backend once an addon answers after
    /// playback already started from YouTube.
    Upgrade { generation: u64, decoder: TrackDecoder, shared: Arc<Shared>, at: Duration, seekable: bool },
    Pause,
    Resume,
    Stop,
    /// Another song is on its way: with crossfade on, fade this one out instead of
    /// stopping it, and fade the next one in when it starts.
    Handoff,
    Seek(Duration),
    /// A song was asked for: open the device now, while its stream is still on the way.
    Warm,
    /// Seek to where `pos` will have moved on to by the time the seek lands (`pos` was
    /// current at `at`): following someone else's playback (listen together).
    SeekLive { pos: Duration, at: std::time::Instant },
    Volume { value: f32, speaker: Option<u64>, logarithmic: bool },
    LogVolume(bool),
    /// The output device failed (unplugged, headphones disconnected): sent by the
    /// device's error callback so the audio thread reopens one.
    DeviceLost(u64),
    /// Play there: a sound card whenever it's connected (Windows' default otherwise), or
    /// network speakers whenever they're found.
    SetDestination(Destination),
    /// Pause at this moment (the sleep timer); None calls it off. Kept here rather than
    /// in the UI, which may not draw a frame while the window is in the tray.
    SleepAt(Option<Instant>),
    SleepExpired(u64),
    /// A setting the players' gain depends on changed (normalization, the slider's curve),
    /// or something's just to be looked at again (the pause fade): sets it afresh, leaving
    /// a speaker's own volume alone.
    Refresh,
    /// Connecting to network speakers (`key`, called `name`) is done, on a thread of its
    /// own so the engine stays responsive meanwhile.
    /// `attempt` is `Output::connecting`'s, so an older one for the same speakers (picked,
    /// then another, then them again) isn't taken for it.
    Connected { attempt: u64, name: String, kind: Kind, session: anyhow::Result<Box<destination::Session>> },
}

/// How the network speakers picked are doing.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum RemoteState {
    /// None picked, or none asked for yet.
    #[default]
    Idle,
    Connecting,
    Playing,
    /// Couldn't connect, or they went: why, for people. The sound card plays meanwhile.
    Failed(String),
}

pub enum AudioEvent {
    Finished { generation: u64 },
    /// A seek landed here, even if the change is small enough to look like clock drift.
    Seeked { generation: u64, at: Duration },
    /// Close enough to the end that the next song should start, to crossfade into it.
    Ending { generation: u64 },
    /// Close enough to the end that the next song's decoder should be staged for gapless handoff.
    PrepareNext { generation: u64 },
    /// The staged gapless track `generation` is now playing seamlessly after the previous one.
    GaplessAdvanced { generation: u64, metadata: Box<GaplessMetadata> },
    /// The song's download failed, so playback stopped at `at` (or a seek to `at`
    /// couldn't be served). Reopening the song there resolves a fresh stream.
    Interrupted { generation: u64, at: Duration, failure: stream::DownloadFailure },
    Error(String),
}

pub(super) static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

pub(super) fn now_ms() -> u64 {
    EPOCH.elapsed().as_millis() as u64
}

#[derive(Default)]
pub struct AudioStatus {
    pub position_ms: AtomicU64,
    /// When `position_ms` was sampled (ms since EPOCH), for smooth extrapolation.
    pub(super) sampled_at: AtomicU64,
    pub duration_ms: AtomicU64,
    /// Updates after a seek lands, including jumps too small to distinguish from clock drift.
    pub seek_revision: AtomicU64,
    pub playing: AtomicBool,
    /// Generation the UI most recently asked for; the engine ignores older decoders.
    pub wanted_gen: AtomicU64,
    /// Generation of the gapless next track currently staged by the UI (0 = none).
    pub staged_gen: AtomicU64,
    /// Generation the engine last started, set once its length is in.
    pub(super) started_gen: AtomicU64,
    /// The length its stream gave, 0 when it gave none (`duration_ms` then keeps the UI's).
    pub(super) stream_ms: AtomicU64,
    /// The level and owner must change together when the slider switches outputs.
    pub(super) volume: std::sync::Mutex<VolumeSlider>,
    /// The `Normalize` level songs are brought to.
    pub(super) normalize: AtomicU8,
    /// The limiter's on, for songs normalization turns up.
    pub(super) limit: Arc<AtomicBool>,
    /// What normalization does to the playing song, in dB (f32 bits); NaN when it does
    /// nothing (off, or YouTube gave no loudness for it).
    pub(super) norm_db: AtomicU32,
    /// Current normalization gain being applied by the active `Meter` (f32 bits; 0 = unset),
    /// so a gapless next track glides smoothly from the previous song's gain instead of stepping.
    pub(super) active_norm: AtomicU32,
    /// Smoothed output loudness 0..1 (f32 bits), for audio-reactive visuals.
    pub(super) level: AtomicU32,
    /// How far the output device runs behind the position (its buffer), in ms.
    pub(super) latency_ms: AtomicU32,
    /// How the network speakers picked are doing, for "Play on" to show.
    pub(super) remote: std::sync::Mutex<RemoteState>,
    /// Crossfade length in ms; 0 = off.
    pub(super) crossfade_ms: AtomicU32,
    /// The sleep timer waits for the song's end: nothing runs into the next song (no
    /// crossfade's `Ending`), so it plays out and ends with `Finished`. Anything that would
    /// start the next song early has to check this.
    pub stop_at_end: AtomicBool,
    /// Chain consecutive songs sample-accurately without a gap (Settings › Playback).
    pub(super) gapless: AtomicBool,
    /// Paused, or on the way there: songs fade to silence, and back up when it's cleared
    /// (see `Meter`).
    pub(super) hushed: AtomicBool,
    /// How far that fade has turned the playing song down, 0..1 (f32 bits), for a decoder
    /// put in meanwhile (a seek's) to carry on from.
    pub(super) faded: AtomicU32,
    /// Counts the players pausing outright: a song coming back from that fades in from
    /// silence, whatever its fade had got to (a pause cut short by a stalled download, or
    /// by headphones unplugged).
    pub(super) silenced: AtomicU32,
    /// Pausing and playing again are instant, with no fade (Settings › Sound).
    pub(super) instant_pause: AtomicBool,
    /// A song ends where it goes silent for good (Settings › Playback).
    pub(super) skip_silence: AtomicBool,
    /// The equalizer's settings, applied to everything on its way to the device.
    pub(super) eq: Arc<eq::EqParams>,
    /// Playback speed, applied to each song as it plays.
    pub(super) speed: Arc<tempo::Speed>,
    /// DJ-style handoff rather than a straight-line crossfade (see `Ramp`).
    pub(super) automix: AtomicBool,
    /// Tempo estimate of the playing song in BPM (f32 bits); 0 until one is heard.
    pub(super) bpm: AtomicU32,
    pub(super) mix_generation: AtomicU64,
    pub(super) mix_duration_ms: AtomicU32,
    pub(super) mix_active: AtomicBool,
    pub(super) outgoing_position_ms: AtomicU64,
    pub(super) outgoing_sampled_at: AtomicU64,
    pub(super) outgoing_playing: AtomicBool,
}

impl AudioStatus {
    /// Not connecting to the speakers, nor playing on them, any more: the menu says neither.
    /// Why they failed, if they did, still holds.
    fn remote_gone(&self) {
        let mut remote = self.remote.lock().unwrap();
        if matches!(*remote, RemoteState::Connecting | RemoteState::Playing) {
            *remote = RemoteState::Idle;
        }
    }

    pub fn speed(&self) -> f32 {
        self.speed.get()
    }

    pub fn speed_arc(&self) -> Arc<tempo::Speed> {
        self.speed.clone()
    }

    pub fn position(&self) -> Duration {
        Duration::from_millis(self.position_ms.load(Ordering::Relaxed))
    }

    /// Position extrapolated to now while playing, so progress moves smoothly between
    /// the engine's 100 ms updates.
    pub fn position_smooth(&self) -> Duration {
        let pos = self.position_ms.load(Ordering::Relaxed);
        if !self.playing.load(Ordering::Relaxed) {
            return Duration::from_millis(pos);
        }
        let age = now_ms().saturating_sub(self.sampled_at.load(Ordering::Relaxed)).min(250);
        Duration::from_millis(pos + (age as f32 * self.speed()) as u64)
    }

    pub fn outgoing_position(&self) -> Duration {
        let pos = self.outgoing_position_ms.load(Ordering::Relaxed);
        let age = if self.outgoing_playing() { now_ms().saturating_sub(self.outgoing_sampled_at.load(Ordering::Relaxed)).min(250) } else { 0 };
        Duration::from_millis(pos + age)
    }

    pub fn outgoing_playing(&self) -> bool {
        self.outgoing_playing.load(Ordering::Relaxed)
    }

    fn sample_outgoing(&self, pos: Duration, playing: bool) {
        self.outgoing_position_ms.store(pos.as_millis() as u64, Ordering::Relaxed);
        self.outgoing_sampled_at.store(now_ms(), Ordering::Relaxed);
        self.outgoing_playing.store(playing, Ordering::Relaxed);
    }

    pub fn duration(&self) -> Option<Duration> {
        let d = self.duration_ms.load(Ordering::Relaxed);
        (d > 0).then(|| Duration::from_millis(d))
    }

    /// Whether the song asked for as `generation` is playing, not the one before it still
    /// going until the engine gets to the new one.
    pub fn started(&self, generation: u64) -> bool {
        self.started_gen.load(Ordering::Acquire) == generation && self.playing.load(Ordering::Relaxed)
    }

    /// The length the song asked for as `generation` has by its stream, once started.
    pub fn stream_duration(&self, generation: u64) -> Option<Duration> {
        // Read after `started`, so the length is that song's, not the one before.
        if !self.started(generation) {
            return None;
        }
        let d = self.stream_ms.load(Ordering::Relaxed);
        (d > 0).then(|| Duration::from_millis(d))
    }

    /// Automix's handoff window for a song of this length, in seconds: how much of the
    /// end is given to the next song coming in. 0 when Automix is off.
    pub fn mix_secs(&self, length: Option<Duration>) -> f32 {
        if !self.automix.load(Ordering::Relaxed) {
            return 0.0;
        }
        mix_ms(self, length) as f32 / 1000.0
    }

    pub fn mix_duration(&self, generation: u64) -> Option<f32> {
        (self.mix_generation.load(Ordering::Acquire) == generation)
            .then(|| self.mix_duration_ms.load(Ordering::Relaxed) as f32 / 1000.0)
    }

    pub fn mixing(&self) -> bool {
        self.mix_active.load(Ordering::Relaxed)
    }

    pub fn latency(&self) -> Duration {
        // On the song's clock: more of the song at a faster speed.
        Duration::from_millis(self.latency_ms.load(Ordering::Relaxed) as u64).mul_f32(self.speed())
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    fn set_position(&self, ms: u64) {
        self.position_ms.store(ms, Ordering::Relaxed);
        self.sampled_at.store(now_ms(), Ordering::Relaxed);
    }

    /// The position back to what the device has played of `pos` (its buffer not yet heard).
    fn set_heard(&self, pos: Duration) -> Duration {
        let heard = pos.saturating_sub(self.latency());
        self.set_position(heard.as_millis() as u64);
        heard
    }

    /// The players are pausing outright: they come back up from silence.
    fn silence(&self) {
        self.faded.store(1f32.to_bits(), Ordering::Relaxed);
        self.silenced.fetch_add(1, Ordering::Relaxed);
    }
}

/// Sample-counted envelopes; Automix exchanges the lead at 65% of the blend.
#[derive(Clone, Copy)]
pub(super) enum Ramp {
    In { at: u32, len: u32 },
    /// Down from `from` (a fade-in may have been cut short) to silence, then the source ends.
    Out { from: f32, at: u32, len: u32 },
    MixIn { at: u32, len: u32 },
    /// Same `from` as `Out`: the song may still be easing in when it's mixed out.
    MixOut { from: f32, at: u32, len: u32 },
}

/// A smoothstep from 0 to 1, slow at both ends.
pub(super) fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl Ramp {
    fn gain(self) -> f32 {
        match self {
            Ramp::In { at, len } => at as f32 / len as f32,
            Ramp::Out { from, at, len } => from * (1.0 - at as f32 / len as f32),
            // The two Automix gains are the square roots of a mirrored pair, so their
            // powers sum to one: the level holds through the handoff instead of dipping.
            Ramp::MixIn { at, len } => mix_handoff(at as f32 / len as f32).sqrt(),
            Ramp::MixOut { from, at, len } => from * (1.0 - mix_handoff(at as f32 / len as f32)).sqrt(),
        }
    }
}

/// How far through an Automix handoff the songs are: nothing for its first 30% (the
/// outgoing song keeps the floor), then a smooth swap over the rest.
pub(super) fn mix_handoff(x: f32) -> f32 {
    smoothstep((x - 0.3) / 0.7)
}

pub(super) const AUTOMIX_FADE: u32 = 1 << 31;
pub(super) const FX_MAX_FRAMES: usize = 48_000;

pub(super) struct MixFx {
    pub(super) ring: Vec<f32>,
    pub(super) channels: usize,
    pub(super) frame: usize,
    pub(super) channel: usize,
    pub(super) rate: f32,
    pub(super) low: [f32; 8],
    pub(super) body: [f32; 8],
    pub(super) low_k: f32,
    pub(super) body_k: f32,
    pub(super) beat: f32,
    pub(super) rhythmic: bool,
    pub(super) bass: f32,
    pub(super) treble: f32,
    pub(super) wet: f32,
    pub(super) flange: f32,
    pub(super) tail: Option<(f32, bool)>,
    pub(super) ticks: u64,
}

impl MixFx {
    fn new(rate: u32, channels: u16) -> Option<Self> {
        if channels > 8 {
            return None;
        }
        let frames = ((rate as usize * 3) / 4).clamp(2, FX_MAX_FRAMES);
        Some(Self {
            ring: vec![0.0; frames * channels as usize],
            channels: channels as usize,
            frame: 0,
            channel: 0,
            rate: rate as f32,
            low: [0.0; 8],
            body: [0.0; 8],
            low_k: 1.0 - (-std::f32::consts::TAU * 180.0 / rate as f32).exp(),
            body_k: 1.0 - (-std::f32::consts::TAU * 4000.0 / rate as f32).exp(),
            beat: 0.5 * rate as f32,
            rhythmic: false,
            bass: 1.0,
            treble: 1.0,
            wet: 0.0,
            flange: 0.0,
            tail: None,
            ticks: 0,
        })
    }

    fn begin(&mut self, bpm: f32) {
        self.rhythmic = (70.0..=180.0).contains(&bpm);
        self.beat = self.rate * if self.rhythmic { 60.0 / bpm } else { 0.5 };
        while self.beat > (self.ring.len() / self.channels - 1) as f32 {
            self.beat *= 0.5;
        }
        self.beat = self.beat.max(1.0);
        self.ticks = 0;
    }

    fn tap(&self, delay: f32) -> f32 {
        let frames = self.ring.len() / self.channels;
        let delay = delay.clamp(1.0, (frames - 1) as f32);
        let whole = delay as usize;
        let frac = delay - whole as f32;
        let a = (self.frame + frames - whole) % frames;
        let b = (a + frames - 1) % frames;
        self.ring[a * self.channels + self.channel] * (1.0 - frac) + self.ring[b * self.channels + self.channel] * frac
    }

    fn process(&mut self, input: f32, ramp: Option<Ramp>) -> f32 {
        let c = self.channel;
        self.low[c] += self.low_k * (input - self.low[c]);
        self.body[c] += self.body_k * (input - self.body[c]);
        let blend = match ramp {
            Some(Ramp::MixIn { at, len }) => Some((at as f32 / len as f32, false)),
            Some(Ramp::MixOut { at, len, .. }) => Some((at as f32 / len as f32, true)),
            Some(Ramp::Out { .. }) => self.tail,
            _ => None,
        };
        self.tail = blend;
        let mut result = input;
        let mut history = input;
        if let Some((x, outgoing)) = blend {
            if c == 0 && self.ticks % 32 == 0 {
                let handoff = mix_handoff(x);
                self.bass = if outgoing { 1.0 - 0.85 * smoothstep((x - 0.35) / 0.3) } else { 0.15 + 0.85 * smoothstep((x - 0.58) / 0.25) };
                self.treble = if outgoing { 1.0 - 0.5 * handoff } else { 0.7 + 0.3 * handoff };
                self.wet = if outgoing { 0.4 * smoothstep((x - 0.3) / 0.35) } else { 0.0 };
                // The comb sweeps over two beats, fast enough to hear as a flanger.
                let phase = self.ticks as f32 / (self.beat * 2.0) * std::f32::consts::TAU;
                self.flange = self.rate * (0.0008 + 0.0037 * (0.5 + 0.5 * phase.sin()));
            }
            result = input + (self.bass - 1.0) * self.low[c] + (self.treble - 1.0) * (input - self.body[c]);
            if outgoing {
                // Dry plus two swept combs at an uneven ratio, so the notch family is
                // denser and no frequency sits dead. The right channel's combs sit a
                // quarter of the sweep farther back, which moves the image as they pass.
                let spread = (c as f32) * 0.25 * self.flange;
                let flanged = (input + self.tap(self.flange + spread) + self.tap(self.flange * 0.618 + spread * 0.5)) / 3.0;
                let tail = if self.rhythmic {
                    // A half-beat repeat stutters the last bar under the flanged comb.
                    0.45 * self.tap(self.beat * 0.5) + 0.55 * flanged
                } else {
                    let reverb = (self.tap(self.rate * 0.071) + self.tap(self.rate * 0.113) + self.tap(self.rate * 0.173)) / 3.0;
                    0.4 * reverb + 0.6 * flanged
                };
                history = input * 0.7 + tail * 0.3;
                result = result * (1.0 - self.wet) + tail * self.wet;
            }
        }
        self.ring[self.frame * self.channels + c] = history;
        self.channel += 1;
        if self.channel == self.channels {
            self.channel = 0;
            self.frame = (self.frame + 1) % (self.ring.len() / self.channels);
            self.ticks += 1;
        }
        result
    }

    fn reset(&mut self) {
        self.ring.fill(0.0);
        self.low.fill(0.0);
        self.body.fill(0.0);
        self.frame = 0;
        self.channel = 0;
        self.tail = None;
        self.ticks = 0;
    }
}

/// Pass-through source that tracks loudness (RMS over ~23 ms windows, smoothed) and
/// applies per-song normalization gain and crossfade ramps. `fade_out` is set by the audio
/// thread to the fade-out length in ms (0 = keep playing); a new value restarts it from
/// the current gain. On top of that, it fades to silence while `hushed`, and back up from
/// wherever it got to when that's cleared, so pausing and playing again quickly never jumps.
pub(super) struct Meter<S> {
    pub(super) inner: S,
    pub(super) status: Arc<AudioStatus>,
    /// Target normalization gain (f32 bits), applied per-source with a short glide so
    /// gapless loudness changes never step.
    pub(super) norm: Arc<AtomicU32>,
    pub(super) cur_norm: f32,
    pub(super) norm_alpha: f32,
    pub(super) fade_out: Arc<AtomicU32>,
    pub(super) seen_out: u32,
    pub(super) ramp: Option<Ramp>,
    pub(super) gate: Option<GaplessGate>,
    pub(super) aborted: bool,
    /// The pause fade's gain, how far it moves each sample (with the fade on, and off),
    /// and `silenced` as last seen.
    pub(super) pause: f32,
    pub(super) pause_step: f32,
    pub(super) instant_step: f32,
    pub(super) seen_silenced: u32,
    /// Automix's handoff curves rather than the straight-line fade.
    pub(super) mix: bool,
    pub(super) acc: f32,
    pub(super) n: u32,
    pub(super) smooth: f32,
    pub(super) tempo: Tempo,
    pub(super) analysis: Arc<OnceLock<Option<f32>>>,
    pub(super) analysis_acc: f32,
    pub(super) fx: Option<MixFx>,
}

/// How many windows Automix reads for a beat before it settles for the plain length.
pub(super) const TEMPO_PASSES: u8 = 4;

/// Rough tempo tracking for Automix's phrase length: the spacing that repeats most in
/// the music's loudness impulses over the last few seconds.
pub(super) struct Tempo {
    pub(super) prev: f32,
    pub(super) hist: [f32; 300],
    pub(super) count: usize,
    /// The song's tempo is settled; nothing more to analyse in it.
    pub(super) done: bool,
    /// How many windows have been read without a beat in them.
    pub(super) passes: u8,
    /// How many ms one loudness reading covers.
    pub(super) hop_ms: f32,
}

impl Tempo {
    fn new(hop_ms: f32) -> Self {
        Self { prev: 0.0, hist: [0.0; 300], count: 0, done: false, passes: 0, hop_ms }
    }

    // Bounded: a few windows of roughly six seconds each, and it stops the moment one of
    // them answers, whether or not a reliable beat was found in it.
    fn push(&mut self, e: f32) -> Option<f32> {
        if self.done {
            return None;
        }
        let flux = (e - self.prev).max(0.0);
        self.prev = e;
        self.hist[self.count] = flux;
        self.count += 1;
        if self.count < self.hist.len() {
            return None;
        }
        if let Some(bpm) = self.estimate() {
            self.done = true;
            return Some(bpm);
        }
        // An intro that says nothing yet is not a song without a beat: try the next
        // window, and stop while the mix still has time to use the answer.
        self.passes += 1;
        if self.passes >= TEMPO_PASSES {
            self.done = true;
        } else {
            self.hist.fill(0.0);
            self.count = 0;
        }
        None
    }

    fn estimate(&self) -> Option<f32> {
        let n = self.hist.len();
        let mean = self.hist.iter().sum::<f32>() / n as f32;
        let power = self.hist.iter().map(|e| (e - mean).powi(2)).sum::<f32>() / n as f32;
        if power <= 1e-12 {
            return None;
        }
        // Beats of 0.30–1.20 s, with the middle of that range preferred so half- and
        // double-time patterns land on the tempo people would tap.
        let lo = ((0.30 * 1000.0 / self.hop_ms) as usize).max(4);
        let hi = ((1.20 * 1000.0 / self.hop_ms) as usize).min(n / 2);
        let mut best = (0.0f32, 0usize);
        for lag in lo..=hi {
            let c: f32 = (lag..n).map(|i| (self.hist[i] - mean) * (self.hist[i - lag] - mean)).sum::<f32>() / (n - lag) as f32;
            let secs = lag as f32 * self.hop_ms / 1000.0;
            let prior = (-(secs / 0.5).ln().powi(2) / (2.0 * 0.4 * 0.4)).exp();
            let score = c / power * prior;
            if score > best.0 {
                best = (score, lag);
            }
        }
        if best.0 < 0.08 {
            return None;
        }
        let mut bpm = 60_000.0 / (best.1 as f32 * self.hop_ms);
        while bpm < 70.0 {
            bpm *= 2.0;
        }
        while bpm > 180.0 {
            bpm /= 2.0;
        }
        Some(bpm)
    }
}

impl<S: rodio::Source> Meter<S> {
    fn new(inner: S, status: Arc<AudioStatus>, fade_in_ms: u32, fade_out: Arc<AtomicU32>, mix: bool, analysis: Arc<OnceLock<Option<f32>>>) -> Self {
        let hop_ms = 2048.0 / (inner.sample_rate().get() as f32 * inner.channels().get() as f32) * 1000.0;
        let mut tempo = Tempo::new(hop_ms);
        tempo.done = analysis.get().is_some();
        let mut fx = if status.automix.load(Ordering::Relaxed) { MixFx::new(inner.sample_rate().get(), inner.channels().get()) } else { None };
        if let Some(fx) = &mut fx {
            fx.begin(analysis.get().copied().flatten().unwrap_or(0.0));
        }
        // A decoder put in mid-fade (a seek's) carries on from there; while paused, from silence.
        let pause = 1.0 - f32::from_bits(status.faded.load(Ordering::Relaxed));
        let seen_silenced = status.silenced.load(Ordering::Relaxed);
        let mut m = Self {
            inner, status, norm: Arc::new(AtomicU32::new(1f32.to_bits())), cur_norm: 1.0, norm_alpha: 1.0,
            fade_out, seen_out: 0, ramp: None, gate: None, aborted: false,
            pause, pause_step: 0.0, instant_step: 0.0, seen_silenced, mix, acc: 0.0, n: 0, smooth: 0.0, tempo, analysis, analysis_acc: 0.0, fx,
        };
        m.pause_step = 1.0 / m.samples(PAUSE_FADE_MS) as f32;
        m.instant_step = 1.0 / m.samples(INSTANT_FADE_MS) as f32;
        m.norm_alpha = 1.0 - (-1.0 / m.samples(NORM_GLIDE_TAU_MS) as f32).exp();
        if fade_in_ms > 0 {
            m.ramp = Some(if mix { Ramp::MixIn { at: 0, len: m.samples(fade_in_ms) } } else { Ramp::In { at: 0, len: m.samples(fade_in_ms) } });
        }
        m
    }

    fn with_norm(mut self, norm: Arc<AtomicU32>) -> Self {
        self.cur_norm = f32::from_bits(norm.load(Ordering::Relaxed));
        self.norm = norm;
        self
    }

    fn with_gate(mut self, gate: GaplessGate) -> Self {
        self.gate = Some(gate);
        self
    }

    fn samples(&self, ms: u32) -> u32 {
        let per_sec = self.inner.sample_rate().get() as u64 * self.inner.channels().get() as u64;
        (per_sec * ms as u64 / 1000).max(1) as u32
    }
}

impl<S: rodio::Source> Iterator for Meter<S> {
    type Item = rodio::Sample;
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(gate) = self.gate.take() {
            if gate.prev_failed.load(Ordering::Acquire) || self.status.hushed.load(Ordering::Acquire) || self.status.stop_at_end.load(Ordering::Relaxed)
                || self.status.wanted_gen.load(Ordering::Acquire) != gate.after
                || self.status.staged_gen.load(Ordering::Acquire) != gate.generation
                || gate.phase.compare_exchange(STAGED, STARTED, Ordering::AcqRel, Ordering::Acquire).is_err()
            {
                self.aborted = true;
                return None;
            }
            let _ = gate.tx.send(AudioCmd::GaplessStarted(gate.generation));
            // Resync pause and normalization gain with the outgoing song so sample #0 is seamless.
            self.pause = 1.0 - f32::from_bits(self.status.faded.load(Ordering::Relaxed));
            self.seen_silenced = self.status.silenced.load(Ordering::Relaxed);
            let prev = self.status.active_norm.load(Ordering::Relaxed);
            if prev != 0 {
                self.cur_norm = f32::from_bits(prev);
            }
        }
        if self.aborted {
            return None;
        }
        let out = self.fade_out.load(Ordering::Relaxed);
        if out != self.seen_out {
            self.seen_out = out;
            let from = self.ramp.map_or(1.0, Ramp::gain);
            let len = self.samples(out & !AUTOMIX_FADE);
            self.mix = out & AUTOMIX_FADE != 0;
            if self.mix && let Some(fx) = &mut self.fx {
                fx.begin(self.analysis.get().copied().flatten().unwrap_or(0.0));
            }
            self.ramp = Some(if self.mix { Ramp::MixOut { from, at: 0, len } } else { Ramp::Out { from, at: 0, len } });
        }
        if let Some(Ramp::Out { at, len, .. } | Ramp::MixOut { at, len, .. }) = self.ramp
            && at >= len
        {
            return None;
        }
        let target_norm = f32::from_bits(self.norm.load(Ordering::Relaxed));
        if self.cur_norm != target_norm {
            let diff = target_norm - self.cur_norm;
            self.cur_norm = if diff.abs() < 1e-5 { target_norm } else { self.cur_norm + diff * self.norm_alpha };
        }
        if self.seen_out == 0 {
            self.status.active_norm.store(self.cur_norm.to_bits(), Ordering::Relaxed);
        }
        let mut s = self.inner.next()? * self.cur_norm;
        if !self.tempo.done {
            self.analysis_acc += s * s;
        }
        if let Some(fx) = &mut self.fx {
            s = fx.process(s, self.ramp);
        }
        if let Some(ramp) = &mut self.ramp {
            s *= ramp.gain();
            match ramp {
                Ramp::In { at, len } | Ramp::MixIn { at, len } => {
                    *at += 1;
                    if *at >= *len {
                        self.ramp = None;
                    }
                }
                Ramp::Out { at, .. } | Ramp::MixOut { at, .. } => *at += 1,
            }
        }
        let silenced = self.status.silenced.load(Ordering::Relaxed);
        if silenced != self.seen_silenced {
            self.seen_silenced = silenced;
            self.pause = 0.0;
        }
        let target = if self.status.hushed.load(Ordering::Relaxed) { 0.0 } else { 1.0 };
        if self.pause != target {
            let step = if self.status.instant_pause.load(Ordering::Relaxed) { self.instant_step } else { self.pause_step };
            self.pause = if target > self.pause { (self.pause + step).min(1.0) } else { (self.pause - step).max(0.0) };
            // Not a song fading out: the playing one is what a new decoder follows.
            if self.seen_out == 0 {
                self.status.faded.store((1.0 - self.pause).to_bits(), Ordering::Relaxed);
            }
        }
        s *= self.pause;
        self.acc += s * s;
        self.n += 1;
        if self.n == 2048 {
            let rms = (self.acc / 2048.0).sqrt();
            // Fast attack, slow release, like a VU meter.
            let k = if rms > self.smooth { 0.6 } else { 0.08 };
            self.smooth += (rms - self.smooth) * k;
            // A song fading out is no longer the one the visuals follow.
            if self.seen_out == 0 {
                self.status.level.store(self.smooth.min(1.0).to_bits(), Ordering::Relaxed);
                if self.status.automix.load(Ordering::Relaxed) && !self.tempo.done {
                    let bpm = self.tempo.push((self.analysis_acc / 2048.0).sqrt());
                    if self.tempo.done {
                        let _ = self.analysis.set(bpm);
                        self.status.bpm.store(bpm.unwrap_or(0.0).to_bits(), Ordering::Relaxed);
                        log::debug!("audio: tempo analysis complete: {bpm:?}");
                    }
                }
            }
            self.acc = 0.0;
            self.analysis_acc = 0.0;
            self.n = 0;
        }
        let s = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
        Some(s)
    }
}

impl<S: rodio::Source> rodio::Source for Meter<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }
    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        self.inner.try_seek(pos)?;
        self.ramp = None;
        self.acc = 0.0;
        self.analysis_acc = 0.0;
        self.n = 0;
        if let Some(fx) = &mut self.fx {
            fx.reset();
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct VolumeSlider {
    pub(super) app: f32,
    pub(super) speaker: Option<(u64, f32)>,
    pub(super) logarithmic: bool,
}

impl VolumeSlider {
    fn level(&self) -> f32 {
        self.speaker.map_or(self.app, |(_, level)| level)
    }

    fn edit(&mut self, value: f32, speaker: Option<u64>, logarithmic: bool, active_speaker: Option<u64>) -> bool {
        if let Some(target) = speaker {
            if let Some((generation, level)) = &mut self.speaker
                && *generation == target && active_speaker == Some(target)
            {
                *level = value;
                return true;
            }
        } else {
            self.app = Self::convert(value, logarithmic, self.logarithmic);
        }
        false
    }

    fn set_curve(&mut self, on: bool) {
        self.app = Self::convert(self.app, self.logarithmic, on);
        self.logarithmic = on;
    }

    fn convert(value: f32, from: bool, to: bool) -> f32 {
        match (from, to) {
            (true, false) => value.powi(3),
            (false, true) => value.cbrt(),
            _ => value,
        }
    }
}

#[derive(Clone)]
pub struct AudioHandle {
    pub(super) tx: Sender<AudioCmd>,
    pub status: Arc<AudioStatus>,
}

impl AudioHandle {
    pub fn send(&self, cmd: AudioCmd) {
        let _ = self.tx.send(cmd);
    }

    pub fn volume(&self) -> f32 {
        self.status.volume.lock().unwrap().level()
    }

    /// How the network speakers picked are doing.
    pub fn remote_state(&self) -> RemoteState {
        self.status.remote.lock().unwrap().clone()
    }

    /// The app's own volume, to save: not a speaker's, while one's is on the slider.
    pub fn own_volume(&self) -> f32 {
        self.status.volume.lock().unwrap().app
    }

    pub fn set_normalize(&self, level: Normalize) {
        self.status.normalize.store(level as u8, Ordering::Relaxed);
        self.status.limit.store(level != Normalize::Off, Ordering::Relaxed);
        self.send(AudioCmd::Refresh);
    }

    /// How far normalization turns the playing song up (positive) or down, in dB; None
    /// when it leaves it as it is (off, or there's no loudness figure for it).
    pub fn normalization(&self) -> Option<f32> {
        Some(f32::from_bits(self.status.norm_db.load(Ordering::Relaxed))).filter(|d| !d.is_nan())
    }

    /// Switches the slider's curve, moving it so the music stays as loud as it was.
    pub fn set_log_volume(&self, on: bool) {
        self.send(AudioCmd::LogVolume(on));
    }

    pub fn set_crossfade(&self, secs: u32) {
        self.status.crossfade_ms.store(secs * 1000, Ordering::Relaxed);
        if secs > 0 {
            self.send(AudioCmd::ClearNext);
        }
    }

    /// Whether consecutive songs chain sample-accurately without a pause between them.
    pub fn set_gapless(&self, on: bool) {
        self.status.gapless.store(on, Ordering::Relaxed);
        if !on {
            self.send(AudioCmd::ClearNext);
        }
    }

    /// Whether pausing fades out and playing again fades back in; off, both are instant.
    pub fn set_pause_fade(&self, on: bool) {
        self.status.instant_pause.store(!on, Ordering::Relaxed);
        // Wakes the audio thread: a pause fading out now finishes quickly.
        self.send(AudioCmd::Refresh);
    }

    pub fn set_skip_silence(&self, on: bool) {
        self.status.skip_silence.store(on, Ordering::Relaxed);
    }

    /// Takes effect at once, gliding there. `no_clip` turns everything down by the
    /// curve's highest boost, leaving room for it in loud songs.
    pub fn set_eq(&self, on: bool, gains: &eq::Gains, no_clip: bool) {
        self.status.eq.set(on, gains, no_clip);
    }

    /// Takes effect at once.
    pub fn set_speed(&self, speed: f32) {
        self.status.speed.set(speed);
    }

    /// Whether the speed leaves the pitch alone, or takes it along like a record.
    pub fn set_keep_pitch(&self, on: bool) {
        self.status.speed.set_keep_pitch(on);
    }

    /// Automix's handoff shape for the crossfade (see `Ramp::MixIn`).
    pub fn set_automix(&self, on: bool) {
        self.status.automix.store(on, Ordering::Relaxed);
    }

    pub fn set_volume(&self, v: f32) {
        let slider = self.status.volume.lock().unwrap();
        self.send(AudioCmd::Volume { value: v, speaker: slider.speaker.map(|(generation, _)| generation), logarithmic: slider.logarithmic });
    }
}

/// A seek that needs a new decoder built over the stream buffer (off the audio thread).
pub(super) struct SeekJob {
    pub(super) shared: Arc<Shared>,
    pub(super) pos: Duration,
    /// For a live seek (a jam): the host position and when it was, to catch up after the build.
    pub(super) live: Option<(Duration, std::time::Instant)>,
    pub(super) generation: u64,
    pub(super) seek: u64,
}

/// Build a decoder for `j` (it may wait for the download) and hand it to the audio thread.
/// `pending`: the seek asked for since, if any.
pub(super) fn build_seek(mut j: SeekJob, pending: &std::sync::Mutex<Option<SeekJob>>, tx: &Sender<AudioCmd>) {
    let seekable = !j.pos.is_zero();
    let decoder = stream::decoder(j.shared.clone(), seekable);
    // That may have waited a long time (the download, the index). A seek in the same song
    // asked for meanwhile takes this decoder, which can go anywhere, rather than have it
    // dropped as stale and another built.
    if seekable && decoder.is_ok() {
        let mut next = pending.lock().unwrap();
        if next.as_ref().is_some_and(|n| n.generation == j.generation && !n.pos.is_zero()) {
            j = next.take().unwrap();
        }
    }
    let SeekJob { shared, pos, live, generation, seek } = j;
    let res = decoder.map_err(|e| e.to_string()).and_then(|mut d| {
        // Building it may have waited for the download: catch up.
        let pos = live.map_or(pos, |(p, at)| p + at.elapsed());
        if seekable {
            rodio::Source::try_seek(&mut d, pos).map_err(|e| e.to_string())?;
        }
        Ok((d, pos))
    });
    match res {
        Ok((decoder, pos)) => {
            let _ = tx.send(AudioCmd::Replace { generation, seek, decoder, at: pos, seekable });
        }
        Err(e) => {
            let event = match shared.failure() {
                Some(failure) => AudioEvent::Interrupted { generation, at: pos, failure },
                None => AudioEvent::Error(format!("Seek failed: {e}")),
            };
            let _ = tx.send(AudioCmd::SeekFailed { generation, seek, event });
        }
    }
}

/// A song fading out under the next one, kept until it's silent.
pub(super) struct Fading {
    pub(super) player: Player,
    /// Where the fading song is up to, on its own clock (see `Tempo`).
    pub(super) song_ms: Arc<AtomicU64>,
    pub(super) shared: Option<Arc<Shared>>,
    pub(super) norm: Arc<AtomicU32>,
    pub(super) out: Arc<AtomicU32>,
    /// Still at full volume, waiting for the next song to start (as Morphe does): when
    /// that was asked for, and how much of this song was left then.
    pub(super) waiting: Option<(Instant, Option<Duration>)>,
    /// The song ended on its own rather than being skipped: this handoff gets the whole
    /// musical phrase.
    pub(super) natural: bool,
}

pub(super) type SourceSlot<S> = Arc<std::sync::Mutex<Option<S>>>;

/// Rodio owns this entry until the preceding song ends. The command thread can
/// take its decoder back until the mixer first pulls it.
pub(super) struct PendingSource<S> {
    pub(super) slot: SourceSlot<S>,
    pub(super) inner: Option<S>,
    pub(super) rate: rodio::SampleRate,
    pub(super) channels: rodio::ChannelCount,
    pub(super) span: Option<usize>,
    pub(super) duration: Option<Duration>,
}

impl<S: rodio::Source> PendingSource<S> {
    fn new(source: S) -> Self {
        Self { rate: source.sample_rate(), channels: source.channels(), span: source.current_span_len(),
            duration: source.total_duration(), slot: Arc::new(std::sync::Mutex::new(Some(source))), inner: None }
    }
}

impl<S: rodio::Source> Iterator for PendingSource<S> {
    type Item = rodio::Sample;
    fn next(&mut self) -> Option<Self::Item> {
        if self.inner.is_none() { self.inner = self.slot.lock().unwrap().take(); }
        self.inner.as_mut()?.next()
    }
}

impl<S: rodio::Source> rodio::Source for PendingSource<S> {
    fn channels(&self) -> rodio::ChannelCount { self.inner.as_ref().map_or(self.channels, rodio::Source::channels) }
    fn sample_rate(&self) -> rodio::SampleRate { self.inner.as_ref().map_or(self.rate, rodio::Source::sample_rate) }
    fn total_duration(&self) -> Option<Duration> { self.duration }
    fn current_span_len(&self) -> Option<usize> { self.inner.as_ref().map_or(self.span, rodio::Source::current_span_len) }
    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        if let Some(source) = self.inner.as_mut() { source.try_seek(pos) }
        else if let Some(source) = self.slot.lock().unwrap().as_mut() { source.try_seek(pos) }
        else { Ok(()) }
    }
}

/// A song queued right behind the playing one in `player` for gapless handoff.
pub(super) struct Queued {
    pub(super) source: SourceSlot<Meter<tempo::Tempo<TrackDecoder>>>,
    pub(super) metadata: Box<GaplessMetadata>,
    pub(super) generation: u64,
    pub(super) shared: Arc<Shared>,
    pub(super) fallback_duration_ms: u64,
    pub(super) fade_out: Arc<AtomicU32>,
    pub(super) song_ms: Arc<AtomicU64>,
    pub(super) norm: Arc<AtomicU32>,
    pub(super) phase: Arc<AtomicU8>,
}

/// How far before a song ends to open and queue the next song's decoder for gapless playback.
pub(super) const GAPLESS_STAGE_BEFORE: Duration = Duration::from_secs(10);

impl Fading {
    /// Start the fade-out, over what's left of the song if that's shorter. Returns its length.
    fn start(&mut self, crossfade: u32, automix: bool) -> u32 {
        let left = self.waiting.take().and_then(|(at, left)| Some(left?.saturating_sub(at.elapsed())));
        let len = crossfade.min(left.map_or(u32::MAX, |l| l.as_millis() as u32)).max(QUICK_FADE_MS);
        self.out.store(len | if automix { AUTOMIX_FADE } else { 0 }, Ordering::Relaxed);
        len
    }
}

impl Drop for Fading {
    fn drop(&mut self) {
        if let Some(s) = &self.shared {
            s.cancel();
        }
    }
}

/// Fade-outs shorter than this would click: a crossfade cut short by another skip, or
/// one too close to the end of the song.
pub(super) const QUICK_FADE_MS: u32 = 40;

/// How long pausing fades out, and resuming fades back in, like foobar2000 and Spotify:
/// short enough not to hold anything up, long enough not to sound cut off.
pub(super) const PAUSE_FADE_MS: u32 = 200;

/// With the fade off (Settings › Sound), pausing and playing again still ramp, this
/// briefly: too short to hear, but cutting off at full volume would click.
pub(super) const INSTANT_FADE_MS: u32 = 5;

/// Time constant for smoothing normalization gain changes across gapless transitions
/// (or when toggling normalization mid-song), preventing an audible step click.
pub(super) const NORM_GLIDE_TAU_MS: u32 = 5;

/// One-shot gate checked on sample #0 of a queued gapless track: aborts cleanly if
/// cancelled, pausing, or the previous download failed; otherwise signals handoff.
pub(super) const STAGED: u8 = 0;
pub(super) const STARTED: u8 = 1;
pub(super) const CANCELLED: u8 = 2;

pub(super) struct GaplessGate {
    pub(super) after: u64,
    pub(super) generation: u64,
    pub(super) phase: Arc<AtomicU8>,
    pub(super) prev_failed: Arc<AtomicBool>,
    pub(super) tx: Sender<AudioCmd>,
}

/// How long after a pause the players really pause: once the fade has gone through the
/// device's buffer.
pub(super) const PAUSE_AFTER: Duration = Duration::from_millis(PAUSE_FADE_MS as u64 + 60);
/// The same with the fade off.
pub(super) const INSTANT_PAUSE_AFTER: Duration = Duration::from_millis(INSTANT_FADE_MS as u64 + 60);

/// When a pause due at `pause_at` really pauses the players: with the fade turned off
/// on the way (`instant`), once the rest of it has gone the quick way.
pub(super) fn pause_due(pause_at: Option<Instant>, instant: bool, now: Instant) -> Option<Instant> {
    match instant {
        true => pause_at.map(|at| at.min(now + INSTANT_PAUSE_AFTER)),
        false => pause_at,
    }
}

/// How long before the sleep timer pauses the music starts turning down, so it fades
/// away instead of stopping in the middle of a bar.
pub(super) const SLEEP_FADE: Duration = Duration::from_secs(60);

/// The sleep timer's minutes, running in the audio thread.
#[derive(Clone, Copy, Debug)]
pub(super) struct SleepTimer {
    pub(super) at: Instant,
    /// `SLEEP_FADE`, or what's left when set if that's less, so a short timer starts loud.
    pub(super) fade: Duration,
}

impl SleepTimer {
    fn new(at: Instant, now: Instant) -> Self {
        Self { at, fade: SLEEP_FADE.min(at.saturating_duration_since(now)) }
    }

    /// The players' share of the volume at `now`: full until the fade, then down to nothing
    /// when it pauses. Cubic, like the logarithmic slider, so it sounds like an even fade and
    /// doesn't stay loud for most of it.
    fn gain(&self, now: Instant) -> f32 {
        let left = self.at.saturating_duration_since(now);
        if left >= self.fade {
            return 1.0;
        }
        (left.as_secs_f32() / self.fade.as_secs_f32()).powi(3)
    }
}

/// What the sleep timer leaves of the volume. `hush` is set once the timer has gone off,
/// until the players have paused, so the music doesn't come back up during the pause's own
/// fade; after that, playing again is at full volume.
pub(super) fn sleep_gain(sleep: Option<SleepTimer>, hush: bool, paused: bool, now: Instant) -> f32 {
    match sleep {
        Some(t) => t.gain(now),
        None if hush && !paused => 0.0,
        None => 1.0,
    }
}

/// How long the volume takes to come all the way back up when the timer is called off.
pub(super) const SLEEP_RISE: Duration = Duration::from_millis(300);

/// How long a song keeps playing at full volume for the next one to load before it
/// fades out anyway.
pub(super) const HANDOFF_WAIT: Duration = Duration::from_secs(3);

/// The players' share of the volume: the slider's, or nothing (full) while network
/// speakers play, the slider then setting the speaker's own volume, which it changes at once.
pub(in crate::audio) fn bar_gain(status: &AudioStatus, output: &Output) -> f32 {
    if output.remote.is_some() { return 1.0; }
    let slider = status.volume.lock().unwrap();
    if slider.logarithmic { slider.app.powi(3) } else { slider.app }
}

/// A resume can open another output before the loop's usual slider handoff runs.
pub(in crate::audio) fn resume_players(output: &mut Output, status: &AudioStatus, player: &Player, fading: &[Fading], sleep_vol: f32) {
    output.sync_slider(status);
    let gain = bar_gain(status, output) * sleep_vol;
    for p in std::iter::once(player).chain(fading.iter().map(|f| &f.player)) {
        p.set_volume(gain);
        p.play();
    }
}

/// Automix counts its mix in bars of four beats: eight bars normally, sixteen on a song
/// long enough to hold them, and never more than 32 — nor longer than this, or than a
/// third of the song.
pub(super) const AUTOMIX_BARS: f32 = 8.0;
pub(super) const AUTOMIX_BARS_LONG: f32 = 16.0;
pub(super) const AUTOMIX_MAX_BARS: f32 = 32.0;
pub(super) const AUTOMIX_MAX_MS: u32 = 45_000;
pub(super) const AUTOMIX_MIN_MS: u32 = 4_000;

/// How long the mix runs, in ms. Automix works it out from the bars and the tempo it
/// hears in the outgoing song; a plain crossfade uses its setting.
pub(super) fn mix_ms(status: &AudioStatus, length: Option<Duration>) -> u32 {
    let crossfade = status.crossfade_ms.load(Ordering::Relaxed);
    if !status.automix.load(Ordering::Relaxed) {
        return crossfade;
    }
    let bpm = f32::from_bits(status.bpm.load(Ordering::Relaxed));
    if !(40.0..=240.0).contains(&bpm) {
        // Nothing to count bars with yet: the crossfade length stands in.
        return crossfade;
    }
    let bars = if length.is_some_and(|d| d >= Duration::from_secs(240)) { AUTOMIX_BARS_LONG } else { AUTOMIX_BARS };
    let ms = (bars.min(AUTOMIX_MAX_BARS) * 4.0 * 60_000.0 / bpm) as u32;
    let ms = ms.clamp(AUTOMIX_MIN_MS, AUTOMIX_MAX_MS);
    // A short song saves room for its own mix: a third of it at most.
    length.map_or(ms, |d| ms.min((d.as_millis() as u32 / 3).max(QUICK_FADE_MS)))
}

/// The level volume normalization brings songs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Normalize {
    Off,
    /// YouTube's (and Spotify's) -14 LUFS.
    #[default]
    Normal,
    /// -19 LUFS, like Spotify's Quiet: more songs line up without being turned up.
    Quiet,
}

impl Normalize {
    pub const ALL: [Self; 3] = [Self::Off, Self::Normal, Self::Quiet];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Normal => "Normal",
            Self::Quiet => "Quiet",
        }
    }

    /// As saved: "1" and "0" are what the on/off switch saved before.
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "0",
            Self::Normal => "1",
            Self::Quiet => "quiet",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL.into_iter().find(|l| l.key() == key).unwrap_or_default()
    }

    fn from_u8(v: u8) -> Self {
        Self::ALL.get(v as usize).copied().unwrap_or(Self::Off)
    }

    /// The level, in dB from YouTube's -14 LUFS target.
    fn offset_db(self) -> f32 {
        if self == Self::Quiet { -5.0 } else { 0.0 }
    }
}

/// The most normalization turns a quiet song up. Past this the limiter would be holding
/// it down all the time, which flattens it.
pub(super) const MAX_BOOST_DB: f32 = 6.0;

/// What volume normalization does to a song, in dB: brings it from the loudness YouTube
/// measured to the level picked, turning loud songs down and quiet ones up (up to
/// `MAX_BOOST_DB`; the limiter keeps their peaks from clipping). None when it leaves it
/// as it is: off, or no loudness figure (yt-dlp's streams, podcast feeds).
pub(super) fn norm_db(status: &AudioStatus, shared: Option<&Shared>) -> Option<f32> {
    let level = Normalize::from_u8(status.normalize.load(Ordering::Relaxed));
    if level == Normalize::Off {
        return None;
    }
    Some((level.offset_db() - shared?.loudness_db?).min(MAX_BOOST_DB))
}

pub(super) fn norm_gain(status: &AudioStatus, shared: Option<&Shared>) -> f32 {
    norm_db(status, shared).map_or(1.0, |db| 10f32.powf(db / 20.0))
}

/// Keeps what normalization does to the playing song, for the UI to show.
pub(super) fn show_norm(status: &AudioStatus, shared: Option<&Shared>) {
    status.norm_db.store(norm_db(status, shared).unwrap_or(f32::NAN).to_bits(), Ordering::Relaxed);
}

/// The output device. Players play into a mixer of our own that the device pulls
/// from, so when the device goes away (Bluetooth headphones disconnecting) or the
/// default changes (them reconnecting), a new one carries on from the same samples
/// without touching the players or the songs in them.

#[cfg(test)]
mod tests;
