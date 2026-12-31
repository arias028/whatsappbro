use super::*;

impl App {
    pub(crate) fn new(
        backend: Backend,
        audio: AudioHandle,
        ch: Channels,
        media: Option<Media>,
        bg: Option<Background>,
        no_tray: bool,
        storage: Option<&dyn eframe::Storage>,
    ) -> Self {
        let get = |k: &str| storage.and_then(|s| s.get_string(k));
        // Dev hook: YTM_FONT=<font name> tries a font without saving it. Nothing is
        // forced on a fresh install: the theme's own font shows until the listener
        // picks one.
        theme::set_font_choice(&dev_var("YTM_FONT").map(str::to_owned).or_else(|| get("font")).unwrap_or_default());
        let discord_enabled = false;
        let discord_prefs = crate::discord::Prefs::default();
        let app_icon = crate::appicon::load(backend.data_dir());
        // Updates reinstall the shortcuts with the classic icon: always put ours back,
        // and keep the Start menu link pointing at this exe.
        crate::appicon::sync_shortcuts(app_icon, backend.data_dir());
        crate::downloads::init(backend.data_dir(), &get("download_dir").unwrap_or_default());
        crate::lastfm::init(backend.data_dir());
        crate::local::init(backend.data_dir());
        let logged_in = backend.is_logged_in();
        // Before any request: a song started at launch (dev hooks) must see this setting.
        backend.set_high_quality(get("high_quality").is_none_or(|v| v == "1"));
        let backup_stream = get("backup_stream").is_some_and(|v| v == "1");
        backend.set_backup_stream(backup_stream);
        let hide_explicit = get("hide_explicit").is_some_and(|v| v == "1");
        let restricted_mode = get("restricted_mode").is_some_and(|v| v == "1");
        backend.set_hide_explicit(hide_explicit, restricted_mode);
        let show_podcasts = get("podcasts").is_some_and(|v| v == "1");
        let show_comments = get("comments").is_some_and(|v| v == "1");
        crate::ytm::set_podcasts(show_podcasts);
        // Before any request: a song started at launch must see the addon sources too.
        // They live in their own atomically-written file (see `sources`), which says
        // the last word whenever it exists — empty included, or removals would come
        // back from app.ron's older copy. app.ron is only the first run's, before
        // that file exists.
        let (hires_source, hires_disabled_saved) = match crate::sources::load(backend.data_dir()) {
            Some(s) => (s.hires_source, s.hires_disabled),
            None => (get("hires_source").unwrap_or_default(), get("hires_disabled").unwrap_or_default()),
        };
        let hires_sources: Vec<String> = dedupe_hires(hires_source.lines().map(str::trim).filter(|l| !l.is_empty()));
        // The switched-off ones, saved as their links, survive reordering and removals.
        let hires_disabled: std::collections::HashSet<String> = hires_disabled_saved.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect();
        let hires_enabled: Vec<bool> = hires_sources.iter().map(|s| !hires_disabled.contains(s.as_str())).collect();
        let hires_on: Vec<&str> = hires_sources.iter().enumerate().filter(|(i, _)| hires_enabled[*i]).map(|(_, s)| s.as_str()).collect();
        backend.set_hires_source(&hires_on.join("\n"));
        let prefer_atmos = get("prefer_atmos").is_some_and(|v| v == "1");
        backend.set_prefer_atmos(prefer_atmos);
        let show_nerd_stats = get("show_nerd_stats").is_some_and(|v| v == "1");
        // The fork's own default: start every song from YouTube at once and swap the
        // hi-res copy in when a source answers. A save that turned it off ("0") keeps it off.
        let disable_direct_stream = get("disable_direct_stream").is_none_or(|v| v == "1");
        backend.set_disable_direct_stream(disable_direct_stream);
        // Before any request: a song started at launch must see the music sources too.
        let jiosaavn = get("jiosaavn").is_some_and(|v| v == "1");
        let jiosaavn_quality = crate::providers::SaavnQuality::from_key(&get("jiosaavn_quality").unwrap_or_default());
        let monochrome = get("monochrome").is_some_and(|v| v == "1");
        let addons_on = get("addons_on").is_none_or(|v| v == "1");
        let mono_servers_on = get("mono_servers_on").is_some_and(|v| v == "1");
        let youtube_on = get("youtube_on").is_none_or(|v| v == "1");
        let mono_source = get("mono_servers").unwrap_or_default();
        let mono_servers: Vec<String> = mono_source.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect();
        // The sources' saved order, with any row a new version added at its default place.
        let source_order = {
            let mut order: Vec<crate::backend::MusicSource> = get("source_priority").unwrap_or_default().lines().filter_map(crate::backend::MusicSource::from_key).collect();
            for kind in crate::backend::MusicSource::ALL {
                if !order.contains(&kind) {
                    order.push(kind);
                }
            }
            order.truncate(crate::backend::MusicSource::ALL.len());
            order
        };
        let source_cfg: Vec<(crate::backend::MusicSource, bool)> = source_order
            .iter()
            .map(|kind| {
                let on = match kind {
                    crate::backend::MusicSource::Addons => addons_on,
                    crate::backend::MusicSource::MonoServers => mono_servers_on,
                    crate::backend::MusicSource::Monochrome => monochrome,
                    crate::backend::MusicSource::JioSaavn => jiosaavn,
                    crate::backend::MusicSource::Youtube => youtube_on,
                };
                (*kind, on)
            })
            .collect();
        backend.set_monochrome_servers(&mono_servers.join("\n"));
        backend.set_saavn_quality(jiosaavn_quality);
        backend.set_sources(&source_cfg);
        backend.request(Req::Home(None));
        if logged_in {
            backend.request(Req::Library);
            backend.request(Req::Account);
            backend.warm_signed_in();
        }
        let transfer_handle = {
            let b = backend.clone();
            crate::transfer::Transfer::new(backend.data_dir(), Arc::new(move || b.wake()))
        };
        let data_dir = backend.data_dir().to_owned();
        let listening_scope = backend.listening_scope();
        let mut app = Self {
            backend,
            audio,
            ch,
            media,
            discord: None,
            discord_link: None,
            discord_link_token: None,
            discord_link_user: None,
            discord_link_busy: false,
            discord_prefs,
            discord_enabled,
            discord_sent: None,
            discord_updates: Default::default(),
            finished_generation: None,
            sleep_blocked_generation: None,
            discord_edit: None,
            discord_applied: None,
            discord_artwork: Default::default(),
            lastfm_user: crate::lastfm::user(),
            lastfm_busy: Default::default(),
            lastfm_result: Default::default(),
            scrobble: None,
            resume_at: None,
            resume_counts: false,
            resume_as_song: false,
            listened_at: 0,
            queue_checked: None,
            liked_checked: None,
            was_focused: false,
            queue_source: None,
            played_title: None,
            play_pending: None,
            pending_singles: std::collections::VecDeque::new(),
            enqueue_pending: None,
            link_pending: None,
            link_preview: None,
            bg,
            page: Page::Home,
            back: Vec::new(),
            forward: Vec::new(),
            page_changed: 0.0,
            loading: false,
            load_failed: false,
            search_text: String::new(),
            search_synced: String::new(),
            recent_searches: get("recent_searches").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
            search_pending: false,
            suggestions: Default::default(),
            suggest_cache: VecDeque::new(),
            suggest_sel: None,
            suggest_round: 0,
            forgets_pending: 0,
            suggest_due: None,
            home: None,
            home_loading: true,
            home_mood: false,
            reco: Default::default(),
            reco_asked: None,
            home_rows: Default::default(),
            hero_page: 0,
            hero_at: 0.0,
            gacha: None,
            last_roll: None,
            gacha_pool: Vec::new(),
            discover: Vec::new(),
            all_time_hits: Vec::new(),
            community: Vec::new(),
            live_shows: Vec::new(),
            videos_for_you: Vec::new(),
            zoom: 1.0,
            explore: None,
            mood: None,
            search: None,
            search_scope: Default::default(),
            lists: Lists::default(),
            sorts: sorts::ListSorts::default(),
            sorting: HashMap::new(),
            artist: None,
            subscriptions: actions::Subscriptions::default(),
            shelf: None,
            shelf_pending: None,
            library: None,
            library_requested: std::time::Instant::now(),
            history: None,
            uploads: None,
            local: crate::local::tracks(),
            local_seen: crate::local::revision(),
            local_added: Default::default(),
            downloads: None,
            downloads_seen: 0,
            download_runs: Vec::new(),
            all_downloaded: HashMap::new(),
            picked_uploads: Default::default(),
            liked: HashSet::new(),
            ratings: Default::default(),
            rating_settings: ratings::Settings::load(get),
            selection: Selection::default(),
            account_name: None,
            account_avatar: None,
            channels: None,
            channels_asked: None,
            switching_to: None,
            sidebar_cache: None,
            queue: Queue::new(match get("repeat").as_deref() {
                Some("all") => Repeat::All,
                Some("one") => Repeat::One,
                _ => Repeat::Off,
            }),
            generation: 0,
            gen_counter: 0,
            staged: None,
            buffering: false,
            skip_streak: 0,
            recoveries: 0,
            autoplay: get("autoplay").is_none_or(|v| v == "1"),
            listening: crate::listening::Listening::load(&data_dir, listening_scope.as_deref()),
            listening_scope,
            watched: None,
            watched_frame: 0.0,
            normalize: get("normalize").map_or_else(Default::default, |v| crate::audio::Normalize::from_key(&v)),
            log_volume: get("log_volume").is_none_or(|v| v == "1"),
            pause_fade: get("pause_fade").is_none_or(|v| v == "1"),
            skip_silence: get("skip_silence").is_some_and(|v| v == "1"),
            high_quality: get("high_quality").is_none_or(|v| v == "1"),
            backup_stream,
            local_network: get("local_network").is_some_and(|v| v == "1"),
            backup_prompt: BackupPrompt::default(),
            reveal_backup_setting: false,
            backup_setting_highlight_until: 0.0,
            play_songs: get("play_songs").is_none_or(|v| v == "1"),
            show_video: dev_var("YTM_VIDEO").is_some() || get("show_video").is_some_and(|v| v == "1"),
            video_quality: get("video_quality").and_then(|v| v.parse().ok()).filter(|h| VIDEO_QUALITIES.contains(h)).unwrap_or(720),
            video: None,
            video_frame: None,
            video_fill: get("video_fill").is_some_and(|v| v == "1"),
            video_content: None,
            video_content_at: 0.0,
            ambient_light: get("ambient_light").is_some_and(|v| v == "1"),
            glow: None,
            hide_search_videos: get("hide_search_videos").is_some_and(|v| v == "1"),
            hide_explicit,
            show_podcasts,
            show_comments,
            restricted_mode,
            playing_as: None,
            music_videos: HashMap::new(),
            destination: crate::destination::Destination::parse(&get("output_device").unwrap_or_default()),
            destination_name: get("output_device_name").unwrap_or_default(),
            output_devices: Vec::new(),
            updater: None,
            storage: Default::default(),
            close_to_tray: !no_tray && get("close_to_tray").is_none_or(|v| v == "1"),
            mini_x11: get("mini_x11").is_some_and(|v| v == "1"),
            app_icon,
            tray: None,
            tray_registered_at: None,
            tray_retry_at: None,
            tray_off: no_tray,
            tray_error: None,
            show_asserts: 0,
            started_at: std::time::Instant::now(),
            exiting: false,
            window_hidden: false,
            song_notifications: get("song_notifications").is_some_and(|v| v == "1"),
            notifier: None,
            notified: None,
            hidden_to_tray: false,
            good_window: get("window"),
            sidebar_collapsed: get("sidebar_collapsed").is_some_and(|v| v == "1"),
            playlist_order: get("playlist_order").map(|v| v.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect()).unwrap_or_default(),
            hidden_playlists: get("hidden_playlists").map(|v| v.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect()).unwrap_or_default(),
            pinned: get("pinned_playlists").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default(),
            resume: get("resume_points").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default(),
            left_from: None,
            picked: false,
            coll_search: None,
            update_checked: None,
            // A nightly build stays on nightlies until told otherwise. In a Flatpak,
            // Flatpak picks the version, so it's whichever this build is.
            update_nightly: get("update_channel")
                .filter(|_| !crate::update::flatpak())
                .map_or_else(|| crate::update::is_nightly(&crate::update::build_version()), |v| v == "nightly"),
            update_announced: get("update_seen").into_iter().collect(),
            update_seen: get("update_seen"),
            notes_dialog: None,
            // First launch of a newer version than last time: show what changed.
            // YTM_WHATS_NEW=1 shows the card for this version regardless.
            whats_new: {
                let current = crate::update::current_version();
                let last = get("last_version");
                (std::env::var_os("YTM_WHATS_NEW").is_some() || last.is_some_and(|v| crate::update::newer(&current, &v))).then_some(current)
            },
            restart_for_update: false,
            proxy_saved: crate::proxy::active().clone(),
            proxy_mode: crate::proxy::active().clone(),
            proxy_url: match crate::proxy::active() {
                crate::proxy::Setting::Custom(u) => u.clone(),
                _ => String::new(),
            },
            proxy_error: None,
            proxy_test: Default::default(),
            restart_app: false,
            media_cover: Default::default(),
            radio_pending: false,
            used_radio_seeds: Default::default(),
            radio_retry_at: None,
            seek_drag: None,
            seek_wheel: seek_wheel::SeekWheel::default(),
            art_key: None,
            art_uncovered: false,
            track_art: None,
            clip_art: Default::default(),
            clip_shown: false,
            clip_leads: None,
            canvas_covers: Default::default(),
            canvas_apple_done: Default::default(),
            canvas_apple_waiting: Default::default(),
            canvas_missed: Default::default(),
            canvas_waiting: Default::default(),
            motion_views: Default::default(),
            signature_api: get("signature_api").unwrap_or_default(),
            signature_tex: Default::default(),
            signature_images: Default::default(),
            signature_missed: Default::default(),
            signature_waiting: Default::default(),
            hires_sources,
            hires_enabled,
            hires_adding: false,
            hires_draft: String::new(),
            hires_focus: false,
            hires_tests: Default::default(),
            prefer_atmos,
            addons_on,
            mono_servers_on,
            youtube_on,
            source_order,
            jiosaavn,
            jiosaavn_quality,
            monochrome,
            mono_servers,
            mono_tests: Default::default(),
            saavn_test: Default::default(),
            monochrome_test: Default::default(),
            provider_adding: false,
            provider_draft: String::new(),
            provider_focus: false,
            provider_tests: Default::default(),
            provider_last: None,
            audio_info: None,
            show_nerd_stats,
            stream_stats: None,
            upgrading_quality: false,
            upgrade_asked: false,
            disable_direct_stream,
            art_changed: -10.0,
            accent: theme::RED,
            theme_id: crate::preset::DEFAULT_ID.to_owned(),
            chrome_applied: None,
            // Dev hook: YTM_APPEARANCE=light|dark|system tries a mode without saving it.
            appearance: theme::Appearance::from_key(&dev_var("YTM_APPEARANCE").map(str::to_owned).or_else(|| get("appearance")).unwrap_or_default()),
            accent_controls: get("accent_controls").is_some_and(|v| v == "1"),
            anim_bg: get("anim_bg").is_none_or(|v| v == "1"),
            reactive_bg: get("reactive_bg").is_none_or(|v| v == "1"),
            disable_blur: get("disable_blur").is_some_and(|v| v == "1"),
            time_left: get("time_left").is_some_and(|v| v == "1"),
            sponsorblock: get("sponsorblock").is_some_and(|v| v == "1"),
            gapless: get("gapless").is_none_or(|v| v == "1"),
            crossfade: get("crossfade").is_some_and(|v| v == "1"),
            automix: get("automix").is_some_and(|v| v == "1"),
            handoff: false,
            pending_mix: None,
            mix_from: None,
            sleep: None,
            crossfade_secs: get("crossfade_secs").and_then(|v| v.parse().ok()).unwrap_or(5).clamp(1, CROSSFADE_MAX),
            eq_on: get("eq").is_some_and(|v| v == "1"),
            eq_gains: get("eq_gains").and_then(|v| parse_gains(&v)).unwrap_or_default(),
            eq_no_clip: get("eq_no_clip").is_none_or(|v| v == "1"),
            tempo_on: get("tempo").is_some_and(|v| v == "1"),
            speed: 1.0,
            keep_pitch: get("keep_pitch").is_none_or(|v| v == "1"),
            segments: None,
            segment_skipped: f64::NEG_INFINITY,
            bg_time: 0.0,
            last_frame: 0.0,
            search_rect: None,
            search_focused: false,
            search_refocus: false,
            forget_held: false,
            forgetting: None,
            wheel: wheel::Glide::default(),
            np_open: false,
            mini_bar_hidden_for: None,
            np_anim_visible: false,
            np_tab: if get("np_art").is_some_and(|v| v == "1") { NpTab::Art } else { NpTab::Lyrics },
            np_bg: get("np_bg").and_then(|v| crate::preset::BgMode::from_name(&v)),
            // The bar is the default; the dial is a choice.
            np_vol_dial: get("np_vol_dial").is_some_and(|v| v == "1"),
            animated_covers: get("animated_covers").is_none_or(|v| v == "1"),
            visual: theme::VisualPreset::from_key(&get("visual_preset").unwrap_or_default()),
            reduce_motion: get("reduce_motion").is_some_and(|v| v == "1"),
            cover_fx: get("cover_fx").is_none_or(|v| v == "1"),
            lyric_fx: get("lyric_fx").is_none_or(|v| v == "1"),
            lyric_light: get("lyric_light").is_some_and(|v| v == "1"),
            plain_style: None,
            row_drag: None,
            keybinds: keybinds::State::load(&get),
            queue_open: false,
            queue_w: shell::load_queue_w(get("queue_width")),
            fullscreen: false,
            video_full: false,
            mini: mini::Mini::load(get),
            lyrics: None,
            lyrics_sync: None,
            lyrics_extras: None,
            decorations_key: None,
            extras_asked: None,
            show_roman: get("show_roman").is_none_or(|v| v == "1"),
            show_trans: get("show_trans").is_none_or(|v| v == "1"),
            lyrics_full_rate: get("lyrics_full_rate").is_some_and(|v| v == "1"),
            lyric_prefs: lyric_prefs::Prefs::load(&get),
            lyric_view: Default::default(),
            lyric_clock: Default::default(),
            record_angle: 0.0,
            logged_in,
            signing_in: Default::default(),
            transfer: transfer_handle,
            xfer: Default::default(),
            wayland: false,
            jam: Default::default(),
            jam_server: String::new(),
            jam_user: String::new(),
            jam_device: String::new(),
            toast: None,
            undo: None,
            settings_search: String::new(),
            settings_tab: Default::default(),
            palette: Default::default(),
            actions: Vec::new(),
            dialog: None,
            share_pending: None,
            smoke: None,
        };
        app.request_liked(false);
        // The transitions multiplier, before the first frame styles its animation time.
        theme::set_motion(!app.reduce_motion);
        // A saved bundle re-asserts itself at launch, so a setting it came to own since
        // (the lyrics' intensive glow) is in force, not merely remembered. Dev hook:
        // YTM_VISUAL=barebones|high tries a preset without saving it as the listener's.
        if let Some(v) = dev_var("YTM_VISUAL") {
            app.visual = theme::VisualPreset::from_key(v);
            app.apply_visual(None);
        } else if app.visual != theme::VisualPreset::Custom {
            app.apply_visual(None);
        }
        app.queue.hide_explicit = hide_explicit;
        app.sorts.sorts = get("list_sorts").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        // Dev hooks: YTM_SMOKE="query" searches and plays the first song ("id:<videoId>[,<videoId>…]"
        // plays that video; with YTM_VIDEO, shown as a video); YTM_SEARCH
        // only searches; YTM_PAGE opens a page; YTM_NOWPLAYING opens the overlay.
        if let Some(s) = get(SESSION_KEY).filter(|_| std::env::var_os("YTM_SMOKE").is_none()) {
            app.restore_session(&s);
        }
        let smoke = std::env::var("YTM_SMOKE").ok().filter(|q| !q.is_empty());
        if let Some(ids) = smoke.as_deref().and_then(|q| q.strip_prefix("id:")) {
            // "id:a,b,c" queues several.
            let track = |id: &str| Track { id: id.to_owned(), title: id.to_owned(), music_video: dev_var("YTM_VIDEO").is_some(), ..Default::default() };
            app.play_list(ids.split(',').map(track).collect(), 0);
        } else if let Some(q) = smoke {
            app.go(Page::Search(q.clone()));
            app.smoke = Some(q);
        } else if let Some(q) = std::env::var("YTM_SEARCH").ok().filter(|q| !q.is_empty()) {
            app.go(Page::Search(q));
        }
        match std::env::var("YTM_PAGE").as_deref() {
            Ok("home") => app.go(Page::Home),
            Ok("new") | Ok("explore") => app.go(Page::New),
            Ok("library") => app.go(Page::Library(LibTab::Playlists)),
            Ok("uploads") => app.go(Page::Library(LibTab::Uploads)),
            Ok("songs") => app.go(Page::Library(LibTab::Saved)),
            Ok("liked") => app.go(Page::Library(LibTab::Songs)),
            Ok("history") => app.go(Page::Library(LibTab::History)),
            Ok("settings") => app.go(Page::Settings),
            Ok("transfer") => app.go(Page::Transfer),
            Ok("jam") => app.go(Page::Jam),
            Ok(p) if p.starts_with("album:") => app.go(Page::Album(p[6..].to_owned())),
            Ok(p) if p.starts_with("mood:") => app.go(Page::Mood(p[5..].to_owned())),
            Ok(p) if p.starts_with("artist:") => app.go(Page::Artist(p[7..].to_owned())),
            Ok(p) if p.starts_with("playlist:") => app.go(Page::Playlist(p[9..].to_owned())),
            Ok(p) if p.starts_with("search:") => app.go(Page::Search(p[7..].to_owned())),
            _ => {}
        }
        // YTM_UPLOAD=<file> uploads that file as if it had been picked.
        if let Some(f) = std::env::var_os("YTM_UPLOAD") {
            *app.picked_uploads.lock().unwrap() = Some(vec![f.into()]);
        }
        // Dev hook: YTM_PROXY_INPUT=<address> opens Settings › Network on Custom with it typed in.
        if let Some(v) = dev_var("YTM_PROXY_INPUT") {
            app.proxy_mode = crate::proxy::Setting::Custom(String::new());
            app.proxy_url = v.to_owned();
        }
        if std::env::var("YTM_NOWPLAYING").is_ok() {
            app.np_open = true;
        }
        // Dev hook: YTM_NP_TAB=comments|upnext|art opens that panel.
        match std::env::var("YTM_NP_TAB").as_deref() {
            Ok("comments") => app.np_tab = NpTab::Comments,
            Ok("upnext") => app.np_tab = NpTab::UpNext,
            Ok("art") => app.np_tab = NpTab::Art,
            _ => {}
        }
        app.jam.name = get("jam_name").unwrap_or_default();
        app.jam_server = get("jam_server").unwrap_or_default();
        app.jam_user = get("jam_user").unwrap_or_default();
        app.jam_device = get("jam_device").unwrap_or_default();
        // Last launch's name, picture and playlists, so they show at once; the account
        // menu and the library replace them when they arrive.
        if app.logged_in
            && let Some(c) = get("account_cache").and_then(|j| serde_json::from_str::<AccountCache>(&j).ok())
        {
            app.account_name = c.name;
            app.account_avatar = c.avatar;
            app.sidebar_cache = Some(c.playlists).filter(|p| !p.is_empty());
        }
        // Last launch's Home, so it shows at once; the request above replaces it.
        // The bans apply to it too — a cache written before a ban isn't a loophole.
        if let Some(c) = std::fs::read(app.backend.data_dir().join(HOME_CACHE))
            .ok()
            .and_then(|b| serde_json::from_slice::<HomeCache>(&b).ok())
            .filter(|c| c.logged_in == app.logged_in && !c.shelves.is_empty())
        {
            let shelves = responses::drop_banned_shelves(c.shelves, &app.listening.banned);
            if !shelves.is_empty() {
                app.home = Some(HomeState { chips: c.chips, shelves, continuation: None, loading_more: None, picks_loading: false, picks_expanded: false });
            }
        }
        // Dev hook: YTM_QUEUE opens the queue drawer.
        if std::env::var_os("YTM_QUEUE").is_some() {
            app.queue_open = true;
        }
        jam::dev_hooks(&mut app);
        // An account's first launch here: its taste starts from its own history and
        // likes (see `Resp::SeedTaste`); what plays here takes over from there.
        if app.logged_in && !app.listening.seeded {
            app.request_for_listening(Req::SeedTaste);
        }
        app.rebuild_home_rows();
        app.audio.set_normalize(app.normalize);
        app.set_gapless();
        app.set_crossfade();
        app.audio.set_pause_fade(app.pause_fade);
        app.audio.set_skip_silence(app.skip_silence);
        app.set_eq();
        // The saved repeat goes out now, not on the first frame: a widget can ask as soon
        // as the name appears.
        if let Some(m) = &mut app.media {
            m.sync_modes(app.queue.shuffled(), app.queue.repeat);
        }
        app
    }

    /// Write the listening to its own scope's store, off the UI thread (see
    /// `listening_scope`): every place the store changes calls this, so none has to
    /// know which account's file is current.
    pub(super) fn store_listening(&self) {
        self.listening.store(self.backend.data_dir(), self.listening_scope.as_deref());
    }

    pub(super) fn request_for_listening(&self, req: Req) {
        self.backend.request_scoped(req, Some(self.listening_scope.clone()));
    }

    // ---------------------------------------------------------------- navigation

    pub(super) fn go(&mut self, page: Page) {
        // An episode's show stands where a song's artist does; it opens as the playlist it is.
        let page = match page {
            Page::Artist(id) if crate::ytm::list_id(&id) != id => Page::Playlist(id),
            p => p,
        };
        self.np_open = false;
        if page == self.page {
            // Clicking the page you're on refreshes it.
            self.refresh();
            return;
        }
        // Leaving a page deloads its motion clips: no decoder keeps running unseen.
        self.motion_views.clear();
        // A settings search is for the session there: a new visit starts clean.
        if self.page == Page::Settings {
            self.settings_search.clear();
        }
        let prev = std::mem::replace(&mut self.page, page);
        self.back.push(prev);
        self.forward.clear();
        self.page_loaded();
    }

    /// In full screen, back leaves it, as Esc does.
    pub(super) fn nav_back(&mut self, ctx: &egui::Context) {
        if self.fullscreen {
            self.set_fullscreen(ctx, false);
        } else if self.np_open {
            self.np_open = false;
        } else if let Some(p) = self.back.pop() {
            self.motion_views.clear();
            self.forward.push(std::mem::replace(&mut self.page, p));
            self.page_loaded();
        }
    }

    pub(super) fn nav_forward(&mut self) {
        if let Some(p) = self.forward.pop() {
            self.motion_views.clear();
            self.back.push(std::mem::replace(&mut self.page, p));
            self.page_loaded();
        }
    }

    /// Reload the current page's data in place: no page transition, the page stays as
    /// it is until the new data arrives.
    pub(super) fn refresh(&mut self) {
        let changed = self.page_changed;
        self.page_loaded();
        self.page_changed = changed;
    }

    /// The search box holds the query of the search page you're on, and is empty elsewhere.
    pub(super) fn reset_search(&mut self) {
        self.search_synced = match &self.page {
            Page::Search(q) => q.clone(),
            _ => String::new(),
        };
        self.search_text = self.search_synced.clone();
        self.suggestions = Default::default();
        self.suggest_sel = None;
    }

    /// Start the page transition and (re)load the page's data. Every page refreshes on
    /// each visit (things change outside the app: likes, other devices, new releases),
    /// showing the cached copy meanwhile.
    pub(super) fn page_loaded(&mut self) {
        self.page_changed = -1.0; // stamped with the frame time on the next pass
        self.reset_search();
        // A page still looked up from a link isn't the newest place to go any more.
        self.link_pending.take_if(|l| matches!(l, Link::Resolve(_)));
        // Choosing a transfer match lasts while searching; any other page ends it.
        if !matches!(self.page, Page::Search(_)) {
            self.xfer.picking = None;
        }
        if let Some(id) = self.page_list().map(str::to_owned) {
            self.lists.move_to_front(&id);
        }
        let req = match &self.page.clone() {
            Page::Home if !self.home_loading => {
                self.home_loading = true;
                self.home_mood = false;
                Some(Req::Home(None))
            }
            Page::New => Some(Req::Explore(self.preferred_artist_ids())),
            Page::Mood(p) if self.mood.as_ref().is_none_or(|m| &m.params != p) => Some(Req::Mood(p.clone())),
            // The empty search is the page's landing state: nothing to ask for.
            Page::Search(q) if !q.trim().is_empty() && self.search.as_ref().is_none_or(|s| &s.query != q || s.scope != self.search_scope) => match self.search_scope {
                crate::ytm::Scope::Everywhere => Some(Req::Search(q.clone())),
                scope => Some(Req::SearchIn { query: q.clone(), scope }),
            },
            Page::Album(id) | Page::Playlist(id) => {
                self.visit_list(id, matches!(self.page, Page::Album(_)));
                None
            }
            Page::Artist(id) => Some(Req::Artist(id.clone())),
            Page::ArtistShelf { artist, title } => self.open_shelf(artist, title),
            Page::Library(LibTab::History) if self.logged_in => Some(Req::History),
            // The tab's local half is on this computer: the files are read again on each
            // visit, and the uploads above them only ask when signed in.
            Page::Library(LibTab::Uploads) => {
                self.read_local();
                self.logged_in.then(|| Req::Uploads)
            }
            // On this computer: no request, and the files are read again on each visit.
            Page::Downloads => {
                self.read_downloads();
                self.all_downloaded.clear();
                None
            }
            Page::Library(LibTab::Saved) => {
                if self.logged_in {
                    self.visit_list(LIBRARY_SONGS, false);
                }
                None
            }
            Page::Library(LibTab::Songs) => {
                if self.logged_in {
                    self.visit_list(LIKED_MUSIC, false);
                }
                None
            }
            Page::Library(_) if self.logged_in => Some(Req::Library),
            _ => None,
        };
        // The spinner is only for a page with nothing to show yet.
        let cached = match &self.page {
            Page::Home => self.home.is_some(),
            Page::New => self.explore.is_some(),
            Page::Mood(p) => self.mood.as_ref().is_some_and(|m| &m.params == p),
            Page::Album(id) | Page::Playlist(id) => self.opened(id).is_some(),
            Page::Artist(id) => self.artist.as_ref().is_some_and(|a| &a.id == id),
            Page::ArtistShelf { artist, title } => self.shelf.as_ref().is_some_and(|s| s.key == (artist.clone(), title.clone()) && !s.loading),
            Page::Library(LibTab::History) => self.history.is_some(),
            Page::Library(LibTab::Uploads) => self.uploads.is_some() || !self.logged_in,
            Page::Downloads => true,
            Page::Library(LibTab::Songs) => self.opened(LIKED_MUSIC).is_some(),
            Page::Library(LibTab::Saved) => self.opened(LIBRARY_SONGS).is_some(),
            Page::Library(_) => self.library.is_some(),
            _ => false,
        };
        let coming = self.page_list().is_some_and(|id| self.lists.loading(id));
        self.loading = (req.is_some() || coming) && !cached;
        self.load_failed = false;
        match req {
            Some(Req::Library) => self.request_library(),
            Some(r) => self.backend.request(r),
            None => {}
        }
    }

    /// The album or playlist the page shows (the Library's liked songs are Liked Music).
    pub(super) fn page_list(&self) -> Option<&str> {
        match &self.page {
            Page::Album(id) | Page::Playlist(id) => Some(id),
            Page::Library(LibTab::Songs) => Some(LIKED_MUSIC),
            Page::Library(LibTab::Saved) => Some(LIBRARY_SONGS),
            _ => None,
        }
    }

    /// A shelf page (a Show all) is opening: keep the copy the artist page already
    /// holds, or ask for the shelf's full list from its More link. `None` when the
    /// kept copy stands.
    pub(super) fn open_shelf(&mut self, artist: &str, title: &str) -> Option<Req> {
        if self.shelf.as_ref().is_some_and(|s| s.key == (artist.to_owned(), title.to_owned()) && !s.loading) {
            return None;
        }
        // The songs' Show all lists what the artist page holds when YouTube named no
        // playlist for them; with one, the shelf never opens (the playlist does).
        let Some(a) = self.artist.as_ref().filter(|a| a.id == artist) else {
            self.shelf = Some(ShelfPage { key: (artist.to_owned(), title.to_owned()), title: title.to_owned(), artist_name: String::new(), cards: Vec::new(), tracks: None, loading: true });
            self.shelf_pending = Some((artist.to_owned(), title.to_owned()));
            return Some(Req::Artist(artist.to_owned()));
        };
        let name = a.name.clone();
        let shelf_title = shelf_title(title);
        if title == SONGS_SHELF {
            self.shelf = Some(ShelfPage { key: (artist.to_owned(), title.to_owned()), title: shelf_title, artist_name: name, cards: Vec::new(), tracks: Some(a.top.clone()), loading: false });
            return None;
        }
        let more = if title == SINGLES_SHELF { a.singles_more.clone() } else { a.albums_more.clone() };
        match more {
            Some(link) => {
                self.shelf = Some(ShelfPage { key: (artist.to_owned(), title.to_owned()), title: shelf_title, artist_name: name, cards: Vec::new(), tracks: None, loading: true });
                Some(Req::ArtistShelf { browse_id: link.browse_id, params: link.params, artist: artist.to_owned(), title: title.to_owned() })
            }
            // No More button (YouTube offered none): the page's own cards are the shelf.
            None => {
                let cards = if title == SINGLES_SHELF { a.singles.clone() } else { a.albums.clone() };
                self.shelf = Some(ShelfPage { key: (artist.to_owned(), title.to_owned()), title: shelf_title, artist_name: name, cards, tracks: None, loading: false });
                None
            }
        }
    }

    /// The song's animated cover, the way ytm-rs draws it: Apple Music's clip for its
    /// release (looked up once per song, the answer remembered on disk), or Spotify's
    /// canvas for the song where Apple has none. The newest frame of it, started the
    /// first time it's seen; `None` until a source has answered (or if neither has one).
    pub(super) fn animated_cover(&mut self, ctx: &egui::Context, track: &crate::model::Track, max_width: u32) -> Option<widgets::MotionSprite> {
        if !self.animated_covers || track.id.is_empty() {
            return None;
        }
        // Borrowed for the lookups: this runs every frame, and the id only needs
        // owning on the one frame a lookup is started.
        let id = track.id.as_str();
        if let Some(url) = self.canvas_covers.get(id).cloned() {
            let sprite = self.motion_sprite(ctx, id, &url, max_width)?;
            if self.current_id() == Some(id) {
                self.clip_shown = true;
                if self.clip_leads.as_deref() != Some(id) && self.clip_art.contains_key(id) {
                    self.clip_leads = Some(id.to_owned());
                    let now = ctx.input(|i| i.time);
                    self.show_cover_colours(now);
                }
            }
            return Some(sprite);
        }
        // Apple first, once per song. `canvas` remembers found clips and misses on
        // disk, so neither is asked again for days.
        if !self.canvas_apple_done.contains(id) {
            if !self.canvas_apple_waiting.contains(id) {
                self.canvas_apple_waiting.insert(id.to_owned());
                self.backend.request(Req::Canvas { track: track.clone() });
            }
            return None;
        }
        // Spotify's canvas for the song, for a listener signed in to Spotify.
        if self.canvas_missed.get(id).is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(600)) {
            return None;
        }
        if !self.canvas_waiting.contains(id) {
            self.canvas_waiting.insert(id.to_owned());
            let artist = track.artists.first().map(|a| a.name.clone()).unwrap_or_else(|| track.artist_line());
            self.backend.request(Req::SpotifyCanvas { key: track.id.clone(), title: track.title.clone(), artist, duration_ms: track.duration.map(|d| d as u64 * 1000) });
        }
        None
    }

    /// The artist's handwritten signature, from the service in Settings: asked for once
    /// per name, uploaded the frame it arrives. `None` while it's on its way or when
    /// the service has none for them.
    pub(super) fn signature_texture(&mut self, ctx: &egui::Context, name: &str) -> Option<egui::TextureHandle> {
        let endpoint = crate::artist_signature::endpoint(&self.signature_api);
        // The service keys by the artist: `Billie Eilish - Topic` must ask (and cache)
        // as `Billie Eilish`.
        let name = crate::artist_signature::canonical(name);
        let canon = crate::artist_signature::key(&name);
        if endpoint.is_empty() || canon.is_empty() {
            return None;
        }
        // The link is part of the key: an answer from a service the field no longer
        // holds is not this artist's signature.
        let key = format!("{endpoint}\u{1}{canon}");
        if let Some(tex) = self.signature_tex.get(&key) {
            return Some(tex.clone());
        }
        if let Some((w, h, rgba)) = self.signature_images.remove(&key) {
            let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            let tex = ctx.load_texture("artist-signature", image, egui::TextureOptions::LINEAR);
            // A few artists' marks at most: the header never shows two at once.
            if self.signature_tex.len() >= 8 {
                self.signature_tex.clear();
            }
            self.signature_tex.insert(key, tex.clone());
            return Some(tex);
        }
        if self.signature_missed.get(&key).is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(60)) {
            return None;
        }
        if self.signature_waiting.insert(key.clone()) {
            self.backend.request(Req::ArtistSignature { key, endpoint, name });
        }
        None
    }

    /// A new link is a different service: what was read from the old one is no longer
    /// evidence.
    pub(super) fn signature_reset(&mut self) {
        self.signature_tex.clear();
        self.signature_images.clear();
        self.signature_missed.clear();
        self.signature_waiting.clear();
    }

    /// The sources' priority as Settings has it now, handed to the backend: the rows'
    /// order with each one's switch.
    pub(super) fn apply_sources(&self) {
        let cfg = self
            .source_order
            .iter()
            .map(|kind| {
                let on = match kind {
                    crate::backend::MusicSource::Addons => self.addons_on,
                    crate::backend::MusicSource::MonoServers => self.mono_servers_on,
                    crate::backend::MusicSource::Monochrome => self.monochrome,
                    crate::backend::MusicSource::JioSaavn => self.jiosaavn,
                    crate::backend::MusicSource::Youtube => self.youtube_on,
                };
                (*kind, on)
            })
            .collect::<Vec<_>>();
        self.backend.set_sources(&cfg);
    }

    /// The newest frame of a motion clip, started the first time it's seen. The decoders
    /// on screen are capped so old pages don't leave threads behind.
    pub(super) fn motion_sprite(&mut self, ctx: &egui::Context, id: &str, url: &str, max_width: u32) -> Option<widgets::MotionSprite> {
        // Never decode wider than the player's sleeve needs; frames and textures are
        // sized by this, so it bounds the whole feature's memory.
        let max_width = max_width.clamp(64, 640);
        // A view that scrolled away stops being asked for; its decoder goes soon after.
        self.motion_views.retain(|_, v| v.last_used.elapsed() < Duration::from_secs(6));
        // One decoder per cover. The strip and the player ask for different sizes, and
        // replacing it per caller would restart the clip every frame and never show a
        // frame: a bigger view takes over only when it needs a wider decode.
        let stale = self.motion_views.get(id).map_or(true, |v| v.width < max_width);
        if stale {
            // At the cap, the least recently used view makes way for the new one.
            if self.motion_views.len() >= MOTION_VIEWS
                && let Some(oldest) = self.motion_views.iter().min_by_key(|(_, v)| v.last_used).map(|(k, _)| k.clone())
            {
                self.motion_views.remove(&oldest);
            }
            // Apple's clips arrive as an HLS master playlist; Spotify's canvases are
            // one plain mp4, which decodes through its own download path.
            let is_mp4 = url.split(['?', '#']).next().is_some_and(|p| p.to_ascii_lowercase().ends_with(".mp4"));
            let motion = if is_mp4 { crate::motion::play_mp4(ctx, url, max_width) } else { crate::motion::play(ctx, url, max_width) };
            self.motion_views.insert(id.to_owned(), MotionView::new(motion, max_width));
        }
        // The clip's clock follows the music: paused, the cover holds still.
        // Read before the borrow of `motion_views`: `playing` wants all of `self`.
        let playing = self.playing() || self.buffering;
        // The song's clip colours are kept already: its first frame needn't be taken again.
        let known = self.clip_art.contains_key(id);
        let view = self.motion_views.get_mut(id)?;
        view.last_used = std::time::Instant::now();
        view.set_playing(playing);
        let (tex, colours) = view.texture(ctx, known)?;
        if let Some(art) = colours {
            self.clip_art.insert(id.to_owned(), art);
        }
        Some(widgets::MotionSprite { id: tex.id(), size: tex.size_vec2() })
    }

    /// The accent and background to [`Self::cover_colours`], crossfading there.
    pub(super) fn show_cover_colours(&mut self, now: f64) {
        let Some(art) = self.cover_colours().cloned() else { return };
        self.accent = art.accent;
        if let Some(bg) = &self.bg {
            bg.set_art(art);
        }
        self.art_changed = now;
    }

    /// The playing song's cover colours, preferring its visible animated cover.
    pub(super) fn cover_colours(&self) -> Option<&crate::art::Art> {
        let id = self.current_id()?;
        (self.clip_leads.as_deref() == Some(id))
            .then(|| self.clip_art.get(id))
            .flatten()
            .or_else(|| self.track_art.as_ref().filter(|_| self.art_key.as_deref() == Some(id)))
    }

    /// The animated cover went off screen (Now playing closed, the window hidden): the
    /// colours go back to the still cover's if they were the clip's.
    pub(super) fn drop_cover_clip(&mut self, now: f64) {
        if self.clip_leads.take().is_some() {
            self.show_cover_colours(now);
        }
    }

    pub(super) fn accent_color(&self) -> Color32 {
        let c = self.look().accent(self.accent);
        if theme::light() {
            // A pale cover colour would barely show on light pages: deepen it.
            let luma = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
            if luma > 150.0 {
                return theme::lerp_color(c, Color32::BLACK, ((luma - 150.0) / 105.0 * 0.45).min(0.45));
            }
        }
        c
    }

    /// Whether pages draw light: only the ytm-rs theme has a light mode, and it follows
    /// Settings › Appearance › Mode.
    pub(super) fn light_pages(&self, ctx: &egui::Context) -> bool {
        self.look().id == crate::preset::DEFAULT_ID && self.appearance.is_light(ctx)
    }

    /// The active theme preset. Synced once per frame (`sync_look`), so this is a plain
    /// index, not a search.
    pub(super) fn look(&self) -> &'static crate::preset::Preset {
        crate::preset::active()
    }

    pub(super) fn sync_look(&self) {
        let id = self.theme_id.as_str();
        if crate::preset::active().id != id {
            crate::preset::set_active(id);
        }
    }

    /// Height of the bottom player area: the capsule's 56 points plus the margin it
    /// floats on.
    pub(super) fn bar_height(&self) -> f32 {
        86.0
    }

    pub(super) fn toast(&mut self, msg: impl Into<String>) {
        self.settle();
        self.toast = Some((without_urls(msg.into()), -1.0));
    }

    /// How long the toast stays before it fades: long enough to reach its Undo, if it has one.
    pub(super) fn toast_hold(&self) -> f32 {
        if self.undo.is_some() { 7.0 } else { 4.1 }
    }

    /// Settings › Storage's Clear cache, once asked. An update that's downloading or
    /// waiting to install keeps its files.
    pub(super) fn clear_cache(&mut self, ctx: &egui::Context) {
        use crate::update::State;
        let keep_updates = self.updater.as_ref().is_some_and(|u| matches!(u.state(), State::Downloading { .. } | State::Ready { .. }));
        self.storage.clear(ctx, self.backend.data_dir(), &crate::downloads::folder(), keep_updates);
    }

    /// Settings › Storage's Remove all downloads, once asked.
    pub(super) fn remove_downloads(&mut self, ctx: &egui::Context) {
        self.storage.remove_downloads(ctx, self.backend.data_dir(), &crate::downloads::folder());
    }

    /// Settings › Appearance › Visual preset: set every setting the bundle owns — the
    /// rest (Mode, Font, Zoom…) are the listener's own. The lyrics' intensive glow is
    /// one of them (it lives in Appearance now, not Lyrics). `ctx` re-styles the
    /// animation time; `None` at launch, where the first frame styles it anyway.
    pub(super) fn apply_visual(&mut self, ctx: Option<&egui::Context>) {
        use crate::theme::VisualPreset;
        match self.visual {
            VisualPreset::Custom => {}
            // Older computers: no animation or glow anywhere. The backdrop stays the
            // theme's own — held still by the no-animation settings — and its heavy
            // blur with it. Playback itself is untouched.
            VisualPreset::Barebones => {
                self.anim_bg = false;
                self.reactive_bg = false;
                self.disable_blur = false;
                self.animated_covers = false;
                self.ambient_light = false;
                self.reduce_motion = true;
                self.cover_fx = false;
                self.lyric_fx = false;
                self.lyric_prefs.glow_boost = false;
                self.lyric_light = true;
                self.np_bg = None;
                self.lyrics_full_rate = false;
            }
            VisualPreset::High => {
                self.anim_bg = true;
                self.reactive_bg = true;
                self.disable_blur = false;
                self.animated_covers = true;
                self.ambient_light = true;
                self.reduce_motion = false;
                self.cover_fx = true;
                self.lyric_fx = true;
                self.lyric_prefs.glow_boost = true;
                self.lyric_light = false;
                self.np_bg = None;
                self.lyrics_full_rate = true;
            }
        }
        theme::set_motion(!self.reduce_motion);
        if let Some(ctx) = ctx {
            theme::install_style(ctx);
        }
    }

}



impl App {
    pub(crate) fn has_track(&self) -> bool {
        self.current().is_some()
    }

    pub(crate) fn has_mini_bar(&self) -> bool {
        self.current()
            .is_some_and(|track| self.mini_bar_hidden_for.as_deref() != Some(track.id.as_str()))
    }

    pub(crate) fn is_playing_or_buffering(&self) -> bool {
        self.playing() || self.buffering
    }

    pub(crate) fn sync_host_theme(&mut self, dark: bool) {
        let target = if dark {
            theme::Appearance::Dark
        } else {
            theme::Appearance::Light
        };
        if self.appearance != target {
            self.appearance = target;
        }
    }

    pub(crate) fn embedded_save(&mut self, storage: &mut dyn eframe::Storage) {
        <Self as eframe::App>::save(self, storage);
    }

    /// Release OpenGL resources before the window's GL context is destroyed on hide/close.
    pub(crate) fn destroy_gl(&mut self, gl: Option<&eframe::glow::Context>) {
        if let (Some(gl), Some(bg)) = (gl, self.bg.take()) {
            bg.destroy(gl);
        } else {
            self.bg = None;
        }
        self.motion_views.clear();
        self.video_frame = None;
        self.glow = None;
        self.signature_tex.clear();
        self.lyric_view.release_context_textures();
        self.mini.release_context_textures();
        self.chrome_applied = None;
    }

    /// Rebind Music's UI to a freshly created window/egui/GL context after tray reopen.
    pub(crate) fn rebind_context(&mut self, ctx: &egui::Context, gl: Option<&eframe::glow::Context>) {
        self.bg = gl.and_then(|g| Background::new(g).map_err(|e| log::warn!("music shader: {e:#}")).ok());
        self.motion_views.clear();
        self.video_frame = None;
        self.glow = None;
        self.signature_tex.clear();
        self.lyric_view.release_context_textures();
        self.mini.release_context_textures();
        ctx.add_bytes_loader(Arc::new(crate::images::HttpImages::new(self.backend.clone())));
        ctx.add_texture_loader(Arc::new(crate::images::Textures::default()));
        theme::install_style(ctx);
        theme::apply_chrome(ctx, self.look());
        self.chrome_applied = Some(self.look().id.clone());
        let now = ctx.input(|i| i.time);
        self.show_cover_colours(now);
        ctx.request_repaint();
    }

    /// Background player tick, called every frame even while Chats or Calls are shown.
    pub(crate) fn embedded_logic(&mut self, ctx: &egui::Context, active_page: bool) {
        let now = ctx.input(|i| i.time);
        if active_page {
            pace::frame(ctx);
            self.lyric_view.release_hidden(ctx.cumulative_pass_nr());
        }
        if !self.clip_shown || self.clip_leads.as_deref() != self.current_id() {
            self.drop_cover_clip(now);
        }
        self.clip_shown = false;
        self.sync_look();
        self.pump(ctx, now);
        self.sync_sleep();
        self.sync_staged();
        if let Some(t) = self.sorting.values().filter_map(lists::SortWait::due).reduce(f64::min) {
            ctx.request_repaint_after(Duration::from_secs_f64((t - now).max(0.0)));
        }
        self.skip_segments(ctx, now);
        self.request_lyric_extras();
        if active_page {
            let picked = self.picked_uploads.lock().unwrap().take().unwrap_or_default();
            let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_owned())
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect()
            });
            if !picked.is_empty() {
                self.upload_files(picked);
            }
            if !dropped.is_empty() {
                self.add_local(ctx, dropped);
            }
        }
        if self.local_seen != crate::local::revision() {
            self.read_local();
        }
        if let Some(n) = self.take_local_added() {
            self.toast(if n == 0 {
                "No new songs in those files".to_owned()
            } else if n == 1 {
                "Added 1 song to Local music".to_owned()
            } else {
                format!("Added {n} songs to Local music")
            });
        }
        transfer::poll(self, ctx, now);
        for a in std::mem::take(&mut self.actions) {
            self.apply(a);
        }
        self.seek_wheel_rest(ctx, now);
        if self.page_changed < 0.0 {
            self.page_changed = now;
        }
        let focused = ctx.input(|i| i.focused);
        let refocused = focused && !self.was_focused;
        self.was_focused = focused;
        self.sync_tempo();
        self.sync_server_queue(refocused, now);
        self.sync_lastfm();
        let np = widgets::NowPlaying {
            song: self.current_id().map(str::to_owned),
            source: self.queue_source.clone(),
            playing: self.playing() || self.buffering,
        };
        ctx.data_mut(|d| d.insert_temp(widgets::NowPlaying::id(), np));
        let hold = f64::from(self.toast_hold()) + 0.4;
        if let Some((_, t)) = &mut self.toast {
            if *t < 0.0 {
                *t = now;
            } else if now - *t > hold {
                self.toast = None;
            }
        }
        if self.toast.is_none() {
            self.settle();
        } else if self.undo.is_some() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        let playing = self.playing();
        let np_target = self.np_open && self.current().is_some();
        let np_anim = theme::anim_bool_timed(ctx, "np-open", np_target, 0.42);
        self.np_anim_visible = np_target || np_anim > 0.001;
        let modal_showing = !active_page && self.np_anim_visible;
        if active_page || modal_showing {
            if self.np_anim_visible && (playing || !np_target || np_anim < 1.0) {
                let spinning = !self.reduce_motion && self.look().cover.shape == crate::preset::Shape::Record;
                let clip = self.animated_covers && self.clip_leads.as_deref() == self.current_id();
                let wait = if self.disable_blur && !self.lyrics_full_rate && !spinning && !clip {
                    Duration::from_millis(66)
                } else {
                    Duration::from_millis(33)
                };
                pace::repaint_after(ctx, wait);
            } else if playing && widgets::equalizer_shown(ctx) {
                pace::repaint_after(ctx, Duration::from_millis(16));
            } else if playing && self.anim_bg && !self.disable_blur && shell::pages_bg_moves(self.look()) {
                pace::repaint_after(ctx, Duration::from_millis(66));
            } else if playing || self.buffering {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        } else if playing || self.buffering {
            let word_sync = self.lyric_choice().is_some_and(|l| l.sync == crate::lyrics::Sync::Word);
            ctx.request_repaint_after(Duration::from_millis(if word_sync { 33 } else { 120 }));
        }
    }
}
