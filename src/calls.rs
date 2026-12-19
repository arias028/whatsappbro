//! 1:1 WhatsApp calling: signaling, media, audio devices, camera, and state.
//!
//! The protocol, the encryption and the media engine are whatsapp-rust's (`Client::voip()`); this
//! module keeps the state the interface draws. Audio goes through rodio, the layer the rest of the
//! app plays and records with, so a call opens the platform's own audio API (PipeWire or ALSA,
//! CoreAudio, WASAPI). The engine's 16 kHz mono frames meet whatever rate and channel count a device
//! wants inside [`crate::call_audio`], and each direction sits behind a *stable* channel, so
//! changing the input or output device replaces only the stream behind it without the engine ever
//! seeing a port close.
//!
//! Video is H.264 Annex-B both ways, because that is what the library transports: it never touches
//! pixels. Capture encodes with the `openh264` encoder the app already links, and the peer's access
//! units decode back to `egui` images with the `openh264` decoder `crate::video` already uses.
//! Frames cross to the UI through [`VideoTick`]; no decode work happens on the UI thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use egui::ColorImage;

use crate::model::CallDirection;
use crate::video_rate::{Cadence, Change as RateChange, FrameClock, RateControl, RateShare};
use whatsapp_rust::prelude::{Client, Jid};
use whatsapp_rust::types::call::{CallAction, IncomingCall};
use whatsapp_rust::types::group_call::{GroupCallParticipant, GroupCallUpdate};
use whatsapp_rust::voip::{
    CallEvent, CallHandle, TimedVideoFrame, VideoFrame, VideoSink, VideoSource,
};

/// The pixel budget one camera session encodes within: a landscape frame at most 1280 by 720, a
/// portrait one at most 720 by 1280. It is the largest step of [`crate::video_rate::TIERS`]; a path
/// that carries less is sent one of the smaller ones.
///
/// Following the camera's own aspect is what keeps a portrait camera portrait on the peer's screen
/// and in the corner preview. Stretching it into one fixed landscape frame would either pad it into
/// a letterbox or squash it, and neither is what the camera saw. The budget is 720p because that is
/// what the peer's screen is: a smaller frame is scaled up twice (once by this side's bitrate and
/// again by the phone) and reads as the soft, blocky picture a 640 by 360 call is.
const CAPTURE_LONG_SIDE: usize = TOP_TIER.long_side;
const CAPTURE_SHORT_SIDE: usize = TOP_TIER.short_side;
const TOP_TIER: crate::video_rate::Tier =
    crate::video_rate::TIERS[crate::video_rate::TIERS.len() - 1];
/// The largest the corner preview may be, in the same orientation as the capture. The preview is a
/// thumbnail rather than the call, so it stays the size of one and costs nothing to draw.
const PREVIEW_LONG_SIDE: usize = 320;
const PREVIEW_SHORT_SIDE: usize = 180;
/// The cadence the camera is asked for: what WhatsApp's own clients send at most. A camera that
/// grants fewer frames is used at what it gives; one that grants more is thinned to an even
/// fraction of its own rate (see [`crate::video_rate::decimation`]), and the frames carry their own
/// capture times, so nothing plays back at the wrong speed.
const VIDEO_FPS: u32 = TOP_TIER.fps;
/// RTP video clock (90 kHz) divided by the capture cadence.
const VIDEO_TS_STRIDE: u32 = 90_000 / VIDEO_FPS;
/// How long a call may ring here with no word of how it ended. WhatsApp stops ringing an
/// unanswered call well within this, so a call still ringing past it lost its ending.
pub const RING_LIMIT: Duration = Duration::from_secs(120);
/// How often the decoder, while it waits for the peer's first keyframe, asks for one again.
pub(super) const FIRST_KEYFRAME_RETRY: std::time::Duration = std::time::Duration::from_secs(1);
/// After a frame failed to reach the engine, how long before another keyframe is tried.
pub(super) const RESYNC_GAP: std::time::Duration = std::time::Duration::from_millis(500);

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

mod types;
pub use types::*;
mod video;
pub use video::{VideoPipeline, VideoTick};
use video::*;

#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the call was cancelled before it was placed")
    }
}

impl std::error::Error for Cancelled {}

/// Whether WhatsappBro takes part in group calls: starts them from a group's header or the Calls
/// page, rings for them, answers them, and joins call links.
///
/// On since 0.20, as an experiment: a three-person test carried audio every way and video both
/// ways, though our video froze every few seconds without video FEC in group calls. Turned off, a
/// group has no call button, a call link is not joined, and an incoming group call does not take
/// the screen: the window only says who is calling and to answer on the phone, and sends WhatsApp
/// nothing, so the phone keeps ringing. Both ways stay compiled and tested.
/// Read it through [`group_calls_enabled`], which tests can override on their own thread.
pub const GROUP_CALLS_ENABLED: bool = true;

#[cfg(test)]
thread_local! {
    /// A test's own setting of [`GROUP_CALLS_ENABLED`], for this thread only.
    static GROUP_CALLS_OVERRIDE: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether group calls are on: [`GROUP_CALLS_ENABLED`], or in a test what
/// `override_group_calls` set.
pub fn group_calls_enabled() -> bool {
    #[cfg(test)]
    if let Some(enabled) = GROUP_CALLS_OVERRIDE.with(std::cell::Cell::get) {
        return enabled;
    }
    GROUP_CALLS_ENABLED
}

/// Sets group calls on or off on this thread, whatever [`GROUP_CALLS_ENABLED`] says, until the
/// guard it returns is dropped, so the tests of either behaviour keep running with the switch in
/// either position.
#[cfg(test)]
#[must_use]
pub fn override_group_calls(enabled: bool) -> GroupCallsOverride {
    GroupCallsOverride(GROUP_CALLS_OVERRIDE.with(|cell| cell.replace(Some(enabled))))
}

/// Puts back the setting [`override_group_calls`] replaced.
#[cfg(test)]
pub struct GroupCallsOverride(Option<bool>);

#[cfg(test)]
impl Drop for GroupCallsOverride {
    fn drop(&mut self) {
        GROUP_CALLS_OVERRIDE.with(|cell| cell.set(self.0));
    }
}

/// What the window says when a call link is clicked while group calls are off: the English
/// catalog key, translated where it is shown.
pub const CALL_LINKS_OFF: &str = "WhatsappBro can't join group calls yet: open the link on your phone.";

/// What the window says when the call service refused a group call we started with 427: the
/// English catalog key, which the window translates when the worker hands it over as an error.
pub const GROUP_CALLS_NOT_ENABLED: &str = "WhatsApp hasn't turned on group calls from a computer for your account yet. Ask someone in the group to call it, and answer here.";

mod group;
pub use group::{GroupRefusal, offer_group, offer_is_group};
use group::*;


/// Counter behind [`CallUpdate::generation`].
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// A generation no call has had yet. The window takes one when the call button is pressed, so the
/// screen it draws at once and the worker's later updates are the same call.
pub fn next_generation() -> u64 {
    GENERATION.fetch_add(1, Ordering::Relaxed) + 1
}

/// A live 1:1 call: its signaling identity, its media, and the state the UI renders.
///
/// One per worker. The worker refuses to start or accept a second call while this exists, which is
/// what keeps a double click from opening two.
pub struct Call {
    generation: u64,
    call_id: String,
    chat: String,
    direction: CallDirection,
    video: bool,
    phase: CallPhase,
    started: Option<Instant>,
    outcome: Option<CallOutcome>,
    peer_audio: Option<PeerAudio>,
    /// The offer of an incoming call that has not been answered. Held because `accept` borrows it.
    incoming: Option<Box<IncomingCall>>,
    handle: Option<Arc<CallHandle>>,
    /// Whether the media plane has reported itself live. Kept apart from the phase because the
    /// relay is allocated as soon as our offer is acked, long before anyone answers: a call is
    /// Active only once the peer has answered *and* there is a media path to talk over.
    media_ready: bool,
    mic: Option<AudioInput>,
    speaker: Option<AudioOutput>,
    video_pipe: Option<VideoPipeline>,
    remote_video: bool,
    microphone: Option<String>,
    speaker_device: Option<String>,
    camera: Option<String>,
    /// The devices the user picked that the machine no longer has, newest check last.
    lost_devices: Vec<LostDevice>,
    /// Whether the call asked the camera to capture. Kept apart from whether frames are really
    /// arriving, so a camera that stopped on its own is told from one the user switched off.
    camera_wanted: bool,
    /// The peer's request to turn this voice call into a video call, which turning the camera on
    /// answers.
    peer_video_request: Option<whatsapp_rust::voip::VideoUpgradeToken>,
    /// When the call was placed or began to ring, Unix seconds: the time its
    /// entry in the chat carries.
    began: i64,
    /// When the call was made here, on the monotonic clock: how long a ring has lasted is measured
    /// from it, so a change to the computer's clock never ends or prolongs one.
    rang: std::time::Instant,
    /// The roster of a group call; `None` for a one-to-one call.
    group: Option<GroupRoster>,
    /// The task joining a call link, until it has joined: hanging up stops it.
    join_task: Option<tokio::task::AbortHandle>,
}

/// What a group call's own signaling says about who is on it.
///
/// Kept in the library's terms (its JIDs and its participant records) and translated for the window

impl Call {
    /// Places an outgoing 1:1 call. `video` offers video from the first frame, which is what makes
    /// the peer's phone ring as a video call. `generation` is the one the window drew the call
    /// under when its button was pressed.
    ///
    /// `cancel` is read once more right before anything is sent: a call hung up while its devices
    /// were still being checked fails with [`Cancelled`] and never rings the peer. Once the offer
    /// is out the library owns it, so a later hang-up goes through [`Call::hangup`] instead.
    #[allow(clippy::too_many_arguments)]
    pub async fn place(
        client: &Arc<Client>,
        generation: u64,
        chat: String,
        video: bool,
        microphone: Option<String>,
        speaker: Option<String>,
        camera: Option<String>,
        cancel: &AtomicBool,
    ) -> Result<(Self, Option<async_channel::Receiver<VideoTick>>)> {
        let peer: Jid = chat
            .parse()
            .map_err(|error| anyhow!("not a WhatsApp JID: {error}"))?;
        if let Some(missing) =
            missing_audio_device_off_thread(microphone.clone(), speaker.clone()).await
        {
            return Err(anyhow!("no {missing} is available; a call needs one"));
        }
        // Video first: a camera or encoder that will not start refuses the call before any stream
        // exists and before the peer is rung, because a video call must not silently become voice.
        let mut pipe = None;
        if video {
            match VideoPipeline::start(camera.clone(), "").await {
                Ok((pipeline, frames)) => pipe = Some((pipeline, frames)),
                Err(error) => log::warn!("[CALL] video pipeline could not start: {error}"),
            }
        }
        require_video(video, pipe.is_some())?;
        if cancel.load(Ordering::Relaxed) {
            // The camera, if one started, is released as the pipeline drops.
            return Err(Cancelled.into());
        }
        let far_end = crate::call_audio::FarEnd::new();
        let (mic, mic_rx) = AudioInput::spawn(microphone.clone(), &far_end);
        let (output, output_tx) = AudioOutput::spawn(speaker.clone(), &far_end);

        let voip = client.voip();
        let builder = voip.call(&peer).audio(mic_rx, output_tx);
        let placed = match &pipe {
            Some((pipeline, _)) => {
                builder
                    .video(pipeline.source(), pipeline.sink())
                    .start()
                    .await
            }
            None => builder.start().await,
        };
        let handle = match placed {
            Ok(handle) => Arc::new(handle),
            Err(error) => return Err(anyhow!("WhatsApp refused the call: {error}")),
        };
        // The destination is deliberately not logged: a call's chat id is the peer's phone
        // number, and this log ships.
        log::info!(
            "[CALL] outgoing created call_id={} video={}",
            handle.call_id(),
            pipe.is_some()
        );

        let (video_pipe, frames) = match pipe {
            Some((pipeline, frames)) => (Some(pipeline), Some(frames)),
            None => (None, None),
        };
        Ok((
            Self {
                generation,
                call_id: handle.call_id().to_owned(),
                chat,
                direction: CallDirection::Outgoing,
                video: video_pipe.is_some(),
                phase: CallPhase::Dialing,
                started: None,
                outcome: None,
                peer_audio: None,
                incoming: None,
                handle: Some(handle),
                media_ready: false,
                mic: Some(mic),
                speaker: Some(output),
                camera_wanted: video_pipe
                    .as_ref()
                    .is_some_and(VideoPipeline::camera_running),
                peer_video_request: None,
                began: crate::util::now(),
                rang: std::time::Instant::now(),
                video_pipe,
                remote_video: false,
                microphone,
                speaker_device: speaker,
                camera,
                lost_devices: Vec::new(),
                group: None,
                join_task: None,
            },
            frames,
        ))
    }

    /// Records an incoming offer so the UI can ask the user. No media exists until they answer,
    /// and answering opens the system's default devices unless others are picked meanwhile.
    pub fn ringing(chat: String, incoming: Box<IncomingCall>, video: bool) -> Self {
        let call_id = incoming.action.call_id().to_owned();
        let group = GroupRoster::of_offer(&incoming);
        log::info!(
            "[CALL] incoming offer call_id={call_id} video={video} group={} participants={}",
            group.is_some(),
            group.as_ref().map_or(0, |roster| roster.participants.len())
        );
        Self {
            generation: next_generation(),
            call_id,
            chat,
            direction: CallDirection::Incoming,
            video,
            phase: CallPhase::Incoming,
            started: None,
            outcome: None,
            peer_audio: None,
            incoming: Some(incoming),
            handle: None,
            media_ready: false,
            mic: None,
            speaker: None,
            video_pipe: None,
            remote_video: false,
            microphone: None,
            speaker_device: None,
            camera: None,
            lost_devices: Vec::new(),
            camera_wanted: false,
            peer_video_request: None,
            began: crate::util::now(),
            rang: std::time::Instant::now(),
            group,
            join_task: None,
        }
    }

    /// Joins a call link: opens the devices as placing a call does, then hands the join to a task
    /// of its own, since the call service may keep us in its waiting room for as long as it likes
    /// and the worker must not wait with it. The task's answer arrives on `done`, and
    /// [`Call::link_joined`] applies it. Until then the call reads as connecting.
    #[allow(clippy::too_many_arguments)]
    pub async fn join_link(
        client: &Arc<Client>,
        generation: u64,
        token: String,
        video: bool,
        camera: Option<String>,
        cancel: &AtomicBool,
        done: async_channel::Sender<std::result::Result<CallHandle, String>>,
    ) -> Result<(Self, Option<async_channel::Receiver<VideoTick>>)> {
        if let Some(missing) = missing_audio_device_off_thread(None, None).await {
            return Err(anyhow!("no {missing} is available; a call needs one"));
        }
        let mut pipe = None;
        if video {
            match VideoPipeline::start(camera.clone(), "").await {
                Ok((pipeline, frames)) => pipe = Some((pipeline, frames)),
                Err(error) => log::warn!("[CALL] video pipeline could not start: {error}"),
            }
        }
        // A video link's call takes only a video call's media, so one with no video path cannot
        // join it at all.
        require_video(video, pipe.is_some())?;
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        let far_end = crate::call_audio::FarEnd::new();
        let (mic, mic_rx) = AudioInput::spawn(None, &far_end);
        let (output, output_tx) = AudioOutput::spawn(None, &far_end);
        let endpoints = pipe
            .as_ref()
            .map(|(pipeline, _)| (pipeline.source(), pipeline.sink()));
        let client = Arc::clone(client);
        let task = tokio::spawn(async move {
            let media = if video {
                whatsapp_rust::types::group_call::CallLinkMedia::Video
            } else {
                whatsapp_rust::types::group_call::CallLinkMedia::Audio
            };
            let voip = client.voip();
            let builder = voip.call_link(&token, media).audio(mic_rx, output_tx);
            let joined = match endpoints {
                Some((source, sink)) => builder.video(source, sink).start().await,
                None => builder.start().await,
            };
            let _ = done.send(joined.map_err(|error| error.to_string())).await;
        });
        log::info!("[CALL] joining a call link video={video}");
        let (video_pipe, frames) = match pipe {
            Some((pipeline, frames)) => (Some(pipeline), Some(frames)),
            None => (None, None),
        };
        Ok((
            Self {
                generation,
                call_id: String::new(),
                chat: String::new(),
                direction: CallDirection::Outgoing,
                video: video_pipe.is_some(),
                phase: CallPhase::Connecting,
                started: None,
                outcome: None,
                peer_audio: None,
                incoming: None,
                handle: None,
                media_ready: false,
                mic: Some(mic),
                speaker: Some(output),
                camera_wanted: video_pipe
                    .as_ref()
                    .is_some_and(VideoPipeline::camera_running),
                peer_video_request: None,
                began: crate::util::now(),
                rang: std::time::Instant::now(),
                video_pipe,
                remote_video: false,
                microphone: None,
                speaker_device: None,
                camera,
                lost_devices: Vec::new(),
                group: Some(GroupRoster {
                    link: true,
                    ..GroupRoster::default()
                }),
                join_task: Some(task.abort_handle()),
            },
            frames,
        ))
    }

    /// Starts a call in a group, as WhatsApp's own clients do when the group's call button is
    /// pressed: bound to the group, ringing its current members (`group_call_by_id`). `video`
    /// starts it as a video call. The devices open as placing a 1:1 call does, then the offer goes
    /// out on a task of its own, since the library waits for the call service's answer and the
    /// relay before it hands the call back. That answer arrives on `done`, and
    /// [`Call::group_started`] applies it. Until then the call reads as calling.
    #[allow(clippy::too_many_arguments)]
    pub async fn place_group(
        client: &Arc<Client>,
        generation: u64,
        chat: String,
        video: bool,
        camera: Option<String>,
        cancel: &AtomicBool,
        done: async_channel::Sender<std::result::Result<CallHandle, GroupRefusal>>,
    ) -> Result<(Self, Option<async_channel::Receiver<VideoTick>>)> {
        let group: Jid = chat
            .parse()
            .map_err(|error| anyhow!("not a WhatsApp JID: {error}"))?;
        if let Some(missing) = missing_audio_device_off_thread(None, None).await {
            return Err(anyhow!("no {missing} is available; a call needs one"));
        }
        let mut pipe = None;
        if video {
            match VideoPipeline::start(camera.clone(), "").await {
                Ok((pipeline, frames)) => pipe = Some((pipeline, frames)),
                Err(error) => log::warn!("[CALL] video pipeline could not start: {error}"),
            }
        }
        require_video(video, pipe.is_some())?;
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        let far_end = crate::call_audio::FarEnd::new();
        let (mic, mic_rx) = AudioInput::spawn(None, &far_end);
        let (output, output_tx) = AudioOutput::spawn(None, &far_end);
        let endpoints = pipe
            .as_ref()
            .map(|(pipeline, _)| (pipeline.source(), pipeline.sink()));
        let own = [client.lid(), client.pn()]
            .into_iter()
            .flatten()
            .map(|jid| jid.to_non_ad())
            .collect();
        let client = Arc::clone(client);
        let task = tokio::spawn(async move {
            // Whether WhatsApp lets this account start group calls from a linked device. The
            // button is offered either way: the call service has the last word.
            let gate = client
                .ab_prop_enabled(whatsapp_rust::wacore::iq::abprops::web::ENABLE_WEB_GROUP_CALLING)
                .await;
            log::info!(
                "[CALL] starting a group call video={video} group calling enabled={}",
                gate.map_or("unknown".to_owned(), |gate| gate.to_string())
            );
            let voip = client.voip();
            let builder = voip.group_call_by_id(&group).audio(mic_rx, output_tx);
            let started = match endpoints {
                Some((source, sink)) => builder.video(source, sink).start().await,
                None => builder.start().await,
            };
            let started = started.map_err(|error| {
                let refusal = GroupRefusal::of(&error, gate);
                log::warn!(
                    "[CALL] WhatsApp refused the group call: {} not_enabled={} (whatsapp-rust does not report the call service's error code)",
                    refusal.detail,
                    refusal.not_enabled
                );
                refusal
            });
            let _ = done.send(started).await;
        });
        let (video_pipe, frames) = match pipe {
            Some((pipeline, frames)) => (Some(pipeline), Some(frames)),
            None => (None, None),
        };
        Ok((
            Self {
                generation,
                call_id: String::new(),
                chat,
                direction: CallDirection::Outgoing,
                video: video_pipe.is_some(),
                phase: CallPhase::Dialing,
                started: None,
                outcome: None,
                peer_audio: None,
                incoming: None,
                handle: None,
                media_ready: false,
                mic: Some(mic),
                speaker: Some(output),
                camera_wanted: video_pipe
                    .as_ref()
                    .is_some_and(VideoPipeline::camera_running),
                peer_video_request: None,
                began: crate::util::now(),
                rang: std::time::Instant::now(),
                video_pipe,
                remote_video: false,
                microphone: None,
                speaker_device: None,
                camera,
                lost_devices: Vec::new(),
                group: Some(GroupRoster {
                    own,
                    ..GroupRoster::default()
                }),
                join_task: Some(task.abort_handle()),
            },
            frames,
        ))
    }

    /// Applies the call service's answer to a group call we started: the call is out, with the
    /// roster it rang, or it was refused.
    pub fn group_started(
        &mut self,
        started: std::result::Result<CallHandle, GroupRefusal>,
    ) -> Option<CallUpdate> {
        self.join_task = None;
        if !self.phase.is_live() {
            return None;
        }
        match started {
            Ok(handle) => {
                self.call_id = handle.call_id().to_owned();
                if let Some(state) = handle.group_state()
                    && let Some(update) = state.snapshot()
                    && let Some(roster) = self.group.as_mut()
                {
                    roster.apply(update);
                }
                self.handle = Some(Arc::new(handle));
                log::info!(
                    "[CALL] group call started call_id={} listed={}",
                    self.call_id,
                    self.group
                        .as_ref()
                        .map_or(0, |roster| roster.participants.len())
                );
                self.someone_answered().or_else(|| Some(self.update()))
            }
            Err(refusal) => self.fail(format!("the group call was refused: {}", refusal.detail)),
        }
    }

    /// Moves a group call we started on once anyone but us is on it: their joining is the answer,
    /// as the peer's `<accept>` is on a 1:1 call.
    fn someone_answered(&mut self) -> Option<CallUpdate> {
        let roster = self.group.as_ref()?;
        if self.direction != CallDirection::Outgoing
            || roster.link
            || !matches!(self.phase, CallPhase::Dialing | CallPhase::Ringing)
            || !roster.others_joined()
        {
            return None;
        }
        log::info!(
            "[CALL] someone joined the group call call_id={}",
            self.call_id
        );
        self.phase = CallPhase::Connecting;
        self.became_active().or_else(|| Some(self.update()))
    }

    /// Applies the answer of a call link's join: the call is in and its media coming up, or it
    /// could not get in.
    pub fn link_joined(
        &mut self,
        joined: std::result::Result<CallHandle, String>,
    ) -> Option<CallUpdate> {
        self.join_task = None;
        if !self.phase.is_live() {
            return None;
        }
        match joined {
            Ok(handle) => {
                self.call_id = handle.call_id().to_owned();
                // The roster the call service admitted us with, until its next update.
                if let Some(state) = handle.group_state()
                    && let Some(update) = state.snapshot()
                    && let Some(roster) = self.group.as_mut()
                {
                    roster.apply(update);
                }
                self.handle = Some(Arc::new(handle));
                log::info!("[CALL] joined a call link call_id={}", self.call_id);
                self.phase = CallPhase::Accepted;
                self.became_active().or_else(|| Some(self.update()))
            }
            Err(error) => self.fail(format!("the call link could not be joined: {error}")),
        }
    }

    /// A call for a test: a snapshot with no signaling and no engine behind it, so a test can put
    /// one on the worker and check what privacy recovery does with its update.
    #[cfg(test)]
    pub(crate) fn test_snapshot(chat: &str) -> Self {
        Self {
            generation: next_generation(),
            call_id: "test-call".to_owned(),
            chat: chat.to_owned(),
            direction: CallDirection::Incoming,
            video: false,
            phase: CallPhase::Incoming,
            started: None,
            outcome: None,
            peer_audio: None,
            incoming: None,
            handle: None,
            media_ready: false,
            mic: None,
            speaker: None,
            video_pipe: None,
            remote_video: false,
            microphone: None,
            speaker_device: None,
            camera: None,
            lost_devices: Vec::new(),
            camera_wanted: false,
            peer_video_request: None,
            began: crate::util::now(),
            rang: std::time::Instant::now(),
            group: None,
            join_task: None,
        }
    }

    /// An incoming call this side has already picked up, for a test: the offer is spent, the way
    /// [`Call::answer`] leaves it.
    #[cfg(test)]
    pub(crate) fn test_answered(chat: &str) -> Self {
        Self {
            phase: CallPhase::Accepted,
            ..Self::test_snapshot(chat)
        }
    }

    /// Whether there is an offer to answer: an incoming call nobody has picked up yet. Answering
    /// hands the offer to the library, so a call already answered has none.
    pub fn answerable(&self) -> bool {
        self.incoming.is_some()
    }

    /// The WhatsApp call id, which is how signaling for this call is told from any other's.
    pub fn call_id(&self) -> &str {
        &self.call_id
    }

    /// The chat this call belongs to.
    pub fn chat(&self) -> &str {
        &self.chat
    }

    pub fn phase(&self) -> CallPhase {
        self.phase
    }

    pub fn is_video(&self) -> bool {
        self.video
    }

    /// The live handle, once the call has one.
    pub fn handle(&self) -> Option<Arc<CallHandle>> {
        self.handle.clone()
    }

    /// The snapshot the UI renders.
    pub fn update(&self) -> CallUpdate {
        CallUpdate {
            generation: self.generation,
            chat: self.chat.clone(),
            direction: self.direction,
            video: self.video,
            phase: self.phase,
            started: self.started,
            muted: self.handle.as_ref().is_some_and(|handle| handle.is_muted()),
            camera_on: self
                .video_pipe
                .as_ref()
                .is_some_and(VideoPipeline::camera_running),
            remote_video: self.remote_video,
            video_requested: self.peer_video_request.is_some(),
            outcome: self.outcome,
            peer_audio: self.peer_audio,
            lost_devices: self.lost_devices.clone(),
            microphone: self.microphone.clone(),
            speaker: self.speaker_device.clone(),
            camera: self.camera.clone(),
            group: self.group.as_ref().map(GroupRoster::view),
        }
    }

    /// Whether this is a group call: one rung with a group's roster, which more than one other
    /// person can join.
    pub fn is_group(&self) -> bool {
        self.group.is_some()
    }

    /// When the call was placed or began to ring, Unix seconds.
    pub fn began(&self) -> i64 {
        self.began
    }

    /// Whether the call carried video at any point.
    pub fn carried_video(&self) -> bool {
        self.video
    }

    /// Everyone the call service reported as on a group call, over every roster it sent, each
    /// person once and under the id their tile is drawn under: one who joined and left before the
    /// end still counts as having been on the call, and one the service only asked to it does not.
    /// `None` for a one-to-one call. Our own entry is among them when the service lists it, which
    /// it does on a call we started; the caller knows which id is ours and leaves it out.
    pub fn group_people(&self) -> Option<Vec<String>> {
        self.group.as_ref().map(|roster| {
            roster
                .seen
                .iter()
                .map(participant_id)
                .collect::<Vec<String>>()
        })
    }

    /// The id that tells one call from the next, for a caller that keeps the last snapshot.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Says which picked devices are not the ones in use, for the call screen to word.
    pub fn set_lost_devices(&mut self, lost: Vec<LostDevice>) {
        self.lost_devices = lost;
    }

    /// Picks up streams that had to reopen on the system default, and forgets the selections they
    /// were bound to. A Bluetooth headset that switches off mid-call can reach here before device
    /// discovery notices it is gone; either way the call says what moved.
    pub fn take_stream_fallbacks(&mut self) -> Vec<(DeviceKind, String)> {
        let mut lost = Vec::new();
        if self
            .mic
            .as_ref()
            .is_some_and(|mic| mic.fell_back.try_recv().is_ok())
            && let Some(device) = self.microphone.take()
        {
            lost.push((DeviceKind::Microphone, device));
        }
        if self
            .speaker
            .as_ref()
            .is_some_and(|speaker| speaker.fell_back.try_recv().is_ok())
            && let Some(device) = self.speaker_device.take()
        {
            lost.push((DeviceKind::Speaker, device));
        }
        lost
    }

    /// Rebinds anything the machine no longer has: a headset switched off, a camera unplugged.
    ///
    /// Returns what had to change, so the caller can say it. Nothing is reported against an empty
    /// list, which is a discovery tool that could not run rather than an empty machine. The call
    /// itself is never ended here: a lost camera leaves the rest of the call alone, and a lost
    /// microphone or speaker moves to the system default.
    pub async fn verify_devices(&mut self, list: &DeviceList) -> Vec<(DeviceKind, String)> {
        let mut lost = Vec::new();
        if !self.phase.is_live() {
            return lost;
        }
        if let Some(device) = self.microphone.clone()
            && !list.microphones.is_empty()
            && !list.microphones.iter().any(|known| known.id == device)
        {
            self.set_microphone(None);
            lost.push((DeviceKind::Microphone, device));
        }
        if let Some(device) = self.speaker_device.clone()
            && !list.speakers.is_empty()
            && !list.speakers.iter().any(|known| known.id == device)
        {
            self.set_speaker(None);
            lost.push((DeviceKind::Speaker, device));
        }
        if let Some(device) = self.camera.clone()
            && !list.cameras.is_empty()
            && !list.cameras.iter().any(|known| known.id == device)
        {
            self.camera = None;
            lost.push((DeviceKind::Camera, device));
            if self
                .video_pipe
                .as_ref()
                .is_some_and(VideoPipeline::camera_running)
            {
                // The peer is being sent a stream with no source behind it: stop it properly
                // rather than leaving the last frame frozen on their screen.
                if let Err(error) = self.set_camera(false).await {
                    log::warn!("[CALL] the peer was not told the camera is gone: {error}");
                }
            } else {
                self.camera_wanted = false;
            }
        }
        lost
    }

    /// Whether the camera stopped on its own: the call still wants it, and no frames are coming.
    ///
    /// The peer has a video stream open at this point, so a stalled camera is stopped the same way
    /// a switched-off one is instead of being left frozen.
    pub fn camera_stalled(&self) -> bool {
        self.camera_wanted
            && self.handle.is_some()
            && self
                .video_pipe
                .as_ref()
                .is_some_and(|pipe| !pipe.camera_running())
    }

    /// The devices picked so far: what a call that has not started media yet should bind to, so a
    /// microphone chosen while the phone was ringing is the one the call actually uses.
    pub fn selections(&self) -> (Option<String>, Option<String>, Option<String>) {
        (
            self.microphone.clone(),
            self.speaker_device.clone(),
            self.camera.clone(),
        )
    }

    /// Answers a ringing call: sends the real `<accept>`, brings up media, and returns the frame
    /// channel for the UI.
    pub async fn answer(
        &mut self,
        client: &Arc<Client>,
        microphone: Option<String>,
        speaker: Option<String>,
        camera: Option<String>,
    ) -> Result<Option<async_channel::Receiver<VideoTick>>> {
        let Some(incoming) = self.incoming.clone() else {
            return Err(anyhow!("nothing is ringing"));
        };
        // Answering opens the same streams a call places, so the same checks apply: an answered call
        // without a microphone would be worse than a refused one.
        if let Some(missing) =
            missing_audio_device_off_thread(microphone.clone(), speaker.clone()).await
        {
            return Err(anyhow!("no {missing} is available; a call needs one"));
        }
        // The same rule as placing a call: a video offer that cannot start video is not accepted as
        // something else behind the user's back. Nothing has been sent yet, so the call stays
        // ringing and the user can still decline it.
        let mut pipe = None;
        if self.video {
            match VideoPipeline::start(camera.clone(), &self.call_id).await {
                Ok((pipeline, frames)) => pipe = Some((pipeline, frames)),
                Err(error) => log::warn!("[CALL] video pipeline could not start: {error}"),
            }
        }
        require_video(self.video, pipe.is_some())?;
        let far_end = crate::call_audio::FarEnd::new();
        let (mic, mic_rx) = AudioInput::spawn(microphone.clone(), &far_end);
        let (output, output_tx) = AudioOutput::spawn(speaker.clone(), &far_end);

        let voip = client.voip();
        // From here the library owns the answer: if it fails, its own guard ends the call with the
        // peer, so there is no offer left for [`Call::abandon`] to refuse.
        self.incoming = None;
        let builder = voip.accept(&incoming).audio(mic_rx, output_tx);
        let accepted = match &pipe {
            Some((pipeline, _)) => {
                builder
                    .video(pipeline.source(), pipeline.sink())
                    .start()
                    .await
            }
            None => builder.start().await,
        };
        let handle = match accepted {
            Ok(handle) => Arc::new(handle),
            Err(error) => return Err(anyhow!("WhatsApp refused the answer: {error}")),
        };
        log::info!("[CALL] accepted call_id={}", handle.call_id());
        self.call_id = handle.call_id().to_owned();
        self.handle = Some(handle);
        self.mic = Some(mic);
        self.speaker = Some(output);
        self.microphone = microphone;
        self.speaker_device = speaker;
        self.camera = camera;
        self.video &= pipe.is_some();
        self.camera_wanted = pipe
            .as_ref()
            .is_some_and(|(pipeline, _)| pipeline.camera_running());
        // The user picked the phone up. The media plane is still coming up, so this is `Accepted`
        // rather than `Connecting`, which is what the peer's own `<accept>` means on an outgoing
        // call: neither phase claims the call is live yet.
        self.phase = CallPhase::Accepted;
        log::info!("[CALL] accepted locally call_id={}", self.call_id);
        self.became_active();
        let frames = match pipe {
            Some((pipeline, frames)) => {
                self.video_pipe = Some(pipeline);
                Some(frames)
            }
            None => None,
        };
        Ok(frames)
    }

    /// Ends a call this side could not answer: the offer is refused when it is still ours to
    /// refuse, so the caller is not left ringing, and the call reads as one that never came up.
    pub async fn abandon(&mut self, client: &Arc<Client>) -> CallUpdate {
        if let Some(incoming) = self.incoming.take()
            && let Err(error) = client.voip().reject(&incoming).await
        {
            log::warn!("[CALL] the offer could not be refused: {error}");
        }
        self.cleanup();
        self.phase = CallPhase::Failed;
        self.outcome = Some(CallOutcome::Failed);
        self.update()
    }

    /// Declines a ringing call with the real `<reject>`.
    pub async fn decline(&mut self, client: &Arc<Client>) -> Result<()> {
        let Some(incoming) = self.incoming.clone() else {
            return Err(anyhow!("nothing is ringing"));
        };
        log::info!("[CALL] rejecting call_id={}", self.call_id);
        client
            .voip()
            .reject(&incoming)
            .await
            .map_err(|error| anyhow!("WhatsApp refused the rejection: {error}"))?;
        self.incoming = None;
        self.phase = CallPhase::Ended;
        self.outcome = Some(CallOutcome::Declined);
        Ok(())
    }

    /// Ends the call: the real `<terminate>` (or `<reject>` while ringing), then every local
    /// resource released. Safe to call once the call is already over.
    pub async fn hangup(&mut self, client: Option<&Arc<Client>>) -> CallUpdate {
        if let Some(handle) = self.handle.clone() {
            log::info!("[CALL] ending call_id={}", handle.call_id());
            let outcome = handle.terminate().await;
            log::info!(
                "[CALL] terminate outcome {outcome:?} peer_notified={}",
                outcome.peer_notified()
            );
        } else if let Some((client, incoming)) = client.zip(self.incoming.clone()) {
            log::info!("[CALL] declining ringing call_id={}", self.call_id);
            let _ = client.voip().reject(&incoming).await;
        }
        // Only a call that was really up counts as answered. `is_connected` also covers the window
        // between the peer's answer and the media plane coming up, and a hangup in that window would
        // be recorded as an answered call of zero seconds even though the length only starts once
        // the call is Active.
        let connected = self.started.is_some();
        let was_live = self.phase.is_live();
        self.cleanup();
        if was_live {
            self.phase = CallPhase::Ended;
            // We ended it, so this is not the peer's answer to record. What it was before the
            // hangup is: a call that was up was answered, one still ringing never was.
            self.outcome = Some(if connected {
                CallOutcome::Answered
            } else if self.direction == CallDirection::Incoming {
                CallOutcome::Missed
            } else {
                CallOutcome::NoAnswer
            });
        }
        self.update()
    }

    /// Releases every local resource. Safe to call twice.
    pub fn cleanup(&mut self) {
        if let Some(task) = self.join_task.take() {
            // A call link still being joined is let go: the library's own guard ends what it
            // had begun with the call service.
            task.abort();
        }
        if let Some(mut pipe) = self.video_pipe.take() {
            pipe.shutdown();
        }
        if let Some(mut mic) = self.mic.take() {
            mic.stop();
        }
        if let Some(mut speaker) = self.speaker.take() {
            speaker.stop();
        }
        self.handle = None;
        self.incoming = None;
        log::info!("[CALL] cleanup complete call_id={}", self.call_id);
    }

    /// Applies one signaling stanza, when it belongs to this call.
    pub fn signaling(&mut self, action: &CallAction) -> Option<CallUpdate> {
        if action.call_id() != self.call_id {
            return None;
        }
        // A call that is already over keeps the answer it recorded. A peer that rejects and then
        // sends the terminate that follows it would otherwise have the rejection read as a call
        // nobody answered, and the log would name the wrong reason for a call that really did end.
        if matches!(self.phase, CallPhase::Ended | CallPhase::Failed) {
            log::debug!(
                "[CALL] a stanza arrived for a call that is already over call_id={} phase={:?}",
                self.call_id,
                self.phase
            );
            return None;
        }
        if let Some(roster) = self.group.as_mut() {
            match action {
                // A newer roster: someone joined, left, or was asked in.
                CallAction::GroupUpdate { update } => {
                    if !roster.apply(update) {
                        return None;
                    }
                    return self.someone_answered().or_else(|| Some(self.update()));
                }
                // One invited member's answer speaks for that member alone; the call goes on for
                // everyone else, and the roster says who is on it. The library leaves the call
                // registered for the same reason.
                CallAction::Reject { .. }
                | CallAction::PreAccept { .. }
                | CallAction::Accept { .. } => {
                    return None;
                }
                _ => {}
            }
        }
        match action {
            CallAction::PreAccept { .. } => {
                if self.phase == CallPhase::Dialing {
                    log::info!("[CALL] remote ringing call_id={}", self.call_id);
                    self.phase = CallPhase::Ringing;
                    return Some(self.update());
                }
                None
            }
            CallAction::Accept { .. } => {
                if matches!(self.phase, CallPhase::Dialing | CallPhase::Ringing) {
                    log::info!("[CALL] remote accepted call_id={}", self.call_id);
                    self.phase = CallPhase::Connecting;
                    // A relay that was allocated while the peer's phone was ringing is a live media
                    // path waiting for them: the answer is what makes the call active, not the
                    // allocate, so both halves are checked here and in `media`.
                    return self.became_active().or_else(|| Some(self.update()));
                }
                None
            }
            CallAction::Reject { reason, .. } => {
                log::info!(
                    "[CALL] remote rejected call_id={} reason={reason:?}",
                    self.call_id
                );
                self.phase = CallPhase::Failed;
                self.outcome = Some(rejection_outcome(reason.as_deref()));
                self.cleanup();
                Some(self.update())
            }
            CallAction::Terminate { reason, .. } => {
                log::info!(
                    "[CALL] peer terminated call_id={} reason={reason:?}",
                    self.call_id
                );
                // Only a call that really reached Active was answered. `is_connected` also covers
                // the window between the peer's answer and the media plane coming up, and a
                // terminate there would be recorded as an answered call of zero seconds.
                let connected = self.started.is_some();
                self.phase = if connected {
                    CallPhase::Ended
                } else {
                    CallPhase::Failed
                };
                self.outcome = Some(termination_outcome(reason.as_deref(), connected));
                self.cleanup();
                Some(self.update())
            }
            _ => None,
        }
    }

    /// Applies one media-plane event.
    pub fn media(&mut self, event: &CallEvent) -> Option<CallUpdate> {
        match event {
            // The committed roster of a group call: who joined, who left.
            CallEvent::GroupUpdated(update) => {
                let changed = self.group.as_mut()?.apply(update);
                if changed {
                    log::info!(
                        "[CALL] group roster call_id={} transaction={} joined={} listed={}",
                        self.call_id,
                        update.transaction_id,
                        update
                            .participants
                            .iter()
                            .filter(|person| person.is_connected())
                            .count(),
                        update.participants.len()
                    );
                }
                if !changed {
                    return None;
                }
                self.someone_answered().or_else(|| Some(self.update()))
            }
            CallEvent::RelayAllocated => {
                self.media_ready = true;
                self.became_active()
            }
            CallEvent::RelayAllocateFailed(code) => {
                self.fail(format!("The relay refused the call ({code})"))
            }
            CallEvent::RelayAllocateTimedOut => self.fail("The relay did not answer".to_owned()),
            CallEvent::RelayReconnectTimedOut => {
                self.fail("The relay connection dropped".to_owned())
            }
            CallEvent::MediaSetupFailed(reason) => self.fail(reason.clone()),
            CallEvent::Closed(reason) => {
                log::info!(
                    "[CALL] media closed call_id={} reason={reason:?}",
                    self.call_id
                );
                self.ended_by(CallOutcome::ConnectionLost)
            }
            // The audio-health alarms, which are the only place a call that is connected but
            // carrying no audio says so. Each fires on its own schedule and repeats while the
            // condition holds, so only a change is published: the counters in the log are the
            // diagnosis, the screen only has room for the reason.
            CallEvent::AudioSilent {
                dominant_reason,
                rtp_received,
                frames_produced,
                silent_for_ms,
            } => {
                log::warn!(
                    "[CALL] the peer's audio is not becoming sound: reason={dominant_reason:?} silent_ms={silent_for_ms} rtp_received={rtp_received} frames_produced={frames_produced}"
                );
                let reason = silence_reason(*dominant_reason);
                if self.peer_audio == Some(PeerAudio::Silent(reason)) {
                    return None;
                }
                self.peer_audio = Some(PeerAudio::Silent(reason));
                Some(self.update())
            }
            CallEvent::AudioReceptionStalled { silent_for_ms } => {
                log::warn!("[CALL] no audio is arriving from the peer: silent_ms={silent_for_ms}");
                if self.peer_audio == Some(PeerAudio::Stalled) {
                    return None;
                }
                self.peer_audio = Some(PeerAudio::Stalled);
                Some(self.update())
            }
            CallEvent::AudioCodecSwitched {
                from,
                to,
                source,
                packets_observed,
            } => {
                log::info!(
                    "[CALL] audio codec switched {from:?} -> {to:?} source={source:?} packets={packets_observed}"
                );
                // The decode path moved, so whatever silence was reported is over.
                if self.peer_audio.take().is_some() {
                    return Some(self.update());
                }
                None
            }
            CallEvent::AudioFormatMismatch {
                expected_rate,
                received_rates,
            } => {
                log::warn!(
                    "[CALL] the peer offered audio rates {received_rates:?} against ours of {expected_rate}"
                );
                None
            }
            CallEvent::AudioCodecSourceIsFixed {
                sending,
                peer_expects,
                source,
            } => {
                log::warn!(
                    "[CALL] this call sends {sending:?} while the peer expects {peer_expects:?} source={source:?}"
                );
                None
            }
            // The peer's own video state, which is the only thing that says their picture stopped.
            // Without this the flag only ever went true, so a peer who turned their camera off was
            // still reported as sending video and the decoder's last frame stayed on screen as if
            // it were live.
            // Outbound video cannot go on the wire until a keyframe does.
            CallEvent::VideoKeyframeNeeded => {
                if let Some(pipe) = &self.video_pipe {
                    pipe.force_keyframe();
                }
                None
            }
            CallEvent::PeerVideoStateChanged {
                source,
                state,
                upgrade_token,
                ..
            } => {
                if let Some(roster) = self.group.as_mut() {
                    // One member's camera: their tile goes back to their picture when it stops.
                    // A group's call never turns into a video call, so a request is not asked.
                    if state.is_inactive_for_call_mode() && roster.video_stopped(source) {
                        return Some(self.update());
                    }
                    return None;
                }
                if state.is_upgrade_request() && !self.video {
                    // The peer turned their camera on in a voice call: the screen asks, and the
                    // camera button answers. A request resolved by signaling has no token.
                    let Some(token) = upgrade_token else {
                        return None;
                    };
                    log::info!("[CALL] the peer asked for video call_id={}", self.call_id);
                    self.peer_video_request = Some(*token);
                    return Some(self.update());
                }
                if state.is_inactive_for_call_mode() {
                    let withdrawn = self.peer_video_request.take().is_some();
                    if self.remote_video_stopped() || withdrawn {
                        return Some(self.update());
                    }
                }
                None
            }
            // The peer's reports on what it received, which is what the camera's rate follows.
            CallEvent::RtcpReceived {
                reports_audio,
                reports_video,
                report_blocks,
                feedback,
                ..
            } => {
                let pipe = self.video_pipe.as_mut()?;
                for item in feedback {
                    pipe.feedback.note(item.packet_type, item.fmt, &item.fci);
                    // A PLI or a FIR: a picture the peer could not rebuild.
                    if item.packet_type == 206 && matches!(item.fmt, 1 | 4) {
                        pipe.rate.on_picture_lost(Instant::now());
                    }
                }
                // The peer's native video report covers our video stream alone.
                if *reports_video
                    && !*reports_audio
                    && let Some(block) = report_blocks.first()
                    && !block.profile_extension.is_empty()
                {
                    pipe.report_extension.clone_from(&block.profile_extension);
                }
                if *reports_video
                    && !*reports_audio
                    && let Some(block) = report_blocks.first()
                {
                    pipe.peer_jitter = Some(block.jitter);
                }
                // Every block answering one of our sender reports measures the same path, audio's
                // as well as video's; the shortest is the one least held up on the way.
                let now = crate::video_rate::ntp_middle(std::time::SystemTime::now());
                let round_trip = report_blocks
                    .iter()
                    .filter_map(|block| {
                        crate::video_rate::round_trip(
                            block.last_sender_report,
                            block.delay_since_last_sender_report,
                            now,
                        )
                    })
                    .min();
                if let Some(round_trip) = round_trip
                    && let Some(change) = pipe.rate.on_round_trip(round_trip, Instant::now())
                {
                    log_rate_change(&self.call_id, change);
                }
                let blocks: Vec<(u32, u8)> = report_blocks
                    .iter()
                    .map(|block| (block.ssrc, block.fraction_lost))
                    .collect();
                let estimates: Vec<u32> = feedback
                    .iter()
                    .filter(|item| item.packet_type == RTCP_PAYLOAD_SPECIFIC && item.fmt == 15)
                    .filter_map(|item| crate::video_rate::remb_bitrate(&item.fci))
                    .collect();
                if let Some(change) =
                    pipe.on_rtcp(*reports_audio, *reports_video, &blocks, &estimates)
                {
                    log_rate_change(&self.call_id, change);
                }
                // After the estimates, so that a path falling short is capped at what it carries
                // even when the same packet's REMB says more.
                if *reports_video
                    && !*reports_audio
                    && let Some(block) = report_blocks.first()
                    && let Some(receiving) =
                        crate::video_rate::peer_receiving(&block.profile_extension)
                    && let Some(change) = pipe.on_peer_receiving(receiving)
                {
                    log_rate_change(&self.call_id, change);
                }
                None
            }
            // The relay connection could not take all the video queued for it.
            CallEvent::OutboundMediaDropped {
                video_access_units, ..
            } if *video_access_units > 0 => {
                if let Some(change) = self.video_pipe.as_mut()?.on_send_drops() {
                    log_rate_change(&self.call_id, change);
                }
                None
            }
            _ => None,
        }
    }

    /// Frames the camera thread could not hand to the engine since the last check count as the
    /// path carrying less than is sent, like the relay connection's own drops. Called from the call
    /// heartbeat.
    ///
    /// Only once the call is up: while the peer's phone rings nothing drains the queue yet, and
    /// what overflows then says nothing about the path.
    pub fn check_video_queue(&mut self) {
        let active = self.phase == CallPhase::Active;
        let Some(pipe) = self.video_pipe.as_mut() else {
            return;
        };
        if pipe.rate_share.take_queue_drops() > 0
            && active
            && let Some(change) = pipe.on_capture_drops()
        {
            log_rate_change(&self.call_id, change);
        }
    }

    /// Takes the share of our video's wire the engine's FEC used since the last heartbeat out of
    /// the encoder's target, so video and FEC together stay at the rate the rate control chose.
    /// Called from the call heartbeat.
    pub fn budget_video_fec(&mut self) {
        let Some(handle) = self.handle.as_ref() else {
            return;
        };
        let fec_bytes = handle.media_stats().video_fec_bytes_sent;
        if let Some(pipe) = self.video_pipe.as_mut() {
            pipe.on_fec_sent(fec_bytes);
        }
    }

    /// Reads the engine's media counters into the log, so a call that is up but not carrying audio
    /// can be diagnosed from a bug report rather than guessed at. Called from the call heartbeat.
    pub fn log_media_stats(&self) {
        self.log_media_stats_at("heartbeat");
    }

    /// The same counters, tagged with what the call was doing when they were read.
    ///
    /// The tag is the whole point of the extra call sites: a heartbeat lands at some arbitrary
    /// point in a call, while these are read around the transitions that are suspected of changing
    /// it, so two lines a second apart are a before and an after rather than two samples of a
    /// steady state.
    pub fn log_media_stats_at(&self, marker: &str) {
        let Some(handle) = self.handle.as_ref() else {
            self.log_audio_path(marker);
            return;
        };
        // Every counter the engine keeps, by its own name. A list written out here missed one
        // (forwarding_envelope_rejected) and would miss each counter a newer engine adds, such as
        // its counts of the peer's video packets; the whole snapshot carries them all, and it
        // holds counts and nothing else.
        let stats = handle.media_stats();
        log::info!(
            "[CALL] media stats call_id={} at={} {stats:?}",
            self.call_id,
            marker,
        );
        if let Some(pipe) = &self.video_pipe {
            let rate = pipe.rate();
            let feedback = pipe.feedback;
            let (round_trip, floor) = pipe.rate.round_trips();
            let counts = pipe.diag.counters.take();
            let millis = |time: Option<std::time::Duration>| {
                time.map_or_else(|| "none".to_owned(), |time| time.as_millis().to_string())
            };
            log::info!(
                "[CALL] video send call_id={} at={} bitrate_kbps={} picture={} max_fps={} \
                 peer_nacked_packets={} peer_plis={} peer_firs={} peer_estimates={} \
                 peer_estimate_kbps={} rtt_ms={} rtt_floor_ms={} peer_jitter_ms={} \
                 peer_report_extension={} encoded_frames={} keyframes={} largest_keyframe_kb={} \
                 peer_frames_decoded={} peer_frames_undecodable={} encoder_kbps={} \
                 fec_packets_total={} fec_kb_total={}",
                self.call_id,
                marker,
                rate.bitrate / 1000,
                rate.tier().name,
                rate.tier().fps,
                feedback.nacked_packets,
                feedback.picture_loss,
                feedback.full_intra,
                feedback.estimates,
                feedback
                    .last_estimate
                    .map_or_else(|| "none".to_owned(), |bps| (bps / 1000).to_string()),
                millis(round_trip),
                millis(floor),
                pipe.peer_jitter
                    .map_or_else(|| "none".to_owned(), |ticks| (ticks / 90).to_string()),
                crate::settings::hex(&pipe.report_extension),
                counts.sent_frames,
                counts.sent_keyframes,
                counts.largest_keyframe / 1024,
                counts.decoded,
                counts.undecodable,
                pipe.rate_share.encoder_bitrate(rate) / 1000,
                stats.video_fec_sent,
                stats.video_fec_bytes_sent / 1024,
            );
        }
        self.log_audio_path(marker);
    }

    /// The call's own audio path, counted where the engine cannot see it.
    ///
    /// The engine's counters above say what it decoded and handed over; these say what this side
    /// did with it. Together they are what tells a call that is carrying nothing (nothing received,
    /// nothing decoded) from one whose audio dies after the engine handed it over, and from one
    /// whose sink was reopened: a reader or writer open that keeps climbing during a call is a
    /// stream being restarted rather than rebound.
    pub fn log_audio_path(&self, marker: &str) {
        log::info!(
            "[CALL] audio path call_id={} at={} mic_opens={} speaker_opens={} speaker_stalls={} speaker_restarts={} live={}",
            self.call_id,
            marker,
            self.mic
                .as_ref()
                .map_or(0, |mic| mic.opens.load(Ordering::Relaxed)),
            self.speaker
                .as_ref()
                .map_or(0, |speaker| speaker.opens.load(Ordering::Relaxed)),
            self.speaker
                .as_ref()
                .map_or(0, |speaker| speaker.stalls.load(Ordering::Relaxed)),
            self.speaker
                .as_ref()
                .map_or(0, |speaker| speaker.restarts.load(Ordering::Relaxed)),
            self.phase.is_live(),
        );
    }

    /// The media task is gone; whatever the phase was, the call is over.
    pub fn media_ended(&mut self) -> Option<CallUpdate> {
        if matches!(self.phase, CallPhase::Ended | CallPhase::Failed) {
            return None;
        }
        log::info!("[CALL] ended call_id={}", self.call_id);
        // A call is answered once it was Active and only then; the media going away while the call
        // was still connecting is a call that never came up.
        let outcome = if self.started.is_some() {
            CallOutcome::Answered
        } else {
            CallOutcome::NoAnswer
        };
        self.ended_by(outcome)
    }

    /// Whether a call ringing here has rung longer than [`RING_LIMIT`]: the stanza that ended it
    /// never arrived, lost to a dropped connection or a missed event, and it is over all the same.
    pub fn ring_lapsed(&self, now: std::time::Instant) -> bool {
        self.phase == CallPhase::Incoming && now.saturating_duration_since(self.rang) > RING_LIMIT
    }

    /// Puts a call's ring `ago` in the past, for tests of what a long ring does.
    #[cfg(test)]
    pub fn rang_ago(&mut self, ago: Duration) {
        self.rang = Instant::now() - ago;
    }

    /// Ends a call whose ring lapsed (see [`Call::ring_lapsed`]) as a missed call.
    ///
    /// Left alone, it would hold the account's one call slot for good, and every later offer would
    /// be refused as busy: the caller hears one ring and the call drops, until WhatsappBro restarts.
    pub fn lapse_ring(&mut self) -> Option<CallUpdate> {
        if self.phase != CallPhase::Incoming {
            return None;
        }
        log::warn!(
            "[CALL] the ring lapsed with no word of its end call_id={}",
            self.call_id
        );
        self.phase = CallPhase::Failed;
        self.outcome = Some(CallOutcome::Missed);
        self.cleanup();
        Some(self.update())
    }

    /// The call was resolved on another of the account's devices (`elsewhere` says how), or the
    /// caller gave up (`None`).
    ///
    /// A call we were ringing for that was answered or declined elsewhere is not the same thing as
    /// an unanswered one, so the cases get their own words while all release the media.
    pub fn resolved_elsewhere(&mut self, elsewhere: Option<CallOutcome>) -> Option<CallUpdate> {
        if !self.phase.is_live() {
            return None;
        }
        let ringing = self.phase == CallPhase::Incoming;
        // Only a call that reached Active really connected here. A resolve that arrives during
        // media negotiation is not an answered-elsewhere call with a zero duration: this device
        // never had the call up.
        let live = self.started.is_some();
        log::info!(
            "[CALL] resolved elsewhere call_id={} phase={:?}",
            self.call_id,
            self.phase
        );
        self.phase = if live {
            CallPhase::Ended
        } else {
            CallPhase::Failed
        };
        self.outcome = Some(if live {
            CallOutcome::AnsweredElsewhere
        } else if let Some(outcome) = elsewhere {
            outcome
        } else if ringing {
            CallOutcome::Missed
        } else {
            CallOutcome::NoAnswer
        });
        self.cleanup();
        Some(self.update())
    }

    /// Moves to Active once both halves are in place: the peer answered and the media plane is up.
    ///
    /// Either half alone is not a call. The relay is allocated as soon as our offer is acked, so
    /// `RelayAllocated` on its own would show a connected call while the other phone is still
    /// ringing — which is exactly the state this phase machine exists to avoid.
    fn became_active(&mut self) -> Option<CallUpdate> {
        if !matches!(self.phase, CallPhase::Connecting | CallPhase::Accepted) || !self.media_ready {
            return None;
        }
        self.phase = CallPhase::Active;
        // Frames the camera could not hand over while the peer's phone rang say nothing about the
        // path, and the first heartbeat would otherwise read them as congestion and cut the rate.
        if let Some(pipe) = &self.video_pipe {
            pipe.rate_share.take_queue_drops();
        }
        // The timer starts here, when there is really a call, never at the button press.
        self.started = Some(Instant::now());
        log::info!(
            "[CALL] active call_id={} video={}",
            self.call_id,
            self.video
        );
        Some(self.update())
    }

    /// Ends the call because its media went away, telling a call that was up from one that never
    /// came up: the phase says which, and the outcome names the cause either way.
    fn ended_by(&mut self, outcome: CallOutcome) -> Option<CallUpdate> {
        // A media event that arrives after the call is already over must not reopen it or rewrite
        // the outcome it ended with. The relay's `Closed` can land after a hang-up has ended the
        // call, and recording that as `ConnectionLost` would replace the real reason with a false
        // one and publish a second end for a call the screen has already dropped.
        if matches!(self.phase, CallPhase::Ended | CallPhase::Failed) {
            return None;
        }
        self.phase = if self.started.is_some() {
            CallPhase::Ended
        } else {
            CallPhase::Failed
        };
        self.outcome = Some(outcome);
        self.cleanup();
        Some(self.update())
    }

    fn fail(&mut self, reason: String) -> Option<CallUpdate> {
        if matches!(self.phase, CallPhase::Ended | CallPhase::Failed) {
            return None;
        }
        log::warn!("[CALL] failed call_id={} reason={reason}", self.call_id);
        self.phase = CallPhase::Failed;
        self.outcome = Some(CallOutcome::Failed);
        self.cleanup();
        Some(self.update())
    }

    /// Mutes or unmutes through the engine, which is what stops outgoing audio.
    ///
    /// The engine zeroes the frames it already has while this is set, so the microphone stream
    /// stays fed and the peer never re-negotiates the transport.
    pub async fn set_muted(&mut self, muted: bool) -> Option<CallUpdate> {
        let handle = self.handle.clone()?;
        match handle.set_muted(muted).await {
            Ok(()) => {}
            Err(error) if muted => log::warn!(
                "[CALL] the peer was not told about the mute; the microphone is muted locally: {error}"
            ),
            Err(error) => log::warn!("[CALL] unmute failed, the microphone stays muted: {error}"),
        }
        let now = handle.is_muted();
        if now != muted {
            log::warn!("[CALL] mute state is {now} after asking for {muted}");
        }
        if now {
            log::info!("[CALL] microphone muted");
        } else {
            log::info!("[CALL] microphone unmuted");
        }
        Some(self.update())
    }

    /// Says a media stream the call owns has just been opened or closed.
    ///
    /// A camera is a second stream on this machine's audio graph, and the graph relinks every
    /// stream already on it while the new one settles. The sink is told, so a pause that belongs to
    /// the graph is not read as a device that died and is not recovered from by throwing the peer's
    /// audio away.
    fn media_stream_changed(&self) {
        if let Some(speaker) = &self.speaker {
            speaker.relink();
        }
    }

    /// The engine's counters and this side's audio path, for one transition of a call.
    ///
    /// Called at every point a media stream comes or goes, so a report has the numbers from before
    /// and after the change rather than one heartbeat somewhere in the middle. A call that goes
    /// quiet when the camera comes on is diagnosed from these lines: `rtp_received` and
    /// `audio_frames_decoded` climbing while `audio_sink_dropped` climbs says the peer is still
    /// being heard and this side is the one dropping it, and a flat `rtp_received` says the
    /// opposite.
    pub fn note_transition(&self, marker: &str) {
        self.log_media_stats_at(marker);
    }

    /// Turns the camera on or off through the engine's video direction.
    pub async fn set_camera(&mut self, on: bool) -> Result<CallUpdate> {
        let Some(handle) = self.handle.clone() else {
            return Err(anyhow!("the call is not up"));
        };
        self.note_transition(if on {
            "camera on requested"
        } else {
            "camera off requested"
        });
        if on {
            let Some(pipe) = self.video_pipe.as_mut() else {
                return Err(anyhow!("this call has no video"));
            };
            // The local capture comes up before the engine is asked to carry it. If the engine
            // refuses, the capture that was just started is rolled back: leaving it running would
            // be a camera holding the device and frames going to nobody, while the screen still
            // reads the call as video-off.
            pipe.resume_camera(self.camera.clone()).await?;
            let (source, sink) = (pipe.source(), pipe.sink());
            // The camera stream exists now, so the graph has relinked around it.
            if let Some(speaker) = &self.speaker {
                speaker.relink();
            }
            if let Err(error) = handle.resume_video(source, sink).await {
                if let Some(pipe) = self.video_pipe.as_mut() {
                    pipe.pause_camera();
                }
                self.camera_wanted = false;
                self.media_stream_changed();
                self.note_transition("camera on rolled back");
                return Err(anyhow!("the camera could not be enabled: {error}"));
            }
            self.camera_wanted = true;
        } else {
            // The local capture is what must not outlive the press, so it is stopped whatever the
            // engine says. A failure to tell the peer is still surfaced, but it cannot be allowed
            // to leave the camera capturing and sending: the request was to turn it off.
            let notified = handle.stop_video().await;
            if let Some(pipe) = self.video_pipe.as_mut() {
                pipe.pause_camera();
            }
            self.camera_wanted = false;
            self.media_stream_changed();
            if let Err(error) = notified {
                self.note_transition("camera off, peer not told");
                return Err(anyhow!(
                    "the camera was stopped, but the peer was not told: {error}"
                ));
            }
        }
        log::info!("[CALL] camera enabled={on}");
        self.note_transition(if on {
            "camera on settled"
        } else {
            "camera off settled"
        });
        Ok(self.update())
    }

    /// Asks the peer for video on a call that started as voice, or turns the camera back on when
    /// this is already a video call.
    ///
    /// The upgrade is the real one: `CallHandle::start_video` attaches the endpoints, enables the
    /// media plane and sends `<video state=11>`, and the peer's answer arrives as video state
    /// signaling. Returns the frame channel the UI should start draining.
    ///
    /// The camera arrives already resolved, the same way a call's startup resolves it: upgrading a
    /// voice call on a fresh install opens the machine's own camera instead of failing on a `None`
    /// that only ever meant "default device".
    pub async fn upgrade_to_video(
        &mut self,
        camera: Option<String>,
    ) -> Result<Option<async_channel::Receiver<VideoTick>>> {
        let Some(handle) = self.handle.clone() else {
            return Err(anyhow!("the call is not up"));
        };
        self.note_transition("video requested");
        if self.video_pipe.is_none() {
            let request = self.peer_video_request.take();
            let (pipe, frames) = VideoPipeline::start(camera.clone(), &self.call_id).await?;
            self.media_stream_changed();
            self.camera_wanted = pipe.camera_running();
            self.video_pipe = Some(pipe);
            self.camera = camera.clone();
            self.video = true;
            let (source, sink) = {
                let pipe = self.video_pipe.as_ref().expect("just installed");
                (pipe.source(), pipe.sink())
            };
            // A peer who asked for video is answered; otherwise the peer is asked.
            let started = match request {
                Some(token) => handle.accept_video(token, source, sink).await,
                None => handle.start_video(source, sink).await,
            };
            if let Err(error) = started {
                self.abandon_video();
                return Err(anyhow!("the peer could not be asked for video: {error}"));
            }
            log::info!("[CALL] video upgrade requested call_id={}", self.call_id);
            self.note_transition("video requested ok");
            return Ok(Some(frames));
        }
        self.set_camera(true).await?;
        Ok(None)
    }

    /// Gives back everything an upgrade that the peer refused had built.
    ///
    /// The peer was never asked, so there is no video call to be in: leaving the pipeline installed
    /// would be a call the screen draws as sending a picture that was never announced, with a camera
    /// holding the device and the frames going to nobody. The camera is stopped, the pipeline is
    /// dropped, and the selection is cleared so the next press starts from the machine rather than
    /// from a device this attempt had already taken.
    fn abandon_video(&mut self) {
        if let Some(mut pipe) = self.video_pipe.take() {
            pipe.shutdown();
        }
        self.video = false;
        self.camera = None;
        self.camera_wanted = false;
        self.media_stream_changed();
        log::warn!("[CALL] video upgrade refused call_id={}", self.call_id);
    }

    /// Rebinds the microphone. The engine's channel is untouched.
    pub fn set_microphone(&mut self, device: Option<String>) -> CallUpdate {
        self.microphone = device.clone();
        self.lost_devices.clear();
        if let Some(mic) = &self.mic {
            mic.bind(device);
        }
        log::info!("[CALL] microphone device {:?}", self.microphone);
        self.update()
    }

    /// Rebinds the speaker. The engine's channel is untouched.
    pub fn set_speaker(&mut self, device: Option<String>) -> CallUpdate {
        self.speaker_device = device.clone();
        self.lost_devices.clear();
        if let Some(speaker) = &self.speaker {
            speaker.bind(device);
        }
        log::info!("[CALL] speaker device {:?}", self.speaker_device);
        self.update()
    }

    /// Switches the camera. A running camera is restarted on the new node.
    ///
    /// The device arrives already resolved: `None` is the picker's "First camera", and a camera
    /// has no system default, so the caller reads it as the first node the machine reports — exactly
    /// as [`resolve_devices`] reads it when a call starts. Resolving it here instead would enumerate
    /// devices on whatever thread is driving the call, which is the worker's async loop.
    pub async fn set_camera_device(&mut self, device: Option<String>) -> Result<CallUpdate> {
        self.camera = device.clone();
        self.lost_devices.clear();
        // Said before the switch is attempted, because the stream is going either way: the old
        // camera is already released by the time a new one is opened, so the graph relinks whether
        // or not the new node turns out to be usable.
        if self
            .video_pipe
            .as_ref()
            .is_some_and(VideoPipeline::camera_running)
        {
            self.media_stream_changed();
        }
        if let Some(pipe) = self.video_pipe.as_mut()
            && pipe.camera_running()
        {
            pipe.resume_camera(device).await?;
        }
        log::info!("[CALL] camera device {:?}", self.camera);
        Ok(self.update())
    }

    /// Notes a group member's picture: the id of the tile it belongs on, and whether it is the
    /// first since their video began (which the call screen is told, so the tile turns to it).
    /// `None` on a one-to-one call, or for a sender the roster does not name.
    pub fn group_picture(&mut self, sender: &Jid) -> Option<(String, bool)> {
        let (id, first) = self.group.as_mut()?.picture_from(sender)?;
        if first {
            log::info!(
                "[CALL] a group member's video began call_id={}",
                self.call_id
            );
        }
        Some((id, first))
    }

    /// Whether the peer's picture is the one to show right now.
    ///
    /// The flag itself is private so it can only be set by a frame arriving and cleared by the
    /// peer's own signaling; this is how the frame path asks before handing a picture to the UI.
    pub fn peer_video_visible(&self) -> bool {
        self.remote_video
    }

    /// Notes that the peer's picture arrived, so the UI can stop saying it is waiting.
    pub fn saw_remote_video(&mut self) -> bool {
        if self.remote_video {
            return false;
        }
        self.remote_video = true;
        log::info!("[CALL] remote video received call_id={}", self.call_id);
        true
    }

    /// Notes that the peer's picture stopped, so the UI stops showing the last frame it had.
    ///
    /// `remote_video` only ever became true, and nothing turned it back: a peer who turned their
    /// camera off left the call reported as sending video and the decoder's last frame on screen as
    /// if it were live. The state that says otherwise is the peer's own `<video state=N>` signaling.
    /// Returns whether this was a change, so only a change is published.
    pub fn remote_video_stopped(&mut self) -> bool {
        if !self.remote_video {
            return false;
        }
        self.remote_video = false;
        log::info!("[CALL] remote video stopped call_id={}", self.call_id);
        true
    }
}

/// How a `<reject>`'s reason reads as an outcome. The peer refusing for a reason we do not know is
/// still a refusal.
fn rejection_outcome(reason: Option<&str>) -> CallOutcome {
    match reason {
        Some("busy") => CallOutcome::Busy,
        Some("enc") => CallOutcome::Failed,
        _ => CallOutcome::Declined,
    }
}

/// How a `<terminate>`'s reason reads as an outcome, given whether the call had been up.
///
/// The reasons that talk about the call's own progress are read against whether it had been up,
/// because a reason is what the peer says and the timer is what happened here: a call that was up
/// has an answer to record whatever arrives. Reported from a real call, a
/// `<terminate reason="timeout">` four seconds after the camera came on turned a nineteen-second
/// conversation into a log entry reading "No answer", with its duration sitting right beside it.
/// Those two facts cannot both be true, and the duration is the one this side measured. The
/// `*_elsewhere` reasons are facts about the account's other devices and stand either way.
fn termination_outcome(reason: Option<&str>, connected: bool) -> CallOutcome {
    match reason {
        // Another of this account's devices took the call over, whichever state this one was in.
        Some("accepted_elsewhere") => CallOutcome::AnsweredElsewhere,
        Some("rejected_elsewhere") => CallOutcome::DeclinedElsewhere,
        // The peer's phone giving up on a call that was ringing, for the one that never answered.
        Some("timeout") => {
            if connected {
                CallOutcome::ConnectionLost
            } else {
                CallOutcome::NoAnswer
            }
        }
        // A group call that ended under a one-to-one call's member: the call was answered only if
        // there was a call here to answer.
        Some("group_call_ended") => {
            if connected {
                CallOutcome::Answered
            } else {
                CallOutcome::NoAnswer
            }
        }
        _ if connected => CallOutcome::Answered,
        _ => CallOutcome::NoAnswer,
    }
}

/// The engine's silence reason under this app's own name, so the model never leaks the library's
/// enum into the interface.
fn silence_reason(reason: whatsapp_rust::voip_control::MediaSilenceReason) -> SilenceReason {
    use whatsapp_rust::voip_control::MediaSilenceReason as Engine;
    match reason {
        Engine::NoDecoderForNegotiatedCodec => SilenceReason::NoDecoder,
        Engine::AuthenticationFailing => SilenceReason::AuthenticationFailing,
        Engine::UnexpectedPayloadType => SilenceReason::UnexpectedPayloadType,
        Engine::CodecRejectingFrames => SilenceReason::CodecRejectingFrames,
        Engine::CodecFlapping => SilenceReason::CodecFlapping,
        _ => SilenceReason::Unknown,
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::test_offers;
