use super::*;

pub(super) struct Output {
    pub(super) mixer: Mixer,
    /// Our mixer's output while no device has it; the device's `Bridge` holds it.
    pub(super) slot: Arc<std::sync::Mutex<Option<MixerSource>>>,
    pub(super) sink: Option<MixerDeviceSink>,
    /// The network speakers playing, in place of `sink`.
    pub(super) remote: Option<destination::Stream>,
    /// The network speakers being connected to (`Destination::key`): a sound card playing
    /// meanwhile goes on till they're ready.
    /// Each attempt has its own number (`AudioCmd::Connected`'s).
    pub(super) connecting: Option<(String, u64)>,
    /// The last handshake started, till it's back. Still theirs if the speakers are picked
    /// again meanwhile (another picked, then them): a second one would find them busy with it.
    pub(super) handshake: Option<(String, u64)>,
    pub(super) attempt: u64,
    /// A decoder is being built; no speaker should take samples until it lands.
    pub(super) seeking: bool,
    /// Whether to try the network speakers picked. Off once they failed or hung up, so the
    /// check for a new device doesn't keep taking them back (from another device playing
    /// on them); on again when the music's asked for.
    pub(super) remote_retry: bool,
    /// What went wrong with the network speakers, for the UI to show.
    pub(super) notice: Option<String>,
    /// The level the speaker playing said it was at, for the slider to take on.
    pub(super) speaker_level: Option<f32>,
    /// The device in use (cpal's id, or the speakers' `Destination::key`), to notice the
    /// default changing.
    pub(super) device: Option<String>,
    /// Where the user picked; Windows' default stands in while it's not there.
    pub(super) destination: Destination,
    /// Set by the device's error callback.
    pub(super) lost: Arc<AtomicBool>,
    pub(super) generation: u64,
    pub(super) checked: Instant,
}

impl Output {
    /// Doesn't open the device: the first song does. Also whether there's one to open.
    pub(super) fn new(destination: Destination) -> (Self, bool) {
        // Mix at the device's own format, so the usual case needs no conversion.
        let device = target(card(&destination));
        let found = device.is_some();
        let config = device.and_then(|d| d.default_output_config().ok());
        let channels = config.as_ref().and_then(|c| std::num::NonZero::new(c.channels())).unwrap_or(std::num::NonZero::new(2).unwrap());
        let rate = config.as_ref().and_then(|c| std::num::NonZero::new(c.sample_rate())).unwrap_or(std::num::NonZero::new(48_000).unwrap());
        let (mixer, source) = rodio::mixer::mixer(channels, rate);
        let lost = Arc::new(AtomicBool::new(false));
        if destination.is_remote() {
            destination::discover();
        }
        let output = Self {
            mixer,
            slot: Arc::new(std::sync::Mutex::new(Some(source))),
            sink: None,
            remote: None,
            connecting: None,
            handshake: None,
            attempt: 0,
            seeking: false,
            remote_retry: true,
            notice: None,
            speaker_level: None,
            device: None,
            destination,
            lost,
            generation: 0,
            checked: Instant::now(),
        };
        (output, found)
    }

    /// Whether a device (or speaker) has the mixer, or a speaker's about to.
    pub(super) fn is_open(&self) -> bool {
        self.pulled() || self.connecting.is_some()
    }

    /// Whether something's taking the mixer's samples, so what's done to a player happens.
    pub(super) fn pulled(&self) -> bool {
        self.sink.is_some() || self.remote.is_some()
    }

    /// Lets go of the device or speaker. A handshake still going is forgotten: its session
    /// is dropped when it comes.
    pub(super) fn close(&mut self) {
        self.sink = None;
        self.remote = None;
        self.connecting = None;
        self.retire_reporter();
    }

    /// Whether the speakers in use pause themselves: see `destination::Stream::pauses`.
    pub(super) fn pauses(&self) -> bool {
        self.remote.as_ref().is_some_and(destination::Stream::pauses)
    }

    /// Drops what the speaker has buffered, so a pause, seek or new song is heard now
    /// rather than their `Kind::latency` later. A sound card's buffer is too short to matter.
    pub(super) fn flush(&self) {
        if let Some(a) = &self.remote {
            a.flush();
        }
    }

    pub(super) fn seek_hold(&mut self, hold: bool) {
        if self.seeking != hold {
            self.seeking = hold;
            if let Some(a) = &self.remote {
                a.seek_hold(hold);
            }
        }
    }

    /// The network speakers picked, if they're all on the network and worth trying: what
    /// to call them, and the way to play them together.
    pub(super) fn remote_target(&self) -> Option<(String, Kind, Vec<destination::Receiver>)> {
        let Destination::Remote { kind, members } = &self.destination else { return None };
        let found = destination::find_all(members).filter(|_| self.remote_retry)?;
        // The way picked, while they all still have it; otherwise the best they share.
        let kind = Some(*kind).filter(|&k| destination::all_have(&found, k)).or_else(|| destination::shared_kind(&found))?;
        Some((self.destination.key(), kind, found))
    }

    /// Our mixer's output, back from the device that had it. A stream that failed on its
    /// own hands it back as its thread exits, which can be just after it reported the error.
    pub(super) fn take_source(&self) -> Option<MixerSource> {
        let waited = Instant::now();
        loop {
            if let Some(source) = self.slot.lock().unwrap().take() {
                return Some(source);
            }
            if waited.elapsed() > Duration::from_secs(1) {
                log::warn!("audio: mixer still held by the old device");
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(super) fn retire_reporter(&mut self) {
        self.generation += 1;
        self.lost = Arc::new(AtomicBool::new(false));
    }

    /// Sends `DeviceLost` once, when the device (or speaker) in use goes.
    pub(super) fn reporter(&self, tx: Sender<AudioCmd>) -> impl Fn() + Clone + Send + 'static {
        let lost = self.lost.clone();
        let generation = self.generation;
        move || {
            if !lost.swap(true, Ordering::Relaxed) {
                let _ = tx.send(AudioCmd::DeviceLost(generation));
            }
        }
    }

    /// Connecting to the speakers came back (`AudioCmd::Connected`): plays through them, or
    /// says why not (in `notice`) and returns false, for the sound card to stand in.
    pub(super) fn connected(&mut self, name: &str, kind: Kind, session: anyhow::Result<Box<destination::Session>>, tx: Sender<AudioCmd>, status: &AudioStatus) -> bool {
        let installed = session.and_then(|session| {
            // The sound card that played meanwhile gives the mixer back.
            self.sink = None;
            self.retire_reporter();
            // Failing from here, the sound card stands in, and isn't left to try them again
            // (and fail again) at once: `open` would otherwise connect anew.
            let source = self.take_source().ok_or_else(|| anyhow::anyhow!("the audio wasn't handed over")).inspect_err(|_| self.remote_retry = false)?;
            let bridge = Bridge::new(source, self.slot.clone(), status);
            let volume = session.volume();
            let stream = (*session).play(bridge, self.seeking, self.reporter(tx))?;
            Ok((stream, volume))
        });
        match installed {
            Ok((stream, volume)) => {
                self.speaker_level = volume;
                status.latency_ms.store(kind.latency().as_millis() as u32 + limiter::LOOKAHEAD_MS, Ordering::Relaxed);
                log::info!("audio: playing on {} speaker {name:?}", kind.label());
                *status.remote.lock().unwrap() = RemoteState::Playing;
                self.remote = Some(stream);
                true
            }
            Err(e) => {
                log::warn!("audio: {} speaker {name:?}: {e:#}", kind.label());
                self.remote_retry = false;
                let reason = destination::describe(kind, &e);
                self.notice = Some(format!("Couldn't play on {name}: {reason}"));
                *status.remote.lock().unwrap() = RemoteState::Failed(reason);
                false
            }
        }
    }

    /// The slider follows the installed speaker; the app's own level stays separate.
    pub(super) fn sync_slider(&mut self, status: &AudioStatus) -> bool {
        let active = self.remote.as_ref().map(|_| self.generation);
        let mut slider = status.volume.lock().unwrap();
        if active == slider.speaker.map(|(generation, _)| generation) {
            return false;
        }
        slider.speaker = active.map(|generation| (generation, self.speaker_level.take().unwrap_or(slider.app)));
        true
    }

    /// Opens the picked device, or the default one. False if there's none to open.
    pub(super) fn open(&mut self, tx: Sender<AudioCmd>, status: &AudioStatus) -> bool {
        self.checked = Instant::now();
        // Connecting to speakers takes a while (seconds, for an AirPlay 2 one's clock), so
        // it goes on elsewhere and comes back as `AudioCmd::Connected`. Failing, the sound
        // card stands in, as for one unplugged.
        if let Some((key, kind, members)) = self.remote_target() {
            if self.connecting.as_ref().is_some_and(|(k, _)| *k == key) {
                return true;
            }
            // A sound card playing goes on till the speakers are ready (`connected`).
            if self.remote.take().is_some() {
                self.retire_reporter();
            }
            self.device = Some(key.clone());
            *status.remote.lock().unwrap() = RemoteState::Connecting;
            if let Some(going) = self.handshake.clone().filter(|(k, _)| *k == key) {
                self.connecting = Some(going);
                return true;
            }
            self.attempt += 1;
            let attempt = self.attempt;
            self.connecting = Some((key.clone(), attempt));
            self.handshake = Some((key, attempt));
            let back = tx.clone();
            let spawned = std::thread::Builder::new().name("speaker-connect".into()).spawn(move || {
                let name = members.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
                let session = destination::Session::connect(kind, &members).map(Box::new);
                let _ = back.send(AudioCmd::Connected { attempt, name, kind, session });
            });
            if let Err(e) = spawned {
                log::warn!("audio: couldn't start connecting to {}: {e}", kind.label());
                self.connecting = None;
                self.handshake = None;
                self.remote_retry = false;
                *status.remote.lock().unwrap() = RemoteState::Failed(destination::describe(kind, &e.into()));
            } else {
                return true;
            }
        }
        // The old device's stream gives our mixer back when it's dropped.
        self.close();
        self.device = None;
        status.remote_gone();
        let report = self.reporter(tx);
        let Some(device) = target(card(&self.destination)) else {
            return false;
        };
        let id = device.id().map(|i| i.to_string()).ok();
        let on_error = move |e| {
            log::warn!("audio: output device error: {e}");
            report();
        };
        let sink = match DeviceSinkBuilder::from_device(device).and_then(|b| b.with_error_callback(on_error).open_sink_or_fallback()) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("audio: couldn't open the output device: {e}");
                return false;
            }
        };
        // A stream that failed on its own hands the mixer back as its thread exits,
        // which can be just after it reported the error.
        let Some(source) = self.take_source() else { return false };
        let mut sink = sink;
        sink.log_on_drop(false);
        sink.mixer().add(Bridge::new(source, self.slot.clone(), status));
        // The position counts samples handed to the device; it plays them a buffer later
        // (rodio asks for ~50 ms), plus the shared-mode device period (~10 ms) and the
        // limiter's lookahead.
        let rate = sink.config().sample_rate().get().max(1);
        let buffer_ms = match sink.config().buffer_size() {
            rodio::cpal::BufferSize::Fixed(n) => *n as u64 * 1000 / rate as u64,
            rodio::cpal::BufferSize::Default => 0,
        };
        status.latency_ms.store((buffer_ms + 10) as u32 + limiter::LOOKAHEAD_MS, Ordering::Relaxed);
        log::info!("audio: output device {:?} at {} Hz", id, rate);
        self.sink = Some(sink);
        self.device = id;
        true
    }

    /// Whether the device to play through (the picked one if it's connected, else the
    /// default) differs from the one in use.
    pub(super) fn default_changed(&mut self) -> bool {
        self.checked = Instant::now();
        // Speakers playing stay till they hang up (`DeviceLost`, which pauses): mDNS
        // forgetting them for a while isn't them going.
        if self.remote.is_some() && self.device.as_ref() == Some(&self.destination.key()) {
            return false;
        }
        let want = match self.remote_target() {
            Some((key, ..)) => Some(key),
            None => target(card(&self.destination)).and_then(|d| d.id().ok()).map(|i| i.to_string()),
        };
        want.is_some() && want != self.device
    }
}

/// Quieter than this (about -60 dBFS) is silence, for `silent_tail`.
pub(super) const SILENT_LEVEL: f32 = 0.001;
/// How long silence lasts before the rest of the song is skipped.
pub(super) const SILENT_FOR: Duration = Duration::from_secs(3);

/// Whether the song has been silent for `SILENT_FOR` of its own time (so a stalled
/// download doesn't count), in its second half: a quiet intro or a pause mid-song isn't
/// an ending. `quiet_from` keeps where the silence began.
pub(super) fn silent_tail(quiet_from: &mut Option<Duration>, level: f32, pos: Duration, length: Option<Duration>) -> bool {
    if level >= SILENT_LEVEL || length.is_none_or(|d| pos * 2 < d) {
        *quiet_from = None;
        return false;
    }
    pos.saturating_sub(*quiet_from.get_or_insert(pos)) >= SILENT_FOR
}

/// Empties the player without waiting on the device. rodio's `clear` waits for the device
/// to skip what's in it, which never happens while the device is let go (a song paused that
/// long), nor while a device that's gone still looks open (until `DeviceLost` arrives): a new
/// player instead, at the same volume and paused, as `clear` leaves it. The old one's song
/// ends the next time the mixer is pulled.
pub(super) fn clear(player: &mut Player, output: &Output) {
    let fresh = Player::connect_new(&output.mixer);
    fresh.set_volume(player.volume());
    fresh.pause();
    *player = fresh;
}

/// The sound card picked, if one is.
pub(super) fn card(destination: &Destination) -> Option<&str> {
    match destination {
        Destination::Local(id) => id.as_deref(),
        Destination::Remote { .. } => None,
    }
}

/// The picked device if it's connected, else the system default.
pub(super) fn target(preferred: Option<&str>) -> Option<rodio::cpal::Device> {
    let host = rodio::cpal::default_host();
    if let Some(want) = preferred
        && let Some(d) = host.output_devices().ok().and_then(|mut all| all.find(|d| d.id().is_ok_and(|i| i.to_string() == want)))
    {
        return Some(d);
    }
    host.default_output_device()
}

/// An output device to offer in settings.
#[derive(Clone, PartialEq)]
pub struct OutputDevice {
    /// cpal's id: stable across reconnects.
    pub id: String,
    pub name: String,
}

/// The connected output devices, by the names Windows' sound settings show. `picked`, the
/// one picked in settings, is listed even where it'd be left out (see `offered`).
pub fn output_devices(picked: Option<&str>) -> Vec<OutputDevice> {
    let Ok(all) = rodio::cpal::default_host().output_devices() else { return Vec::new() };
    let all = all
        .filter_map(|d| {
            let id = d.id().ok()?.to_string();
            let desc = d.description().ok()?;
            // "Speakers (Realtek(R) Audio)" rather than just "Speakers".
            let name = desc.extended().next().map(str::to_owned).unwrap_or_else(|| desc.name().to_owned());
            Some(OutputDevice { id, name })
        })
        .collect();
    offered(all, picked)
}

/// What of `all` to offer, by name. Linux's ALSA lists each output many ways (#337): its
/// card's default, front, the surround layouts, S/PDIF, plughw and hw, all under the
/// output's one name; and plugins that aren't outputs at all. Each output is offered
/// once, the way that plays best, and plugins not at all. A sound server (PipeWire, else
/// PulseAudio) is offered only where ALSA's default isn't it already: there the default
/// plays on a card directly, and the server is the only way to its other outputs, such
/// as Bluetooth headphones (#397).
pub(super) fn offered(all: Vec<OutputDevice>, picked: Option<&str>) -> Vec<OutputDevice> {
    let server = sound_server(&all);
    // Ranked, the picked one first of all: what's picked is shown as listed.
    let mut out: Vec<(u8, OutputDevice)> = Vec::new();
    for d in all {
        let rank = match alsa_rank(&d.id) {
            _ if picked == Some(d.id.as_str()) => 0,
            _ if server == Some(d.id.as_str()) => 1,
            Some(rank) => rank + 1,
            None => continue,
        };
        let endpoint = alsa_endpoint(&d.id);
        match out.iter_mut().find(|(_, o)| endpoint.is_some() && alsa_endpoint(&o.id) == endpoint) {
            Some(best) if rank < best.0 => *best = (rank, d),
            Some(_) => {}
            None => out.push((rank, d)),
        }
    }
    let mut out: Vec<OutputDevice> = out.into_iter().map(|(_, d)| d).collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// The sound server ALSA lists (`alsa:pipewire`, else `alsa:pulse`), when its default
/// output isn't that server: ALSA says what its default is in the default's name ("Default
/// ALSA Output (currently PipeWire Media Server)").
pub(super) fn sound_server(all: &[OutputDevice]) -> Option<&'static str> {
    let default = all.iter().find(|d| d.id == "alsa:default").map(|d| d.name.to_lowercase()).unwrap_or_default();
    [("alsa:pipewire", "pipewire"), ("alsa:pulse", "pulse")]
        .into_iter()
        .find(|(id, _)| all.iter().any(|d| d.id == *id))
        .filter(|(_, named)| !default.contains(named))
        .map(|(id, _)| id)
}

pub(super) fn alsa_endpoint(id: &str) -> Option<(&str, u32, &str)> {
    let (kind, args) = id.strip_prefix("alsa:")?.split_once(':')?;
    let field = |prefix| args.split(',').find_map(|arg| arg.strip_prefix(prefix));
    let card = field("CARD=").filter(|card| !card.is_empty())?;
    let dev = match field("DEV=") {
        Some(dev) => dev.parse().ok()?,
        None if kind == "sysdefault" => 0,
        None => return None,
    };
    // HDMI and S/PDIF use profile-local device numbers. DEV=0 can be a
    // different jack from hw's DEV=0, even on the same card.
    let family = match kind {
        "sysdefault" | "front" | "plughw" | "hw" => "pcm",
        kind if kind.starts_with("surround") => "pcm",
        kind => kind,
    };
    Some((card, dev, family))
}

/// How well an output listed by ALSA (`alsa:<pcm>`) plays, lower better; `None`: not offered.
/// Other systems' outputs are each offered as they are.
pub(super) fn alsa_rank(id: &str) -> Option<u8> {
    let Some(pcm) = id.strip_prefix("alsa:") else { return Some(0) };
    // A card's outputs name it ("front:CARD=PCH,DEV=0"); the rest are plugins, or sound
    // servers on the default output (default, pipewire, pulse).
    if !pcm.contains("CARD=") {
        return None;
    }
    match pcm.split_once(':').map_or(pcm, |(kind, _)| kind) {
        // Mixed with what else plays and converted to what the card takes.
        "sysdefault" => Some(0),
        "front" | "hdmi" => Some(1),
        "iec958" => Some(2),
        "plughw" => Some(3),
        // hw takes only the card's own format; the surround layouts are the front output
        // with more channels; usbstream is for a few USB devices' own drivers.
        "hw" | "usbstream" => None,
        kind if kind.starts_with("surround") => None,
        _ => Some(4),
    }
}

/// Our mixer's output, as a source in the device's mixer. Never ends, so the device
/// keeps it; gives the mixer back when the device's stream drops it.
pub(super) struct Bridge {
    pub(super) inner: Option<MixerSource>,
    pub(super) slot: Arc<std::sync::Mutex<Option<MixerSource>>>,
    pub(super) channels: u16,
    /// Samples handed out, to give the mixer back on a frame boundary (else the next
    /// device would get the channels swapped).
    pub(super) n: u64,
    /// The equalizer, shaping every sample on its way to the device.
    pub(super) eq: eq::Eq,
    /// Last, after the volume, so it only acts on what would really clip.
    pub(super) limiter: limiter::Limiter,
}

impl Bridge {
    pub(super) fn new(source: MixerSource, slot: Arc<std::sync::Mutex<Option<MixerSource>>>, status: &AudioStatus) -> Self {
        // Here, after the mixer, so one equalizer covers both songs in a crossfade and
        // a new song or a seek doesn't restart it.
        let channels = rodio::Source::channels(&source).get();
        let rate = rodio::Source::sample_rate(&source).get();
        let eq = eq::Eq::new(status.eq.clone(), rate, channels);
        let limiter = limiter::Limiter::new(status.limit.clone(), rate, channels);
        Self { inner: Some(source), slot, channels, n: 0, eq, limiter }
    }
}

impl Iterator for Bridge {
    type Item = rodio::Sample;
    fn next(&mut self) -> Option<Self::Item> {
        let channel = (self.n % self.channels.max(1) as u64) as usize;
        self.n += 1;
        let s = self.inner.as_mut().and_then(Iterator::next).unwrap_or(0.0);
        let s = if s.is_finite() { s } else { 0.0 };
        let out = self.limiter.process(self.eq.process(s, channel), channel);
        Some(if out.is_finite() { out.clamp(-1.0, 1.0) } else { 0.0 })
    }
}

impl rodio::Source for Bridge {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        self.inner.as_ref().map_or(std::num::NonZero::new(self.channels.max(1)).unwrap(), |s| s.channels())
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.as_ref().map_or(std::num::NonZero::new(48_000).unwrap(), |s| s.sample_rate())
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if let Some(mut source) = self.inner.take() {
            while !self.n.is_multiple_of(self.channels.max(1) as u64) {
                source.next();
                self.n += 1;
            }
            *self.slot.lock().unwrap() = Some(source);
        }
    }
}

/// How often to look for a new default device while playing.
pub(super) const DEVICE_CHECK: Duration = Duration::from_secs(1);

pub fn spawn(volume: f32, log_volume: bool, device: Destination, events: Sender<AudioEvent>, wake: impl Fn() + Send + 'static) -> AudioHandle {
    let (tx, rx) = unbounded();
    let status = Arc::new(AudioStatus::default());
    *status.volume.lock().unwrap() = VolumeSlider { app: volume, speaker: None, logarithmic: log_volume };
    let st = status.clone();
    std::thread::Builder::new()
        .name("audio".into())
        .spawn({
            let tx = tx.clone();
            move || run(rx, tx, st, device, events, wake)
        })
        .expect("spawn audio thread");
    AudioHandle { tx, status }
}

pub(super) fn run(
    rx: Receiver<AudioCmd>,
    tx: Sender<AudioCmd>,
    status: Arc<AudioStatus>,
    device: Destination,
    events: Sender<AudioEvent>,
    wake: impl Fn(),
) {
    // An open device costs CPU even while silent, and keeps Windows awake: it waits for
    // the first song.
    let (mut output, found) = Output::new(device);
    if !found {
        let _ = events.send(AudioEvent::Error("No audio output device".into()));
        wake();
    }
    let mut player = Player::connect_new(&output.mixer);
    player.set_volume(bar_gain(&status, &output));
    // The playing source's fade-out and normalization controls (see `Meter`).
    let mut fade_out = Arc::new(AtomicU32::new(0));
    let mut norm = Arc::new(AtomicU32::new(1f32.to_bits()));
    // Songs fading out under the current one (more than one only for a moment).
    let mut fading: Vec<Fading> = Vec::new();
    // Next song queued right behind the current one in `player` for gapless playback.
    let mut queued: Option<Queued> = None;
    // Whether `Ending` (crossfade) or `PrepareNext` (gapless) went out for this generation.
    let mut ending_sent = false;
    let mut prepare_sent = false;
    // The playing song's length. Not `status.duration()` at a handoff: the UI has
    // already put the next song's there.
    let mut length: Option<Duration> = None;

    // Generation of the source currently in the player (0 = nothing loaded).
    let mut current: u64 = 0;
    let mut shared: Option<Arc<Shared>> = None;
    // Where the playing song is up to, on its own clock (see `Tempo`).
    let mut song_ms = Arc::new(AtomicU64::new(0));
    let song_pos = |ms: &AtomicU64| Duration::from_millis(ms.load(Ordering::Relaxed));
    let tempo = |decoder, from, ms: &Arc<AtomicU64>| tempo::Tempo::new(decoder, status.speed.clone(), from, ms.clone());
    // Drops any staged or queued gapless track and resets staging state. With `discard`
    // true (the player itself is being cleared, replaced, or ran out), drops a queued entry
    // even if it just started; with `discard` false (ClearNext, Pause, Seek, DeviceLost),
    // keeps an already-started entry so its pending `GaplessStarted` message still promotes it.
    // The backend keeps a reader for the staged buffer, so dropping the decoder
    // still leaves the stream available for a skip or another stage.
    let clear_queued = |queued: &mut Option<Queued>, prepare_sent: &mut bool, discard: bool| -> bool {
        status.staged_gen.store(0, Ordering::Release);
        *prepare_sent = false;
        let Some(q) = queued.as_ref() else { return false };
        if q.phase.compare_exchange(STAGED, CANCELLED, Ordering::AcqRel, Ordering::Acquire) == Err(STARTED) && !discard {
            return false;
        }
        let q = queued.take().unwrap();
        q.source.lock().unwrap().take();
        true
    };
    // Whether the playing decoder can seek in place (it indexed the whole file).
    let mut seekable = false;
    // Latest seek; a slower, older seek's decoder must not land after a newer one.
    let mut seek_seq: u64 = 0;
    let seek_job: Arc<std::sync::Mutex<Option<SeekJob>>> = Default::default();
    let seek_busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // Dev hook: YTM_DEVICE_LOST=<secs> acts as if the output device disconnected that
    // long into the first song (the error callback firing for a device that's gone).
    let mut dev_lost = std::env::var("YTM_DEVICE_LOST").ok().and_then(|v| v.parse::<f32>().ok()).map(Duration::from_secs_f32);
    // When a pause fading out really pauses the players.
    let mut pause_at: Option<Instant> = None;
    // The sleep timer, whether it has just gone off (see `sleep_gain`), and what it leaves
    // of the volume now.
    let mut sleep: Option<SleepTimer> = None;
    let mut sleep_hush = false;
    let mut sleep_vol = 1.0f32;
    let mut sleep_rise: Option<Instant> = None;
    let mut sleep_revision = 0u64;
    // Where the playing song went silent, for `silent_tail`.
    let mut quiet_from: Option<Duration> = None;
    // Where to carry on from after a pause dropped an AirPlay speaker's buffer.
    let mut rewind: Option<Duration> = None;
    let mut recovering_rewind = false;
    // Resume may wait for a decoder while the old one stays paused.
    let mut resume_after_seek = false;
    // Paused by an AirPlay 2 speaker pausing itself, which holds what it was sent.
    let mut held = false;
    // Last heard on the old timeline. A successful paused seek supersedes it.
    let mut held_position = None;
    'commands: loop {
        // Poll while playing so the position stays fresh and the end is noticed; idle otherwise.
        let timeout = if sleep_rise.is_some() { Duration::from_millis(10) } else if (current != 0 || !fading.is_empty()) && !player.is_paused() { Duration::from_millis(100) } else { Duration::from_secs(3600) };
        let timeout = [pause_at, sleep.map(|t| t.at)].into_iter().flatten().fold(timeout, |t, at| t.min(at.saturating_duration_since(Instant::now())));
        let output_generation = output.generation;
        match rx.recv_timeout(timeout) {
            Ok(AudioCmd::Start { generation, decoder, shared: s, at }) => {
                if generation != status.wanted_gen.load(Ordering::Relaxed) {
                    log::debug!("audio: dropping stale generation {generation}");
                    continue;
                }
                log::debug!("audio: start generation {generation}");
                // Starting up again after being let go is the listener's doing, not the next
                // song coming along: a speaker that failed gets another go.
                if !output.is_open() {
                    output.remote_retry = true;
                }
                let reopen_local = fading.is_empty() && output.remote.is_none() && output.connecting.is_none();
                if (!output.is_open() || output.default_changed() || reopen_local) && !output.open(tx.clone(), &status) {
                    let _ = events.send(AudioEvent::Error("No audio output device".into()));
                    wake();
                }
                clear_queued(&mut queued, &mut prepare_sent, true);
                clear(&mut player, &output);
                // A song asked for while paused plays. What was fading out under the paused
                // one goes, rather than come back up.
                pause_at = None;
                if std::mem::take(&mut held) {
                    output.remote.as_ref().inspect(|a| a.resume());
                }
                rewind = None;
                resume_after_seek = false;
                held_position = None;
                if status.hushed.swap(false, Ordering::Relaxed) {
                    fading.clear();
                }
                let gain = norm_gain(&status, Some(&s));
                show_norm(&status, Some(&s));
                log::info!("audio: loudness {:?} dB, normalization gain {gain:.3}", s.loudness_db);
                // The timer's fade carries on across songs; one started after it went off
                // plays at full volume.
                if sleep_hush && sleep.is_none() {
                    sleep_vol = 1.0;
                } else if fading.iter().all(|f| f.player.empty())
                    && let Some(timer) = sleep
                {
                    sleep_vol = sleep_vol.min(timer.gain(Instant::now()));
                }
                sleep_hush = false;
                player.set_volume(bar_gain(&status, &output) * sleep_vol);
                // Fade in only over a song still playing, both over the same length.
                fading.retain(|f| {
                    if f.player.empty() {
                        if let Some(s) = &f.shared {
                            s.cancel();
                        }
                        false
                    } else {
                        true
                    }
                });
                let skip_len = status.crossfade_ms.load(Ordering::Relaxed);
                let natural_len = mix_ms(&status, length);
                let mut fade_in = 0;
                for f in fading.iter_mut().filter(|f| f.waiting.is_some()) {
                    // A song that ended on its own gets the full phrase; a skip stays quick.
                    fade_in = f.start(if f.natural { natural_len } else { skip_len }, status.automix.load(Ordering::Relaxed));
                    log::debug!("audio: crossfade into generation {generation} over {fade_in} ms");
                }
                fade_out = Arc::new(AtomicU32::new(0));
                norm = Arc::new(AtomicU32::new(gain.to_bits()));
                let mix = fade_in > 0 && status.automix.load(Ordering::Relaxed);
                status.bpm.store(s.tempo.get().copied().flatten().unwrap_or(0.0).to_bits(), Ordering::Relaxed);
                status.mix_duration_ms.store(fade_in, Ordering::Relaxed);
                status.mix_active.store(mix, Ordering::Relaxed);
                status.mix_generation.store(generation, Ordering::Release);
                song_ms = Arc::new(AtomicU64::new(0));
                player.append(Meter::new(tempo(decoder, at, &song_ms), status.clone(), fade_in, fade_out.clone(), mix, s.tempo.clone()).with_norm(norm.clone()));
                player.play();
                // 0 means the stream didn't say; keep the length the UI already knows.
                if s.duration_ms > 0 {
                    status.duration_ms.store(s.duration_ms, Ordering::Relaxed);
                }
                length = status.duration();
                quiet_from = None;
                if let Some(old) = shared.replace(s.clone())
                    && !Arc::ptr_eq(&old, &s)
                {
                    old.cancel();
                }
                current = generation;
                output.seek_hold(false);
                seekable = !at.is_zero();
                ending_sent = false;
                status.stream_ms.store(s.duration_ms, Ordering::Relaxed);
                status.started_gen.store(generation, Ordering::Release);
                // The new song's needle, claimed before `playing`: the first sample from a
                // fresh decoder is a moment away, and until then the reader — the progress
                // bar, the party's announce — would take the song that just ended for this one.
                status.set_position(at.as_millis() as u64);
                status.playing.store(true, Ordering::Relaxed);
            }
            Ok(AudioCmd::QueueNext { after, generation, tempo: next_tempo, song_ms: next_song_ms, shared: s, fallback_duration_ms, metadata }) => {
                let prev_failed = (after == current
                    && current != 0
                    && status.staged_gen.load(Ordering::Acquire) == generation
                    && !player.empty()
                    && status.gapless.load(Ordering::Relaxed)
                    && !status.hushed.load(Ordering::Relaxed)
                    && queued.is_none())
                    .then(|| shared.as_ref().map(|c| c.failed_flag()))
                    .flatten();
                let Some(prev_failed) = prev_failed else {
                    // Like clear_queued, leave the backend's staged stream reusable.
                    continue;
                };
                let gain = norm_gain(&status, Some(&s));
                let (next_fade_out, next_norm) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(gain.to_bits())));
                let phase = Arc::new(AtomicU8::new(STAGED));
                let gate = GaplessGate { after, generation, phase: phase.clone(), prev_failed, tx: tx.clone() };
                let pending = PendingSource::new(Meter::new(*next_tempo, status.clone(), 0, next_fade_out.clone(), false, s.tempo.clone()).with_norm(next_norm.clone()).with_gate(gate));
                let source = pending.slot.clone();
                player.append(pending);
                log::debug!("audio: queued gapless generation {generation} behind {after} (norm {gain:.3})");
                queued = Some(Queued { source, generation, shared: s, fallback_duration_ms, fade_out: next_fade_out, song_ms: next_song_ms, norm: next_norm, phase, metadata });
            }
            Ok(AudioCmd::ClearNext) => {
                if clear_queued(&mut queued, &mut prepare_sent, false) {
                    log::debug!("audio: cleared queued gapless track");
                }
            }
            Ok(AudioCmd::GaplessStarted(generation)) => {
                if !queued.as_ref().is_some_and(|q| q.generation == generation) {
                    continue;
                }
                let q = queued.take().unwrap();
                // If the UI concurrently asked for a different song, don't override it.
                if status.wanted_gen.compare_exchange(current, q.generation, Ordering::AcqRel, Ordering::Relaxed).is_err() {
                    log::debug!("audio: dropping gapless generation {generation}, wanted_gen moved on");
                    // The new playback request may be taking this same staged stream.
                    clear(&mut player, &output);
                    current = 0;
                    output.seek_hold(false);
                    continue;
                }
                let _ = status.staged_gen.compare_exchange(q.generation, 0, Ordering::AcqRel, Ordering::Relaxed);
                log::debug!("audio: gapless switched {current} -> {generation}");
                if let Some(old) = shared.replace(q.shared.clone())
                    && !Arc::ptr_eq(&old, &q.shared)
                {
                    old.cancel();
                }
                current = q.generation;
                output.seek_hold(false);
                fade_out = q.fade_out;
                song_ms = q.song_ms;
                norm = q.norm;
                // The queued decoder opened non-seekable; a seek builds a new one off-thread
                // (see `SeekJob`), as a non-seekable start always does here.
                seekable = false;
                ending_sent = false;
                prepare_sent = false;
                quiet_from = None;
                let dur_ms = if q.shared.duration_ms > 0 { q.shared.duration_ms } else { q.fallback_duration_ms };
                status.duration_ms.store(dur_ms, Ordering::Relaxed);
                length = status.duration();
                show_norm(&status, Some(&q.shared));
                status.stream_ms.store(q.shared.duration_ms, Ordering::Relaxed);
                status.started_gen.store(q.generation, Ordering::Release);
                status.set_position(song_pos(&song_ms).as_millis() as u64);
                let _ = events.send(AudioEvent::GaplessAdvanced { generation: q.generation, metadata: q.metadata });
                wake();
            }
            Ok(AudioCmd::Replace { generation, seek, decoder, at, seekable: s }) => {
                if generation != current || seek != seek_seq {
                    continue;
                }
                log::debug!("audio: seek to {at:?} via new decoder (seekable: {s})");
                seekable = s;
                let resume = std::mem::take(&mut resume_after_seek) && !status.hushed.load(Ordering::Relaxed);
                let paused = player.is_paused() && !resume;
                // The worker stays held through the decoder switch, then drops its old buffer.
                fading.clear();
                // Silence before the seek isn't silence after it (a hidden track's start).
                quiet_from = None;
                clear_queued(&mut queued, &mut prepare_sent, true);
                clear(&mut player, &output);
                fade_out = Arc::new(AtomicU32::new(0));
                let analysis = shared.as_ref().expect("a current generation has a stream").tempo.clone();
                song_ms = Arc::new(AtomicU64::new(0));
                player.append(Meter::new(tempo(decoder, at, &song_ms), status.clone(), 0, fade_out.clone(), false, analysis).with_norm(norm.clone()));
                if !paused {
                    resume_players(&mut output, &status, &player, &fading, sleep_vol);
                }
                held_position = None;
                rewind = None;
                output.flush();
                output.seek_hold(false);
                // Paused, nothing else tells the UI (and the system media controls) where it is now.
                status.set_position(at.as_millis() as u64);
                status.seek_revision.fetch_add(1, Ordering::Release);
                let _ = events.send(AudioEvent::Seeked { generation, at });
                wake();
            }
            Ok(AudioCmd::Upgrade { generation, decoder, shared: s, at, seekable: s_seekable }) => {
                if generation != current || generation != status.wanted_gen.load(Ordering::Relaxed) {
                    s.cancel();
                    continue;
                }
                clear_queued(&mut queued, &mut prepare_sent, false);
                if queued.is_some() {
                    s.cancel();
                    continue;
                }
                log::debug!("audio: upgrade generation {generation} to hi-res stream at {at:?}");
                if !output.is_open() {
                    output.remote_retry = true;
                }
                if (!output.is_open() || output.default_changed()) && !output.open(tx.clone(), &status) {
                    let _ = events.send(AudioEvent::Error("No audio output device".into()));
                    wake();
                }
                let paused = player.is_paused();
                if !paused && !player.empty() {
                    // The YouTube copy fades out under the hi-res one, like a short crossfade.
                    fade_out.store(QUICK_FADE_MS, Ordering::Relaxed);
                    let old = std::mem::replace(&mut player, Player::connect_new(&output.mixer));
                    fading.push(Fading { player: old, song_ms: song_ms.clone(), shared: shared.take(), norm: norm.clone(), out: fade_out.clone(), waiting: None, natural: false });
                } else {
                    clear(&mut player, &output);
                    if let Some(old) = shared.take() {
                        old.cancel();
                    }
                }
                let gain = norm_gain(&status, Some(&s));
                show_norm(&status, Some(&s));
                log::info!("audio: hi-res loudness {:?} dB, normalization gain {gain:.3}", s.loudness_db);
                player.set_volume(bar_gain(&status, &output) * sleep_vol);
                norm = Arc::new(AtomicU32::new(gain.to_bits()));
                fade_out = Arc::new(AtomicU32::new(0));
                let fade_in = if !paused { QUICK_FADE_MS } else { 0 };
                let analysis = s.tempo.clone();
                status.bpm.store(s.tempo.get().copied().flatten().unwrap_or(0.0).to_bits(), Ordering::Relaxed);
                song_ms = Arc::new(AtomicU64::new(0));
                player.append(Meter::new(tempo(decoder, at, &song_ms), status.clone(), fade_in, fade_out.clone(), false, analysis).with_norm(norm.clone()));
                if !paused {
                    player.play();
                }
                if s.duration_ms > 0 {
                    status.duration_ms.store(s.duration_ms, Ordering::Relaxed);
                }
                length = status.duration();
                if let Some(old) = shared.replace(s.clone())
                    && !Arc::ptr_eq(&old, &s)
                {
                    old.cancel();
                }
                seekable = s_seekable;
                ending_sent = false;
                quiet_from = None;
                status.stream_ms.store(s.duration_ms, Ordering::Relaxed);
                // The upgraded stream picks up at the same needle, not at the old one's
                // last reading.
                status.set_position(at.as_millis() as u64);
            }
            Ok(AudioCmd::SleepExpired(revision)) if sleep_revision != revision => continue,
            Ok(AudioCmd::Pause) if output.pauses() && !player.is_paused() => {
                // It stops at once, at what it was playing, and keeps the rest; playing
                // again picks up there. No fade: what it holds was sent before this.
                log::debug!("audio: pause at {:?}, the speaker pausing itself", song_pos(&song_ms));
                // As any pause: the next song chained behind for gapless doesn't start, nor
                // is it staged again until playing resumes (`hushed`).
                clear_queued(&mut queued, &mut prepare_sent, false);
                status.hushed.store(true, Ordering::Relaxed);
                output.remote.as_ref().inspect(|a| a.pause());
                held = true;
                pause_at = None;
                player.pause();
                fading.iter().for_each(|f| f.player.pause());
                held_position = Some(status.set_heard(song_pos(&song_ms)));
                status.playing.store(false, Ordering::Relaxed);
                wake();
            }
            Ok(AudioCmd::Pause | AudioCmd::SleepExpired(_)) => {
                log::debug!("audio: pause at {:?}", song_pos(&song_ms));
                // Cancel any unstarted or in-flight gapless track so pausing near the end
                // can't start the next song; resuming re-stages it if still near the end.
                clear_queued(&mut queued, &mut prepare_sent, false);
                // Fade out first; the players pause once it's done (below). Another pause
                // meanwhile (the media controls' and the window's) doesn't put that off.
                // With the fade off, it's over in a few ms.
                status.hushed.store(true, Ordering::Relaxed);
                if !player.is_paused() && pause_at.is_none() {
                    let after = if status.instant_pause.load(Ordering::Relaxed) { INSTANT_PAUSE_AFTER } else { PAUSE_AFTER };
                    pause_at = Some(Instant::now() + after);
                }
                status.playing.store(false, Ordering::Relaxed);
                // So the UI (and the system media controls) see it even when idle.
                wake();
            }
            // One crossfade at a time: skipping again mid-fade cuts over (below) instead
            // of piling a third song on.
            Ok(AudioCmd::Handoff)
                if mix_ms(&status, length) > 0
                    && current != 0
                    && !player.is_paused()
                    && !player.empty()
                    && fading.iter().all(|f| f.player.empty()) =>
            {
                // Cancel any staged gapless track before handing the old player over to fade out.
                clear_queued(&mut queued, &mut prepare_sent, true);
                // Keeps playing at full volume until the next song starts (see `Start`).
                // In real time, at the speed it's playing.
                let left = length.map(|d| d.saturating_sub(song_pos(&song_ms)).div_f32(status.speed()));
                log::debug!("audio: handing off from generation {current}, {left:?} left");
                let old = std::mem::replace(&mut player, Player::connect_new(&output.mixer));
                fading.push(Fading { player: old, song_ms: song_ms.clone(), shared: shared.take(), norm: norm.clone(), out: fade_out.clone(), waiting: Some((Instant::now(), left)), natural: ending_sent });
                current = 0;
                output.seek_hold(false);
                status.playing.store(false, Ordering::Relaxed);
                status.set_position(0);
            }
            Ok(cmd @ (AudioCmd::Stop | AudioCmd::Handoff)) => {
                clear_queued(&mut queued, &mut prepare_sent, true);
                // Cut short (a skip, or stop), not a song that ended: a speaker's buffer of
                // it goes too. One that ended keeps it, the end of the song still to be heard.
                if (current != 0 && !player.empty()) || fading.iter().any(|f| !f.player.empty()) {
                    output.flush();
                }
                rewind = None;
                resume_after_seek = false;
                held_position = None;
                output.seek_hold(false);
                if matches!(cmd, AudioCmd::Handoff) {
                    // Skipping again mid-crossfade: everything playing goes, quickly enough
                    // to sound like a cut but without a click, and the next song comes in
                    // at full volume.
                    for f in fading.iter_mut() {
                        f.waiting = None;
                        f.out.store(QUICK_FADE_MS, Ordering::Relaxed);
                    }
                    log::debug!("audio: skipped mid-crossfade, cutting over");
                    if current != 0 && !player.is_paused() && !player.empty() {
                        fade_out.store(QUICK_FADE_MS, Ordering::Relaxed);
                        let old = std::mem::replace(&mut player, Player::connect_new(&output.mixer));
                        fading.push(Fading { player: old, song_ms: song_ms.clone(), shared: shared.take(), norm: norm.clone(), out: fade_out.clone(), waiting: None, natural: false });
                    } else {
                        clear(&mut player, &output);
                    }
                } else {
                    clear(&mut player, &output);
                    fading.clear();
                }
                current = 0;
                status.mix_active.store(false, Ordering::Relaxed);
                status.mix_generation.store(0, Ordering::Release);
                // Also stops a seek still waiting on this download.
                if let Some(old) = shared.take() {
                    old.cancel();
                }
                status.playing.store(false, Ordering::Relaxed);
                status.set_position(0);
            }
            Ok(cmd @ (AudioCmd::Resume | AudioCmd::Seek(_) | AudioCmd::SeekLive { .. } | AudioCmd::SeekFailed { .. })) => 'seek: {
                let (pos, live) = match cmd {
                    AudioCmd::Resume => {
                        log::debug!("audio: resume (generation {current})");
                        if current == 0 {
                            continue 'commands;
                        }
                        output.remote_retry = true;
                        // Headphones may have come back (or gone) while paused.
                        if !output.is_open() || output.default_changed() {
                            output.open(tx.clone(), &status);
                        }
                        if std::mem::take(&mut held) {
                            if output.generation == output_generation {
                                output.remote.as_ref().inspect(|a| a.resume());
                            } else if held_position.is_some() {
                                rewind = held_position;
                            }
                        }
                        held_position = None;
                        // The sleep pause can still be fading out: resuming after it went
                        // off is at full volume, a timer still running keeps fading.
                        if sleep_hush && sleep.is_none() {
                            sleep_vol = 1.0;
                        }
                        sleep_hush = false;
                        status.hushed.store(false, Ordering::Relaxed);
                        pause_at = None;
                        status.playing.store(true, Ordering::Relaxed);
                        let Some(pos) = rewind else {
                            resume_players(&mut output, &status, &player, &fading, sleep_vol);
                            wake();
                            break 'seek;
                        };
                        wake();
                        // Keep the last-heard point until a decoder actually lands.
                        player.pause();
                        fading.iter().for_each(|f| f.player.pause());
                        resume_after_seek = true;
                        if output.seeking {
                            break 'seek;
                        }
                        recovering_rewind = true;
                        (pos, None)
                    }
                    AudioCmd::SeekLive { pos, at } => {
                        recovering_rewind = false;
                        (pos + at.elapsed(), Some((pos, at)))
                    }
                    AudioCmd::Seek(pos) => {
                        recovering_rewind = false;
                        (pos, None)
                    }
                    AudioCmd::SeekFailed { generation, seek, event } => {
                        if generation != current || seek != seek_seq {
                            continue 'commands;
                        }
                        let interrupted = matches!(event, AudioEvent::Interrupted { .. });
                        let _ = events.send(event);
                        wake();
                        if !interrupted && !recovering_rewind && resume_after_seek
                            && !status.hushed.load(Ordering::Relaxed) && let Some(pos) = rewind
                        {
                            recovering_rewind = true;
                            (pos, None)
                        } else {
                            output.seek_hold(false);
                            if std::mem::take(&mut resume_after_seek) && !status.hushed.load(Ordering::Relaxed) {
                                resume_players(&mut output, &status, &player, &fading, sleep_vol);
                            }
                            break 'seek;
                        }
                    }
                    _ => unreachable!(),
                };
                seek_seq += 1;
                if current == 0 {
                    continue 'commands;
                }
                // Silence before the seek isn't silence after it (a hidden track's start).
                quiet_from = None;
                clear_queued(&mut queued, &mut prepare_sent, false);
                // Seeking ends a crossfade: the new song alone from here.
                for f in &fading {
                    f.out.store(QUICK_FADE_MS, Ordering::Relaxed);
                }
                // A seekable decoder already indexed the (fully downloaded) file. Without a
                // local device to take the seek, a new decoder (below) instead. Likewise for a
                // podcast feed's file not all in memory: its seek reads at the new spot,
                // which would wait on the download inside the device's callback. A windowed
                // file's seek reads may hit blocks already dropped behind the reader, which
                // waits the same way. A speaker can stop pulling while doing network I/O.
                // Those seeks rebuild off-thread too.
                let in_place = seekable && shared.as_ref().is_none_or(|s| (!s.feed && !s.windowed()) || s.is_complete());
                if in_place && output.sink.is_some() && !output.seeking && player.try_seek(pos).is_ok() {
                    rewind = None;
                    if std::mem::take(&mut resume_after_seek) && !status.hushed.load(Ordering::Relaxed) {
                        resume_players(&mut output, &status, &player, &fading, sleep_vol);
                    }
                    log::debug!("audio: seek to {pos:?} in place");
                    status.set_position(pos.as_millis() as u64);
                    status.seek_revision.fetch_add(1, Ordering::Release);
                    let _ = events.send(AudioEvent::Seeked { generation: current, at: pos });
                    wake();
                    continue 'commands;
                }
                // The playing decoder was opened non-seekable for a fast start. Build a
                // seekable one over the same buffer off-thread (it needs every fragment
                // header, so it may wait for the download) and swap it in. Back to the
                // start, a fresh non-seekable decoder is enough and opens at once.
                if let Some(s) = shared.clone() {
                    output.seek_hold(true);
                    // One builder at a time, always for the latest seek: a burst of seeks
                    // (a jam catching up) mustn't pile up threads waiting on the download.
                    *seek_job.lock().unwrap() = Some(SeekJob { shared: s, pos, live, generation: current, seek: seek_seq });
                    if !seek_busy.swap(true, Ordering::AcqRel) {
                        let (job, busy, tx) = (seek_job.clone(), seek_busy.clone(), tx.clone());
                        std::thread::spawn(move || {
                            loop {
                                let next = job.lock().unwrap().take();
                                match next {
                                    Some(j) => build_seek(j, &job, &tx),
                                    None => {
                                        busy.store(false, Ordering::Release);
                                        // A seek that came in just now finds `busy` already false, or is taken here.
                                        if job.lock().unwrap().is_none() || busy.swap(true, Ordering::AcqRel) {
                                            break;
                                        }
                                    }
                                }
                            }
                        });
                    }
                }
            }
            // Failing here is `Start`'s to report.
            Ok(AudioCmd::Warm) => {
                if !output.is_open() {
                    output.remote_retry = true;
                    output.open(tx.clone(), &status);
                }
            }
            Ok(AudioCmd::DeviceLost(generation)) => {
                if generation != output.generation {
                    continue;
                }
                let was = output.device.clone();
                // A speaker that hung up (on to another device, or turned off) isn't taken
                // straight back: playing again tries it.
                if output.remote.is_some() {
                    output.remote_retry = false;
                    output.notice = Some("Lost the speaker".to_owned());
                    *status.remote.lock().unwrap() = RemoteState::Failed("Lost the speaker".to_owned());
                }
                output.open(tx.clone(), &status);
                // The device itself went away, not a hiccup on the same one: pause, as
                // unplugging headphones does, rather than carry on out of the speakers.
                if output.device != was && !player.is_paused() && (current != 0 || !fading.is_empty()) {
                    log::info!("audio: output device gone, pausing");
                    clear_queued(&mut queued, &mut prepare_sent, false);
                    status.hushed.store(true, Ordering::Relaxed);
                    status.silence();
                    pause_at = None;
                    player.pause();
                    fading.iter().for_each(|f| f.player.pause());
                    status.playing.store(false, Ordering::Relaxed);
                    wake();
                }
            }
            Ok(AudioCmd::SetDestination(to)) => {
                log::info!("audio: playing on {to:?}");
                if to.is_remote() {
                    destination::discover();
                }
                // The same picked again (the menu stays open) leaves a connection going on
                // as it is. A retry after a failure still connects: `remote_retry` is on
                // again, and the card in use isn't the speakers.
                if to != output.destination {
                    *status.remote.lock().unwrap() = RemoteState::Idle;
                }
                output.destination = to;
                output.remote_retry = true;
                // Speakers no longer picked aren't to be played on once they're connected,
                // even with no sound card to open in their place.
                if output.connecting.as_ref().is_some_and(|(k, _)| *k != output.destination.key()) {
                    output.connecting = None;
                }
                // A device let go while idle opens again with the next song.
                if !output.is_open() || output.default_changed() {
                    output.open(tx.clone(), &status);
                }
            }
            Ok(AudioCmd::SleepAt(at)) => {
                sleep_revision = sleep_revision.wrapping_add(1);
                // Cancellation can arrive after the timer hushed playback but before its queued pause.
                if at.is_none() {
                    sleep_hush = false;
                }
                sleep = at.map(|at| SleepTimer::new(at, Instant::now()));
            }
            Ok(AudioCmd::Connected { attempt, name, kind, session }) => {
                if output.handshake.as_ref().is_some_and(|(_, a)| *a == attempt) {
                    output.handshake = None;
                }
                // Let go of (or another picked) meanwhile: its session goes.
                if !output.connecting.as_ref().is_some_and(|(_, active)| *active == attempt) {
                    continue;
                }
                output.connecting = None;
                if !output.connected(&name, kind, session, tx.clone(), &status) && !output.open(tx.clone(), &status) {
                    let _ = events.send(AudioEvent::Error("No audio output device".into()));
                    wake();
                }
            }
            Ok(cmd @ (AudioCmd::Volume { .. } | AudioCmd::LogVolume(_) | AudioCmd::Refresh)) => {
                match cmd {
                    AudioCmd::LogVolume(on) => status.volume.lock().unwrap().set_curve(on),
                    AudioCmd::Volume { value, speaker, logarithmic } => {
                        let active = output.remote.as_ref().map(|_| output.generation);
                        if status.volume.lock().unwrap().edit(value, speaker, logarithmic, active) {
                            output.remote.as_ref().inspect(|a| a.set_volume(value));
                        }
                    }
                    _ => {}
                }
                let v = bar_gain(&status, &output) * sleep_vol;
                wake();
                player.set_volume(v);
                norm.store(norm_gain(&status, shared.as_deref()).to_bits(), Ordering::Relaxed);
                // The level may be what changed.
                if shared.is_some() {
                    show_norm(&status, shared.as_deref());
                }
                if let Some(q) = &queued {
                    q.norm.store(norm_gain(&status, Some(&q.shared)).to_bits(), Ordering::Relaxed);
                }
                for f in &fading {
                    f.player.set_volume(v);
                    f.norm.store(norm_gain(&status, f.shared.as_deref()).to_bits(), Ordering::Relaxed);
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
        }

        if sleep.is_some_and(|t| t.at <= Instant::now()) {
            sleep = None;
            sleep_hush = true;
            log::info!("audio: sleep timer, pausing");
            let _ = tx.send(AudioCmd::SleepExpired(sleep_revision));
        }
        if current != 0 && dev_lost.is_some_and(|lost| song_pos(&song_ms) >= lost) {
            dev_lost = None;
            log::info!("audio: dev hook: output device lost");
            output.close();
            output.device = Some("dev-hook-gone".into());
            output.lost.store(true, Ordering::Relaxed);
            let _ = tx.send(AudioCmd::DeviceLost(output.generation));
        }
        // A pause has faded out (the quick way, if the fade was turned off on the way).
        pause_at = pause_due(pause_at, status.instant_pause.load(Ordering::Relaxed), Instant::now());
        if pause_at.is_some_and(|at| at <= Instant::now()) {
            pause_at = None;
            status.silence();
            player.pause();
            fading.iter().for_each(|f| f.player.pause());
            // A speaker would otherwise play on for its buffer's length: it stops now, and
            // playing again goes back to what it last played.
            if output.remote.is_some() && !output.pauses() && current != 0 {
                output.flush();
                rewind = Some(status.set_heard(song_pos(&song_ms)));
            }
        }
        if let Some(notice) = output.notice.take() {
            let _ = events.send(AudioEvent::Error(notice));
            wake();
        }
        // Follow the default device while playing (headphones connecting take over).
        // A failed device is `DeviceLost`'s to handle (it decides whether to pause).
        if (current != 0 || !fading.is_empty())
            && !player.is_paused()
            && output.checked.elapsed() >= DEVICE_CHECK
            && !output.lost.load(Ordering::Relaxed)
            && (!output.is_open() || output.default_changed())
        {
            output.open(tx.clone(), &status);
        }
        // A speaker that held a pause gone (another device picked): what it held is lost,
        // so playing again goes back to what it last played.
        if held && (!output.pauses() || output.generation != output_generation) {
            held = false;
            if current != 0 {
                rewind = held_position.take();
            }
        }
        if output.sync_slider(&status) {
            // Normalization is each song's `Meter`'s, not the players'.
            let v = bar_gain(&status, &output) * sleep_vol;
            player.set_volume(v);
            for f in &fading {
                f.player.set_volume(v);
            }
            // The slider may have just become the speaker's own level.
            wake();
        }
        if !fading.is_empty() {
            if let Some(f) = fading.iter().find(|f| f.natural) {
                status.sample_outgoing(song_pos(&f.song_ms), !f.player.is_paused() && !f.player.empty());
            }
            // The next song is taking too long: don't hold this one up any longer.
            for f in fading.iter_mut().filter(|f| !status.automix.load(Ordering::Relaxed) && f.waiting.is_some_and(|(at, _)| at.elapsed() > HANDOFF_WAIT)) {
                let len = if f.natural { mix_ms(&status, length) } else { status.crossfade_ms.load(Ordering::Relaxed) };
                log::debug!("audio: next song not ready, fading out over {} ms", f.start(len, status.automix.load(Ordering::Relaxed)));
            }
            fading.retain(|f| {
                if f.player.empty() {
                    if let Some(s) = &f.shared {
                        s.cancel();
                    }
                    false
                } else {
                    true
                }
            });
            if fading.is_empty() {
                status.mix_active.store(false, Ordering::Relaxed);
                wake();
                log::debug!("audio: crossfade done");
            }
        }
        if current != 0 {
            let pos = song_pos(&song_ms);
            let reported = if player.is_paused() { held_position.or(rewind).unwrap_or(pos) } else { pos };
            status.set_position(reported.as_millis() as u64);
            // Start the next song early, to crossfade into it. Not for songs barely
            // longer than the fade, nor while a pause fades out (it'd start the next one
            // playing). (The fade's in real time: more of the song when faster.)
            let crossfade = Duration::from_millis(mix_ms(&status, length) as u64).mul_f32(status.speed());
            if !ending_sent
                && !crossfade.is_zero()
                && !status.hushed.load(Ordering::Relaxed)
                && !status.stop_at_end.load(Ordering::Relaxed)
                && let Some(d) = length
                && d > crossfade * 2
                && pos + crossfade >= d
                // Not a podcast feed's file: the ads its host puts in make it run longer
                // than YouTube Music's length, so it plays to its real end.
                && shared.as_ref().is_some_and(|s| s.error().is_none() && !s.feed)
            {
                ending_sent = true;
                status.sample_outgoing(pos, !player.is_paused());
                let _ = events.send(AudioEvent::Ending { generation: current });
                wake();
            }
            // Stage the next song's decoder ahead of the end so it chains sample-accurately.
            // Not a podcast feed's file, for the same reason `Ending` isn't.
            let stage_before = GAPLESS_STAGE_BEFORE.mul_f32(status.speed());
            if !prepare_sent
                && queued.is_none()
                && crossfade.is_zero()
                && status.gapless.load(Ordering::Relaxed)
                && !status.stop_at_end.load(Ordering::Relaxed)
                && !status.hushed.load(Ordering::Relaxed)
                && let Some(d) = length
                && pos + stage_before >= d
                && shared.as_ref().is_some_and(|s| s.error().is_none() && !s.feed)
            {
                prepare_sent = true;
                let _ = events.send(AudioEvent::PrepareNext { generation: current });
                wake();
            }
            // Silence to the end (or before a hidden track): over now, as if it had ended.
            // Not once the next song chained behind it has started (the level and position
            // are still catching up to it), nor while a seek is on its way.
            let next_started = queued.as_ref().is_some_and(|q| q.phase.load(Ordering::Acquire) == STARTED);
            if !status.skip_silence.load(Ordering::Relaxed) {
                quiet_from = None;
            } else if !status.hushed.load(Ordering::Relaxed)
                && !next_started
                && !seek_busy.load(Ordering::Acquire)
                && silent_tail(&mut quiet_from, status.level(), pos, length)
            {
                if queued.is_some() {
                    // The next song is chained behind for gapless: end only this one, and the
                    // next goes on from it without a gap, as at its real end.
                    if fade_out.load(Ordering::Relaxed) != QUICK_FADE_MS {
                        log::info!("audio: silent from {:?} on, going on to the next song", quiet_from);
                        fade_out.store(QUICK_FADE_MS, Ordering::Relaxed);
                    }
                } else {
                    log::info!("audio: silent from {:?} on, ending the song there", quiet_from);
                    clear(&mut player, &output);
                }
            }
            // Paused just before the end, the song's over only once it's played again:
            // the next one mustn't start playing.
            if player.empty() && !status.hushed.load(Ordering::Relaxed) {
                clear_queued(&mut queued, &mut prepare_sent, true);
                // A failed download ends the decoder early: that's not the song ending.
                let event = match shared.as_ref().and_then(|s| s.failure()) {
                    Some(failure) => AudioEvent::Interrupted { generation: current, at: song_pos(&song_ms), failure },
                    None => AudioEvent::Finished { generation: current },
                };
                let _ = events.send(event);
                current = 0;
                output.seek_hold(false);
                shared = None;
                status.playing.store(false, Ordering::Relaxed);
                wake();
            }
        }
        // The sleep timer's fade, and the volume back once it's over or called off.
        let paused = player.is_paused();
        sleep_hush &= !paused;
        let now = Instant::now();
        let target = sleep_gain(sleep, sleep_hush, paused, now);
        let next = if target > sleep_vol && !paused {
            let last = sleep_rise.replace(now).unwrap_or(now);
            (sleep_vol + (now - last).as_secs_f32() / SLEEP_RISE.as_secs_f32()).min(target)
        } else {
            target
        };
        if next == target {
            sleep_rise = None;
        }
        if next != sleep_vol {
            sleep_vol = next;
            let v = bar_gain(&status, &output) * sleep_vol;
            player.set_volume(v);
            for f in &fading {
                f.player.set_volume(v);
            }
        }
    }
}

