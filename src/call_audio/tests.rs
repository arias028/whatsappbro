use super::*;

use super::*;

#[test]
fn mono_mixes_every_channel_in() {
    assert_eq!(mono(&[1.0, 0.0, 0.0, 1.0], 2), vec![0.5, 0.5]);
    assert_eq!(mono(&[0.25, 0.5, 0.75], 1), vec![0.25, 0.5, 0.75]);
    // The part of a frame that is there is averaged with itself, not stretched.
    assert_eq!(mono(&[1.0, 0.0, 1.0], 2), vec![0.5, 1.0]);
    // A zero channel count is treated as the single channel it must be.
    assert_eq!(mono(&[0.5, 0.25], 0), vec![0.5, 0.25]);
}

#[test]
fn resampling_moves_between_the_call_and_device_rates() {
    let up = resample(&vec![0.5_f32; RATE as usize], RATE, 48_000);
    assert_eq!(up.len(), 48_000);
    assert!(up.iter().all(|sample| (*sample - 0.5).abs() < 1e-6));

    let down = resample(&vec![0.5_f32; 48_000], 48_000, RATE);
    assert_eq!(down.len(), RATE as usize);
    assert!(down.iter().all(|sample| (*sample - 0.5).abs() < 1e-6));

    // An odd device rate lands on the call's rate too, without a frame's worth of drift.
    assert_eq!(
        resample(&vec![0.0; 44_100], 44_100, RATE).len(),
        RATE as usize
    );
    // Nothing to convert, and nothing to convert at the same rate.
    assert!(resample(&[], 48_000, RATE).is_empty());
    assert_eq!(resample(&[0.5, 0.25], 48_000, 48_000), vec![0.5, 0.25]);
}

#[test]
fn resampling_keeps_the_pitch_and_the_level() {
    let rate = 48_000;
    let tone: Vec<f32> = (0..rate)
        .map(|index| (index as f32 * 1_000.0 * std::f32::consts::TAU / rate as f32).sin())
        .collect();
    let at_call_rate = resample(&tone, rate, RATE);
    assert_eq!(at_call_rate.len(), RATE as usize);
    // A 1 kHz tone crosses zero on the way up 1,000 times a second at either rate.
    let rising = at_call_rate
        .windows(2)
        .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
        .count();
    assert!((995..=1_005).contains(&rising), "{rising} rising crossings");
    let peak = at_call_rate
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    assert!(peak > 0.99, "peak {peak}");
}

#[test]
fn device_audio_becomes_whole_engine_frames() {
    let mut converter = Converter::new(1, 48_000);
    assert_eq!(converter.block(), 960, "20 ms at 48 kHz");
    let mut frames = Vec::new();
    for _ in 0..3 {
        converter.push(&vec![0.5; 960], &mut frames);
    }
    assert_eq!(frames.len(), 1, "three blocks are one 60 ms frame");
    assert_eq!(frames[0].len(), FRAME_SAMPLES);
    let expected = (0.5 * f32::from(i16::MAX)) as i16;
    assert!(frames[0].iter().all(|sample| *sample == expected));
    assert!(converter.pending.is_empty(), "no sample is lost or doubled");
    for _ in 0..3 {
        converter.push(&vec![0.5; 960], &mut frames);
    }
    assert_eq!(frames.len(), 2);
    assert!(converter.pending.is_empty());
}

#[test]
fn a_leftover_read_is_carried_into_the_next_frame() {
    let mut converter = Converter::new(1, 48_000);
    let mut frames = Vec::new();
    // Half a block is not a frame, and nothing is emitted early.
    converter.push(&vec![0.0; 480], &mut frames);
    assert!(frames.is_empty());
    assert_eq!(
        converter.pending.len(),
        160,
        "half a block at the call rate"
    );
    converter.push(&vec![0.0; 480], &mut frames);
    assert!(frames.is_empty());
    assert_eq!(converter.pending.len(), 320);
    // The rest of the frame arrives and comes out as one whole frame.
    for _ in 0..4 {
        converter.push(&vec![0.0; 480], &mut frames);
    }
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].len(), FRAME_SAMPLES);
    assert!(converter.pending.is_empty());
}

#[test]
fn the_echo_canceller_keeps_whole_engine_frames_at_any_device_rate() {
    for (rate, channels) in [(48_000_u32, 2_u16), (44_100, 1), (16_000, 1)] {
        let canceller = echo::Canceller::new(FarEnd::new(), None, echo::Stages::All);
        let mut converter = Converter::new(channels, rate).cancelling(canceller);
        let mut frames = Vec::new();
        // Three seconds in reads of uneven length, as a device hands them over.
        let total = rate as usize * 3 * usize::from(channels);
        let mut sent = 0;
        let mut sizes = [7_usize, 333, 1_024, 4_801].iter().cycle();
        while sent < total {
            let size =
                (sizes.next().expect("cycles") * usize::from(channels)).min(total - sent);
            let block: Vec<f32> = (sent..sent + size)
                .map(|index| ((index / usize::from(channels)) as f32 * 0.05).sin() * 0.3)
                .collect();
            converter.push(&block, &mut frames);
            sent += size;
        }
        assert!(frames.iter().all(|frame| frame.len() == FRAME_SAMPLES));
        let produced =
            frames.len() * FRAME_SAMPLES + converter.pending.len() + converter.raw.len();
        // Linear resampling block by block may round a sample per read away.
        assert!(
            produced.abs_diff(RATE as usize * 3) <= 200,
            "{rate} Hz: {produced} samples at the call rate for three seconds"
        );
        assert!(
            converter.raw.len() < echo::CHUNK,
            "less than a chunk is held back"
        );
        assert!(
            frames.iter().flatten().any(|sample| *sample != 0),
            "{rate} Hz: our voice still reaches the engine"
        );
    }
}

#[test]
fn stereo_device_audio_is_mixed_before_it_is_resampled() {
    let mut converter = Converter::new(2, 48_000);
    assert_eq!(converter.block(), 1_920, "20 ms of two channels");
    let mut frames = Vec::new();
    for _ in 0..3 {
        converter.push(&vec![1.0; 1_920], &mut frames);
    }
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0][0], i16::MAX);
}

#[test]
fn the_speaker_gets_the_layout_its_device_wants() {
    let frame: Vec<i16> = (0..FRAME_SAMPLES)
        .map(|index| if index % 2 == 0 { 16_384 } else { -16_384 })
        .collect();
    // A mono device at the call's own rate gets the frame back, scaled to `f32`.
    let same = Layout {
        rate: RATE,
        channels: 1,
    }
    .convert(&frame);
    assert_eq!(same.len(), FRAME_SAMPLES);
    assert!((same[0] - 0.5).abs() < 1e-3 && (same[1] + 0.5).abs() < 1e-3);

    // A 48 kHz stereo device gets three samples per input sample, on both channels.
    let wide = Layout {
        rate: 48_000,
        channels: 2,
    }
    .convert(&frame);
    assert_eq!(wide.len(), FRAME_SAMPLES * 6);
    for pair in wide.chunks(2) {
        assert_eq!(pair[0], pair[1], "both channels carry the same mono sample");
    }

    // An odd rate still yields the samples the device's own rate asks for.
    let odd = Layout {
        rate: 44_100,
        channels: 1,
    }
    .convert(&frame);
    assert_eq!(
        odd.len(),
        (FRAME_SAMPLES as f64 * 44_100.0 / RATE as f64).floor() as usize
    );
}

#[test]
fn a_device_list_keeps_one_entry_per_name() {
    let listed = dedupe(vec![
        ("same".to_owned(), "The same device twice".to_owned()),
        ("same".to_owned(), "The same device twice".to_owned()),
        ("other".to_owned(), "Another device".to_owned()),
    ]);
    assert_eq!(listed.len(), 2, "a name a stream accepts back appears once");
    assert_eq!(listed[0].0, "other", "sorted by the label a person reads");
    assert_eq!(listed[1].0, "same");
}

/// The engine's channel carries whole 60 ms frames of the microphone no matter what the device
/// hands over, and its signal really is in them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_test_microphone_reaches_the_engine_as_whole_frames() {
    // 48 kHz stereo, which is what most devices give, with a ramp so the frames carry a signal
    // rather than silence nobody could tell from a dead device.
    let samples: Vec<f32> = (0..960).map(|sample| sample as f32 / 1_920.0).collect();
    let (_devices, _speaker) = fake::install(samples, 2, 48_000, (48_000, 2));
    let (input, frames) = AudioInput::spawn(None, &FarEnd::new());
    let mut got: Vec<Vec<i16>> = Vec::new();
    let started = Instant::now();
    while got.len() < 5 && started.elapsed() < Duration::from_secs(5) {
        match tokio::time::timeout(Duration::from_millis(250), frames.recv()).await {
            Ok(Ok(frame)) => got.push(frame),
            // The pump dropped its port, which is the call ending rather than a slow frame.
            Ok(Err(_)) => break,
            Err(_) => {}
        }
    }
    drop(input);
    assert!(got.len() >= 5, "the engine got {} frames", got.len());
    for frame in &got {
        assert_eq!(
            frame.len(),
            FRAME_SAMPLES,
            "every frame is 60 ms at the engine's rate"
        );
    }
    assert!(
        got.iter().flatten().any(|sample| *sample != 0),
        "the frames carry what the microphone delivered"
    );
}

/// An engine that does not read yet, as while a call is being answered, must not leave the
/// microphone a second behind for the rest of the call: the echo canceller then hears our
/// microphone later than the longest echo path it searches, and never finds the echo.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_engine_does_not_leave_the_microphone_behind() {
    let samples: Vec<f32> = (0..960).map(|sample| sample as f32 / 1_920.0).collect();
    let (_devices, _speaker) = fake::install(samples, 1, 48_000, (48_000, 2));
    let (input, frames) = AudioInput::spawn(None, &FarEnd::new());
    // Answered a second and a half after the microphone opened.
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let mut got = 0_usize;
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(300) {
        if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_millis(20), frames.recv()).await
        {
            got += 1;
        }
    }
    drop(input);
    // What the two queues hold (four frames each) and 300 ms of real time; a reader that had
    // waited for room would hand over the second and a half it fell behind, 25 frames more.
    assert!(got >= 5, "the engine got {got} frames");
    assert!(
        got <= 4 + 4 + 5 + 2,
        "the engine got {got} frames in 300 ms: the microphone fell behind while it waited"
    );
}

#[test]
fn a_full_queue_lets_its_oldest_frame_go_rather_than_wait() {
    let (tx, rx) = async_channel::bounded::<Vec<i16>>(2);
    let drain = rx.clone();
    assert_eq!(offer(&tx, &drain, vec![1]), Offered::Sent);
    assert_eq!(offer(&tx, &drain, vec![2]), Offered::Sent);
    assert_eq!(offer(&tx, &drain, vec![3]), Offered::Replaced);
    assert_eq!(rx.try_recv(), Ok(vec![2]), "the newest frames are kept");
    assert_eq!(rx.try_recv(), Ok(vec![3]));
    drop((rx, drain));
    assert_eq!(
        offer(&tx, &async_channel::bounded(1).1, vec![4]),
        Offered::Closed
    );
}

/// The engine's frames reach the speaker at the device's own rate and channel count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn engine_frames_reach_a_test_speaker_at_its_own_shape() {
    let (_devices, speaker) = fake::install(vec![0.0; 8], 1, RATE, (48_000, 2));
    let (output, tx) = AudioOutput::spawn(None, &FarEnd::new());
    let frame: Vec<i16> = (0..FRAME_SAMPLES)
        .map(|at| (at % 101) as i16 * 30)
        .collect();
    let started = Instant::now();
    while speaker.written_count() < 4 && started.elapsed() < Duration::from_secs(5) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(output);
    let written = speaker.written();
    assert!(
        written.len() >= 4,
        "the speaker got {} blocks",
        written.len()
    );
    for block in written.iter().take(4) {
        // 960 samples at 16 kHz are 2,880 at 48 kHz, and two channels carry each of them.
        assert_eq!(
            block.len(),
            FRAME_SAMPLES * 3 * 2,
            "the device's own layout"
        );
        assert!(
            block.iter().any(|sample| *sample != 0.0),
            "what the engine sent arrives, not silence"
        );
    }
}

/// A device change rebinds the sink and leaves the channel the engine holds alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_change_rebinds_the_speaker_and_keeps_the_engine_channel() {
    let (_devices, speaker) = fake::install(vec![0.0; 8], 1, RATE, (48_000, 2));
    let (output, tx) = AudioOutput::spawn(None, &FarEnd::new());
    let frame = vec![100_i16; FRAME_SAMPLES];
    let started = Instant::now();
    while speaker.opened_count() < 1 && started.elapsed() < Duration::from_secs(5) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(speaker.opened_count(), 1);
    output.bind(Some("Second speaker".to_owned()));
    let started = Instant::now();
    while speaker.opened_count() < 2 && started.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        speaker.opened()[1].as_deref(),
        Some("Second speaker"),
        "the device the call asked for is the one opened"
    );
    // The very same sender still reaches the new writer, which is the point of a rebind rather
    // than a restart: the engine's codec and stream state are untouched by a device change.
    let before = speaker.written_count();
    let started = Instant::now();
    while speaker.written_count() <= before && started.elapsed() < Duration::from_secs(5) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(output);
    assert!(
        speaker.written_count() > before,
        "the engine's channel survived the device change"
    );
}

/// A device the user picks is validated against what exists, not against the system default.
///
/// A machine whose default microphone is busy — another app holding it, a headset that
/// switched off — still takes a call aimed at a device the user chose. Asking only about the
/// default refused the call before it rang, even though the selected device was right there.
#[test]
fn a_named_device_is_checked_against_what_exists_not_the_default() {
    let listed = vec!["mic-a".to_owned(), "mic-b".to_owned()];
    // A device the user picked is available when it is there, whatever the default is doing.
    assert!(chosen_available(Some("mic-b"), Some(&listed), || false));
    // And refused when the machine really does not have it.
    assert!(!chosen_available(Some("mic-z"), Some(&listed), || true));
    // The default is consulted only when nothing is named.
    assert!(chosen_available(None, Some(&listed), || true));
    assert!(!chosen_available(None, Some(&listed), || false));
    // Discovery that could not run is not an empty machine: the selection stands on it.
    assert!(chosen_available(Some("mic-z"), None, || false));
}

/// A second device selection made before the pump has read the first is not lost.
///
/// The picker can move twice in one stroke — a keyboard-driven list, or an impatient second
/// click — and the stream must end up on the device the picker shows rather than on the one the
/// pump happened to read first. With a capacity-one channel and an ignored `try_send`, the
/// newer selection vanished while `Call::set_microphone` had already published it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_device_selection_is_not_lost_before_the_first_is_read() {
    let (_devices, speaker) = fake::install(vec![0.0; 8], 1, RATE, (RATE, 1));
    // Hold the pump inside its first open long enough for two selections to be sent while it
    // cannot read them.
    speaker.open_pause.store(400, Ordering::Relaxed);
    let (output, _tx) = AudioOutput::spawn(None, &FarEnd::new());
    tokio::time::sleep(Duration::from_millis(80)).await;
    output.bind(Some("First".to_owned()));
    output.bind(Some("Second".to_owned()));
    let started = Instant::now();
    while speaker.opened_count() < 3 && started.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let opened = speaker.opened();
    drop(output);
    assert_eq!(
        opened.last().and_then(|device| device.as_deref()),
        Some("Second"),
        "the last device the user picked is the one in use: {opened:?}"
    );
}

/// A sink that has not played yet is given the start-up window rather than the stall window.
///
/// A suspended device, a Bluetooth headset still connecting, or an audio graph that a new
/// stream has just relinked is slow, not dead. Judging it by the stall clock tore the stream
/// down from under the audio that was about to play and reopened it in a loop, so a call lost
/// its sound to its own recovery while the microphone, the video and the signaling all kept
/// working. This is that regression: a device that comes up after the stall window is never
/// restarted, and everything queued behind it plays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_speaker_that_is_slow_to_start_is_not_restarted() {
    let (_devices, speaker) = fake::install(vec![0.0; 8], 1, RATE, (RATE, 1));
    // Nothing plays yet, which is what a device still coming up looks like.
    speaker.drains.store(false, Ordering::Relaxed);
    let (output, tx) = AudioOutput::spawn(None, &FarEnd::new());
    let frame = vec![100_i16; FRAME_SAMPLES];
    // Well past the stall window that used to decide, and inside the start-up one.
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(900) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    let opens = output.opens.load(Ordering::Relaxed);
    assert_eq!(
        opens, 1,
        "a stream that has not played yet must not be torn down"
    );
    // It comes up, and what is queued behind it plays on the stream that was already there.
    speaker.drains.store(true, Ordering::Relaxed);
    let before = speaker.played_count();
    let started = Instant::now();
    while speaker.played_count() <= before && started.elapsed() < Duration::from_secs(5) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    let (opens, stalls) = (
        output.opens.load(Ordering::Relaxed),
        output.stalls.load(Ordering::Relaxed),
    );
    drop(output);
    assert!(speaker.played_count() > before, "the slow device played");
    assert_eq!(opens, 1, "and it played on the stream it started with");
    assert_eq!(stalls, 0, "a slow start is not a stall");
}

/// A sink that pauses while a new stream relinks this machine's audio graph is left alone.
///
/// This is the reported regression, and it is why the grace window exists: a voice call was
/// playing, the camera came on, the graph relinked every stream on it, and the sink stopped
/// draining for longer than the stall window. The call tore its own player down over that
/// pause, dropped the peer's audio queued behind it, and reopened into the same relink, so the
/// peer went quiet with the picture and the microphone still working. A sink can still move no
/// samples for most of a second after the call says a stream came or went, and it must not be
/// restarted for it: it is the graph, not the device.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relink_does_not_let_the_call_tear_down_its_own_audio() {
    let (_devices, speaker) = fake::install(vec![0.0; 8], 1, RATE, (RATE, 1));
    let (output, tx) = AudioOutput::spawn(None, &FarEnd::new());
    let frame = vec![100_i16; FRAME_SAMPLES];
    let started = Instant::now();
    while speaker.played_count() < 2 && started.elapsed() < Duration::from_secs(5) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(speaker.played_count() >= 2, "the call was playing");
    // The camera opens: the graph relinks and this stream stops draining, well past the stall
    // window that used to decide.
    output.relink();
    speaker.drains.store(false, Ordering::Relaxed);
    let quiet = Instant::now();
    while quiet.elapsed() < Duration::from_millis(900) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    let (opens, stalls) = (
        output.opens.load(Ordering::Relaxed),
        output.stalls.load(Ordering::Relaxed),
    );
    assert_eq!(opens, 1, "a relink must not reopen the sink");
    assert_eq!(stalls, 0, "and it is not a stall");
    // The graph settles and the same stream plays on, with nothing restarted or rebound.
    speaker.drains.store(true, Ordering::Relaxed);
    let before = speaker.played_count();
    let started = Instant::now();
    while speaker.played_count() <= before && started.elapsed() < Duration::from_secs(5) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(output);
    assert!(speaker.played_count() > before, "the call kept its sound");
    assert_eq!(speaker.opened_count(), 1, "on the stream it already had");
}

/// A device that takes frames and never plays one is given up for the system default.
///
/// This is the other half of the same failure: a reopened stream that never plays leaves the
/// call silent for its whole length while every counter that watches the engine says audio is
/// arriving. After three streams that played nothing, the pump stops believing the name it was
/// given rather than retrying it forever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_that_never_plays_is_given_up_for_the_default() {
    let (_devices, speaker) = fake::install(vec![0.0; 8], 1, RATE, (RATE, 1));
    speaker.drains.store(false, Ordering::Relaxed);
    let (output, tx) =
        AudioOutput::spawn(Some("A speaker that is gone".to_owned()), &FarEnd::new());
    let frame = vec![100_i16; FRAME_SAMPLES];
    let started = Instant::now();
    while !speaker.opened().iter().any(Option::is_none)
        && started.elapsed() < Duration::from_secs(20)
    {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    let opened = speaker.opened();
    let restarts = output.restarts.load(Ordering::Relaxed);
    drop(output);
    assert_eq!(
        opened.first().cloned(),
        Some(Some("A speaker that is gone".to_owned())),
        "the selected device was tried first"
    );
    assert_eq!(
        opened.last().cloned(),
        Some(None),
        "and it was given up for the default output: {opened:?}"
    );
    assert!(
        restarts >= UNPLAYED_RESTARTS_BEFORE_DEFAULT,
        "the run of dead streams is counted: {restarts}"
    );
}

/// A sink that was playing and then stopped is restarted on the short clock, which is what the
/// stall window is for: a device that dies mid-call must not hold the peer's voice for seconds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_speaker_that_played_and_then_stopped_is_restarted_quickly() {
    let (_devices, speaker) = fake::install(vec![0.0; 8], 1, RATE, (RATE, 1));
    let (output, tx) = AudioOutput::spawn(None, &FarEnd::new());
    let frame = vec![100_i16; FRAME_SAMPLES];
    let started = Instant::now();
    while speaker.played_count() < 2 && started.elapsed() < Duration::from_secs(5) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(speaker.played_count() >= 2, "the device was playing");
    // It stops taking anything, mid-call.
    speaker.drains.store(false, Ordering::Relaxed);
    let stopped = Instant::now();
    while output.opens.load(Ordering::Relaxed) < 2
        && stopped.elapsed() < Duration::from_millis(1_500)
    {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    let reopened = stopped.elapsed();
    let (opens, stalls) = (
        output.opens.load(Ordering::Relaxed),
        output.stalls.load(Ordering::Relaxed),
    );
    drop(output);
    assert!(
        opens >= 2,
        "a stream that stopped playing is reopened (after {reopened:?})"
    );
    assert_eq!(stalls, 1, "and it is counted as a stall, not a start-up");
    assert!(
        reopened < Duration::from_millis(1_500),
        "on the stall clock, not the start-up one"
    );
}

/// A speaker that never plays anything is still restarted, on the start-up clock, and the call
/// carries on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stuck_speaker_is_restarted_and_the_call_survives() {
    let (_devices, speaker) = fake::install(vec![0.0; 8], 1, RATE, (48_000, 2));
    // A device that takes frames and never plays them: its position never moves.
    speaker.drains.store(false, Ordering::Relaxed);
    let (output, tx) = AudioOutput::spawn(None, &FarEnd::new());
    let frame = vec![100_i16; FRAME_SAMPLES];
    let started = Instant::now();
    while speaker.opened_count() < 2 && started.elapsed() < Duration::from_secs(10) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        speaker.opened_count() >= 2,
        "the stuck stream was reopened, not left holding the call"
    );
    // And the restarted stream plays what the engine sends from here on.
    speaker.drains.store(true, Ordering::Relaxed);
    let before = speaker.played_count();
    let started = Instant::now();
    while speaker.played_count() <= before && started.elapsed() < Duration::from_secs(5) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(output);
    assert!(speaker.played_count() > before, "the call kept playing");
}

/// A stream that lost what it plays (a fatal device error, a reopen in another format, #507)
/// is reopened, though it never stopped draining, and the call plays on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failing_speaker_stream_is_reopened() {
    let (_devices, speaker) = fake::install(vec![0.0; 8], 1, RATE, (48_000, 2));
    let (output, tx) = AudioOutput::spawn(None, &FarEnd::new());
    let frame = vec![100_i16; FRAME_SAMPLES];
    let started = Instant::now();
    while speaker.played_count() == 0 && started.elapsed() < Duration::from_secs(5) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(speaker.opened_count(), 1);
    speaker.failing.store(true, Ordering::Relaxed);
    let started = Instant::now();
    while speaker.opened_count() < 2 && started.elapsed() < Duration::from_secs(5) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    // The fake drains throughout, so nothing but the errors reopened it.
    assert_eq!(speaker.opened_count(), 2, "the failing stream was reopened");
    let before = speaker.played_count();
    let started = Instant::now();
    while speaker.played_count() <= before && started.elapsed() < Duration::from_secs(5) {
        let _ = tx.try_send(frame.clone());
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(output);
    assert!(speaker.played_count() > before, "the call kept playing");
}

/// Opens the machine's own devices and reads real frames from the microphone.
/// `cargo test --lib -- --ignored --nocapture call_audio::tests::hardware`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "opens this machine's real devices"]
async fn hardware_opens_the_microphone_and_the_speaker() {
    let microphones = microphones();
    let speakers = speakers();
    eprintln!("microphones: {microphones:#?}");
    eprintln!("speakers: {speakers:#?}");
    eprintln!("unavailable: {:?}", unavailable(None, None));

    // The default device first, then every device by name, so a machine whose default input
    // is silent still says which microphone a call should be pointed at.
    let choices =
        std::iter::once(None).chain(microphones.iter().map(|(id, _)| Some(id.clone())));
    let mut tried: Vec<(Option<String>, usize)> = Vec::new();
    for target in choices {
        let (input, frames) = AudioInput::spawn(target.clone(), &FarEnd::new());
        let started = Instant::now();
        let mut heard = 0;
        while started.elapsed() < Duration::from_millis(600) {
            match frames.try_recv() {
                Ok(frame) => {
                    assert_eq!(frame.len(), FRAME_SAMPLES, "the engine's frame size");
                    heard += 1;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        drop(input);
        eprintln!("{target:?}: {heard} frames in 600 ms");
        tried.push((target, heard));
    }
    assert!(
        tried.iter().any(|(_, heard)| *heard > 0),
        "no microphone delivered a frame: {tried:?}"
    );

    // The speaker side: send a second of silence through the engine's own channel and check
    // the writer took it on the default output rather than falling back to another device.
    let (output, frames) = AudioOutput::spawn(None, &FarEnd::new());
    for _ in 0..16 {
        frames
            .send(vec![0_i16; FRAME_SAMPLES])
            .await
            .expect("the speaker pump is alive");
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        output.fell_back.try_recv().is_err(),
        "the default output accepted the frames"
    );
    drop(output);
    eprintln!("the speaker took 16 frames without falling back");
}
