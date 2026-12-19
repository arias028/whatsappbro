use super::*;

use super::*;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::atomic::AtomicUsize;

/// The microphone a test supplies: one block of samples, repeated for as long as it is read.
pub(crate) struct Microphone {
    samples: Vec<f32>,
    pub(super) channels: u16,
    pub(super) rate: u32,
    at: usize,
    /// Set to make the device behave as one that has been taken away.
    gone: bool,
    /// When it opened: it delivers in real time from then, as a device does, with a tenth of a
    /// second at once to start.
    opened: Instant,
}

impl Microphone {
    pub(super) fn next(&mut self) -> Option<f32> {
        if self.gone || self.samples.is_empty() {
            return None;
        }
        let per_second = f64::from(self.rate) * f64::from(self.channels.max(1));
        while self.at as f64 >= (self.opened.elapsed().as_secs_f64() + 0.1) * per_second {
            std::thread::sleep(Duration::from_millis(1));
        }
        let sample = self.samples[self.at % self.samples.len()];
        self.at = self.at.wrapping_add(1);
        Some(sample)
    }
}

/// What a test installed, if anything.
struct Spec {
    samples: Vec<f32>,
    channels: u16,
    rate: u32,
    gone: bool,
}

/// The speaker a test supplies: what it was given, how far it played, and whether it drains.
#[derive(Clone)]
pub(crate) struct Speaker {
    rate: u32,
    channels: u16,
    /// Every block the engine handed over, already in this device's layout.
    pub(crate) written: Arc<Mutex<Vec<Vec<f32>>>>,
    /// Every open, and the device each one asked for, which tells a rebind from a restart.
    pub(crate) opened: Arc<Mutex<Vec<Option<String>>>>,
    /// Cleared to make the sink stop draining, which is what a stuck device looks like.
    pub(crate) drains: Arc<AtomicBool>,
    /// How many blocks this device has played, so a test can tell a restart from a rebind.
    played_count: Arc<AtomicUsize>,
    /// Where the stream says it has played to.
    played: Arc<Mutex<Duration>>,
    /// How long an open is made to take, so a test can hold the pump still while it sends
    /// device selections and prove none of them is dropped.
    pub(crate) open_pause: Arc<AtomicUsize>,
    /// Set to make the stream opened last report that it lost what it plays, as a fatal
    /// device error does. Each open clears it, as a new stream would.
    pub(crate) failing: Arc<AtomicBool>,
}

impl Speaker {
    pub(super) fn failed(&self) -> bool {
        self.failing.load(Ordering::Relaxed)
    }

    /// Every block the engine has handed over so far, in this device's layout.
    pub(crate) fn written(&self) -> Vec<Vec<f32>> {
        self.written
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// How many blocks reached this device.
    pub(crate) fn written_count(&self) -> usize {
        self.written
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len()
    }

    /// How many times a device was opened, which counts a restart but not a rebind.
    pub(crate) fn opened_count(&self) -> usize {
        self.opened
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len()
    }

    /// The device each open asked for.
    pub(crate) fn opened(&self) -> Vec<Option<String>> {
        self.opened
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// How many blocks this device has played.
    pub(crate) fn played_count(&self) -> usize {
        self.played_count.load(Ordering::Relaxed)
    }

    pub(super) fn layout(&self) -> Layout {
        Layout {
            rate: self.rate,
            channels: self.channels,
        }
    }

    pub(super) fn append(&self, samples: Vec<f32>) {
        if self.drains.load(Ordering::Relaxed) {
            // Everything given to a draining device is played, so time moves with the samples.
            let seconds =
                samples.len() as f64 / (f64::from(self.rate) * f64::from(self.channels.max(1)));
            let mut played = self
                .played
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *played += Duration::from_secs_f64(seconds);
            self.played_count.fetch_add(1, Ordering::Relaxed);
        }
        self.written
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(samples);
    }

    pub(super) fn position(&self) -> Duration {
        *self
            .played
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    pub(super) fn empty(&self) -> bool {
        self.drains.load(Ordering::Relaxed)
    }
}

/// What is installed right now.
struct Installed {
    microphone: Option<Spec>,
    speaker: Option<Speaker>,
}

static INSTALLED: Mutex<Option<Installed>> = Mutex::new(None);
/// One test at a time: the backend is process-wide, so this is what keeps two tests from
/// deciding what the other one's pumps open.
static ALONE: Mutex<()> = Mutex::new(());

/// A test's devices, installed for as long as this guard lives.
pub(crate) struct Fixture {
    _alone: MutexGuard<'static, ()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        *INSTALLED.lock().unwrap_or_else(|error| error.into_inner()) = None;
    }
}

/// Installs a microphone and a speaker for the length of the returned guard.
///
/// The microphone is `samples` repeated at its own rate and channel count, and the speaker is
/// whatever a test asks for: `drains` starts set, so the two flags on it are how a stuck device
/// is staged.
pub(crate) fn install(
    samples: Vec<f32>,
    channels: u16,
    rate: u32,
    speaker: (u32, u16),
) -> (Fixture, Speaker) {
    let alone = ALONE.lock().unwrap_or_else(|error| error.into_inner());
    let speaker = Speaker {
        rate: speaker.0,
        channels: speaker.1,
        written: Arc::new(Mutex::new(Vec::new())),
        opened: Arc::new(Mutex::new(Vec::new())),
        drains: Arc::new(AtomicBool::new(true)),
        played_count: Arc::new(AtomicUsize::new(0)),
        played: Arc::new(Mutex::new(Duration::ZERO)),
        open_pause: Arc::new(AtomicUsize::new(0)),
        failing: Arc::new(AtomicBool::new(false)),
    };
    *INSTALLED.lock().unwrap_or_else(|error| error.into_inner()) = Some(Installed {
        microphone: Some(Spec {
            samples,
            channels,
            rate,
            gone: false,
        }),
        speaker: Some(speaker.clone()),
    });
    (Fixture { _alone: alone }, speaker)
}

/// The microphone to hand a reader, if a test installed one.
pub(super) fn open_microphone(_device: Option<&str>) -> Option<Microphone> {
    let installed = INSTALLED.lock().unwrap_or_else(|error| error.into_inner());
    let spec = installed.as_ref()?.microphone.as_ref()?;
    Some(Microphone {
        samples: spec.samples.clone(),
        channels: spec.channels,
        rate: spec.rate,
        at: 0,
        gone: spec.gone,
        opened: Instant::now(),
    })
}

/// The speaker to hand a writer, if a test installed one. Every open is recorded, which is how
/// a rebind is told from a restart.
pub(super) fn open_speaker(device: Option<&str>) -> Option<Speaker> {
    // The install lock is not held across the pause, so a slow open cannot block another
    // thread that needs the fixture.
    let speaker = {
        let installed = INSTALLED.lock().unwrap_or_else(|error| error.into_inner());
        installed.as_ref()?.speaker.clone()?
    };
    // The pause holds the pump inside this open, so a test that sets one can send selections
    // that the pump cannot yet read.
    let pause = speaker.open_pause.load(Ordering::Relaxed);
    if pause > 0 {
        std::thread::sleep(Duration::from_millis(pause as u64));
    }
    speaker
        .opened
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .push(device.map(str::to_owned));
    speaker.failing.store(false, Ordering::Relaxed);
    Some(speaker)
}
