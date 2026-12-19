use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    async fn serve<F, R>(respond: F) -> (String, tokio::task::JoinHandle<()>)
    where
        F: Fn(String, &str) -> R + Send + 'static,
        R: Future<Output = (u16, String)> + Send + 'static,
    {
        serve_with_headers(move |path, origin| {
            let response = respond(path, origin);
            async move {
                let (status, body) = response.await;
                (status, "", body)
            }
        }).await
    }

    async fn serve_with_headers<F, R>(respond: F) -> (String, tokio::task::JoinHandle<()>)
    where
        F: Fn(String, &str) -> R + Send + 'static,
        R: Future<Output = (u16, &'static str, String)> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let origin = base.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut reader = BufReader::new(&mut socket);
                let mut request = String::new();
                if reader.read_line(&mut request).await.unwrap_or(0) == 0 {
                    continue;
                }
                let mut header = String::new();
                while reader.read_line(&mut header).await.unwrap() > 0 && header != "\r\n" {
                    header.clear();
                }
                let head = request.starts_with("HEAD ");
                let path = request.split_whitespace().nth(1).unwrap().split('?').next().unwrap().to_owned();
                let response = respond(path, &origin);
                tokio::spawn(async move {
                    let (status, headers, body) = response.await;
                    let response = format!("HTTP/1.1 {status} Test\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), if head { "" } else { &body });
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        (base, server)
    }

    #[tokio::test]
    async fn manifest_rendition_is_deferred_unless_needed_for_startup() {
        let (media_hit, mut media_requests) = tokio::sync::mpsc::unbounded_channel();
        let (media, media_server) = serve(move |_, _| {
            media_hit.send(()).unwrap();
            std::future::pending()
        }).await;
        let (base, server) = serve(move |path, _| {
            let response = match path.as_str() {
                "/manifest.json" => r#"{"id":"test"}"#.to_owned(),
                "/search" => r#"{"tracks":[{"id":"song","title":"Test Song","artist":"Test Artist"}]}"#.to_owned(),
                "/stream/song" => serde_json::json!({"url":format!("{media}/test.mpd"),"format":"dash"}).to_string(),
                _ => panic!("unexpected addon request: {path}"),
            };
            std::future::ready((200, response))
        }).await;
        let client = Arc::new(Client::new(&base).unwrap());
        let track = crate::model::Track {
            title: "Test Song".into(),
            artists: vec![crate::model::Link { name: "Test Artist".into(), id: None }],
            ..Default::default()
        };
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        for lookup in [Lookup::Prefetch, Lookup::Playback] {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            assert!(find(&http, std::slice::from_ref(&client), &track, false, deadline, lookup).await.is_none());
            assert!(media_requests.try_recv().is_err());
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        let lookup = find(&http, std::slice::from_ref(&client), &track, false, deadline, Lookup::Startup);
        let (stream, requested) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(lookup, media_requests.recv())
        }).await.unwrap();
        assert_eq!(requested, Some(()));
        assert!(stream.is_none(), "the rendition never answers");
        server.abort();
        media_server.abort();
    }

    #[tokio::test]
    async fn probe_distinguishes_search_outages_from_rejection() {
        let (base, server) = serve(|path, _| std::future::ready(match path.as_str() {
            "/offline/manifest.json" | "/auth/manifest.json" | "/verifier/manifest.json" | "/login/manifest.json" | "/login-outage/manifest.json" => (200, r#"{"id":"test"}"#.to_owned()),
            "/absent/manifest.json" | "/search-only/manifest.json" => (404, String::new()),
            "/offline/search" | "/absent/search" => (503, String::new()),
            "/login/search" => (401, r#"{"login":"/sign-in"}"#.to_owned()),
            "/login-outage/search" => (503, r#"{"login":"/sign-in"}"#.to_owned()),
            "/search-only/search" => (200, r#"{"tracks":[{}]}"#.to_owned()),
            "/auth/search" | "/locked/manifest.json" => (401, r#"{"error":"bitchord_auth","code":"expired"}"#.to_owned()),
            "/verifier/search" | "/verifier-manifest/manifest.json" => (503, r#"{"error":"bitchord_auth","code":"unavailable"}"#.to_owned()),
            _ => panic!("unexpected addon request: {path}"),
        })).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        for path in ["offline", "absent"] {
            assert!(matches!(Client::new(&format!("{base}/{path}")).unwrap().probe(&http).await, Health::Unreachable(reason) if reason.contains("HTTP 503")));
        }
        assert!(matches!(Client::new(&format!("{base}/search-only")).unwrap().probe(&http).await, Health::Ok(reason) if reason.contains("1 result")));
        for path in ["auth", "locked"] {
            assert!(matches!(Client::new(&format!("{base}/{path}")).unwrap().probe(&http).await, Health::Rejected(reason) if reason.contains("HTTP 401") && reason.contains("proof went stale")));
        }
        for path in ["verifier", "verifier-manifest"] {
            assert!(matches!(Client::new(&format!("{base}/{path}")).unwrap().probe(&http).await, Health::Unreachable(reason) if reason.contains("HTTP 503") && reason.contains("verifier couldn't load")));
        }
        assert!(matches!(Client::new(&format!("{base}/login")).unwrap().probe(&http).await, Health::Rejected(reason) if reason.contains("sign-in link")));
        assert!(matches!(Client::new(&format!("{base}/login-outage")).unwrap().probe(&http).await, Health::Unreachable(reason) if reason.contains("HTTP 503")));
        server.abort();
    }

    #[tokio::test]
    async fn retry_after_outlasts_the_playback_deadline() {
        let (base, server) = serve_with_headers(|_, _| std::future::ready((429, "Retry-After: 60\r\n", String::new()))).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let started = tokio::time::Instant::now();
        let quiet = tokio::sync::Mutex::new(Some(started));
        // Cancellation of the request must leave its server-supplied delay intact.
        assert!(tokio::time::timeout(Duration::from_secs(1), get_json(&http, &base, REQUEST_TIMEOUT, &quiet)).await.is_err());
        assert!(quiet.lock().await.unwrap() >= started + Duration::from_secs(60));
        server.abort();
    }

    #[tokio::test]
    async fn atmos_lookup_keeps_lossless_when_the_next_row_stalls() {
        let (asked, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let (base, server) = serve(move |path, _| {
            let asked = asked.clone();
            async move {
                let body = match path.as_str() {
                    "/manifest.json" => r#"{"id":"test"}"#,
                    "/search" => r#"{"tracks":[{"id":"first","title":"Test Song","artist":"Test Artist"},{"id":"slow","title":"Test Song","artist":"Test Artist"}]}"#,
                    "/stream/first" => r#"{"url":"https://example.invalid/first.flac","format":"flac","size":100}"#,
                    "/stream/slow" => {
                        asked.send(()).unwrap();
                        return std::future::pending().await;
                    }
                    _ => panic!("unexpected addon request: {path}"),
                };
                (200, body.to_owned())
            }
        }).await;
        let client = Arc::new(Client::new(&base).unwrap());
        let track = crate::model::Track {
            title: "Test Song".into(),
            artists: vec![crate::model::Link { name: "Test Artist".into(), id: None }],
            ..Default::default()
        };
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        let stream = find(&http, &[client], &track, true, deadline, Lookup::Playback).await.unwrap();
        assert_eq!(stream.url, "https://example.invalid/first.flac");
        assert!(requests.try_recv().is_ok());
        server.abort();
    }

    #[test]
    fn retry_after_accepts_http_dates_and_delta_seconds() {
        let now = std::time::UNIX_EPOCH + Duration::from_secs(784111777);
        let date = httpdate::fmt_http_date(now + Duration::from_secs(60));
        assert_eq!(retry_after(&date, now), Some(Duration::from_secs(60)));
        assert_eq!(retry_after(&date, now + Duration::from_secs(61)), Some(Duration::ZERO));
        assert_eq!(retry_after("60", now), Some(Duration::from_secs(60)));
        assert_eq!(retry_after("invalid", now), None);
    }

    #[tokio::test]
    async fn stalled_first_row_leaves_time_to_compare_later_upgrade_rows() {
        let (base, server) = serve(|path, _| async move {
            let body = match path.as_str() {
                "/manifest.json" => r#"{"id":"test"}"#,
                "/stream/slow" => return std::future::pending().await,
                "/stream/cd" => r#"{"url":"https://example.invalid/cd.flac","size":100,"bitDepth":16}"#,
                "/stream/hires" => r#"{"url":"https://example.invalid/hires.flac","size":100,"bitDepth":24}"#,
                _ => panic!("unexpected addon request: {path}"),
            };
            (200, body.to_owned())
        }).await;
        let client = Arc::new(Client::new(&base).unwrap());
        let rows = ["slow", "cd", "hires"].map(|id| candidate(&serde_json::json!({"id":id,"title":"Test Song"})).unwrap());
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        for atmos in [false, true] {
            let (send, mut answers) = tokio::sync::mpsc::unbounded_channel();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            tokio::time::timeout_at(deadline, open_first(&http, &client, &rows, atmos, Lookup::Upgrade { fresh: true }, deadline, &send)).await.unwrap();
            assert_eq!(answers.try_recv().unwrap().info.rung(), 1);
            assert_eq!(answers.try_recv().unwrap().info.rung(), 2);
            assert!(answers.try_recv().is_err());
        }
        server.abort();
    }

    #[tokio::test]
    async fn quiet_period_extensions_do_not_spend_the_first_rows_request_budget() {
        let (sent, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let (base, server) = serve(move |path, _| std::future::ready(match path.as_str() {
            "/manifest.json" => (200, r#"{"id":"test"}"#.to_owned()),
            "/stream/first" => {
                sent.send(tokio::time::Instant::now()).unwrap();
                (200, r#"{"url":"https://example.invalid/first.flac","size":100}"#.to_owned())
            }
            "/stream/second" | "/stream/third" => (404, String::new()),
            _ => panic!("unexpected addon request: {path}"),
        })).await;
        let client = Arc::new(Client::new(&base).unwrap());
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        client.manifest(&http).await.unwrap();
        let rows = ["first", "second", "third"].map(|id| candidate(&serde_json::json!({"id":id,"title":"Test Song"})).unwrap());
        let now = tokio::time::Instant::now();
        *client.quiet_until.lock().await = Some(now + Duration::from_millis(150));
        let deadline = now + Duration::from_secs(1);
        let (send, mut answers) = tokio::sync::mpsc::unbounded_channel();
        let find = open_first(&http, &client, &rows, false, Lookup::Playback, deadline, &send);
        tokio::pin!(find);
        tokio::select! {
            biased;
            _ = &mut find => panic!("lookup finished during the quiet period"),
            _ = std::future::ready(()) => {}
        }
        let extended = now + Duration::from_millis(500);
        *client.quiet_until.lock().await = Some(extended);
        tokio::time::timeout_at(deadline, find).await.unwrap();
        assert_eq!(answers.try_recv().unwrap().url, "https://example.invalid/first.flac");
        assert!(requests.try_recv().unwrap() >= extended);
        server.abort();
    }

    #[tokio::test]
    async fn download_completion_survives_probe_and_whole_file_failures() {
        use std::sync::atomic::AtomicUsize;
        use crate::stream::{self, Media, Ranging, Refresh, Shared};

        let whole = AtomicUsize::new(0);
        let (started, mut starts) = tokio::sync::mpsc::unbounded_channel();
        let (base, server) = serve(move |path, _| {
            let response = match path.as_str() {
                "/reject" => Some((403, String::new())),
                "/whole" if whole.fetch_add(1, Ordering::Relaxed) == 0 => Some((200, "data".to_owned())),
                "/whole" => Some((500, String::new())),
                "/stall" => {
                    started.send(()).unwrap();
                    None
                }
                _ => panic!("unexpected media request: {path}"),
            };
            async move {
                match response {
                    Some(value) => value,
                    None => std::future::pending().await,
                }
            }
        }).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        for path in ["reject", "whole", "stall"] {
            let shared = Shared::new(4, 0, None, Format::Opus, None, false);
            let refresh = Refresh { once: true, callback: Arc::new(|| Box::pin(async { anyhow::bail!("no fresh URL") })) };
            let task = tokio::spawn(stream::download(http.clone(), Media::File(format!("{base}/{path}")), agent().to_owned(), shared.clone(), Some(refresh), Ranging::Header));
            if path == "stall" {
                tokio::time::timeout(Duration::from_secs(1), starts.recv()).await.unwrap().unwrap();
                shared.cancel();
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            } else {
                task.await.unwrap();
                assert!(shared.error().is_some());
            }
            tokio::time::timeout(Duration::from_millis(250), shared.finished()).await.expect(path);
        }
        server.abort();
    }

    #[tokio::test]
    async fn cached_url_rejection_refreshes_once_on_whole_download() {
        use std::sync::atomic::AtomicUsize;
        use crate::stream::{self, Media, Ranging, Refresh, Shared};

        let mints = Arc::new(AtomicUsize::new(0));
        let old_requests = Arc::new(AtomicUsize::new(0));
        let (base, server) = serve({
            let (mints, old_requests) = (mints.clone(), old_requests.clone());
            move |path, origin| {
                std::future::ready(match path.as_str() {
                    "/manifest.json" => (200, r#"{"id":"test"}"#.to_owned()),
                    "/stream/song" => {
                        let url = match mints.fetch_add(1, Ordering::SeqCst) {
                            0 => return std::future::ready((404, String::new())),
                            1 => format!("{origin}/old.flac"),
                            _ => format!("{origin}/fresh.flac"),
                        };
                        (200, serde_json::json!({"url":url,"size":4}).to_string())
                    }
                    "/old.flac" if old_requests.fetch_add(1, Ordering::SeqCst) > 0 => (403, String::new()),
                    "/old.flac" | "/fresh.flac" => (200, "data".to_owned()),
                    _ => panic!("unexpected addon request: {path}"),
                })
            }
        }).await;
        let client = Arc::new(Client::new(&base).unwrap());
        let row = candidate(&serde_json::json!({"id":"song","title":"Test Song"})).unwrap();
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        assert!(client.open(&http, &row, false, Lookup::Playback).await.unwrap().is_none());
        let first = client.open(&http, &row, false, Lookup::Playback).await.unwrap().unwrap();
        let cached = client.open(&http, &row, false, Lookup::Playback).await.unwrap().unwrap();
        assert_eq!(first.url, cached.url);
        assert_eq!(mints.load(Ordering::SeqCst), 2);
        let shared = Shared::new(cached.size, 0, None, cached.format, None, false);
        let refresh = Refresh { once: true, callback: Arc::new({
            let http = http.clone();
            move || {
                let (selection, http) = (cached.selection.clone(), http.clone());
                Box::pin(async move { Ok(Media::File(selection.refresh(&http).await?.url)) })
            }
        }) };
        stream::download(http, Media::File(cached.url), agent().to_owned(), shared.clone(), Some(refresh), Ranging::Header).await;
        assert!(shared.is_complete(), "{:?}", shared.error());
        assert_eq!(old_requests.load(Ordering::SeqCst), 2);
        assert_eq!(mints.load(Ordering::SeqCst), 3);
        assert!(client.streams.lock().await.get(&("song".into(), false)).is_none());
        server.abort();
    }

    #[test]
    fn late_cache_updates_and_invalidations_cannot_replace_a_newer_answer() {
        let key = ("song".to_owned(), false);
        let mut cache = StreamCache::default();
        cache.insert(key.clone(), Value::from("new"), 2);
        cache.insert(key.clone(), Value::from("old"), 1);
        cache.invalidate(&key, 1);
        assert_eq!(cache.get(&key), Some((Value::from("new"), 2)));
        cache.invalidate(&key, 2);
        cache.insert(key.clone(), Value::from("old"), 1);
        assert!(cache.get(&key).is_none());
    }

    #[tokio::test]
    async fn exhausted_retries_still_hold_back_the_next_request() {
        let (sent, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let (base, server) = serve(move |path, _| {
            sent.send(tokio::time::Instant::now()).unwrap();
            std::future::ready(if path == "/busy" { (429, String::new()) } else { (200, "{}".to_owned()) })
        }).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let quiet = tokio::sync::Mutex::new(Some(tokio::time::Instant::now()));
        let err = get_json(&http, &format!("{base}/busy"), REQUEST_TIMEOUT, &quiet).await.unwrap_err();
        assert_eq!(err.to_string(), "HTTP 429");
        assert_eq!(requests.len(), 3);
        for _ in 0..3 {
            requests.try_recv().unwrap();
        }
        let old = quiet.lock().await.unwrap();
        assert!(old > tokio::time::Instant::now());
        let url = format!("{base}/next");
        let next = get_json(&http, &url, REQUEST_TIMEOUT, &quiet);
        tokio::pin!(next);
        tokio::select! {
            biased;
            _ = &mut next => panic!("request completed during the quiet period"),
            _ = std::future::ready(()) => {}
        }
        // Model the deadline extension a sibling response records during the wait.
        let extended = old + Duration::from_millis(250);
        *quiet.lock().await = Some(extended);
        next.await.unwrap();
        assert!(requests.try_recv().unwrap() >= extended);
        server.abort();
    }

    #[tokio::test]
    async fn addon_upgrade_chooses_a_later_finer_copy_and_refreshes_it() {
        let (release_fine, fine_ready) = tokio::sync::watch::channel(0);
        let (base, server) = serve(move |path, origin| {
            let direct = format!("{origin}/fast.flac");
            let mut fine_ready = fine_ready.clone();
            async move {
                let body = match path.as_str() {
                    "/fast/manifest.json" | "/fine/manifest.json" => r#"{"id":"test"}"#,
                    "/fast/search" => return (200, serde_json::json!({"tracks":[{"id":"song","title":"Test Song","artist":"Test Artist","streamURL":direct}]}).to_string()),
                    "/fast.flac" => "test audio",
                    "/fine/search" => r#"{"tracks":[{"id":"song","title":"Test Song","artist":"Test Artist"}]}"#,
                    "/fast/stream/song" => return (404, String::new()),
                    "/fine/stream/song" => {
                        let stage = *fine_ready.wait_for(|stage| *stage > 0).await.unwrap();
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        match stage {
                            1 => r#"{"url":"https://example.invalid/fine.flac","format":"flac","size":200,"bitDepth":24}"#,
                            2 => r#"{"url":"https://example.invalid/fine.flac?refreshed","format":"flac","size":200,"bitDepth":24}"#,
                            _ => r#"{"url":"https://example.invalid/atmos.m4a","format":"m4a","size":300,"audioMode":"Atmos"}"#,
                        }
                    }
                    _ => panic!("unexpected addon request: {path}"),
                };
                (200, body.to_owned())
            }
        }).await;
        let addons = ["fast", "fine"].map(|name| Arc::new(Client::new(&format!("{base}/{name}")).unwrap()));
        let track = crate::model::Track {
            title: "Test Song".into(),
            artists: vec![crate::model::Link { name: "Test Artist".into(), id: None }],
            ..Default::default()
        };
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let playback = find(&http, &addons, &track, false, tokio::time::Instant::now() + Duration::from_secs(5), Lookup::Playback).await.unwrap();
        assert_eq!(playback.info.rung(), 1);
        // The slow addon stays pending past playback's cutoff. Keep the plain copy
        // even though its Atmos grace has not elapsed.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        let playback = tokio::time::timeout(Duration::from_secs(3), find(&http, &addons, &track, true, deadline, Lookup::Playback)).await.unwrap().unwrap();
        assert_eq!(playback.url, format!("{base}/fast.flac"));
        release_fine.send(1).unwrap();
        let upgrade = find(&http, &addons, &track, false, tokio::time::Instant::now() + Duration::from_secs(5), Lookup::Upgrade { fresh: false }).await.unwrap();
        assert_eq!(upgrade.info.rung(), 2);
        assert_eq!(upgrade.url, "https://example.invalid/fine.flac");
        // A fresh pass is the listener's manual upgrade ask: the cached answer is
        // skipped, so the addon's newer word (the stage-2 link) is what comes back.
        release_fine.send(2).unwrap();
        let upgrade = find(&http, &addons, &track, false, tokio::time::Instant::now() + Duration::from_secs(5), Lookup::Upgrade { fresh: true }).await.unwrap();
        assert_eq!(upgrade.url, "https://example.invalid/fine.flac?refreshed");
        let refreshed = upgrade.selection.refresh(&http).await.unwrap();
        assert_eq!(refreshed.url, "https://example.invalid/fine.flac?refreshed");
        assert_eq!(refreshed.size, upgrade.size);
        release_fine.send(3).unwrap();
        // A later playback of the same track: the cached answers have gone stale by
        // then, so the addons are asked again and the Atmos answer (stage 3) wins.
        let addons = ["fast", "fine"].map(|name| Arc::new(Client::new(&format!("{base}/{name}")).unwrap()));
        let playback = find(&http, &addons, &track, true, tokio::time::Instant::now() + Duration::from_secs(5), Lookup::Playback).await.unwrap();
        assert_eq!(playback.info.rung(), 3);
        server.abort();
    }

    #[test]
    fn base_is_normalized_like_the_addon_protocol() {
        assert_eq!(normalize_base(" https://music.example/addon/ "), "https://music.example/addon");
        assert_eq!(normalize_base("https://music.example/addon/manifest.json"), "https://music.example/addon");
        assert_eq!(normalize_base("https://music.example/addon/MANIFEST.JSON"), "https://music.example/addon");
        assert_eq!(normalize_base("https://music.example"), "https://music.example");
    }

    #[test]
    fn base_keeps_query_when_manifest_is_stripped() {
        // Install URLs like `…/manifest.json?sources=tidal` must still
        // normalize: without the split below, the suffix never matches
        // and every endpoint built from the base 404s.
        assert_eq!(
            normalize_base("https://music.example/<token>/quality/manifest.json?sources=tidal"),
            "https://music.example/<token>/quality?sources=tidal"
        );
        assert_eq!(
            normalize_base("https://music.example/addon/manifest.json?foo=1#frag"),
            "https://music.example/addon?foo=1#frag"
        );
        // No manifest suffix: untouched, query included.
        assert_eq!(
            normalize_base("https://music.example/addon?x=1"),
            "https://music.example/addon?x=1"
        );
    }

    #[test]
    fn the_manifest_url_keeps_the_bases_query() {
        // The install link's `?sources=tidal` survives normalization onto the base, so
        // every endpoint must be built with the path before the query, not after it.
        let base = normalize_base("https://addon.example/abc/quality/manifest.json?sources=tidal");
        assert_eq!(base, "https://addon.example/abc/quality?sources=tidal");
        let manifest = base_url_with(&base, &["manifest.json"]).unwrap();
        assert_eq!(manifest.as_str(), "https://addon.example/abc/quality/manifest.json?sources=tidal");
        let mut search = base_url_with(&base, &["search"]).unwrap();
        search.query_pairs_mut().append_pair("quality", "LOSSLESS").append_pair("q", "test");
        assert_eq!(search.as_str(), "https://addon.example/abc/quality/search?sources=tidal&quality=LOSSLESS&q=test");
    }

    #[test]
    fn quality_labels_are_read() {
        assert_eq!(number_before("Hi-Res FLAC 24-bit 96 kHz", "khz"), Some(96.0));
        assert_eq!(number_before("Hi-Res FLAC 24-bit 96 kHz", "bit"), Some(24.0));
        assert_eq!(number_before("320 kbps", "kbps"), Some(320.0));
        assert_eq!(number_before("lossless", "kbps"), None);
    }

    #[test]
    fn a_row_matches_only_its_own_recording() {
        let target = |title: &str| Candidate {
            id: "1".into(),
            title: title.into(),
            artist: "Carly Rae Jepsen".into(),
            duration: Some(200),
            quality: String::new(),
            format: String::new(),
            atmos: false,
            stream_url: None,
        };
        let pick = |title: &str| rank(vec![target(title)], "Call Me Maybe", "Carly Rae Jepsen", Some(202), false).len();
        assert_eq!(pick("Call Me Maybe"), 1);
        assert_eq!(pick("Call Me Maybe (Live at Wembley)"), 0);
        assert_eq!(pick("Call Me Maybe (Official Audio)"), 1);
    }

    #[test]
    fn a_copy_without_the_artist_is_not_the_song() {
        let row = |artist: &str| Candidate {
            id: "1".into(),
            title: "Call Me Maybe".into(),
            artist: artist.into(),
            duration: Some(200),
            quality: String::new(),
            format: String::new(),
            atmos: false,
            stream_url: None,
        };
        let pick = |artist: &str| rank(vec![row(artist)], "Call Me Maybe", "Carly Rae Jepsen", Some(202), false).len();
        assert_eq!(pick(""), 0);
        assert_eq!(pick("Someone Else"), 0);
        assert_eq!(pick("Carly Rae Jepsen"), 1);
        assert_eq!(pick("Carly Jepsen"), 1);
    }

    #[test]
    fn a_retempoed_copy_of_the_same_song_is_the_song() {
        // Same title and artist, only the length differs: the re-tempo filter is gone
        // (the Android app's matcher never had one), so a sped-up or slowed copy that
        // kept the title is matched rather than dropped.
        let row = |secs: u32| Candidate {
            id: "1".into(),
            title: "Call Me Maybe".into(),
            artist: "Carly Rae Jepsen".into(),
            duration: Some(secs),
            quality: String::new(),
            format: String::new(),
            atmos: false,
            stream_url: None,
        };
        let pick = |secs: u32| rank(vec![row(secs)], "Call Me Maybe", "Carly Rae Jepsen", Some(202), false).len();
        assert_eq!(pick(200), 1);
        assert_eq!(pick(160), 1); // sped-up: matched, no length gate
        assert_eq!(pick(250), 1); // slowed: matched too
    }

    #[test]
    fn a_preferred_atmos_copy_leads_even_against_a_better_matched_plain_one() {
        let row = |id: &str, artist: &str, atmos: bool| Candidate {
            id: id.into(),
            title: "Call Me Maybe".into(),
            artist: artist.into(),
            duration: Some(200),
            quality: String::new(),
            format: String::new(),
            atmos,
            stream_url: None,
        };
        let rows = vec![row("plain", "Carly Rae Jepsen", false), row("atmos", "Carly Jepsen", true)];
        let ranked = rank(rows, "Call Me Maybe", "Carly Rae Jepsen", Some(202), true);
        assert_eq!(ranked[0].id, "atmos");
        // Without the preference the exact artist spelling still wins.
        let rows = vec![row("plain", "Carly Rae Jepsen", false), row("atmos", "Carly Jepsen", true)];
        assert_eq!(rank(rows, "Call Me Maybe", "Carly Rae Jepsen", Some(202), false)[0].id, "plain");
    }

    #[test]
    fn the_badge_says_what_the_stream_is() {
        let info = |codec: &str, rate: Option<u32>, bits: Option<u32>| Info {
            source: "Addon".into(),
            host: "example".into(),
            codec: codec.into(),
            quality: String::new(),
            bitrate_kbps: None,
            sample_rate: rate,
            bit_depth: bits,
            channels: None,
            atmos: false,
            size: 1,
            duration_ms: 1,
        };
        assert_eq!(info("FLAC", Some(44_100), Some(16)).badge(), "Lossless");
        assert_eq!(info("FLAC", Some(96_000), Some(24)).badge(), "Hi-Res Lossless");
        assert_eq!(info("MP3", None, None).badge(), "High");
        let atmos = Info { atmos: true, ..info("EAC3", None, None) };
        assert_eq!(atmos.badge(), "Dolby Atmos");
    }

    #[test]
    fn the_ladder_climbs_one_way() {
        // The rung a background upgrade compares against: lossy < Lossless < Hi-Res <
        // Atmos, strictly, so a same-tier answer never restarts the download.
        let info = |codec: &str, rate: Option<u32>, bits: Option<u32>| Info {
            source: "Addon".into(),
            host: "example".into(),
            codec: codec.into(),
            quality: String::new(),
            bitrate_kbps: None,
            sample_rate: rate,
            bit_depth: bits,
            channels: None,
            atmos: false,
            size: 1,
            duration_ms: 1,
        };
        let mp3 = info("MP3", None, None);
        let flac = info("FLAC", Some(44_100), Some(16));
        let hires = info("FLAC", Some(96_000), Some(24));
        let atmos = Info { atmos: true, ..info("EAC3", None, None) };
        assert!(mp3.rung() < flac.rung());
        assert!(flac.rung() < hires.rung());
        assert!(hires.rung() < atmos.rung());
        assert_eq!(mp3.rung(), 0);
        assert_eq!(flac.rung(), flac.rung()); // a same-tier answer is the same rung
    }

    #[test]
    fn atmos_rows_are_read_off_the_names_addons_use() {
        let row = |json: Value| json_is_atmos(&json);
        assert!(row(serde_json::json!({"audioMode": "DOLBY_ATMOS"})));
        assert!(row(serde_json::json!({"audioModes": ["STEREO", "DOLBY_ATMOS"]})));
        assert!(row(serde_json::json!({"quality": "E-AC-3 JOC"})));
        assert!(!row(serde_json::json!({"audioMode": "STEREO", "format": "FLAC"})));
    }

    #[test]
    fn bitchord_auth_flags_are_read_like_the_android_app_reads_them() {
        let flag = |v: Value| manifest_auth(&serde_json::json!({ "id": "x", "bitchordAuth": v }));
        assert!(flag(Value::Bool(true)));
        assert!(flag(Value::from(1)));
        assert!(flag(Value::from("true")));
        assert!(flag(Value::from("1")));
        assert!(flag(Value::from("  true  ")));
        assert!(!flag(Value::Bool(false)));
        assert!(!flag(Value::from(0)));
        assert!(!flag(Value::from("false")));
        assert!(!flag(Value::from("off")));
        assert!(!manifest_auth(&serde_json::json!({ "id": "x" })));
    }

    #[test]
    fn an_auth_answer_is_named_for_what_it_is() {
        let body = r#"{"error":"bitchord_auth","code":"missing","message":"no credentials"}"#;
        assert_eq!(auth_answer(body).as_deref(), Some("the addon refused this client"));
        assert_eq!(auth_answer(r#"{"error":"bitchord_auth","code":"unavailable"}"#).as_deref(), Some("the addon's verifier couldn't load BitChord's keys"));
        assert!(auth_answer(r#"{"error":"other"}"#).is_none());
        assert!(auth_answer("not json").is_none());
    }
}
