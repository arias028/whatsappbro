use super::*;

impl Backend {
    pub fn new(
        storage: PathBuf,
        tx: Sender<Resp>,
        audio: AudioHandle,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> anyhow::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("net")
            .enable_all()
            .build()?;
        std::fs::create_dir_all(&storage)?;
        let data_dir = storage;
        let http = crate::proxy::http();
        let lyrics = Arc::new(lyrics::Client::new(http.clone(), &data_dir));
        let translate = Arc::new(crate::translate::Client::new(http, &data_dir));
        let jsc = Arc::new(jsc::Solver::new(&data_dir));
        let api = Arc::new(ytmapi::Api::new(&data_dir));
        if crate::proxy::needs_relay()
            && let Err(e) = rt.block_on(crate::proxy::start_relay())
        {
            log::warn!("proxy relay: {e:#}");
        }
        let backend = Self { rt: Arc::new(rt), api, tx, audio, wake, prefetched: Default::default(), staged: Default::default(), current: Default::default(), data_dir, lyrics, translate, jsc, premium: Arc::new(tokio::sync::Mutex::new(Err(None))), hq: Default::default(), backup_stream: Default::default(), backup_stream_revision: Default::default(), clean: Default::default(), visionos_hls: Default::default(), hires: Default::default(), monochrome: Arc::new(providers::Monochrome::new()), jiosaavn: Arc::new(providers::JioSaavn::new()), sources: Arc::new(std::sync::RwLock::new(DEFAULT_SOURCES.to_vec())), atmos: Default::default(), disable_direct: Default::default(), reverted: Default::default(), songs: Default::default(), batch: Default::default(), canvas_spotify: Default::default(), canvas_cache: Default::default() };
        backend.keep_signed_in();
        Ok(backend)
    }

    /// Refresh the session's cookies every few minutes, as an open YouTube tab does:
    /// Google signs out a copy that stops taking new ones.
    pub(super) fn keep_signed_in(&self) {
        const EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);
        let this = self.clone();
        self.rt.spawn(async move {
            loop {
                if this.api.account().is_some() {
                    this.api.ensure_visitor().await;
                    match this.api.rotate().await {
                        Ok(()) => log::debug!("session cookies refreshed"),
                        Err(e) if e.is::<webmusic::Revoked>() => this.check_session().await,
                        Err(e) => log::info!("refreshing session cookies failed: {e:#}"),
                    }
                }
                tokio::time::sleep(EVERY).await;
            }
        });
    }

    /// Something suggested Google signed the session out. When YouTube confirms it no
    /// longer knows the session, sign out here too and say so, rather than every
    /// signed-in page failing on its own.
    pub(super) async fn check_session(&self) {
        // Several requests answered at once ask together; one check is enough.
        static CHECKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _one = CHECKING.lock().await;
        if self.api.account().is_none() {
            return;
        }
        // Signing out deletes the session, so only once youtube.com shows it signed out
        // twice, a minute apart (each after a rotation, which can bring it back). One
        // signed-out answer can be a hiccup (throttling, a consent or "unusual traffic"
        // page), and a refused rotation alone isn't proof either: the clients whose
        // sessions last never sign out on their own.
        for attempt in 0..2 {
            if let Err(e) = self.api.rotate().await {
                log::info!("rotating cookies while checking the session: {e:#}");
            }
            let Some(account) = self.api.account() else { return };
            match self.api.session_from_cookie(&account.cookie).await {
                Ok(_) => return,
                Err(e) if e.is::<ytmapi::NotSignedIn>() => {
                    log::warn!("signed-in session looks signed out ({}): {e:#}", if attempt == 0 { "checking again in a minute" } else { "twice" });
                    if attempt == 0 {
                        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    }
                }
                // Offline, throttled or similar: nothing learned.
                Err(e) => {
                    log::info!("couldn't check the session: {e:#}");
                    return;
                }
            }
        }
        log::warn!("signed-in session no longer valid");
        self.forget_session().await;
        let _ = self.tx.send(Resp::LoggedIn(false));
        let _ = self.tx.send(Resp::Error("Your YouTube sign-in expired. Sign in again to get your library back".into()));
        self.wake();
    }

    /// Act as another of the account's channels. Not while likes of a selection or a
    /// transfer are running: they'd go on as the new channel.
    pub(super) async fn switch_channel(&self, page_id: Option<String>, epoch: u64) -> anyhow::Result<u64> {
        let _likes = LIKES.try_lock().map_err(|_| anyhow::anyhow!("Wait until the likes going through are done"))?;
        // A Premium check running now is for the old channel: let it finish, then forget it.
        let mut premium = self.premium.lock().await;
        let epoch = self.api.switch_channel(page_id, epoch)?;
        *premium = Err(None);
        drop(premium);
        self.warm_signed_in();
        log::info!("switched channel");
        Ok(epoch)
    }

    pub(super) async fn forget_session(&self) {
        self.api.sign_out();
        *self.premium.lock().await = Err(None);
        let profile = self.login_profile();
        let _ = tokio::task::spawn_blocking(move || crate::login::forget(&profile)).await;
    }

    /// Spotify's web-player client for canvas lookups, rebuilt when the sign-in changed.
    pub(super) async fn canvas_client(&self) -> anyhow::Result<Arc<crate::transfer::spotify::Client>> {
        let sp_dc = crate::transfer::vault_cookie(&self.data_dir).context("not signed in to Spotify")?;
        let mut held = self.canvas_spotify.lock().await;
        if let Some((cookie, client)) = held.as_ref()
            && *cookie == sp_dc
        {
            return Ok(client.clone());
        }
        let client = Arc::new(crate::transfer::spotify::Client::connect(Some(&sp_dc), &self.data_dir).await?);
        *held = Some((sp_dc, client.clone()));
        Ok(client)
    }

    /// The playing song's canvas (Spotify's own looping cover video), the way the web
    /// player looks it up: search the song, take the best match, ask for its clip.
    /// Answered once per song; asked again only after the cache is dropped.
    pub(crate) async fn spotify_canvas(&self, key: &str, title: &str, artist: &str, duration_ms: Option<u64>) -> Option<String> {
        // Player and Discord may ask about the same song on the same frame.
        let mut cache = self.canvas_cache.lock().await;
        if let Some(hit) = cache.get(key) {
            return hit.clone();
        }
        let hit = self.spotify_canvas_inner(title, artist, duration_ms).await;
        cache.insert(key, hit.clone());
        hit
    }

    pub(super) async fn spotify_canvas_inner(&self, title: &str, artist: &str, duration_ms: Option<u64>) -> Option<String> {
        let client = self.canvas_client().await.inspect_err(|e| log::info!("canvas: {e:#}")).ok()?;
        let hits = client.search_tracks(&format!("{title} {artist}")).await.inspect_err(|e| log::info!("canvas: {e:#}")).ok()?;
        let query = crate::providers::Query {
            title,
            artists: artist.split(',').map(str::trim).filter(|a| !a.is_empty()).map(str::to_owned).collect(),
            duration_ms,
        };
        let candidates = hits
            .into_iter()
            .map(|h| crate::providers::Catalog {
                id: h.id,
                artist: h.track.artist_line(),
                title: h.track.name,
                album: None,
                duration_ms: h.track.duration.map(|s| s as u64 * 1000),
            })
            .collect();
        let best = crate::providers::ranked(&query, candidates).into_iter().next()?;
        client.canvas(&best.id).await.inspect_err(|e| log::info!("canvas: {e:#}")).ok()?
    }

    pub fn api(&self) -> Arc<ytmapi::Api> {
        self.api.clone()
    }

    /// The shared client (see `proxy::http`).
    pub fn http(&self) -> reqwest::Client {
        crate::proxy::http()
    }

    pub fn spawn<F: Future<Output = ()> + Send + 'static>(&self, f: F) {
        self.rt.spawn(f);
    }

    /// Like `spawn`, but hands the task's handle back, so it can be aborted later
    /// (Discord's idle close, a party leaving).
    pub fn spawn_handle<F: Future<Output = ()> + Send + 'static>(&self, f: F) -> tokio::task::JoinHandle<()> {
        self.rt.spawn(f)
    }

    pub fn wake(&self) {
        (self.wake)()
    }

    pub fn request(&self, req: Req) {
        self.request_scoped(req, None);
    }

    pub fn request_scoped(&self, req: Req, scope: Option<Option<String>>) {
        let (what, quiet) = (req.name(), req.quiet());
        let play_gen = match &req {
            Req::Play { generation, .. } => Some(*generation),
            _ => None,
        };
        let collection = match &req {
            Req::Album { id, load } | Req::Playlist { id, load, .. } => Some((id.clone(), *load)),
            _ => None,
        };
        // A subscribe always answers as `Resp::Subscribed`, which lets the next one go.
        let subscribe = match &req {
            Req::Subscribe { channel_id, on } => Some((channel_id.clone(), *on)),
            _ => None,
        };
        let this = self.clone();
        let t0 = std::time::Instant::now();
        let epoch = self.api.epoch();
        if scope.as_ref().is_some_and(|s| *s != self.listening_scope()) {
            return;
        }
        let task = self.rt.spawn(async move {
            let r = this.handle(req).await;
            log::debug!("{what}: done in {:?}", t0.elapsed());
            r
        });
        let this = self.clone();
        self.rt.spawn(async move {
            // A panic in a handler (or a library it calls) fails just this request,
            // reported like any other error.
            let resp = match task.await {
                Ok(resp) => resp,
                Err(e) if e.is_panic() => {
                    log::error!("{what}: request panicked");
                    match (play_gen, subscribe) {
                        (Some(generation), _) => Some(Resp::PlayError { generation, msg: "YouTube didn't respond properly".into(), offer_backup_at: None }),
                        (_, Some((channel_id, on))) => Some(Resp::Subscribed { channel_id, on, ok: false }),
                        _ => (!quiet).then(|| Resp::Error(format!("{what} failed: YouTube didn't respond properly"))),
                    }
                }
                Err(_) => None,
            };
            // An album or playlist load that failed ends too, so its page stops waiting.
            if let Some((id, load)) = collection
                && !matches!(resp, Some(Resp::Collection { .. } | Resp::CollectionMore { .. }))
            {
                let _ = this.tx.send(Resp::ended(id, load));
            }
            // Asked as another sign-in or channel than the one now used: it isn't this one's.
            let resp = resp.filter(|r| {
                let stale = this.api.epoch() != epoch && r.is_account_scoped();
                if stale {
                    log::debug!("{what}: answer for the previous account or channel dropped");
                }
                !stale
            });
            if let Some(resp) = resp {
                let resp = match scope {
                    Some(scope) => Resp::ForListening(scope, Box::new(resp)),
                    None => resp,
                };
                let _ = this.tx.send(resp);
                this.wake();
            }
            if this.api.take_signed_out() {
                this.check_session().await;
            }
        });
    }

    /// The name of what's asked to play, and its songs.
    pub(super) async fn tracks_of(&self, target: &Target, me: bool) -> anyhow::Result<(String, Vec<Track>)> {
        let api = &*self.api;
        Ok(match target {
            Target::Album(id) => ytm::album(api, id).await.map(|c| (c.title, c.tracks))?,
            Target::Playlist(id) => ytm::playlist(api, id, me, None).await.map(|c| (c.title, c.tracks))?,
            Target::Artist(id) => ytm::artist(api, id, false).await.map(|a| (a.name, a.top))?,
            Target::Song(t) => (t.title.clone(), vec![t.clone()]),
        })
    }

    pub(super) async fn follow(&self, link: &Link, to: LinkUse, me: bool) -> anyhow::Result<Option<LinkTo>> {
        let api = &*self.api;
        match link {
            Link::Song { id, list } => {
                if let Some(list) = list.as_ref().filter(|_| to == LinkUse::Open) {
                    let target = match crate::link::playlist(list) {
                        Link::Resolve(url) => ytm::resolve(api, &url).await.ok().flatten(),
                        Link::Page(target) => Some(target),
                        _ => None,
                    };
                    // A list that's gone or private, or without the song: the song alone.
                    if let Some(target) = target
                        && let Ok((_, tracks)) = self.tracks_of(&target, me).await
                        && let Some(i) = tracks.iter().position(|t| t.id == *id)
                    {
                        return Ok(Some(LinkTo::InList(target, tracks, i)));
                    }
                }
                Ok(ytm::song(api, id, me).await?.map(LinkTo::Song))
            }
            Link::Resolve(url) => Ok(ytm::resolve(api, url).await?.map(LinkTo::Page)),
            Link::Page(_) | Link::Jam(_, _) => Ok(None),
        }
    }

    /// A request answered before this returns (or given up on after a few seconds), its
    /// answer dropped: for the app closing, which can't wait for one.
    pub fn request_now(&self, req: Req) {
        let what = req.name();
        // In the runtime: a timeout made outside it panics.
        if self.rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(3), self.handle(req)).await }).is_err() {
            log::warn!("{what}: no answer before closing");
        }
    }

    pub(super) async fn handle(&self, req: Req) -> Option<Resp> {
        let api = &*self.api;
        // Personalised pages ask as the account when signed in, like music.youtube.com.
        let me = self.is_logged_in();
        let (what, quiet) = (req.name(), req.quiet());
        let res: anyhow::Result<Option<Resp>> = async {
            Ok(Some(match req {
                Req::Home(params) => Resp::Home(ytm::home(api, params.as_deref(), me).await?),
                Req::HomeMore(token) => Resp::HomeMore(ytm::home_more(api, &token, me).await?),
                Req::MoreQuickPicks(seed) => {
                    let tracks = ytm::radio(api, &seed, me, 0).await?;
                    Resp::QuickPicksMore { seed, tracks }
                }
                Req::Explore(preferred_artists) => self.explore(&preferred_artists, me).await?,
                Req::Mood(params) => Resp::Mood(ytm::mood(api, &params, me).await?),
                Req::Search(query) => self.search(query, me).await?,
                Req::SearchIn { query, scope } => Resp::SearchIn(Self::search_in(ytm::search_in(api, &query, scope).await?, query, scope)),
                Req::Suggest { query, round } => {
                    let (terms, hits) = ytm::suggestions(api, &query, me).await?;
                    Resp::Suggest { query, round, terms: terms.into_iter().take(8).collect(), hits }
                }
                Req::ForgetSearch(token) => {
                    ytm::forget_search(api, &token).await?;
                    Resp::SearchForgotten
                }
                Req::Album { id, load } => Resp::Collection { load, c: ytm::album(api, &id).await?, more: false },
                Req::Playlist { id, load, stream: false } => Resp::Collection { load, c: ytm::playlist(api, &id, me, None).await?, more: false },
                Req::Playlist { id, load, stream: true } => self.stream_playlist(id, load, me).await?,
                Req::Artist(id) => Resp::Artist(ytm::artist(api, &id, me).await?),
                Req::ArtistShelf { browse_id, params, artist, title } => Resp::ArtistShelf { artist, title, cards: ytm::discography(api, &browse_id, &params).await? },
                Req::Library => self.library().await?,
                Req::History => Resp::History(ytm::history(api).await?),
                Req::SeedTaste => {
                    // A miss on the likes seeds the history alone; a miss on the history
                    // fails the request, so the next launch tries again.
                    let (history, liked) = tokio::join!(ytm::history(api), ytm::playlist(api, "LM", true, Some(50)));
                    Resp::SeedTaste { history: history?, liked: liked.map(|c| c.tracks).unwrap_or_default() }
                }
                Req::BecauseYouLike { seeds, taste } => {
                    let hide = taste.hide_explicit;
                    let taste = crate::recommend::Taste::from_parts(&taste);
                    // one row per seed; a seed that fails leaves its row out, not the lot
                    let rows = futures_util::future::join_all(seeds.iter().map(|seed| {
                        let taste = &taste;
                        async move {
                            let queue = ytm::radio(api, &seed.id, me, 25).await.ok()?;
                            let tracks = crate::recommend::pick(queue, taste, hide, 10, 2, &mut crate::recommend::Rng::new());
                            (!tracks.is_empty()).then(|| crate::recommend::Row {
                                kind: crate::recommend::Kind::BecauseYouLike,
                                title: seed.title.clone(),
                                thumb: model::pick(&seed.thumbs, 544).map(str::to_owned),
                                tracks,
                                endpoint: None,
                            })
                        }
                    }))
                    .await
                    .into_iter()
                    .flatten()
                    .collect();
                    Resp::RecoRows(rows)
                }
                Req::MoreLike { artists, taste } => {
                    let hide = taste.hide_explicit;
                    let taste = crate::recommend::Taste::from_parts(&taste);
                    let rows = futures_util::future::join_all(artists.iter().map(|(id, name)| {
                        let taste = &taste;
                        let (id, name) = (id.as_str(), name.as_str());
                        async move {
                            let page = ytm::artist(api, id, me).await.ok()?;
                            // the artist's radio, minus the artist themselves
                            let queue = ytm::radio_playlist(api, &format!("RDATAR{id}"), me, 40).await.ok()?;
                            let others: Vec<Track> = queue.into_iter().filter(|song| song.artists.iter().all(|a| a.id.as_deref() != Some(id) && !a.name.eq_ignore_ascii_case(name))).collect();
                            let tracks = crate::recommend::pick(others, taste, hide, 12, 1, &mut crate::recommend::Rng::new());
                            (!tracks.is_empty()).then(|| crate::recommend::Row {
                                kind: crate::recommend::Kind::MoreLike,
                                title: name.to_owned(),
                                thumb: model::pick(&page.banner, 120).map(str::to_owned),
                                tracks,
                                endpoint: Some(crate::recommend::Endpoint::Artist(id.to_owned())),
                            })
                        }
                    }))
                    .await
                    .into_iter()
                    .flatten()
                    .collect();
                    Resp::RecoRows(rows)
                }
                Req::GenreRows { artists, taste } => self.genre_rows(&artists, &taste, me).await?,
                Req::NewFromArtists(ids) => match self.new_from_artists(&ids, me).await? {
                    Some(cards) => Resp::NewFromArtists(cards),
                    None => return Ok(None),
                },
                Req::DailyDiscover { seeds, taste } => {
                    // anything already heard isn't much of a discovery: the first unheard
                    // shuffled song off each seed's radio, else any of them
                    let heard: std::collections::HashSet<&str> = taste.heard.iter().map(String::as_str).collect();
                    let hidden = &taste.avoid_songs;
                    let hide = taste.hide_explicit;
                    let found = futures_util::future::join_all(seeds.iter().map(|seed| {
                        let heard = &heard;
                        let hidden = hidden;
                        async move {
                            let queue = ytm::radio(api, &seed.id, me, 25).await.ok()?;
                            let candidates: Vec<&Track> = queue
                                .iter()
                                .filter(|t| t.id != seed.id && !hidden.contains(&t.id) && !(hide && t.explicit) && !t.has_video())
                                .collect();
                            let unseen = candidates.iter().filter(|t| !heard.contains(t.id.as_str())).cloned().collect::<Vec<_>>();
                            let pool = if unseen.is_empty() { candidates } else { unseen };
                            let found = crate::recommend::Rng::new().unit();
                            pool.get((found * pool.len() as f64) as usize).map(|t| (seed.clone(), (*t).clone()))
                        }
                    }))
                    .await
                    .into_iter()
                    .flatten()
                    .collect();
                    Resp::DailyDiscover(found)
                }
                Req::AllTimeHits => {
                    let charts = ytm::charts(api).await?;
                    let hits: Vec<Card> = charts
                        .top
                        .iter()
                        .take(20)
                        .map(|t| Card {
                            title: t.title.clone(),
                            subtitle: t.artist_line(),
                            thumbs: t.thumbs.clone(),
                            target: Target::Song(t.clone()),
                            round: false,
                            links: t.artists.clone(),
                        })
                        .collect();
                    Resp::AllTimeHits(hits)
                }
                Req::CommunityPlaylists(artists) => {
                    // playlists off their pages that aren't YouTube's own mixes and
                    // albums, or the seed artist's
                    let pages = futures_util::future::join_all(artists.iter().map(|(id, _)| async move { ytm::artist(api, id, me).await.ok() })).await;
                    let mut candidates: Vec<Card> = pages
                        .iter()
                        .flatten()
                        .flat_map(|p| p.playlists.clone())
                        .filter(|c| {
                            let author = c.subtitle.split('•').last().map(str::trim).unwrap_or_default();
                            let a = author.to_lowercase();
                            !a.is_empty()
                                && a != "youtube music"
                                && a != "youtube"
                                && a != "playlist"
                                && !authors_matches(&artists, author)
                        })
                        .filter(|c| {
                            !matches!(&c.target, Target::Playlist(id) if id.starts_with("RD") || id.starts_with("OLAK"))
                        })
                        .collect();
                    let mut seen = std::collections::HashSet::new();
                    candidates.retain(|c| seen.insert(c.title.clone()));
                    let mut rng = crate::recommend::Rng::new();
                    rng.shuffle(&mut candidates);
                    candidates.truncate(5);
                    Resp::CommunityPlaylists(candidates)
                }
                Req::ArtistVideos(artists) => {
                    // a few of each artist's videos and live performances, dealt out
                    // one artist at a time
                    let pages = futures_util::future::join_all(artists.iter().map(|(id, _)| async move { ytm::artist(api, id, me).await.ok() })).await;
                    let mut per_artist: Vec<(Vec<Card>, Vec<Card>)> = Vec::new();
                    for page in pages.iter().flatten() {
                        let mut live: Vec<Card> = Vec::new();
                        let mut videos: Vec<Card> = Vec::new();
                        // Only what plays as one: `page.videos` also holds song cards
                        // (a user channel's covers), which these rows aren't for.
                        let mut pool: Vec<Card> = page.videos.iter().filter(|c| matches!(&c.target, Target::Song(t) if t.has_video())).cloned().collect();
                        crate::recommend::Rng::new().shuffle(&mut pool);
                        for c in pool.into_iter().take(6) {
                            if c.title.to_lowercase().contains("live") {
                                live.push(c);
                            } else {
                                videos.push(c);
                            }
                        }
                        per_artist.push((live.into_iter().take(3).collect(), videos.into_iter().take(3).collect()));
                    }
                    let dealt = interleave(
                        per_artist.iter().map(|(l, _)| l.iter().cloned()).collect(),
                        12,
                    );
                    let live_ids: std::collections::HashSet<&str> = dealt.iter().filter_map(|c| match &c.target { Target::Song(t) => Some(t.id.as_str()), _ => None }).collect();
                    let videos = interleave(
                        per_artist.iter().map(|(_l, v)| v.iter().filter(|c| !live_ids.contains(match &c.target { Target::Song(t) => t.id.as_str(), _ => "" })).cloned()).collect(),
                        12,
                    );
                    Resp::ArtistVideos { live: dealt, videos }
                }
                Req::Uploads => Resp::Uploads(ytm::uploads(api).await?),
                Req::Account => {
                    let (name, photo) = ytm::account(api).await?;
                    Resp::Account { name, photo }
                }
                Req::Channels => {
                    let epoch = api.epoch();
                    let list = ytm::channels(api).await?;
                    Resp::Channels(Channels { list, current: api.account().and_then(|a| a.channel().map(str::to_owned)), epoch })
                }
                Req::SwitchChannel { page_id, epoch } => match self.switch_channel(page_id.clone(), epoch).await {
                    Ok(epoch) => Resp::SwitchedChannel { page_id, epoch, error: None },
                    Err(e) => {
                        log::warn!("switching channel failed: {e:#}");
                        Resp::SwitchedChannel { page_id, epoch, error: Some(e.to_string()) }
                    }
                },
                Req::ServerQueue => match ytm::server_queue(api).await? {
                    Some(q) => Resp::ServerQueue(q),
                    None => return Ok(None),
                },
                Req::SongRating { video_id, round } => {
                    let rating = match tokio::time::timeout(std::time::Duration::from_secs(10), ytm::song_rating(api, &video_id)).await {
                        Ok(result) => result.map_err(|e| log::debug!("song rating of {video_id}: {e:#}")),
                        Err(_) => Err(()),
                    };
                    Resp::SongRating { video_id, round, rating }
                }
                Req::Upload(files) => self.upload(&files).await?,
                Req::Lyrics(track) => {
                    let video_id = track.id.clone();
                    Resp::Lyrics { lyrics: self.lyrics_for(&track).await, video_id }
                }
                Req::Comments { video_id } => {
                    let page = ytm::comments(api, &video_id, me).await.map(|p| p.unwrap_or_else(|| serde_json::json!({ "commentsOff": true })));
                    if let Err(e) = &page {
                        log::warn!("comments for {video_id}: {e:#}");
                    }
                    Resp::CommentsPage { token: format!("video:{video_id}"), page: page.ok() }
                }
                Req::CommentAction { endpoint, body, tag } => {
                    // As the account: only ever from a click (Comment, Reply, the thumb).
                    let page = api.call_signed_in(&endpoint, body).await;
                    if let Err(e) = &page {
                        log::warn!("comments {endpoint}: {e:#}");
                    }
                    Resp::CommentsPage { token: tag, page: page.ok() }
                }
                Req::CommentsPage { token } => {
                    let page = api.call("next", serde_json::json!({ "continuation": token }), me).await;
                    if let Err(e) = &page {
                        log::warn!("comments page: {e:#}");
                    }
                    Resp::CommentsPage { token, page: page.ok() }
                }
                Req::Segments { video_id } => {
                    let segments = crate::sponsorblock::segments(&self.http(), &video_id).await?;
                    Resp::Segments { video_id, segments }
                }
                Req::LyricsExtras { video_id, source, lines, lang, target } => {
                    let key = format!("{video_id}_{source}");
                    let Some(extras) = self.translate.extras(&key, &lines, lang.as_deref(), &target).await else { return Ok(None) };
                    Resp::LyricsExtras { video_id, source, target, extras }
                }
                Req::SyncLyrics { video_id, plain_lyrics, title, artist, duration_ms, force } => {
                    let http = self.http().clone();
                    let tx = self.tx.clone();
                    let wake = self.wake.clone();
                    tokio::spawn(async move {
                        let song_ms = duration_ms.unwrap_or(0) as i32;
                        let send_progress = |progress: u8, stage: String, lyrics: Option<lyrics::Lyrics>, error: Option<String>| {
                            let _ = tx.send(Resp::LyricsSyncProgress {
                                video_id: video_id.clone(),
                                progress,
                                stage,
                                lyrics,
                                error,
                            });
                            wake();
                        };
                        match lyrics::start_localtools_sync(&http, &video_id, plain_lyrics.as_deref(), &title, &artist, duration_ms, force).await {
                            Ok(mut st) => {
                                let finish_if_done = |st: &lyrics::SyncJobStatus| -> Option<Result<lyrics::Lyrics, String>> {
                                    if st.status == "done" {
                                        let lrc = st.lrc.as_deref().unwrap_or("");
                                        let lines = lyrics::parse_lrc(lrc, song_ms);
                                        if let Some(parsed) = lyrics::Lyrics::new(lyrics::Provider::LocalToolsSynced, lines, None, Vec::new()) {
                                            return Some(Ok(parsed));
                                        }
                                        return Some(Err("Hasil LRC kosong atau tidak valid.".to_owned()));
                                    }
                                    if st.status == "error" {
                                        return Some(Err(st.error.clone().unwrap_or_else(|| "Gagal sinkronisasi lirik.".to_owned())));
                                    }
                                    None
                                };
                                if let Some(outcome) = finish_if_done(&st) {
                                    match outcome {
                                        Ok(parsed) => send_progress(100, "done".to_owned(), Some(parsed), None),
                                        Err(err) => send_progress(0, "error".to_owned(), None, Some(err)),
                                    }
                                    return;
                                }
                                send_progress(st.progress, st.status.clone(), None, None);
                                for _ in 0..120 {
                                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                                    match lyrics::poll_localtools_sync(&http, &video_id).await {
                                        Ok(next) => {
                                            st = next;
                                            if let Some(outcome) = finish_if_done(&st) {
                                                match outcome {
                                                    Ok(parsed) => send_progress(100, "done".to_owned(), Some(parsed), None),
                                                    Err(err) => send_progress(0, "error".to_owned(), None, Some(err)),
                                                }
                                                return;
                                            }
                                            send_progress(st.progress, st.status.clone(), None, None);
                                        }
                                        Err(err) => {
                                            send_progress(0, "error".to_owned(), None, Some(err));
                                            return;
                                        }
                                    }
                                }
                                send_progress(0, "error".to_owned(), None, Some("Timeout menunggu proses sync lirik.".to_owned()));
                            }
                            Err(err) => {
                                send_progress(0, "error".to_owned(), None, Some(err));
                            }
                        }
                    });
                    return Ok(None);
                }
                Req::Art { key, url } => {
                    // A local song's cover is a file, not a fetch (see `local.rs`).
                    let art = if let Some(path) = url.as_deref().and_then(|url| url.strip_prefix(crate::local::COVER)).and_then(|name| crate::local::cover_in(&self.data_dir.join("local-covers"), name)) {
                        let bytes = tokio::task::spawn_blocking(move || std::fs::read(path)).await??;
                        Some(tokio::task::spawn_blocking(move || crate::art::process(&bytes)).await??)
                    } else {
                        let fetched = async {
                            let Some(url) = url else { return Ok(None) };
                            // The backdrop is a 64 px blur; fetch near that, not the 544 px art.
                            let url = model::sized(&url, 2 * crate::art::SIZE);
                            let bytes = self.http().get(&url).send().await?.error_for_status()?.bytes().await?;
                            anyhow::Ok(Some(tokio::task::spawn_blocking(move || crate::art::process(&bytes)).await??))
                        };
                        match fetched.await {
                            Ok(art) => Ok(art),
                            // Offline, or what came wasn't an image: a downloaded song still has
                            // its cover, in its file.
                            Err(e) => {
                                let id = key.clone();
                                async {
                                    let saved = tokio::task::spawn_blocking(move || crate::downloads::cover(&id)).await?.ok_or(e)?;
                                    anyhow::Ok(Some(tokio::task::spawn_blocking(move || crate::art::process(&saved)).await??))
                                }
                                .await
                            }
                        }
                        // Failed, it's answered all the same: without an answer the colours
                        // would stay the song before's.
                        .unwrap_or_else(|e| {
                            log::warn!("{what} failed: {e:#}");
                            None
                        })
                    };
                    Resp::Art { key, art }
                }
                Req::Canvas { track } => {
                    let url = crate::canvas::find(&self.http(), &self.data_dir, &track).await;
                    Resp::CanvasUrl { id: track.id, url }
                }
                Req::SpotifyCanvas { key, title, artist, duration_ms } => {
                    let url = self.spotify_canvas(&key, &title, &artist, duration_ms).await;
                    if url.is_none() {
                        log::debug!("canvas: none for '{title}' by '{artist}'");
                    }
                    Resp::SpotifyCanvas { key, url }
                }
                Req::ArtistSignature { key, endpoint, name } => {
                    let signature = crate::artist_signature::lookup(&self.http(), &endpoint, &name).await;
                    log::info!("artist signature: {}", match &signature {
                        Some(s) => format!("found one for '{name}' ({}x{})", s.width, s.height),
                        None => format!("none for '{name}'"),
                    });
                    Resp::ArtistSignature { key, signature }
                }
                Req::Radio { seed, song_of, taste } => self.radio(seed, song_of, taste, false, None).await?,
                Req::Link { link, to } => {
                    let found = match self.follow(&link, to, me).await {
                        Ok(Some(to)) => Ok(to),
                        Ok(None) => Err("Nothing was found behind that link".to_owned()),
                        Err(e) => {
                            log::warn!("Open link failed: {e:#}");
                            Err(format!("Open link failed: {e}"))
                        }
                    };
                    Resp::Link { link, to, found }
                }
                Req::AutoRadio { seed, song_of, taste, album } => self.radio(seed, song_of, taste, true, album).await?,
                Req::PlayCollection { target } => {
                    let (title, tracks) = self.tracks_of(&target, me).await?;
                    Resp::PlayQueue { target, title, tracks }
                }
                Req::Download { track: t, for_video } => {
                    let (path, _) = self.download(&t, for_video, false).await?;
                    Resp::Downloaded { title: t.title, path }
                }
                Req::DownloadMany { target, title, tracks, confirmed } => match self.queue_downloads(target, title, tracks, confirmed, me).await? {
                    Some(r) => r,
                    None => return Ok(None),
                },
                Req::Play { video_id, generation, at, report, song_of, song, track } => match self.start_playback(&video_id, song_of.as_ref(), song, track.as_ref(), generation, at, report).await {
                    Ok(()) => return Ok(None),
                    Err(e) => {
                        log::warn!("play {video_id}: {e:#}");
                        Resp::PlayError { generation, msg: format!("{e:#}"), offer_backup_at: None }
                    }
                },
                Req::Prefetch { video_id, song_of, track } => {
                    self.prefetch(video_id, song_of, track).await?;
                    return Ok(None);
                }
                Req::StageNext { video_id, after, generation, song_of, fallback_duration_ms, track } => {
                    self.stage_next(&video_id, after, generation, song_of.as_ref(), fallback_duration_ms, track.as_ref()).await?;
                    return Ok(None);
                }
                Req::GaplessStarted { track, generation } => {
                    if generation != self.audio.status.wanted_gen.load(Ordering::Acquire) { return Ok(None); }
                    self.gapless_started(track.id.clone(), generation);
                    if !crate::local::is_local(&track.id) {
                        self.try_upgrade_hires(track.id.clone(), generation, track, false).await;
                    }
                    return Ok(None);
                }
                Req::VideoStream { video_id, max_height } => {
                    let found = async { innertube::video_stream(&self.http(), &video_id, &api.visitor_data(false).await?, max_height.into()).await }.await;
                    if let Err(e) = &found {
                        log::warn!("video of {video_id}: {e:#}");
                    }
                    Resp::VideoStream { video_id, max_height, stream: found.ok() }
                }
                Req::Like { video_id, like } => self.set_like(video_id, like).await,
                Req::Unlike(video_id) => self.set_like(video_id, false).await,
                Req::LikeMany { video_ids, like } => self.like_many(video_ids, like).await?,
                Req::CreatePlaylist { title, video_ids } => {
                    let id = match video_ids.as_slice() {
                        [] => ytm::create_playlist(api, &title, None).await?,
                        [one] => ytm::create_playlist(api, &title, Some(one)).await?,
                        many => ytm::create_playlist_with(api, &title, many).await?,
                    };
                    Resp::PlaylistCreated { id, songs: video_ids.len() }
                }
                Req::EditPlaylist { id, title, description, privacy } => {
                    ytm::edit_playlist(api, &id, &title, &description, privacy.as_deref()).await?;
                    Resp::PlaylistChanged { id, message: "Playlist updated" }
                }
                Req::AddToPlaylist { playlist_id, tracks, duplicates } => {
                    let video_ids: Vec<String> = tracks.iter().map(|t| t.id.clone()).collect();
                    match ytm::add_videos(api, &playlist_id, &video_ids, duplicates).await {
                        Ok(true) => Resp::PlaylistChanged { id: playlist_id, message: "Added to playlist" },
                        Ok(false) => Resp::AlreadyInPlaylist { id: playlist_id, tracks },
                        Err(e) => return Err(e.context("Adding to the playlist failed")),
                    }
                }
                Req::RemoveFromPlaylist { playlist_id, items } => {
                    ytm::remove_videos(api, &playlist_id, &items).await?;
                    Resp::PlaylistChanged { id: playlist_id, message: "Removed from playlist" }
                }
                Req::DeletePlaylist(id) => match ytm::delete_playlist(api, &id).await {
                    Ok(_) => Resp::PlaylistChanged { id, message: "Playlist deleted" },
                    Err(e) => {
                        log::warn!("deleting playlist {id}: {e:#}");
                        Resp::DeleteFailed { error: format!("Couldn't delete the playlist: {e}") }
                    }
                },
                Req::Collaboration(id) => Resp::Collaboration(ytm::collaboration(api, &id).await?),
                Req::SetCollaboration { info, change } => {
                    ytm::set_collaboration(api, &info, change).await?;
                    Resp::Collaboration(ytm::collaboration(api, &info.playlist_id).await?)
                }
                Req::SaveCollection { id, save } => {
                    ytm::save_collection(api, &id, save).await?;
                    Resp::PlaylistChanged { id, message: if save { "Saved to library" } else { "Removed from library" } }
                }
                // A failure is answered too, so the Sort button comes back.
                Req::SortPlaylist { id, actions } => match ytm::sort_playlist(api, &id, actions).await {
                    Ok(()) => Resp::PlaylistChanged { id, message: "Playlist sorted" },
                    Err(e) => {
                        log::warn!("sort playlist failed: {e:#}");
                        Resp::PlaylistChanged { id, message: "Couldn't sort the playlist" }
                    }
                },
                Req::MusicVideo(song) => Resp::MusicVideo { video: self.music_video(&song).await?, song: song.id },
                Req::Subscribe { channel_id, on } => {
                    let result = ytm::set_subscribed(api, &channel_id, on).await;
                    if let Err(e) = &result {
                        log::warn!("subscribe={on} {channel_id}: {e:#}");
                    }
                    Resp::Subscribed { channel_id, on, ok: result.is_ok() }
                }
                Req::SetCookie(input) => {
                    self.set_cookie(&input).await?;
                    *self.premium.lock().await = Err(None);
                    self.warm_signed_in();
                    log::info!("signed in");
                    Resp::LoggedIn(true)
                }
                Req::Logout => {
                    self.forget_session().await;
                    Resp::LoggedIn(false)
                }
            }))
        }
        .await;
        res.unwrap_or_else(|e| {
            log::warn!("{what} failed: {e:#}");
            (!quiet).then(|| Resp::Error(format!("{what} failed: {e}")))
        })
    }

    /// Explore: the charts, new albums by charting artists or the listener's own, and
    /// Moods & genres.
    pub(super) async fn explore(&self, preferred_artists: &[String], me: bool) -> anyhow::Result<Resp> {
        let api = &*self.api;
        let (charts, new, moods) = tokio::join!(ytm::charts(api), ytm::new_albums(api, me), ytm::moods(api, me));
        let charts = charts?;
        Ok(Resp::Explore(Explore {
            new_albums: popular_new_albums(&new.unwrap_or_default(), &charts.artists, preferred_artists),
            charts: charts.playlists,
            top: charts.top,
            moods: moods.unwrap_or_default(),
        }))
    }

    /// A radio for `seed`, asked by the listener (`autoplay` false) or by the queue
    /// topping itself up: the sources Mochy's infinite queue falls through — the
    /// song's radio, the watch page's own up-next mix, the artist's songs — first
    /// one that isn't thin wins, and nothing the taste has ruled out survives any
    /// of them. The listener's keeps YouTube's order; the queue's is picked the way
    /// Home's rows are; the artist's own catalog plays as it lies (a spread of one
    /// song per act would gut it, and its order is its own curation).
    pub(super) async fn radio(&self, seed: String, song_of: Option<Track>, taste: crate::recommend::TasteLite, autoplay: bool, album: Option<(String, usize)>) -> anyhow::Result<Resp> {
        // A music video's radio is music videos; its song's is songs, as from the
        // song itself. The lookup is shared with its play's (one per video).
        let song = self.song_version(&seed, song_of.as_ref(), PREFETCH_SONG_WAIT).await;
        let from = song.as_ref().map_or(seed.as_str(), |s| &s.id);
        let artist = song.as_ref().or(song_of.as_ref()).and_then(|t| t.artists.iter().find_map(|a| a.id.clone()));
        let api = &*self.api;
        let auth = api.account().is_some();
        let mut best: Vec<Track> = Vec::new();
        let mut failure = None;
        if let Some((album_id, count)) = album {
            if let Ok(mut tracks) = ytm::album_radio(api, &album_id, count, auth, RADIO_FETCH).await {
                tracks.retain(|t| t.id != from && t.id != seed);
                tracks = crate::recommend::user_radio(tracks, &taste);
                if !tracks.is_empty() {
                    best = tracks;
                }
            }
        }
        if best.len() < RADIO_MIN {
            for source in 0..3 {
            let fetched: anyhow::Result<Vec<Track>> = match source {
                0 => ytm::radio(api, from, auth, RADIO_FETCH).await,
                1 => ytm::up_next(api, from, auth, RADIO_FETCH).await,
                _ => match artist.as_deref() {
                    Some(id) => ytm::artist(api, id, auth).await.map(|p| p.top),
                    None => Ok(Vec::new()),
                },
            };
            let mut tracks = match fetched {
                Ok(tracks) => tracks,
                Err(e) => {
                    failure.get_or_insert(e);
                    Vec::new()
                }
            };
            // the seed is playing already, or about to
            tracks.retain(|t| t.id != from && t.id != seed);
            // Preserve YouTube Music's seed-relevant order (like ArchiveTune)
            // instead of re-ranking autoplay with global taste across genres.
            tracks = crate::recommend::user_radio(tracks, &taste);
            if tracks.len() > best.len() {
                best = tracks;
            }
            if best.len() >= RADIO_MIN {
                break;
            }
        }
        }
        if best.is_empty() {
            // every source failed, or nothing survived the taste's rulings
            let e = failure.take().unwrap_or_else(|| anyhow::anyhow!("nothing to line up after {seed}"));
            return Err(e);
        }
        Ok(Resp::Radio { seed, tracks: best, autoplay })
    }

    /// Home's genre rows: up to three genres your top artists are filed under,
    /// weighted by listening, and the rest ones you don't play yet, each with nine
    /// songs off its page. The taste parts pick them; the artists' genres come from
    /// iTunes, which knows one where YouTube only names tiles.
    pub(super) async fn genre_rows(&self, artists: &[(String, u64)], taste: &crate::recommend::TasteLite, me: bool) -> anyhow::Result<Resp> {
        let api = &*self.api;
        let hide = taste.hide_explicit;
        let groups = ytm::moods(api, me).await?;
        // the grid whose titles read as genres; the other one is moods
        let genres: Vec<(String, String)> = groups
            .iter()
            .max_by_key(|g| crate::recommend::genre_score(&g.moods.iter().map(|m| m.title.clone()).collect::<Vec<_>>()))
            .map(|g| g.moods.iter().map(|m| (m.title.clone(), m.params.clone())).collect())
            .filter(|g: &Vec<_>| !g.is_empty())
            .ok_or_else(|| anyhow::anyhow!("no genre grid"))?;
        let titles: Vec<String> = genres.iter().map(|(t, _)| t.clone()).collect();

        let http = self.http();
        let found = futures_util::future::join_all(artists.iter().map(|(name, secs)| {
            let http = &http;
            async move { (itunes_genre(http, name).await, *secs) }
        }))
        .await;
        let mut weights: std::collections::HashMap<usize, u64> = Default::default();
        for (genre, secs) in found {
            let Some(genre) = genre else { continue };
            let Some(i) = crate::recommend::match_genre(&genre, &titles) else { continue };
            *weights.entry(i).or_default() += secs.max(1);
        }
        let mut top: Vec<(usize, u64)> = weights.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1));
        let yours: Vec<usize> = top.into_iter().take(3).map(|(i, _)| i).collect();
        let mut fresh: Vec<usize> = (0..genres.len()).filter(|i| !yours.contains(i) && crate::recommend::is_genre(&titles[*i])).collect();
        crate::recommend::Rng::new().shuffle(&mut fresh);
        fresh.truncate(5usize.saturating_sub(yours.len()));

        let picks: Vec<(usize, crate::recommend::Kind)> = yours
            .iter()
            .map(|i| (*i, crate::recommend::Kind::YourGenre))
            .chain(fresh.iter().map(|i| (*i, crate::recommend::Kind::NewGenre)))
            .collect();
        let taste = crate::recommend::Taste::from_parts(taste);
        let rows = futures_util::future::join_all(picks.iter().map(|(i, kind)| {
            let taste = &taste;
            let params = genres[*i].1.clone();
            async move {
                let page = ytm::mood(api, &params, me).await.ok()?;
                // every song the page lists, a shuffle of it, then the pick
                let mut songs: Vec<Track> = Vec::new();
                for s in &page.shelves {
                    if let crate::model::ShelfKind::Songs { tracks, .. } = &s.kind {
                        songs.extend(tracks.iter().cloned());
                    }
                }
                songs.truncate(40);
                crate::recommend::Rng::new().shuffle(&mut songs);
                let tracks = crate::recommend::pick(songs, taste, hide, 9, 2, &mut crate::recommend::Rng::new());
                let title = page.title;
                (!tracks.is_empty()).then(|| crate::recommend::Row { kind: *kind, title, tracks, thumb: None, endpoint: Some(crate::recommend::Endpoint::Mood(params)) })
            }
        }))
        .await
        .into_iter()
        .flatten()
        .collect();
        Ok(Resp::RecoRows(rows))
    }

    /// "New from your artists": the newest album and single off each of the top
    /// artists' pages, this year's and last's, at least three of them.
    pub(super) async fn new_from_artists(&self, ids: &[String], me: bool) -> anyhow::Result<Option<Vec<Card>>> {
        let api = &*self.api;
        let pages = futures_util::future::join_all(ids.iter().map(|id| async move { ytm::artist(api, id, me).await.ok() })).await;
        let last_year = crate::unix_secs() / 31_557_600 + 1970 - 1;
        let mut releases: Vec<Card> = pages
            .iter()
            .flatten()
            // "Albums" and "Singles & EPs" list the newest first
            .flat_map(|page| page.albums.iter().chain(&page.singles).take(2))
            .filter(|c| card_year(c).is_some_and(|y| y >= last_year))
            .cloned()
            .collect();
        let mut seen = std::collections::HashSet::new();
        releases.retain(|c| {
            let id = match &c.target {
                Target::Album(id) | Target::Playlist(id) | Target::Artist(id) => Some(id.as_str()),
                Target::Song(_) => None,
            };
            id.map(|id| seen.insert(id.to_owned())).unwrap_or(true)
        });
        releases.sort_by(|a, b| card_year(b).cmp(&card_year(a)));
        releases.truncate(12);
        Ok((releases.len() >= 3).then_some(releases))
    }

    /// Songs, videos, albums, artists and playlists for a search, asked at once (podcast
    /// shows and episodes too when those are shown). Only the songs must arrive.
    pub(super) async fn search(&self, query: String, me: bool) -> anyhow::Result<Resp> {
        let api = &*self.api;
        let podcasts = async {
            if !ytm::podcasts() {
                return (Vec::new(), Vec::new());
            }
            let (shows, episodes) = tokio::join!(ytm::search_cards(api, &query, ytm::Filter::Podcasts, me), ytm::search_episodes(api, &query, me));
            (shows.unwrap_or_default(), episodes.unwrap_or_default())
        };
        let (t, v, al, ar, pl, cm, (podcasts, episodes)) = tokio::join!(
            ytm::search_songs(api, &query, me),
            ytm::search_videos(api, &query, me),
            ytm::search_cards(api, &query, ytm::Filter::Albums, me),
            ytm::search_cards(api, &query, ytm::Filter::Artists, me),
            ytm::search_cards(api, &query, ytm::Filter::Playlists, me),
            ytm::search_cards(api, &query, ytm::Filter::Community, me),
            podcasts,
        );
        Ok(Resp::Search(SearchResults {
            scope: ytm::Scope::Everywhere,
            tracks: t?,
            videos: v.unwrap_or_default(),
            albums: al.unwrap_or_default(),
            artists: ar.unwrap_or_default(),
            playlists: pl.unwrap_or_default(),
            // Only playlists, should the reply carry another kind of shelf too.
            community: cm.unwrap_or_default().into_iter().filter(|c| matches!(c.target, Target::Playlist(_))).collect(),
            podcasts,
            episodes,
            query,
        }))
    }

    /// A search of your library or uploads, laid out as the search page shows any search:
    /// songs apart from videos, and the pages it found by kind.
    pub(super) fn search_in(found: ytm::ScopedResults, query: String, scope: ytm::Scope) -> SearchResults {
        let (videos, tracks) = found.tracks.into_iter().partition(|t| t.video);
        let mut r = SearchResults { query, scope, tracks, videos, albums: Vec::new(), artists: Vec::new(), playlists: Vec::new(), community: Vec::new(), podcasts: Vec::new(), episodes: found.episodes };
        for c in found.cards {
            match &c.target {
                Target::Artist(_) => r.artists.push(c),
                Target::Album(_) => r.albums.push(c),
                Target::Playlist(id) if ytm::list_id(id) != id => r.podcasts.push(c),
                Target::Playlist(_) => r.playlists.push(c),
                Target::Song(_) => {}
            }
        }
        r
    }

    /// Saved playlists and albums.
    pub(super) async fn library(&self) -> anyhow::Result<Resp> {
        let api = &*self.api;
        // Liked songs are Liked Music, loaded like any playlist. Each half shows
        // without the other; it only fails when both do.
        let podcasts = async {
            if !ytm::podcasts() {
                return Vec::new();
            }
            ytm::saved_podcasts(api).await.unwrap_or_else(|e| {
                log::warn!("saved podcasts didn't load: {e:#}");
                Vec::new()
            })
        };
        let artists = async {
            ytm::subscribed_artists(api).await.inspect_err(|e| log::warn!("subscribed artists didn't load: {e:#}"))
        };
        let (pls, albums, podcasts, artists) = tokio::join!(ytm::saved_playlists(api), ytm::saved_albums(api), podcasts, artists);
        let pls = match (pls, &albums) {
            (Err(e), Err(_)) => return Err(e),
            (pls, _) => pls,
        };
        if let Err(e) = &pls {
            log::warn!("saved playlists didn't load: {e:#}");
        }
        if let Err(e) = &albums {
            log::warn!("saved albums didn't load: {e:#}");
        }
        Ok(Resp::Library(Library {
            playlists_failed: pls.is_err(),
            albums_failed: albums.is_err(),
            artists_failed: artists.is_err(),
            playlists: pls.map(|p| p.into_iter().filter(saved_playlist_visible).collect()).unwrap_or_default(),
            albums: albums.unwrap_or_default(),
            podcasts,
            artists: artists.unwrap_or_default(),
        }))
    }

    /// Upload songs, then refresh the uploads while YouTube Music processes them.
    pub(super) async fn upload(&self, files: &[PathBuf]) -> anyhow::Result<Resp> {
        let api = &*self.api;
        let session = api.account().ok_or_else(|| anyhow::anyhow!("sign in to upload music"))?;
        let (mut done, mut failed) = (0, Vec::new());
        for f in files {
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match session.upload(&self.http(), f).await {
                Ok(()) => done += 1,
                Err(e) => {
                    log::warn!("upload {name}: {e:#}");
                    failed.push(name);
                }
            }
        }
        if done > 0 {
            // YouTube Music needs a little while to process new uploads.
            let this = self.clone();
            self.rt.spawn(async move {
                for wait in [20, 40, 60] {
                    tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                    if let Ok(t) = ytm::uploads(&this.api).await {
                        let _ = this.tx.send(Resp::Uploads(t));
                        this.wake();
                    }
                }
            });
        }
        Ok(Resp::Uploaded { done, failed })
    }

    /// Open the next song's stream ahead of time, once the playing one has downloaded.
    /// `song_of`: the music video it stands for, whose song version is what will play.
    /// `track`: the song as listed, for a hi-res source's search.
    pub(super) async fn prefetch(&self, video_id: String, song_of: Option<Track>, track: Option<Track>) -> anyhow::Result<()> {
        // For the play it was asked during: a skip in the meantime makes it moot, and so
        // does a later prefetch (the queue changed: another song is next now).
        static LATEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let ticket = LATEST.fetch_add(1, Ordering::Relaxed) + 1;
        let backup_stream_revision = self.backup_stream_revision.load(Ordering::Relaxed);
        let generation = self.audio.status.wanted_gen.load(Ordering::Relaxed);
        // Looked up now, so the play doesn't wait for it.
        let song = self.song_version(&video_id, song_of.as_ref(), PREFETCH_SONG_WAIT).await;
        let meta = song.clone().or_else(|| song_of.clone()).or_else(|| track);
        let video_id = song.map_or(video_id, |s| s.id);
        let moot = || {
            self.audio.status.wanted_gen.load(Ordering::Relaxed) != generation
                || LATEST.load(Ordering::Relaxed) != ticket
                || self.prefetched.lock().unwrap().as_ref().is_some_and(|(id, _)| *id == video_id)
        };
        if moot() {
            return Ok(());
        }
        // The URL is looked up meanwhile, but the playing song finishes downloading
        // first: it gets the whole bandwidth.
        let playing = self.current.lock().unwrap().as_ref().map(|(_, s)| s.clone());
        let (found, ()) = tokio::join!(self.find_stream(&video_id, meta.as_ref(), true), async {
            if let Some(s) = playing {
                s.finished().await;
            }
        });
        if moot() {
            return Ok(());
        }
        let mut prefetched = self.prefetched.lock().unwrap();
        // Even a switch back to the original setting can leave a stream from the other mode.
        if self.backup_stream_revision.load(Ordering::Relaxed) != backup_stream_revision {
            return Ok(());
        }
        log::debug!("prefetch {video_id}");
        let (found, deferred_addons) = found?;
        let shared = self.start_stream(&video_id, found, true);
        if let Some((_, (old, _))) = prefetched.replace((video_id, (shared, deferred_addons))) {
            old.cancel();
        }
        Ok(())
    }

    pub(super) async fn lyrics_for(&self, t: &Track) -> std::sync::Arc<LyricsSet> {
        let artist = t.artist_line();
        let (bare_song, main_artist) = crate::ytm::lyrics_names(t);
        // The playing video's own sources, alongside the outside ones: its captions
        // and its Lyrics tab, straight from YouTube (ForkChord's YouTubeLyrics.kt).
        // A replay's cached copy already carries them (they're folded in below), so
        // the two API calls are skipped.
        let cached = self.lyrics.cached_for(&t.id);
        let have_ytm = cached.as_ref().is_some_and(|s| s.sources.iter().any(|l| matches!(l.provider, lyrics::Provider::YoutubeCaptions | lyrics::Provider::YoutubePlain)));
        let query = lyrics::Query {
            video_id: &t.id,
            song: &t.title,
            artist: &artist,
            album: t.album.as_ref().map(|a| a.name.as_str()),
            duration: match t.duration {
                Some(d) => Some(d),
                None => self.stream_duration(&t.id).await,
            },
            bare_song: &bare_song,
            main_artist: &main_artist,
        };
        let (res, caps, tab) = if have_ytm {
            (self.lyrics.fetch(&query).await, Vec::new(), Vec::new())
        } else {
            tokio::join!(self.lyrics.fetch(&query), crate::ytm::captions(&self.api, &t.id), crate::ytm::lyrics_tab(&self.api, &t.id))
        };
        let set = res.unwrap_or_else(|e| {
            log::warn!("lyrics failed: {e:#}");
            std::sync::Arc::new(LyricsSet::default())
        });
        let mut extra = caps;
        extra.extend(tab);
        extra.retain(|l| !set.sources.iter().any(|s| s.provider == l.provider));
        let mut set = if extra.is_empty() {
            set
        } else {
            // YouTube's sources arrived after `fetch` cached the song: the grown set
            // replaces the cached one, so replays keep them.
            let mut sources = set.sources.clone();
            sources.extend(extra.iter().cloned());
            sources.sort_by_key(|l| lyrics::Provider::ALL.iter().position(|p| *p == l.provider));
            let grown = std::sync::Arc::new(LyricsSet { sources });
            self.lyrics.replace_cached(&t.id, grown.clone());
            grown
        };
        // Always check the shared LocalTools S3 cache (fast GET) so previously synced
        // Enhanced LRC lyrics are immediately available without clicking Sync again.
        {
            let plain_text = set
                .sources
                .iter()
                .find(|l| !l.lines.is_empty())
                .map(|l| {
                    l.lines
                        .iter()
                        .map(|ln| ln.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                });
            if let Some(synced) = lyrics::fetch_localtools_sync(
                &self.http(),
                &t.id,
                plain_text.as_deref(),
                &t.title,
                &artist,
                query.duration,
            )
            .await
            {
                let mut sources = set.sources.clone();
                sources.retain(|l| l.provider != lyrics::Provider::LocalToolsSynced);
                sources.push(synced);
                sources.sort_by_key(|l| lyrics::Provider::ALL.iter().position(|p| *p == l.provider));
                let grown = std::sync::Arc::new(LyricsSet { sources });
                self.lyrics.replace_cached(&t.id, grown.clone());
                set = grown;
            }
        }
        // Dev hook: YTM_LYRICS_FAIL=<source key>[,<key>…] makes those sources come back empty.
        if let Ok(fail) = std::env::var("YTM_LYRICS_FAIL") {
            let mut filtered = (*set).clone();
            filtered.sources.retain(|l| !fail.split(',').any(|k| k.trim() == l.provider.key()));
            set = std::sync::Arc::new(filtered);
        }
        set
    }

    /// The song's length from its stream, for a track listed without one (some home,
    /// radio and queue rows). Without a duration Better Lyrics only finds plain lyrics,
    /// so wait for playback to resolve the stream, up to 15 s. The player's own duration
    /// counts too: starting a song clears it, and a restored session sets it.
    pub(super) async fn stream_duration(&self, video_id: &str) -> Option<u32> {
        for _ in 0..150 {
            let ms = self.current.lock().unwrap().as_ref().filter(|(id, _)| id == video_id).map(|(_, s)| s.duration_ms);
            let ms = ms.filter(|ms| *ms > 0).or_else(|| self.audio.status.duration().map(|d| d.as_millis() as u64));
            if let Some(ms) = ms.filter(|ms| *ms > 0) {
                return Some((ms / 1000) as u32);
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        log::info!("lyrics: no duration for {video_id}");
        None
    }

    /// Sign in with the youtube.com cookies the Google sign-in window hands over.
    pub(super) async fn set_cookie(&self, cookie: &str) -> anyhow::Result<()> {
        let cookie = cookie.trim();
        anyhow::ensure!(!cookie.is_empty(), "no youtube.com cookies found");
        let session = self.api.session_from_cookie(cookie).await.inspect_err(|e| {
            // Names only, never values: enough to see whether SAPISID etc. arrived.
            let names: Vec<&str> = cookie.split(';').filter_map(|kv| kv.trim().split('=').next()).take(40).collect();
            log::warn!("cookie sign-in rejected: {e:#}; cookie names: {names:?}");
        })?;
        self.api.sign_in(session);
        // The sign-in window's copy of the session would go stale as the app takes new
        // cookies, and opening it again would show Google the old ones, which it treats
        // as stolen and signs the session out. Keep only the app's copy.
        let profile = self.login_profile();
        let _ = tokio::task::spawn_blocking(move || crate::login::forget(&profile)).await;
        Ok(())
    }

    pub(super) async fn start_playback(&self, listed: &str, song_of: Option<&Track>, carried: Option<Track>, track: Option<&Track>, generation: u64, at: std::time::Duration, report: bool) -> anyhow::Result<()> {
        let t0 = std::time::Instant::now();
        // A music video plays as its song when one is found in time (or goes on as the
        // one it was). From here on, everything (prefetch, replay, history) goes by what
        // actually plays.
        let was_carried = carried.is_some();
        let mut early = EarlyVideo(None);
        let mut song = match carried {
            Some(song) => Some(song),
            None => {
                let lookup = self.song_version(listed, song_of, PLAY_SONG_WAIT);
                tokio::pin!(lookup);
                match tokio::time::timeout(EARLY_VIDEO_AFTER, &mut lookup).await {
                    Ok(song) => song,
                    Err(_) => {
                        // Just its start, until it turns out to be the one that plays.
                        let (this, id) = (self.clone(), listed.to_owned());
                        let meta = song_of.cloned().or_else(|| track.cloned());
                        early.0 = Some(tokio::spawn(async move { this.open_stream(&id, true, meta.as_ref()).await }));
                        lookup.await
                    }
                }
            }
        };
        // What a hi-res source is asked for: the song that will play, or the video itself.
        let meta = song.clone().or_else(|| song_of.cloned()).or_else(|| track.cloned());
        if self.audio.status.wanted_gen.load(Ordering::Relaxed) != generation {
            return Ok(());
        }
        let mut video_id = song.as_ref().map_or(listed, |s| s.id.as_str()).to_owned();
        // A reverted song must not replay its buffered hi-res copy: it re-resolves to YouTube.
        let reverted = self.reverted.lock().unwrap().contains(&video_id);
        // Skipped to while lined up for gapless (its prefetch went into that): play from it.
        let staged = self.staged.lock().unwrap().take();
        let staged = staged.filter(|s| {
            if !reverted && self.staged_usable(s, &video_id) {
                return true;
            }
            self.cancel_if_not_current(&s.shared);
            false
        });
        let replay = self.current.lock().unwrap().take().filter(|(id, s)| !reverted && *id == video_id && s.is_complete()).map(|(_, s)| s);
        let ready = {
            let mut prefetched = self.prefetched.lock().unwrap();
            match prefetched.take() {
                // Not one whose download failed (refused, say): that opens afresh.
                // Nor a file stream fetched before file streams turned out to be cut off.
                Some((id, (s, deferred))) if id == video_id && self.stream_usable(&s) => Some((s, deferred)),
                // Replaying the current song keeps the next one's prefetch.
                other if replay.is_some() => {
                    *prefetched = other;
                    replay.map(|s| (s, None))
                }
                // Playback went elsewhere: that prefetch is moot.
                other => {
                    if let Some((_, (s, _))) = other {
                        s.cancel();
                    }
                    None
                }
            }
        };
        // The staged stream, for the same song and only if nothing fresher came in.
        let (ready, staged_reader) = match (ready, staged) {
            (Some((r, d)), Some(st)) if !Arc::ptr_eq(&r, &st.shared) => {
                self.cancel_if_not_current(&st.shared);
                (Some((r, d)), None)
            }
            (Some(r), st) => (Some(r), st.map(|s| s.reader)),
            (None, Some(st)) => (Some((st.shared, None)), Some(st.reader)),
            (None, None) => (None, None),
        };
        let (shared, deferred_addons) = match ready {
            Some(s) => {
                log::debug!("play {video_id} (gen {generation}): using buffered stream");
                s
            }
            None => {
                if self.audio.status.wanted_gen.load(Ordering::Relaxed) != generation {
                    return Ok(());
                }
                // Taken only for the video; otherwise dropping `early` stops it.
                let opened = match early.0.take_if(|_| song.is_none()) {
                    Some(open) => {
                        log::debug!("play {video_id} (gen {generation}): stream opened during the song lookup");
                        open.await.map_err(anyhow::Error::from).flatten()
                    }
                    None => self.open_stream(&video_id, false, meta.as_ref()).await,
                };
                match opened {
                    Ok(s) => s,
                    // The song won't play: the music video still does.
                    Err(e) if song.is_some() => {
                        log::warn!("{listed}'s song {video_id} won't play ({e:#}); playing the music video");
                        (song, video_id) = (None, listed.to_owned());
                        // The UI took the song as playing already.
                        if was_carried {
                            let _ = self.tx.send(Resp::PlayingAs { generation, listed: listed.to_owned(), song: None });
                        }
                        let opened = match early.0.take() {
                            Some(open) => open.await.ok().and_then(Result::ok),
                            None => None,
                        };
                        match opened {
                            Some(s) => s,
                            None => self.open_stream(listed, false, None).await?,
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        // If the song's audio won't start after all, the music video plays instead.
        let fallback = song.is_some().then(|| (self.clone(), listed.to_owned(), report));
        if let Some(song) = song {
            log::info!("play {listed} as its {} {video_id}", if song.has_video() { "music video" } else { "song" });
            // Carried over, the UI has it already.
            if !was_carried {
                let _ = self.tx.send(Resp::PlayingAs { generation, listed: listed.to_owned(), song: Some(song) });
                (self.wake)();
            }
        }
        *self.current.lock().unwrap() = Some((video_id.clone(), shared.clone()));
        log::debug!("play {video_id} (gen {generation}): stream open in {:?}", t0.elapsed());
        if self.audio.status.wanted_gen.load(Ordering::Relaxed) != generation {
            shared.cancel();
            return Ok(());
        }

        let audio = self.audio.clone();
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        // A local play is the listener's own file: nothing to report to YouTube, and no
        // addon is asked to better the copy they picked.
        let local = crate::local::is_local(listed);
        let report = (report && !local && self.is_logged_in() && reports_plays()).then(|| (self.clone(), video_id.clone()));
        // The background swap is gated on a strictly higher tier.
        let upgrade = (!local).then(|| (self.clone(), video_id.clone(), meta));
        let this = self.clone();
        self.rt.spawn(async move {
            let mut shared2 = shared;
            let mut decoded = playback_decoder(shared2.clone(), at).await;
            // The new decoder has taken over as a reader; dropping the staged reader is safe.
            drop(staged_reader);
            if decoded.is_err()
                && fallback.is_none()
                && audio.status.wanted_gen.load(Ordering::Relaxed) == generation
                && let Some(deferred) = deferred_addons
            {
                shared2.cancel();
                if let Some(found) = this.startup_addon(&video_id, &deferred).await {
                    let retry = this.start_stream(&video_id, found, false);
                    {
                        let mut current = this.current.lock().unwrap();
                        if audio.status.wanted_gen.load(Ordering::Relaxed) != generation
                            || !current.as_ref().is_some_and(|(_, active)| Arc::ptr_eq(active, &shared2))
                        {
                            retry.cancel();
                            return;
                        }
                        *current = Some((video_id.clone(), retry.clone()));
                    }
                    shared2 = retry;
                    decoded = playback_decoder(shared2.clone(), at).await;
                }
            }
            if audio.status.wanted_gen.load(Ordering::Relaxed) != generation {
                shared2.cancel();
                return;
            }
            match decoded {
                Ok(decoder) => {
                    log::debug!("play gen {generation}: decoder ready at {at:?} in {:?}", t0.elapsed());
                    let _ = tx.send(Resp::StreamStats { generation, stats: stream::Stats::of(&shared2, &decoder) });
                    // What a hi-res stream is, as the decoder actually reads it.
                    if let Some(mut info) = shared2.info.clone() {
                        info.sample_rate = Some(rodio::Source::sample_rate(&decoder).get());
                        info.channels = Some(rodio::Source::channels(&decoder).get() as u8);
                        let _ = tx.send(Resp::AudioInfo { generation, info });
                    }
                    wake();
                    audio.send(AudioCmd::Start { generation, decoder, shared: shared2, at });
                    // Skipped past before it started: that one doesn't count.
                    if let Some((this, id)) = report.filter(|_| audio.status.wanted_gen.load(Ordering::Relaxed) == generation) {
                        this.spawn_report_play(id, generation);
                    }
                    // Started from YouTube: look for a hi-res copy in the background, and
                    // swap it in place if one answers while the song is still the one wanted.
                    if let Some((this, id, Some(track))) = upgrade.filter(|_| audio.status.wanted_gen.load(Ordering::Relaxed) == generation) {
                        let rt = this.rt.clone();
                        rt.spawn(async move {
                            this.try_upgrade_hires(id, generation, track, false).await;
                        });
                    }
                }
                Err(e) => match fallback {
                    Some((this, listed, report)) => {
                        log::warn!("{listed}'s song won't start ({e}); playing the music video");
                        let _ = tx.send(Resp::PlayingAs { generation, listed: listed.clone(), song: None });
                        this.request(Req::Play { video_id: listed, generation, at, report, song_of: None, song: None, track: None });
                        wake();
                    }
                    None => {
                        let (msg, offer_backup_at) = match shared2.failure() {
                            Some(failure) => (failure.reason, failure.offer_backup.then_some(at)),
                            None => (format!("decode: {e}"), None),
                        };
                        let _ = tx.send(Resp::PlayError { generation, msg, offer_backup_at });
                        wake();
                    }
                },
            }
        });
        Ok(())
    }

}
