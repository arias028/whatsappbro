use super::*;

#[cfg(test)]
mod emoji_tests {
    use super::*;

    /// The pictures queued as a picker opens are what its first frame shows:
    /// the category tabs, then the recent emoji, then the first group.
    #[test]
    fn the_first_page_is_the_tabs_the_recent_emoji_then_the_first_group() {
        let recent = vec!["🎉".to_owned(), "not an emoji".to_owned()];
        let page = first_page(&recent);
        let tabs = CATEGORIES.len();
        let icons: Vec<&str> = CATEGORIES.iter().map(|(_, icon, _)| *icon).collect();
        assert_eq!(page[..tabs], icons[..]);
        assert_eq!(page[tabs], "🎉");
        assert_eq!(page[tabs + 1], "😀");
        assert_eq!(page.len(), tabs + FIRST_PAGE);
    }

    #[test]
    fn arrows_move_through_the_emoji_grid() {
        assert_eq!(move_emoji_selection(0, 25, 10, Key::ArrowRight), 1);
        assert_eq!(move_emoji_selection(1, 25, 10, Key::ArrowDown), 11);
        assert_eq!(move_emoji_selection(11, 25, 10, Key::ArrowLeft), 10);
        assert_eq!(move_emoji_selection(10, 25, 10, Key::ArrowUp), 0);
        assert_eq!(move_emoji_selection(20, 25, 10, Key::ArrowDown), 20);
        assert_eq!(move_emoji_selection(24, 25, 10, Key::ArrowRight), 24);
    }

    #[test]
    fn search_finds_emoji_by_name_and_shortcode() {
        let rows = rows_for("crab", &[], 8, "Recent");
        let found: Vec<&str> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Emoji { values, .. } => Some(values.as_slice()),
                Row::Header(_) => None,
            })
            .flatten()
            .copied()
            .collect();
        assert!(found.contains(&"🦀"), "{found:?}");
    }

    #[test]
    fn empty_query_lists_recent_then_groups() {
        let rows = rows_for("", &["👍".into()], 8, "Frequently Used");
        assert!(matches!(rows.first(), Some(Row::Header("Frequently Used"))));
        assert!(
            rows.iter()
                .any(|row| matches!(row, Row::Header("Smileys & Emotion")))
        );
        assert!(rows.iter().any(|row| matches!(row, Row::Header("Flags"))));
    }

    #[test]
    fn empty_recent_omits_the_recent_header() {
        for recent in [Vec::new(), vec!["not-an-emoji".into()]] {
            let rows = rows_for("", &recent, 8, "Frequently Used");
            assert!(
                !rows.iter().any(|row| matches!(
                    row,
                    Row::Header("Frequently Used") | Row::Header("Recent")
                )),
                "{recent:?}"
            );
            assert!(
                matches!(rows.first(), Some(Row::Header("Smileys & Emotion"))),
                "{recent:?}"
            );
        }
    }

    #[test]
    fn empty_recent_omits_the_frequently_used_tab() {
        let labels: Vec<&str> = category_entries(false, "Frequently Used")
            .map(|(_, _, label)| label)
            .collect();
        assert!(!labels.contains(&"Frequently Used"));
        assert_eq!(labels.first().copied(), Some("Smileys & Emotion"));
        let with_recent: Vec<&str> = category_entries(true, "Frequently Used")
            .map(|(_, _, label)| label)
            .collect();
        assert_eq!(with_recent.first().copied(), Some("Frequently Used"));
        assert_eq!(with_recent.len(), labels.len() + 1);
        // The composer names its recent section "Recent".
        let composer: Vec<&str> = category_entries(true, "Recent")
            .map(|(_, _, label)| label)
            .collect();
        assert_eq!(composer.first().copied(), Some("Recent"));
        assert_eq!(&composer[1..], &with_recent[1..]);
    }

    #[test]
    fn empty_recent_jump_falls_back_to_the_first_unicode_group() {
        let empty = rows_for("", &[], 8, "Frequently Used");
        assert_eq!(
            resolve_jump(Some("Frequently Used"), &empty),
            Some("Smileys & Emotion")
        );
        assert_eq!(
            resolve_jump(Some("Recent"), &rows_for("", &[], 8, "Recent")),
            Some("Smileys & Emotion")
        );
        assert_eq!(resolve_jump(Some("Flags"), &empty), Some("Flags"));
        assert_eq!(resolve_jump(None, &empty), None);
        let with_recent = rows_for("", &["👍".into()], 8, "Frequently Used");
        assert_eq!(
            resolve_jump(Some("Frequently Used"), &with_recent),
            Some("Frequently Used")
        );
    }

    #[test]
    fn place_picker_keeps_the_framed_size_on_screen() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 450.0));
        let outer_width = WIDTH + f32::from(FRAME_MARGIN) * 2.0;
        let outer_height = HEIGHT + f32::from(FRAME_MARGIN) * 2.0;
        let anchor = Rect::from_min_size(pos2(460.0, 10.0), vec2(34.0, 34.0));
        let inner = place_picker(screen, Some(anchor), WIDTH, HEIGHT);
        let outer = place_picker(screen, Some(anchor), outer_width, outer_height);
        assert!(
            inner.x + outer_width > screen.right() - 8.0,
            "inner size would clip the framed picker on the right: {inner:?}"
        );
        assert!(
            outer.x + outer_width <= screen.right() - 8.0 + 0.01,
            "outer size stays on the right: {outer:?}"
        );
        assert!(
            outer.y + outer_height <= screen.bottom() - 8.0 + 0.01,
            "outer size stays on the bottom: {outer:?}"
        );
        assert!(outer.x >= screen.left() + 8.0 - 0.01);
        assert!(outer.y >= screen.top() + 8.0 - 0.01);
    }
}

// --- GIFs ---------------------------------------------------------------

#[cfg(test)]
mod motion_tests {
    use super::*;

    #[test]
    fn sticker_motion_is_probed_once_until_the_file_changes() {
        let dir = std::env::temp_dir().join(format!("whatsappbro-motion-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("creates temporary directory");
        let path = dir.join("animated.webp");
        std::fs::write(&path, b"RIFF0000WEBPANIM").expect("writes animated header");
        let mut memo = MotionMemo::default();
        let reads = std::cell::Cell::new(0usize);
        let probe = |path: &Path| {
            reads.set(reads.get() + 1);
            probe_motion(path)
        };
        assert!(memo.moves(&path, probe), "animated header is detected");
        assert!(memo.moves(&path, probe), "the memo answers the next probe");
        assert_eq!(
            reads.get(),
            1,
            "an unchanged file must not be re-read per frame"
        );
        // A different-sized still header changes the file stamp, so the memo
        // re-probes instead of trusting a stale result.
        std::fs::write(&path, b"RIFF0000WEBPVP8X still").expect("writes a still header");
        assert!(!memo.moves(&path, probe), "a changed file is re-probed");
        assert_eq!(reads.get(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sticker_motion_is_served_from_the_picker_context() {
        let dir = std::env::temp_dir().join(format!("whatsappbro-motion-ctx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("creates temporary directory");
        let path = dir.join("animated.webp");
        std::fs::write(&path, b"RIFF0000WEBPANIM").expect("writes animated header");
        let ctx = egui::Context::default();
        assert!(moves(&ctx, &path));
        assert!(moves(&ctx, &path), "the picker memo survives frames");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_probe_is_retried_instead_of_memoized() {
        let dir = std::env::temp_dir().join(format!("whatsappbro-motion-retry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("creates temporary directory");
        let path = dir.join("animated.webp");
        std::fs::write(&path, b"RIFF0000WEBPANIM").expect("writes animated header");
        let mut memo = MotionMemo::default();
        let reads = std::cell::Cell::new(0usize);
        // The first probe fails the way a sharing violation or a transient read
        // error does; the header is readable afterwards.
        let probe = |path: &Path| {
            reads.set(reads.get() + 1);
            if reads.get() == 1 {
                None
            } else {
                probe_motion(path)
            }
        };
        assert!(
            !memo.moves(&path, probe),
            "a failed probe reports the sticker as still for this frame"
        );
        assert!(
            memo.moves(&path, probe),
            "the failure is not memoized: the next frame re-probes and sees the animation"
        );
        assert_eq!(reads.get(), 2);
        assert!(memo.moves(&path, probe), "the successful probe is memoized");
        assert_eq!(reads.get(), 2, "a memoized success is not re-read");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod pack_tests {
    use super::*;

    fn pack(name: &str, local: bool) -> StickerPack {
        StickerPack {
            name: name.into(),
            dir: PathBuf::from(format!("/packs/{name}")),
            stickers: Vec::new(),
            local,
        }
    }

    #[test]
    fn the_strip_holds_recent_favorites_received_every_pack_then_add() {
        let packs = vec![pack("Bom dia", true), pack("Frogs", false)];
        assert_eq!(
            shelf_entries(&packs),
            vec![
                StickerShelf::Recent,
                StickerShelf::Favorites,
                StickerShelf::Received,
                StickerShelf::Pack(PathBuf::from("/packs/Bom dia")),
                StickerShelf::Pack(PathBuf::from("/packs/Frogs")),
                StickerShelf::Add,
            ]
        );
    }

    #[test]
    fn a_local_pack_holds_a_sticker_by_its_content_hash() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("from-a-chat.webp");
        std::fs::write(&path, b"sun").expect("writes");
        let ctx = egui::Context::default();
        let hash = content_hash(&ctx, &path).expect("hashes");
        assert_eq!(hash, crate::backend::sticker_store::content_hash(b"sun"));
        let mut holder = pack("Bom dia", true);
        assert!(!pack_holds(&holder, &hash));
        holder
            .stickers
            .push(holder.dir.join(format!("{hash}.webp")));
        assert!(pack_holds(&holder, &hash));
        // A changed file is hashed again.
        std::fs::write(&path, b"moon!").expect("writes");
        assert_ne!(content_hash(&ctx, &path).expect("hashes"), hash);
    }

    fn click(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    /// Draws one frame of the sticker tab.
    fn frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) {
        let palette = app.palette;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 420.0));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| sticker_tab(app, ui, &palette),
        );
        output.textures_delta.clear();
    }

    #[test]
    fn a_tab_opens_its_pack_and_the_pack_can_be_removed() {
        let directory = tempfile::tempdir().expect("creates a temporary directory");
        let (mut app, _events) = App::headless(
            crate::paths::AppDirs::under(directory.path()),
            crate::settings::Settings::default(),
        );
        app.sticker_packs = vec![pack("Bom dia", true), pack("Futebol", true)];
        let ctx = egui::Context::default();
        app.attach(&ctx);
        frame(&mut app, &ctx, Vec::new());
        let futebol = StickerShelf::Pack(PathBuf::from("/packs/Futebol"));
        let tab = ctx
            .data(|data| data.get_temp::<egui::Rect>(shelf_tab_id(&futebol)))
            .expect("the strip draws a tab per pack");
        frame(&mut app, &ctx, click(tab.center()));
        assert!(
            app.actions
                .contains(&Action::SelectStickerShelf(futebol.clone())),
            "clicking the tab opens the pack"
        );
        app.actions.clear();
        app.sticker_shelf = futebol;
        frame(&mut app, &ctx, Vec::new());
        // The pack's header offers its removal.
        let trash = ctx
            .data(|data| data.get_temp::<egui::Rect>(remove_pack_id()))
            .expect("the header draws a remove button");
        frame(&mut app, &ctx, click(trash.center()));
        assert!(
            app.actions
                .contains(&Action::ShowDialog(Dialog::ConfirmRemoveStickerPack {
                    name: "Futebol".to_owned(),
                    dir: PathBuf::from("/packs/Futebol"),
                })),
            "the trash button asks before removing the pack"
        );
    }

    #[test]
    fn typing_in_search_lists_matching_stickers_instead_of_the_shelf() {
        let directory = tempfile::tempdir().expect("creates a temporary directory");
        let (mut app, _events) = App::headless(
            crate::paths::AppDirs::under(directory.path()),
            crate::settings::Settings::default(),
        );
        let sticker = directory.path().join("duck.webp");
        std::fs::write(&sticker, b"RIFF0000WEBP").expect("writes");
        app.stickers_saved = vec![sticker.clone()];
        app.sticker_emojis = [(sticker.clone(), vec!["🦆".to_owned()])].into();
        app.sticker_search = "duck".into();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        frame(&mut app, &ctx, Vec::new());
        let tile = ctx
            .data(|data| data.get_temp::<egui::Rect>(first_tile_id()))
            .expect("a result is drawn");
        frame(&mut app, &ctx, click(tile.center()));
        assert!(app.actions.contains(&Action::SendSticker(sticker)));
    }
}
