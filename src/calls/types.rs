use super::*;

/// Where a 1:1 call is in its life.
///
/// Every value except [`CallPhase::Placing`] and the terminal ones comes from the backend: the
/// offer that was sent or received, the peer's `<preaccept>` and `<accept>`, and the media plane
/// reporting itself live. Nothing past placing is inferred from the button that started the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallPhase {
    /// The call button was pressed and our offer has not gone out yet: the devices are being
    /// checked and the peer's devices looked up. Local only: the window draws it the moment the
    /// button is pressed, before the backend has answered, so a call starts on screen at once. It
    /// claims nothing about the peer; [`CallPhase::Dialing`] follows once the offer is sent.
    Placing,
    /// Our offer went out and nobody has answered.
    Dialing,
    /// The peer's device is ringing: its `<preaccept>` arrived. Nobody has answered yet.
    Ringing,
    /// Someone else's offer is ringing and waits for the user.
    Incoming,
    /// The peer answered and the media plane is coming up.
    Connecting,
    /// We answered a ringing call and the media plane is coming up.
    ///
    /// Kept apart from [`CallPhase::Connecting`] because the two are not the same claim: there the
    /// peer's `<accept>` arrived, here the user picked up and the media is still being negotiated.
    Accepted,
    /// Media is up. The duration runs from this point, not from the button press.
    Active,
    /// The call is over. [`CallUpdate::outcome`] says how.
    Ended,
    /// The call never came up. [`CallUpdate::outcome`] says why.
    Failed,
}

impl CallPhase {
    /// Whether the call is still doing something; the UI keeps its surface for these.
    pub fn is_live(self) -> bool {
        matches!(
            self,
            Self::Placing
                | Self::Dialing
                | Self::Ringing
                | Self::Incoming
                | Self::Connecting
                | Self::Accepted
                | Self::Active
        )
    }

    /// Whether the microphone, camera and device pickers apply.
    pub fn is_connected(self) -> bool {
        matches!(self, Self::Connecting | Self::Accepted | Self::Active)
    }

    /// Whether the two sides are talking, or are about to: the phases the peer is on the line for.
    pub fn is_answered(self) -> bool {
        matches!(self, Self::Connecting | Self::Accepted | Self::Active)
    }
}

/// How a call turned out: the status a call entry keeps, as data rather than as a finished
/// sentence. The words belong to the call screen and the history, which know the reader's
/// language; each value comes from the peer's signaling or from the media plane, never from the
/// button that was pressed.
pub use crate::model::CallStatus as CallOutcome;

/// Why the peer's audio is not becoming sound, as the engine names the reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SilenceReason {
    /// This build has no decoder for the codec the call settled on.
    NoDecoder,
    /// The peer's media is arriving but does not authenticate.
    AuthenticationFailing,
    /// Packets arrive that are not the payload type the call negotiated.
    UnexpectedPayloadType,
    /// The decoder keeps refusing frames.
    CodecRejectingFrames,
    /// The decode path keeps changing its mind about the payload grammar.
    CodecFlapping,
    /// Something else; the counters are the only detail there is.
    Unknown,
}

/// What the engine reports about the peer's audio when it is not arriving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerAudio {
    /// Audio is arriving and none of it is becoming sound.
    Silent(SilenceReason),
    /// No audio is arriving at all, which is a transport problem rather than a codec one.
    Stalled,
}

/// One snapshot of the live call, or of the call that just ended.
#[derive(Clone, Debug, PartialEq)]
pub struct CallUpdate {
    /// Changes with every call, so the UI can tell a stale update from the current one.
    pub generation: u64,
    /// The chat the call belongs to, as an archive id.
    pub chat: String,
    /// Which side placed the call.
    pub direction: CallDirection,
    /// Whether this call carries video.
    pub video: bool,
    pub phase: CallPhase,
    /// Set when the call became active; the timer counts from here.
    pub started: Option<Instant>,
    pub muted: bool,
    pub camera_on: bool,
    /// Whether the peer's picture has started arriving.
    pub remote_video: bool,
    /// Whether the peer asked to turn a voice call into a video call and waits for an answer.
    pub video_requested: bool,
    /// How the call ended, once it has. Worded by the call screen, stored by the call history.
    pub outcome: Option<CallOutcome>,
    /// Set when the engine says the peer's audio is missing, so a silent call says why instead of
    /// just being silent.
    pub peer_audio: Option<PeerAudio>,
    /// Devices the user picked that the machine no longer has, so the call screen can name them
    /// instead of quietly using another one.
    pub lost_devices: Vec<LostDevice>,
    /// The selected input, output and camera nodes; `None` means the system default.
    pub microphone: Option<String>,
    pub speaker: Option<String>,
    pub camera: Option<String>,
    /// Who else is on the call, for a group call; `None` for a one-to-one call.
    pub group: Option<GroupCall>,
}

/// The people on a group call besides us, as the call's roster names them.
///
/// The roster is the call service's own: who it says has joined, and who it says was asked. The
/// ids are the library's until the worker files them under the chat ids the rest of the app uses
/// (`Worker::canonical`), and our own entry is left out there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroupCall {
    /// Who rang us: the person who started the call, or who added us to one already running.
    pub caller: Option<String>,
    /// Everyone else on the roster, in the order the call service lists them.
    pub participants: Vec<Participant>,
    /// Whether we joined through a call link, which belongs to no chat.
    pub link: bool,
}

/// One person on a group call's roster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Participant {
    pub id: String,
    /// Whether the call service counts them as in the call, rather than only asked to it.
    pub joined: bool,
    /// Whether their camera's picture is arriving: set by their first frame, cleared when they
    /// say their video stopped or leave the call.
    pub video: bool,
}

impl GroupCall {
    /// The people the call service counts as in the call.
    pub fn joined(&self) -> impl Iterator<Item = &Participant> {
        self.participants.iter().filter(|person| person.joined)
    }
}

impl CallUpdate {
    /// The snapshot of a call whose button was just pressed: ours, not yet offered, with no
    /// devices picked. The window draws it at once; the worker's own updates replace it.
    pub fn placing(generation: u64, chat: String, video: bool) -> Self {
        Self {
            generation,
            chat,
            direction: CallDirection::Outgoing,
            video,
            phase: CallPhase::Placing,
            started: None,
            muted: false,
            camera_on: false,
            remote_video: false,
            video_requested: false,
            outcome: None,
            peer_audio: None,
            lost_devices: Vec::new(),
            microphone: None,
            speaker: None,
            camera: None,
            group: None,
        }
    }

    /// The same call, failed before its offer went out: the screen says it could not connect and
    /// goes, rather than waiting on a call that will never ring.
    pub fn not_placed(mut self) -> Self {
        self.phase = CallPhase::Failed;
        self.outcome = Some(CallOutcome::Failed);
        self
    }
}

/// A microphone or speaker the platform reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    /// The name the platform reports and accepts back when a stream is opened.
    pub id: String,
    /// What the picker shows.
    pub label: String,
}

/// A camera the platform reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraDevice {
    /// What [`crate::camera::Source::open`] takes back: an index, or the platform's own id.
    pub id: String,
    /// The name the platform reports.
    pub label: String,
}

/// The devices the call screen offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceList {
    pub microphones: Vec<AudioDevice>,
    pub speakers: Vec<AudioDevice>,
    pub cameras: Vec<CameraDevice>,
}

/// Which of the three kinds of call device a selection belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Microphone,
    Speaker,
    Camera,
}

/// What a set of selections resolved to against the machine's own list.
#[derive(Clone, Debug, Default)]
pub struct ResolvedDevices {
    pub microphone: Option<String>,
    pub speaker: Option<String>,
    pub camera: Option<String>,
    /// Whatever had to be given up, so the call screen can say so in the reader's language.
    pub lost_devices: Vec<LostDevice>,
}

/// A device the call had to give up because the machine no longer has it.
///
/// Kept as data rather than as a finished sentence: the words belong to the call screen, which is
/// the only place that knows the reader's language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LostDevice {
    pub kind: DeviceKind,
    /// The friendliest name at hand: what the picker showed, or the node itself.
    pub name: String,
}

/// The friendliest name for `id` in `list`: the description the picker showed, or the node itself.
pub fn device_name(list: &DeviceList, kind: DeviceKind, id: &str) -> String {
    let label = match kind {
        DeviceKind::Microphone => list
            .microphones
            .iter()
            .find(|device| device.id == id)
            .map(|device| device.label.clone()),
        DeviceKind::Speaker => list
            .speakers
            .iter()
            .find(|device| device.id == id)
            .map(|device| device.label.clone()),
        DeviceKind::Camera => list
            .cameras
            .iter()
            .find(|device| device.id == id)
            .map(|device| device.label.clone()),
    };
    label.unwrap_or_else(|| id.to_owned())
}

/// Checks selections against what the machine has, falling back to the system default.
///
/// A selection is kept when its list is empty: that means device discovery could not run, not that
/// nothing is plugged in, and dropping the choice over a broken tool would be a lie. The returned
/// note names what moved, so a call that fell back says so instead of quietly using another device.
pub fn resolve_devices(
    list: &DeviceList,
    microphone: Option<String>,
    speaker: Option<String>,
    camera: Option<String>,
) -> ResolvedDevices {
    let microphones: Vec<&str> = list.microphones.iter().map(|d| d.id.as_str()).collect();
    let speakers: Vec<&str> = list.speakers.iter().map(|d| d.id.as_str()).collect();
    let cameras: Vec<&str> = list.cameras.iter().map(|d| d.id.as_str()).collect();
    let mut lost: Vec<LostDevice> = Vec::new();

    let checked =
        |kind: DeviceKind, wanted: Option<String>, known: &[&str], lost: &mut Vec<LostDevice>| {
            match wanted {
                // Nothing is known about a list that came back empty, so the choice stands.
                Some(id) if known.is_empty() => Some(id),
                Some(id) if known.contains(&id.as_str()) => Some(id),
                Some(id) => {
                    lost.push(LostDevice {
                        kind,
                        name: device_name(list, kind, &id),
                    });
                    None
                }
                None => None,
            }
        };
    let microphone = checked(DeviceKind::Microphone, microphone, &microphones, &mut lost);
    let speaker = checked(DeviceKind::Speaker, speaker, &speakers, &mut lost);
    // A camera has no system default the way an audio device does, so the picker's "First camera"
    // has to mean the first camera the machine reports. Without this a fresh install — whose stored
    // camera is `None` — could not start or answer a video call at all, and could not even reach the
    // in-call picker to choose a node. A named camera the machine no longer has falls back the same
    // way, and the fallback is reported, so the screen can say the old one is gone.
    let camera = checked(DeviceKind::Camera, camera, &cameras, &mut lost)
        .or_else(|| default_camera(list, None));

    ResolvedDevices {
        microphone,
        speaker,
        camera,
        lost_devices: lost,
    }
}

/// Reads the picker's "First camera" as a camera that exists.
///
/// A camera has no system default the way a sound card does, so `None` means the first camera the
/// machine reports — the same reading [`resolve_devices`] applies when a call starts. A camera the
/// machine no longer has falls back the same way. `None` comes back only when nothing is named and
/// nothing is listed, and then the caller's own failure path says so rather than this inventing one.
///
/// Split out of [`resolve_devices`] so the two paths that change a camera mid-call — upgrading a
/// voice call to video, and picking a device while one is running — read the default exactly as a
/// call's startup does, and so that reading is testable without a machine.
pub fn default_camera(list: &DeviceList, camera: Option<String>) -> Option<String> {
    let named = camera.filter(|id| !id.is_empty());
    match named {
        // A camera the machine still reports is kept, even when the list is empty: an empty list
        // means discovery could not run, not that nothing is plugged in.
        Some(id) if list.cameras.is_empty() || list.cameras.iter().any(|c| c.id == id) => Some(id),
        // A camera the machine no longer has, or no choice at all: the first one it does have.
        _ => list.cameras.first().map(|camera| camera.id.clone()),
    }
}

/// The corner preview's size for a capture of `capture`, in the capture's own orientation.
pub(super) fn preview_size(capture: (usize, usize)) -> (usize, usize) {
    let bounds = if capture.1 > capture.0 {
        (PREVIEW_SHORT_SIDE, PREVIEW_LONG_SIDE)
    } else {
        (PREVIEW_LONG_SIDE, PREVIEW_SHORT_SIDE)
    };
    crate::camera::fit_even(capture, bounds)
}

/// Whether an offer announces video.
pub fn offer_is_video(action: &CallAction) -> bool {
    match action {
        CallAction::Offer { is_video, .. } => *is_video,
        _ => false,
    }
}

/// Whether a stanza is an offer, which is the only one that may start ringing.
pub fn is_offer(action: &CallAction) -> bool {
    matches!(action, CallAction::Offer { .. })
}

// ---------------------------------------------------------------------------
// Device discovery
// ---------------------------------------------------------------------------

/// Lists microphones, speakers and cameras for the call screen.
///
/// They come from rodio, the same layer a call opens them through, so a picker offers what a call
/// can actually take, on every platform: PipeWire or ALSA, CoreAudio, WASAPI.
pub fn devices() -> DeviceList {
    DeviceList {
        microphones: audio_devices(crate::call_audio::microphones()),
        speakers: audio_devices(crate::call_audio::speakers()),
        cameras: cameras(),
    }
}

/// Wraps the names rodio reports as the call screen's device entries.
pub(super) fn audio_devices(found: Vec<(String, String)>) -> Vec<AudioDevice> {
    found
        .into_iter()
        .map(|(id, label)| AudioDevice { id, label })
        .collect()
}

/// Lists the cameras the platform reports, through the camera module.
pub(super) fn cameras() -> Vec<CameraDevice> {
    crate::camera::cameras()
        .into_iter()
        .map(|(id, label)| CameraDevice { id, label })
        .collect()
}

// ---------------------------------------------------------------------------
// Audio
// ---------------------------------------------------------------------------

/// The engine's audio clock, and the microphone and the speaker the engine talks to.
///
/// Both live in [`crate::call_audio`], which opens them through rodio the way the rest of the app
/// already plays and records. A device change replaces only the reader or the writer behind the
/// engine's channel, so nothing about the call's codec or stream state is rebuilt for it.
pub use crate::call_audio::{AudioInput, AudioOutput, RATE};

/// What a call still cannot open on this machine, if anything.
///
/// Read against the devices this call would really open rather than the system defaults alone: a
/// machine whose default microphone is busy still takes a call aimed at one the user picked, so
/// the check follows the same selections the streams will.
pub(super) fn missing_audio_device(microphone: Option<&str>, speaker: Option<&str>) -> Option<&'static str> {
    crate::call_audio::unavailable(microphone, speaker)
}

/// The same check, run where it cannot stall the caller.
///
/// `missing_audio_device` opens every device to name it, which is a blocking enumeration. Both
/// `Call::place` and `Call::answer` are awaited on the worker's own async loop, and the worker
/// already moves its other device discovery to `spawn_blocking` for exactly this reason: a slow or
/// wedged audio stack would otherwise hold up message handling and signaling while a call starts.
/// The microphone and speaker names are cloned in, so nothing borrowed crosses the thread.
pub(super) async fn missing_audio_device_off_thread(
    microphone: Option<String>,
    speaker: Option<String>,
) -> Option<&'static str> {
    tokio::task::spawn_blocking(move || {
        missing_audio_device(microphone.as_deref(), speaker.as_deref())
    })
    .await
    // A panicked check is not a machine without devices: refusing the call over it would be a lie,
    // so it is treated as "nothing missing" and the ordinary open path reports what it finds.
    .unwrap_or(None)
}

/// Whether a requested video path really came up.
///
/// The user pressed the video button, or the peer offered video; connecting with a media type
/// nobody chose and not saying so is worse than refusing. The check runs before any signaling, so a
/// camera or encoder that will not start fails the call instead of quietly downgrading it.
pub(super) fn require_video(requested: bool, pipeline: bool) -> Result<()> {
    if requested && !pipeline {
        return Err(anyhow!(
            "video could not be started; the camera or its encoder is not available"
        ));
    }
    Ok(())
}
