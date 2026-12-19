use super::*;

#[cfg(test)]
pub(super) mod bubble_detail_tests {
    use super::app;
    use super::samples::*;
pub(super) use super::*;

    /// Runs frames at `size` and returns the last frame's shapes.
    fn frames(
        app: &mut App,
        ctx: &egui::Context,
        size: egui::Vec2,
    ) -> Vec<egui::epaint::ClippedShape> {
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| {
                    let ctx = ui.ctx().clone();
                    app.background_frame(&ctx);
                    app.frame_ui(ui);
                },
            );
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        shapes
    }

    fn rect(ctx: &egui::Context, id: egui::Id) -> Option<egui::Rect> {
        ctx.data(|data| data.get_temp::<egui::Rect>(id))
    }

    /// The `bubbles` page in both Messages palettes: every message of the
    /// sample is drawn, and only each run's last balloon curls a tail out of
    /// its side, as far as Apple's reaches at WhatsappBro's text size; a lone
    /// photo leaves the tail to the balloon after it. All of it fits a 1280
    /// by 800 window.
    #[test]
    fn messages_balloons_tail_only_the_last_of_each_run() {
        // These runs belong to one day. Near midnight a real clock puts a
        // day boundary between them, correctly giving another bubble a tail.
        let _clock = crate::util::fixed_clock::set(crate::util::fixed_clock::Clock {
            // 14:00 UTC on Wednesday 11 March 2026.
            now: 1_773_237_600,
            zone: jiff::tz::TimeZone::UTC,
            twelve_hour: false,
        });
        const SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);
        let reach = crate::ui::widgets::balloon::TIP[0] * crate::ui::widgets::MESSAGES_SCALE;
        for page in ["bubbles,messages", "bubbles,messages-light"] {
            let mut app = app();
            let ctx = egui::Context::default();
            app.attach(&ctx);
            apply_flags(&mut app, Some(page));
            let shapes = frames(&mut app, &ctx, SIZE);
            let chat = SAMPLES[0].id;
            let meshes: Vec<egui::Rect> = shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Mesh(mesh) if mesh.texture_id == egui::TextureId::default() => {
                        Some(egui::Rect::from_points(
                            &mesh.vertices.iter().map(|v| v.pos).collect::<Vec<_>>(),
                        ))
                    }
                    _ => None,
                })
                .collect();
            let out_past = |id: &str, own: bool| {
                let bubble = rect(
                    &ctx,
                    crate::ui::conversation::bubble_id(chat, id).with("rect"),
                )
                .unwrap_or_else(|| panic!("{page}: {id} is drawn"));
                let balloon = meshes
                    .iter()
                    .find(|mesh| {
                        (mesh.top() - bubble.top()).abs() < 1.5
                            && (mesh.bottom() - bubble.bottom()).abs() < 1.5
                            && mesh.contains(bubble.center())
                    })
                    .unwrap_or_else(|| panic!("{page}: {id} has a balloon"));
                if own {
                    balloon.right() - bubble.right()
                } else {
                    bubble.left() - balloon.left()
                }
            };
            for (id, own, tailed) in [
                ("bubbles-in-1", false, false),
                ("bubbles-in-2", false, true),
                ("bubbles-out-1", true, false),
                ("bubbles-out-2", true, false),
                ("bubbles-out-3", true, true),
                ("bubbles-in-4", false, true),
                ("bubbles-out-4", true, true),
            ] {
                let past = out_past(id, own);
                if tailed {
                    assert!(
                        (past - reach).abs() < 1.0,
                        "{page}: {id}'s tail reaches {past}, not {reach}"
                    );
                } else {
                    assert!(past < 1.0, "{page}: {id} has a tail ({past})");
                }
            }
            // Every row, the lone photo included, shows in the window: the
            // view is not scrolled past the first runs.
            for id in [
                "bubbles-in-1",
                "bubbles-in-2",
                "bubbles-out-1",
                "bubbles-out-2",
                "bubbles-out-3",
                "bubbles-in-3",
                "bubbles-in-4",
                "bubbles-out-4",
            ] {
                let shown = rect(
                    &ctx,
                    crate::ui::conversation::bubble_id(chat, id).with("rect"),
                )
                .unwrap_or_else(|| panic!("{page}: {id} is drawn"));
                assert!(
                    shown.top() >= 0.0 && shown.bottom() <= SIZE.y,
                    "{page}: {id} is off the 1280 by 800 window at {shown:?}"
                );
            }
        }
    }

    fn photos() -> (App, egui::Context) {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some("photos"));
        frames(&mut app, &ctx, egui::vec2(1180.0, 1400.0));
        (app, ctx)
    }

    /// Their voice message carries a dot until it is heard; ours never does.
    #[test]
    fn an_unheard_voice_message_has_a_dot() {
        for (from_me, status, dot) in [
            (false, Delivery::None, true),
            (false, Delivery::Played, false),
            (true, Delivery::Read, false),
        ] {
            let mut app = app();
            apply_flags(&mut app, Some("audio-types"));
            let chat = app.open_chat.clone().unwrap();
            for row in &mut app.conversations.get_mut(&chat).unwrap().messages {
                row.from_me = from_me;
                row.status = status;
            }
            let ctx = egui::Context::default();
            app.attach(&ctx);
            frames(&mut app, &ctx, egui::vec2(1180.0, 780.0));
            let bubble = crate::ui::conversation::bubble_id(&chat, "audio-original");
            let shown = rect(&ctx, bubble.with("unheard"));
            assert_eq!(shown.is_some(), dot, "from me: {from_me}, {status:?}");
            if let Some(shown) = shown {
                let frame = rect(&ctx, bubble.with("rect")).expect("voice bubble drawn");
                assert!(frame.contains_rect(shown), "the dot is inside its bubble");
            }
            assert!(
                rect(
                    &ctx,
                    crate::ui::conversation::bubble_id(&chat, "audio-file").with("unheard")
                )
                .is_none(),
                "an audio file has no dot"
            );
        }
    }

    /// Both audio types keep their own player treatment and forwarding label
    /// across themes, bubble sides, download states, and narrow layouts.
    #[test]
    fn audio_files_have_a_track_and_music_badge_independent_of_forwarding() {
        for light in [false, true] {
            for from_me in [false, true] {
                for downloaded in [false, true] {
                    for width in [1180.0, 560.0] {
                        let mut app = app();
                        apply_flags(
                            &mut app,
                            Some(if light {
                                "audio-types,light"
                            } else {
                                "audio-types"
                            }),
                        );
                        let chat = app.open_chat.clone().unwrap();
                        let audio_path = app
                            .account()
                            .dirs
                            .media_cache_dir()
                            .join("synthetic-audio.ogg");
                        for row in &mut app.conversations.get_mut(&chat).unwrap().messages {
                            row.from_me = from_me;
                            if downloaded && let Content::Audio { media, .. } = &mut row.content {
                                media.path = Some(audio_path.clone());
                            }
                        }
                        let ctx = egui::Context::default();
                        app.attach(&ctx);
                        frames(&mut app, &ctx, egui::vec2(width, 780.0));
                        for (id, voice, forwarded) in [
                            ("audio-original", true, false),
                            ("audio-file", false, false),
                            ("audio-forwarded", false, true),
                        ] {
                            let bubble = crate::ui::conversation::bubble_id(&chat, id);
                            let frame =
                                rect(&ctx, bubble.with("rect")).expect("audio bubble drawn");
                            assert_eq!(rect(&ctx, bubble.with("voice-waveform")).is_some(), voice);
                            assert_eq!(rect(&ctx, bubble.with("audio-track")).is_some(), !voice);
                            let badge = rect(&ctx, bubble.with("audio-file"));
                            assert_eq!(badge.is_some(), !voice);
                            if let Some(badge) = badge {
                                assert!(frame.contains_rect(badge), "music badge fits in bubble");
                            }
                            let chip =
                                rect(&ctx, crate::ui::conversation::speed_chip_id(&chat, id));
                            assert_eq!(
                                chip.is_some(),
                                downloaded,
                                "playable audio retains speed control"
                            );
                            if let Some(chip) = chip {
                                assert!(frame.contains_rect(chip), "speed control fits in bubble");
                            }
                            assert_eq!(rect(&ctx, bubble.with("forwarded")).is_some(), forwarded);
                        }
                    }
                }
            }
        }
    }

    /// "Forwarded" sits at the start of the bubble, just under its top, on
    /// incoming and own messages alike (#250).
    #[test]
    fn the_forwarded_label_starts_at_the_bubble_start_on_both_sides() {
        let (_app, ctx) = photos();
        let chat = SAMPLES[0].id;
        for id in ["photos-forwarded-in", "photos-forwarded-out", "photos-in"] {
            let bubble = crate::ui::conversation::bubble_id(chat, id);
            let frame = rect(&ctx, bubble.with("rect")).expect("the bubble was drawn");
            let label = rect(&ctx, bubble.with("forwarded")).expect("the label was drawn");
            assert!(
                (label.left() - (frame.left() + 10.0)).abs() < 0.5,
                "{id}: the label starts at the bubble's start ({label:?} in {frame:?})"
            );
            assert!(
                label.top() - frame.top() <= 7.0,
                "{id}: the label sits just under the bubble's top ({label:?} in {frame:?})"
            );
        }
        let bubble = crate::ui::conversation::bubble_id(chat, "photos-in");
        let label = rect(&ctx, bubble.with("forwarded")).unwrap();
        let picture = rect(&ctx, bubble.with("picture")).expect("the picture was drawn");
        assert!(
            picture.top() - label.bottom() <= 3.5,
            "the picture follows the label closely ({label:?}, {picture:?})"
        );
    }

    /// A picture without a caption carries its time and ticks over its
    /// bottom corner, and its bubble closes just under it; with a caption
    /// they stay on the caption's line below the picture (#251).
    #[test]
    fn a_picture_without_a_caption_carries_its_time_over_its_corner() {
        let (_app, ctx) = photos();
        let chat = SAMPLES[0].id;
        for id in ["photos-in", "photos-out"] {
            let bubble = crate::ui::conversation::bubble_id(chat, id);
            let frame = rect(&ctx, bubble.with("rect")).expect("the bubble was drawn");
            let picture = rect(&ctx, bubble.with("picture")).expect("the picture was drawn");
            let footer = rect(&ctx, crate::ui::conversation::footer_id(chat, id))
                .expect("the time was drawn");
            assert!(
                picture.contains_rect(footer),
                "{id}: the time is over the picture ({footer:?} in {picture:?})"
            );
            assert!(
                picture.right() - footer.right() <= 12.0
                    && picture.bottom() - footer.bottom() <= 8.0,
                "{id}: the time sits in the picture's bottom corner ({footer:?} in {picture:?})"
            );
            assert!(
                frame.bottom() - picture.bottom() <= 7.0,
                "{id}: no strip under the picture ({picture:?} in {frame:?})"
            );
            assert!(
                (frame.left() - picture.left()).abs() < 0.5
                    && (frame.right() - picture.right()).abs() < 0.5,
                "{id}: the full-bleed picture touches the bubble edges ({picture:?} in {frame:?})"
            );
        }
        let bubble = crate::ui::conversation::bubble_id(chat, "photos-caption");
        let picture = rect(&ctx, bubble.with("picture")).expect("the captioned picture");
        let footer = rect(
            &ctx,
            crate::ui::conversation::footer_id(chat, "photos-caption"),
        )
        .expect("the captioned picture's time");
        assert!(
            footer.top() >= picture.bottom(),
            "with a caption the time stays below the picture ({footer:?}, {picture:?})"
        );
    }

    /// A voice message carries its time and ticks on the duration's line,
    /// as on the phone, rather than on a line of their own under it.
    #[test]
    fn a_voice_message_keeps_its_time_on_the_duration_line() {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some("voice"));
        frames(&mut app, &ctx, egui::vec2(1180.0, 1400.0));
        let chat = SAMPLES[0].id;
        for id in ["ada-voice", "you-voice"] {
            let frame = rect(
                &ctx,
                crate::ui::conversation::bubble_id(chat, id).with("rect"),
            )
            .expect("the bubble was drawn");
            let footer = rect(&ctx, crate::ui::conversation::footer_id(chat, id))
                .expect("the time was drawn");
            assert!(
                frame.contains_rect(footer),
                "{id}: the time is inside the bubble ({footer:?} in {frame:?})"
            );
            assert!(
                frame.bottom() - footer.bottom() <= 8.0,
                "{id}: the bubble closes under the time ({footer:?} in {frame:?})"
            );
            assert!(
                frame.height() <= 60.0,
                "{id}: no line of its own for the time ({footer:?} in {frame:?})"
            );
        }
    }

    /// A chat with unsent text shows it in its row, after an accent
    /// "Draft:", while the open chat's text stays in the composer (#245).
    #[test]
    fn a_chat_with_a_draft_shows_it_in_the_list() {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some("drafts"));
        let ordered = app.visible_chats();
        assert_eq!(ordered[0].id, SAMPLES[0].id, "the pin stays above drafts");
        assert_eq!(ordered[1].id, SAMPLES[2].id, "the newer draft follows pins");
        assert_eq!(
            ordered[2].id, SAMPLES[3].id,
            "drafts precede newer messages"
        );
        let shapes = frames(&mut app, &ctx, egui::vec2(1180.0, 780.0));
        let texts: Vec<(String, egui::Color32)> = shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    text.galley
                        .job
                        .sections
                        .first()
                        .map_or(text.fallback_color, |section| section.format.color),
                )),
                _ => None,
            })
            .collect();
        let labels: Vec<_> = texts
            .iter()
            .filter(|(text, _)| text.trim() == "Draft:")
            .collect();
        assert_eq!(labels.len(), 2, "two rows carry a draft: {texts:?}");
        assert!(
            labels.iter().all(|(_, color)| *color == app.palette.accent),
            "the label is in the accent: {labels:?}"
        );
        assert!(
            texts
                .iter()
                .any(|(text, _)| text.starts_with("Sounds good, see you at")),
            "a draft reads on one line: {texts:?}"
        );
        assert_eq!(
            app.draft_preview(SAMPLES[2].id).as_deref(),
            Some("Sounds good, see you at the station")
        );
        assert_eq!(
            app.draft_preview(SAMPLES[0].id),
            None,
            "the open chat's text is in the composer"
        );
        app.drafts.insert(SAMPLES[1].id.into(), " \n ".into());
        assert_eq!(
            app.draft_preview(SAMPLES[1].id),
            None,
            "blank text is no draft"
        );
    }

    /// In a wide window the settings keep their width and sit in the
    /// middle of the page instead of against its left edge (#242).
    #[test]
    fn the_settings_column_is_centred_in_a_wide_window() {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        apply_flags(&mut app, Some("settings"));
        let column = |ctx: &egui::Context| {
            ctx.data(|data| data.get_temp::<egui::Rangef>(crate::ui::settings::column_id()))
                .expect("the settings were drawn")
        };
        let mut columns = Vec::new();
        for width in [1400.0, 1800.0] {
            frames(&mut app, &ctx, egui::vec2(width, 900.0));
            let drawn = column(&ctx);
            assert!((drawn.span() - 640.0).abs() < 0.5, "{drawn:?}");
            columns.push(drawn);
        }
        let moved = columns[1].center() - columns[0].center();
        assert!(
            (moved - 200.0).abs() < 1.0,
            "the column follows the middle of the page: moved {moved}"
        );
        // A narrow page keeps the usual margins instead.
        frames(&mut app, &ctx, egui::vec2(900.0, 900.0));
        assert!(column(&ctx).span() < 640.0, "{:?}", column(&ctx));
    }

    /// The background history row's title fits on its line in every
    /// language, instead of ending in an ellipsis. Checked in a window
    /// narrower than the default (where the longer earlier title was already
    /// cut short here), so a wider system font still has room.
    #[test]
    fn the_older_history_title_fits_in_every_language() {
        /// Every text drawn, and whether it was cut short with an ellipsis.
        fn texts(shape: &egui::Shape, out: &mut Vec<(String, bool)>) {
            match shape {
                egui::Shape::Text(text) => {
                    out.push((text.galley.text().to_owned(), text.galley.elided))
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
                _ => {}
            }
        }
        for locale in crate::i18n::Locale::ALL {
            let mut app = app();
            let ctx = egui::Context::default();
            app.attach(&ctx);
            let title = crate::i18n::gettext(locale, "Fetch older history").into_owned();
            apply_flags(&mut app, Some("settings"));
            app.locale = locale;
            app.settings_search = title.clone();
            let mut drawn = Vec::new();
            // The wide sidebar takes 168 points alongside the list.
            for clipped in &frames(&mut app, &ctx, egui::vec2(1080.0, 780.0)) {
                texts(&clipped.shape, &mut drawn);
            }
            let titles: Vec<bool> = drawn
                .iter()
                .filter(|(text, _)| *text == title)
                .map(|(_, elided)| *elided)
                .collect();
            assert!(!titles.is_empty(), "{locale:?}: {title:?} is not drawn");
            assert!(
                !titles.contains(&true),
                "{locale:?}: {title:?} is cut short"
            );
        }
    }
}

/// The call screen as a window: what opens it, what puts it aside without ending the call, and the
/// one control that does end it.
#[cfg(test)]
pub(super) mod call_surface_tests {
    use super::{app, frame_with};
    use super::samples::*;
pub(super) use super::*;
    use crate::model::Action;

    /// A key press, as egui reports one.
    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// A running call takes the screen, with the window attached to it.
    fn on_a_call() -> (App, egui::Context) {
        let mut app = app();
        apply_flags(&mut app, Some("call-active"));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        (app, ctx)
    }

    /// The labels one frame publishes to a screen reader, after the surface has settled.
    fn labels(app: &mut App, ctx: &egui::Context) -> Vec<String> {
        labelled(app, ctx)
            .into_iter()
            .map(|(label, _)| label)
            .collect()
    }

    /// The labels one frame publishes, with whether each control is disabled.
    fn labelled(app: &mut App, ctx: &egui::Context) -> Vec<(String, bool)> {
        let mut labels = Vec::new();
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1180.0, 780.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let ctx = ui.ctx().clone();
                    app.background_frame(&ctx);
                    app.frame_ui(ui);
                },
            );
            output.textures_delta.clear();
            labels = output
                .platform_output
                .accesskit_update
                .expect("accessibility tree")
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    node.label()
                        .map(|label| (label.to_owned(), node.is_disabled()))
                })
                .collect();
        }
        labels
    }

    #[test]
    fn escape_leaves_full_screen_before_it_puts_the_call_aside() {
        let (mut app, ctx) = on_a_call();
        app.actions.push(Action::ToggleCallFullscreen);
        frame_with(&mut app, &ctx, Vec::new());
        assert!(app.call_fullscreen, "the surface takes the whole screen");
        assert!(!app.call_surface_hidden);

        frame_with(&mut app, &ctx, vec![key(egui::Key::Escape)]);
        assert!(!app.call_fullscreen, "escape leaves full screen");
        assert!(
            !app.call_surface_hidden,
            "and the call screen is still the screen"
        );
        assert_eq!(
            app.call.as_ref().map(|call| call.phase),
            Some(CallPhase::Active),
            "a window state is not a call state"
        );

        frame_with(&mut app, &ctx, vec![key(egui::Key::Escape)]);
        assert!(
            app.call_surface_hidden,
            "a second escape is the same move the back button makes"
        );
        assert_eq!(
            app.call.as_ref().map(|call| call.phase),
            Some(CallPhase::Active),
            "and the call runs on behind the bar"
        );
    }

    #[test]
    fn only_the_hang_up_button_ends_a_call() {
        let (mut app, ctx) = on_a_call();
        app.backend.record_demo_commands();
        app.actions.push(Action::ToggleCallFullscreen);
        frame_with(&mut app, &ctx, Vec::new());
        // Everything a reader can do to the window short of hanging up.
        frame_with(&mut app, &ctx, vec![key(egui::Key::Escape)]);
        frame_with(&mut app, &ctx, vec![key(egui::Key::Escape)]);
        app.actions.push(Action::ReturnToCall);
        frame_with(&mut app, &ctx, Vec::new());
        app.actions.push(Action::ToggleCallFullscreen);
        frame_with(&mut app, &ctx, Vec::new());
        frame_with(&mut app, &ctx, vec![key(egui::Key::Escape)]);
        let hang_ups = |commands: Vec<crate::backend::Command>| {
            commands
                .into_iter()
                .filter(|command| matches!(command, crate::backend::Command::HangupCall))
                .count()
        };
        assert_eq!(
            hang_ups(app.backend.take_demo_commands()),
            0,
            "stepping away, returning, and full screen never hang up"
        );
        app.actions.push(Action::HangupCall);
        frame_with(&mut app, &ctx, Vec::new());
        assert_eq!(
            hang_ups(app.backend.take_demo_commands()),
            1,
            "the hang-up button is the one that ends the call"
        );
    }

    #[test]
    fn an_incoming_call_stays_on_screen_until_it_is_answered_or_declined() {
        let mut app = app();
        apply_flags(&mut app, Some("call"));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.backend.record_demo_commands();
        // Escape is not an answer and not a refusal, so the ringing call stays where it can be
        // answered.
        frame_with(&mut app, &ctx, vec![key(egui::Key::Escape)]);
        assert!(!app.call_surface_hidden, "the ringing call is still there");
        assert_eq!(
            app.call.as_ref().map(|call| call.phase),
            Some(CallPhase::Incoming)
        );
        assert!(
            !app.backend
                .take_demo_commands()
                .iter()
                .any(|command| matches!(
                    command,
                    crate::backend::Command::AnswerCall | crate::backend::Command::DeclineCall
                )),
            "escape neither answers nor declines"
        );
    }

    #[test]
    fn the_bar_brings_the_call_screen_back() {
        let (mut app, ctx) = on_a_call();
        ctx.enable_accesskit();
        app.actions.push(Action::LeaveCallSurface);
        let bar = labels(&mut app, &ctx);
        assert!(
            bar.contains(&"Return to the call".to_owned()),
            "the bar offers the way back: {bar:?}"
        );
        assert!(
            !bar.contains(&"Hide the call screen".to_owned()),
            "and the surface that was put aside is not on screen: {bar:?}"
        );
        assert_eq!(
            app.call.as_ref().map(|call| call.phase),
            Some(CallPhase::Active),
            "the bar is only ever a way back to a call that is still up"
        );

        app.actions.push(Action::ReturnToCall);
        let screen = labels(&mut app, &ctx);
        assert!(
            screen.contains(&"Hide the call screen".to_owned()),
            "the surface comes back: {screen:?}"
        );
        assert!(
            !screen.contains(&"Return to the call".to_owned()),
            "and the bar goes with it: {screen:?}"
        );
        assert_eq!(
            app.call.as_ref().map(|call| call.phase),
            Some(CallPhase::Active),
            "returning is not a new call"
        );
    }

    /// The bar is a way back to a call that is still up, so it goes when the call does.
    #[test]
    fn the_bar_leaves_with_the_call_it_belongs_to() {
        let (mut app, ctx) = on_a_call();
        ctx.enable_accesskit();
        app.actions.push(Action::LeaveCallSurface);
        frame_with(&mut app, &ctx, Vec::new());
        let bar = labels(&mut app, &ctx);
        assert!(
            bar.contains(&"Return to the call".to_owned()),
            "the call is still up behind the bar: {bar:?}"
        );

        let call = app.call.as_mut().expect("a call is up");
        call.phase = CallPhase::Ended;
        call.outcome = Some(crate::calls::CallOutcome::Answered);
        let after = labels(&mut app, &ctx);
        assert!(
            !after.contains(&"Return to the call".to_owned()),
            "a call that is over has no way back: {after:?}"
        );
    }

    /// A locked chat's farewell, and any call the reader put aside, still ends behind the bar.
    ///
    /// `call_surface_hidden` is set for a locked call's terminal snapshot, but the surface only
    /// looked at the bar while the phase was live, so the four-second farewell painted the whole
    /// window once more and announced that a hidden chat had a call. A hidden snapshot stays behind
    /// the bar whatever the phase.
    #[test]
    fn a_hidden_farewell_stays_behind_the_bar() {
        let (mut app, ctx) = on_a_call();
        ctx.enable_accesskit();
        app.call_surface_hidden = true;
        let call = app.call.as_mut().expect("a call is up");
        call.phase = CallPhase::Ended;
        call.outcome = Some(crate::calls::CallOutcome::Answered);
        let shown = labels(&mut app, &ctx);
        for absent in ["Full screen", "Mute", "Hang up"] {
            assert!(
                !shown.contains(&absent.to_owned()),
                "a hidden farewell must not paint the call surface: {absent} in {shown:?}"
            );
        }
    }

    /// A call that is over offers no control: the backend has already released the runtime.
    ///
    /// The farewell keeps the controls it was drawn with so the outcome reads where the call was,
    /// but the red Hang up stayed enabled, so a click sent a command nobody was listening for and
    /// the screen offered an action for a call that had ended.
    #[test]
    fn the_farewell_offers_no_action_for_a_call_that_is_over() {
        let (mut app, ctx) = on_a_call();
        ctx.enable_accesskit();
        let call = app.call.as_mut().expect("a call is up");
        call.phase = CallPhase::Ended;
        call.outcome = Some(crate::calls::CallOutcome::Answered);
        let shown = labelled(&mut app, &ctx);
        for tip in ["Mute", "Hang up"] {
            let control = shown.iter().find(|(label, _)| label == tip);
            assert!(
                matches!(control, Some((_, true))),
                "{tip} is disabled once the call is over: {shown:?}"
            );
        }
    }

    /// A group's chat offers a voice and a video call in its header, as a person's does, while
    /// group calls are on; a channel's offers neither.
    #[test]
    fn a_groups_header_offers_calls() {
        let _on = crate::calls::override_group_calls(true);
        let (mut app, ctx) = header_app();
        let shown = labels(&mut app, &ctx);
        for expected in ["Voice call", "Video call"] {
            assert!(
                shown.contains(&expected.to_owned()),
                "{expected} is in the group's header: {shown:?}"
            );
        }

        let channel = SAMPLES
            .iter()
            .find(|sample| sample.id.ends_with("@newsletter"))
            .unwrap()
            .id;
        app.open_chat = Some(channel.into());
        let shown = labels(&mut app, &ctx);
        assert!(
            !shown.contains(&"Voice call".to_owned()),
            "a channel has no call button: {shown:?}"
        );
    }

    /// With group calls off, a group's header has no call buttons, and a person's keeps them.
    #[test]
    fn with_group_calls_off_a_groups_header_offers_no_calls() {
        let _off = crate::calls::override_group_calls(false);
        let (mut app, ctx) = header_app();
        let shown = labels(&mut app, &ctx);
        for absent in ["Voice call", "Video call"] {
            assert!(
                !shown.contains(&absent.to_owned()),
                "{absent} is not in the group's header: {shown:?}"
            );
        }
        let person = SAMPLES
            .iter()
            .find(|sample| sample.id.ends_with("@s.whatsapp.net"))
            .unwrap()
            .id;
        app.open_chat = Some(person.into());
        let shown = labels(&mut app, &ctx);
        assert!(
            shown.contains(&"Voice call".to_owned()),
            "a person's chat still calls: {shown:?}"
        );
    }

    /// The demo with a group's chat open, ready to read its header's labels.
    fn header_app() -> (App, egui::Context) {
        let mut app = app();
        let group = SAMPLES
            .iter()
            .find(|sample| sample.id.ends_with("@g.us"))
            .unwrap()
            .id;
        app.open_chat = Some(group.into());
        let ctx = egui::Context::default();
        app.attach(&ctx);
        ctx.enable_accesskit();
        (app, ctx)
    }

    /// A group call that only the phone can answer leaves the screen alone and says so, naming
    /// who is calling which group.
    #[test]
    fn a_group_call_on_the_phone_only_is_a_notice() {
        let mut app = app();
        apply_flags(&mut app, Some("call-group-on-phone"));
        assert!(app.call.is_none(), "no call screen");
        let notice = app
            .toasts
            .iter()
            .find(|toast| toast.message.contains("answer on your phone"))
            .expect("the window says so");
        let group = app.chat_title_of(SAMPLES[1].id);
        assert!(notice.message.contains(&group), "{}", notice.message);
    }

    /// A call we started in a group is drawn as the group's, ringing everyone on it: nobody has
    /// joined, so each reads as invited, and nobody is named as having rung.
    #[test]
    fn a_group_call_we_started_rings_its_members() {
        let mut app = app();
        apply_flags(&mut app, Some("call-group-calling"));
        assert_eq!(app.call_name(), "Rust Berlin");
        assert_eq!(app.call_caller_name(), None);
        assert!(app.call_people().iter().all(|person| !person.joined));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        ctx.enable_accesskit();
        let shown = labels(&mut app, &ctx);
        assert!(shown.contains(&"Hang up".to_owned()), "{shown:?}");
    }

    /// A group's call rings under the group's name and says who started it, and once up it has a
    /// tile for everyone on its roster, saying who has not joined. A voice call in a group offers
    /// no camera: WhatsApp takes video only in a group call that began as one.
    #[test]
    fn a_group_call_names_its_group_who_rang_and_who_is_on_it() {
        let mut ringing = app();
        apply_flags(&mut ringing, Some("call-group"));
        assert_eq!(ringing.call_name(), "Rust Berlin", "named by its group");
        let caller = ringing.call_caller_name();
        assert_eq!(caller.as_deref(), Some("Jonas"));
        let call = ringing.call.clone().unwrap();
        assert_eq!(
            crate::ui::call::incoming_text(ringing.locale, &call, caller.as_deref()),
            "Group voice call from Jonas"
        );

        let mut running = app();
        apply_flags(&mut running, Some("call-group-active"));
        let people: Vec<(String, bool)> = running
            .call_people()
            .into_iter()
            .map(|person| (person.name, person.joined))
            .collect();
        assert_eq!(
            people,
            [
                ("Jonas".to_owned(), true),
                ("Mira".to_owned(), true),
                ("Tom".to_owned(), true),
                ("Ada Lovelace".to_owned(), true),
                ("Grace Hopper".to_owned(), false),
            ]
        );
        let ctx = egui::Context::default();
        running.attach(&ctx);
        ctx.enable_accesskit();
        let shown = labels(&mut running, &ctx);
        for expected in ["Mute", "Devices", "Hang up"] {
            assert!(
                shown.contains(&expected.to_owned()),
                "{expected} is on the call screen: {shown:?}"
            );
        }
        assert!(
            !shown.contains(&"Start video".to_owned()),
            "a group voice call offers no camera: {shown:?}"
        );

        // A locked group's call names nobody on it.
        let group = running.call.as_ref().unwrap().chat.clone();
        for chat in running.chats.iter_mut().filter(|chat| chat.id == group) {
            chat.locked = true;
        }
        running.settings.set_chat_lock_code(Some("test-code"));
        assert!(running.call_people().is_empty());
        assert_eq!(
            running.call_self().map(|me| me.name).as_deref(),
            Some("You"),
            "our own tile is ours to name"
        );
        assert_eq!(running.call_caller_name(), None);
    }

    #[test]
    fn the_call_screen_labels_every_control_it_offers() {
        let (mut running, ctx) = on_a_call();
        ctx.enable_accesskit();
        let screen = labels(&mut running, &ctx);
        for expected in [
            "Hide the call screen",
            "Full screen",
            "Mute",
            "Start video",
            "Devices",
            "Hang up",
        ] {
            assert!(
                screen.contains(&expected.to_owned()),
                "missing accessible label: {expected}"
            );
        }
        // The same controls say what they do when pressed, not just which button they are.
        running.actions.push(Action::ToggleCallFullscreen);
        let full = labels(&mut running, &ctx);
        assert!(
            full.contains(&"Exit full screen".to_owned()),
            "the full-screen control says how to leave: {full:?}"
        );

        let mut ringing = app();
        apply_flags(&mut ringing, Some("call"));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ringing.attach(&ctx);
        let incoming = labels(&mut ringing, &ctx);
        for expected in ["Accept", "Decline"] {
            assert!(
                incoming.contains(&expected.to_owned()),
                "missing accessible label: {expected}"
            );
        }
    }
}

/// The call surface's previews: what they hand it, and the picture they hand it with.
#[cfg(test)]
pub(super) mod call_preview_tests {
    use super::app;
    use super::samples::*;
pub(super) use super::*;

    #[test]
    fn the_call_previews_hand_the_surface_a_live_call() {
        let mut screen = app();
        call_sample(&mut screen, true, false);
        let incoming = screen.call.clone().expect("a call is on screen");
        assert_eq!(incoming.phase, CallPhase::Incoming);
        assert_eq!(incoming.direction, CallDirection::Incoming);
        assert!(incoming.phase.is_live(), "a ringing call is still a call");
        assert!(
            !incoming.video,
            "the ringing preview is the voice one, so the two do not read alike"
        );

        let mut screen = app();
        call_sample(&mut screen, false, true);
        let live = screen.call.clone().expect("a call is on screen");
        assert_eq!(live.phase, CallPhase::Active);
        assert_eq!(live.direction, CallDirection::Outgoing);
        assert!(
            live.started.is_some(),
            "the duration has something to count from"
        );
        assert!(live.remote_video && live.camera_on);
        assert!(
            screen.call_remote_frame.is_some() && screen.call_local_frame.is_some(),
            "a video preview has both pictures"
        );
        assert_eq!(
            screen.call_remote_frame.as_ref().map(|frame| frame.size),
            Some([540, 720]),
            "the peer's picture keeps the shape a portrait phone sends"
        );
    }
}

/// The navigation rail beside the chat list, and the Calls tab beside the
/// open chat.
#[cfg(test)]
pub(super) mod rail_tests {
    use super::app;
    use super::samples::*;
pub(super) use super::*;
    use crate::model::{Action, Page};
    use crate::ui::focus::{self, Stop};
    use crate::ui::rail::{self, Destination};

    /// One frame at `width` by 780 points, with the layout records of the
    /// last one cleared, so a part not drawn leaves none.
    fn frame(app: &mut App, ctx: &egui::Context, width: f32, events: Vec<egui::Event>) {
        frame_at(app, ctx, egui::vec2(width, 780.0), events);
    }

    /// One frame at `size`, as [`frame`]; returns the text it painted.
    fn frame_at(
        app: &mut App,
        ctx: &egui::Context,
        size: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> Vec<String> {
        ctx.data_mut(|data| {
            data.remove::<egui::Rect>(rail::rect_id());
            data.remove::<egui::Rect>(crate::ui::chats::header_row_id());
            data.remove::<egui::Rect>(crate::ui::conversation::header_row_id());
            for chat in &app.chats {
                data.remove::<egui::Rect>(crate::ui::chats::compact_chat_id(&chat.id));
            }
        });
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
        fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
                _ => {}
            }
        }
        let mut drawn = Vec::new();
        for clipped in &output.shapes {
            texts(&clipped.shape, &mut drawn);
        }
        drawn
    }

    /// The demo on `page`, laid out wide, in the macOS chrome when `macos`.
    fn open(page: &str, macos: bool) -> (App, egui::Context) {
        let mut app = app();
        apply_flags(&mut app, Some(page));
        let ctx = egui::Context::default();
        app.attach(&ctx);
        if macos {
            crate::theme::preview_macos(&ctx);
        }
        for _ in 0..3 {
            frame(&mut app, &ctx, 1180.0, Vec::new());
        }
        (app, ctx)
    }

    fn recorded(ctx: &egui::Context, id: egui::Id) -> Option<egui::Rect> {
        ctx.data(|data| data.get_temp::<egui::Rect>(id))
    }

    fn rail_rect(ctx: &egui::Context) -> Option<egui::Rect> {
        recorded(ctx, rail::rect_id())
    }

    fn list_header(ctx: &egui::Context) -> Option<egui::Rect> {
        recorded(ctx, crate::ui::chats::header_row_id())
    }

    fn conversation_header(ctx: &egui::Context) -> Option<egui::Rect> {
        recorded(ctx, crate::ui::conversation::header_row_id())
    }

    /// Where the control registered for `stop` was drawn this frame.
    fn stop_rect(ctx: &egui::Context, stop: Stop) -> Option<egui::Rect> {
        focus::stops(ctx)
            .into_iter()
            .find(|(known, _)| *known == stop)
            .and_then(|(_, id)| ctx.read_response(id))
            .map(|response| response.rect)
    }

    fn destination_rect(ctx: &egui::Context, destination: Destination) -> egui::Rect {
        ctx.read_response(rail::destination_id(destination))
            .expect("the rail draws every destination")
            .rect
    }

    fn click(app: &mut App, ctx: &egui::Context, width: f32, pos: egui::Pos2) {
        frame(app, ctx, width, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                app,
                ctx,
                width,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        frame(app, ctx, width, Vec::new());
    }

    /// Ctrl+Shift (Cmd+Shift on macOS) and the digit at `physical`, which
    /// the layout reports as `key` with Shift held.
    fn shifted(key: egui::Key, physical: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(physical),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        }
    }

    fn escape() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// The rail stands at the window's left edge beside the list, with Chats
    /// and Calls at its top and Starred, Settings and our avatar at its foot;
    /// with the list hidden, the chats' avatars fill it between the two. On
    /// macOS it starts below the traffic lights.
    #[test]
    fn the_rail_carries_the_destinations_with_the_list_shown_or_hidden() {
        for macos in [false, true] {
            let (app, ctx) = open("chat", macos);
            let rail = rail_rect(&ctx).expect("the rail is drawn");
            assert!(rail.left() < 1.0, "{macos}: at the left edge: {rail:?}");
            assert!(
                (rail.width() - crate::ui::rail::WIDE_WIDTH).abs() < 1.0,
                "{macos}: expanded macOS sidebar width: {rail:?}"
            );
            let header = list_header(&ctx).expect("the list is drawn");
            assert!(
                header.left() >= rail.right(),
                "{macos}: the list is beside it"
            );
            let top = [Destination::Chats, Destination::Calls]
                .map(|destination| destination_rect(&ctx, destination));
            let starred = destination_rect(&ctx, Destination::Starred);
            let settings = destination_rect(&ctx, Destination::Settings);
            let me = stop_rect(&ctx, Stop::Profile).expect("our avatar is drawn");
            for rect in top.iter().chain([&starred, &settings, &me]) {
                assert!(rail.contains_rect(*rect), "{macos}: {rect:?} in {rail:?}");
            }
            assert!(top[0].bottom() <= top[1].top());
            if Destination::Archived.offered(&app) {
                let archived = destination_rect(&ctx, Destination::Archived);
                assert!(archived.bottom() <= starred.top());
            }
            assert!(starred.bottom() < settings.top());
            assert!(settings.bottom() < me.top());
            assert!(rail.bottom() - me.bottom() <= 20.0);
            if crate::theme::macos_chrome(&ctx) {
                assert!(
                    top[0].top() >= 36.0 && top[0].top() < 60.0,
                    "just below the traffic lights: {:?}",
                    top[0]
                );
            }
            assert!(Destination::Chats.lit(&app));
            // Beside the list the rail does not repeat its chats.
            let first = app.visible_chats()[0].id.clone();
            assert!(
                recorded(&ctx, crate::ui::chats::compact_chat_id(&first)).is_none(),
                "{macos}: no avatars in the rail beside the list"
            );

            let (app, ctx) = open("rail", macos);
            let rail = rail_rect(&ctx).expect("the rail is drawn with the list hidden");
            assert!(
                (rail.width() - crate::ui::chats::compact_width(&ctx)).abs() < 1.0,
                "{macos}: compact 52pt rail when list hidden: {rail:?}"
            );
            assert!(list_header(&ctx).is_none(), "{macos}: the list is hidden");
            let chats = destination_rect(&ctx, Destination::Chats);
            let starred = destination_rect(&ctx, Destination::Starred);
            let settings = destination_rect(&ctx, Destination::Settings);
            let calls = destination_rect(&ctx, Destination::Calls);
            let show = stop_rect(&ctx, Stop::Sidebar).expect("Show the chat list");
            assert!(rail.contains_rect(show) && show.top() >= calls.bottom());
            assert!(
                rail.contains_rect(chats)
                    && rail.contains_rect(starred)
                    && rail.contains_rect(settings)
            );
            let first = app.visible_chats()[0].id.clone();
            let avatar = recorded(&ctx, crate::ui::chats::compact_chat_id(&first))
                .expect("the chats' avatars fill the rail");
            assert!(
                rail.contains_rect(avatar),
                "{macos}: {avatar:?} in {rail:?}"
            );
            assert!(
                avatar.top() >= calls.bottom() && avatar.bottom() <= starred.top(),
                "{macos}: between the top group and Starred: {avatar:?}"
            );
            // Under Show the chat list, which takes a cell of its own.
            assert!(avatar.top() >= show.bottom());
            if crate::theme::macos_chrome(&ctx) {
                // Over the rail alone the lights get a strip of their own,
                // and the rail and the open chat's header start under it.
                assert!(crate::ui::macos_title_strip(&app, &ctx));
                let strip = crate::ui::title_strip_height(&ctx);
                assert_eq!(strip, 32.0);
                assert_eq!(rail.top(), strip, "the rail starts under the strip");
                let header = recorded(&ctx, crate::ui::conversation::header_rect_id())
                    .expect("the open chat's header");
                assert!(header.top() >= strip, "{header:?} starts under the strip");
                // Nothing interactive under the lights, centred in the strip.
                let lights = egui::Rect::from_min_max(
                    egui::pos2(0.0, strip / 2.0 - 9.0),
                    egui::pos2(84.0, strip / 2.0 + 9.0),
                );
                for (stop, id) in focus::stops(&ctx) {
                    let response = ctx.read_response(id).unwrap();
                    assert!(
                        !response.rect.intersects(lights),
                        "{stop:?} at {:?} is under the traffic lights",
                        response.rect
                    );
                }
            }
        }
    }

    /// With the list shown, the lights sit in its header's row and there is
    /// no strip; in full screen there are no lights and no strip either.
    #[test]
    fn the_macos_title_strip_appears_only_over_the_rail_alone() {
        let (app, ctx) = open("chat", true);
        assert!(!crate::ui::macos_title_strip(&app, &ctx));
        assert_eq!(rail_rect(&ctx).unwrap().top(), 0.0);
        // Over the rail alone there is a strip on macOS, and only there.
        let (app, ctx) = open("rail", false);
        let mac = crate::theme::macos_chrome(&ctx);
        assert_eq!(crate::ui::macos_title_strip(&app, &ctx), mac);
        let strip = if mac {
            crate::ui::title_strip_height(&ctx)
        } else {
            0.0
        };
        assert_eq!(rail_rect(&ctx).unwrap().top(), strip);
        // Whole points of room around the 14-point buttons at any zoom.
        for zoom in [0.8_f32, 1.0, 1.1, 1.25, 1.5, 2.0] {
            for bar in [32.0, crate::theme::TOP_BAR_HEIGHT] {
                let height = crate::ui::appkit_bar_height(bar, zoom);
                let room = (height * zoom - 14.0) / 2.0;
                assert!(
                    (room - room.round()).abs() < 1e-3,
                    "{bar} at {zoom}: {room}"
                );
                assert!((height - bar).abs() * zoom <= 1.0 + 1e-3);
            }
        }
    }

    /// At the minimum window height, Tab and Shift+Tab reveal every rail
    /// control, including the bottom group, without crossing the title bar.
    #[test]
    fn tab_reveals_every_rail_control_in_a_short_window() {
        for macos in [false, true] {
            for page in ["chat", "rail"] {
                for reverse in [false, true] {
                    let (mut app, ctx) = open(page, macos);
                    let size = egui::vec2(1180.0, 300.0);
                    for _ in 0..3 {
                        frame_at(&mut app, &ctx, size, Vec::new());
                    }
                    let mut expected = vec![
                        Stop::Chats,
                        Stop::Calls,
                        Stop::Starred,
                        Stop::Archived,
                        Stop::Locked,
                        Stop::Settings,
                        Stop::Profile,
                    ];
                    if page == "rail" {
                        expected.push(Stop::Sidebar);
                    }
                    for stop in &expected {
                        assert!(stop_rect(&ctx, *stop).is_some(), "{stop:?} is offered");
                    }
                    ctx.memory_mut(|memory| {
                        memory.request_focus(rail::destination_id(Destination::Chats));
                    });
                    let mut reached = std::collections::BTreeSet::new();
                    for _ in 0..40 {
                        frame_at(
                            &mut app,
                            &ctx,
                            size,
                            vec![egui::Event::Key {
                                key: egui::Key::Tab,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers: if reverse {
                                    egui::Modifiers::SHIFT
                                } else {
                                    egui::Modifiers::NONE
                                },
                            }],
                        );
                        for _ in 0..3 {
                            frame_at(&mut app, &ctx, size, Vec::new());
                        }
                        let focused = ctx.memory(|memory| memory.focused());
                        let Some((stop, id)) = focus::stops(&ctx)
                            .into_iter()
                            .find(|(stop, id)| Some(*id) == focused && expected.contains(stop))
                        else {
                            continue;
                        };
                        let response = ctx.read_response(id).unwrap();
                        let mut viewport = rail_rect(&ctx).unwrap();
                        if crate::theme::traffic_light_inset(&ctx) > 0.0 {
                            // Under the lights, whether they sit over the
                            // rail or in the strip above it.
                            viewport.min.y = viewport
                                .min
                                .y
                                .max(crate::theme::TOP_BAR_HEIGHT / 2.0 + 12.0);
                        }
                        assert_eq!(
                            response.interact_rect, response.rect,
                            "{page}, macOS={macos}, reverse={reverse}: {stop:?} is fully visible"
                        );
                        assert!(
                            viewport.contains_rect(response.rect),
                            "{stop:?} stays in the rail below the title bar"
                        );
                        reached.insert(stop);
                    }
                    assert_eq!(reached, expected.into_iter().collect());
                }
            }
        }
    }

    /// Wheel scrolling reaches the account button at the minimum height;
    /// growing the window restores the usual top and bottom positions.
    #[test]
    fn a_short_rail_scrolls_and_resets_when_the_window_grows() {
        for macos in [false, true] {
            for page in ["chat", "rail"] {
                let (mut app, ctx) = open(page, macos);
                let chats = destination_rect(&ctx, Destination::Chats);
                let profile = stop_rect(&ctx, Stop::Profile).unwrap();
                let size = egui::vec2(1180.0, 300.0);
                for _ in 0..3 {
                    frame_at(&mut app, &ctx, size, Vec::new());
                }
                assert!(stop_rect(&ctx, Stop::Profile).unwrap().bottom() > size.y);
                let pointer = destination_rect(&ctx, Destination::Calls).center();
                frame_at(
                    &mut app,
                    &ctx,
                    size,
                    vec![
                        egui::Event::PointerMoved(pointer),
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0.0, -600.0),
                            modifiers: egui::Modifiers::NONE,
                            phase: egui::TouchPhase::Move,
                        },
                    ],
                );
                for _ in 0..30 {
                    frame_at(&mut app, &ctx, size, Vec::new());
                }
                let id = focus::control(&ctx, Stop::Profile).unwrap();
                let response = ctx.read_response(id).unwrap();
                assert_eq!(
                    response.interact_rect, response.rect,
                    "{page}, macOS={macos}: the account button is fully visible after scrolling"
                );
                assert!(rail_rect(&ctx).unwrap().contains_rect(response.rect));
                for _ in 0..3 {
                    frame(&mut app, &ctx, 1180.0, Vec::new());
                }
                assert_eq!(destination_rect(&ctx, Destination::Chats), chats);
                assert_eq!(stop_rect(&ctx, Stop::Profile), Some(profile));
            }
        }
    }

    /// The Calls page's chips, All and Missed, are the chat list's own,
    /// under its search field and in its Tab order. Missed keeps only calls
    /// to us nobody took, a group's included; a search looks among them,
    /// and the choice is kept with the account.
    #[test]
    fn the_calls_chips_pick_missed_calls_and_combine_with_search() {
        use crate::model::CallFilter;
        use crate::ui::calls;
        let (mut app, ctx) = open("calls", false);
        let chip = |ctx: &egui::Context, filter| {
            recorded(ctx, calls::filter_chip_id(filter)).expect("the chip is drawn")
        };
        let (all, missed) = (chip(&ctx, CallFilter::All), chip(&ctx, CallFilter::Missed));
        let search = stop_rect(&ctx, Stop::Search).expect("the search field");
        assert!(all.top() >= search.bottom() && all.right() <= missed.left());
        assert_eq!(all.height(), 28.0, "the chat list's chip");
        assert_eq!(stop_rect(&ctx, Stop::All), Some(all));
        assert_eq!(stop_rect(&ctx, Stop::Missed), Some(missed));
        let rows: Vec<(Message, bool)> = calls::rows(&app.call_log)
            .into_iter()
            .map(|row| {
                let missed = calls::Entry::of(row[0]).unwrap().missed();
                (row[0].clone(), missed)
            })
            .collect();
        assert!(rows.iter().filter(|(_, missed)| *missed).count() >= 2);
        assert!(
            rows.iter().any(|(call, missed)| *missed
                && matches!(call.content, Content::Call { group: true, .. })),
            "a missed group call"
        );
        let drawn = |ctx: &egui::Context| -> Vec<String> {
            rows.iter()
                .filter(|(call, _)| {
                    ctx.read_response(calls::row_id(&call.chat, &call.id))
                        .is_some()
                })
                .map(|(call, _)| call.id.clone())
                .collect()
        };
        let ids = |keep: &dyn Fn(&Message, bool) -> bool| -> Vec<String> {
            rows.iter()
                .filter(|(call, missed)| keep(call, *missed))
                .map(|(call, _)| call.id.clone())
                .collect()
        };
        assert_eq!(drawn(&ctx), ids(&|_, _| true), "All lists every row");

        click(&mut app, &ctx, 1180.0, missed.center());
        // A response can come from the pass before the last.
        frame(&mut app, &ctx, 1180.0, Vec::new());
        assert_eq!(app.call_filter, CallFilter::Missed);
        assert_eq!(
            app.account().settings.call_filter.as_deref(),
            Some("missed")
        );
        assert_eq!(drawn(&ctx), ids(&|_, missed| missed), "only missed calls");

        // A search looks among the missed calls only.
        let ada = SAMPLES[0].id;
        app.calls_search = app.display_name(ada);
        frame(&mut app, &ctx, 1180.0, Vec::new());
        frame(&mut app, &ctx, 1180.0, Vec::new());
        assert_eq!(
            drawn(&ctx),
            ids(&|call, missed| missed && call.chat == ada),
            "Ada's missed calls"
        );
        let grace = SAMPLES[2].id;
        app.calls_search = app.display_name(grace);
        frame(&mut app, &ctx, 1180.0, Vec::new());
        frame(&mut app, &ctx, 1180.0, Vec::new());
        let texts = frame_at(&mut app, &ctx, egui::vec2(1180.0, 780.0), Vec::new());
        assert!(drawn(&ctx).is_empty(), "Grace has no missed call");
        assert!(texts.iter().any(|text| text == "No matching calls"));
        // The chips stay while searching: All brings Grace's call back.
        let missed = chip(&ctx, CallFilter::Missed);
        click(&mut app, &ctx, 1180.0, missed.center());
        assert_eq!(app.call_filter, CallFilter::All, "a second click is All");
        assert_eq!(app.account().settings.call_filter, None);
        frame(&mut app, &ctx, 1180.0, Vec::new());
        assert_eq!(drawn(&ctx), ids(&|call, _| call.chat == grace));
    }

    /// Missed with no missed call says so, and points back to All.
    #[test]
    fn missed_with_no_missed_calls_says_so() {
        use crate::model::CallFilter;
        use crate::ui::calls;
        let (mut app, ctx) = open("calls-missed-none", false);
        assert_eq!(app.call_filter, CallFilter::Missed);
        assert!(!app.call_log.is_empty(), "other calls remain");
        let texts = frame_at(&mut app, &ctx, egui::vec2(1180.0, 780.0), Vec::new());
        assert!(
            texts.iter().any(|text| text == "No missed calls"),
            "{texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|text| text == "Choose All to see every call."),
            "{texts:?}"
        );
        assert!(
            app.call_log.iter().all(|call| ctx
                .read_response(calls::row_id(&call.chat, &call.id))
                .is_none()),
            "no rows"
        );
        let (app, ctx) = open("calls-missed", false);
        assert_eq!(app.call_filter, CallFilter::Missed);
        assert!(recorded(&ctx, calls::filter_chip_id(CallFilter::Missed)).is_some());
    }

    /// Archived sits in the rail's bottom group, lit while the archive fills
    /// the list column, and Chats leads back; the chip row has no Archived.
    #[test]
    fn the_archive_opens_from_the_rail_into_the_list() {
        let (mut app, ctx) = open("chat", false);
        assert!(
            Destination::Archived.offered(&app),
            "the demo archives chats"
        );
        let archived = destination_rect(&ctx, Destination::Archived);
        let settings = destination_rect(&ctx, Destination::Settings);
        let rail = rail_rect(&ctx).unwrap();
        assert!(rail.contains_rect(archived) && archived.bottom() <= settings.top());
        assert!(
            ctx.data(|data| data.get_temp::<egui::Rect>(egui::Id::new("archived-chip")))
                .is_none(),
            "no Archived chip"
        );
        click(&mut app, &ctx, 1180.0, archived.center());
        assert!(app.show_archived && Destination::Archived.lit(&app));
        assert!(!Destination::Chats.lit(&app));
        assert!(
            list_header(&ctx).is_some(),
            "the archive is in the list column"
        );
        let chats = destination_rect(&ctx, Destination::Chats);
        click(&mut app, &ctx, 1180.0, chats.center());
        assert!(!app.show_archived && Destination::Chats.lit(&app));
    }

    /// The rail is one shade darker than the list in every palette, light,
    /// dark and the Messages theme's.
    #[test]
    fn the_rail_is_a_shade_darker_than_the_list() {
        let luma = |color: egui::Color32| {
            u32::from(color.r()) + u32::from(color.g()) + u32::from(color.b())
        };
        for palette in [
            crate::theme::Palette::light(),
            crate::theme::Palette::dark(),
        ] {
            assert!(luma(palette.rail()) < luma(palette.sidebar()));
            assert!(palette.rail().a() >= palette.sidebar().a());
        }
    }

    /// The list header keeps only New chat and Hide the chat list beside its
    /// title; the starred messages' header has only Back and its title, and
    /// the Calls tab's only New call.
    #[test]
    fn the_list_header_has_only_its_own_buttons() {
        let in_header = |ctx: &egui::Context| {
            let header = list_header(ctx).expect("the list header is drawn");
            focus::stops(ctx)
                .into_iter()
                .filter(|(_, id)| {
                    ctx.read_response(*id)
                        .is_some_and(|response| header.intersects(response.rect))
                })
                .map(|(stop, _)| stop)
                .collect::<Vec<_>>()
        };
        for macos in [false, true] {
            let (_app, ctx) = open("chat", macos);
            assert_eq!(in_header(&ctx), [Stop::NewChat, Stop::Sidebar], "{macos}");
            let (_app, ctx) = open("starred", macos);
            assert_eq!(in_header(&ctx), [Stop::Back], "{macos}");
            let (_app, ctx) = open("calls", macos);
            assert_eq!(in_header(&ctx), [Stop::NewChat], "{macos}: New call");
        }
    }

    /// Opening Calls keeps the open chat beside the history; picking a row
    /// opens that row's chat there, still on Calls. With no chat open the
    /// pane offers to start a call.
    #[test]
    fn the_calls_tab_keeps_the_open_chat_beside_its_history() {
        let (mut app, ctx) = open("chat", false);
        let chat = app.open_chat.clone().expect("a chat is open to start");
        let calls = destination_rect(&ctx, Destination::Calls);
        click(&mut app, &ctx, 1180.0, calls.center());
        assert_eq!(app.page, Page::Calls);
        assert!(Destination::Calls.lit(&app) && !Destination::Chats.lit(&app));
        assert_eq!(app.open_chat.as_deref(), Some(chat.as_str()));
        assert!(
            conversation_header(&ctx).is_some(),
            "the chat stays on the right"
        );
        assert!(list_header(&ctx).is_some(), "the history is on the left");

        let (mut app, ctx) = open("calls-chat", false);
        let opened = app.open_chat.clone().unwrap();
        assert!(conversation_header(&ctx).is_some());
        let other = app
            .call_log
            .iter()
            .find(|call| call.chat != opened)
            .cloned()
            .expect("a call with someone else");
        let row = ctx
            .read_response(crate::ui::calls::row_id(&other.chat, &other.id))
            .expect("the row is drawn")
            .rect;
        click(
            &mut app,
            &ctx,
            1180.0,
            row.left_center() + egui::vec2(40.0, 0.0),
        );
        assert_eq!(app.page, Page::Calls, "picking a call stays on Calls");
        assert_eq!(app.open_chat.as_deref(), Some(other.chat.as_str()));
        assert!(app.call_picked());
        assert!(conversation_header(&ctx).is_some());

        let (app, ctx) = open("calls-info", false);
        assert_eq!(app.page, Page::Calls);
        assert!(app.call_picked() && conversation_header(&ctx).is_some());

        let (_app, ctx) = open("calls", false);
        assert!(
            conversation_header(&ctx).is_none(),
            "no chat: the start pane"
        );
    }

    /// Calls and Starred are left through Chats or Escape, and Ctrl+Shift+1
    /// and Ctrl+Shift+2 lead to Chats and Calls from anywhere.
    #[test]
    fn escape_and_the_shortcuts_return_to_the_chats() {
        let (mut app, ctx) = open("calls-chat", false);
        let chat = app.open_chat.clone().unwrap();
        frame(&mut app, &ctx, 1180.0, vec![escape()]);
        frame(&mut app, &ctx, 1180.0, Vec::new());
        assert_eq!(app.page, Page::Chats);
        assert_eq!(
            app.open_chat.as_deref(),
            Some(chat.as_str()),
            "the chat stays open"
        );

        frame(
            &mut app,
            &ctx,
            1180.0,
            vec![shifted(egui::Key::Num2, egui::Key::Num2)],
        );
        frame(&mut app, &ctx, 1180.0, Vec::new());
        assert_eq!(app.page, Page::Calls);
        frame(
            &mut app,
            &ctx,
            1180.0,
            vec![shifted(egui::Key::Exclamationmark, egui::Key::Num1)],
        );
        frame(&mut app, &ctx, 1180.0, Vec::new());
        assert_eq!(app.page, Page::Chats);
        assert_eq!(app.open_chat.as_deref(), Some(chat.as_str()));

        let starred = destination_rect(&ctx, Destination::Starred);
        click(&mut app, &ctx, 1180.0, starred.center());
        assert!(app.show_starred && Destination::Starred.lit(&app));
        click(&mut app, &ctx, 1180.0, starred.center());
        assert!(app.show_starred, "Starred is not a toggle");
        frame(&mut app, &ctx, 1180.0, vec![escape()]);
        frame(&mut app, &ctx, 1180.0, Vec::new());
        assert!(!app.show_starred && Destination::Chats.lit(&app));
        click(&mut app, &ctx, 1180.0, starred.center());
        assert!(app.show_starred);
        let chats = destination_rect(&ctx, Destination::Chats);
        click(&mut app, &ctx, 1180.0, chats.center());
        assert!(!app.show_starred && app.page == Page::Chats);
    }

    /// A narrow window keeps the rail beside the list, and the rail goes
    /// with the list when a picked call's chat slides over it; Escape
    /// brings the history back.
    #[test]
    fn a_narrow_window_hides_the_rail_with_the_list() {
        let (mut app, ctx) = open("calls", false);
        for _ in 0..30 {
            frame(&mut app, &ctx, 480.0, Vec::new());
        }
        let rail = rail_rect(&ctx).expect("the rail stands beside the history");
        let header = list_header(&ctx).expect("the history fills the window");
        assert!(rail.right() <= header.left());
        let call = app.call_log[0].clone();
        app.actions.push(Action::PickCall {
            chat: call.chat.clone(),
            message: call.id.clone(),
        });
        for _ in 0..30 {
            frame(&mut app, &ctx, 480.0, Vec::new());
        }
        assert!(conversation_header(&ctx).is_some(), "the chat slides over");
        assert!(rail_rect(&ctx).is_none() && list_header(&ctx).is_none());
        frame(&mut app, &ctx, 480.0, vec![escape()]);
        for _ in 0..30 {
            frame(&mut app, &ctx, 480.0, Vec::new());
        }
        assert_eq!(app.page, Page::Calls);
        assert!(app.open_chat.is_none());
        assert!(rail_rect(&ctx).is_some() && list_header(&ctx).is_some());
    }
}

