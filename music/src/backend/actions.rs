use super::*;

impl Backend {
    pub(super) fn stream_usable(&self, s: &Arc<Shared>) -> bool {
        !s.is_stopped() && !(self.visionos_hls.load(Ordering::Relaxed) && s.segments.is_none() && !s.is_complete())
    }

    pub(super) fn staged_usable(&self, s: &StagedTrack, video_id: &str) -> bool {
        s.video_id == video_id && s.backup_revision == self.backup_stream_revision.load(Ordering::Relaxed) && self.stream_usable(&s.shared)
    }

    pub(super) fn cancel_if_not_current(&self, s: &Arc<Shared>) {
        let staged = self.staged.lock().unwrap();
        let current = self.current.lock().unwrap();
        if staged.as_ref().is_none_or(|c| !Arc::ptr_eq(&c.shared, s))
            && current.as_ref().is_none_or(|(_, c)| !Arc::ptr_eq(c, s)) {
            s.cancel();
        }
    }

    /// Open the next song's decoder ahead of the current track's end and queue it for
    /// gapless handoff. Errors fail quietly so normal end-of-track advance still runs.
    pub(super) async fn stage_next(&self, listed: &str, after: u64, generation: u64, song_of: Option<&Track>, fallback_duration_ms: u64, track: Option<&Track>) -> anyhow::Result<()> {
        let still_staged = || {
            self.audio.status.wanted_gen.load(Ordering::Relaxed) == after
                && self.audio.status.staged_gen.load(Ordering::Acquire) == generation
        };
        if !still_staged() {
            return Ok(());
        }
        let backup_revision = self.backup_stream_revision.load(Ordering::Relaxed);
        let mut song = self.song_version(listed, song_of, PREFETCH_SONG_WAIT).await;
        if !still_staged() {
            return Ok(());
        }
        let mut video_id = song.as_ref().map_or(listed, |s| s.id.as_str()).to_owned();
        let buffered = {
            let mut slot = self.prefetched.lock().unwrap();
            // Taking the prefetch also takes its deferred addons with it: a song the
            // gapless handoff plays straight from the buffer doesn't get that fallback,
            // and a failed stage leaves the normal play path to open the stream afresh.
            slot.as_ref().is_some_and(|(id, (s, _))| *id == video_id && self.stream_usable(s)).then(|| slot.take().map(|(_, (s, _))| s)).flatten()
        }
        .or_else(|| self.current.lock().unwrap().as_ref().filter(|(id, s)| *id == video_id && s.is_complete()).map(|(_, s)| s.clone()))
        // Staged before a pause or seek near the end let it go: the same stream again.
        .or_else(|| self.staged.lock().unwrap().as_ref().filter(|s| self.staged_usable(s, &video_id)).map(|s| s.shared.clone()));
        let meta = song.clone().or_else(|| song_of.cloned()).or_else(|| track.cloned());
        let shared = match buffered {
            Some(s) => s,
            None => match self.open_stream(&video_id, false, meta.as_ref()).await {
                Ok(s) => s.0,
                Err(e) if song.is_some() => {
                    log::warn!("stage: {listed}'s song {video_id} failed ({e:#}); falling back to music video");
                    (song, video_id) = (None, listed.to_owned());
                    self.open_stream(listed, false, track.or(song_of)).await?.0
                }
                Err(e) => return Err(e),
            },
        };
        if !still_staged() {
            self.cancel_if_not_current(&shared);
            return Ok(());
        }
        let old = {
            let mut slot = self.staged.lock().unwrap();
            if !still_staged() {
                return Ok(());
            }
            slot.replace(StagedTrack::new(generation, video_id, shared.clone(), backup_revision))
        };
        if let Some(old) = old
            && !Arc::ptr_eq(&old.shared, &shared)
        {
            self.cancel_if_not_current(&old.shared);
        }
        let (this, shared2) = (self.clone(), shared.clone());
        tokio::task::spawn_blocking(move || {
            let valid = || {
                this.audio.status.wanted_gen.load(Ordering::Relaxed) == after
                    && this.audio.status.staged_gen.load(Ordering::Acquire) == generation
            };
            let drop_if_stale = || {
                // A skip or newer stage may already own this stream.
                let old = this.staged.lock().unwrap().take_if(|s| s.generation == generation);
                if let Some(old) = old {
                    this.cancel_if_not_current(&old.shared);
                }
            };
            match stream::decoder(shared, false) {
                Ok(decoder) => {
                    if !valid() {
                        drop_if_stale();
                        return;
                    }
                    // Pre-decode the first Tempo block and warm head blocks off the audio thread
                    // so the real-time callback never stalls on the network at handoff.
                    let song_ms = Arc::new(std::sync::atomic::AtomicU64::new(0));
                    let stats = stream::Stats::of(&shared2, &decoder);
                    let info = shared2.info.clone().map(|mut info| {
                        info.sample_rate = Some(stats.sample_rate);
                        info.channels = Some(stats.channels as u8);
                        info
                    });
                    let metadata = Box::new(crate::audio::GaplessMetadata { song, stats, info });
                    let tempo = Box::new(crate::audio::tempo::Tempo::new(decoder, this.audio.status.speed_arc(), std::time::Duration::ZERO, song_ms.clone()));
                    if shared2.warm_head(std::time::Duration::from_secs(1)) && valid() {
                        this.audio.send(AudioCmd::QueueNext { after, generation, tempo, song_ms, shared: shared2, fallback_duration_ms, metadata });
                    } else {
                        drop_if_stale();
                    }
                }
                Err(e) => {
                    log::debug!("stage gen {generation}: decoder failed ({e:#}); will fall back at end");
                    drop_if_stale();
                }
            }
        });
        Ok(())
    }

    pub(super) fn gapless_started(&self, video_id: String, generation: u64) {
        {
            let mut slot = self.staged.lock().unwrap();
            if let Some(staged) = slot.take_if(|s| s.generation == generation) {
                *self.current.lock().unwrap() = Some((staged.video_id, staged.shared));
            }
        }
        if !crate::local::is_local(&video_id) && self.is_logged_in() && reports_plays() {
            self.spawn_report_play(video_id, generation);
        }
    }

    pub(super) fn spawn_report_play(&self, id: String, generation: u64) {
        let this = self.clone();
        self.rt.spawn(async move {
            // The player request needs the current signatureTimestamp, or YouTube
            // leaves out the stats URL. Without a solver, try anyway as before.
            let sts = match this.jsc.player(&this.http()).await {
                Ok(p) => Some(p.sts),
                Err(e) => {
                    log::debug!("report play of {id} without signatureTimestamp: {e:#}");
                    None
                }
            };
            match ytm::report_play(&this.api, &id, sts).await {
                Ok(w) => {
                    log::debug!("reported play of {id}");
                    this.report_watchtime(&id, generation, w).await;
                }
                Err(e) => log::warn!("couldn't report play of {id}: {e:#}"),
            }
        });
    }

    /// Report how much of play `generation` is heard, on the web player's schedule
    /// (10, 20 and 30 s in, then every 40 s), with a last report once it ends or is left.
    /// Each covers the stretch played since the one before; time paused doesn't count.
    pub(super) async fn report_watchtime(&self, id: &str, generation: u64, w: ytm::Watchtime) {
        // Reported as the sign-in and channel that started it, or not at all.
        let epoch = self.api.epoch();
        let status = &self.audio.status;
        let started = std::time::Instant::now();
        let mut flush = w.flush_at.iter().copied();
        let mut due = flush.next().unwrap_or(w.flush_every);
        // The stretch not yet reported, and where the song was at the last check.
        let pos = || status.position().as_secs_f64();
        let (mut from, mut at) = (pos(), pos());
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let gone = status.wanted_gen.load(Ordering::Relaxed) != generation;
            if !gone {
                let now = pos();
                // A seek starts a new stretch.
                if now < at || now > at + 5.0 {
                    from = now;
                }
                at = now;
            }
            let elapsed = started.elapsed().as_secs();
            if !gone && elapsed < due {
                continue;
            }
            if self.api.epoch() != epoch {
                log::debug!("stopped reporting listening time of {id}: the account or channel changed");
                return;
            }
            if at > from || gone {
                if let Err(e) = ytm::report_watchtime(&self.api, &w, from, at, started.elapsed().as_secs_f64(), gone).await {
                    log::warn!("couldn't report listening time of {id}: {e:#}");
                }
                from = at;
            }
            if gone {
                log::debug!("reported listening time of {id}");
                return;
            }
            due = flush.next().unwrap_or(due + w.flush_every);
        }
    }

    /// Resolve a stream URL and start downloading it into a new buffer (just its start,
    /// for a prefetch, until playback opens it).
    /// A downloaded song opens from its file.
    /// The song version of the music video `listed`, when `song_of` asks for one: from
    /// this session's lookups, YouTube's own pair (Premium), or a sure signed-out search
    /// match. `None` when there's none, it isn't found within `wait`, or the music video
    /// is downloaded (that file plays, offline too). A failed lookup isn't remembered,
    /// so the next play tries again.
    pub(super) async fn song_version(&self, listed: &str, song_of: Option<&Track>, wait: std::time::Duration) -> Option<Track> {
        // A local song is never a music video: there's nothing to look up.
        if crate::local::is_local(listed) {
            return None;
        }
        let video = song_of.filter(|t| t.id == listed && t.music_video)?;
        if crate::downloads::path(listed).is_some() {
            return None;
        }
        // Its song version downloaded from Now playing: from the file, no lookup (offline too).
        let clean = self.clean.load(Ordering::Relaxed);
        if let Some(song) = crate::downloads::song_for(listed).filter(|s| !(clean && s.explicit)) {
            return Some(song);
        }
        let start = std::time::Instant::now();
        // Premium gets YouTube's own pair; a search needs the video's length to be sure.
        // The check counts toward the wait (the first one after launch asks YouTube): not
        // back in time, this lookup searches. It finishes anyway, for the next song.
        let premium = match self.api.account() {
            Some(session) => {
                let this = self.clone();
                let check = tokio::spawn(async move { this.is_premium(&session).await });
                tokio::time::timeout(wait, check).await.is_ok_and(|p| p.unwrap_or(false))
            }
            None => false,
        };
        if !premium && (video.duration.is_none() || video.artists.is_empty()) {
            return None;
        }
        let cell = {
            let mut songs = self.songs.lock().unwrap();
            let key = format!("{listed} {premium} {clean}");
            match songs.get(&key) {
                Some(cell) => cell.clone(),
                None => {
                    if songs.len() >= 1000 {
                        // Keeps the lookups still running.
                        songs.retain(|_, c| !c.initialized());
                    }
                    songs.entry(key).or_default().clone()
                }
            }
        };
        // Its own task: when the wait runs out the lookup still finishes, so the next play
        // of this video finds the song in the cell.
        let (this, video) = (self.clone(), video.clone());
        let lookup = tokio::spawn(async move {
            cell.get_or_try_init(|| async {
                let found = this.look_up_song(&video, premium, clean).await?;
                match &found {
                    Some(s) => log::info!("song version of {} \"{}\": {} \"{}\"", video.id, video.title, s.id, s.title),
                    None => log::info!("song version of {} \"{}\": none found", video.id, video.title),
                }
                anyhow::Ok(found)
            })
            .await
            .cloned()
        });
        match tokio::time::timeout(wait.saturating_sub(start.elapsed()), lookup).await {
            Ok(Ok(Ok(found))) => found,
            Ok(Ok(Err(e))) => {
                log::debug!("song version of {listed}: {e:#}");
                None
            }
            Ok(Err(e)) => {
                log::debug!("song version of {listed}: lookup stopped: {e}");
                None
            }
            Err(_) => {
                log::debug!("song version of {listed}: not found in {wait:?}, playing the music video");
                None
            }
        }
    }

    /// clean: only a song that isn't explicit.
    pub(super) async fn look_up_song(&self, video: &Track, premium: bool, clean: bool) -> anyhow::Result<Option<Track>> {
        if premium {
            match ytm::paired_song(&self.api, &video.id).await {
                // YouTube pairs every music video that has a song; trust it when it says none.
                Ok(found) if !(clean && found.as_ref().is_some_and(|s| s.explicit)) => return Ok(found),
                // Paired with its explicit version: a search may find the clean one.
                Ok(_) => {}
                Err(e) => log::debug!("song pair of {}: {e:#}; searching instead", video.id),
            }
        }
        ytm::searched_song(&self.api, video, clean).await
    }

    pub(super) async fn open_stream(&self, video_id: &str, prefetch: bool, track: Option<&Track>) -> anyhow::Result<Opened> {
        let (found, deferred) = self.find_stream(video_id, track, prefetch).await?;
        Ok((self.start_stream(video_id, found, prefetch), deferred))
    }

    /// The saved download, a file of this computer's, or a stream URL to download from.
    /// `prefetch`: only somewhere to start is needed, so an addon rendition that has to
    /// be fetched and decoded whole is left for the play.
    pub(super) async fn find_stream(&self, video_id: &str, track: Option<&Track>, prefetch: bool) -> anyhow::Result<(Found, DeferredAddons)> {
        let id = video_id.to_owned();
        if let Some(shared) = tokio::task::spawn_blocking(move || crate::downloads::open(&id).or_else(|| crate::local::open(&id))).await? {
            return Ok((Found::Saved(shared), None));
        }
        // With "play YouTube first" on, the addons are left to the background upgrade
        // instead of the play path.
        let allow_hires = !self.disable_direct.load(Ordering::Relaxed);
        let mut deferred = None;
        let (source, s) = self.resolve(video_id, false, track, allow_hires, prefetch, &mut deferred).await?;
        Ok((Found::Url(source, s), deferred))
    }

    pub(super) async fn startup_addon(&self, video_id: &str, deferred: &(Vec<Arc<hires::Client>>, Track)) -> Option<Found> {
        if self.disable_direct.load(Ordering::Relaxed) || !self.source_on(MusicSource::Addons) || self.reverted.lock().unwrap().contains(video_id) {
            return None;
        }
        let (sources, track) = deferred;
        self.from_hires(sources, track, hires::Lookup::Startup).await.map(|s| Found::Url(Source::HiRes, s))
    }

    pub(super) fn start_stream(&self, video_id: &str, found: Found, prefetch: bool) -> Arc<Shared> {
        let (source, s) = match found {
            Found::Saved(shared) => return shared,
            Found::Url(source, s) => (source, s),
        };
        // Atmos arrives already decoded: a complete buffer, no download to run.
        if let Some(data) = s.data {
            return Shared::from_bytes_with_format(data, s.duration_ms, s.loudness_db, s.format, s.info);
        }
        match (&s.starts, &s.media) {
            (Some(starts), _) => log::info!("stream {video_id}: {} HLS segments from {source:?}", starts.len()),
            (None, _) => log::info!("stream {video_id}: {} bytes {} from {source:?}", s.size, s.kind()),
        }
        let shared = s.buffer(prefetch);
        if source == Source::YtDlpAfterBotCheck {
            shared.mark_after_bot_check();
        }
        let refresh = Some(self.refresher(source, video_id, &s));
        let (this, buffer) = (self.clone(), shared.clone());
        self.rt.spawn(async move {
            stream::download(this.http(), s.media, s.user_agent, buffer.clone(), refresh, s.ranging).await;
            // Fresh visionOS file URLs refused too: YouTube wants a PO token for them
            // here, past the first MiB. Its HLS segments play without one; the song
            // reopens where it stopped, and the rest of the session goes that way.
            if source == Source::VisionOs && buffer.refused() && !this.visionos_hls.swap(true, Ordering::Relaxed) {
                log::warn!("visionOS file streams are refused here past 1 MiB; playing HLS from now on");
            }
        });
        shared
    }

    /// Resolves a fresh URL from the same source and format, for a download that got a 403.
    pub(super) fn refresher(&self, source: Source, video_id: &str, stream: &ResolvedStream) -> stream::Refresh {
        let (this, id) = (self.clone(), video_id.to_owned());
        let (format, size, selection) = (stream.format.clone(), stream.size, stream.selection.clone());
        let starts = stream.starts.as_deref().map(Arc::<[f64]>::from);
        let once = matches!(&selection, Some(RefreshSelection::Addon(_)));
        stream::Refresh { once, callback: Arc::new(move || {
            let (this, id, format, selection, starts) = (this.clone(), id.clone(), format.clone(), selection.clone(), starts.clone());
            Box::pin(async move {
                let (media, refreshed_format, refreshed_size) = match selection {
                    Some(RefreshSelection::Provider(provider)) => {
                        let (url, format, size) = provider.refresh(&this.http(), &this.monochrome).await?;
                        (stream::Media::File(url), format, size)
                    }
                    Some(RefreshSelection::Addon(addon)) => {
                        let s = tokio::time::timeout(HIRES_WAIT, addon.refresh(&this.http())).await
                            .map_err(|_| anyhow::anyhow!("addon playback refresh timed out"))??;
                        (stream::Media::File(s.url), s.format, s.size)
                    }
                    None => {
                        let s = this.resolve_from(source, &id, format.clone()).await?;
                        anyhow::ensure!(same_segments(source, starts.as_deref(), s.starts.as_deref()), "the stream changed segment boundaries");
                        (s.media, s.format, s.size)
                    }
                };
                // The buffer is laid out for the format it started with.
                anyhow::ensure!(refreshed_format == format, "the stream changed format");
                // A podcast host may put other ads in, which makes another file.
                anyhow::ensure!(refreshed_size == size, "the stream changed size");
                Ok(media)
            })
        }) }
    }

    /// Download a song into the downloads folder, at the best quality the account gets.
    /// `behind_player`: each part waits while the playing song still needs some of its own.
    /// Returns the file, and whether this saved it (false: it was there already).
    pub(super) async fn download(&self, t: &Track, for_video: Option<String>, behind_player: bool) -> anyhow::Result<(PathBuf, bool)> {
        // One save of a song at a time: one on its way already, this waits and takes its file.
        let _saving = loop {
            if self.batch.lock().unwrap().saving.insert(t.id.clone()) {
                break Saving(self.batch.clone(), t.id.clone());
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        };
        if let Some(path) = reuse_download(&t.id, for_video.clone()).await {
            return Ok((path, false));
        }
        let (source, s) = self.resolve(&t.id, true, Some(t), false, false, &mut None).await?;
        log::info!("download {}: {} bytes from {source:?}", t.id, s.size);
        // Downloads stay on the file stream: they're saved as the .m4a it is.
        anyhow::ensure!(s.starts.is_none(), "downloads need the file stream");
        // Saved as a tagged .m4a, which a feed's MP3 isn't.
        anyhow::ensure!(!matches!(s.media, stream::Media::Feed(_)), "episodes of podcasts added by RSS can't be downloaded");
        let shared = s.buffer(false);
        let ahead: Option<stream::Ahead> = behind_player.then(|| {
            let current = self.current.clone();
            Arc::new(move || current.lock().unwrap().as_ref().map(|(_, s)| s.clone())) as stream::Ahead
        });
        let refresh = Some(self.refresher(source, &t.id, &s));
        stream::download_behind(self.http(), s.media, s.user_agent, shared.clone(), refresh, s.ranging, ahead).await;
        if let Some(e) = shared.error() {
            anyhow::bail!("{e}");
        }
        let audio = shared.bytes().ok_or_else(|| anyhow::anyhow!("the download stopped early"))?;
        let cover = match model::pick(&t.thumbs, 120).map(|u| sized(u, 1200)) {
            Some(url) => async { self.http().get(url).send().await?.error_for_status()?.bytes().await }.await.ok().map(|b| b.to_vec()),
            None => None,
        };
        let (t, duration_ms, loudness) = (t.clone(), shared.duration_ms, shared.loudness_db);
        let path = tokio::task::spawn_blocking(move || crate::downloads::save(&t, &audio, duration_ms, loudness, cover, for_video)).await??;
        Ok((path, true))
    }

    /// Queue the songs of an album, playlist or selection that aren't downloaded yet (see
    /// `Req::DownloadMany`) and start downloading them. Every run as it stands goes to the
    /// UI from here, in order with the workers' updates; a large one is asked about first.
    pub(super) async fn queue_downloads(&self, target: Option<Target>, title: String, tracks: Option<Vec<Track>>, confirmed: bool, me: bool) -> anyhow::Result<Option<Resp>> {
        let (title, tracks) = match (tracks, &target) {
            (Some(tracks), _) => (title, tracks),
            (None, Some(Target::Album(id))) => ytm::album(&self.api, id).await.map(|c| (c.title, c.tracks))?,
            (None, Some(Target::Playlist(id))) => ytm::playlist(&self.api, id, me, None).await.map(|c| (c.title, c.tracks))?,
            (None, _) => anyhow::bail!("nothing to download"),
        };
        // An empty playlist (from its card, which can't tell): nothing to run.
        if tracks.is_empty() {
            let _ = self.tx.send(Resp::Error(format!("\u{201c}{title}\u{201d} has no songs to download")));
            return Ok(None);
        }
        let key = match &target {
            Some(Target::Album(id) | Target::Playlist(id)) => Some(id.clone()),
            _ => None,
        };
        // Each song once. Looking for their files is disk work.
        let (listed, todo) = tokio::task::spawn_blocking(move || {
            let mut seen = std::collections::HashSet::new();
            let listed: Vec<Track> = tracks.into_iter().filter(|t| seen.insert(t.id.clone())).collect();
            let todo: Vec<Track> = listed.iter().filter(|t| !is_downloaded(t)).cloned().collect();
            (listed, todo)
        })
        .await?;
        if !confirmed {
            // Those on their way for this run already aren't asked about again.
            let new = {
                let q = self.batch.lock().unwrap();
                todo.iter().filter(|t| key.as_ref().is_none_or(|k| !q.wanted.get(&t.id).is_some_and(|ks| ks.contains(k)))).count()
            };
            if new > LARGE_DOWNLOAD {
                return Ok(Some(Resp::ConfirmDownload { target, title, count: new, tracks: listed }));
            }
        }
        let skipped = listed.len() - todo.len();
        let mut q = self.batch.lock().unwrap();
        let (key, queued) = q.add(key, title, listed.len(), todo);
        log::info!("download {key}: {queued} songs queued, {skipped} downloaded already");
        for _ in 0..q.more_workers() {
            let this = self.clone();
            tokio::spawn(async move { this.download_worker().await });
        }
        let _ = self.tx.send(q.snapshot());
        drop(q);
        self.wake();
        Ok(None)
    }

    /// Download queued songs, one after another, until none are left.
    pub(super) async fn download_worker(&self) {
        loop {
            let next = self.batch.lock().unwrap().next();
            let Some(t) = next else { return };
            // On a task of its own, so a panic in it fails this song, not the whole queue.
            let (this, song) = (self.clone(), t.clone());
            let result = tokio::spawn(async move { this.download_listed(&song).await }).await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            if let Err(e) = &result {
                log::warn!("download {}: {e:#}", t.id);
            }
            {
                let mut q = self.batch.lock().unwrap();
                q.finish(&t, &result);
                let _ = self.tx.send(q.snapshot());
            }
            self.wake();
        }
    }

    /// One song of a run, behind the playing song, unless it's downloaded by now. A music
    /// video saves its song version (with none found it isn't downloaded). True once saved.
    pub(super) async fn download_listed(&self, t: &Track) -> anyhow::Result<bool> {
        let (song, for_video) = match t.music_video {
            true => (self.song_version(&t.id, Some(t), PREFETCH_SONG_WAIT).await.ok_or_else(|| anyhow::anyhow!("no song version of this music video"))?, Some(t.id.clone())),
            false => (t.clone(), None),
        };
        // Its song is downloaded already: the video plays that file too.
        if reuse_download(&song.id, for_video.clone()).await.is_some() {
            return Ok(false);
        }
        if !self.download(&song, for_video, true).await?.1 {
            // Saved meanwhile by another download, lyrics and all.
            return Ok(false);
        }
        // Its lyrics too, for offline: before the next song, so a long run doesn't pile them up.
        let found = self.lyrics_for(&song).await.sources.len();
        log::info!("download {}: lyrics from {found} source(s) kept", song.id);
        Ok(true)
    }

    /// Stop downloading the run `key`: its waiting songs are dropped (unless another run
    /// wants them too), and the ones downloading now finish.
    pub fn cancel_downloads(&self, key: &str) {
        {
            let mut q = self.batch.lock().unwrap();
            if !q.cancel(key) {
                return;
            }
            let _ = self.tx.send(q.snapshot());
        }
        log::info!("download {key}: cancelled");
        self.wake();
    }

    /// Find a stream URL, trying the sources in the order Settings › Music sources
    /// lists them: the first one that has the song plays its copy, and when none does
    /// (or the song was sent back to YouTube audio), YouTube plays. `best` (downloads)
    /// takes the high quality stream whatever the setting, and waits for the solver it
    /// needs, and downloads always come from YouTube. Playback takes Opus where there
    /// is one (Premium's 774 at ~256 kbps, else 251); downloads stay AAC, which saves
    /// as a tagged .m4a.
    /// `allow_hires`: the sources before YouTube are tried (playback only).
    pub(super) async fn resolve(&self, video_id: &str, best: bool, track: Option<&Track>, allow_hires: bool, prefetch: bool, deferred_addons: &mut DeferredAddons) -> anyhow::Result<(Source, ResolvedStream)> {
        let youtube = best || self.source_on(MusicSource::Youtube);
        let reverted = self.reverted.lock().unwrap().contains(video_id);
        if allow_hires
            && !reverted
            && let Some(track) = track
        {
            // Snapshotted first: the read guard must not live across the awaits below.
            let sources = self.sources.read().unwrap().clone();
            let has_fallback = youtube || sources.iter().any(|&(kind, on)| on && !matches!(kind, MusicSource::Addons | MusicSource::Youtube));
            let lookup = if prefetch { hires::Lookup::Prefetch } else if has_fallback { hires::Lookup::Playback } else { hires::Lookup::Startup };
            for (kind, on) in sources {
                if !on || kind == MusicSource::Youtube {
                    continue;
                }
                let started = std::time::Instant::now();
                let found = match kind {
                    MusicSource::Addons => {
                        let sources = self.hires.read().unwrap().clone();
                        if sources.is_empty() {
                            continue;
                        }
                        let found = self.from_hires(&sources, track, lookup).await.map(|s| (Source::HiRes, s));
                        if found.is_none() && matches!(lookup, hires::Lookup::Playback | hires::Lookup::Prefetch) {
                            *deferred_addons = Some((sources, track.clone()));
                        }
                        found
                    }
                    MusicSource::MonoServers => tokio::time::timeout(HIRES_WAIT, self.from_mono(providers::Which::Added, track)).await.ok().flatten().map(|s| (Source::Provider, s)),
                    MusicSource::Monochrome => tokio::time::timeout(HIRES_WAIT, self.from_mono(providers::Which::Builtin, track)).await.ok().flatten().map(|s| (Source::Provider, s)),
                    MusicSource::JioSaavn => tokio::time::timeout(HIRES_WAIT, self.from_jiosaavn(track)).await.ok().flatten().map(|s| (Source::Provider, s)),
                    MusicSource::Youtube => continue,
                };
                if let Some((source, s)) = found {
                    match s.info.as_ref() {
                        Some(info) => log::info!("{video_id}: {} audio from {}", info.badge(), info.source),
                        None => log::info!("{video_id}: played from {} ({:.1}s)", kind.label(), started.elapsed().as_secs_f32()),
                    }
                    return Ok((source, s));
                }
                log::info!("{video_id}: {} had nothing ({:.1}s)", kind.label(), started.elapsed().as_secs_f32());
            }
        }
        // Downloads always come from YouTube. For playback, try it if enabled
        // before going back to any addons whose manifest renditions were deferred.
        let result = if youtube {
            self.resolve_youtube(video_id, best).await
        } else {
            Err(anyhow::anyhow!("YouTube Music is switched off in Settings \u{203a} Music sources, and no source before it has the song"))
        };
        if result.is_err()
            && !prefetch
            && let Some((sources, track)) = deferred_addons.take()
            && let Some(stream) = self.from_hires(&sources, &track, hires::Lookup::Startup).await
        {
            return Ok((Source::HiRes, stream));
        }
        result
    }

    pub(super) async fn resolve_youtube(&self, video_id: &str, best: bool) -> anyhow::Result<(Source, ResolvedStream)> {
        let hq = best || self.hq.load(Ordering::Relaxed);
        if best
            && !self.jsc.ready()
            && let Some(session) = self.api.account()
            && self.is_premium(&session).await
            && let Err(e) = self.jsc.warm(&self.http()).await
        {
            log::warn!("solver warm-up failed: {e:#}");
        }
        // High quality needs the signed-in player's solver. Until it's prepared (a new
        // install, a new player version: ~5 s or more), play standard quality at once.
        // Without Premium it's never prepared, and standard quality is all there is.
        let solver_ready = self.jsc.ready();
        // The signed-in web player's own refusal, when it already answered for this song:
        // it isn't asked again below.
        let mut web_refused = false;
        if hq && !solver_ready && self.api.account().is_some() && !self.known_not_premium() {
            log::info!("{video_id}: solver not ready yet, standard quality for now");
            self.warm_signed_in();
        }
        if hq
            && solver_ready
            && let Some(session) = self.api.account()
            && self.is_premium(&session).await
        {
            // Premium plays Opus (774, ~256 kbps) where there is one; downloads stay AAC,
            // which saves as a tagged .m4a.
            match self.resolve_from(Source::WebMusic, video_id, if best { stream::Format::Aac } else { stream::Format::Opus }).await {
                Ok(s) => return Ok((Source::WebMusic, s)),
                // Not fatal: the usual 128 kbps stream still plays. The player's own
                // refusal means it isn't asked again below (web_refused).
                Err(e) => {
                    web_refused = e.downcast_ref::<innertube::Refused>().is_some();
                    log::warn!("high quality stream failed for {video_id} ({e:#}); using standard quality");
                }
            }
        }
        let opus = if best { stream::Format::Aac } else { stream::Format::Opus };
        // Downloads stay on the file stream: they're saved as the .m4a it is.
        if !best && self.visionos_hls.load(Ordering::Relaxed) {
            match self.resolve_from(Source::VisionOsHls, video_id, stream::Format::Aac).await {
                Ok(s) => return Ok((Source::VisionOsHls, s)),
                // The signed-in paths below take it.
                Err(e) if needs_account(&e) => {}
                Err(e) => log::warn!("HLS stream failed for {video_id} ({e:#}); trying the file stream"),
            }
        }
        match self.resolve_from(Source::VisionOs, video_id, opus).await {
            Ok(s) => Ok((Source::VisionOs, s)),
            // Age-restricted or Premium-only songs need the signed-in players; any other
            // failure gets the same cascade, so one player's answer failing doesn't skip
            // a song another can still serve. (The addons were asked before this: their
            // miss fell through to here.)
            Err(e) => {
                let restricted = needs_account(&e);
                if restricted {
                    log::info!("{video_id} needs a signed-in player ({e:#})");
                } else {
                    log::info!("{video_id}: the public player failed ({e:#}); trying the signed-in players");
                }
                let Some(session) = self.api.account() else {
                    // Nothing signed in to fall back on: the public player's answer stands.
                    return Err(if restricted { anyhow::anyhow!("sign in to play this song") } else { e });
                };
                if self.is_premium(&session).await && !web_refused {
                    match self.resolve_from(Source::WebMusic, video_id, if best { stream::Format::Aac } else { stream::Format::Opus }).await {
                        Ok(s) => return Ok((Source::WebMusic, s)),
                        Err(e) => log::warn!("web music player failed ({e:#}); using yt-dlp"),
                    }
                }
                // An episode of a podcast added by RSS: YouTube doesn't have its audio,
                // and visionOS answers as for a video that's gone. The web player has
                // its file, signed in, Premium or not.
                if let Some(s) = self.rss_episode(&session, video_id).await? {
                    return Ok((Source::Feed, s));
                }
                // The bot check the backup stream is for: Safari's HLS plays it through.
                let blocked = bot_check(&e);
                if !best && self.backup_stream.load(Ordering::Relaxed) && blocked {
                    match self.resolve_from(Source::SafariHls, video_id, stream::Format::Aac).await {
                        Ok(s) => return Ok((Source::SafariHls, s)),
                        Err(e) => log::warn!("Safari HLS failed for {video_id} ({e:#}); trying the file stream"),
                    }
                }
                let source = if blocked { Source::YtDlpAfterBotCheck } else { Source::YtDlp };
                Ok((source, self.resolve_from(source, video_id, stream::Format::Aac).await?))
            }
        }
    }

    /// The feed's file when `video_id` is an episode of a podcast added by RSS, `None`
    /// for anything else. The web player's refusal is only logged: the caller has its own
    /// error to give.
    pub(super) async fn rss_episode(&self, session: &webmusic::Session, video_id: &str) -> anyhow::Result<Option<ResolvedStream>> {
        match session.feed(&self.http(), &self.jsc, video_id).await {
            Ok(Some(feed)) => self.feed_stream(feed).await.map(Some),
            Ok(None) => Ok(None),
            Err(e) => {
                log::info!("{video_id}: web player: {e:#}");
                Ok(None)
            }
        }
    }

    /// `format`: the container the caller needs (the visionOS player picks Opus or AAC
    /// from it; Premium's web player takes Opus to mean its 774, ~256 kbps, where there
    /// is one). The hi-res source re-resolves by searching for `track` again.
    pub(super) async fn resolve_from(&self, source: Source, video_id: &str, format: stream::Format) -> anyhow::Result<ResolvedStream> {
        let plain = |s: innertube::Stream, ua: &str| ResolvedStream {
            media: stream::Media::File(s.url),
            starts: None,
            size: s.size,
            duration_ms: s.duration_ms,
            user_agent: ua.to_owned(),
            loudness_db: s.loudness_db,
            format: stream::Format::from_opus(s.opus),
            info: None,
            ranging: stream::Ranging::Query,
            data: None,
            selection: None,
        };
        Ok(match source {
            Source::VisionOs => {
                let s = self.visionos_stream(video_id, format == stream::Format::Opus).await?;
                let ua = s.user_agent.clone();
                ResolvedStream {
                    media: stream::Media::File(s.url),
                    starts: None,
                    size: s.size,
                    duration_ms: s.duration_ms,
                    user_agent: ua,
                    loudness_db: s.loudness_db,
                    format: stream::Format::from_opus(s.opus),
                    info: None,
                    ranging: stream::Ranging::Query,
                    data: None,
                    selection: None,
                }
            }
            Source::VisionOsHls => {
                let s = self.visionos_hls(video_id).await?;
                let (starts, urls) = s.segments.into_iter().unzip();
                ResolvedStream { media: stream::Media::Segments(urls), starts: Some(starts), size: 0, duration_ms: s.duration_ms, user_agent: innertube::UA.to_owned(), loudness_db: s.loudness_db, format: stream::Format::Aac, info: None, ranging: stream::Ranging::Query, data: None, selection: None }
            }
            Source::WebMusic => {
                let session = self.api.account().ok_or_else(|| anyhow::anyhow!("signed out"))?;
                match session.audio_stream(&self.http(), &self.jsc, video_id, format == stream::Format::Opus).await? {
                    webmusic::Audio::YouTube(s) => plain(s, webmusic::UA),
                    webmusic::Audio::Feed(feed) => self.feed_stream(feed).await?,
                }
            }
            Source::Feed => {
                let session = self.api.account().ok_or_else(|| anyhow::anyhow!("signed out"))?;
                let feed = session.feed(&self.http(), &self.jsc, video_id).await?.ok_or_else(|| anyhow::anyhow!("not an RSS podcast episode"))?;
                self.feed_stream(feed).await?
            }
            Source::YtDlp | Source::YtDlpAfterBotCheck | Source::SafariHls => {
                let session = self.api.account().ok_or_else(|| anyhow::anyhow!("sign in to play this song"))?;
                let format = if source == Source::SafariHls { ytdlp::Format::SafariHls } else { ytdlp::Format::File };
                let s = ytdlp::resolve(&self.http(), &self.data_dir, &session.cookie, video_id, format).await?;
                // Cookies Google replaced while yt-dlp used the session.
                self.api.keep(&session, s.replaced.iter().map(String::as_str));
                if format == ytdlp::Format::SafariHls {
                    let (segments, duration_ms) = crate::hls::safari_playlist(&self.http(), &s.url, &s.user_agent).await?;
                    let (starts, urls) = segments.into_iter().unzip();
                    ResolvedStream { media: stream::Media::TransportStream(urls), starts: Some(starts), size: 0, duration_ms, user_agent: s.user_agent, loudness_db: None, format: stream::Format::Aac, info: None, ranging: stream::Ranging::Query, data: None, selection: None }
                } else {
                    // yt-dlp's JSON doesn't carry YouTube's loudness figure.
                    ResolvedStream { media: stream::Media::File(s.url), starts: None, size: s.size, duration_ms: s.duration_ms, user_agent: s.user_agent, loudness_db: None, format: stream::Format::Aac, info: None, ranging: stream::Ranging::Query, data: None, selection: None }
                }
            }
            Source::HiRes | Source::Provider => anyhow::bail!("no source selection to refresh"),
        })
    }

    /// An RSS podcast episode's file, fetched from where its redirects (trackers, mostly)
    /// end, so they aren't followed again for every range.
    pub(super) async fn feed_stream(&self, feed: webmusic::Feed) -> anyhow::Result<ResolvedStream> {
        let (url, size) = stream::probe_feed(&self.http(), &feed.url, webmusic::UA).await?;
        log::info!("podcast feed file on {}", reqwest::Url::parse(&url).ok().as_ref().and_then(reqwest::Url::host_str).unwrap_or("?"));
        Ok(ResolvedStream {
            media: stream::Media::Feed(url),
            starts: None,
            size,
            duration_ms: feed.duration_ms,
            user_agent: webmusic::UA.to_owned(),
            loudness_db: None,
            format: stream::Format::File { hint: "mp3", mime: None },
            info: None,
            ranging: stream::Ranging::Header,
            data: None,
            selection: None,
        })
    }

    /// The listener's addons, searched together. Atmos leads when the preference is on,
    /// then hi-res/lossless; `None` when none of them has a copy (a miss, not a fault).
    pub(super) async fn from_hires(&self, sources: &[Arc<hires::Client>], track: &Track, lookup: hires::Lookup) -> Option<ResolvedStream> {
        let enabled;
        let sources = if matches!(lookup, hires::Lookup::Startup) {
            if !self.source_on(MusicSource::Addons) || self.disable_direct.load(Ordering::Relaxed) {
                return None;
            }
            // Settings recreate clients when links change. Match the full link,
            // and use only clients from the current configuration.
            enabled = self.hires.read().unwrap().iter()
                .filter(|current| sources.iter().any(|captured| current.same_link(captured)))
                .cloned().collect::<Vec<_>>();
            enabled.as_slice()
        } else {
            sources
        };
        let atmos = self.atmos.load(Ordering::Relaxed);
        let http = self.http();
        let budget = if matches!(lookup, hires::Lookup::Upgrade { .. }) { UPGRADE_ADDON_WAIT } else { HIRES_WAIT };
        let found = hires::find(&http, sources, track, atmos, tokio::time::Instant::now() + budget, lookup).await;
        let Some(found) = found else {
            log::info!("hi-res: no copy of \"{}\" on {} source(s)", track.title, sources.len());
            return None;
        };
        Some(ResolvedStream {
            media: stream::Media::File(found.url),
            starts: None,
            size: found.size,
            duration_ms: found.duration_ms,
            user_agent: hires::agent().to_owned(),
            loudness_db: None,
            format: found.format,
            info: Some(found.info),
            ranging: stream::Ranging::Header,
            data: found.data,
            selection: Some(RefreshSelection::Addon(found.selection)),
        })
    }

    /// Monochrome's copy of `track` from the servers `which` names: the ones the
    /// listener added, or its own track streamer. `None`: it has none — a miss rather
    /// than a fault.
    pub(super) async fn from_mono(&self, which: providers::Which, track: &Track) -> Option<ResolvedStream> {
        let http = self.http();
        self.monochrome.find_on(&http, which, &providers::Query::of(track)).await.ok().flatten().map(provider_stream)
    }

    /// JioSaavn's copy of `track`, `None` when it has none (a miss, not a fault).
    pub(super) async fn from_jiosaavn(&self, track: &Track) -> Option<ResolvedStream> {
        let http = self.http();
        self.jiosaavn.find(&http, &providers::Query::of(track)).await.ok().flatten().map(provider_stream)
    }

    /// A song's music video: YouTube's own pair (Premium), or a sure signed-out search
    /// match, which doesn't know how the two line up.
    pub(super) async fn music_video(&self, song: &Track) -> anyhow::Result<Option<ytm::MusicVideo>> {
        let premium = match self.api.account() {
            Some(session) => self.is_premium(&session).await,
            None => false,
        };
        if premium {
            match ytm::paired_video(&self.api, &song.id).await {
                // YouTube pairs every song that has a music video; trust it when it says none.
                Ok(found) => return Ok(found),
                Err(e) => log::debug!("video pair of {}: {e:#}; searching instead", song.id),
            }
        }
        let found = ytm::searched_video(&self.api, song).await?;
        match &found {
            Some(v) => log::info!("music video of {} \"{}\": {} \"{}\"", song.id, song.title, v.id, v.title),
            None => log::info!("music video of {} \"{}\": none found", song.id, song.title),
        }
        Ok(found.map(|video| ytm::MusicVideo { video, offset_ms: 0 }))
    }

    /// Get the signed-in playback path ready in the background, so the first Premium-only
    /// or age-restricted song doesn't wait for the Premium check or the solver setup that
    /// each new YouTube player version needs (~5 s, every few days).
    pub fn warm_signed_in(&self) {
        let this = self.clone();
        self.rt.spawn(async move {
            let Some(session) = this.api.account() else { return };
            if this.is_premium(&session).await
                && let Err(e) = this.jsc.warm(&this.http()).await
            {
                log::warn!("solver warm-up failed: {e:#}");
            }
        });
    }

    /// The Premium check has answered, and the account doesn't have it. Doesn't ask or
    /// wait: while a check is running, it's not known yet.
    pub(super) fn known_not_premium(&self) -> bool {
        self.premium.try_lock().is_ok_and(|p| matches!(*p, Ok(false)))
    }

    /// Premium accounts can stream signed-in web player URLs without a PO token.
    pub(super) async fn is_premium(&self, session: &webmusic::Session) -> bool {
        const PREMIUM_RETRY: std::time::Duration = std::time::Duration::from_secs(300);
        let mut premium = self.premium.lock().await;
        match *premium {
            Ok(p) => return p,
            Err(Some(at)) if at.elapsed() < PREMIUM_RETRY => return false,
            Err(_) => {}
        }
        match session.is_premium(&self.http()).await {
            Ok(p) => {
                log::info!("account has Premium: {p}");
                *premium = Ok(p);
                p
            }
            Err(e) => {
                log::warn!("Premium check failed: {e:#}");
                *premium = Err(Some(std::time::Instant::now()));
                false
            }
        }
    }

    pub(super) async fn visionos_hls(&self, video_id: &str) -> anyhow::Result<innertube::HlsStream> {
        let vd = self.api.visitor_data(false).await?;
        match innertube::hls_audio(&self.http(), video_id, &vd).await {
            Ok(s) => Ok(s),
            Err(e) if needs_account(&e) => Err(e),
            Err(e) => {
                log::info!("visionOS player (HLS): {e:#}; retrying with new visitor data");
                let vd = self.api.visitor_data(true).await?;
                innertube::hls_audio(&self.http(), video_id, &vd).await
            }
        }
    }

    pub(super) async fn visionos_stream(&self, video_id: &str, opus: bool) -> anyhow::Result<innertube::Stream> {
        let vd = self.api.visitor_data(false).await?;
        match innertube::audio_stream(&self.http(), video_id, &vd, opus).await {
            Ok(s) => Ok(s),
            Err(e) if needs_account(&e) => Err(e),
            Err(e) => {
                // A stale/flagged visitor ID is the usual cause; retry once with a fresh one.
                log::info!("visionOS player: {e:#}; retrying with new visitor data");
                let vd = self.api.visitor_data(true).await?;
                innertube::audio_stream(&self.http(), video_id, &vd, opus).await
            }
        }
    }

    /// Webview profile used by the sign-in window.
    pub fn login_profile(&self) -> PathBuf {
        self.data_dir.join("webview")
    }

    /// Report an error from outside the request flow (e.g. the sign-in window).
    pub fn report_error(&self, msg: String) {
        let _ = self.tx.send(Resp::Error(msg));
        self.wake();
    }

    pub fn data_dir(&self) -> &std::path::Path {
        &self.data_dir
    }

    pub fn set_high_quality(&self, on: bool) {
        self.hq.store(on, Ordering::Relaxed);
    }

    /// The backup stream on or off. Off: a prefetch already opened with it is dropped,
    /// so it doesn't hand a song a stream the setting now refuses.
    pub fn set_backup_stream(&self, on: bool) {
        let mut prefetched = self.prefetched.lock().unwrap();
        if self.backup_stream.swap(on, Ordering::Relaxed) != on {
            self.backup_stream_revision.fetch_add(1, Ordering::Relaxed);
            if let Some((_, (stream, _))) = prefetched.take() {
                stream.cancel();
            }
            drop(prefetched);
            self.audio.status.staged_gen.store(0, Ordering::Release);
            self.audio.send(AudioCmd::ClearNext);
            // The revision prevents reuse; keep the record for a racing promotion.
        }
    }

    /// Explicit songs hidden, and whether YouTube's Restricted Mode is asked for as well.
    pub fn set_hide_explicit(&self, on: bool, restricted: bool) {
        self.clean.store(on, Ordering::Relaxed);
        self.api.set_restricted(on && restricted);
    }

    /// Prefer a Dolby Atmos rendition from the hi-res sources when they offer one.
    pub fn set_prefer_atmos(&self, on: bool) {
        self.atmos.store(on, Ordering::Relaxed);
    }

    /// Send a song back to YouTube audio: later plays of it skip the hi-res sources.
    pub fn revert_quality(&self, video_id: &str) {
        let mut reverted = self.reverted.lock().unwrap();
        // One id per user action; a session that long has forgotten songs worth
        // re-asking the sources about anyway.
        if reverted.len() >= 512 {
            reverted.clear();
        }
        reverted.insert(video_id.to_owned());
    }

    /// Allow hi-res sources again for a song that was sent back to YouTube audio.
    pub fn upgrade_quality(&self, video_id: &str) {
        self.reverted.lock().unwrap().remove(video_id);
    }

    /// Play YouTube immediately and upgrade to hi-res in the background: the play path
    /// leaves the addons alone, and a copy that answers takes over in place.
    pub fn set_disable_direct_stream(&self, on: bool) {
        self.disable_direct.store(on, Ordering::Relaxed);
    }

    /// After playback starts, opportunistically look for a finer copy from the
    /// configured music sources (addons, Monochrome servers the listener added,
    /// Monochrome's built-in streamer, or JioSaavn) and upgrade the playing stream in
    /// place — whether playback started on YouTube or on a provider's own copy. Every
    /// source is asked at once and every answer is waited for, so a copy that answers
    /// late (a cold addon resolve) still counts; the swap happens only when the best
    /// answer sits strictly above the tier already playing, so a same-rung answer never
    /// restarts the download for nothing.
    pub(super) async fn try_upgrade_hires(&self, video_id: String, generation: u64, track: Track, fresh: bool) {
        if self.audio.status.wanted_gen.load(Ordering::Relaxed) != generation {
            return;
        }
        if self.reverted.lock().unwrap().contains(&video_id) {
            return;
        }
        // Snapshot the configured sources together: the upgrade can come from any of
        // them. YouTube is the fallback the user is already playing, so it's skipped.
        let sources = self.sources.read().unwrap().clone();
        let has_upgrade_path = sources.iter().any(|(kind, on)| *on && *kind != MusicSource::Youtube);
        if !has_upgrade_path {
            return;
        }

        // YouTube has no Info (rung 0); Atmos (rung 3) has no possible upgrade.
        let playing_rung = self.current.lock().unwrap().as_ref().and_then(|(_, s)| s.info.as_ref()).map(hires::Info::rung).unwrap_or(0);
        if playing_rung == 3 {
            return;
        }

        let _ = self.tx.send(Resp::UpgradingQuality { generation, active: true });
        self.wake();
        struct UpgradeGuard<'a> {
            backend: &'a Backend,
            generation: u64,
        }
        impl<'a> Drop for UpgradeGuard<'a> {
            fn drop(&mut self) {
                let _ = self.backend.tx.send(Resp::UpgradingQuality { generation: self.generation, active: false });
                self.backend.wake();
            }
        }
        let _guard = UpgradeGuard { backend: self, generation };

        let started = std::time::Instant::now();
        // Every source is asked at once, the way `resolve` races them, and each keeps
        // its own wait (the addons' `UPGRADE_ADDON_WAIT`, the providers'
        // `UPGRADE_WAIT`): a slow addon must not keep a faster provider from
        // answering, and the song keeps playing from what's already running while
        // this waits. The first answer isn't taken as final — a slower source can hold
        // a finer copy (a hi-res addon resolving cold while a provider's MP3 answered
        // in a moment), so every answer is collected and the best rung wins.
        let mut asks = tokio::task::JoinSet::new();
        for (kind, on) in sources {
            if !on || kind == MusicSource::Youtube {
                continue;
            }
            let (this, track) = (self.clone(), track.clone());
            asks.spawn(async move {
                let found = match kind {
                    MusicSource::Addons => {
                        let clients = this.hires.read().unwrap().clone();
                        if clients.is_empty() {
                            return None;
                        }
                        this.from_hires(&clients, &track, hires::Lookup::Upgrade { fresh }).await.map(|s| (Source::HiRes, s))
                    }
                    MusicSource::MonoServers => tokio::time::timeout(UPGRADE_WAIT, this.from_mono(providers::Which::Added, &track)).await.ok().flatten().map(|s| (Source::Provider, s)),
                    MusicSource::Monochrome => tokio::time::timeout(UPGRADE_WAIT, this.from_mono(providers::Which::Builtin, &track)).await.ok().flatten().map(|s| (Source::Provider, s)),
                    MusicSource::JioSaavn => tokio::time::timeout(UPGRADE_WAIT, this.from_jiosaavn(&track)).await.ok().flatten().map(|s| (Source::Provider, s)),
                    MusicSource::Youtube => return None,
                };
                found.map(|s| (kind, s))
            });
        }
        let mut best: Option<(MusicSource, Source, ResolvedStream)> = None;
        while let Some(joined) = asks.join_next().await {
            let Some((kind, (source, s))) = joined.ok().flatten() else { continue };
            let Some(info) = s.info.as_ref() else { continue };
            log::info!("{video_id}: {} offers {} ({})", kind.label(), info.badge(), info.source);
            let better = best.as_ref().and_then(|(_, _, b)| b.info.as_ref()).map(hires::Info::rung).unwrap_or(0) < info.rung();
            if better || best.is_none() {
                best = Some((kind, source, s));
            }
        }
        let (source, stream_res) = match best {
            Some((_, source, s)) => (source, s),
            None => {
                log::info!("{video_id}: no hi-res source or provider has a copy ({:.1}s)", started.elapsed().as_secs_f32());
                return;
            }
        };

        // A copy no finer than the one playing would restart the download and stutter
        // the song for nothing the ear can hear: the swap is only for a strictly higher
        // rung of the ladder.
        if stream_res.info.as_ref().map(hires::Info::rung).unwrap_or(0) <= playing_rung {
            log::info!("{video_id}: the best late copy is no finer than what's playing; keeping it ({:.1}s)", started.elapsed().as_secs_f32());
            return;
        }

        if self.audio.status.wanted_gen.load(Ordering::Relaxed) != generation {
            log::debug!("hi-res upgrade for {video_id} dropped: generation changed");
            return;
        }
        if self.reverted.lock().unwrap().contains(&video_id) {
            log::debug!("hi-res upgrade for {video_id} dropped: reverted to YouTube");
            return;
        }

        if let Some(info) = stream_res.info.as_ref() {
            log::info!("{video_id}: upgrading to {} audio from {}", info.badge(), info.source);
        } else {
            log::info!("{video_id}: upgrading from {:?}", source);
        }

        let (source, s) = (source, stream_res);
        let shared = if let Some(data) = s.data {
            Shared::from_bytes_with_format(data, s.duration_ms, s.loudness_db, s.format.clone(), s.info.clone())
        } else {
            let shared = Shared::new(s.size, s.duration_ms, s.loudness_db, s.format.clone(), s.info.clone(), false);
            let refresh = Some(self.refresher(source, &video_id, &s));
            self.rt.spawn(stream::download(
                self.http(),
                s.media,
                s.user_agent,
                shared.clone(),
                refresh,
                s.ranging,
            ));
            shared
        };

        let pos = self.audio.status.position();
        let sampled = std::time::Instant::now();
        let is_playing = self.audio.status.playing.load(Ordering::Relaxed);
        let shared_decode = shared.clone();
        let res = tokio::task::spawn_blocking(move || {
            let seekable = !pos.is_zero();
            let mut d = stream::decoder(shared_decode.clone(), seekable)?;
            let actual_pos = if is_playing { pos + sampled.elapsed() } else { pos };
            if seekable {
                rodio::Source::try_seek(&mut d, actual_pos).map_err(|e| anyhow::anyhow!("seek: {e}"))?;
            }
            Ok::<_, anyhow::Error>((d, actual_pos, seekable))
        })
        .await;

        let (decoder, actual_pos, seekable) = match res {
            Ok(Ok(tuple)) => tuple,
            Ok(Err(e)) => {
                shared.cancel();
                log::warn!("failed to decode hi-res stream for {video_id} ({e:#}); continuing with standard quality");
                return;
            }
            Err(e) => {
                shared.cancel();
                log::warn!("hi-res decoder task failed for {video_id} ({e:#}); continuing with standard quality");
                return;
            }
        };

        // Keep the rung check, state update and audio command ordered together:
        // another attempt may have installed a finer copy while this one decoded.
        let mut current = self.current.lock().unwrap();
        let reverted = self.reverted.lock().unwrap();
        let still_finer = current.as_ref().is_some_and(|(id, playing)| {
            *id == video_id && shared.info.as_ref().map_or(0, hires::Info::rung) > playing.info.as_ref().map_or(0, hires::Info::rung)
        });
        if !still_finer || self.audio.status.wanted_gen.load(Ordering::Relaxed) != generation || reverted.contains(&video_id) {
            shared.cancel();
            return;
        }

        *current = Some((video_id, shared.clone()));
        if let Some(mut info) = shared.info.clone() {
            info.sample_rate = Some(rodio::Source::sample_rate(&decoder).get());
            info.channels = Some(rodio::Source::channels(&decoder).get() as u8);
            let _ = self.tx.send(Resp::AudioInfo { generation, info });
        }
        let _ = self.tx.send(Resp::StreamStats { generation, stats: stream::Stats::of(&shared, &decoder) });
        self.audio.send(AudioCmd::Upgrade {
            generation,
            decoder,
            shared,
            at: actual_pos,
            seekable,
        });
        drop(reverted);
        drop(current);
        self.wake();
    }

    /// Upgrade the active song if it isn't reverted: the swap is worth it only when
    /// some source answers with a strictly finer tier than the one playing, which
    /// `try_upgrade_hires` decides.
    pub fn try_upgrade_active(&self, generation: u64, track: Option<Track>) {
        let video_id = {
            let current = self.current.lock().unwrap();
            let Some((id, _)) = current.as_ref() else { return };
            id.clone()
        };
        let Some(track) = track else { return };
        let this = self.clone();
        self.rt.spawn(async move {
            // The listener asked by hand, so the addons' cached stream answers are
            // skipped: a retry must be able to recover from an addon that answered
            // while one of its backends was unavailable (the Android app's
            // `clearCompletedTrackCalls` for its manual upgrade).
            this.try_upgrade_hires(video_id, generation, track, true).await;
        });
    }

    /// Turn JioSaavn's stream quality to what its Settings row picked; its switch
    /// lives in the sources list (`set_sources`).
    pub fn set_saavn_quality(&self, quality: providers::SaavnQuality) {
        self.jiosaavn.set_quality(quality);
    }

    /// Point Monochrome at the servers saved as `url|kind|name` lines (empty: just the
    /// built-in streamer); its switch lives in the sources list.
    pub fn set_monochrome_servers(&self, servers: &str) {
        self.monochrome.set_servers(servers);
    }

    /// The sources before YouTube, in the order their Settings rows list them, each with
    /// its switch. Replaces whatever was set before.
    pub fn set_sources(&self, sources: &[(MusicSource, bool)]) {
        let known = |k: &MusicSource| sources.iter().any(|(kind, _)| kind == k);
        // Every source gets a row, even if the list came in short of one.
        let mut cfg: Vec<(MusicSource, bool)> = sources.to_vec();
        for (kind, on) in DEFAULT_SOURCES {
            if !known(&kind) {
                cfg.push((kind, on));
            }
        }
        cfg.retain(|(kind, _)| MusicSource::ALL.contains(kind));
        let set: Vec<String> = cfg.iter().map(|(k, on)| format!("{}={}", k.label(), if *on { "on" } else { "off" })).collect();
        log::info!("music sources: {}", set.join(", "));
        *self.sources.write().unwrap() = cfg;
    }

    /// Whether a source's row is on, as the last `set_sources` set it. YouTube counts as
    /// on while nothing has been set (a fresh backend, before its Settings arrive).
    pub(super) fn source_on(&self, kind: MusicSource) -> bool {
        let cfg = self.sources.read().unwrap();
        if cfg.is_empty() {
            return kind == MusicSource::Youtube || matches!(kind, MusicSource::Addons);
        }
        cfg.iter().find(|(k, _)| *k == kind).is_some_and(|(_, on)| *on)
    }

    /// Point the hi-res sources at the links in `links`, one per line (empty: none). The
    /// links themselves aren't logged: they can carry a token.
    pub fn set_hires_source(&self, links: &str) {
        let mut clients: Vec<Arc<hires::Client>> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut rejected = 0;
        for line in links.lines() {
            let line = line.trim();
            // One client per distinct link. An exact repeat is skipped (it would fire
            // duplicate searches and streams at one server, which is how a working
            // source starts answering 502); a different link on the same host is a
            // separate source the user asked for and is kept.
            if line.is_empty() || !seen.insert(line.to_owned()) {
                continue;
            }
            match hires::Client::new(line) {
                Some(client) => clients.push(Arc::new(client)),
                None => rejected += 1,
            }
        }
        let hosts: Vec<String> = clients.iter().map(|c| c.host()).collect();
        match clients.len() {
            0 if rejected == 0 => log::info!("hi-res sources: none"),
            0 => log::warn!("hi-res sources: none usable ({rejected} not an http(s) link)"),
            1 => log::info!("hi-res source set: {}", hosts[0]),
            n => log::info!("{n} hi-res sources set: {}", hosts.join(", ")),
        }
        if rejected > 0 && !clients.is_empty() {
            log::warn!("hi-res sources: {rejected} entry(s) aren't http(s) links and were skipped");
        }
        *self.hires.write().unwrap() = clients;
    }

    pub(super) async fn set_like(&self, video_id: String, like: bool) -> Resp {
        match ytm::set_like(&self.api, &video_id, like).await {
            Ok(()) => Resp::Liked { video_id, like },
            Err(e) => {
                log::warn!("like={like} for {video_id}: {e:#}");
                Resp::LikedMany { video_ids: Vec::new(), failed: vec![video_id], like }
            }
        }
    }

    /// Like or unlike a selection, one at a time, then check Liked Music and try again
    /// what didn't take. Unlikes still listed after that count as refused; likes aren't
    /// counted so (songs that can't be played are liked but not listed).
    pub(super) async fn like_many(&self, ids: Vec<String>, like: bool) -> anyhow::Result<Resp> {
        let total = ids.len();
        let (done, failed) = like_many(&self.api, ids, like, |_, n| {
            let _ = self.tx.send(Resp::LikeProgress { done: n, total, like });
            self.wake();
        })
        .await;
        // Even when all were refused: the app stops waiting on them and shows them as they are.
        Ok(Resp::LikedMany { video_ids: done, failed, like })
    }

    /// Send a playlist's first page right away, then each next page as it arrives
    /// (YouTube takes about half a second per page of 100). The last one is returned.
    pub(super) async fn stream_playlist(&self, id: String, load: u64, me: bool) -> anyhow::Result<Resp> {
        let (c, mut token, limit) = ytm::playlist_start(&self.api, &id, me, None).await?;
        let mut have = c.tracks.len();
        let mut resp = Resp::Collection { load, c, more: token.is_some() && have < limit };
        while let Some(t) = token.take().filter(|_| have < limit) {
            let _ = self.tx.send(resp);
            self.wake();
            // Failing here, the page keeps what came.
            let (mut tracks, mut set_ids, next) = ytm::playlist_more(&self.api, &t, me).await?;
            tracks.truncate(limit - have);
            set_ids.truncate(limit - have);
            have += tracks.len();
            token = next.filter(|_| !tracks.is_empty());
            resp = Resp::CollectionMore { id: id.clone(), load, more: token.is_some() && have < limit, tracks, set_ids };
        }
        Ok(resp)
    }

    pub fn is_logged_in(&self) -> bool {
        self.api.account().is_some()
    }

    /// Which signed-in Google account the listening store belongs to — the one-way
    /// key of the session's SAPISID cookie, `None` signed out: what was listened to
    /// is kept per account, and signed out has its own store (see `listening.rs`).
    pub fn listening_scope(&self) -> Option<String> {
        self.api.account().and_then(|a| a.scope_key())
    }
}
