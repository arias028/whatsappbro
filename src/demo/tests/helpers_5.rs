use super::*;

#[cfg(test)]
pub(super) mod upload_and_media_layout_tests {
    use super::{app, render};
    use super::samples::*;
pub(super) use super::*;

    #[test]
    fn full_bleed_photos_have_no_padding_and_keep_their_tail() {
        let mut app = app();
        app.palette = crate::theme::Palette::dark();
        let ctx = egui::Context::default();
        app.attach(&ctx);

        let (photo_path, _) = sample_files(&app);
        let chat = app.chats[0].id.clone();
        app.open_chat = Some(chat.clone());
        let mut plain = message(
            &chat,
            "photo-plain",
            true,
            1_700_000_000,
            crate::model::Content::Image {
                caption: None,
                media: crate::model::Media {
                    path: Some(photo_path.clone()),
                    ..media("image/jpeg", 40_000, Some(640), Some(480))
                },
                motion: None,
            },
        );
        plain.status = crate::model::Delivery::Read;
        let mut captioned = message(
            &chat,
            "photo-cap",
            true,
            1_700_000_060,
            crate::model::Content::Image {
                caption: Some("jir iki?".into()),
                media: crate::model::Media {
                    path: Some(photo_path),
                    ..media("image/jpeg", 40_000, Some(640), Some(480))
                },
                motion: None,
            },
        );
        captioned.status = crate::model::Delivery::Read;
        app.conversations.entry(chat.clone()).or_default().messages = vec![plain, captioned];

        let mut last_shapes = Vec::new();
        for _ in 0..8 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            });
            out.textures_delta.clear();
            last_shapes = out.shapes;
            std::thread::sleep(std::time::Duration::from_millis(2));
        }

        let rect_of = |key: &str, suffix: &str| {
            ctx.data(|data| {
                data.get_temp::<egui::Rect>(
                    crate::ui::conversation::bubble_id(&chat, key).with(suffix),
                )
            })
        };
        let plain_bubble = rect_of("photo-plain", "rect").expect("plain photo bubble");
        let plain_pic = rect_of("photo-plain", "picture").expect("plain photo picture");
        assert!(
            (plain_bubble.left() - plain_pic.left()).abs() < 0.5
                && (plain_bubble.top() - plain_pic.top()).abs() < 0.5
                && (plain_bubble.right() - plain_pic.right()).abs() < 0.5
                && (plain_bubble.bottom() - plain_pic.bottom()).abs() < 0.5,
            "plain photo must fill bubble edge-to-edge without padding: bubble={plain_bubble:?} pic={plain_pic:?}"
        );

        let cap_bubble = rect_of("photo-cap", "rect").expect("captioned photo bubble");
        let cap_pic = rect_of("photo-cap", "picture").expect("captioned photo picture");
        assert!(
            (cap_bubble.left() - cap_pic.left()).abs() < 0.5
                && (cap_bubble.top() - cap_pic.top()).abs() < 0.5
                && (cap_bubble.right() - cap_pic.right()).abs() < 0.5
                && cap_bubble.bottom() > cap_pic.bottom() + 10.0,
            "captioned photo must flush top/left/right with caption below: bubble={cap_bubble:?} pic={cap_pic:?}"
        );

        let reach = crate::ui::widgets::balloon::TIP[0] * crate::ui::widgets::MESSAGES_SCALE;
        let has_pronounced_tail = last_shapes.iter().any(|clipped| match &clipped.shape {
            egui::Shape::Mesh(mesh) if mesh.texture_id == egui::TextureId::default() => {
                let bounds = egui::Rect::from_points(
                    &mesh.vertices.iter().map(|v| v.pos).collect::<Vec<_>>(),
                );
                (bounds.top() - cap_bubble.top()).abs() < 1.5
                    && (bounds.bottom() - cap_bubble.bottom()).abs() < 1.5
                    && bounds.right() - cap_bubble.right() > reach - 1.0
            }
            _ => false,
        });
        assert!(
            has_pronounced_tail,
            "tail must extend clearly past the bubble edge"
        );
    }

    #[test]
    fn uploading_media_and_files_appear_in_chat_with_loader() {
        let mut app = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);

        let (photo_path, _) = sample_files(&app);
        let chat = SAMPLES[0].id.to_owned();
        app.open_chat = Some(chat.clone());

        let img_gate = crate::model::UploadGate::default();
        let vid_gate = crate::model::UploadGate::default();
        let doc_gate = crate::model::UploadGate::default();
        app.uploads = vec![
            crate::model::Upload {
                id: 101,
                gate: img_gate.clone(),
                chat: chat.clone(),
                name: "photo.jpg".into(),
                percent: 35,
                seconds_left: None,
                kind: Some(crate::model::UploadKind::Image {
                    path: Some(photo_path.clone()),
                    preview: None,
                    width: Some(640),
                    height: Some(480),
                }),
                caption: Some("Foto baru".into()),
                timestamp: 1_700_000_100,
            },
            crate::model::Upload {
                id: 102,
                gate: vid_gate,
                chat: chat.clone(),
                name: "clip.mp4".into(),
                percent: 0,
                seconds_left: None,
                kind: Some(crate::model::UploadKind::Video {
                    path: photo_path.clone(),
                    width: Some(1280),
                    height: Some(720),
                    seconds: Some(12),
                    gif: false,
                    size: 1_500_000,
                }),
                caption: None,
                timestamp: 1_700_000_101,
            },
            crate::model::Upload {
                id: 103,
                gate: doc_gate,
                chat: chat.clone(),
                name: "invoice.pdf".into(),
                percent: 72,
                seconds_left: Some(4),
                kind: Some(crate::model::UploadKind::Document {
                    path: photo_path,
                    file_name: "invoice.pdf".into(),
                    mime: "application/pdf".into(),
                    size: 245_000,
                }),
                caption: None,
                timestamp: 1_700_000_102,
            },
        ];

        render(&mut app, &ctx);

        for id in [101_u64, 102, 103] {
            let bubble = ctx
                .data(|data| data.get_temp::<egui::Rect>(egui::Id::new(("upload-strip", id))))
                .unwrap_or_else(|| panic!("upload {id} must render as a bubble in the chat list"));
            let cancel = ctx
                .data(|data| data.get_temp::<egui::Rect>(egui::Id::new(("upload-cancel", id))))
                .unwrap_or_else(|| {
                    panic!("upload {id} must render an interactive loader/cancel button")
                });
            assert!(bubble.intersects(cancel));
        }

        let cancel_101 = ctx
            .data(|data| data.get_temp::<egui::Rect>(egui::Id::new(("upload-cancel", 101_u64))))
            .unwrap()
            .center();
        let click = |pressed| egui::Event::PointerButton {
            pos: cancel_101,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        tests::frame_with(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(cancel_101), click(true)],
        );
        tests::frame_with(&mut app, &ctx, vec![click(false)]);
        render(&mut app, &ctx);
        assert!(img_gate.is_cancelled());
        assert_eq!(app.uploads.len(), 2);
    }
}

