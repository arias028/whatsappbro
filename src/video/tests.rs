use super::*;

use super::*;

const SAMPLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/video/sample.mp4"
);

fn collect(path: &Path, from: Duration) -> Vec<Delivery> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1024);
    let outcome = decode(path, from, MAX_SIDE, &sender, &Waker::default());
    if let Err(reason) = outcome {
        sender.send(Delivery::Unsupported(reason)).unwrap();
    }
    drop(sender);
    receiver.into_iter().collect()
}

fn times(deliveries: &[Delivery]) -> Vec<Duration> {
    deliveries
        .iter()
        .filter_map(|delivery| match delivery {
            Delivery::Frame(at, _) => Some(*at),
            _ => None,
        })
        .collect()
}

#[test]
fn attaching_a_window_reuploads_the_current_video_frame() {
    let old_ctx = egui::Context::default();
    let mut player = Player::new(Waker::default());
    player.silence();
    player.toggle("clip", Path::new(SAMPLE));
    let image = ColorImage::example();
    player
        .session
        .as_mut()
        .unwrap()
        .show(&old_ctx, image.clone());
    let new_ctx = egui::Context::default();
    player.attach(&new_ctx);
    let session = player.session.as_ref().unwrap();
    let texture = session.texture.as_ref().expect("frame reuploaded");
    assert_eq!(texture.size(), image.size);
    assert_eq!(session.last_frame.as_deref(), Some(&image));
    assert!(new_ctx.tex_manager().read().meta(texture.id()).is_some());
}

#[test]
fn a_video_plays_to_the_end_and_returns_to_its_poster() {
    let ctx = egui::Context::default();
    let mut player = Player::new(Waker::default());
    player.silence();
    let path = Path::new(SAMPLE);
    player.toggle("clip", path);
    assert_eq!(player.status("clip").unwrap().state, State::Loading);
    assert!(player.status("other").is_none());
    let started = Instant::now();
    let mut shown = Vec::new();
    while player.message().is_some() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "never finished"
        );
        player.saw("clip");
        assert_eq!(player.poll(&ctx), None);
        if let Some(status) = player.status("clip")
            && status.state == State::Playing
        {
            assert_eq!(status.total, Duration::from_secs(3));
            assert!(status.frame.is_some());
            shown.push(status.position);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // It ran in real time, not all at once.
    assert!(started.elapsed() >= Duration::from_millis(2900));
    assert!(shown.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(shown.last().unwrap() >= &Duration::from_millis(2800));
}

#[test]
fn pausing_holds_the_position_and_an_unseen_video_pauses() {
    let ctx = egui::Context::default();
    let mut player = Player::new(Waker::default());
    player.silence();
    let path = Path::new(SAMPLE);
    player.toggle("clip", path);
    let wait_for = |player: &mut Player, state: State| {
        let started = Instant::now();
        while player.status("clip").unwrap().state != state {
            assert!(started.elapsed() < Duration::from_secs(5));
            player.saw("clip");
            player.poll(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait_for(&mut player, State::Playing);
    std::thread::sleep(Duration::from_millis(200));
    player.toggle("clip", path);
    let paused = player.status("clip").unwrap();
    assert_eq!(paused.state, State::Paused);
    std::thread::sleep(Duration::from_millis(100));
    player.poll(&ctx);
    assert_eq!(player.status("clip").unwrap().position, paused.position);
    // Seeking while paused shows the new place and stays paused.
    player.seek("clip", 0.5);
    wait_for(&mut player, State::Paused);
    assert_eq!(
        player.status("clip").unwrap().position,
        Duration::from_millis(1500)
    );
    player.toggle("clip", path);
    wait_for(&mut player, State::Playing);
    // Nobody draws it for a while: it pauses.
    player
        .seen
        .set(Instant::now() - UNSEEN - Duration::from_millis(1));
    player.poll(&ctx);
    assert_eq!(player.status("clip").unwrap().state, State::Paused);
    player.stop();
    assert!(player.message().is_none());
}

/// Covering the window asks for larger frames. A playing video does not
/// stop for them: it stays playing, its clock runs on, and the larger
/// decoder takes over on its own.
#[test]
fn changing_size_does_not_interrupt_a_playing_video() {
    let ctx = egui::Context::default();
    let mut player = Player::new(Waker::default());
    player.silence();
    let path = Path::new(SAMPLE);
    player.toggle("clip", path);
    let step = |player: &mut Player| {
        player.saw("clip");
        player.poll(&ctx);
        std::thread::sleep(Duration::from_millis(10));
    };
    let started = Instant::now();
    while player.status("clip").unwrap().state != State::Playing {
        assert!(started.elapsed() < Duration::from_secs(5));
        step(&mut player);
    }
    let before = player.status("clip").unwrap().position;
    player.set_expanded(true);
    assert_eq!(player.side(), EXPANDED_SIDE);
    assert!(player.resizing());
    assert_eq!(player.status("clip").unwrap().state, State::Playing);
    let started = Instant::now();
    while player.resizing() {
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "never took over"
        );
        // Not once does it fall back to loading.
        assert_eq!(player.status("clip").unwrap().state, State::Playing);
        step(&mut player);
    }
    let after = player.status("clip").unwrap();
    assert_eq!(after.state, State::Playing);
    assert!(after.position >= before + LEAD);
    assert_eq!(player.session.as_ref().unwrap().side, EXPANDED_SIDE);

    // Back again before the larger frames are even wanted elsewhere.
    player.set_expanded(false);
    player.set_expanded(true);
    assert!(
        !player.resizing(),
        "the size still playing needs no new decoder"
    );

    // Paused, there is nothing to interrupt: it decodes again in place.
    player.toggle("clip", path);
    let paused = player.status("clip").unwrap().position;
    player.set_expanded(false);
    assert!(!player.resizing());
    let started = Instant::now();
    while player.status("clip").unwrap().state != State::Paused {
        assert!(started.elapsed() < Duration::from_secs(5));
        step(&mut player);
    }
    assert_eq!(player.status("clip").unwrap().position, paused);
}

#[test]
fn an_unreadable_video_goes_to_the_system_player() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clip.mp4");
    std::fs::write(&path, b"not really a video").unwrap();
    let ctx = egui::Context::default();
    let mut player = Player::new(Waker::default());
    player.silence();
    player.toggle("clip", &path);
    let started = Instant::now();
    let notice = loop {
        assert!(started.elapsed() < Duration::from_secs(5));
        if let Some(notice) = player.poll(&ctx) {
            break notice;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(notice, Notice::Unsupported(path));
    assert!(player.message().is_none());
}

/// What a silent video's log line names about its sound track.
#[test]
fn the_sound_track_is_named_by_codec_and_profile() {
    assert_eq!(sound_codec(Path::new(SAMPLE)).as_deref(), Some("aac (LC)"));
    let directory = tempfile::tempdir().unwrap();
    let unreadable = directory.path().join("clip.mp4");
    std::fs::write(&unreadable, b"not a video").unwrap();
    assert_eq!(sound_codec(&unreadable), None);
}

#[test]
fn clock_runs_faster_at_a_higher_speed_without_a_jump() {
    let start = Instant::now();
    let mut clock = Clock::default();
    clock.resume(start);
    let second = start + Duration::from_secs(1);
    clock.set_speed(2.0, second);
    assert_eq!(clock.position(second), Duration::from_secs(1));
    assert_eq!(
        clock.position(second + Duration::from_secs(2)),
        Duration::from_secs(5)
    );
    clock.set_speed(1.0, second + Duration::from_secs(2));
    assert_eq!(
        clock.position(second + Duration::from_secs(3)),
        Duration::from_secs(6)
    );
}

#[test]
fn the_sound_at_2x_lasts_half_as_long_in_every_channel() {
    let track = sound_decoder(Path::new(SAMPLE), Duration::ZERO).unwrap();
    let channels = rodio::Source::channels(&track);
    let plain = track.count();
    let track = sound_decoder(Path::new(SAMPLE), Duration::ZERO).unwrap();
    let stretched = Stretched::new(track, 2.0);
    // The channels the track has, not a mono downmix.
    assert_eq!(rodio::Source::channels(&stretched), channels);
    let rate = rodio::Source::sample_rate(&stretched);
    let total = rodio::Source::total_duration(&stretched).unwrap();
    let samples = stretched.count();
    assert_eq!(samples % usize::from(channels.get()), 0);
    let frames = |samples: usize| samples / usize::from(channels.get());
    // The clip's sound, in half the time, to the frame.
    assert!(frames(samples).abs_diff(frames(plain).div_ceil(2)) <= 1);
    let seconds = frames(samples) as f64 / f64::from(rate.get());
    assert!(
        (seconds - total.as_secs_f64()).abs() < 0.1,
        "got {seconds} s"
    );
}

#[test]
fn sped_up_sound_reports_the_video_time_it_reached() {
    // A second heard at 2x from the 3 s mark is the 5 s mark, and the
    // clock that follows it stays put.
    let base = Duration::from_secs(3);
    assert_eq!(
        sound_position(base, Duration::from_secs(1), 2.0),
        Duration::from_secs(5)
    );
    assert_eq!(
        sound_position(base, Duration::from_secs(2), 1.5),
        Duration::from_secs(6)
    );
    let start = Instant::now();
    let mut clock = Clock::default();
    clock.seek(base, start);
    clock.resume(start);
    clock.set_speed(2.0, start);
    let later = start + Duration::from_secs(1);
    clock.follow(sound_position(base, Duration::from_secs(1), 2.0), later);
    assert_eq!(clock.position(later), Duration::from_secs(5));
}

#[test]
fn clock_runs_pauses_and_seeks() {
    let start = Instant::now();
    let later = |ms| start + Duration::from_millis(ms);
    let mut clock = Clock::default();
    assert_eq!(clock.position(later(500)), Duration::ZERO);
    clock.resume(start);
    assert_eq!(clock.position(later(500)), Duration::from_millis(500));
    clock.pause(later(500));
    assert_eq!(clock.position(later(900)), Duration::from_millis(500));
    clock.seek(Duration::from_secs(2), later(900));
    assert!(!clock.running());
    assert_eq!(clock.position(later(1000)), Duration::from_secs(2));
    clock.resume(later(1000));
    assert_eq!(clock.position(later(1250)), Duration::from_millis(2250));
}

#[test]
fn clock_follows_the_sound_only_past_the_drift() {
    let start = Instant::now();
    let mut clock = Clock::default();
    clock.resume(start);
    let now = start + Duration::from_millis(1000);
    clock.follow(Duration::from_millis(1030), now);
    assert_eq!(clock.position(now), Duration::from_millis(1000));
    // A late device start leaves the sound well behind: wait for it.
    clock.follow(Duration::from_millis(800), now);
    assert_eq!(clock.position(now), Duration::from_millis(800));
    assert_eq!(
        clock.position(now + Duration::from_millis(100)),
        Duration::from_millis(900)
    );
}

#[test]
fn due_frames_skip_to_the_newest() {
    let ms = Duration::from_millis;
    let mut queue: VecDeque<(Duration, u32)> =
        [(ms(0), 0), (ms(40), 1), (ms(80), 2), (ms(120), 3)].into();
    assert_eq!(take_due(&mut queue, ms(10)), Some(0));
    assert_eq!(take_due(&mut queue, ms(20)), None);
    assert_eq!(take_due(&mut queue, ms(100)), Some(2));
    assert_eq!(queue.len(), 1);
}

#[test]
fn square_uv_crops_the_middle() {
    let wide = square_uv(1280.0, 720.0);
    assert!((wide.min.x - 0.21875).abs() < 1e-5);
    assert!((wide.max.x - 0.78125).abs() < 1e-5);
    assert_eq!((wide.min.y, wide.max.y), (0.0, 1.0));
    let tall = square_uv(480.0, 640.0);
    assert_eq!((tall.min.x, tall.max.x), (0.0, 1.0));
    assert!((tall.min.y - 0.125).abs() < 1e-5);
    let square = square_uv(400.0, 400.0);
    assert_eq!(
        square,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0))
    );
}

#[test]
fn arc_runs_clockwise_from_the_top() {
    let center = egui::pos2(100.0, 100.0);
    let quarter = arc(center, 50.0, 0.25);
    let first = quarter[0];
    let last = *quarter.last().unwrap();
    assert!((first - egui::pos2(100.0, 50.0)).length() < 1e-3);
    assert!((last - egui::pos2(150.0, 100.0)).length() < 1e-3);
    assert!(
        quarter
            .iter()
            .all(|point| ((*point - center).length() - 50.0).abs() < 1e-3)
    );
    let full = arc(center, 50.0, 1.0);
    assert!((*full.last().unwrap() - full[0]).length() < 1e-3);
}

#[test]
fn timeline_starts_at_the_keyframe_before_a_seek() {
    let timeline = Timeline {
        timescale: 1000,
        starts: (0..30).map(|index| index * 100).collect(),
        sync: vec![1, 11, 21],
        shift: 0,
    };
    assert_eq!(timeline.first_sample(Duration::ZERO), 1);
    assert_eq!(timeline.first_sample(Duration::from_millis(950)), 1);
    assert_eq!(timeline.first_sample(Duration::from_millis(1000)), 11);
    assert_eq!(timeline.first_sample(Duration::from_millis(2500)), 21);
    let all_sync = Timeline {
        sync: Vec::new(),
        ..timeline
    };
    assert_eq!(all_sync.first_sample(Duration::from_millis(1250)), 13);
}

#[test]
fn edit_list_shift_moves_presentation_times() {
    let timeline = Timeline {
        timescale: 15_360,
        starts: Vec::new(),
        sync: Vec::new(),
        shift: 2048,
    };
    assert_eq!(timeline.time(2048), Duration::ZERO);
    assert_eq!(timeline.time(2048 + 15_360), Duration::from_secs(1));
    assert_eq!(timeline.time(0), Duration::ZERO);
    assert_eq!(timeline.ticks(Duration::from_secs(1)), 2048 + 15_360);
}

#[test]
fn reorder_hands_back_display_order() {
    let mut order = Reorder::default();
    for time in [0, 3, 1, 2] {
        order.push(time);
    }
    assert_eq!(
        std::iter::from_fn(|| order.pop()).collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
}

#[test]
fn quarter_turns_follow_the_track_matrix() {
    assert_eq!(quarter_turns(0x10000, 0, 0, 0x10000), 0);
    assert_eq!(quarter_turns(0, 0x10000, -0x10000, 0), 1);
    assert_eq!(quarter_turns(-0x10000, 0, 0, -0x10000), 2);
    assert_eq!(quarter_turns(0, -0x10000, 0x10000, 0), 3);
}

#[test]
fn fitted_keeps_the_aspect_ratio() {
    assert_eq!(fitted(320, 180, 720), (320, 180));
    assert_eq!(fitted(1920, 1080, 720), (720, 405));
    assert_eq!(fitted(1080, 1920, 720), (405, 720));
}

#[test]
fn sample_video_decodes_in_display_order() {
    let deliveries = collect(Path::new(SAMPLE), Duration::ZERO);
    assert!(matches!(
        deliveries.first(),
        Some(Delivery::Length(length)) if *length == Duration::from_secs(3)
    ));
    let times = times(&deliveries);
    // 3 seconds at 15 frames a second, starting at zero despite the
    // B-frame delay the edit list removes.
    assert_eq!(times.len(), 45);
    assert_eq!(times[0], Duration::ZERO);
    assert!(times.windows(2).all(|pair| pair[0] < pair[1]));
    let Some(Delivery::Frame(_, image)) = deliveries.get(1) else {
        panic!("expected a frame");
    };
    assert_eq!(image.size, [320, 180]);
}

#[test]
fn seeking_starts_near_the_target() {
    let from = Duration::from_millis(1500);
    let times = times(&collect(Path::new(SAMPLE), from));
    // The frame shown at the target, then every later one.
    assert_eq!(times[0], from);
    assert!(times[1] > from);
    // The held frame, then 1.53 s to 2.93 s at 15 frames a second.
    assert_eq!(times.len(), 23);
}

#[test]
fn other_files_are_reported_unsupported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clip.mp4");
    std::fs::write(&path, b"not really a video").unwrap();
    let deliveries = collect(&path, Duration::ZERO);
    assert!(matches!(deliveries.last(), Some(Delivery::Unsupported(_))));
}

#[test]
fn conversion_scales_and_turns_the_picture() {
    // Four by two: a dark left half and a white right half, neutral colour.
    let y = [16, 16, 235, 235, 16, 16, 235, 235];
    let chroma = [128, 128];
    let planes = Planes {
        y: &y,
        u: &chroma,
        v: &chroma,
        strides: (4, 2, 2),
        size: (4, 2),
    };
    let black = egui::Color32::from_rgb(0, 0, 0);
    let white = egui::Color32::from_rgb(255, 255, 255);
    let full = convert(&planes, (4, 2), 0);
    assert_eq!(full.size, [4, 2]);
    assert_eq!(full.pixels[..4], [black, black, white, white]);
    let half = convert(&planes, (2, 1), 0);
    assert_eq!(half.pixels, [black, white]);
    // A quarter turn clockwise puts the left half on top.
    let turned = convert(&planes, (2, 1), 1);
    assert_eq!(turned.size, [1, 2]);
    assert_eq!(turned.pixels, [black, white]);
    let upside_down = convert(&planes, (2, 1), 2);
    assert_eq!(upside_down.pixels, [white, black]);
    let back = convert(&planes, (2, 1), 3);
    assert_eq!(back.pixels, [white, black]);
}

#[test]
fn a_peer_orientation_turns_the_picture_upright() {
    // The low two bits are the rotation; the keyframe flag rides in a higher bit.
    assert_eq!(orientation_turns(0), 0);
    assert_eq!(orientation_turns(1), 3);
    assert_eq!(orientation_turns(2), 2);
    assert_eq!(orientation_turns(3), 1);
    assert_eq!(orientation_turns(0x08 | 1), 3);

    // A four by two picture, dark on the left. A peer whose device orientation is one quarter
    // turn counter-clockwise has sent it rotated, so it must be turned back the same amount:
    // the picture comes out portrait, two wide by four tall, with the half that was on the
    // right now on top.
    let y = [16, 16, 235, 235, 16, 16, 235, 235];
    let chroma = [128, 128];
    let planes = Planes {
        y: &y,
        u: &chroma,
        v: &chroma,
        strides: (4, 2, 2),
        size: (4, 2),
    };
    let black = egui::Color32::from_rgb(0, 0, 0);
    let white = egui::Color32::from_rgb(255, 255, 255);
    let upright = convert(&planes, (4, 2), orientation_turns(1));
    assert_eq!(
        upright.size,
        [2, 4],
        "the sides swap, so a portrait stays portrait"
    );
    assert_eq!(
        upright.pixels,
        [white, white, white, white, black, black, black, black]
    );
    // An upright frame is left alone, and a half turn swaps the halves without reshaping.
    let alone = convert(&planes, (4, 2), orientation_turns(0));
    assert_eq!(alone.size, [4, 2]);
    assert_eq!(alone.pixels[..4], [black, black, white, white]);
    let halves = convert(&planes, (4, 2), orientation_turns(2));
    assert_eq!(halves.size, [4, 2]);
    assert_eq!(halves.pixels[..4], [white, white, black, black]);
}

#[test]
fn primaries_convert_to_their_colours() {
    let near = |a: egui::Color32, b: [u8; 3]| {
        a.r().abs_diff(b[0]) <= 2 && a.g().abs_diff(b[1]) <= 2 && a.b().abs_diff(b[2]) <= 2
    };
    // Limited-range BT.601 red, green, and blue.
    assert!(near(rgb(81, 90, 240), [255, 0, 0]));
    assert!(near(rgb(145, 54, 34), [0, 255, 0]));
    assert!(near(rgb(41, 240, 110), [0, 0, 255]));
}

#[test]
fn sample_video_has_decodable_sound() {
    let mut decoder = sound_decoder(Path::new(SAMPLE), Duration::ZERO).unwrap();
    assert!(decoder.by_ref().take(1000).count() == 1000);
    let seeked = sound_decoder(Path::new(SAMPLE), Duration::from_secs(1)).unwrap();
    assert!(seeked.count() > 0);
}

#[test]
fn sample_video_plays_its_whole_sound() {
    let mut decoder = sound_decoder(Path::new(SAMPLE), Duration::ZERO).unwrap();
    let rate = rodio::Source::sample_rate(&decoder).get();
    let channels = usize::from(rodio::Source::channels(&decoder).get());
    let frames = decoder.by_ref().count() / channels;
    let sound = Duration::from_secs_f64(frames as f64 / f64::from(rate));
    // The clip lasts three seconds and its sound track lasts as long. A
    // decoder that stops at the first packet of another track leaves a
    // tenth of a second, which the listener hears as silence.
    assert!(
        sound > Duration::from_millis(2900),
        "the sound of a three second clip should last about three seconds, not {sound:?}"
    );
}

/// WhatsApp's videos carry a custom SLConfigDescriptor (`predefined`
/// 0x00) in their `esds`, which symphonia 0.5's MP4 reader refuses, so
/// every one played silently (#265). The sample with that byte changed
/// stands in for them.
#[test]
fn a_video_with_a_custom_sl_config_plays_its_sound() {
    let mut bytes = std::fs::read(SAMPLE).unwrap();
    let sl_config = [0x06, 0x80, 0x80, 0x80, 0x01, 0x02];
    let at = bytes
        .windows(sl_config.len())
        .position(|window| window == sl_config)
        .expect("the sample's SLConfigDescriptor");
    bytes[at + sl_config.len() - 1] = 0x00;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("whatsapp.mp4");
    std::fs::write(&path, bytes).unwrap();

    let mut decoder = sound_decoder(&path, Duration::ZERO).expect("the sound opens");
    let rate = rodio::Source::sample_rate(&decoder).get();
    let channels = usize::from(rodio::Source::channels(&decoder).get());
    let frames = decoder.by_ref().count() / channels;
    let sound = Duration::from_secs_f64(frames as f64 / f64::from(rate));
    assert!(sound > Duration::from_millis(2900), "got {sound:?}");
}

/// A video whose sound declares HE-AAC (object type 5) plays its AAC-LC
/// core, as rodio's own reader would, instead of staying silent.
#[test]
fn an_he_aac_sound_track_plays_its_core() {
    let mut bytes = std::fs::read(SAMPLE).unwrap();
    // The sample's AudioSpecificConfig opens with 0x13 0x88: AAC-LC,
    // 22.05 kHz, mono. 0x2B keeps the frequency bits and names SBR.
    let config = [0x05, 0x80, 0x80, 0x80, 0x05, 0x13, 0x88];
    let at = bytes
        .windows(config.len())
        .position(|window| window == config)
        .expect("the sample's AudioSpecificConfig");
    bytes[at + 5] = 0x2B;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("he-aac.mp4");
    std::fs::write(&path, bytes).unwrap();

    let mut decoder = sound_decoder(&path, Duration::ZERO).expect("the sound opens");
    let rate = rodio::Source::sample_rate(&decoder).get();
    let channels = usize::from(rodio::Source::channels(&decoder).get());
    let frames = decoder.by_ref().count() / channels;
    let sound = Duration::from_secs_f64(frames as f64 / f64::from(rate));
    assert!(sound > Duration::from_millis(2900), "got {sound:?}");
}

#[test]
fn the_sound_seeks_to_where_the_video_starts() {
    let whole = sound_decoder(Path::new(SAMPLE), Duration::ZERO).unwrap();
    let rate = f64::from(rodio::Source::sample_rate(&whole).get());
    let channels = usize::from(rodio::Source::channels(&whole).get());
    let whole = whole.count() / channels;
    let rest = sound_decoder(Path::new(SAMPLE), Duration::from_secs(1))
        .unwrap()
        .count()
        / channels;
    // Starting a second in leaves a second less, to within a packet.
    let missing = (whole - rest) as f64 / rate;
    assert!(
        (missing - 1.0).abs() < 0.05,
        "a second in left {missing} s less"
    );
}
