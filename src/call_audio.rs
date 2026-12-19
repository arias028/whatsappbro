//! Call audio: the microphone and the speaker through fastframe-audio.
//!
//! The engine runs a 16 kHz mono clock, 960 samples to a frame, and talks in `i16`.
//! fastframe-audio opens whatever the platform's own audio system offers (PipeWire, PulseAudio or
//! ALSA, CoreAudio, WASAPI) at the rate and channel count that device wants, in `f32`, and this
//! module converts between the two.
//!
//! The engine's channel stays stable while a device is chosen or lost, and only the reader or the
//! writer behind it is replaced.
//!
//! What the microphone hears of the speaker is taken back out before the engine gets it
//! ([`echo`]): the speaker's output hands the far end's voice, as it plays it, to the microphone
//! side's echo canceller through a [`FarEnd`] the two share.
//!
//! Devices are picked by the system's own id for them (fastframe-audio's `DeviceId`), which stays
//! the same when a device is renamed and tells apart two devices with the same name; the picker
//! shows their names.

use std::num::NonZero;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rodio::buffer::SamplesBuffer;

pub mod chain;
pub mod dump;
pub mod echo;

pub use echo::FarEnd;

/// The engine's audio clock: 16 kHz mono.
pub const RATE: u32 = 16_000;
/// Samples in one engine frame: 60 ms at [`RATE`].
pub const FRAME_SAMPLES: usize = 960;
/// Device audio is converted a block at a time, so a device that only delivers a little at once
/// still makes progress and the remainder is carried rather than padded.
const BLOCK_MS: usize = 20;
/// How many frames the engine may queue for the speaker before it sheds them.
///
/// The engine writes one 20 ms slice every 20 ms and drops the frame when this channel is full, so
/// whatever is here is the burst the speaker may absorb before the peer's voice starts breaking up.
///
/// The capacity is counted in whole engine frames, not in slices: one frame is [`FRAME_SAMPLES`],
/// which is 60 ms at [`RATE`], so sixteen of them was about 960 ms — nearly a second of the peer's
/// voice arriving late before the queue began shedding, not the three hundred milliseconds the
/// comment claimed. Five frames is the 300 ms the design wants, and it still sits above the
/// engine's own jitter cushion rather than under it.
pub const SPEAKER_QUEUE: usize = 5;
/// How long the sink may hold audio without playing any of it before the stream is restarted.
///
/// A device that stops draining is not a slow consumer to catch up with: the queue only grows and
/// the peer is silent for the rest of the call. Half a second is far above anything a healthy sink
/// needs for 60 ms of audio and far below the point where waiting has any value.
const STALLED: Duration = Duration::from_millis(500);
/// How long a stream that has not played a single sample is given to start playing one.
///
/// A sink that has never moved is not a sink that stopped: a suspended device, a Bluetooth headset
/// still connecting, or a PipeWire graph that a new stream (a camera, a video player) has just
/// relinked all take longer than half a second to play their first sample. Judging them stalled on
/// the same clock as a dead stream tears down the very stream that was about to play, and every
/// restart throws away the audio queued behind it, so the call loses its sound to its own recovery.
/// Two seconds is far above any start-up a working device needs and far below leaving a dead one
/// silent for the rest of the call.
const STARTUP: Duration = Duration::from_millis(2_000);
/// How long the sink is excused from the stall clock after a new media stream relinks the audio
/// graph.
///
/// Turning a camera on opens a second stream on this machine's audio graph, and the graph relinks
/// every stream on it while the new one settles: the sink stops draining for as long as that takes,
/// which is routinely longer than the half-second stall window. Judged by that window the call
/// tore its own player down the moment the camera came on, dropped the peer's audio queued behind
/// it, and reopened the stream into the same relink: the sound did not come back while the
/// microphone, the video and the signaling all kept working. Three seconds is above any relink a
/// working graph needs and below leaving a dead device holding the call, and the window only opens
/// when the call itself says a stream came or went.
const RELINK_GRACE: Duration = Duration::from_millis(3_000);
/// How many times a sink may be restarted without ever having played before the selected device is
/// given up for the system default.
///
/// A device that takes frames and never plays one is a device that is not there any more, whatever
/// its name says. Retrying it forever is a call that is silent for its whole length with no counter
/// moving and nothing on screen to explain it, so the pump stops trusting the name it was given and
/// says so.
const UNPLAYED_RESTARTS_BEFORE_DEFAULT: usize = 3;
/// How long a pump waits before reopening a device that would not open.
const RETRY: Duration = Duration::from_millis(500);
/// How long a reader waits for the microphone's next sample.
const BACKOFF: Duration = Duration::from_millis(5);
/// How long a microphone may deliver nothing before it is taken for gone and reopened.
const MIC_SILENT: Duration = Duration::from_secs(1);
/// How often the echo canceller says in the log how much echo it takes out.
const ECHO_REPORT: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------------------
// Conversion
// ---------------------------------------------------------------------------

/// Mixes interleaved device samples down to one channel.
fn mono(interleaved: &[f32], channels: u16) -> Vec<f32> {
    let channels = usize::from(channels.max(1));
    if channels == 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
        .collect()
}

/// Resamples one channel of `f32` between two rates by linear interpolation, keeping pitch.
///
/// The engine's rate and a device's rate are rarely the same (16 kHz against 44.1 or 48 kHz), and
/// handing either side the other's samples would play the peer's voice at the wrong speed. Linear
/// interpolation is enough for speech and adds no dependency beyond the ones already linked.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 || to == 0 {
        return input.to_vec();
    }
    let step = f64::from(from) / f64::from(to);
    let out_len = ((input.len() as f64) / step).floor() as usize;
    (0..out_len)
        .map(|index| {
            let at = index as f64 * step;
            let first = at as usize;
            let fraction = (at - first as f64) as f32;
            let a = input[first];
            let b = input.get(first + 1).copied().unwrap_or(a);
            a + (b - a) * fraction
        })
        .collect()
}

/// Turns device audio into whole engine frames.
///
/// A device delivers whatever it likes per read; the engine only ever wants 960 samples at 16 kHz,
/// so the remainder of a read is carried into the next one rather than padded or dropped, and no
/// frame boundary drifts.
struct Converter {
    layout: Layout,
    /// Samples at [`RATE`] not yet packed into a frame.
    pending: Vec<f32>,
    /// Takes the speaker's echo out, a chunk at a time, before samples are packed.
    canceller: Option<echo::Canceller>,
    /// Samples at [`RATE`] not yet a whole chunk for the canceller.
    raw: Vec<f32>,
}

impl Converter {
    fn new(channels: u16, rate: u32) -> Self {
        Self {
            layout: Layout { rate, channels },
            pending: Vec::new(),
            canceller: None,
            raw: Vec::with_capacity(2 * echo::CHUNK),
        }
    }

    /// Runs every chunk through `canceller` before it is packed into frames.
    fn cancelling(mut self, canceller: echo::Canceller) -> Self {
        self.canceller = Some(canceller);
        self
    }

    /// The interleaved samples one read should pull: one block of them.
    fn block(&self) -> usize {
        let per_channel = (self.layout.rate as usize / (1000 / BLOCK_MS)).max(1);
        per_channel * usize::from(self.layout.channels.max(1))
    }

    /// Converts interleaved device samples and appends every whole engine frame to `out`.
    fn push(&mut self, interleaved: &[f32], out: &mut Vec<Vec<i16>>) {
        let mono = mono(interleaved, self.layout.channels);
        let at_rate = resample(&mono, self.layout.rate, RATE);
        match &mut self.canceller {
            Some(canceller) => {
                self.raw.extend_from_slice(&at_rate);
                let (whole, left) = self.raw.as_chunks_mut::<{ echo::CHUNK }>();
                let left = left.len();
                for chunk in whole {
                    canceller.process(chunk);
                    self.pending.extend_from_slice(chunk);
                }
                let done = self.raw.len() - left;
                self.raw.drain(..done);
            }
            None => self.pending.extend_from_slice(&at_rate),
        }
        while self.pending.len() >= FRAME_SAMPLES {
            out.push(
                self.pending
                    .drain(..FRAME_SAMPLES)
                    .map(|sample| (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)
                    .collect(),
            );
        }
    }
}

/// The rate and channel count one device wants, and the conversion into them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    rate: u32,
    channels: u16,
}

impl Layout {
    /// Turns an engine frame into the interleaved samples this device wants.
    fn convert(&self, frame: &[i16]) -> Vec<f32> {
        let mono: Vec<f32> = frame
            .iter()
            .map(|sample| f32::from(*sample) / f32::from(i16::MAX))
            .collect();
        let at_rate = resample(&mono, RATE, self.rate);
        if self.channels <= 1 {
            return at_rate;
        }
        let channels = usize::from(self.channels);
        let mut out = Vec::with_capacity(at_rate.len() * channels);
        for sample in at_rate {
            out.extend(std::iter::repeat_n(sample, channels));
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Devices
// ---------------------------------------------------------------------------

/// The microphones the platform reports, as `(id, label)`.
///
/// The id is the system's own for the device, as for [`speakers`]. Monitors of outputs are not
/// listed.
pub fn microphones() -> Vec<(String, String)> {
    match crate::audio::microphones() {
        Ok(inputs) => dedupe(
            inputs
                .into_iter()
                .map(|(id, name)| {
                    let label = if name.is_empty() {
                        "Microphone".to_owned()
                    } else {
                        name
                    };
                    (id, label)
                })
                .collect(),
        ),
        Err(error) => {
            log::warn!("[CALL] the input device list could not be read: {error}");
            Vec::new()
        }
    }
}

/// The speakers the platform reports, as `(id, label)`.
///
/// The id is the system's own for the device (fastframe-audio's `DeviceId`), which stays the same
/// when the device is renamed and tells apart two with the same name. Devices that only swallow
/// sound (ALSA's `null`) are not listed.
pub fn speakers() -> Vec<(String, String)> {
    match fastframe_audio::output_devices() {
        Ok(devices) => dedupe(
            devices
                .into_iter()
                .map(|device| {
                    let label = if device.name.is_empty() {
                        "Speaker".to_owned()
                    } else {
                        device.name
                    };
                    (device.id.as_str().to_owned(), label)
                })
                .collect(),
        ),
        Err(error) => {
            log::warn!("[CALL] the output device list could not be read: {error}");
            Vec::new()
        }
    }
}

/// Keeps one entry per name, in label order, which is what a picker wants.
fn dedupe(mut found: Vec<(String, String)>) -> Vec<(String, String)> {
    found.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    found.dedup_by(|a, b| a.0 == b.0);
    found
}

/// What a call needs that this machine cannot open, if anything.
///
/// The pumps behind the microphone and the speaker retry an open that fails, which is the right
/// answer to a device that vanished mid-call and the wrong one before a call exists: without this
/// check a machine with no microphone would ring the peer, connect, and carry silence with nothing
/// on screen to explain it. So the devices are looked for first, and their absence fails the call
/// with something the reader can act on instead of a call that looks healthy.
pub fn unavailable(microphone: Option<&str>, speaker: Option<&str>) -> Option<&'static str> {
    if !input_available(microphone) {
        return Some("microphone");
    }
    if !output_available(speaker) {
        return Some("speaker");
    }
    None
}

/// Whether the microphone a call would really open can be had.
fn input_available(selected: Option<&str>) -> bool {
    let listed: Option<Vec<String>> = crate::audio::microphones()
        .ok()
        .map(|inputs| inputs.into_iter().map(|(id, _)| id).collect());
    let any = listed.as_ref().is_some_and(|ids| !ids.is_empty());
    chosen_available(selected, listed.as_deref(), || any)
}

/// Whether the speaker a call would really open can be had.
fn output_available(selected: Option<&str>) -> bool {
    let listed: Option<Vec<String>> = fastframe_audio::output_devices().ok().map(|devices| {
        devices
            .into_iter()
            .map(|device| device.id.as_str().to_owned())
            .collect()
    });
    let any = listed.as_ref().is_some_and(|ids| !ids.is_empty());
    chosen_available(selected, listed.as_deref(), || any)
}

/// Whether the device a call would open can be had: the one the user picked, or the system default
/// when nothing is picked.
///
/// A named device is looked for in what discovery found, so a machine whose *default* is busy still
/// takes a call aimed at a device the user chose. The default is asked for only when nothing is
/// named, which is what `None` means. `listed` is `None` when discovery could not
/// run at all, which is not the same as an empty machine: a broken helper must not refuse a call,
/// so a selection stands on it, the way `resolve_devices` keeps one.
fn chosen_available(
    selected: Option<&str>,
    listed: Option<&[String]>,
    default_ok: impl FnOnce() -> bool,
) -> bool {
    match selected {
        Some(name) => match listed {
            Some(names) => names.iter().any(|known| known == name),
            None => true,
        },
        None => default_ok(),
    }
}

/// Where the microphone's samples come from: this machine's device, or a test's stand-in.
///
/// The pump, the fallback rules and the framing above stay exactly as they are whichever this is,
/// so what a test covers is the real behaviour rather than a second implementation of it.
enum Mic {
    Real(Box<crate::audio::Microphone>),
    /// Installed only by a test, and only while its guard lives.
    #[cfg(test)]
    Fake(fake::Microphone),
}

impl Mic {
    fn channels(&self) -> u16 {
        match self {
            Mic::Real(microphone) => microphone.channels(),
            #[cfg(test)]
            Mic::Fake(microphone) => microphone.channels,
        }
    }

    fn rate(&self) -> u32 {
        match self {
            Mic::Real(microphone) => microphone.rate(),
            #[cfg(test)]
            Mic::Fake(microphone) => microphone.rate,
        }
    }

    /// The device's clock, for the latency the echo canceller allows for.
    fn clock(&self) -> Option<fastframe_audio::Clock> {
        match self {
            Mic::Real(microphone) => Some(microphone.clock()),
            #[cfg(test)]
            Mic::Fake(_) => None,
        }
    }

    /// Whether the stream stopped recording what the reader expects (#507), so it reopens it.
    fn failed(&mut self) -> bool {
        match self {
            Mic::Real(microphone) => microphone.failed(),
            #[cfg(test)]
            Mic::Fake(_) => false,
        }
    }

    /// The next sample, waiting for it; `None` when the device went away: it failed, or delivered
    /// nothing for [`MIC_SILENT`].
    fn next(&mut self) -> Option<f32> {
        match self {
            Mic::Real(microphone) => {
                let started = Instant::now();
                loop {
                    if let Some(sample) = microphone.next() {
                        return Some(sample);
                    }
                    if microphone.failed() || started.elapsed() >= MIC_SILENT {
                        return None;
                    }
                    std::thread::sleep(BACKOFF);
                }
            }
            #[cfg(test)]
            Mic::Fake(microphone) => microphone.next(),
        }
    }
}

fn open_microphone(device: Option<&str>) -> Result<Mic, String> {
    #[cfg(test)]
    if let Some(microphone) = fake::open_microphone(device) {
        return Ok(Mic::Fake(microphone));
    }
    let target = match device {
        Some(id) => {
            // fastframe-audio records from the default when an id matches nothing; the call wants
            // to know, so it can say the microphone it picked is gone.
            let listed = crate::audio::microphones()
                .map_err(|error| format!("the input devices could not be listed: {error}"))?;
            if !listed.iter().any(|(listed, _)| listed == id) {
                return Err(format!("the microphone {id} is not available"));
            }
            fastframe_audio::Device::Id(fastframe_audio::DeviceId::new(id))
        }
        None => fastframe_audio::Device::Default,
    };
    crate::audio::Microphone::open(target, "call microphone", true)
        .map(|microphone| Mic::Real(Box::new(microphone)))
}

/// An open speaker: an output of the call's own, on the device the call picked, and the player
/// queued on its mixer.
enum Sink {
    Real {
        output: Box<crate::audio::MixOutput>,
        player: rodio::Player,
        layout: Layout,
        /// Set once the output lost what it was playing, so the writer reopens it.
        lost: bool,
    },
    /// Installed only by a test, and only while its guard lives.
    #[cfg(test)]
    Fake(fake::Speaker),
}

fn open_sink(device: Option<&str>, far_end: &FarEnd) -> Result<Sink, String> {
    #[cfg(test)]
    if let Some(speaker) = fake::open_speaker(device) {
        return Ok(Sink::Fake(speaker));
    }
    let target = match device {
        Some(id) => {
            // fastframe-audio plays the default when an id matches nothing; the call wants to
            // know, so it can say the device it picked is gone.
            let listed = fastframe_audio::output_devices()
                .map_err(|error| format!("the output devices could not be listed: {error}"))?;
            if !listed.iter().any(|device| device.id.as_str() == id) {
                return Err(format!("the speaker {id} is not available"));
            }
            fastframe_audio::Device::Id(fastframe_audio::DeviceId::new(id))
        }
        None => fastframe_audio::Device::Default,
    };
    let tap: Box<dyn crate::audio::Monitor> = Box::new(far_end.tap());
    let output = crate::audio::MixOutput::open(target, None, true, Some(tap))
        .map_err(|error| format!("the speaker could not be opened: {error}"))?;
    far_end.played_through(output.clock());
    Ok(Sink::real(output))
}

impl Sink {
    fn real(output: crate::audio::MixOutput) -> Self {
        let (rate, channels) = output.format();
        let player = rodio::Player::connect_new(output.mixer());
        Sink::Real {
            output: Box::new(output),
            player,
            layout: Layout { rate, channels },
            lost: false,
        }
    }

    /// The rate and channel count this device wants, which the engine's frames are converted to.
    fn layout(&self) -> Layout {
        match self {
            Sink::Real { layout, .. } => *layout,
            #[cfg(test)]
            Sink::Fake(speaker) => speaker.layout(),
        }
    }

    fn append(&self, samples: Vec<f32>) {
        match self {
            Sink::Real { player, layout, .. } => {
                player.append(SamplesBuffer::new(
                    NonZero::new(layout.channels).unwrap_or(NonZero::<u16>::MIN),
                    NonZero::new(layout.rate)
                        .unwrap_or(NonZero::new(48_000).expect("48 kHz is not zero")),
                    samples,
                ));
                player.play();
            }
            #[cfg(test)]
            Sink::Fake(speaker) => speaker.append(samples),
        }
    }

    /// How far the stream has played, which is how a stuck device is told from a busy one.
    fn position(&self) -> Duration {
        match self {
            Sink::Real { player, .. } => player.get_pos(),
            #[cfg(test)]
            Sink::Fake(speaker) => speaker.position(),
        }
    }

    /// Whether the stream lost what it plays (#507), so the writer reopens it. Keeps the output on
    /// a working device on the way, so it is asked for each frame.
    fn failed(&mut self) -> bool {
        match self {
            Sink::Real { output, lost, .. } => {
                *lost |= output.maintain("call speaker").lost;
                *lost
            }
            #[cfg(test)]
            Sink::Fake(speaker) => speaker.failed(),
        }
    }

    /// Whether everything handed to the sink has been played.
    fn empty(&self) -> bool {
        match self {
            Sink::Real { player, .. } => player.empty(),
            #[cfg(test)]
            Sink::Fake(speaker) => speaker.empty(),
        }
    }
}

// ---------------------------------------------------------------------------
// The microphone
// ---------------------------------------------------------------------------

/// The microphone side: a channel the engine owns, refilled from whichever device is selected.
///
/// The channel is created once and handed to the engine once. A device change replaces the reader
/// behind it, still writing into that same channel, so nothing about the call's codec or stream
/// state is rebuilt for a device switch.
pub struct AudioInput {
    /// Asks the pump to restart on another device; dropping it stops the pump.
    swap: Option<async_channel::Sender<Option<String>>>,
    /// Set when the pump gave up on the selected device and reopened on the system default.
    pub fell_back: async_channel::Receiver<()>,
    /// How many readers this call's pump has opened.
    ///
    /// Nothing in a call reads it: it is how a test tells a device change, which rebinds the stream
    /// behind the engine's channel, from a reader that was restarted, and how it sees that a mute
    /// restarts nothing at all.
    pub opens: Arc<AtomicUsize>,
}

impl AudioInput {
    /// Starts the microphone, cancelling the echo of what the call's speaker plays into `far_end`.
    pub fn spawn(
        target: Option<String>,
        far_end: &FarEnd,
    ) -> (Self, async_channel::Receiver<Vec<i16>>) {
        let (out, rx) = async_channel::bounded::<Vec<i16>>(4);
        // Unbounded so a device the user picks while the pump is busy is never dropped: a capacity
        // of one would silently discard the newer selection when two arrive before the pump reads
        // the first, and `bind` has no way to report that. The pump drains them in order, so the
        // last one wins and what the picker shows stays what the stream is bound to.
        let (swap, swaps) = async_channel::unbounded::<Option<String>>();
        let (fell, fell_back) = async_channel::bounded::<()>(1);
        // One per call, read by the test above and written by the pump below, so a reader that
        // survives a mute or a rebind is told from one that was started again.
        let opens = Arc::new(AtomicUsize::new(0));
        tokio::spawn(mic_pump(
            out,
            swaps,
            fell,
            target.clone(),
            Arc::clone(&opens),
            far_end.clone(),
        ));
        (
            Self {
                swap: Some(swap),
                fell_back,
                opens,
            },
            rx,
        )
    }

    /// Rebinds the microphone, keeping the engine's channel alive.
    pub fn bind(&self, target: Option<String>) {
        if let Some(swap) = &self.swap {
            let _ = swap.try_send(target);
        }
    }

    /// Stops the reader: dropping the swap sender is the pump's stop signal.
    pub fn stop(&mut self) {
        self.swap = None;
    }
}

async fn mic_pump(
    out: async_channel::Sender<Vec<i16>>,
    swaps: async_channel::Receiver<Option<String>>,
    fell: async_channel::Sender<()>,
    initial: Option<String>,
    opens: Arc<AtomicUsize>,
    far_end: FarEnd,
) {
    let mut target = initial;
    loop {
        let reader = match MicReader::start(target.as_deref(), &far_end) {
            Ok(reader) => {
                opens.fetch_add(1, Ordering::Relaxed);
                reader
            }
            Err(error) => {
                log::error!("[CALL] microphone stream failed: {error}");
                if target.is_some() {
                    // A device that is gone will not come back by being asked again.
                    log::warn!(
                        "[CALL] microphone {target:?} could not be opened; using the default input"
                    );
                    target = None;
                    let _ = fell.try_send(());
                }
                // The engine dropped its port: the call is over, so stop retrying an open that no
                // one is waiting for rather than spinning on a dead device for the rest of the
                // process' life.
                if out.is_closed() {
                    return;
                }
                tokio::time::sleep(RETRY).await;
                continue;
            }
        };
        let mut swapped = false;
        loop {
            tokio::select! {
                frame = reader.frames.recv() => {
                    match frame {
                        Ok(frame) => {
                            if out.send(frame).await.is_err() {
                                // The engine dropped its port: the call is over.
                                return;
                            }
                        }
                        Err(_) => break,
                    }
                }
                requested = swaps.recv() => {
                    match requested {
                        Ok(next) => {
                            log::info!("[CALL] microphone device changed to {next:?}");
                            target = next;
                        }
                        Err(_) => return,
                    }
                    swapped = true;
                    break;
                }
            }
        }
        let delivered = reader.delivered.load(Ordering::Relaxed);
        drop(reader);
        // A headset switched off leaves its stream delivering nothing: reopen on the system default
        // so the peer hears the call rather than silence, and let the call say what moved.
        if !delivered && !swapped && target.is_some() {
            log::warn!("[CALL] microphone {target:?} delivered nothing; using the default input");
            target = None;
            let _ = fell.try_send(());
        }
    }
}

/// Reads the microphone on its own thread, turning device frames into engine frames.
struct MicReader {
    stop: Arc<AtomicBool>,
    frames: async_channel::Receiver<Vec<i16>>,
    /// Set once a frame reached the engine, which tells a silent device from a gone one.
    delivered: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl MicReader {
    fn start(device: Option<&str>, far_end: &FarEnd) -> Result<Self, String> {
        let (tx, rx) = async_channel::bounded::<Vec<i16>>(4);
        let stop = Arc::new(AtomicBool::new(false));
        let delivered = Arc::new(AtomicBool::new(false));
        let (ready, opened) = std::sync::mpsc::channel::<Result<(), String>>();
        let name = device.map(str::to_owned);
        let far_end = far_end.clone();
        let drain = rx.clone();
        let thread = {
            let stop = Arc::clone(&stop);
            let delivered = Arc::clone(&delivered);
            std::thread::Builder::new()
                .name("call-microphone".to_owned())
                .spawn(move || {
                    read_microphone(
                        name.as_deref(),
                        &tx,
                        &drain,
                        &stop,
                        &delivered,
                        &ready,
                        far_end,
                    )
                })
                .map_err(|error| format!("the microphone thread could not start: {error}"))?
        };
        match opened.recv() {
            Ok(Ok(())) => Ok(Self {
                stop,
                frames: rx,
                delivered,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => Err("the microphone thread ended before it opened a stream".to_owned()),
        }
    }
}

impl Drop for MicReader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The thread owns the only sender. If it is parked waiting for room, the reader waking on
        // its stop flag ends it; nothing here can close the channel from this side.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read_microphone(
    device: Option<&str>,
    tx: &async_channel::Sender<Vec<i16>>,
    drain: &async_channel::Receiver<Vec<i16>>,
    stop: &AtomicBool,
    delivered: &AtomicBool,
    ready: &std::sync::mpsc::Sender<Result<(), String>>,
    far_end: FarEnd,
) {
    let mut microphone = match open_microphone(device) {
        Ok(microphone) => {
            let _ = ready.send(Ok(()));
            microphone
        }
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let canceller = echo::Canceller::new(far_end, microphone.clock(), echo::Stages::All);
    let mut converter =
        Converter::new(microphone.channels(), microphone.rate()).cancelling(canceller);
    let mut block = vec![0.0_f32; converter.block()];
    let mut frames = Vec::new();
    let mut reported = Instant::now();
    let mut replaced = 0_usize;
    let mut replaced_logged = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if reported.elapsed() >= ECHO_REPORT {
            reported = Instant::now();
            if let Some(canceller) = &mut converter.canceller {
                log::info!("[CALL] echo canceller: {}", canceller.report());
            }
        }
        if microphone.failed() {
            // The pump opens another once this returns; the wait keeps a device that fails every
            // stream from being reopened in a loop.
            log::warn!("[CALL] the microphone stream keeps failing; reopening it");
            drop(microphone);
            std::thread::sleep(RETRY);
            return;
        }
        for slot in &mut block {
            match microphone.next() {
                Some(sample) => *slot = sample,
                // The device went away mid-read.
                None => return,
            }
        }
        frames.clear();
        converter.push(&block, &mut frames);
        for frame in frames.drain(..) {
            match offer(tx, drain, frame) {
                Offered::Sent => delivered.store(true, Ordering::Relaxed),
                Offered::Replaced => {
                    delivered.store(true, Ordering::Relaxed);
                    replaced += 1;
                }
                Offered::Closed => return,
            }
        }
        if replaced > 0 && replaced_logged.elapsed() >= ECHO_REPORT {
            replaced_logged = Instant::now();
            log::debug!("[CALL] the engine was not reading: {replaced} microphone frames let go");
            replaced = 0;
        }
    }
}

/// What became of a frame [`offer`] handed on.
#[derive(Debug, PartialEq, Eq)]
enum Offered {
    Sent,
    /// The queue was full, so the oldest frame in it was let go to make room.
    Replaced,
    /// Nobody reads the queue any more.
    Closed,
}

/// Hands a microphone frame on without ever waiting for room.
///
/// The reader must keep reading the device in real time. When it waited for a queue the engine was
/// not reading yet (a call being answered, before its media is up), the device's ring filled
/// behind it and stayed full: every sample after that reached the echo canceller, and the peer,
/// as late as the wait had been. A second late is past the longest echo path the canceller
/// searches, so it never found the echo, and the peer heard us a second late too. So the queue
/// keeps the newest frames instead, and the oldest is let go: `drain` is a receiver of the same
/// queue, used for nothing else.
fn offer(
    tx: &async_channel::Sender<Vec<i16>>,
    drain: &async_channel::Receiver<Vec<i16>>,
    frame: Vec<i16>,
) -> Offered {
    match tx.try_send(frame) {
        Ok(()) => Offered::Sent,
        Err(async_channel::TrySendError::Closed(_)) => Offered::Closed,
        Err(async_channel::TrySendError::Full(frame)) => {
            let _ = drain.try_recv();
            match tx.try_send(frame) {
                Err(async_channel::TrySendError::Closed(_)) => Offered::Closed,
                // Another reader took the room first; this frame is the one let go.
                Ok(()) | Err(async_channel::TrySendError::Full(_)) => Offered::Replaced,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The speaker
// ---------------------------------------------------------------------------

/// The speaker side: the engine's frames written to whichever device is selected.
pub struct AudioOutput {
    swap: Option<async_channel::Sender<Option<String>>>,
    /// Set when the pump gave up on the selected device and reopened on the system default.
    pub fell_back: async_channel::Receiver<()>,
    /// How many writer streams this call's pump has opened.
    ///
    /// Nothing in a call reads it: it is how a test tells a device change, which rebinds the stream
    /// behind the engine's channel, from a writer that was torn down and restarted, and how the
    /// call's own diagnostics tell a sink that is being restarted from one that is simply playing.
    pub opens: Arc<AtomicUsize>,
    /// How many times a stream that had been playing was restarted after it stopped draining.
    pub stalls: Arc<AtomicUsize>,
    /// How many times the sink was torn down and reopened for any reason, played or not.
    ///
    /// Kept apart from `stalls` because the two answer different questions: `stalls` is a device
    /// that was playing and stopped, and this is every restart, so a device that never plays at all
    /// is visible as a run of opens rather than as no stall at all.
    pub restarts: Arc<AtomicUsize>,
    /// When the current grace window closes, if one is open.
    relink: Arc<Mutex<Option<Instant>>>,
}

impl AudioOutput {
    /// Starts the speaker, handing what it plays to `far_end` for the microphone's echo
    /// canceller.
    pub fn spawn(
        target: Option<String>,
        far_end: &FarEnd,
    ) -> (Self, async_channel::Sender<Vec<i16>>) {
        let (tx, rx) = async_channel::bounded::<Vec<i16>>(SPEAKER_QUEUE);
        // Unbounded for the same reason the microphone's is: a newer device selection must not be
        // dropped because the previous one has not been read yet.
        let (swap, swaps) = async_channel::unbounded::<Option<String>>();
        let (fell, fell_back) = async_channel::bounded::<()>(1);
        let opens = Arc::new(AtomicUsize::new(0));
        let stalls = Arc::new(AtomicUsize::new(0));
        let restarts = Arc::new(AtomicUsize::new(0));
        let relink = Arc::new(Mutex::new(None));
        tokio::spawn(play_pump(
            rx,
            swaps,
            fell,
            target.clone(),
            SpeakerHealth {
                opens: Arc::clone(&opens),
                stalls: Arc::clone(&stalls),
                restarts: Arc::clone(&restarts),
                relink: Arc::clone(&relink),
            },
            far_end.clone(),
        ));
        (
            Self {
                swap: Some(swap),
                fell_back,
                opens,
                stalls,
                restarts,
                relink,
            },
            tx,
        )
    }

    /// Whether the call has ever opened a relink window, which is what a call's own test asks.
    ///
    /// Not whether one is open now: the test's switch to a camera that does not exist can take
    /// longer than the window to fail (macOS's camera stack does), and the window has then already
    /// closed again by the time the test looks.
    #[cfg(test)]
    pub(crate) fn relink_told(&self) -> bool {
        self.relink
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    /// Says a new media stream has just been opened or closed here, which relinks the streams
    /// already on this machine's audio graph.
    ///
    /// Called by the call when the camera starts or stops, so the sink is not judged stalled while
    /// the graph settles around the new stream. It only ever widens a window; it can neither stop
    /// nor restart anything by itself.
    pub fn relink(&self) {
        let mut until = self
            .relink
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *until = Some(Instant::now() + RELINK_GRACE);
    }

    /// Rebinds the speaker, keeping the engine's channel alive.
    pub fn bind(&self, target: Option<String>) {
        if let Some(swap) = &self.swap {
            let _ = swap.try_send(target);
        }
    }

    /// Stops the writer: dropping the swap sender is the pump's stop signal.
    pub fn stop(&mut self) {
        self.swap = None;
    }
}

/// What one call's speaker keeps about itself, handed to the pump as one thing.
///
/// Three counters and a window, which are four questions about one stream: how many were opened,
/// how many that had played stopped draining, how many were reopened at all, and how long a stream
/// the call just opened or closed is still being excused from the stall clock. Kept together so the
/// pump's signature stays about the audio rather than about bookkeeping.
#[derive(Clone)]
struct SpeakerHealth {
    opens: Arc<AtomicUsize>,
    stalls: Arc<AtomicUsize>,
    restarts: Arc<AtomicUsize>,
    relink: Arc<Mutex<Option<Instant>>>,
}

async fn play_pump(
    rx: async_channel::Receiver<Vec<i16>>,
    swaps: async_channel::Receiver<Option<String>>,
    fell: async_channel::Sender<()>,
    initial: Option<String>,
    health: SpeakerHealth,
    far_end: FarEnd,
) {
    let SpeakerHealth {
        opens,
        stalls,
        restarts,
        relink,
    } = health;
    let mut target = initial;
    // Restarts in a row that never played a sample. Reset by any stream that plays one, so this
    // counts a device that is not there rather than a busy one.
    let mut unplayed = 0_usize;
    loop {
        let writer = match SpkWriter::start(target.as_deref(), Arc::clone(&relink), &far_end) {
            Ok(writer) => {
                opens.fetch_add(1, Ordering::Relaxed);
                writer
            }
            Err(error) => {
                log::error!("[CALL] speaker stream failed: {error}");
                if target.is_some() {
                    log::warn!(
                        "[CALL] speaker {target:?} could not be opened; using the default output"
                    );
                    target = None;
                    let _ = fell.try_send(());
                }
                // The engine dropped its port: the call is over, so stop retrying an open that no
                // one is waiting for rather than spinning on a dead device for the rest of the
                // process' life.
                if rx.is_closed() {
                    return;
                }
                tokio::time::sleep(RETRY).await;
                continue;
            }
        };
        let mut finished = false;
        let mut swapped = false;
        loop {
            tokio::select! {
                frame = rx.recv() => {
                    match frame {
                        Ok(frame) => {
                            if writer.send(frame).await.is_err() {
                                // The writer ended, either from a stall or from its device going away.
                                break;
                            }
                        }
                        Err(_) => {
                            finished = true;
                            break;
                        }
                    }
                }
                requested = swaps.recv() => {
                    match requested {
                        Ok(next) => {
                            log::info!("[CALL] speaker device changed to {next:?}");
                            target = next;
                        }
                        Err(_) => finished = true,
                    }
                    swapped = true;
                    break;
                }
            }
        }
        let accepted = writer.accepted.load(Ordering::Relaxed);
        let stalled = writer.stalled.load(Ordering::Relaxed);
        let played = writer.played.load(Ordering::Relaxed);
        drop(writer);
        if finished {
            return;
        }
        if stalled && accepted {
            restarts.fetch_add(1, Ordering::Relaxed);
            if played {
                unplayed = 0;
                // It had been playing, so this is a device that stopped draining rather than one
                // that never started: counted, because that is the difference between a call whose
                // audio went quiet on its own and one that never had any.
                stalls.fetch_add(1, Ordering::Relaxed);
            } else {
                unplayed += 1;
                log::warn!(
                    "[CALL] speaker stream was reopened without playing anything ({unplayed} in a row)"
                );
            }
            // A device that has taken frames without playing one, three streams running, is not a
            // device that is about to start: it is a name this machine no longer answers to. Going
            // back to the default output is the only thing left that can make the call audible, and
            // saying so is what turns a silent call into a reportable one.
            if unplayed >= UNPLAYED_RESTARTS_BEFORE_DEFAULT && target.is_some() {
                log::warn!(
                    "[CALL] speaker {target:?} has played nothing across {unplayed} streams; using the default output"
                );
                target = None;
                unplayed = 0;
                let _ = fell.try_send(());
            }
            // A stream that played frames was merely stalled, so it keeps the device the user
            // picked rather than being demoted to the system default over one bad moment. What is
            // queued is already older than the restart, and playing it late would only add delay,
            // so it is dropped and the engine's channel refills at its own pace.
            while rx.try_recv().is_ok() {}
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }
        if played {
            unplayed = 0;
        }
        // A sink that accepted no audio was pointing at a device that is gone: reopen on the system
        // default instead of retrying a target that will never take a frame.
        if !accepted && !swapped && target.is_some() {
            log::warn!("[CALL] speaker {target:?} accepted nothing; using the default output");
            target = None;
            let _ = fell.try_send(());
        }
    }
}

/// Writes engine frames to the speaker on its own thread.
struct SpkWriter {
    stop: Arc<AtomicBool>,
    frames: async_channel::Sender<Vec<i16>>,
    /// Set once a frame reached the sink, which tells a device that is gone from one that is quiet.
    accepted: Arc<AtomicBool>,
    /// Set when the sink stopped draining, so the pump restarts it.
    stalled: Arc<AtomicBool>,
    /// Set once the stream has played, which is what tells a stream that never started from one
    /// that was playing and stopped.
    played: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SpkWriter {
    fn start(
        device: Option<&str>,
        relink: Arc<Mutex<Option<Instant>>>,
        far_end: &FarEnd,
    ) -> Result<Self, String> {
        let (tx, rx) = async_channel::bounded::<Vec<i16>>(SPEAKER_QUEUE);
        let stop = Arc::new(AtomicBool::new(false));
        let accepted = Arc::new(AtomicBool::new(false));
        let stalled = Arc::new(AtomicBool::new(false));
        let played = Arc::new(AtomicBool::new(false));
        let (ready, opened) = std::sync::mpsc::channel::<Result<(), String>>();
        let name = device.map(str::to_owned);
        let far_end = far_end.clone();
        let thread = {
            let stop = Arc::clone(&stop);
            let accepted = Arc::clone(&accepted);
            let played = Arc::clone(&played);
            let stalled = Arc::clone(&stalled);
            std::thread::Builder::new()
                .name("call-speaker".to_owned())
                .spawn(move || {
                    write_speaker(
                        name.as_deref(),
                        &rx,
                        &stop,
                        SpeakerFlags {
                            accepted: &accepted,
                            stalled: &stalled,
                            played: &played,
                        },
                        &relink,
                        &ready,
                        &far_end,
                    )
                })
                .map_err(|error| format!("the speaker thread could not start: {error}"))?
        };
        match opened.recv() {
            Ok(Ok(())) => Ok(Self {
                stop,
                frames: tx,
                accepted,
                stalled,
                played,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => Err("the speaker thread ended before it opened a stream".to_owned()),
        }
    }

    async fn send(&self, frame: Vec<i16>) -> Result<(), ()> {
        self.frames.send(frame).await.map_err(|_| ())
    }
}

impl Drop for SpkWriter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Closing the channel wakes a writer parked in `recv_blocking`.
        self.frames.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The three flags one speaker stream reports itself through.
///
/// A struct because each is one fact about the same stream, and the writer's signature is about the
/// audio rather than about how many `AtomicBool`s it takes to describe it.
struct SpeakerFlags<'a> {
    /// Set once a frame reached the sink, which tells a device that is gone from one that is quiet.
    accepted: &'a AtomicBool,
    /// Set when the sink stopped draining, so the pump restarts it.
    stalled: &'a AtomicBool,
    /// Set once the stream has played, which is what tells a stream that never started from one
    /// that was playing and stopped.
    played: &'a AtomicBool,
}

fn write_speaker(
    device: Option<&str>,
    frames: &async_channel::Receiver<Vec<i16>>,
    stop: &AtomicBool,
    flags: SpeakerFlags<'_>,
    relink: &Mutex<Option<Instant>>,
    ready: &std::sync::mpsc::Sender<Result<(), String>>,
    far_end: &FarEnd,
) {
    let SpeakerFlags {
        accepted,
        stalled,
        played,
    } = flags;
    let mut sink = match open_sink(device, far_end) {
        Ok(sink) => {
            let _ = ready.send(Ok(()));
            sink
        }
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let mut last_position = Duration::ZERO;
    let mut quiet_since: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        let frame = match frames.recv_blocking() {
            Ok(frame) => frame,
            // The pump dropped its end: the call is over, or the device is being changed.
            Err(_) => return,
        };
        if stop.load(Ordering::Relaxed) {
            return;
        }
        sink.append(sink.layout().convert(&frame));
        accepted.store(true, Ordering::Relaxed);
        if sink.failed() {
            // Reopened the way a stalled stream is.
            log::warn!("[CALL] the speaker stream keeps failing; reopening it");
            stalled.store(true, Ordering::Relaxed);
            return;
        }
        let position = sink.position();
        if position > last_position {
            // The stream is playing, so from here anything that stops it is a stall rather than a
            // start-up that is still in progress.
            played.store(true, Ordering::Relaxed);
            quiet_since = None;
        } else if !sink.empty() {
            // Nothing has played while audio is queued. A stream that has never played gets the
            // whole start-up window; one that was playing gets the stall window, which is where
            // the peer's voice would otherwise be stuck behind a device that stopped draining.
            //
            // Either window is widened while a stream the call just opened or closed is still
            // relinking this machine's audio graph: that pause is the graph's, not the device's,
            // and tearing the stream down over it is what took the peer's voice away with the
            // camera on.
            let base = if played.load(Ordering::Relaxed) {
                STALLED
            } else {
                STARTUP
            };
            let limit = match relink_left(relink) {
                Some(left) => base.max(left),
                None => base,
            };
            let since = *quiet_since.get_or_insert_with(Instant::now);
            if since.elapsed() > limit {
                log::warn!(
                    "[CALL] the speaker has not played for {:?}; reopening the stream",
                    since.elapsed()
                );
                stalled.store(true, Ordering::Relaxed);
                return;
            }
        } else {
            quiet_since = None;
        }
        last_position = position;
    }
}

/// How long the sink is still excused from the stall clock, if a relink is in flight.
fn relink_left(relink: &Mutex<Option<Instant>>) -> Option<Duration> {
    let guard = relink.lock().unwrap_or_else(|error| error.into_inner());
    (*guard)?.checked_duration_since(Instant::now())
}

/// A device backend a test installs in place of this machine's devices.
///
/// Only the device at the bottom is replaced. The pumps, the fallback rules, the framing and the
/// stall handling above stay exactly what a call runs, so these tests cover the real behaviour
/// instead of a second implementation of it, and a machine with no microphone or no speaker no
/// longer decides what they see.
#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
