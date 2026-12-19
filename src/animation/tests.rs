use super::*;

#[cfg(test)]
mod tests {
    #[test]
    fn clipped_animation_does_not_decode_or_schedule_frames() {
        let ctx = egui::Context::default();
        let path = std::path::Path::new("offscreen.gif");
        let mut delay = Duration::ZERO;
        for index in 0..4 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(index as f64),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(200.0, 200.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let rect =
                        egui::Rect::from_min_size(egui::pos2(0.0, 1000.0), egui::vec2(50.0, 50.0));
                    assert!(matches!(
                        super::frame(ui, path, rect, true),
                        super::Frame::Pending
                    ));
                },
            );
            delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            output.textures_delta.clear();
        }
        assert!(super::cache(&ctx).0.lock().unwrap().entries.is_empty());
        assert!(
            delay > Duration::from_secs(1),
            "offscreen media requested {delay:?}"
        );
    }

    use super::*;

    #[test]
    fn small_posters_keep_their_original_dimensions() {
        let dir = tempfile::tempdir().unwrap();
        for extension in ["jpg", "png", "webp"] {
            let path = dir.path().join(format!("small.{extension}"));
            image::RgbImage::from_pixel(64, 48, image::Rgb([80, 120, 180]))
                .save(&path)
                .unwrap();
            assert_eq!(decode(&path, 1).unwrap().frames[0].0.size, [64, 48]);
        }
        let path = dir.path().join("animated.webp");
        let mut encoder = webp_animation::Encoder::new((64, 48)).unwrap();
        for (index, shade) in [40, 200].into_iter().enumerate() {
            let frame = image::RgbaImage::from_pixel(64, 48, image::Rgba([shade, 0, 0, 255]));
            encoder.add_frame(&frame, index as i32 * 100).unwrap();
        }
        std::fs::write(&path, &*encoder.finalize(200).unwrap()).unwrap();
        assert_eq!(decode(&path, 1).unwrap().frames[0].0.size, [64, 48]);
    }

    /// Tall animated posters stay bounded while playback retains its previous resolution.
    #[test]
    fn animated_webp_posters_bound_both_sides_without_shrinking_playback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tall.webp");
        let mut encoder = webp_animation::Encoder::new((320, 4096)).unwrap();
        for (index, shade) in [40, 200].into_iter().enumerate() {
            let frame = image::RgbaImage::from_pixel(320, 4096, image::Rgba([shade, 0, 0, 255]));
            encoder.add_frame(&frame, index as i32 * 100).unwrap();
        }
        std::fs::write(&path, &*encoder.finalize(200).unwrap()).unwrap();
        let poster = decode(&path, 1).unwrap();
        assert_eq!(poster.frames.len(), 1);
        let size = poster.frames[0].0.size;
        assert!(size.into_iter().all(|side| side <= MAX_WIDTH as usize));
        assert!((size[0] as f32 / size[1] as f32 - 320.0 / 4096.0).abs() < 0.005);
        let playback = decode(&path, MAX_FRAMES).unwrap();
        assert_eq!(playback.frames.len(), 2);
        assert_eq!(playback.frames[0].0.size, [320, 4096]);
        assert_eq!(poster.frames[0].1, playback.frames[0].1);
    }

    /// JPEG orientation rotates the poster's pixels, not just its reported dimensions.
    #[test]
    fn downloaded_jpeg_poster_applies_exif_orientation() {
        use image::ImageEncoder;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rotated.jpg");
        let image = image::RgbImage::from_fn(800, 400, |x, _| {
            image::Rgb(if x < 400 {
                [240, 10, 10]
            } else {
                [10, 10, 240]
            })
        });
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95);
        // Little-endian TIFF IFD: one SHORT Orientation entry, value 6 (90 degrees clockwise).
        encoder
            .set_exif_metadata(vec![
                0x49, 0x49, 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0,
                0, 0,
            ])
            .unwrap();
        encoder
            .encode(&image, 800, 400, image::ExtendedColorType::Rgb8)
            .unwrap();
        std::fs::write(&path, bytes).unwrap();
        let decoded = decode(&path, 1).unwrap();
        let poster = &decoded.frames[0].0;
        assert_eq!(poster.size, [160, 320]);
        let top = poster.pixels[80 * 160 + 80];
        let bottom = poster.pixels[240 * 160 + 80];
        assert!(top.r() > 200 && top.b() < 30, "red rotates to the top");
        assert!(
            bottom.b() > 200 && bottom.r() < 30,
            "blue rotates to the bottom"
        );
    }

    /// Oversized PNG and animated WebP headers fail the limit check before pixel decoding.
    #[test]
    fn oversized_poster_sources_are_rejected_before_decoding() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("huge.png");
        image::RgbImage::from_pixel(8, 8, image::Rgb([80, 120, 180]))
            .save(&png)
            .unwrap();
        let mut bytes = std::fs::read(&png).unwrap();
        bytes[16..20].copy_from_slice(&10_000_u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&10_000_u32.to_be_bytes());
        let mut crc = u32::MAX;
        for byte in &bytes[12..29] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ ((crc & 1).wrapping_neg() & 0xedb8_8320);
            }
        }
        bytes[29..33].copy_from_slice(&(!crc).to_be_bytes());
        std::fs::write(&png, &bytes).unwrap();
        let webp = animated_webp(dir.path(), "huge.webp", 2);
        let mut webp_bytes = std::fs::read(&webp).unwrap();
        assert_eq!(&webp_bytes[12..16], b"VP8X");
        for start in [24, 27] {
            webp_bytes[start..start + 3].copy_from_slice(&9_999_u32.to_le_bytes()[..3]);
        }
        std::fs::write(&webp, &webp_bytes).unwrap();
        for encoded in [&bytes, &webp_bytes] {
            let dimensions = image::ImageReader::new(std::io::Cursor::new(encoded))
                .with_guessed_format()
                .unwrap()
                .into_dimensions()
                .unwrap();
            assert_eq!(dimensions, (10_000, 10_000), "a valid oversized header");
            assert!(
                matches!(
                    image_reader(encoded).unwrap().into_decoder(),
                    Err(image::ImageError::Limits(_))
                ),
                "rejected by limits before decoding pixels"
            );
        }
        assert!(decode_still(&png).is_none());
        assert!(decode_webp(&webp, 1).is_none());
        let oversized_file = dir.path().join("too-many-bytes.png");
        std::fs::File::create(&oversized_file)
            .unwrap()
            .set_len(MAX_IMAGE_BYTES + 1)
            .unwrap();
        assert!(image_source(&oversized_file).is_none());
    }

    #[test]
    fn downloaded_photos_have_small_idle_posters() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths = Vec::new();
        for (extension, width, height) in [("jpg", 900, 300), ("png", 300, 900), ("webp", 900, 900)]
        {
            let path = dir.path().join(format!("photo.{extension}"));
            image::RgbImage::from_pixel(width, height, image::Rgb([80, 120, 180]))
                .save(&path)
                .unwrap();
            paths.push(path);
        }
        let ctx = egui::Context::default();
        settle(&ctx, &paths, false);
        for shown in draw_all(&ctx, &paths, false) {
            let Frame::Ready(texture) = shown else {
                panic!("a photo poster")
            };
            assert!(
                texture
                    .size()
                    .into_iter()
                    .all(|side| side <= MAX_WIDTH as usize)
            );
        }
        let cache = cache(&ctx);
        let cached = cache.0.lock().unwrap();
        for path in &paths {
            let Some(Entry::Ready(playing)) = cached.entries.get(path) else {
                panic!("cached poster")
            };
            assert_eq!(playing.frames.len(), 1);
            assert!(!playing.animating, "a thumbnail never starts playback");
        }
        assert!(decode_still(&dir.path().join("missing.jpg")).is_none());
    }

    /// A video being sent gets its picture, size, and length from its bytes.
    #[test]
    fn a_video_says_its_size_and_length_and_shows_a_frame() {
        let bytes = include_bytes!("../../tests/fixtures/video/sample.mp4");
        let poster = poster(bytes).expect("an MP4");
        assert_eq!((poster.width, poster.height, poster.seconds), (320, 180, 3));
        let picture = poster.picture.expect("H.264 decodes in-process");
        assert_eq!(picture.width() * 180, picture.height() * 320);
        // Bars of colour, not a blank frame.
        let first = picture.get_pixel(4, picture.height() / 2);
        let last = picture.get_pixel(picture.width() - 4, picture.height() / 2);
        assert_ne!(first, last);
        assert!(super::poster(b"not a video").is_none());
    }

    /// Some encoders put the pixel aspect box before the decoder's
    /// configuration in the sample entry; such a video still opens.
    #[test]
    fn a_video_with_its_aspect_box_first_still_opens() {
        let bytes = include_bytes!("../../tests/fixtures/video/sample.mp4");
        let find = |name: &[u8]| {
            bytes
                .windows(4)
                .position(|window| window == name)
                .expect("the box")
                - 4
        };
        let size = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let (avcc, pasp) = (find(b"avcC"), find(b"pasp"));
        assert_eq!(avcc + size(avcc), pasp, "the fixture has them side by side");
        let end = pasp + size(pasp);
        // Swapping two neighbours changes no size or offset around them.
        let mut swapped = bytes.to_vec();
        swapped[avcc..end].copy_from_slice(&[&bytes[pasp..end], &bytes[avcc..pasp]].concat());
        let poster = poster(&swapped).expect("an MP4");
        assert_eq!((poster.width, poster.height), (320, 180));
        assert!(poster.picture.is_some(), "it decodes");
    }

    /// Verifies animated WebP frame disposal.
    #[test]
    fn a_moving_subject_leaves_no_trace_behind() {
        use webp_animation::prelude::*;
        let side = 64u32;
        let square = |x0: u32, y0: u32, color: [u8; 4]| {
            let mut frame = vec![0u8; (side * side * 4) as usize];
            for y in y0..y0 + 16 {
                for x in x0..x0 + 16 {
                    let at = ((y * side + x) * 4) as usize;
                    frame[at..at + 4].copy_from_slice(&color);
                }
            }
            frame
        };
        let mut encoder = Encoder::new((side, side)).expect("encoder");
        encoder
            .add_frame(&square(0, 0, [255, 0, 0, 255]), 0)
            .expect("frame");
        encoder
            .add_frame(&square(40, 40, [0, 255, 0, 255]), 100)
            .expect("frame");
        let webp = encoder.finalize(200).expect("finalizes");
        let dir = std::env::temp_dir().join(format!("whatsappbro-ghost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("moving.webp");
        std::fs::write(&path, &webp).expect("writes");
        let decoded = decode(&path, MAX_FRAMES).expect("decodes");
        assert_eq!(decoded.frames.len(), 2);
        let second = &decoded.frames[1].0;
        let old = second.pixels[8 * second.width() + 8];
        assert_eq!(old.a(), 0, "the first frame's square is gone: {old:?}");
        let new = second.pixels[48 * second.width() + 48];
        assert!(new.a() > 200, "the second frame's square shows: {new:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn animated_webp_decodes_into_frames() {
        // Two frames 100 ms apart.
        let dir = std::env::temp_dir().join(format!("whatsappbro-anim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("two.gif");
        {
            let file = std::fs::File::create(&path).expect("file");
            let mut encoder = image::codecs::gif::GifEncoder::new(file);
            encoder
                .set_repeat(image::codecs::gif::Repeat::Infinite)
                .expect("repeat");
            for shade in [40u8, 200u8] {
                let frame = image::Frame::from_parts(
                    image::RgbaImage::from_pixel(8, 8, image::Rgba([shade, shade, shade, 255])),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(100, 1),
                );
                encoder.encode_frame(frame).expect("frame");
            }
        }
        let decoded = decode(&path, MAX_FRAMES).expect("decodes");
        assert_eq!(decoded.frames.len(), 2);
        assert_eq!(decoded.frames[0].1, Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_variable_duration_mp4_with_b_frames_keeps_its_timing() {
        if !can_play_video() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("whatsappbro-mp4-vfr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("variable.mp4");
        let made = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=3:size=64x48:rate=10",
                "-vf",
                "select='not(eq(mod(n,6),2))*not(eq(mod(n,6),4))*not(eq(mod(n,6),5))'",
                "-fps_mode",
                "vfr",
            ])
            .args(["-c:v", "libx264", "-bf", "2", "-pix_fmt", "yuv420p"])
            .arg(&path)
            .status()
            .is_ok_and(|status| status.success());
        if !made {
            // Skip when this ffmpeg lacks the encoder.
            return;
        }
        let decoded = decode(&path, MAX_FRAMES).expect("decodes");
        let delays: Vec<u128> = decoded
            .frames
            .iter()
            .map(|(_, delay)| delay.as_millis())
            .collect();
        // The frames are 100, 200, and 300 ms apart in display order.
        // Decode order would put the durations in a different order.
        assert_eq!(
            delays,
            [
                100, 200, 300, 100, 200, 300, 100, 200, 300, 100, 200, 300, 100, 200, 100
            ]
        );
        assert_eq!(decoded.frames.len(), 15);
        assert_eq!(decoded.frames[0].0.size, [64, 48]);
        let total: Duration = decoded.frames.iter().map(|(_, delay)| *delay).sum();
        assert_eq!(total, Duration::from_millis(2800), "the whole loop plays");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_still_webp_is_not_an_animation() {
        let dir = std::env::temp_dir().join(format!("whatsappbro-still-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("still.webp");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]))
            .save(&path)
            .expect("saves");
        assert!(decode(&path, MAX_FRAMES).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_webp_announcing_an_animation_shows_its_only_frame() {
        // Some sticker makers wrap one still frame in the animation container.
        let dir = std::env::temp_dir().join(format!("whatsappbro-one-frame-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let still = dir.join("still.webp");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]))
            .save(&still)
            .expect("saves");
        let bytes = std::fs::read(&still).expect("reads");
        // The still's bitstream chunk becomes the animation's one frame.
        let mut at = 12;
        let bitstream = loop {
            let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().expect("size")) as usize;
            let end = (at + 8 + size + size % 2).min(bytes.len());
            if matches!(&bytes[at..at + 4], b"VP8L" | b"VP8 ") {
                break &bytes[at..end];
            }
            at = end;
        };
        let chunk = |tag: &[u8], payload: &[u8]| {
            let mut out = tag.to_vec();
            out.extend((payload.len() as u32).to_le_bytes());
            out.extend(payload);
            if !payload.len().is_multiple_of(2) {
                out.push(0);
            }
            out
        };
        // Canvas and frame are 4x4, written as width - 1 and height - 1.
        let side = [3u8, 0, 0];
        let mut header = vec![0x12u8, 0, 0, 0];
        header.extend(side);
        header.extend(side);
        let mut frame = vec![0u8; 6];
        frame.extend(side);
        frame.extend(side);
        frame.extend([100, 0, 0, 0]);
        frame.extend(bitstream);
        let mut body = b"WEBP".to_vec();
        body.extend(chunk(b"VP8X", &header));
        body.extend(chunk(b"ANIM", &[0; 6]));
        body.extend(chunk(b"ANMF", &frame));
        let mut webp = b"RIFF".to_vec();
        webp.extend((body.len() as u32).to_le_bytes());
        webp.extend(body);
        assert!(webp_moves(&webp));
        let path = dir.join("one-frame.webp");
        std::fs::write(&path, &webp).expect("writes");
        let decoded = decode(&path, MAX_FRAMES).expect("decodes");
        assert_eq!(decoded.frames.len(), 1);
        assert!(decode(&still, MAX_FRAMES).is_none(), "a plain still is not");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_paused_animation_stays_idle_and_restarts_at_the_first_frame() {
        let ctx = egui::Context::default();
        let path = PathBuf::from("paused.gif");
        let frames = [egui::Color32::WHITE, egui::Color32::BLACK]
            .into_iter()
            .enumerate()
            .map(|(index, color)| {
                (
                    ctx.load_texture(
                        format!("paused-frame-{index}"),
                        ColorImage::new([1, 1], vec![color]),
                        TextureOptions::LINEAR,
                    ),
                    Duration::from_secs(60),
                )
            })
            .collect::<Vec<_>>();
        let first = frames[0].0.id();
        cache(&ctx)
            .0
            .lock()
            .expect("animation cache")
            .entries
            .insert(
                path.clone(),
                Entry::Ready(Playing {
                    frames,
                    total: Duration::from_secs(120),
                    // Without a playback-state reset, the next animated pass
                    // would land halfway through the second frame.
                    started: Instant::now() - Duration::from_secs(90),
                    last_drawn: Instant::now(),
                    animating: false,
                    played_in: 0,
                    complete: true,
                    upgrading: false,
                }),
            );
        // Settle texture uploads before checking the paused frame itself.
        for _ in 0..3 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
            output.textures_delta.clear();
        }
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(200.0, 200.0),
                )),
                ..Default::default()
            },
            |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(50.0, 50.0), egui::Sense::hover());
                assert!(matches!(frame(ui, &path, rect, false), Frame::Ready(_)));
            },
        );
        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        output.textures_delta.clear();
        assert!(
            delay > Duration::from_secs(1),
            "a paused frame requested another repaint after {delay:?}"
        );

        let mut resumed = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(50.0, 50.0), egui::Sense::hover());
            if let Frame::Ready(texture) = frame(ui, &path, rect, true) {
                resumed = Some(texture.id());
            }
        });
        output.textures_delta.clear();
        assert_eq!(resumed, Some(first));
    }

    #[test]
    fn a_visible_animation_is_not_evicted_or_redecoded_while_idle() {
        let ctx = egui::Context::default();
        let path = PathBuf::from("idle-visible.gif");
        let frames = [egui::Color32::WHITE, egui::Color32::BLACK]
            .into_iter()
            .enumerate()
            .map(|(index, color)| {
                (
                    ctx.load_texture(
                        format!("idle-visible-frame-{index}"),
                        ColorImage::new([1, 1], vec![color]),
                        TextureOptions::LINEAR,
                    ),
                    Duration::from_secs(60),
                )
            })
            .collect::<Vec<_>>();
        let first = frames[0].0.id();
        cache(&ctx)
            .0
            .lock()
            .expect("animation cache")
            .entries
            .insert(
                path.clone(),
                Entry::Ready(Playing {
                    frames,
                    total: Duration::from_secs(120),
                    started: Instant::now(),
                    // A visible animation whose last draw was long ago: with
                    // event-driven repaints it can go this long without a frame.
                    last_drawn: Instant::now() - IDLE - Duration::from_secs(10),
                    animating: false,
                    played_in: 0,
                    complete: true,
                    upgrading: false,
                }),
            );
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(200.0, 200.0),
                )),
                ..Default::default()
            },
            |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(50.0, 50.0), egui::Sense::hover());
                assert!(matches!(frame(ui, &path, rect, false), Frame::Ready(_)));
            },
        );
        output.textures_delta.clear();
        // Still decoded, same first frame: not evicted, not re-decoded.
        let store = cache(&ctx);
        let animations = store.0.lock().expect("animation cache");
        let entries = &animations.entries;
        let Entry::Ready(playing) = entries.get(&path).expect("still cached") else {
            panic!("the visible animation was evicted");
        };
        assert_eq!(playing.frames[0].0.id(), first);
    }

    #[test]
    fn an_unseen_animation_is_evicted_after_idle() {
        let ctx = egui::Context::default();
        let stale = PathBuf::from("stale.gif");
        let fresh = PathBuf::from("fresh.gif");
        let frames = |name: &str| {
            [egui::Color32::WHITE, egui::Color32::BLACK]
                .into_iter()
                .enumerate()
                .map(|(index, color)| {
                    (
                        ctx.load_texture(
                            format!("{name}-frame-{index}"),
                            ColorImage::new([1, 1], vec![color]),
                            TextureOptions::LINEAR,
                        ),
                        Duration::from_secs(60),
                    )
                })
                .collect::<Vec<_>>()
        };
        cache(&ctx)
            .0
            .lock()
            .expect("animation cache")
            .entries
            .insert(
                stale.clone(),
                Entry::Ready(Playing {
                    frames: frames("stale"),
                    total: Duration::from_secs(120),
                    started: Instant::now(),
                    last_drawn: Instant::now() - IDLE - Duration::from_secs(10),
                    animating: false,
                    played_in: 0,
                    complete: true,
                    upgrading: false,
                }),
            );
        cache(&ctx)
            .0
            .lock()
            .expect("animation cache")
            .entries
            .insert(
                fresh.clone(),
                Entry::Ready(Playing {
                    frames: frames("fresh"),
                    total: Duration::from_secs(120),
                    started: Instant::now(),
                    last_drawn: Instant::now(),
                    animating: false,
                    played_in: 0,
                    complete: true,
                    upgrading: false,
                }),
            );
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(200.0, 200.0),
                )),
                ..Default::default()
            },
            |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(50.0, 50.0), egui::Sense::hover());
                assert!(matches!(frame(ui, &fresh, rect, false), Frame::Ready(_)));
            },
        );
        output.textures_delta.clear();
        // A sweep cannot tell an animation that is off screen from one that has
        // not had its `frame` call yet in this pass, so it only marks what it
        // finds idle.
        {
            let store = cache(&ctx);
            let animations = store.0.lock().expect("animation cache");
            assert!(
                animations.entries.contains_key(&stale),
                "the first sweep only marks the unseen animation"
            );
            assert!(
                animations.idle.contains(&stale),
                "the unseen path is marked"
            );
        }
        // A whole sweep later it is still undrawn, so it is evicted.
        {
            let store = cache(&ctx);
            let mut animations = store.0.lock().expect("animation cache");
            animations.last_sweep = Some(Instant::now() - IDLE - Duration::from_secs(10));
            let Entry::Ready(playing) = animations
                .entries
                .get_mut(&stale)
                .expect("the marked animation is still cached")
            else {
                panic!("the unseen animation was evicted before its second sweep");
            };
            playing.last_drawn = Instant::now() - IDLE - Duration::from_secs(20);
        }
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(200.0, 200.0),
                )),
                ..Default::default()
            },
            |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(50.0, 50.0), egui::Sense::hover());
                assert!(matches!(frame(ui, &fresh, rect, false), Frame::Ready(_)));
            },
        );
        output.textures_delta.clear();
        let store = cache(&ctx);
        let animations = store.0.lock().expect("animation cache");
        assert!(
            animations.entries.contains_key(&fresh),
            "the drawn animation stays"
        );
        assert!(
            !animations.entries.contains_key(&stale),
            "an unseen animation must be evicted once it misses a sweep"
        );
    }

    #[test]
    fn frames_arriving_between_sweeps_still_respect_the_budget() {
        let ctx = egui::Context::default();
        let old = PathBuf::from("old.gif");
        let new = PathBuf::from("new.gif");
        let count = MAX_RESIDENT_FRAMES / 2 + 1;
        let frames: Vec<_> = (0..count)
            .map(|index| {
                (
                    ctx.load_texture(
                        format!("old-frame-{index}"),
                        ColorImage::new([1, 1], vec![egui::Color32::WHITE]),
                        TextureOptions::LINEAR,
                    ),
                    Duration::from_millis(50),
                )
            })
            .collect();
        {
            let store = cache(&ctx);
            let mut animations = store.0.lock().expect("animation cache");
            animations.entries.insert(
                old.clone(),
                Entry::Ready(Playing {
                    frames,
                    total: Duration::from_secs(10),
                    started: Instant::now(),
                    last_drawn: Instant::now() - Duration::from_secs(1),
                    animating: false,
                    played_in: 0,
                    complete: true,
                    upgrading: false,
                }),
            );
            // No sweep is due during this frame.
            animations.last_sweep = Some(Instant::now());
        }
        inbox(&ctx).0.lock().expect("inbox").push((
            new.clone(),
            Some(Decoded {
                frames: (0..count)
                    .map(|_| {
                        (
                            ColorImage::new([1, 1], vec![egui::Color32::BLACK]),
                            Duration::from_millis(50),
                        )
                    })
                    .collect(),
            }),
            true,
        ));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(200.0, 200.0),
                )),
                ..Default::default()
            },
            |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(50.0, 50.0), egui::Sense::hover());
                assert!(matches!(frame(ui, &new, rect, false), Frame::Ready(_)));
            },
        );
        output.textures_delta.clear();
        let store = cache(&ctx);
        let animations = store.0.lock().expect("animation cache");
        assert!(
            animations.entries.contains_key(&new),
            "the drawn animation stays"
        );
        // The old animation was drawn a second ago and may still be on
        // screen, so it keeps its poster instead of flashing a placeholder.
        let Some(Entry::Ready(old)) = animations.entries.get(&old) else {
            panic!("a recently drawn animation keeps its poster");
        };
        assert_eq!(old.frames.len(), 1);
        assert!(!old.complete, "it decodes again when it next plays");
    }

    #[test]
    fn a_visible_playing_animation_keeps_its_frames_past_the_budget() {
        let ctx = egui::Context::default();
        let old = PathBuf::from("visible-old.gif");
        let new = PathBuf::from("visible-new.gif");
        let count = MAX_RESIDENT_FRAMES / 2 + 1;
        let old_frames: Vec<_> = (0..count)
            .map(|index| {
                (
                    ctx.load_texture(
                        format!("visible-old-{index}"),
                        ColorImage::new([1, 1], vec![egui::Color32::WHITE]),
                        TextureOptions::LINEAR,
                    ),
                    Duration::from_millis(50),
                )
            })
            .collect();
        {
            let store = cache(&ctx);
            let mut animations = store.0.lock().expect("animation cache");
            animations.entries.insert(
                old.clone(),
                Entry::Ready(Playing {
                    frames: old_frames,
                    total: Duration::from_secs(10),
                    started: Instant::now(),
                    last_drawn: Instant::now(),
                    animating: true,
                    played_in: 0,
                    complete: true,
                    upgrading: false,
                }),
            );
            // No sweep is due during this frame.
            animations.last_sweep = Some(Instant::now());
        }
        inbox(&ctx).0.lock().expect("inbox").push((
            new.clone(),
            Some(Decoded {
                frames: (0..count)
                    .map(|_| {
                        (
                            ColorImage::new([1, 1], vec![egui::Color32::BLACK]),
                            Duration::from_millis(50),
                        )
                    })
                    .collect(),
            }),
            true,
        ));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(200.0, 200.0),
                )),
                ..Default::default()
            },
            |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(50.0, 50.0), egui::Sense::hover());
                assert!(matches!(frame(ui, &new, rect, true), Frame::Ready(_)));
            },
        );
        output.textures_delta.clear();
        let store = cache(&ctx);
        let animations = store.0.lock().expect("animation cache");
        for path in [&old, &new] {
            let Some(Entry::Ready(playing)) = animations.entries.get(path) else {
                panic!("{} is not resident", path.display());
            };
            assert_eq!(
                playing.frames.len(),
                count,
                "a playing animation on screen keeps every frame"
            );
        }
        assert!(
            animations
                .entries
                .values()
                .map(|entry| match entry {
                    Entry::Ready(playing) => playing.frames.len(),
                    _ => 0,
                })
                .sum::<usize>()
                > MAX_RESIDENT_FRAMES,
            "the budget gives way to what is on screen"
        );
    }

    /// Releasing a scope frees its textures and anything still to upload,
    /// and leaves the shared cache alone.
    #[test]
    fn releasing_a_scope_drops_its_frames_and_only_its_own() {
        let ctx = egui::Context::default();
        let scope = egui::Id::new("released");
        let default = egui::Id::new("default");
        let decoded = || Decoded {
            frames: vec![(
                ColorImage::new([1, 1], vec![egui::Color32::WHITE]),
                Duration::from_millis(50),
            )],
        };
        let path = PathBuf::from("released.gif");
        for id in [scope, default] {
            let delivery = (path.clone(), Some(decoded()), true);
            inbox_for(&ctx, id).0.lock().unwrap().push(delivery);
        }
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(200.0, 200.0),
                )),
                ..Default::default()
            },
            |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(50.0, 50.0), egui::Sense::hover());
                assert!(matches!(
                    frame_with_cache(ui, &path, rect, true, scope),
                    Frame::Ready(_)
                ));
                assert!(matches!(frame(ui, &path, rect, true), Frame::Ready(_)));
            },
        );
        output.textures_delta.clear();
        let resident = |id| cache_for(&ctx, id).0.lock().unwrap().entries.len();
        assert_eq!((resident(scope), resident(default)), (1, 1));

        let late = (path.clone(), Some(decoded()), true);
        inbox_for(&ctx, scope).0.lock().unwrap().push(late);
        release(&ctx, scope);
        assert_eq!((resident(scope), resident(default)), (0, 1));
        assert!(inbox_for(&ctx, scope).0.lock().unwrap().is_empty());
    }

    /// WhatsApp stickers can carry their EXIF metadata ahead of the animation.
    #[test]
    fn a_sticker_with_metadata_before_its_frames_still_plays() {
        let dir = tempfile::tempdir().expect("temp");
        let plain = std::fs::read(animated_webp(dir.path(), "plain.webp", 3)).expect("reads");
        assert_eq!(&plain[12..16], b"VP8X");
        let mut bytes = plain[..30].to_vec();
        bytes[20] |= 0x08;
        bytes.extend_from_slice(b"EXIF");
        bytes.extend_from_slice(&8u32.to_le_bytes());
        bytes.extend_from_slice(b"MM\0*\0\0\0\x08");
        bytes.extend_from_slice(&plain[30..]);
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        let path = dir.path().join("sticker.webp");
        std::fs::write(&path, &bytes).expect("writes");
        assert!(webp_moves(&bytes));
        let decoded = decode(&path, MAX_FRAMES).expect("decodes");
        assert_eq!(decoded.frames.len(), 3);
    }

    #[test]
    fn a_webp_moves_when_its_header_says_so() {
        // A colour profile ahead of the animation chunk, as other apps write.
        let mut moving = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x22\0\0\0\0\0\0\0\0\0".to_vec();
        moving.extend_from_slice(b"ICCP\x00\x01\0\0");
        moving.extend(std::iter::repeat_n(0u8, 256));
        moving.extend_from_slice(b"ANIM");
        assert!(webp_moves(&moving[..64]), "the VP8X flag is enough");
        let still = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x10\0\0\0\0\0\0\0\0\0";
        assert!(!webp_moves(still), "alpha alone is not motion");
        assert!(!webp_moves(b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0\x02\0\0\0"));
        assert!(webp_moves(b"RIFF\0\0\0\0WEBPANIM"));
        assert!(!webp_moves(b"GIF89aANIM"));
        assert!(!webp_moves(b"RIFF"));
    }

    /// An animated WebP of `count` 8x8 frames that all differ.
    fn animated_webp(dir: &Path, name: &str, count: i32) -> PathBuf {
        let mut encoder = webp_animation::Encoder::new((8, 8)).expect("encoder");
        for index in 0..count {
            let shade = (index * 255 / count) as u8;
            let frame =
                image::RgbaImage::from_pixel(8, 8, image::Rgba([shade, 0, 255 - shade, 255]));
            encoder.add_frame(&frame, index * 40).expect("frame");
        }
        let webp = encoder.finalize(count * 40).expect("finalizes");
        let path = dir.join(name);
        std::fs::write(&path, &*webp).expect("writes");
        path
    }

    /// Draws `paths` side by side, on screen, returning what each showed.
    fn draw_all(ctx: &egui::Context, paths: &[PathBuf], animate: bool) -> Vec<Frame> {
        let mut shown = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 200.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.horizontal(|ui| {
                    for path in paths {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
                        shown.push(frame(ui, path, rect, animate));
                    }
                });
            },
        );
        output.textures_delta.clear();
        shown
    }

    /// A sticker playing in one place keeps playing while the same file is
    /// drawn paused elsewhere in the same pass, as a chat bubble is behind the
    /// sticker viewer.
    #[test]
    fn a_paused_copy_does_not_hold_a_playing_one_on_its_first_frame() {
        let dir = tempfile::tempdir().expect("temp");
        let path = animated_webp(dir.path(), "shared.webp", 4);
        let ctx = egui::Context::default();
        let pass = || {
            let mut playing = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 200.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.horizontal(|ui| {
                        let (bubble, _) =
                            ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
                        let _ = frame(ui, &path, bubble, false);
                        let (viewer, _) =
                            ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
                        if let Frame::Ready(texture) = frame(ui, &path, viewer, true) {
                            playing = Some(texture.id());
                        }
                    });
                },
            );
            output.textures_delta.clear();
            playing
        };
        let mut seen = HashSet::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while seen.len() < 3 && Instant::now() < deadline {
            seen.extend(pass());
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(seen.len() >= 3, "the viewer showed {} frames", seen.len());
    }

    /// Draws until every path shows a frame, or panics after a few seconds.
    fn settle(ctx: &egui::Context, paths: &[PathBuf], animate: bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !draw_all(ctx, paths, animate)
            .iter()
            .all(|shown| matches!(shown, Frame::Ready(_)))
        {
            assert!(Instant::now() < deadline, "the animations never settled");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn paused_stickers_beyond_the_frame_budget_stay_on_screen() {
        // A sticker picker full of animated stickers holds more frames than
        // the budget. Fully decoded, each arrival evicted a tile still on
        // screen, which decoded again and evicted another: tiles flickered
        // between the sticker and its placeholder for as long as the picker
        // stayed open (#165).
        let dir = std::env::temp_dir().join(format!("whatsappbro-budget-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let per_file = 80;
        let paths: Vec<_> = (0..MAX_RESIDENT_FRAMES / per_file as usize + 2)
            .map(|index| animated_webp(&dir, &format!("tile-{index}.webp"), per_file))
            .collect();
        let ctx = egui::Context::default();
        settle(&ctx, &paths, false);
        for _ in 0..30 {
            let shown = draw_all(&ctx, &paths, false);
            assert!(
                shown.iter().all(|shown| matches!(shown, Frame::Ready(_))),
                "a visible paused sticker fell back to its placeholder"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let store = cache(&ctx);
        let animations = store.0.lock().expect("animation cache");
        for path in &paths {
            let Some(Entry::Ready(playing)) = animations.entries.get(path) else {
                panic!("{} is not resident", path.display());
            };
            assert_eq!(playing.frames.len(), 1, "a paused sticker holds its poster");
        }
        drop(animations);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_poster_plays_every_frame_without_a_placeholder_in_between() {
        let dir = std::env::temp_dir().join(format!("whatsappbro-poster-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let paths = vec![animated_webp(&dir, "hover.webp", 3)];
        let ctx = egui::Context::default();
        settle(&ctx, &paths, false);
        let poster = match &draw_all(&ctx, &paths, false)[0] {
            Frame::Ready(texture) => texture.id(),
            _ => panic!("the poster is resident"),
        };
        // Hovering shows the poster until the other frames arrive.
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let shown = draw_all(&ctx, &paths, true);
            let Frame::Ready(texture) = &shown[0] else {
                panic!("playing a poster showed a placeholder");
            };
            let complete = matches!(
                cache(&ctx).0.lock().expect("cache").entries.get(&paths[0]),
                Some(Entry::Ready(playing)) if playing.complete
            );
            if complete {
                break;
            }
            assert_eq!(texture.id(), poster);
            assert!(Instant::now() < deadline, "the other frames never arrived");
            std::thread::sleep(Duration::from_millis(10));
        }
        let store = cache(&ctx);
        let animations = store.0.lock().expect("animation cache");
        let Some(Entry::Ready(playing)) = animations.entries.get(&paths[0]) else {
            panic!("the animation is resident");
        };
        assert_eq!(playing.frames.len(), 3);
        drop(animations);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_sibling_drawn_in_the_same_pass_survives_the_sweep() {
        // Two paused animations that are both on screen and both past `IDLE`,
        // the state an event-driven repaint wakes up in. The first item's
        // `frame` call runs the sweep and must not evict the second before that
        // item's own call in this pass, which would re-decode it and flash the
        // poster: exactly the flicker this module avoids.
        let ctx = egui::Context::default();
        let first_path = PathBuf::from("sibling-first.gif");
        let second_path = PathBuf::from("sibling-second.gif");
        let frames = |name: &str| {
            [egui::Color32::WHITE, egui::Color32::BLACK]
                .into_iter()
                .enumerate()
                .map(|(index, color)| {
                    (
                        ctx.load_texture(
                            format!("{name}-frame-{index}"),
                            ColorImage::new([1, 1], vec![color]),
                            TextureOptions::LINEAR,
                        ),
                        Duration::from_secs(60),
                    )
                })
                .collect::<Vec<_>>()
        };
        let mut first_textures = Vec::new();
        for (name, path) in [("first", &first_path), ("second", &second_path)] {
            let playing_frames = frames(name);
            first_textures.push(playing_frames[0].0.id());
            cache(&ctx)
                .0
                .lock()
                .expect("animation cache")
                .entries
                .insert(
                    path.clone(),
                    Entry::Ready(Playing {
                        frames: playing_frames,
                        total: Duration::from_secs(120),
                        started: Instant::now(),
                        last_drawn: Instant::now() - IDLE - Duration::from_secs(10),
                        animating: false,
                        played_in: 0,
                        complete: true,
                        upgrading: false,
                    }),
                );
        }
        // The next `frame` call is due to sweep.
        cache(&ctx).0.lock().expect("animation cache").last_sweep =
            Some(Instant::now() - IDLE - Duration::from_secs(10));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(200.0, 200.0),
                )),
                ..Default::default()
            },
            |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(50.0, 50.0), egui::Sense::hover());
                assert!(matches!(
                    frame(ui, &first_path, rect, false),
                    Frame::Ready(_)
                ));
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(50.0, 50.0), egui::Sense::hover());
                assert!(matches!(
                    frame(ui, &second_path, rect, false),
                    Frame::Ready(_)
                ));
            },
        );
        output.textures_delta.clear();
        let store = cache(&ctx);
        let animations = store.0.lock().expect("animation cache");
        let Entry::Ready(second) = animations
            .entries
            .get(&second_path)
            .expect("the sibling survives the sweep the first draw triggered")
        else {
            panic!("the second animation was evicted before its own frame call");
        };
        assert_eq!(
            second.frames[0].0.id(),
            first_textures[1],
            "the sibling keeps its decoded frames instead of re-decoding"
        );
    }
}

#[cfg(test)]
mod probe {
    use super::*;

    /// Decodes the file in `WHATSAPPBRO_MP4_PROBE`:
    /// `WHATSAPPBRO_MP4_PROBE=some.mp4 cargo test --all-features probe -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a file to look at"]
    fn decodes_the_file_named_by_the_environment() {
        let Some(path) = std::env::var_os("WHATSAPPBRO_MP4_PROBE") else {
            return;
        };
        let started = Instant::now();
        let decoded = decode_mp4(Path::new(&path), MAX_FRAMES).expect("decodes in-process");
        eprintln!(
            "{} frames of {:?}, first delay {:?}, in {:?}",
            decoded.frames.len(),
            decoded.frames[0].0.size,
            decoded.frames[0].1,
            started.elapsed()
        );
        assert!(!decoded.frames.is_empty());
        let started = Instant::now();
        let bytes = std::fs::read(&path).expect("the file");
        let poster = poster(&bytes).expect("its size and length");
        eprintln!(
            "poster {:?} of {}x{}, {} s, in {:?}",
            poster.picture.as_ref().map(|picture| picture.dimensions()),
            poster.width,
            poster.height,
            poster.seconds,
            started.elapsed()
        );
    }
}
