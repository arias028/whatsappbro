use super::*;

/// One frame on its way to the UI.
#[derive(Clone, Debug)]
pub enum VideoTick {
    /// Our own camera, for the corner preview.
    Local(Arc<ColorImage>),
    /// The peer's picture, on a one-to-one call.
    Remote(Arc<ColorImage>),
    /// One member's picture on a group call, by the sender the media named, so the call screen
    /// can put it on that member's tile.
    RemoteFrom { sender: Jid, image: Arc<ColorImage> },
    /// The peer's picture could not be decoded: the peer is asked for a keyframe.
    Lost,
}

/// The most group members whose pictures are decoded at once. Each has a decoder of its own; a new
/// sender past the cap takes the place of the one that began first.
pub(super) const MAX_REMOTE_STREAMS: usize = 16;

/// The largest a group member's picture is converted at, either way round.
pub(super) const TILE_PICTURE: (usize, usize) = (640, 360);

/// The size a group member's picture of `size` is converted at: its own, or smaller to fit
/// [`TILE_PICTURE`] at its own shape. Never larger than it came.
pub(super) fn tile_picture(size: (usize, usize)) -> (usize, usize) {
    let (long, short) = (size.0.max(size.1), size.0.min(size.1));
    if long <= TILE_PICTURE.0 && short <= TILE_PICTURE.1 {
        return size;
    }
    crate::camera::fit_even(size, TILE_PICTURE)
}

/// One sender's picture being decoded.
pub(super) struct RemoteStream {
    pub(super) decoder: openh264::decoder::Decoder,
    /// Whether a keyframe has arrived, which is where a decoder can start.
    pub(super) started: bool,
    pub(super) waiting: FirstKeyframe,
    pub(super) orientation: u8,
}

/// The camera side of the call: the camera module delivers YUV 4:2:0 at a fixed size, so the
/// encoder and the preview both have a known layout, and the frames the engine wants are complete
/// H.264 Annex-B access units led by an access-unit delimiter.
///
/// A device change starts a fresh thread rather than telling this one to switch: a running encoder
/// carries state the new device's stream cannot inherit.
pub(super) struct CameraCapture {
    pub(super) timed: async_channel::Receiver<TimedVideoFrame>,
    /// Cleared when the camera is no longer wanted, and read by the capture loop between frames.
    pub(super) running: Arc<AtomicBool>,
    /// Set when the engine needs a keyframe; the next frame is encoded as one.
    pub(super) keyframe: Arc<AtomicBool>,
    /// Set by the capture thread as it leaves, so `stop` can wait for the device to be released
    /// before another camera opens it, without waiting forever on a driver that hangs.
    pub(super) finished: std::sync::mpsc::Receiver<()>,
}

/// How long a camera is given to open and build its encoder before the video direction gives up.
///
/// The wait is what keeps a busy camera or an encoder that will not start from signaling a video
/// call with no outgoing picture. It covers macOS's permission prompt the first time a camera is
/// used, which the capture thread waits on.
pub(super) const CAMERA_STARTUP: std::time::Duration = std::time::Duration::from_secs(20);
/// How long a stopping camera is waited for before its thread is left to finish on its own.
pub(super) const CAMERA_RELEASE: std::time::Duration = std::time::Duration::from_secs(2);

impl CameraCapture {
    /// Opens `device` (the first camera when `None`) on a thread of its own and waits until it
    /// delivers, so a call never signals video it cannot send. Blocking: call it off the async loop.
    ///
    /// `rate` is what the call's rate control last decided; the thread reads it between frames.
    pub(super) fn start(
        device: Option<String>,
        ticks: async_channel::Sender<VideoTick>,
        rate: Arc<RateShare>,
        diag: Arc<crate::call_diag::CallVideo>,
    ) -> Result<Self> {
        let (frames, timed) = async_channel::bounded::<TimedVideoFrame>(4);
        let running = Arc::new(AtomicBool::new(true));
        let keyframe = Arc::new(AtomicBool::new(false));
        let (ready, came_up) = std::sync::mpsc::channel::<Result<(), String>>();
        let (done, finished) = std::sync::mpsc::channel::<()>();
        let alive = CaptureAlive(Arc::clone(&running));
        let stopping = Arc::clone(&running);
        let forced = Arc::clone(&keyframe);
        std::thread::Builder::new()
            .name("whatsappbro-camera".to_owned())
            .spawn(move || {
                let _alive = alive;
                let controls = CaptureControls {
                    stopping: &stopping,
                    keyframe: &forced,
                    rate: &rate,
                    diag: &diag,
                };
                capture(device, frames, ticks, controls, ready);
                let _ = done.send(());
            })
            .context("camera thread could not be started")?;
        let capture = Self {
            timed,
            running,
            keyframe,
            finished,
        };
        match came_up.recv_timeout(CAMERA_STARTUP) {
            Ok(Ok(())) => Ok(capture),
            Ok(Err(error)) => Err(anyhow!(error)),
            Err(_) => Err(anyhow!("the camera did not start in time")),
        }
    }

    /// Ends the camera: the loop sees the cleared flag after the frame it is waiting for, and the
    /// device is released before this returns, unless the driver hangs past [`CAMERA_RELEASE`].
    pub(super) fn stop(&mut self) {
        if self.running.swap(false, Ordering::Relaxed) {
            let _ = self.finished.recv_timeout(CAMERA_RELEASE);
        }
    }

    pub(super) fn running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Clears a capture's running flag on the way out, including when the thread panics.
pub(super) struct CaptureAlive(Arc<AtomicBool>);

impl Drop for CaptureAlive {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// The `VideoSource` the engine pulls access units from.
pub(super) struct LocalVideoSource {
    pub(super) timed: async_channel::Receiver<TimedVideoFrame>,
    /// Never fed: the engine uses the timestamped channel above.
    pub(super) empty: async_channel::Receiver<Vec<u8>>,
}

impl VideoSource for LocalVideoSource {
    fn frames(&self) -> async_channel::Receiver<Vec<u8>> {
        self.empty.clone()
    }

    fn timed_frames(&self) -> Option<async_channel::Receiver<TimedVideoFrame>> {
        Some(self.timed.clone())
    }

    fn rtp_timestamp_stride(&self) -> u32 {
        VIDEO_TS_STRIDE
    }
}

/// The `VideoSink` the engine hands the peer's access units to.
pub(super) struct RemoteVideoSink {
    pub(super) tx: async_channel::Sender<VideoFrame>,
}

impl VideoSink for RemoteVideoSink {
    fn playout(&self) -> async_channel::Sender<VideoFrame> {
        self.tx.clone()
    }
}

/// Everything the video direction owns, plus what a device change or camera toggle needs.
pub struct VideoPipeline {
    pub(super) ticks: async_channel::Sender<VideoTick>,
    pub(super) remote_tx: async_channel::Sender<VideoFrame>,
    pub(super) camera: Option<CameraCapture>,
    pub(super) device: Option<String>,
    /// How much the camera sends, adapted to the peer's reports. It outlives a camera switch: the
    /// path has not changed because the camera did.
    pub(super) rate: RateControl,
    pub(super) rate_share: Arc<RateShare>,
    /// What both directions' pictures did, counted for the heartbeat, and dumped when asked.
    pub(super) diag: Arc<crate::call_diag::CallVideo>,
    /// What the peer's RTCP feedback has asked of our video, for the heartbeat's log line.
    pub(super) feedback: crate::video_rate::PeerFeedback,
    /// The WhatsApp extension of the peer's latest report on our video: 24 bytes of transport
    /// statistics after the standard report block, of which only the bytes and the rate received
    /// are decoded ([`crate::video_rate::peer_receiving`]). Logged whole so a call's numbers can be
    /// set beside what we know we sent.
    pub(super) report_extension: Vec<u8>,
    /// The peer's latest interarrival jitter for our video, in the 90 kHz clock, for the log.
    pub(super) peer_jitter: Option<u32>,
}

impl VideoPipeline {
    /// Starts the camera and the peer's decoder. The returned receiver carries both directions'
    /// frames to the UI. Waits for the camera, so it runs on a blocking thread.
    pub async fn start(
        device: Option<String>,
        call_id: &str,
    ) -> Result<(Self, async_channel::Receiver<VideoTick>)> {
        let diag = Arc::new(crate::call_diag::CallVideo::new(call_id));
        tokio::task::spawn_blocking(move || Self::start_blocking(device, diag))
            .await
            .map_err(|error| anyhow!("the camera thread failed: {error}"))?
    }

    pub(super) fn start_blocking(
        device: Option<String>,
        diag: Arc<crate::call_diag::CallVideo>,
    ) -> Result<(Self, async_channel::Receiver<VideoTick>)> {
        // Room for a picture from each of several group members between two drains.
        let (ticks, tick_rx) = async_channel::bounded::<VideoTick>(8);
        let (remote_tx, remote_rx) = async_channel::bounded::<VideoFrame>(8);
        decode_remote(remote_rx, ticks.clone(), Arc::clone(&diag));
        let rate_share = Arc::new(RateShare::default());
        let rate = RateControl::new(Arc::clone(&rate_share));
        // A machine without a camera, or one whose camera is busy, still takes part in a video
        // call: it sees the other side, its own camera reads as off, and the camera button says
        // why when pressed.
        let camera = match CameraCapture::start(
            device.clone(),
            ticks.clone(),
            Arc::clone(&rate_share),
            Arc::clone(&diag),
        ) {
            Ok(camera) => Some(camera),
            Err(error) => {
                log::warn!("[CALL] the video call goes on without our camera: {error}");
                None
            }
        };
        Ok((
            Self {
                ticks,
                remote_tx,
                camera,
                device,
                rate,
                rate_share,
                feedback: Default::default(),
                report_extension: Vec::new(),
                peer_jitter: None,
                diag,
            },
            tick_rx,
        ))
    }

    /// The rate and picture the camera is sent at right now.
    pub fn rate(&self) -> crate::video_rate::Setting {
        self.rate.setting()
    }

    /// One RTCP packet from the peer, read for what it says about our video.
    pub(super) fn on_rtcp(
        &mut self,
        reports_audio: bool,
        reports_video: bool,
        blocks: &[(u32, u8)],
        estimates: &[u32],
    ) -> Option<RateChange> {
        self.rate.on_rtcp(
            reports_audio,
            reports_video,
            blocks,
            estimates,
            Instant::now(),
        )
    }

    /// What the peer says it receives of our video, from its report's extension.
    pub(super) fn on_peer_receiving(
        &mut self,
        receiving: crate::video_rate::PeerReceiving,
    ) -> Option<RateChange> {
        self.rate.on_peer_receiving(receiving, Instant::now())
    }

    /// The relay connection could not take all the video queued for it.
    pub(super) fn on_send_drops(&mut self) -> Option<RateChange> {
        self.rate.on_send_drops(Instant::now())
    }

    /// The camera thread could not hand all its frames to the engine.
    pub(super) fn on_capture_drops(&mut self) -> Option<RateChange> {
        self.rate.on_capture_drops(Instant::now())
    }

    /// The FEC bytes the engine has sent so far in the call, which the encoder's share of the rate
    /// is measured against.
    pub(super) fn on_fec_sent(&mut self, fec_bytes_total: u64) {
        self.rate.on_fec_sent(fec_bytes_total);
    }

    pub(super) fn source(&self) -> LocalVideoSource {
        let (empty_tx, empty) = async_channel::bounded::<Vec<u8>>(1);
        drop(empty_tx);
        let timed = match &self.camera {
            Some(camera) => camera.timed.clone(),
            // No camera running: a closed timestamped channel, so the feed simply sees no frames.
            None => {
                let (unused, closed) = async_channel::bounded::<TimedVideoFrame>(1);
                drop(unused);
                closed
            }
        };
        LocalVideoSource { timed, empty }
    }

    pub(super) fn sink(&self) -> RemoteVideoSink {
        RemoteVideoSink {
            tx: self.remote_tx.clone(),
        }
    }

    /// Releases the camera. A resume builds a new source, so nothing here is kept.
    pub fn pause_camera(&mut self) {
        if let Some(mut camera) = self.camera.take() {
            camera.stop();
        }
    }

    /// Starts capturing from `device` again, reusing the frame channel the UI already drains.
    /// Waits for the camera, so it runs on a blocking thread.
    pub async fn resume_camera(&mut self, device: Option<String>) -> Result<()> {
        let previous = self.camera.take();
        self.device = device.clone();
        let ticks = self.ticks.clone();
        let rate = Arc::clone(&self.rate_share);
        let diag = Arc::clone(&self.diag);
        // The old camera is released first, on the same blocking thread, so the new one never
        // races it for the device.
        let camera = tokio::task::spawn_blocking(move || {
            drop(previous);
            CameraCapture::start(device, ticks, rate, diag)
        })
        .await
        .map_err(|error| anyhow!("the camera thread failed: {error}"))??;
        self.camera = Some(camera);
        Ok(())
    }

    /// Whether the camera is capturing right now. A capture thread that ended (an unplugged
    /// camera, one another program took) reads as off, so the frame channel and the controls agree.
    pub fn camera_running(&self) -> bool {
        self.camera.as_ref().is_some_and(CameraCapture::running)
    }

    /// Asks the encoder for a keyframe, which the engine needs whenever the peer's decoder has
    /// lost track (a lost packet, a resumed camera).
    pub fn force_keyframe(&self) {
        if let Some(camera) = &self.camera {
            camera.keyframe.store(true, Ordering::Relaxed);
        }
    }

    /// Ends the video direction: the capture thread stops and the device is released.
    pub fn shutdown(&mut self) {
        if let Some(mut camera) = self.camera.take() {
            camera.stop();
        }
    }
}

/// Captures from the camera, encodes each frame to an Annex-B access unit, and feeds the preview.
///
/// Runs on its own thread: the platforms' capture objects are not all `Send`, the camera read is
/// blocking, and the `openh264` encoder is not shared. Everything it hands out goes through a
/// bounded channel with `try_send`, so a stalled consumer drops a frame instead of stalling the
/// camera.
pub(super) fn capture(
    device: Option<String>,
    timed: async_channel::Sender<TimedVideoFrame>,
    ticks: async_channel::Sender<VideoTick>,
    controls: CaptureControls<'_>,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) {
    // The camera's own shape decides the frame the encoder runs at, within the budget either way
    // round, so a portrait camera is encoded portrait.
    let budget = (CAPTURE_LONG_SIDE, CAPTURE_SHORT_SIDE);
    let mut source = match crate::camera::Source::open(device.as_deref(), budget, VIDEO_FPS) {
        Ok(source) => source,
        Err(error) => {
            log::error!("[CALL] camera capture could not start: {error}");
            let _ = ready.send(Err(error));
            return;
        }
    };
    let plan = SendPlan::new(source.size(), f64::from(source.fps()), controls.rate.load());
    let encoder = match CameraEncoder::new(&plan) {
        Ok(encoder) => encoder,
        Err(error) => {
            log::error!("[CALL] camera encoder could not start: {error}");
            source.stop();
            ticks.close();
            let _ = ready.send(Err(format!("the camera encoder could not start: {error}")));
            return;
        }
    };
    // The camera and the encoder are both up: only now is a video call worth signaling.
    let _ = ready.send(Ok(()));
    capture_frames(&mut source, controls, &timed, &ticks, plan, encoder);
    source.stop();
}

/// What the camera thread reads between frames.
pub(super) struct CaptureControls<'a> {
    /// Cleared when the camera is no longer wanted.
    stopping: &'a AtomicBool,
    /// Set when the engine needs a keyframe; the next frame sent is encoded as one.
    keyframe: &'a AtomicBool,
    /// The rate and the picture size the call's rate control last chose.
    rate: &'a RateShare,
    /// Where what is sent is counted, and dumped when asked.
    diag: &'a crate::call_diag::CallVideo,
}

/// How the camera's frames are being sent right now: at what size, how many of them, and how fast.
#[derive(Debug)]
pub(super) struct SendPlan {
    /// The camera's own picture, within the capture budget.
    pub(super) full: (usize, usize),
    /// The camera's frame rate as last measured (or as the driver granted it, to begin with).
    pub(super) camera_fps: f64,
    pub(super) setting: crate::video_rate::Setting,
    /// The picture sent: the camera's own shape, within the setting's step.
    pub(super) size: (usize, usize),
    /// One frame sent for every this many the camera gives.
    pub(super) every: u32,
}

impl SendPlan {
    pub(super) fn new(full: (usize, usize), camera_fps: f64, setting: crate::video_rate::Setting) -> Self {
        let tier = setting.tier();
        let rounded = camera_fps.round().clamp(1.0, f64::from(u32::MAX)) as u32;
        Self {
            full,
            camera_fps,
            setting,
            size: crate::camera::fit_even(full, (tier.long_side, tier.short_side)),
            every: crate::video_rate::decimation(rounded, tier.fps),
        }
    }

    /// Frames a second actually sent.
    pub(super) fn sent_fps(&self) -> f64 {
        self.camera_fps / f64::from(self.every)
    }

    /// Bytes in one YUV 4:2:0 picture of the size sent.
    pub(super) fn frame_len(&self) -> usize {
        let (width, height) = self.size;
        width * height + 2 * (width / 2) * (height / 2)
    }

    pub(super) fn describe(&self) -> String {
        format!(
            "{}x{} at {:.1} fps (one in {} camera frames), {} kbps",
            self.size.0,
            self.size.1,
            self.sent_fps(),
            self.every,
            self.setting.bitrate / 1000
        )
    }
}

/// The encoder for one step of picture size and frame rate, and the rate it runs at.
pub(super) struct CameraEncoder {
    pub(super) encoder: openh264::encoder::Encoder,
    /// The rate the encoder was last moved to; `None` until the first frame has initialised it.
    pub(super) applied: Option<u32>,
    pub(super) wanted: u32,
    /// Whether moving the rate has failed once, so the log says it once.
    pub(super) refused: bool,
}

impl CameraEncoder {
    /// Built at the step's ceiling. openh264 takes its rate limit from the configuration when the
    /// first frame initialises it, and a rate set later cannot pass that limit, so the wanted rate
    /// is applied once the encoder is running and can then move anywhere under the ceiling.
    pub(super) fn new(plan: &SendPlan) -> std::result::Result<Self, openh264::Error> {
        Ok(Self {
            encoder: video_encoder(plan.sent_fps(), plan.setting.tier().max_bitrate)?,
            applied: None,
            wanted: plan.setting.bitrate,
            refused: false,
        })
    }

    pub(super) fn set_bitrate(&mut self, bitrate: u32) {
        self.wanted = bitrate;
    }

    /// Encodes one picture into an access unit led by an access-unit delimiter, so the peer's
    /// depacketizer sees the boundaries an encoder would have produced.
    pub(super) fn encode(
        &mut self,
        planes: &Yuv420<'_>,
        keyframe: bool,
    ) -> std::result::Result<Vec<u8>, openh264::Error> {
        if keyframe {
            self.encoder.force_intra_frame();
        }
        let mut unit = vec![0x00, 0x00, 0x00, 0x01, 0x09, 0xF0];
        self.encoder.encode(planes)?.write_vec(&mut unit);
        if self.applied != Some(self.wanted) {
            if set_encoder_bitrate(&mut self.encoder, self.wanted) {
                self.applied = Some(self.wanted);
            } else if !self.refused {
                self.refused = true;
                log::warn!("[CALL] the camera encoder would not change its bitrate");
            }
        }
        Ok(unit)
    }
}

/// How often the camera sends a keyframe unasked.
///
/// A keyframe is several times a delta frame's size, and it leaves at once: on a path near its
/// limit it is what gets lost. Every two seconds took a large share of a call's rate, and the peer
/// asks for one whenever its decoder loses its reference (a real call's peer asked forty times in
/// four minutes), so the unasked ones are only a backstop.
pub(super) const KEYFRAME_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// The H.264 encoder a call's camera feeds: Constrained Baseline, which is what WhatsApp's clients
/// decode, with a keyframe every [`KEYFRAME_EVERY`] so a peer that lost one recovers on its own.
///
/// Rate control keeps to the bitrate rather than to a quality: on a call the bitrate is what the
/// path carries, and an encoder that overshoots it on a busy scene is sending loss.
pub(super) fn video_encoder(
    fps: f64,
    bitrate: u32,
) -> std::result::Result<openh264::encoder::Encoder, openh264::Error> {
    use openh264::encoder::{
        BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, Profile, RateControlMode,
    };
    let fps = fps.clamp(1.0, f64::from(VIDEO_FPS));
    let config = EncoderConfig::new()
        .profile(Profile::Baseline)
        .bitrate(BitRate::from_bps(bitrate))
        .rate_control_mode(RateControlMode::Bitrate)
        .max_frame_rate(FrameRate::from_hz(fps as f32))
        .intra_frame_period(IntraFramePeriod::from_num_frames(
            (fps * KEYFRAME_EVERY.as_secs_f64()).round() as u32,
        ))
        .skip_frames(false);
    Encoder::with_api_config(openh264::OpenH264API::from_source(), config)
}

/// Moves a running encoder to `bitrate` without restarting it, so a rate change costs no keyframe.
/// `false` if openh264 refused.
pub(super) fn set_encoder_bitrate(encoder: &mut openh264::encoder::Encoder, bitrate: u32) -> bool {
    let mut info = openh264_sys2::SBitrateInfo {
        iLayer: openh264_sys2::SPATIAL_LAYER_ALL,
        iBitrate: std::os::raw::c_int::try_from(bitrate).unwrap_or(std::os::raw::c_int::MAX),
    };
    // SAFETY: `ENCODER_OPTION_BITRATE` reads one `SBitrateInfo` through the pointer during the
    // call, and `info` lives across it. The encoder has encoded a frame, so it is initialised,
    // which `SetOption` requires. The openh264 crate re-applies its configured rate only when the
    // picture size changes, and a camera encoder never sees a new size: a new size gets a new
    // encoder.
    let status = unsafe {
        encoder.raw_api().set_option(
            openh264_sys2::ENCODER_OPTION_BITRATE,
            (&raw mut info).cast::<std::os::raw::c_void>(),
        )
    };
    status == 0
}

/// Reads frames from one camera until the call stops it, encoding and previewing the ones it sends.
///
/// The camera is thinned to an even fraction of its own rate, every `n`th frame, so the frames
/// sent are evenly spaced, and each carries the time the camera took it, snapped to that spacing.
/// The frames in between are let go without being converted. The picture size, the frame rate and
/// the bitrate follow the call's rate control, read between frames.
pub(super) fn capture_frames(
    source: &mut crate::camera::Source,
    controls: CaptureControls<'_>,
    timed: &async_channel::Sender<TimedVideoFrame>,
    ticks: &async_channel::Sender<VideoTick>,
    mut plan: SendPlan,
    mut encoder: CameraEncoder,
) {
    let mut bytes = vec![0u8; plan.frame_len()];
    let mut clock = FrameClock::new(Instant::now(), plan.sent_fps());
    let mut cadence = Cadence::new(plan.camera_fps);
    // Camera frames since the last one sent; the next is sent when this reaches zero.
    let mut countdown = 0u32;
    // Set when a frame did not make it to the engine: the peer's decoder has lost its reference,
    // so nothing but a frame it can start from is worth sending, and that not too often, or a
    // queue that is full because the path is short is filled with keyframes.
    let mut resync = false;
    let mut resynced_at: Option<Instant> = None;
    log::info!(
        "[CALL] camera enabled size={}x{} sending {}",
        plan.full.0,
        plan.full.1,
        plan.describe()
    );
    loop {
        if !controls.stopping.load(Ordering::Relaxed) {
            log::info!("[CALL] camera disabled");
            return;
        }
        let wanted = controls.rate.load();
        if wanted.tier != plan.setting.tier {
            let next = SendPlan::new(plan.full, plan.camera_fps, wanted);
            match CameraEncoder::new(&next) {
                Ok(fresh) => {
                    encoder = fresh;
                    clock.respace(next.sent_fps());
                    plan = next;
                    bytes.resize(plan.frame_len(), 0);
                    countdown = 0;
                    log::info!("[CALL] camera now sends {}", plan.describe());
                }
                // The step stays as it was; the next frame tries again.
                Err(error) => log::warn!("[CALL] the camera encoder could not restart: {error}"),
            }
        }
        plan.setting.bitrate = wanted.bitrate;
        // The rate chosen is what goes on the wire, and the engine's FEC takes its share of it.
        encoder.set_bitrate(controls.rate.encoder_bitrate(wanted));

        let send = countdown == 0;
        let read = if send {
            source.read(&mut bytes, plan.size)
        } else {
            source.skip()
        };
        let captured = match read {
            crate::camera::Read::Frame(captured) => captured,
            // Not a picture: the frame that was due goes out with the next one instead.
            crate::camera::Read::Idle => continue,
            crate::camera::Read::Ended => {
                log::warn!("[CALL] the camera stopped delivering frames");
                return;
            }
        };
        countdown = if send { plan.every - 1 } else { countdown - 1 };
        // A camera that slows down in the dark, or never ran at the rate it claimed, gets a new
        // fraction, so the frames sent stay close to the step's rate.
        if let Some(measured) = cadence.observe(captured) {
            let next = SendPlan::new(plan.full, measured, plan.setting);
            if next.every != plan.every {
                match CameraEncoder::new(&next) {
                    Ok(fresh) => {
                        encoder = fresh;
                        clock.respace(next.sent_fps());
                        plan = next;
                        countdown = 0;
                        log::info!(
                            "[CALL] camera runs at {measured:.1} fps, sending {}",
                            plan.describe()
                        );
                    }
                    Err(error) => {
                        log::warn!("[CALL] the camera encoder could not restart: {error}")
                    }
                }
            } else {
                plan.camera_fps = measured;
                clock.respace(plan.sent_fps());
            }
        }
        if !send {
            continue;
        }

        let (width, height) = plan.size;
        let (luma_len, chroma_len) = (width * height, (width / 2) * (height / 2));
        let luma = &bytes[..luma_len];
        let chroma_u = &bytes[luma_len..luma_len + chroma_len];
        let chroma_v = &bytes[luma_len + chroma_len..luma_len + 2 * chroma_len];
        let planes = Yuv420 {
            y: luma,
            u: chroma_u,
            v: chroma_v,
            size: plan.size,
        };
        let resync_due = resync && resynced_at.is_none_or(|at| at.elapsed() >= RESYNC_GAP);
        // A delta frame the peer cannot decode only adds to a queue that is already full.
        let encode = !resync || resync_due;
        let keyframe = encode && (controls.keyframe.swap(false, Ordering::Relaxed) || resync_due);
        if resync_due {
            resynced_at = Some(Instant::now());
        }
        if encode {
            match encoder.encode(&planes, keyframe) {
                Ok(unit) => {
                    controls.diag.counters.sent(&unit);
                    controls.diag.sent.write(&unit);
                    let len = unit.len();
                    // The library's clock shares no origin with ours, so the capture goes over
                    // by its age: the peer reads the time from capture to departure from it.
                    let captured_at =
                        whatsapp_rust::wacore::time::Instant::now() - captured.elapsed();
                    let frame = TimedVideoFrame::builder()
                        .data(unit)
                        .timestamp(clock.stamp(captured))
                        .captured_at(captured_at)
                        .build();
                    // A full queue means the wire is behind. The frame is dropped, which leaves the
                    // peer's decoder without its reference, so the next frame sent starts afresh,
                    // and the rate control hears that the path carries less than is sent.
                    if timed.try_send(frame).is_err() {
                        resync = true;
                        controls.rate.note_queue_drop();
                    } else {
                        controls.rate.note_sent(len);
                        if keyframe {
                            resync = false;
                        }
                    }
                }
                Err(error) => log::warn!("[CALL] camera frame could not be encoded: {error}"),
            }
        }

        let image = crate::video::rgb_image(
            luma,
            chroma_u,
            chroma_v,
            (width, width / 2, width / 2),
            (width, height),
            preview_size(plan.size),
            // Our own frames arrive upright from the camera: there is no rotation to undo.
            0,
        );
        let _ = ticks.try_send(VideoTick::Local(Arc::new(image)));
    }
}

/// A camera frame as `openh264` wants it: three contiguous planes with no row padding.
pub(super) struct Yuv420<'a> {
    pub(super) y: &'a [u8],
    pub(super) u: &'a [u8],
    pub(super) v: &'a [u8],
    pub(super) size: (usize, usize),
}

impl openh264::formats::YUVSource for Yuv420<'_> {
    fn dimensions(&self) -> (usize, usize) {
        self.size
    }

    fn strides(&self) -> (usize, usize, usize) {
        (self.size.0, self.size.0 / 2, self.size.0 / 2)
    }

    fn y(&self) -> &[u8] {
        self.y
    }

    fn u(&self) -> &[u8] {
        self.u
    }

    fn v(&self) -> &[u8] {
        self.v
    }
}

/// Decodes the peer's access units into pictures for the UI.
///
/// A decoder cannot start on a delta frame, so frames are skipped until the sink marks one as a
/// keyframe. A group call's frames each name their sender, and each sender gets a decoder of its
/// own (at most [`MAX_REMOTE_STREAMS`]), so every member's picture reaches its own tile; a
/// one-to-one call's carry no sender and share one. Runs on its own thread for the same reason the
/// encoder does.
pub(super) fn decode_remote(
    frames: async_channel::Receiver<VideoFrame>,
    ticks: async_channel::Sender<VideoTick>,
    diag: Arc<crate::call_diag::CallVideo>,
) {
    let spawned = std::thread::Builder::new()
        .name("whatsappbro-remote-video".to_owned())
        .spawn(move || {
            use openh264::formats::YUVSource as _;

            let mut streams: std::collections::HashMap<Option<Jid>, RemoteStream> =
                std::collections::HashMap::new();
            // The order the senders began in, so the cap lets go of the oldest stream.
            let mut order: std::collections::VecDeque<Option<Jid>> =
                std::collections::VecDeque::new();
            // What the peer's stream says of itself, logged when it changes: which H.264 features
            // the decoder has to handle, and the picture's size.
            let mut profile = None;
            let mut size = (0, 0);
            while let Ok(frame) = frames.recv_blocking() {
                diag.received.write(&frame.data);
                if let Some(seen) = crate::call_diag::stream_profile(&frame.data)
                    && profile != Some(seen)
                {
                    profile = Some(seen);
                    log::info!(
                        "[CALL] the peer's video is H.264 {} (profile_idc={} constraints=0x{:02x} level_idc={})",
                        seen.name(),
                        seen.profile,
                        seen.constraints,
                        seen.level
                    );
                }
                let key = frame.sender.as_ref().map(Jid::to_non_ad);
                if !streams.contains_key(&key) {
                    let Ok(decoder) = openh264::decoder::Decoder::new() else {
                        log::error!("[CALL] remote video decoder could not start");
                        return;
                    };
                    if order.len() >= MAX_REMOTE_STREAMS
                        && let Some(oldest) = order.pop_front()
                    {
                        streams.remove(&oldest);
                    }
                    order.push_back(key.clone());
                    streams.insert(
                        key.clone(),
                        RemoteStream {
                            decoder,
                            started: false,
                            waiting: FirstKeyframe::default(),
                            orientation: 0,
                        },
                    );
                }
                let Some(stream) = streams.get_mut(&key) else {
                    continue;
                };
                if !stream.started {
                    if !frame.keyframe {
                        // The peer's video is flowing and none of it can be decoded: its first
                        // keyframe went missing, or went out before this side could read it. A peer
                        // sends another only when asked, so the screen would otherwise say its
                        // camera is off for the whole call. The engine sends the request (on a
                        // one-to-one call; a group's members send keyframes on their own schedule).
                        if stream.waiting.ask(Instant::now()) {
                            let _ = ticks.try_send(VideoTick::Lost);
                        }
                        continue;
                    }
                    stream.started = true;
                }
                // The peer's camera rotation, which the frames carry so a phone held upright arrives
                // upright. It rides the same bits on a keyframe and on a delta frame, and a peer
                // that turns its phone changes it mid-call, so it is read per frame rather than once.
                let orientation = frame.orientation & 0x03;
                if orientation != stream.orientation {
                    stream.orientation = orientation;
                    log::info!(
                        "[CALL] remote camera orientation is {} degrees",
                        orientation as u32 * 90
                    );
                }
                let turns = crate::video::orientation_turns(orientation);
                match stream.decoder.decode(&frame.data) {
                    Ok(Some(decoded)) => {
                        let (width, height) = decoded.dimensions();
                        if width == 0 || height == 0 {
                            continue;
                        }
                        diag.counters.decoded();
                        if (width, height) != size {
                            size = (width, height);
                            log::info!("[CALL] the peer's video decodes at {width}x{height}");
                        }
                        // A member's picture fills a tile of a grid, never the window, so it is
                        // converted at a tile's size: a dozen full pictures a frame would be more
                        // than the interface thread can upload.
                        let out = if key.is_some() {
                            tile_picture((width, height))
                        } else {
                            (width, height)
                        };
                        let image = Arc::new(crate::video::rgb_image(
                            decoded.y(),
                            decoded.u(),
                            decoded.v(),
                            decoded.strides(),
                            (width, height),
                            out,
                            turns,
                        ));
                        let tick = match key {
                            Some(sender) => VideoTick::RemoteFrom { sender, image },
                            None => VideoTick::Remote(image),
                        };
                        let _ = ticks.try_send(tick);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        diag.counters.undecodable();
                        log::debug!("[CALL] remote video frame was not decodable: {error}");
                        let _ = ticks.try_send(VideoTick::Lost);
                    }
                }
            }
        });
    if let Err(error) = spawned {
        log::error!("[CALL] remote video decoder could not start: {error}");
    }
}

/// RTCP payload-specific feedback (RFC 4585), the packet type a receiver estimate (REMB) rides.
pub(super) const RTCP_PAYLOAD_SPECIFIC: u8 = 206;

/// Says in the log how the camera's rate moved and why. Numbers only.
///
/// The slow climb on a clean path moves the rate every second or so, so only a new picture size
/// or a cut makes the shipped log; the climb is there at debug level.
pub(super) fn log_rate_change(call_id: &str, change: RateChange) {
    use crate::video_rate::Reason;
    let reason = match change.reason {
        Reason::Loss(loss) => format!("the peer lost {:.0}% of it", loss * 100.0),
        Reason::Clean => "the peer reports a clean path".to_owned(),
        Reason::SendDrops => "video was dropped before it was sent".to_owned(),
        Reason::CaptureDrops => "camera frames backed up before the engine".to_owned(),
        Reason::Estimate(bitrate) => format!("the peer can take {} kbps", bitrate / 1000),
        Reason::Receiving(bitrate) => {
            format!("the peer receives only {} kbps", bitrate / 1000)
        }
        Reason::Delay(queued) => format!(
            "the round trip stood {} ms above its shortest",
            queued.as_millis()
        ),
    };
    let level = if change.from.tier != change.to.tier || change.reason != Reason::Clean {
        log::Level::Info
    } else {
        log::Level::Debug
    };
    log::log!(
        level,
        "[CALL] video rate call_id={call_id} {} kbps {} -> {} kbps {} ({reason})",
        change.from.bitrate / 1000,
        change.from.tier().name,
        change.to.bitrate / 1000,
        change.to.tier().name
    );
}

/// While the decoder waits for the peer's first keyframe, when to ask for one again.
#[derive(Debug, Default)]
pub(super) struct FirstKeyframe {
    pub(super) asked: Option<Instant>,
}

impl FirstKeyframe {
    /// A frame arrived that the decoder cannot start on: whether to ask the peer for a keyframe
    /// now. The first time at once, then once a [`FIRST_KEYFRAME_RETRY`], since a request can be
    /// lost on the way like anything else.
    pub(super) fn ask(&mut self, now: Instant) -> bool {
        if self
            .asked
            .is_some_and(|at| now.duration_since(at) < FIRST_KEYFRAME_RETRY)
        {
            return false;
        }
        if self.asked.is_none() {
            log::info!("[CALL] the peer's video began without a keyframe; asking for one");
        }
        self.asked = Some(now);
        true
    }
}
