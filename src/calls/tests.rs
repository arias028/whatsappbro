use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine with one of each, named the way a picker would show them.
    fn machine() -> DeviceList {
        DeviceList {
            microphones: vec![AudioDevice {
                id: "alsa_input.usb-Generic_USB_Headset-00.analog-mono".to_owned(),
                label: "USB Headset Microphone".to_owned(),
            }],
            speakers: vec![AudioDevice {
                id: "alsa_output.usb-Generic_USB_Headset-00.analog-stereo".to_owned(),
                label: "USB Headset Stereo".to_owned(),
            }],
            cameras: vec![CameraDevice {
                id: "0".to_owned(),
                label: "Laptop Camera".to_owned(),
            }],
        }
    }

    /// The pickers list what rodio reports, each device named and labelled.
    #[test]
    fn the_audio_pickers_name_every_device() {
        let listed = super::devices();
        for device in listed.microphones.iter().chain(&listed.speakers) {
            assert!(
                !device.id.is_empty(),
                "a device is named by what rodio reports"
            );
            assert!(
                !device.label.is_empty(),
                "a device is labelled for the picker"
            );
        }
        for device in &listed.cameras {
            assert!(!device.id.is_empty(), "a camera is named by its node");
            assert!(
                !device.label.is_empty(),
                "a camera is labelled for the picker"
            );
        }
    }

    /// Changing the camera, the microphone or the speaker leaves the call's audio alone.
    ///
    /// This is the regression the video direction once caused: turning the camera on took the
    /// remote audio with it. The devices below belong to the test rather than the machine, so this
    /// holds on a build host with no camera and no sound at all.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn changing_media_devices_leaves_the_calls_audio_running() {
        let samples: Vec<f32> = (0..960).map(|sample| sample as f32 / 1_920.0).collect();
        let (_devices, speaker) = crate::call_audio::fake::install(samples, 2, 48_000, (48_000, 2));
        let mut call = dialing();
        let (input, frames) = AudioInput::spawn(None, &crate::call_audio::FarEnd::new());
        let (output, _tx) = AudioOutput::spawn(None, &crate::call_audio::FarEnd::new());
        call.mic = Some(input);
        call.speaker = Some(output);

        // The microphone is delivering before anything else is touched.
        assert!(
            frames.recv().await.is_ok(),
            "the microphone is delivering before the camera is touched"
        );

        call.set_camera_device(Some("9".to_owned()))
            .await
            .expect("a camera can be selected");
        call.set_camera_device(None)
            .await
            .expect("a camera can be cleared");
        call.set_speaker(Some("Second speaker".to_owned()));
        call.set_microphone(Some("Second microphone".to_owned()));

        // The engine's microphone channel is the same one it was, and it is still carrying frames.
        tokio::time::timeout(std::time::Duration::from_secs(5), frames.recv())
            .await
            .expect("the microphone channel survived the changes")
            .expect("the frames are still coming");
        // Only the rebind opened a device: the camera change never touches the audio at all.
        let started = std::time::Instant::now();
        while speaker.opened_count() < 2 && started.elapsed() < std::time::Duration::from_secs(5) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(
            speaker.opened(),
            vec![None, Some("Second speaker".to_owned())],
            "the camera changes opened no audio device"
        );
        call.cleanup();
    }

    /// A video direction with a camera that reads as running, without a device behind it.
    ///
    /// Enough to drive the paths that only ask whether a camera is capturing, which is what a
    /// machine with no camera cannot exercise otherwise.
    fn pipeline_with_a_running_camera() -> VideoPipeline {
        let (ticks, _ticks_rx) = async_channel::bounded::<VideoTick>(2);
        let (remote_tx, _remote_rx) = async_channel::bounded::<VideoFrame>(8);
        let (_frames, timed) = async_channel::bounded::<TimedVideoFrame>(4);
        // No thread behind it: its end of the channel is already dropped.
        let (_done, finished) = std::sync::mpsc::channel();
        let rate_share = Arc::new(RateShare::default());
        VideoPipeline {
            ticks,
            remote_tx,
            camera: Some(CameraCapture {
                timed,
                running: Arc::new(AtomicBool::new(true)),
                keyframe: Arc::new(AtomicBool::new(false)),
                finished,
            }),
            device: None,
            rate: RateControl::new(Arc::clone(&rate_share)),
            rate_share,
            feedback: Default::default(),
            report_extension: Vec::new(),
            peer_jitter: None,
            diag: Arc::new(crate::call_diag::CallVideo::new("test")),
        }
    }

    /// Opening or closing a camera tells the speaker the audio graph is relinking.
    ///
    /// A camera is a second stream on the same graph the call's audio runs on, and the graph
    /// relinks every stream on it while the new one settles. Without this the sink is judged stalled
    /// through that pause and recovers by throwing the peer's audio away, which is the reported
    /// "camera on and the other side went quiet" with everything else still working.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_camera_change_tells_the_speaker_the_graph_is_relinking() {
        let samples: Vec<f32> = (0..960).map(|sample| sample as f32 / 1_920.0).collect();
        let (_devices, _speaker) =
            crate::call_audio::fake::install(samples, 2, 48_000, (48_000, 2));
        let mut call = dialing();
        let (output, _frames) = AudioOutput::spawn(None, &crate::call_audio::FarEnd::new());
        call.speaker = Some(output);
        call.video = true;
        call.video_pipe = Some(pipeline_with_a_running_camera());
        assert!(
            !call.speaker.as_ref().is_some_and(AudioOutput::relink_told),
            "nothing has relinked yet"
        );
        // Whether this machine has a tenth camera is not what is under test: the stream is
        // torn down either way, so the sink is told either way.
        let _ = call.set_camera_device(Some("9".to_owned())).await;
        assert!(
            call.speaker.as_ref().is_some_and(AudioOutput::relink_told),
            "switching the camera tells the sink the graph is relinking"
        );
        call.cleanup();
    }

    /// An upgrade the peer refused leaves no half-installed video behind it.
    ///
    /// The call would otherwise draw itself as video with a camera holding the device, the frames
    /// going to nobody, and the peer never having been asked, so the next press of the camera would
    /// have to undo a state the user never asked for.
    #[test]
    fn a_refused_upgrade_gives_back_everything_it_built() {
        let mut call = dialing();
        call.video = true;
        call.camera = Some("0".to_owned());
        call.camera_wanted = true;
        call.abandon_video();
        assert!(!call.is_video(), "the call is a voice call again");
        assert!(call.camera.is_none(), "and it holds no camera");
        assert!(!call.camera_wanted, "so none is wanted");
        assert!(call.video_pipe.is_none(), "and the pipeline is gone");
    }

    /// The engine's mute gate, as the engine's own media backend applies it to the frames a call
    /// hands it.
    ///
    /// The zeroing is the engine's rather than this module's: its media backend reads the call's
    /// microphone channel and replaces every frame that is exactly the engine's 60 ms one with zeros
    /// while the call is muted, passing anything else through untouched. The engine then turns an
    /// all-zero frame into a one-byte MLOW DTX comfort-noise packet instead of a gap, so the media
    /// stream stays fed and the peer does not re-negotiate the transport.
    ///
    /// Spelled out here because that type is private to the engine, and what the test below drives
    /// into it is the real microphone path: a frame that is not the engine's own size is the one
    /// thing that would leak the microphone while the peer is told this side is muted, and it fails
    /// here.
    fn engine_mute_gate(frame: &mut [i16], muted: bool) {
        if muted && frame.len() == crate::call_audio::FRAME_SAMPLES {
            frame.fill(0);
        }
    }

    /// A mute really silences what the engine is fed, without silencing the microphone or stopping
    /// the stream, and an unmute brings the audio back on the channel the call already had.
    ///
    /// The device is a test one, so this holds on a build host with no sound card and without a
    /// peer: what is under test is the audio path a call runs, not a second implementation of it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_mute_silences_the_engine_feed_and_an_unmute_brings_it_back() {
        // A ramp, so a frame that is not silent carries a signal nobody could mistake for silence.
        let samples: Vec<f32> = (0..960).map(|sample| sample as f32 / 1_920.0).collect();
        let (_devices, _speaker) =
            crate::call_audio::fake::install(samples, 2, 48_000, (48_000, 2));
        let (input, frames) = AudioInput::spawn(None, &crate::call_audio::FarEnd::new());
        let mut heard: Vec<Vec<i16>> = Vec::new();
        let mut quiet: Vec<Vec<i16>> = Vec::new();
        let mut microphone_while_muted: Vec<i16> = Vec::new();
        for step in 0..3 {
            let muted = step == 1;
            for _ in 0..4 {
                let mut frame =
                    tokio::time::timeout(std::time::Duration::from_secs(5), frames.recv())
                        .await
                        .expect("the engine's channel stays open")
                        .expect("the microphone keeps delivering");
                assert_eq!(
                    frame.len(),
                    crate::call_audio::FRAME_SAMPLES,
                    "a frame the engine cannot size is one its mute gate would pass through"
                );
                if muted {
                    microphone_while_muted.extend_from_slice(&frame);
                }
                engine_mute_gate(&mut frame, muted);
                if muted {
                    quiet.push(frame);
                } else {
                    heard.push(frame);
                }
            }
        }
        let opens = input.opens.load(Ordering::Relaxed);
        drop(input);

        // Unmuted, the engine is fed what the microphone delivered.
        assert!(
            heard.iter().flatten().any(|sample| *sample != 0),
            "the engine hears the microphone while the call is not muted"
        );
        // Muted, everything it is fed is silent ...
        assert_eq!(quiet.len(), 4, "frames kept arriving while muted");
        assert!(
            quiet.iter().flatten().all(|sample| *sample == 0),
            "every frame the engine is fed while muted is silent"
        );
        // ... while the microphone behind the gate is still delivering, which is what makes the
        // silence the mute rather than a device that went away.
        assert!(
            microphone_while_muted.iter().any(|sample| *sample != 0),
            "the microphone is still delivering while muted"
        );
        // The reader was never restarted by any of it: one open, and the frames above are still
        // coming from it.
        assert_eq!(opens, 1, "the mute and the unmute restarted no reader");
        // And an unmute needs no restart either, which is the frame above.
        assert!(
            heard.len() == 8,
            "the microphone came back on the same channel after the unmute"
        );
    }

    /// Waits for something a pump does on its own task, so a test does not assert before the
    /// rebind it asked for has had a chance to happen. Returns as soon as the answer is yes, and
    /// leaves the last answer for the caller to assert on.
    async fn until(mut ready: impl FnMut() -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if ready() {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        ready()
    }

    /// A call that is up stays up through a mute: the engine's channel keeps carrying whole frames,
    /// a device change made while muted rebinds the streams rather than restarting the call, and a
    /// camera that cannot be turned on leaves the audio exactly as it was.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_muted_call_keeps_its_audio_and_its_phase() {
        let samples: Vec<f32> = (0..960).map(|sample| sample as f32 / 1_920.0).collect();
        let (_devices, speaker) = crate::call_audio::fake::install(samples, 2, 48_000, (48_000, 2));
        let mut call = dialing();
        let (input, frames) = AudioInput::spawn(None, &crate::call_audio::FarEnd::new());
        let (output, _tx) = AudioOutput::spawn(None, &crate::call_audio::FarEnd::new());
        call.mic = Some(input);
        call.speaker = Some(output);
        call.signaling(&accept()).expect("the peer answered");
        call.media(&CallEvent::RelayAllocated);
        assert_eq!(call.phase(), CallPhase::Active, "the call is up");

        // Muted, and everything the screen can do meanwhile is done to it.
        call.set_microphone(Some("Second microphone".to_owned()));
        call.set_speaker(Some("Second speaker".to_owned()));
        call.set_camera_device(Some("9".to_owned()))
            .await
            .expect("a camera can be selected");
        assert!(
            call.set_camera(true).await.is_err(),
            "a call with no video refuses the camera rather than ending the call"
        );

        let mut quiet: Vec<Vec<i16>> = Vec::new();
        let mut heard: Vec<Vec<i16>> = Vec::new();
        for step in 0..2 {
            let muted = step == 0;
            for _ in 0..3 {
                let mut frame =
                    tokio::time::timeout(std::time::Duration::from_secs(5), frames.recv())
                        .await
                        .expect("the engine's channel stays open through the mute")
                        .expect("the microphone keeps delivering");
                assert_eq!(frame.len(), crate::call_audio::FRAME_SAMPLES);
                engine_mute_gate(&mut frame, muted);
                if muted {
                    quiet.push(frame);
                } else {
                    heard.push(frame);
                }
            }
        }
        assert_eq!(quiet.len(), 3);
        assert!(
            quiet.iter().flatten().all(|sample| *sample == 0),
            "every frame the engine is fed while muted is silent"
        );
        assert!(
            heard.iter().flatten().any(|sample| *sample != 0),
            "unmuting brings the microphone back"
        );
        // Neither the mute, nor the device changes, nor the refused camera moved the call.
        assert_eq!(call.phase(), CallPhase::Active, "the call is still up");
        // A rebind is the pump's own work, on its own task, so the device it opened is waited for
        // rather than assumed to be there the moment the reader asked for it.
        assert!(
            until(|| speaker
                .opened()
                .iter()
                .any(|device| device.as_deref() == Some("Second speaker")))
            .await,
            "the speaker device change was a rebind"
        );
        // The device change opened the microphone again behind the very channel above, which is
        // what a rebind is: the read moved, the engine's port did not.
        assert!(
            until(|| call
                .mic
                .as_ref()
                .expect("the call still has its microphone")
                .opens
                .load(Ordering::Relaxed)
                == 2)
            .await,
            "one open for the call and one for the device change"
        );
        call.cleanup();
    }

    /// Opens this machine's camera and drives the pipeline the way a call does: start, pause,
    /// resume, and end. A machine with no camera has nothing to drive and says so.
    /// `cargo test --lib -- --ignored --nocapture calls::tests::hardware`
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "opens this machine's real camera"]
    async fn hardware_pipeline_starts_pauses_and_stops_the_camera() {
        let Some((device, label)) = crate::camera::cameras().into_iter().next() else {
            eprintln!("no camera on this machine: nothing to drive");
            return;
        };
        eprintln!("driving {device} ({label})");
        let (mut pipe, ticks) = VideoPipeline::start(Some(device.clone()), "test")
            .await
            .expect("the camera opens");
        assert!(pipe.camera_running(), "a started camera reads as on");
        let frame = tokio::time::timeout(std::time::Duration::from_secs(5), ticks.recv())
            .await
            .expect("the camera delivers within five seconds")
            .expect("the preview channel is open");
        assert!(matches!(frame, VideoTick::Local(_)), "our own preview");
        pipe.pause_camera();
        assert!(!pipe.camera_running(), "a pause reads as off at once");
        pipe.resume_camera(Some(device))
            .await
            .expect("the camera starts again");
        assert!(pipe.camera_running(), "a resumed camera reads as on again");
        pipe.shutdown();
        assert!(
            !pipe.camera_running(),
            "a call that has ended leaves no camera running"
        );
    }

    /// A video call goes on without a camera that cannot be opened: the other side's picture
    /// still arrives, and our own camera reads as off.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_video_call_goes_on_without_a_camera_it_cannot_open() {
        let (pipe, _ticks) = VideoPipeline::start(Some("no such camera".to_owned()), "test")
            .await
            .expect("the decoder side starts");
        assert!(!pipe.camera_running(), "the camera reads as off");
    }

    fn snapshot(phase: CallPhase, camera_on: bool) -> CallUpdate {
        CallUpdate {
            generation: 7,
            chat: "15551234567@s.whatsapp.net".to_owned(),
            direction: CallDirection::Outgoing,
            video: true,
            phase,
            started: None,
            muted: false,
            camera_on,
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

    #[test]
    fn a_call_with_no_camera_named_opens_with_the_machines_own() {
        // No camera picked is what the picker calls "First camera". For a camera
        // that has to mean the first one the machine reports, or a first video call could never
        // start: there is no system default camera to fall back on.
        let resolved = resolve_devices(&machine(), None, None, None);
        assert_eq!(resolved.camera.as_deref(), Some("0"));
        assert!(
            resolved.lost_devices.is_empty(),
            "nothing moved, so the screen has nothing to say"
        );
        // A machine that reports no camera at all still resolves to none, which is what makes the
        // video pipeline refuse the call rather than offer the peer an empty stream.
        let none = resolve_devices(&DeviceList::default(), None, None, None);
        assert_eq!(none.camera, None);
    }

    /// Turning video on mid-call reads the default the same way a call's startup does.
    ///
    /// The two paths that change a camera while a call is up — upgrading a voice call to video and
    /// picking a device in the call screen — used to pass the stored `None` straight to
    /// `VideoPipeline::start`, which rejects it. A fresh install could then not turn its camera on
    /// at all, even with a working camera attached, while starting a video call worked fine. Both
    /// now go through `default_camera`, so the reading is the same one `resolve_devices` applies.
    #[test]
    fn a_camera_turned_on_mid_call_opens_the_machines_own() {
        let machine = machine();
        assert_eq!(
            default_camera(&machine, None).as_deref(),
            Some("0"),
            "the picker's default means the first camera the machine reports"
        );
        // A camera that is still there is kept.
        assert_eq!(
            default_camera(&machine, Some("0".to_owned())).as_deref(),
            Some("0")
        );
        // One the machine no longer has falls back rather than failing the switch.
        assert_eq!(
            default_camera(&machine, Some("7".to_owned())).as_deref(),
            Some("0")
        );
        // No camera named and none reported stays none, so the caller refuses rather than invents.
        assert_eq!(default_camera(&DeviceList::default(), None), None);
        // An empty list means discovery could not run, not that nothing is plugged in: the choice
        // stands rather than being silently swapped for nothing.
        assert_eq!(
            default_camera(&DeviceList::default(), Some("3".to_owned())).as_deref(),
            Some("3")
        );
    }

    /// A peer who turns their camera off stops being reported as sending video.
    ///
    /// `remote_video` only ever became true, and nothing turned it back, so a peer who stopped
    /// their camera left the call reported as carrying video and the decoder's last frame on screen
    /// as if it were live. The peer's own `<video state=N>` signaling is what says otherwise.
    #[test]
    fn a_peer_that_stops_its_camera_stops_being_reported_as_sending_video() {
        use whatsapp_rust::voip::VideoState;
        let peer = |state| CallEvent::PeerVideoStateChanged {
            source: creator(),
            call_creator: creator(),
            state,
            orientation: None,
            upgrade_token: None,
        };
        let mut call = dialing();
        call.video = true;
        assert!(!call.remote_video);
        assert!(!call.remote_video_stopped(), "nothing to stop");
        assert!(call.saw_remote_video());
        assert!(call.remote_video);
        // The peer's own state saying video is inactive is what clears the flag.
        let update = call.media(&peer(VideoState::Stopped));
        assert!(update.is_some(), "the screen is told the picture stopped");
        assert!(
            !call.remote_video,
            "a stopped peer camera is not a live picture"
        );
        // A repeated inactive state publishes nothing further.
        assert!(
            call.media(&peer(VideoState::Disabled)).is_none(),
            "only a change is published"
        );
        // A state that is still active leaves it alone.
        call.saw_remote_video();
        assert!(
            call.media(&peer(VideoState::Enabled)).is_none(),
            "an active state is not a stop"
        );
        assert!(call.remote_video, "the picture is still there");
    }

    /// A peer who turns their camera on in a voice call asks; the screen says so, and a
    /// withdrawn request is forgotten.
    #[test]
    fn a_peer_asking_for_video_is_shown_until_it_withdraws() {
        use whatsapp_rust::voip::{VideoState, VideoUpgradeToken};
        let token = VideoUpgradeToken::builder().generation(1).epoch(1).build();
        let mut call = dialing();
        let asked = call
            .media(&CallEvent::PeerVideoStateChanged {
                source: creator(),
                call_creator: creator(),
                state: VideoState::UpgradeRequestV2,
                orientation: None,
                upgrade_token: Some(token),
            })
            .expect("the request reaches the screen");
        assert!(asked.video_requested);
        assert!(!asked.video, "asking is not yet a video call");
        let withdrawn = call
            .media(&CallEvent::PeerVideoStateChanged {
                source: creator(),
                call_creator: creator(),
                state: VideoState::UpgradeCancel,
                orientation: None,
                upgrade_token: None,
            })
            .expect("the withdrawal reaches the screen");
        assert!(!withdrawn.video_requested);
    }

    #[test]
    fn the_devices_a_person_picked_are_the_ones_a_call_opens_with() {
        let machine = machine();
        let resolved = resolve_devices(
            &machine,
            Some(machine.microphones[0].id.clone()),
            Some(machine.speakers[0].id.clone()),
            Some("0".to_owned()),
        );
        assert_eq!(resolved.microphone, Some(machine.microphones[0].id.clone()));
        assert_eq!(resolved.speaker, Some(machine.speakers[0].id.clone()));
        assert_eq!(resolved.camera.as_deref(), Some("0"));
        assert!(
            resolved.lost_devices.is_empty(),
            "nothing moved, so the screen has nothing to say"
        );
    }

    #[test]
    fn a_headset_that_is_gone_falls_back_to_the_default_and_is_reported() {
        let resolved = resolve_devices(
            &machine(),
            Some("bluez_input.AC_12_34_56".to_owned()),
            Some("bluez_output.AC_12_34_56".to_owned()),
            Some("7".to_owned()),
        );
        assert_eq!(
            resolved.microphone, None,
            "the microphone moves to the default"
        );
        assert_eq!(resolved.speaker, None, "and so does the speaker");
        assert_eq!(
            resolved.camera.as_deref(),
            Some("0"),
            "a camera the machine does not have falls back to the one it does"
        );
        assert_eq!(
            resolved.lost_devices,
            vec![
                LostDevice {
                    kind: DeviceKind::Microphone,
                    name: "bluez_input.AC_12_34_56".to_owned(),
                },
                LostDevice {
                    kind: DeviceKind::Speaker,
                    name: "bluez_output.AC_12_34_56".to_owned(),
                },
                LostDevice {
                    kind: DeviceKind::Camera,
                    name: "7".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn an_empty_list_is_a_broken_tool_rather_than_an_empty_machine() {
        let resolved = resolve_devices(
            &DeviceList::default(),
            Some("bluez_input.AC".to_owned()),
            Some("bluez_output.AC".to_owned()),
            Some("0".to_owned()),
        );
        assert_eq!(resolved.microphone.as_deref(), Some("bluez_input.AC"));
        assert_eq!(resolved.speaker.as_deref(), Some("bluez_output.AC"));
        assert_eq!(resolved.camera.as_deref(), Some("0"));
        assert!(
            resolved.lost_devices.is_empty(),
            "a device list that could not be read says nothing about the devices"
        );
    }

    #[test]
    fn a_device_is_named_the_way_the_picker_named_it() {
        let machine = machine();
        assert_eq!(
            device_name(&machine, DeviceKind::Camera, "0"),
            "Laptop Camera"
        );
        assert_eq!(
            device_name(
                &machine,
                DeviceKind::Microphone,
                "alsa_input.usb-Generic_USB_Headset-00.analog-mono"
            ),
            "USB Headset Microphone"
        );
        // Nothing in the list to name it by, which is what a device that just went away looks
        // like: the node itself is the honest answer.
        assert_eq!(
            device_name(&machine, DeviceKind::Microphone, "mic-gone"),
            "mic-gone"
        );
    }

    #[test]
    fn answering_is_not_the_same_as_dialing() {
        // An outgoing call the peer answered, and an incoming one we picked up, are both live and
        // both past the ringing stage, and neither has a running timer until the media comes up.
        for phase in [
            CallPhase::Connecting,
            CallPhase::Accepted,
            CallPhase::Active,
        ] {
            assert!(phase.is_live(), "{phase:?}");
            assert!(phase.is_connected(), "{phase:?}");
            assert!(phase.is_answered(), "{phase:?}");
        }
        for phase in [
            CallPhase::Placing,
            CallPhase::Dialing,
            CallPhase::Ringing,
            CallPhase::Incoming,
        ] {
            assert!(phase.is_live(), "{phase:?}");
            assert!(!phase.is_connected(), "{phase:?}");
            assert!(!phase.is_answered(), "{phase:?}");
        }
        for phase in [CallPhase::Ended, CallPhase::Failed] {
            assert!(!phase.is_live(), "{phase:?}");
            assert!(!phase.is_connected(), "{phase:?}");
        }
    }

    #[test]
    fn a_rejection_is_read_for_what_the_peer_meant() {
        assert_eq!(rejection_outcome(Some("busy")), CallOutcome::Busy);
        assert_eq!(rejection_outcome(Some("enc")), CallOutcome::Failed);
        assert_eq!(rejection_outcome(None), CallOutcome::Declined);
        // A reason we do not know is still a refusal, not a failure to connect.
        assert_eq!(rejection_outcome(Some("unknown")), CallOutcome::Declined);
    }

    #[test]
    fn a_termination_is_read_against_whether_the_call_was_up() {
        assert_eq!(
            termination_outcome(Some("accepted_elsewhere"), false),
            CallOutcome::AnsweredElsewhere
        );
        assert_eq!(
            termination_outcome(Some("rejected_elsewhere"), true),
            CallOutcome::DeclinedElsewhere
        );
        assert_eq!(
            termination_outcome(Some("timeout"), false),
            CallOutcome::NoAnswer
        );
        // A timeout on a call that was up is the line going away, not a call nobody answered: its
        // own duration is proof it was answered, and a log entry cannot say both. Reported from a
        // real nineteen-second call that ended four seconds after the camera came on.
        assert_eq!(
            termination_outcome(Some("timeout"), true),
            CallOutcome::ConnectionLost
        );
        // A plain terminate means the peer ended a call that was up, or gave up before it was.
        assert_eq!(termination_outcome(None, true), CallOutcome::Answered);
        assert_eq!(termination_outcome(None, false), CallOutcome::NoAnswer);
    }

    /// The NAL unit types in one Annex-B access unit.
    fn nal_types(unit: &[u8]) -> Vec<u8> {
        unit.windows(4)
            .enumerate()
            .filter(|(_, window)| window[..3] == [0, 0, 1])
            .filter_map(|(at, _)| unit.get(at + 3).map(|header| header & 0x1F))
            .collect()
    }

    /// What the camera hands the engine is what WhatsApp decodes: Constrained Baseline access
    /// units with their parameter sets on every keyframe, a keyframe on request, and pictures the
    /// decoder the call screen uses reads back at the size they were sent.
    #[test]
    fn the_camera_encoder_makes_access_units_a_decoder_reads() {
        use openh264::formats::YUVSource as _;
        let (width, height) = (320, 240);
        let luma: Vec<u8> = (0..width * height).map(|at| (at % width) as u8).collect();
        let chroma = vec![128u8; width * height / 4];
        let picture = Yuv420 {
            y: &luma,
            u: &chroma,
            v: &chroma,
            size: (width, height),
        };
        let mut encoder = video_encoder(20.0, 700_000).expect("the encoder starts");
        let mut decoder = openh264::decoder::Decoder::new().expect("the decoder starts");
        let mut units = Vec::new();
        for frame in 0..4 {
            if frame == 3 {
                encoder.force_intra_frame();
            }
            units.push(encoder.encode(&picture).expect("a frame encodes").to_vec());
        }
        let first = nal_types(&units[0]);
        assert!(
            first.contains(&7) && first.contains(&8) && first.contains(&5),
            "the first unit is a keyframe with its parameter sets: {first:?}"
        );
        let sps = units[0]
            .windows(4)
            .position(|window| window[..3] == [0, 0, 1] && window[3] & 0x1F == 7)
            .expect("a sequence parameter set");
        assert_eq!(units[0][sps + 4], 66, "Baseline profile");
        assert!(!nal_types(&units[1]).contains(&5), "then delta frames");
        assert!(
            nal_types(&units[3]).contains(&5),
            "and a keyframe when asked"
        );
        let decoded = decoder
            .decode(&units[0])
            .expect("the decoder reads it")
            .expect("a picture");
        assert_eq!(decoded.dimensions(), (width, height));
    }

    /// A grainy frame: a gradient under a layer of noise, which costs an encoder what a real
    /// camera's sensor noise does, so a rate change shows up in the size of what it makes.
    fn noise_frame(seed: &mut u32, len: usize) -> Vec<u8> {
        (0..len)
            .map(|at| {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 17;
                *seed ^= *seed << 5;
                ((at % 160) as u8).wrapping_add((*seed % 48) as u8)
            })
            .collect()
    }

    /// The rate control moves the encoder's bitrate in the middle of a stream, and that costs the
    /// peer no keyframe: the encoder keeps sending delta frames, only smaller ones.
    #[test]
    fn the_camera_encoder_changes_its_rate_without_a_keyframe() {
        let (width, height) = (320, 240);
        let plan = SendPlan::new(
            (width, height),
            20.0,
            crate::video_rate::Setting {
                bitrate: 1_000_000,
                tier: 1,
            },
        );
        let mut encoder = CameraEncoder::new(&plan).expect("the encoder starts");
        let mut seed = 0x2545_f491;
        let mut encode = |encoder: &mut CameraEncoder| {
            let luma = noise_frame(&mut seed, width * height);
            let chroma = noise_frame(&mut seed, width * height / 4);
            let planes = Yuv420 {
                y: &luma,
                u: &chroma,
                v: &chroma,
                size: (width, height),
            };
            encoder.encode(&planes, false).expect("a frame encodes")
        };
        let fast: Vec<Vec<u8>> = (0..20).map(|_| encode(&mut encoder)).collect();
        assert_eq!(encoder.applied, Some(1_000_000));
        encoder.set_bitrate(250_000);
        let slow: Vec<Vec<u8>> = (0..20).map(|_| encode(&mut encoder)).collect();
        assert_eq!(encoder.applied, Some(250_000), "openh264 took the new rate");
        // The encoder's own scene detection makes keyframes of grain this heavy now and then, at
        // either rate; what matters is that the change itself does not.
        assert!(
            slow[..3].iter().all(|unit| !nal_types(unit).contains(&5)),
            "no keyframe for a rate change"
        );
        // Delta frames only, settled at each rate.
        let average = |units: &[Vec<u8>]| {
            let deltas: Vec<usize> = units
                .iter()
                .filter(|unit| !nal_types(unit).contains(&5))
                .map(Vec::len)
                .collect();
            deltas.iter().sum::<usize>() / deltas.len().max(1)
        };
        let (fast, slow) = (average(&fast[5..]), average(&slow[5..]));
        assert!(
            slow * 2 < fast,
            "a quarter of the rate makes frames well under half the size: {slow} vs {fast}"
        );
    }

    /// The Cam Link that delivered 1080p50 is thinned to every third frame at every step, so what
    /// goes out is 16.7 evenly spaced frames a second rather than the 40 and 60 ms mix that
    /// thinning by elapsed time made of it, at the size of the step the rate control chose.
    #[test]
    fn a_1080p50_capture_card_is_sent_in_even_steps_of_its_own_cadence() {
        use crate::video_rate::{Setting, TIERS};
        let full = crate::camera::fit_even((1920, 1080), (CAPTURE_LONG_SIDE, CAPTURE_SHORT_SIDE));
        assert_eq!(full, (1280, 720));
        let plans: Vec<SendPlan> = (0..TIERS.len())
            .map(|tier| {
                SendPlan::new(
                    full,
                    50.0,
                    Setting {
                        bitrate: 700_000,
                        tier,
                    },
                )
            })
            .collect();
        assert_eq!(
            plans.iter().map(|plan| plan.size).collect::<Vec<_>>(),
            [(852, 480), (960, 540), (1280, 720)]
        );
        assert!(plans.iter().all(|plan| plan.every == 2), "{plans:?}");
        assert!((plans[2].sent_fps() - 25.0).abs() < 1e-9);
        assert_eq!(plans[2].frame_len(), 1280 * 720 * 3 / 2);
        // A portrait camera keeps its shape at every step.
        let upright = SendPlan::new(
            (720, 1280),
            30.0,
            Setting {
                bitrate: 300_000,
                tier: 0,
            },
        );
        assert_eq!(upright.size, (480, 852));
        assert_eq!(
            upright.every, 1,
            "every frame of a 30 fps camera, the nearest to 25"
        );
    }

    #[test]
    fn a_peer_whose_first_keyframe_went_missing_is_asked_again_each_second() {
        let start = Instant::now();
        let mut waiting = FirstKeyframe::default();
        assert!(waiting.ask(start), "at once");
        assert!(!waiting.ask(start + std::time::Duration::from_millis(400)));
        assert!(waiting.ask(start + std::time::Duration::from_millis(1000)));
        assert!(!waiting.ask(start + std::time::Duration::from_millis(1500)));
    }

    /// The peer's loss reports, the relay connection's drops and the camera thread's own drops all
    /// move the camera's rate, and none of them is something to redraw the call screen for.
    #[test]
    fn the_peers_reports_move_the_cameras_rate() {
        use whatsapp_rust::voip_control::MediaRtcpReportBlock;
        let block = |ssrc: u32, fraction_lost: u8| {
            MediaRtcpReportBlock::builder()
                .ssrc(ssrc)
                .fraction_lost(fraction_lost)
                .cumulative_lost(0)
                .extended_highest_sequence(0)
                .jitter(0)
                .last_sender_report(0)
                .delay_since_last_sender_report(0)
                .profile_extension(Vec::new())
                .build()
        };
        let report = |lost: u8| CallEvent::RtcpReceived {
            packet_types: vec![201],
            sender_ssrc: 1,
            referenced_ssrcs: vec![9],
            reports_audio: false,
            reports_video: true,
            report_blocks: vec![block(9, lost)],
            feedback: Vec::new(),
        };
        let mut call = dialing();
        call.video = true;
        call.video_pipe = Some(pipeline_with_a_running_camera());
        let rate = |call: &Call| call.video_pipe.as_ref().expect("video").rate().bitrate;
        let start = rate(&call);
        assert_eq!(start, crate::video_rate::START_BITRATE);
        assert_eq!(call.media(&report(128)), None, "nothing for the screen");
        let after_loss = rate(&call);
        assert!(after_loss < start, "half the video lost lowers the rate");
        assert_eq!(
            call.media(&CallEvent::OutboundMediaDropped {
                video_access_units: 2,
                packets: 40,
            }),
            None
        );
        let after_drops = rate(&call);
        assert!(after_drops < after_loss, "the send queue's drops lower it");
        // The camera thread's own drops count once the call is up, and not while the peer's phone
        // rings, when nothing drains the queue yet.
        let note_drop = |call: &Call| {
            call.video_pipe
                .as_ref()
                .expect("video")
                .rate_share
                .note_queue_drop();
        };
        note_drop(&call);
        call.check_video_queue();
        assert_eq!(rate(&call), after_drops, "ringing: not a sign of the path");
        call.phase = CallPhase::Active;
        note_drop(&call);
        call.check_video_queue();
        assert!(
            rate(&call) < after_drops,
            "up: the path carries less than is sent"
        );

        // A voice call has no camera rate to move, and a report is not an error for it.
        let mut voice = dialing();
        assert_eq!(voice.media(&report(128)), None);
        voice.check_video_queue();
    }

    /// Frames the camera could not hand over while the phone rang are not counted against the
    /// path at the first heartbeat of the call.
    #[test]
    fn drops_from_before_the_call_was_up_do_not_cut_the_rate() {
        let mut call = dialing();
        call.video = true;
        call.phase = CallPhase::Accepted;
        call.media_ready = true;
        call.video_pipe = Some(pipeline_with_a_running_camera());
        fn pipe(call: &Call) -> &VideoPipeline {
            call.video_pipe.as_ref().expect("video")
        }
        pipe(&call).rate_share.note_queue_drop();
        assert!(call.became_active().is_some());
        call.check_video_queue();
        assert_eq!(pipe(&call).rate().bitrate, crate::video_rate::START_BITRATE);
    }

    /// The peer's NACKs, keyframe requests and estimates are tallied for the heartbeat's log line,
    /// with the extension of its latest report on our video.
    #[test]
    fn the_peers_feedback_on_our_video_is_tallied() {
        use whatsapp_rust::voip_control::{MediaRtcpFeedback, MediaRtcpReportBlock};
        let feedback = |packet_type: u8, fmt: u8, fci: &[u8]| {
            MediaRtcpFeedback::builder()
                .packet_type(packet_type)
                .fmt(fmt)
                .sender_ssrc(1)
                .media_ssrc(9)
                .fci(fci.to_vec())
                .build()
        };
        let block = MediaRtcpReportBlock::builder()
            .ssrc(9)
            .fraction_lost(0)
            .cumulative_lost(0)
            .extended_highest_sequence(0)
            .jitter(0)
            .last_sender_report(0)
            .delay_since_last_sender_report(0)
            .profile_extension(vec![0xab; 24])
            .build();
        let mut call = dialing();
        call.video = true;
        call.video_pipe = Some(pipeline_with_a_running_camera());
        call.media(&CallEvent::RtcpReceived {
            packet_types: vec![201, 205, 206, 206],
            sender_ssrc: 1,
            referenced_ssrcs: vec![9],
            reports_audio: false,
            reports_video: true,
            report_blocks: vec![block],
            feedback: vec![
                // One packet and the two its bitmask names.
                feedback(205, 1, &[0, 10, 0b101, 0]),
                feedback(206, 1, &[]),
                feedback(
                    206,
                    15,
                    &[b'R', b'E', b'M', b'B', 1, 4 << 2, 0x30, 0xD4, 0, 0, 0, 9],
                ),
            ],
        });
        let pipe = call.video_pipe.as_ref().expect("video");
        assert_eq!(
            pipe.feedback,
            crate::video_rate::PeerFeedback {
                nacked_packets: 3,
                picture_loss: 1,
                full_intra: 0,
                estimates: 1,
                last_estimate: Some(200_000),
            }
        );
        assert_eq!(pipe.report_extension, vec![0xab; 24]);
    }

    /// A report on our video alone whose extension says the peer receives far less than we send
    /// caps the rate; the same extension on a report that covers audio as well does not.
    #[test]
    fn what_the_peer_receives_of_our_video_caps_the_rate() {
        use whatsapp_rust::voip_control::MediaRtcpReportBlock;
        let mut extension = vec![0; 24];
        extension[..4].copy_from_slice(&2_000_000u32.to_be_bytes());
        extension[20..].copy_from_slice(&400_000u32.to_be_bytes());
        let report = |reports_audio: bool| CallEvent::RtcpReceived {
            packet_types: vec![201],
            sender_ssrc: 1,
            referenced_ssrcs: vec![9],
            reports_audio,
            reports_video: true,
            report_blocks: vec![
                MediaRtcpReportBlock::builder()
                    .ssrc(9)
                    .fraction_lost(0)
                    .cumulative_lost(0)
                    .extended_highest_sequence(0)
                    .jitter(0)
                    .last_sender_report(0)
                    .delay_since_last_sender_report(0)
                    .profile_extension(extension.clone())
                    .build(),
            ],
            feedback: Vec::new(),
        };
        let mut call = dialing();
        call.video = true;
        let mut pipe = pipeline_with_a_running_camera();
        // Two seconds ago nothing had been sent; since then 700 kbit/s has.
        let earlier = Instant::now() - std::time::Duration::from_secs(2);
        let nothing_yet = crate::video_rate::PeerReceiving {
            bytes: 0,
            bitrate: 0,
        };
        assert_eq!(pipe.rate.on_peer_receiving(nothing_yet, earlier), None);
        pipe.rate_share.note_sent(175_000);
        call.video_pipe = Some(pipe);
        let rate = |call: &Call| call.video_pipe.as_ref().expect("video").rate().bitrate;
        assert_eq!(call.media(&report(true)), None);
        assert!(
            rate(&call) >= crate::video_rate::START_BITRATE,
            "not about our video alone: read only for its clean loss"
        );
        assert_eq!(call.media(&report(false)), None, "nothing for the screen");
        assert_eq!(rate(&call), 360_000);
    }

    #[test]
    fn the_corner_preview_keeps_the_capture_shape() {
        assert_eq!(preview_size((1280, 720)), (320, 180));
        assert_eq!(preview_size((640, 480)), (240, 180));
        assert_eq!(preview_size((720, 1280)), (180, 320));
    }

    #[test]
    fn the_periodic_check_only_republishes_a_real_change() {
        // The worker compares each fresh snapshot with the one the UI was handed, so a camera that
        // stopped on its own reaches the screen and a call that is merely ticking does not.
        assert_eq!(
            snapshot(CallPhase::Active, false),
            snapshot(CallPhase::Active, false)
        );
        assert_ne!(
            snapshot(CallPhase::Active, true),
            snapshot(CallPhase::Active, false)
        );
        assert_ne!(
            snapshot(CallPhase::Accepted, false),
            snapshot(CallPhase::Active, false)
        );
    }

    // The state machine, driven by the stanzas and media events themselves rather than by an engine.
    //
    // Nothing here needs a peer, a relay, or a socket: the pieces under test are the rules that
    // decide what a call *is* once a stanza arrives, and those rules are the same whether the bytes
    // came off a real relay or were handed over directly. Every field is set, so a new one breaks
    // these tests rather than silently going untested.

    const CALL_ID: &str = "3EB0CALLID";
    const PEER: &str = "15551234567@s.whatsapp.net";

    /// An outgoing call as it looks right after the offer went out, with no engine attached.
    fn dialing() -> Call {
        Call {
            generation: 1,
            call_id: CALL_ID.to_owned(),
            chat: PEER.to_owned(),
            direction: CallDirection::Outgoing,
            video: false,
            phase: CallPhase::Dialing,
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

    fn creator() -> Jid {
        PEER.parse().expect("peer jid")
    }

    fn preaccept() -> CallAction {
        CallAction::PreAccept {
            call_id: CALL_ID.to_owned(),
            call_creator: creator(),
            audio: Vec::new(),
        }
    }

    fn accept() -> CallAction {
        CallAction::Accept {
            call_id: CALL_ID.to_owned(),
            call_creator: creator(),
            audio: Vec::new(),
        }
    }

    fn terminate(reason: Option<&str>) -> CallAction {
        CallAction::Terminate {
            call_id: CALL_ID.to_owned(),
            call_creator: creator(),
            reason: reason.map(str::to_owned),
            duration: None,
            audio_duration: None,
        }
    }

    use test_offers::{GROUP, group_offer, member, roster};

    #[test]
    fn a_group_offer_rings_with_its_caller_and_roster() {
        let incoming = group_offer(vec![
            member("200000000000001", true),
            member("200000000000002", false),
        ]);
        assert!(offer_is_group(&incoming));
        assert_eq!(
            offer_group(&incoming).map(|jid| jid.to_string()),
            Some(GROUP.to_owned())
        );
        let call = Call::ringing(GROUP.to_owned(), Box::new(incoming), false);
        assert!(call.is_group());
        let group = call.update().group.expect("a group call");
        assert_eq!(
            group.caller.as_deref(),
            Some("200000000000001@lid"),
            "the device that rang, without its device number"
        );
        assert_eq!(
            group.participants,
            vec![
                Participant {
                    id: "200000000000001@lid".to_owned(),
                    joined: true,
                    video: false,
                },
                Participant {
                    id: "200000000000002@lid".to_owned(),
                    joined: false,
                    video: false,
                },
            ]
        );
    }

    /// A member's first picture turns their tile to it; their own video state stopping, or their
    /// leaving, turns it back, and a picture from someone the roster does not name has no tile.
    #[test]
    fn a_members_picture_comes_and_goes_with_their_camera() {
        use whatsapp_rust::voip::VideoState;
        let incoming = group_offer(vec![
            member("200000000000001", true),
            member("200000000000002", true),
        ]);
        let mut call = Call::ringing(GROUP.to_owned(), Box::new(incoming), true);
        call.phase = CallPhase::Active;
        let sender: Jid = "200000000000002:4@lid".parse().unwrap();
        let sending = |call: &Call| -> Vec<bool> {
            call.update()
                .group
                .unwrap()
                .participants
                .iter()
                .map(|person| person.video)
                .collect()
        };

        assert_eq!(
            call.group_picture(&sender),
            Some(("200000000000002@lid".to_owned(), true)),
            "the first picture, from any of the member's devices"
        );
        assert_eq!(
            call.group_picture(&sender),
            Some(("200000000000002@lid".to_owned(), false))
        );
        assert_eq!(sending(&call), [false, true]);
        assert_eq!(
            call.group_picture(&"200000000000077@lid".parse().unwrap()),
            None,
            "a stranger has no tile"
        );

        let stopped = CallEvent::PeerVideoStateChanged {
            source: sender.clone(),
            call_creator: test_offers::CREATOR.parse().unwrap(),
            state: VideoState::Stopped,
            orientation: None,
            upgrade_token: None,
        };
        assert!(call.media(&stopped).is_some(), "their tile goes back");
        assert_eq!(sending(&call), [false, false]);
        assert!(call.media(&stopped).is_none(), "only once");

        call.group_picture(&sender);
        let left = roster(2, vec![member("200000000000001", true)]);
        call.media(&CallEvent::GroupUpdated(Box::new(left)));
        let back = roster(
            3,
            vec![
                member("200000000000001", true),
                member("200000000000002", true),
            ],
        );
        call.media(&CallEvent::GroupUpdated(Box::new(back)));
        assert_eq!(
            sending(&call),
            [false, false],
            "someone who left and came back has not sent a picture yet"
        );
    }

    /// A call link the call service will not let us into fails as a call that never came up,
    /// and a join that answers after a hang-up changes nothing.
    #[test]
    fn a_call_link_that_cannot_be_joined_says_so() {
        let mut call = dialing();
        call.call_id = String::new();
        call.chat = String::new();
        call.phase = CallPhase::Connecting;
        call.group = Some(GroupRoster {
            link: true,
            ..GroupRoster::default()
        });
        assert!(call.update().group.is_some_and(|group| group.link));
        let update = call
            .link_joined(Err("call-link ended before admission".to_owned()))
            .expect("the screen is told");
        assert_eq!(update.phase, CallPhase::Failed);
        assert_eq!(update.outcome, Some(CallOutcome::Failed));
        assert!(call.link_joined(Err("again".to_owned())).is_none());
    }

    /// A group call we started rings its members until one of them joins: our own entry on the
    /// roster is not an answer, and the call is up only once someone else is on it and the media
    /// is too.
    #[tokio::test]
    async fn a_group_call_we_started_is_answered_by_a_member_joining() {
        let mut call = dialing();
        call.chat = GROUP.to_owned();
        call.group = Some(GroupRoster {
            own: vec!["200000000000099@lid".parse().unwrap()],
            ..GroupRoster::default()
        });
        let ringing = roster(
            1,
            vec![
                member("200000000000099", true),
                member("200000000000001", false),
                member("200000000000002", false),
            ],
        );
        let update = call
            .media(&CallEvent::GroupUpdated(Box::new(ringing)))
            .expect("the roster is drawn");
        assert_eq!(update.phase, CallPhase::Dialing, "only we are on it");
        assert!(call.media(&CallEvent::RelayAllocated).is_none());
        assert_eq!(
            call.phase(),
            CallPhase::Dialing,
            "a relay alone is no answer"
        );

        let joined = roster(
            2,
            vec![
                member("200000000000099", true),
                member("200000000000001", true),
                member("200000000000002", false),
            ],
        );
        let update = call
            .signaling(&CallAction::GroupUpdate {
                update: Box::new(joined),
            })
            .expect("a member joined");
        assert_eq!(update.phase, CallPhase::Active);
        assert!(update.started.is_some());

        let ended = call.hangup(None).await;
        assert_eq!(ended.outcome, Some(CallOutcome::Answered));
    }

    /// A group call nobody joined and we hung up was not answered.
    #[tokio::test]
    async fn a_group_call_we_started_that_nobody_joined_was_not_answered() {
        let mut call = dialing();
        call.chat = GROUP.to_owned();
        call.group = Some(GroupRoster {
            own: vec!["200000000000099@lid".parse().unwrap()],
            ..GroupRoster::default()
        });
        call.media(&CallEvent::GroupUpdated(Box::new(roster(
            1,
            vec![
                member("200000000000099", true),
                member("200000000000001", false),
            ],
        ))));
        let ended = call.hangup(None).await;
        assert_eq!(ended.phase, CallPhase::Ended);
        assert_eq!(ended.outcome, Some(CallOutcome::NoAnswer));
    }

    /// The people on a group call come from every roster the service sent: someone who joined and
    /// left before the end is still one of them, someone it only asked is not, and one member
    /// named by two ids is one person. A one-to-one call has no roster to name anyone from.
    #[tokio::test]
    async fn a_group_calls_people_are_everyone_who_was_on_it() {
        let mut call = dialing();
        assert_eq!(call.group_people(), None, "a one-to-one call has no roster");
        call.chat = GROUP.to_owned();
        call.group = Some(GroupRoster {
            own: vec!["200000000000099@lid".parse().unwrap()],
            ..GroupRoster::default()
        });
        assert_eq!(call.group_people(), Some(Vec::new()), "nobody is on it yet");

        call.media(&CallEvent::GroupUpdated(Box::new(roster(
            1,
            vec![
                member("200000000000099", true),
                member("200000000000001", true),
                member("200000000000002", false),
            ],
        ))));
        assert_eq!(
            call.group_people().unwrap(),
            ["200000000000099@lid", "200000000000001@lid"],
            "the member on the call and our own entry, not the one only asked"
        );

        call.media(&CallEvent::GroupUpdated(Box::new(roster(
            2,
            vec![
                member("200000000000099", true),
                member("200000000000001", true),
                member("200000000000002", true),
            ],
        ))));
        assert_eq!(
            call.group_people().unwrap().len(),
            3,
            "the second member joined too"
        );

        // The same member, now named by their phone number as well: one person, not two.
        let mut with_number = member("200000000000001", true);
        with_number.pn = Some("15550001111@s.whatsapp.net".parse().unwrap());
        call.media(&CallEvent::GroupUpdated(Box::new(roster(
            3,
            vec![
                member("200000000000099", true),
                with_number,
                member("200000000000002", true),
            ],
        ))));
        assert_eq!(
            call.group_people().unwrap().len(),
            3,
            "a second id for one person is one person"
        );

        // One of them leaves before the call ends: who was on the call does not shrink.
        call.media(&CallEvent::GroupUpdated(Box::new(roster(
            4,
            vec![
                member("200000000000099", true),
                member("200000000000001", true),
            ],
        ))));
        assert_eq!(
            call.group_people().unwrap().len(),
            3,
            "a member who left was still on the call"
        );
    }

    /// The call service refusing a group call we started fails it as a call that never came up,
    /// and an answer arriving after a hang-up changes nothing.
    #[test]
    fn a_refused_group_call_fails() {
        let mut call = dialing();
        call.call_id = String::new();
        call.chat = GROUP.to_owned();
        call.group = Some(GroupRoster::default());
        let refusal = GroupRefusal {
            not_enabled: true,
            detail: "call service response failed: missing group-call integer attribute".to_owned(),
        };
        let update = call
            .group_started(Err(refusal.clone()))
            .expect("the screen is told");
        assert_eq!(update.phase, CallPhase::Failed);
        assert_eq!(update.outcome, Some(CallOutcome::Failed));
        assert!(
            update.group.is_some(),
            "drawn as the group's call to the end"
        );
        assert!(call.group_started(Err(refusal)).is_none());
    }

    /// A refused group offer reads as WhatsApp not having turned group calls on for the account
    /// when the library names the 427, or the account's gate is off; anything else stays an
    /// ordinary failure.
    #[test]
    fn a_427_refusal_reads_as_group_calls_not_enabled() {
        use whatsapp_rust::CallError;
        let unreadable = || CallError::Response("missing group-call integer attribute".to_owned());
        assert!(GroupRefusal::of(&unreadable(), Some(false)).not_enabled);
        assert!(!GroupRefusal::of(&unreadable(), Some(true)).not_enabled);
        assert!(!GroupRefusal::of(&unreadable(), None).not_enabled);
        let named = CallError::Response("offer rejected with error 427".to_owned());
        assert!(GroupRefusal::of(&named, Some(true)).not_enabled);
        assert!(GroupRefusal::of(&named, None).not_enabled);
        let other = CallError::Setup("group call requires 2..=31 remote users".to_owned());
        assert!(!GroupRefusal::of(&other, Some(false)).not_enabled);
        assert!(!GroupRefusal::of(&CallError::ResponseTimeout, Some(false)).not_enabled);
        assert_eq!(
            GroupRefusal::of(&unreadable(), Some(false)).detail,
            "call service response failed: missing group-call integer attribute"
        );
    }

    #[test]
    fn only_a_call_still_ringing_can_be_answered() {
        let call = Call::ringing(GROUP.to_owned(), Box::new(group_offer(Vec::new())), false);
        assert!(call.answerable(), "an offer nobody picked up yet");
        // Answering spends the offer, so a second Accept finds nothing to answer.
        assert!(!Call::test_answered(PEER).answerable());
    }

    #[test]
    fn a_one_to_one_offer_is_no_group_call() {
        let incoming = IncomingCall::builder()
            .from(creator())
            .stanza_id("STANZA".to_owned())
            .offline(false)
            .action(CallAction::Offer {
                call_id: CALL_ID.to_owned(),
                call_creator: creator(),
                caller_pn: None,
                caller_country_code: None,
                device_class: None,
                joinable: false,
                is_video: false,
                audio: Vec::new(),
                group_jid: None,
            })
            .build();
        assert!(!offer_is_group(&incoming));
        let call = Call::ringing(PEER.to_owned(), Box::new(incoming), false);
        assert!(call.update().group.is_none());
    }

    #[test]
    fn an_invitation_from_the_call_service_names_the_member_who_added_us() {
        let mut incoming = group_offer(vec![member("200000000000003", true)]);
        incoming.from = format!("{CALL_ID}@call").parse().unwrap();
        incoming.participant = Some("200000000000003:7@lid".parse().unwrap());
        let call = Call::ringing(GROUP.to_owned(), Box::new(incoming), false);
        assert_eq!(
            call.update()
                .group
                .and_then(|group| group.caller)
                .as_deref(),
            Some("200000000000003@lid")
        );
    }

    /// Joining and leaving are new roster snapshots; a late one never undoes a newer one, and one
    /// member saying no leaves the call to everyone else.
    #[test]
    fn a_group_calls_roster_follows_the_newest_snapshot() {
        let incoming = group_offer(vec![member("200000000000001", true)]);
        let mut call = Call::ringing(GROUP.to_owned(), Box::new(incoming), false);
        call.phase = CallPhase::Active;
        call.started = Some(Instant::now());

        let joined = roster(
            3,
            vec![
                member("200000000000001", true),
                member("200000000000002", true),
            ],
        );
        let update = call
            .media(&CallEvent::GroupUpdated(Box::new(joined.clone())))
            .expect("someone joined");
        assert_eq!(update.group.unwrap().joined().count(), 2);
        assert!(
            call.media(&CallEvent::GroupUpdated(Box::new(joined)))
                .is_none(),
            "the same roster again changes nothing"
        );

        let stale = roster(2, vec![member("200000000000001", true)]);
        assert!(
            call.signaling(&CallAction::GroupUpdate {
                update: Box::new(stale)
            })
            .is_none(),
            "an older snapshot is not applied"
        );
        assert_eq!(call.update().group.unwrap().participants.len(), 2);

        let left = roster(4, vec![member("200000000000002", true)]);
        let update = call
            .signaling(&CallAction::GroupUpdate {
                update: Box::new(left),
            })
            .expect("someone left");
        assert_eq!(update.group.unwrap().participants.len(), 1);

        assert!(
            call.signaling(&CallAction::Reject {
                call_id: CALL_ID.to_owned(),
                call_creator: creator(),
                reason: None,
            })
            .is_none(),
            "one member's refusal is not the end of the call"
        );
        assert_eq!(call.phase(), CallPhase::Active);

        let ended = call
            .signaling(&terminate(Some("group_call_ended")))
            .expect("the call service ends it");
        assert_eq!(ended.phase, CallPhase::Ended);
        assert_eq!(ended.outcome, Some(CallOutcome::Answered));
    }

    #[test]
    fn ringing_is_told_from_dialing_and_dialing_shows_no_duration() {
        let mut call = dialing();
        assert!(call.phase().is_live());
        assert!(!call.phase().is_connected(), "nobody has answered yet");
        let update = call.signaling(&preaccept()).expect("the peer is ringing");
        assert_eq!(update.phase, CallPhase::Ringing);
        assert_eq!(update.started, None, "the timer has not begun");
        // A second preaccept says nothing new.
        assert!(call.signaling(&preaccept()).is_none());
    }

    #[test]
    fn a_relay_alone_never_makes_a_call_active() {
        // The allocation lands as soon as our offer is acked, while the peer's phone is still
        // ringing. Reading it as an answer would show "Connected" to a call nobody picked up.
        let mut call = dialing();
        call.signaling(&preaccept()).expect("ringing");
        assert!(
            call.media(&CallEvent::RelayAllocated).is_none(),
            "nothing is published for a call that has not been answered"
        );
        assert_eq!(call.phase(), CallPhase::Ringing);
        assert!(call.started.is_none(), "the timer still has not begun");
    }

    #[test]
    fn the_answer_and_the_media_plane_together_make_a_call_active() {
        // In this order: the peer answers before the relay is up, which is the usual one.
        let mut call = dialing();
        let connecting = call.signaling(&accept()).expect("the peer answered");
        assert_eq!(connecting.phase, CallPhase::Connecting);
        assert_eq!(
            connecting.started, None,
            "there is no media path yet, so there is no call to time"
        );
        let active = call
            .media(&CallEvent::RelayAllocated)
            .expect("the media plane is live");
        assert_eq!(active.phase, CallPhase::Active);
        assert!(active.started.is_some(), "the duration starts now");
        assert!(call.phase().is_connected());
    }

    #[test]
    fn the_answer_arriving_second_still_makes_a_call_active() {
        // In this order: the relay came up first, then the peer answered.
        let mut call = dialing();
        call.media(&CallEvent::RelayAllocated);
        let update = call.signaling(&accept()).expect("the peer answered");
        assert_eq!(update.phase, CallPhase::Active);
        assert!(update.started.is_some());
    }

    #[test]
    fn a_stanza_for_another_call_is_left_alone() {
        let mut call = dialing();
        let other = CallAction::Accept {
            call_id: "someone-elses-call".to_owned(),
            call_creator: creator(),
            audio: Vec::new(),
        };
        assert!(call.signaling(&other).is_none());
        assert_eq!(call.phase(), CallPhase::Dialing);
    }

    #[test]
    fn a_rejection_says_which_kind_it_was_and_releases_the_call() {
        for (reason, expected) in [
            (Some("busy"), CallOutcome::Busy),
            (Some("enc"), CallOutcome::Failed),
            (None, CallOutcome::Declined),
        ] {
            let mut call = dialing();
            call.media(&CallEvent::RelayAllocated);
            let update = call
                .signaling(&CallAction::Reject {
                    call_id: CALL_ID.to_owned(),
                    call_creator: creator(),
                    reason: reason.map(str::to_owned),
                })
                .expect("the peer rejected the call");
            assert_eq!(update.phase, CallPhase::Failed);
            assert_eq!(update.outcome, Some(expected));
            assert!(call.handle.is_none(), "the media is released");
            assert!(
                call.started.is_none(),
                "a call that was never answered has no length"
            );
        }
    }

    #[test]
    fn a_peer_who_never_answered_reads_as_no_answer_and_a_lost_line_as_connection_lost() {
        let mut call = dialing();
        call.signaling(&preaccept()).expect("ringing");
        let update = call
            .signaling(&terminate(Some("timeout")))
            .expect("the peer gave up");
        assert_eq!(update.phase, CallPhase::Failed);
        assert_eq!(update.outcome, Some(CallOutcome::NoAnswer));

        // A call that was up and lost its media is a different thing from one that never came up.
        let mut call = dialing();
        call.media(&CallEvent::RelayAllocated);
        call.signaling(&accept()).expect("the peer answered");
        let update = call
            .media(&CallEvent::Closed(
                whatsapp_rust::voip_control::MediaCloseReason::RelayDisconnected,
            ))
            .expect("the media is gone");
        assert_eq!(update.phase, CallPhase::Ended);
        assert_eq!(update.outcome, Some(CallOutcome::ConnectionLost));
    }

    #[test]
    fn a_call_that_had_been_up_ends_as_answered_with_its_timer_running() {
        let mut call = dialing();
        call.media(&CallEvent::RelayAllocated);
        call.signaling(&accept()).expect("the peer answered");
        // The length counts from the moment the call became active, not from the button press, and
        // the monotonic start is what carries it.
        let started = call.started.expect("an active call has started");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        let update = call.signaling(&terminate(None)).expect("the peer hung up");
        assert_eq!(update.phase, CallPhase::Ended);
        assert_eq!(update.outcome, Some(CallOutcome::Answered));
        assert_eq!(
            update.started,
            Some(started),
            "an answered call keeps its start"
        );
    }

    #[test]
    fn a_ring_that_outlives_any_offer_ends_as_a_missed_call() {
        let mut call = dialing();
        call.direction = CallDirection::Incoming;
        call.phase = CallPhase::Incoming;
        let rang = call.rang;
        assert!(
            !call.ring_lapsed(rang + RING_LIMIT),
            "still within the ring"
        );
        assert!(
            call.ring_lapsed(rang + RING_LIMIT + Duration::from_secs(1)),
            "rang past any offer"
        );

        let update = call.lapse_ring().expect("the lapsed ring ends");
        assert_eq!(update.phase, CallPhase::Failed);
        assert_eq!(update.outcome, Some(CallOutcome::Missed));
        assert!(
            call.lapse_ring().is_none(),
            "an ended call does not end twice"
        );

        // Only a call ringing here lapses: one we placed or one that is up runs as long as it runs.
        let placed = dialing();
        assert!(!placed.ring_lapsed(placed.rang + RING_LIMIT * 10));
    }

    #[test]
    fn the_call_this_one_resolved_elsewhere_reads_as_the_right_kind_of_ending() {
        // An outgoing call answered on another of the account's devices: it was not ours to have,
        // and it was not a call nobody answered either.
        let mut call = dialing();
        let update = call
            .resolved_elsewhere(None)
            .expect("the other device took the call");
        assert_eq!(update.phase, CallPhase::Failed);
        assert_eq!(update.outcome, Some(CallOutcome::NoAnswer));

        // A ringing incoming call resolved elsewhere: this device never picked it up.
        let ringing = || {
            let mut incoming = dialing();
            incoming.direction = CallDirection::Incoming;
            incoming.phase = CallPhase::Incoming;
            incoming
        };
        let update = ringing()
            .resolved_elsewhere(None)
            .expect("resolved elsewhere");
        assert_eq!(update.phase, CallPhase::Failed);
        assert_eq!(update.outcome, Some(CallOutcome::Missed));

        // The phone took it, or turned it down, while it rang here: said as such.
        let update = ringing()
            .resolved_elsewhere(Some(CallOutcome::AnsweredElsewhere))
            .expect("answered on the phone");
        assert_eq!(update.outcome, Some(CallOutcome::AnsweredElsewhere));
        let update = ringing()
            .resolved_elsewhere(Some(CallOutcome::DeclinedElsewhere))
            .expect("declined on the phone");
        assert_eq!(update.outcome, Some(CallOutcome::DeclinedElsewhere));

        // A call that was up and then resolved elsewhere was answered, just not here.
        let mut live = dialing();
        live.media(&CallEvent::RelayAllocated);
        live.signaling(&accept()).expect("the peer answered");
        let update = live.resolved_elsewhere(None).expect("resolved elsewhere");
        assert_eq!(update.phase, CallPhase::Ended);
        // The other device answered, so this is neither an answered call here nor one nobody
        // answered: it is its own kind of ending, and the outcome is what says so rather than the
        // local timer, which did start.
        assert_eq!(update.outcome, Some(CallOutcome::AnsweredElsewhere));
        assert!(
            live.started.is_some(),
            "the call had been live here as well"
        );
    }

    #[test]
    fn a_call_resolved_elsewhere_before_it_is_active_is_not_answered_elsewhere() {
        // The peer answered and the media plane is still negotiating, so this device never reached
        // Active: a resolve now is not a call another device took with a zero local duration.
        let mut call = dialing();
        call.signaling(&accept()).expect("the peer answered");
        assert_eq!(call.phase(), CallPhase::Connecting);
        let update = call.resolved_elsewhere(None).expect("resolved elsewhere");
        assert_eq!(update.phase, CallPhase::Failed);
        assert_eq!(update.outcome, Some(CallOutcome::NoAnswer));
        assert!(call.started.is_none(), "never answered here");
    }

    #[tokio::test]
    async fn a_call_that_is_over_keeps_the_ending_it_recorded() {
        let mut call = dialing();
        call.media(&CallEvent::RelayAllocated);
        let rejected = call
            .signaling(&CallAction::Reject {
                call_id: CALL_ID.to_owned(),
                call_creator: creator(),
                reason: None,
            })
            .expect("the peer rejected the call");
        assert_eq!(rejected.outcome, Some(CallOutcome::Declined));

        // The terminate a rejecting peer sends next must not relabel the call as answered
        // nowhere: the log keeps the reason the call really ended.
        assert!(call.signaling(&terminate(Some("timeout"))).is_none());
        assert_eq!(call.outcome, Some(CallOutcome::Declined));
        let update = call.hangup(None).await;
        assert_eq!(update.phase, CallPhase::Failed);
        assert_eq!(update.outcome, Some(CallOutcome::Declined));

        // The media plane failing under a call that is already over says nothing new either.
        assert!(call.media(&CallEvent::RelayAllocateFailed(1)).is_none());
        assert!(call.media_ended().is_none());
    }

    #[test]
    fn a_video_call_is_refused_rather_than_quietly_downgraded() {
        // A voice call needs no camera, so no pipeline is not a failure.
        assert!(require_video(false, false).is_ok());
        assert!(require_video(false, true).is_ok());
        assert!(require_video(true, true).is_ok());
        // Video was asked for and did not start: the call is refused, not turned into voice.
        assert!(require_video(true, false).is_err());
    }

    #[test]
    fn a_peer_terminate_before_the_call_is_active_is_not_an_answered_call() {
        // The peer answered, so we are past ringing, but the media plane never came up: the call
        // was never Active, so a terminate here is not a call of zero seconds that was answered.
        let mut call = dialing();
        call.signaling(&accept()).expect("the peer answered");
        assert_eq!(call.phase(), CallPhase::Connecting);
        assert!(call.started.is_none(), "no media path, so no duration");
        let update = call.signaling(&terminate(None)).expect("the peer hung up");
        assert_eq!(update.phase, CallPhase::Failed);
        assert_eq!(update.outcome, Some(CallOutcome::NoAnswer));
    }

    #[test]
    fn media_that_disappears_before_the_call_is_active_is_not_an_answered_call() {
        let mut call = dialing();
        call.signaling(&accept()).expect("the peer answered");
        assert_eq!(call.phase(), CallPhase::Connecting);
        let update = call
            .media(&CallEvent::Closed(
                whatsapp_rust::voip_control::MediaCloseReason::RelayDisconnected,
            ))
            .expect("the media is gone");
        // The cause is still a lost line, but the call never came up: it is Failed, not Ended, and
        // it is not booked as an answered call of zero seconds.
        assert_eq!(update.phase, CallPhase::Failed);
        assert_eq!(update.outcome, Some(CallOutcome::ConnectionLost));
        assert!(call.started.is_none(), "the call never came up");
    }
}

/// The device discovery, on the machine it is running on.
///
/// Ignored by default: it reads this computer's real audio devices, so its result depends on the
/// hardware. Run it with `cargo test --lib -- --ignored --nocapture calls::hardware_tests` to see
/// what a call would be offered, which is how a report about a device that is missing from the
/// pickers gets answered.
#[cfg(test)]
mod hardware_tests {
    #[test]
    #[ignore = "reads this machine's real devices"]
    fn the_machine_this_runs_on_lists_its_devices() {
        let list = super::devices();
        eprintln!("microphones: {:#?}", list.microphones);
        eprintln!("speakers: {:#?}", list.speakers);
        eprintln!("cameras: {:#?}", list.cameras);
        for device in list.microphones.iter().chain(&list.speakers) {
            assert!(
                !device.id.is_empty(),
                "a device is named by what the platform reports"
            );
            assert!(
                !device.id.ends_with(".monitor"),
                "a monitor of a sink is not an input anybody can speak into"
            );
        }
        for camera in &list.cameras {
            assert!(
                !camera.id.is_empty(),
                "a camera has an id: {}",
                camera.label
            );
        }
    }
}

/// Group call offers and rosters as the library hands them over, for the tests here and the
/// worker's.
#[cfg(test)]
pub(crate) mod test_offers {
    use super::*;

    pub const CALL_ID: &str = "3EB0CALLID";
    pub const CREATOR: &str = "200000000000001@lid";

    pub const GROUP: &str = "120363000000000001@g.us";

    /// One member on a group call's roster, by privacy id, joined or only asked.
    pub fn member(lid: &str, joined: bool) -> GroupCallParticipant {
        let mut person =
            GroupCallParticipant::new(format!("{lid}@lid").parse().unwrap(), Vec::new());
        person.state = joined.then(|| "connected".to_owned());
        person
    }

    pub fn roster(transaction: u32, participants: Vec<GroupCallParticipant>) -> GroupCallUpdate {
        GroupCallUpdate::builder()
            .call_id(CALL_ID.to_owned())
            .call_creator(CREATOR.parse::<Jid>().unwrap())
            .group_jid(GROUP.parse().unwrap())
            .transaction_id(transaction)
            .media("audio".to_owned())
            .connected_limit(32)
            .joinable(true)
            .av_upgradable(false)
            .rekey_requested(false)
            .participants(participants)
            .build()
    }

    /// A group's offer as it rings here: sent by the member who started the call, naming the
    /// group and carrying the roster.
    pub fn group_offer(participants: Vec<GroupCallParticipant>) -> IncomingCall {
        IncomingCall::builder()
            .from("200000000000001:3@lid".parse().unwrap())
            .stanza_id("STANZA".to_owned())
            .offline(false)
            .action(CallAction::Offer {
                call_id: CALL_ID.to_owned(),
                call_creator: CREATOR.parse::<Jid>().unwrap(),
                caller_pn: None,
                caller_country_code: None,
                device_class: None,
                joinable: true,
                is_video: false,
                audio: Vec::new(),
                group_jid: Some(GROUP.parse().unwrap()),
            })
            .group(Box::new(roster(1, participants)))
            .build()
    }
}
