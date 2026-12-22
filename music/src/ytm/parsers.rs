use super::*;

pub async fn song(api: &Api, video_id: &str, auth: bool) -> anyhow::Result<Option<Track>> {
    let body = json!({"videoId": video_id, "isAudioOnly": true, "enablePersistentPlaylistPanel": true});
    let v = api.call("next", body, auth).await?;
    let panel = &v["contents"]["singleColumnMusicWatchNextResultsRenderer"]["tabbedRenderer"]["watchNextTabbedResultsRenderer"]["tabs"][0]
        ["tabRenderer"]["content"]["musicQueueRenderer"]["content"]["playlistPanelRenderer"];
    Ok(panel_track(panel, video_id))
}

pub(super) fn panel_track(panel: &Value, video_id: &str) -> Option<Track> {
    panel_page(panel).0.into_iter().find_map(|(t, _)| (t.id == video_id).then_some(t))
}

/// The page a music.youtube.com address stands for: an artist's `@handle`, an album's list.
pub async fn resolve(api: &Api, url: &str) -> anyhow::Result<Option<Target>> {
    let v = api.call("navigation/resolve_url", json!({ "url": url }), false).await?;
    Ok(v["endpoint"]["browseEndpoint"]["browseId"].as_str().and_then(crate::link::page))
}

/// The queue YouTube Music keeps for the account across devices: what the phone (or
/// the web player) last played, the way music.youtube.com picks it up when it opens.
/// Only Premium accounts have one; others get `None`.
pub async fn server_queue(api: &Api) -> anyhow::Result<Option<ServerQueue>> {
    let body = json!({"watchNextType": "WATCH_NEXT_TYPE_GET_QUEUE", "queueContextParams": "", "enablePersistentPlaylistPanel": true, "isAudioOnly": true});
    let v = api.call_signed_in("next", body).await?;
    Ok(parse_server_queue(&v))
}

pub struct ServerQueue {
    pub tracks: Vec<Track>,
    /// The song that was playing.
    pub index: usize,
    /// When it was last listened to, in unix seconds (0 if YouTube didn't say).
    pub watched_at: u64,
}

pub(super) fn parse_server_queue(v: &Value) -> Option<ServerQueue> {
    let queue = &v["contents"]["singleColumnMusicWatchNextResultsRenderer"]["tabbedRenderer"]["watchNextTabbedResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["musicQueueRenderer"];
    let (mut tracks, mut index) = (Vec::new(), None);
    for i in arr(&queue["content"]["playlistPanelRenderer"]["contents"]) {
        let wrapped = &i["playlistPanelVideoWrapperRenderer"]["primaryRenderer"]["playlistPanelVideoRenderer"];
        let r = if wrapped.is_null() { &i["playlistPanelVideoRenderer"] } else { wrapped };
        let Some(t) = panel_item(r) else { continue };
        if r["selected"].as_bool() == Some(true) {
            index = Some(tracks.len());
        }
        tracks.push(t);
    }
    let watched_at = queue["musicQueueConfig"]["musicQueueRestorationInfo"]["lastWatchTimestamp"]["seconds"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
    Some(ServerQueue { index: index?, tracks, watched_at })
}

/// A radio page's tracks, each with whether it's a video (`is_video`).
pub(super) fn panel_page(panel: &Value) -> (Vec<(Track, bool)>, Option<String>) {
    let tracks = arr(&panel["contents"])
        .iter()
        .filter_map(|i| {
            let wrapped = &i["playlistPanelVideoWrapperRenderer"]["primaryRenderer"]["playlistPanelVideoRenderer"];
            let r = if wrapped.is_null() { &i["playlistPanelVideoRenderer"] } else { wrapped };
            Some((panel_item(r)?, is_video(r)))
        })
        .collect();
    let token = panel["continuations"][0]["nextRadioContinuationData"]["continuation"]
        .as_str()
        .or_else(|| panel["continuations"][0]["nextContinuationData"]["continuation"].as_str())
        .map(str::to_owned);
    (tracks, token)
}

/// Extracts the automix radio `(playlistId, params)` from `automixPreviewVideoRenderer`
/// when `next` returns only the current track plus an automix entry.
pub(super) fn panel_automix(panel: &Value) -> Option<(String, Option<String>)> {
    arr(&panel["contents"]).iter().find_map(|i| {
        let ep = &i["automixPreviewVideoRenderer"]["content"]["automixPlaylistVideoRenderer"]
            ["navigationEndpoint"]["watchPlaylistEndpoint"];
        let playlist_id = ep["playlistId"].as_str().filter(|s| !s.is_empty())?.to_owned();
        let params = ep["params"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        Some((playlist_id, params))
    })
}

pub struct Charts {
    /// Most played songs, when the chart page has a songs shelf.
    pub top: Vec<Track>,
    pub playlists: Vec<Card>,
    /// Channel IDs of the chart's top artists.
    pub artists: Vec<String>,
}

/// US charts.
pub async fn charts(api: &Api) -> anyhow::Result<Charts> {
    let body = json!({ "browseId": "FEmusic_charts", "params": "sgYPRkVtdXNpY19leHBsb3Jl", "formData": { "selectedValues": ["US"] } });
    Ok(parse_charts(&api.call("browse", body, false).await?))
}

pub(super) fn parse_charts(v: &Value) -> Charts {
    let mut c = Charts { top: Vec::new(), playlists: Vec::new(), artists: Vec::new() };
    let sections = &v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"];
    for s in arr(sections) {
        for i in arr(&s["musicCarouselShelfRenderer"]["contents"]).iter().filter(|i| !is_video(i)) {
            if let Some(card) = two_row(&i["musicTwoRowItemRenderer"]) {
                if matches!(card.target, Target::Playlist(_)) {
                    c.playlists.push(card);
                }
                continue;
            }
            let r = &i["musicResponsiveListItemRenderer"];
            if let Some(Card { target: Target::Artist(id), .. }) = list_card(r) {
                c.artists.push(id);
            } else if c.top.len() < 100
                && let Some(t) = list_item(r)
            {
                c.top.push(t);
            }
        }
    }
    c
}

/// New albums and singles (personalised when signed in).
pub async fn new_albums(api: &Api, auth: bool) -> anyhow::Result<Vec<Card>> {
    let v = api.call("browse", json!({ "browseId": "FEmusic_new_releases_albums" }), auth).await?;
    let sections = &v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"];
    Ok(grid_cards(arr(sections)))
}

pub(super) fn grid_cards(sections: &[Value]) -> Vec<Card> {
    sections
        .iter()
        .flat_map(|s| arr(&s["gridRenderer"]["items"]))
        .filter_map(|i| two_row(&i["musicTwoRowItemRenderer"]))
        .collect()
}

// ------------------------------------------------------------------------ library

/// Saved playlists or albums: a library page, opened with its fixed continuation token
/// (that's how music.youtube.com sorts it by recent activity), then every following page.
pub(super) async fn saved(api: &Api, token: &str) -> anyhow::Result<Vec<Card>> {
    let v = api.call_signed_in("browse", json!({ "continuation": token })).await?;
    let sections = arr(&v["continuationContents"]["sectionListContinuation"]["contents"]);
    let mut cards = grid_cards(sections);
    let mut token = sections.iter().find_map(|s| grid_next(&s["gridRenderer"]));
    for _ in 0..100 {
        let Some(t) = token.take() else { break };
        // A later page failing keeps the pages already loaded.
        let v = match api.call_signed_in("browse", json!({ "continuation": t })).await {
            Ok(v) => v,
            Err(e) => {
                log::warn!("library page: {e}");
                break;
            }
        };
        let (more, next) = grid_continuation(&v);
        if more.is_empty() {
            break;
        }
        cards.extend(more);
        token = next;
    }
    Ok(cards)
}

/// The cards of a grid's next page, and the token for the page after it.
pub(super) fn grid_continuation(v: &Value) -> (Vec<Card>, Option<String>) {
    let items = &v["onResponseReceivedActions"][0]["appendContinuationItemsAction"]["continuationItems"];
    if !items.is_null() {
        return (two_rows(arr(items)), item_token(arr(items)));
    }
    let grid = &v["continuationContents"]["gridContinuation"];
    (two_rows(arr(&grid["items"])), grid_next(grid))
}

/// A grid's next-page token: in its continuations, or as a trailing continuation item.
pub(super) fn grid_next(grid: &Value) -> Option<String> {
    continuation(grid).or_else(|| item_token(arr(&grid["items"])))
}

pub(super) fn two_rows(items: &[Value]) -> Vec<Card> {
    items.iter().filter_map(|i| two_row(&i["musicTwoRowItemRenderer"])).collect()
}

/// The token of a trailing "load more" item.
pub(super) fn item_token(items: &[Value]) -> Option<String> {
    items.iter().find_map(|i| i["continuationItemRenderer"]["continuationEndpoint"]["continuationCommand"]["token"].as_str().map(str::to_owned))
}

pub async fn saved_playlists(api: &Api) -> anyhow::Result<Vec<Card>> {
    saved(api, "4qmFsgIrEhdGRW11c2ljX2xpa2VkX3BsYXlsaXN0cxoQZ2dNR0tnUUlBQkFCb0FZQg%3D%3D").await
}

/// The podcast shows saved to the library, with its own lists (New episodes, Episodes
/// for later) first, as YouTube Music has them.
pub async fn saved_podcasts(api: &Api) -> anyhow::Result<Vec<Card>> {
    let v = api.call_signed_in("browse", json!({ "browseId": "FEmusic_library_non_music_audio_list" })).await?;
    let sections = arr(&v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"]);
    let mut cards = grid_cards(sections);
    let mut token = sections.iter().find_map(|s| grid_next(&s["gridRenderer"]));
    for _ in 0..100 {
        let Some(t) = token.take() else { break };
        let Ok(v) = api.call_signed_in("browse", json!({ "continuation": t })).await else { break };
        let (more, next) = grid_continuation(&v);
        if more.is_empty() {
            break;
        }
        cards.extend(more);
        token = next;
    }
    Ok(cards)
}

pub async fn saved_albums(api: &Api) -> anyhow::Result<Vec<Card>> {
    saved(api, "4qmFsgIoEhRGRW11c2ljX2xpa2VkX2FsYnVtcxoQZ2dNR0tnUUlBQkFCb0FZQg%3D%3D").await
}

/// The artists the account subscribes to, as Library › Artists lists them.
pub async fn subscribed_artists(api: &Api) -> anyhow::Result<Vec<Card>> {
    let v = api.call_signed_in("browse", json!({ "browseId": "FEmusic_library_corpus_artists" })).await?;
    let sections = arr(&v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"]);
    // None subscribed: a message stands where the list would.
    let Some(shelf) = sections.iter().map(|s| &s["musicShelfRenderer"]).find(|s| !s.is_null()) else { return Ok(Vec::new()) };
    let mut cards = list_cards(arr(&shelf["contents"]));
    let mut token = continuation(shelf).or_else(|| item_token(arr(&shelf["contents"])));
    for _ in 0..100 {
        let Some(t) = token.take() else { break };
        // A later page failing keeps the pages already loaded.
        let v = match api.call_signed_in("browse", json!({ "continuation": t })).await {
            Ok(v) => v,
            Err(e) => {
                log::warn!("subscribed artists page: {e}");
                break;
            }
        };
        let (more, next) = shelf_continuation(&v);
        if more.is_empty() {
            break;
        }
        cards.extend(more);
        token = next;
    }
    Ok(cards)
}

/// A following page of a list shelf: its rows, and the token for the page after.
pub(super) fn shelf_continuation(v: &Value) -> (Vec<Card>, Option<String>) {
    let appended = arr(&v["onResponseReceivedActions"][0]["appendContinuationItemsAction"]["continuationItems"]);
    if !appended.is_empty() {
        return (list_cards(appended), item_token(appended));
    }
    let more = &v["continuationContents"]["musicShelfContinuation"];
    (list_cards(arr(&more["contents"])), continuation(more))
}

pub(super) fn list_cards(items: &[Value]) -> Vec<Card> {
    items.iter().filter_map(|i| list_card(&i["musicResponsiveListItemRenderer"])).collect()
}

/// The signed-in account's name and photo, as its account menu shows them (for a brand
/// account, the channel's).
pub async fn account(api: &Api) -> anyhow::Result<(Option<String>, Option<String>)> {
    let v = api.call_signed_in("account/account_menu", json!({})).await?;
    let h = find_key(&v, "activeAccountHeaderRenderer").ok_or_else(|| anyhow::anyhow!("no account header"))?;
    let name = text(&h["accountName"]);
    let photo = arr(&h["accountPhoto"]["thumbnails"]).last().and_then(|t| t["url"].as_str()).map(str::to_owned);
    log::info!("account menu: name {}, photo {}", name.is_some(), photo.is_some());
    Ok((name, photo))
}

/// One of the signed-in Google account's channels: its own, or a brand channel it manages.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub name: String,
    pub handle: Option<String>,
    /// The Google account itself may have no YouTube channel ("No channel" in the
    /// switcher); it still has a library of its own.
    pub has_channel: bool,
    /// `None` for the Google account's own channel.
    pub page_id: Option<String>,
}

/// The channels the app can act as, the Google account's own first, from its account
/// switcher. Asked as the account's own channel, so a brand channel that no longer
/// works can't hide the list.
pub async fn channels(api: &Api) -> anyhow::Result<Vec<Channel>> {
    let v = api.call_as_google_account("account/accounts_list", json!({})).await?;
    let list = parse_channels(&v);
    log::info!("account switcher: {} channel(s)", list.len());
    anyhow::ensure!(!list.is_empty(), "the account switcher listed no channels");
    Ok(list)
}

pub(super) fn parse_channels(v: &Value) -> Vec<Channel> {
    fn items<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
        match v {
            Value::Object(m) => m.iter().for_each(|(k, x)| if k == "accountItem" { out.push(x) } else { items(x, out) }),
            Value::Array(a) => a.iter().for_each(|x| items(x, out)),
            _ => {}
        }
    }
    let plain = |v: &Value| v["simpleText"].as_str().map(str::to_owned).or_else(|| text(v)).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    let mut found = Vec::new();
    items(v, &mut found);
    // (selected, the sign-in the item belongs to, the channel)
    let listed: Vec<(bool, Option<String>, Channel)> = found
        .into_iter()
        .filter_map(|i| {
            let tokens = arr(&i["serviceEndpoint"]["selectActiveIdentityEndpoint"]["supportedTokens"]);
            // "<page>||<manager>" for a brand channel, "<account>||" for an account's own.
            let datasync = tokens.iter().find_map(|t| t["datasyncIdToken"]["datasyncIdToken"].as_str()).and_then(|d| d.split_once("||"));
            let page_id = tokens.iter().find_map(|t| t["pageIdToken"]["pageId"].as_str()).map(str::to_owned);
            let login = datasync.map(|(a, b)| if b.is_empty() { a } else { b }).filter(|l| !l.is_empty()).map(str::to_owned);
            let handle = plain(&i["channelHandle"]).or_else(|| plain(&i["accountByline"]).filter(|b| b.starts_with('@')));
            let has_channel = i["hasChannel"].as_bool().or_else(|| tokens.iter().find_map(|t| t["accountStateToken"]["hasChannel"].as_bool())).unwrap_or(true);
            let channel = Channel { name: plain(&i["accountName"])?, handle, has_channel, page_id };
            Some((i["isSelected"].as_bool().unwrap_or(false), login, channel))
        })
        .collect();
    // Asked as the account's own channel, that's the selected item without a page. Other
    // items without one are other Google accounts signed in in the same browser, which
    // a page id can't act as; brand channels go with the account that manages them.
    // Nothing is guessed: without the selected one there's no list, and a brand channel
    // whose account isn't known is listed only when no other account is.
    let Some(own) = listed.iter().position(|(sel, _, c)| *sel && c.page_id.is_none()) else {
        return Vec::new();
    };
    let login = listed[own].1.clone();
    let alone = listed.iter().filter(|(_, _, c)| c.page_id.is_none()).count() == 1;
    let mut out = vec![listed[own].2.clone()];
    for (_, l, c) in listed {
        let theirs = match (&login, &l) {
            (Some(own), Some(l)) => own == l,
            _ => alone,
        };
        if c.page_id.is_some() && theirs && !out.iter().any(|o| o.page_id == c.page_id) {
            out.push(c);
        }
    }
    out
}

/// The first value under `key`, anywhere in `v`.
pub(super) fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m.get(key).or_else(|| m.values().find_map(|x| find_key(x, key))),
        Value::Array(a) => a.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

/// Recently played, newest first, each song once.
pub async fn history(api: &Api) -> anyhow::Result<Vec<Track>> {
    let v = api.call_signed_in("browse", json!({ "browseId": "FEmusic_history", "params": "oggECgIIAQ%3D%3D" })).await?;
    let sections = &v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"];
    let mut seen = std::collections::HashSet::new();
    Ok(arr(sections)
        .iter()
        .flat_map(|s| arr(&s["musicShelfRenderer"]["contents"]))
        .filter_map(|i| list_item(&i["musicResponsiveListItemRenderer"]))
        .filter(|t| seen.insert(t.id.clone()))
        .collect())
}

/// Songs the account uploaded (Library > Uploads on music.youtube.com).
pub async fn uploads(api: &Api) -> anyhow::Result<Vec<Track>> {
    let v = api.call_signed_in("browse", json!({ "browseId": format!("{UPLOADS}tracks") })).await?;
    let Some(shelf) = upload_shelf(&v) else { return Ok(Vec::new()) };
    let mut tracks = upload_rows(shelf);
    tracks.extend(more_uploads(api, continuation(shelf)).await?);
    Ok(tracks)
}

/// One of your uploaded albums (opened from its songs, or a search of your uploads). Only
/// the account sees it, so it's asked for as the account.
pub(super) async fn upload_album(api: &Api, id: &str) -> anyhow::Result<Collection> {
    let v = api.call_signed_in("browse", json!({ "browseId": id })).await?;
    let (mut a, token) = parse_upload_album(&v, id).ok_or_else(|| anyhow::anyhow!("YouTube Music returned an empty album"))?;
    let link = Link { name: a.title.clone(), id: Some(id.to_owned()) };
    for t in more_uploads(api, token).await? {
        let t = album_song(t, &a.thumbs, &a.artists, &link);
        a.tracks.push(t);
    }
    Ok(a)
}

/// One of your uploads' artists: the page lists your songs by them, as on the website.
pub(super) async fn upload_artist(api: &Api, id: &str) -> anyhow::Result<ArtistPage> {
    let v = api.call_signed_in("browse", json!({ "browseId": id })).await?;
    let (mut page, token) = parse_upload_artist(&v, id).ok_or_else(|| anyhow::anyhow!("YouTube Music returned an empty artist page"))?;
    page.top.extend(more_uploads(api, token).await?);
    Ok(page)
}

/// The songs after `token` on a page of your uploads, up to 20 pages more.
pub(super) async fn more_uploads(api: &Api, mut token: Option<String>) -> anyhow::Result<Vec<Track>> {
    let mut tracks = Vec::new();
    for _ in 0..20 {
        let Some(t) = token.take() else { break };
        let v = api.call_signed_in("browse", json!({ "continuation": t })).await?;
        let more = &v["continuationContents"]["musicShelfContinuation"];
        tracks.extend(upload_rows(more));
        token = continuation(more);
    }
    Ok(tracks)
}

/// The songs shelf of a page of your uploads: Library › Uploads, an uploaded artist's or
/// album's. In one column (as ytmusicapi reads them), or beside the header as other albums now are.
pub(super) fn upload_shelf(v: &Value) -> Option<&Value> {
    let single = arr(&v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"]).iter().flat_map(|t| arr(&t["tabRenderer"]["content"]["sectionListRenderer"]["contents"]));
    let beside = arr(&v["contents"]["twoColumnBrowseResultsRenderer"]["secondaryContents"]["sectionListRenderer"]["contents"]);
    single.chain(beside).map(|c| &c["musicShelfRenderer"]).find(|s| !s.is_null())
}

pub(super) fn upload_rows(shelf: &Value) -> Vec<Track> {
    arr(&shelf["contents"]).iter().filter_map(|i| upload_row(&i["musicResponsiveListItemRenderer"])).collect()
}

/// An uploaded song's row. Some may name the song only in their menu (Play next, Add to
/// queue), which is where ytmusicapi reads it from.
pub(super) fn upload_row(r: &Value) -> Option<Track> {
    list_item(r).or_else(|| {
        let id = arr(&r["menu"]["menuRenderer"]["items"]).iter().find_map(|i| {
            let queued = &i["menuServiceItemRenderer"]["serviceEndpoint"]["queueAddEndpoint"]["queueTarget"]["videoId"];
            queued.as_str().or_else(|| i["menuNavigationItemRenderer"]["navigationEndpoint"]["watchEndpoint"]["videoId"].as_str())
        })?;
        let mut r = r.clone();
        r["playlistItemData"] = json!({ "videoId": id });
        list_item(&r)
    })
}

pub(super) fn is_year(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())
}

/// An uploaded album and the token for more of its songs. Its header is the one albums had
/// before 2024 ("Album • Artist • 2020" under the title), or the one they have now.
pub(super) fn parse_upload_album(v: &Value, id: &str) -> Option<(Collection, Option<String>)> {
    let h = std::iter::once(&v["header"]["musicDetailHeaderRenderer"]).chain(header(&v["contents"]["twoColumnBrowseResultsRenderer"])).find(|h| !h.is_null())?;
    let title = text(&h["title"])?;
    let mut parts = links(&h["subtitle"]);
    let kind = match parts.first() {
        Some(p) if p.id.is_none() && !is_year(&p.name) => parts.remove(0).name,
        _ => "Album".to_owned(),
    };
    let year = parts.iter().position(|p| is_year(&p.name)).map(|i| parts.remove(i).name);
    let strapline = links(&h["straplineTextOne"]);
    let artists = if strapline.is_empty() { parts } else { strapline };
    let names = artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
    let subtitle = [Some(kind), (!names.is_empty()).then_some(names), year].into_iter().flatten().collect::<Vec<_>>().join(" • ");
    let thumb = &h["thumbnail"];
    let thumbs = thumbs(if thumb["croppedSquareThumbnailRenderer"].is_null() { &thumb["musicThumbnailRenderer"] } else { &thumb["croppedSquareThumbnailRenderer"] });
    let link = Link { name: title.clone(), id: Some(id.to_owned()) };
    let shelf = upload_shelf(v);
    let tracks = shelf.map(upload_rows).unwrap_or_default().into_iter().map(|t| album_song(t, &thumbs, &artists, &link)).collect();
    let a = Collection {
        id: id.to_owned(),
        is_album: true,
        // Not one to save to the library: it's in your uploads.
        save_id: None,
        title,
        subtitle,
        artists,
        description: text(&h["description"]).or_else(|| text(&h["description"]["musicDescriptionShelfRenderer"]["description"])),
        thumbs,
        tracks,
        set_ids: Vec::new(),
        count: None,
        owned: false,
        sorts: Vec::new(),
    };
    Some((a, shelf.and_then(continuation)))
}

/// An uploaded artist's page and the token for more of its songs: their name, and your
/// songs by them.
pub(super) fn parse_upload_artist(v: &Value, id: &str) -> Option<(ArtistPage, Option<String>)> {
    let shelf = upload_shelf(v);
    let top = shelf.map(upload_rows).unwrap_or_default();
    // The header's title, or the name the songs give the artist.
    let name = v["header"]
        .as_object()
        .and_then(|h| h.values().find_map(|h| text(&h["title"])))
        .or_else(|| top.iter().flat_map(|t| &t.artists).find(|a| a.id.as_deref() == Some(id)).map(|a| a.name.clone()))
        .or_else(|| top.first()?.artists.first().map(|a| a.name.clone()))?;
    let page = ArtistPage {
        id: id.to_owned(),
        name,
        banner: Vec::new(),
        avatar: Vec::new(),
        subscribers: None,
        subscribed: false,
        channel_id: None,
        asked: std::time::Instant::now(),
        description: None,
        top,
        top_playlist: None,
        albums: Vec::new(),
        library: Vec::new(),
        singles: Vec::new(),
        playlists: Vec::new(),
        similar: Vec::new(),
        videos: Vec::new(),
        albums_more: None,
        singles_more: None,
    };
    Some((page, shelf.and_then(continuation)))
}

// -------------------------------------------------------------------------- edits

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SongRating {
    Like,
    Dislike,
    Indifferent,
}

impl SongRating {
    pub(super) fn from_status(status: &Value) -> Option<Self> {
        match status.as_str()? {
            "DISLIKE" => Some(Self::Dislike),
            "LIKE" => Some(Self::Like),
            "INDIFFERENT" => Some(Self::Indifferent),
            _ => None,
        }
    }
}

/// The signed-in account's current rating of the requested song, if supplied.
pub async fn song_rating(api: &Api, video_id: &str) -> anyhow::Result<Option<SongRating>> {
    let body = json!({"videoId": video_id, "isAudioOnly": true});
    let v = api.call_signed_in("next", body).await?;
    Ok(parse_song_rating(&v, video_id))
}

pub(super) fn parse_song_rating(v: &Value, video_id: &str) -> Option<SongRating> {
    if crate::ytmapi::logged_out(v) {
        return None;
    }
    let overlay = &v["playerOverlays"]["playerOverlayRenderer"];
    // The segmented player buttons use the current song's rating entity.
    if v["currentVideoEndpoint"]["watchEndpoint"]["videoId"].as_str() == Some(video_id)
        && let Some(rating) = arr(&overlay["videoActionBar"]["videoActionBarViewModel"]["buttons"]).iter().find_map(|button| {
            let button = button.get("buttonViewModel").unwrap_or(button);
            let like = &button["segmentedLikeDislikeButtonViewModel"]["likeButtonViewModel"];
            let like = like.get("likeButtonViewModel").unwrap_or(like);
            let entity = &like["likeStatusEntity"];
            let updated = like["likeStatusEntityKey"].as_str().or_else(|| entity["key"].as_str()).and_then(|key| {
                arr(&v["frameworkUpdates"]["entityBatchUpdate"]["mutations"]).iter().rev().find_map(|mutation| {
                    let rating = &mutation["payload"]["likeStatusEntity"];
                    (rating["key"].as_str() == Some(key)).then(|| SongRating::from_status(&rating["likeStatus"])).flatten()
                })
            });
            updated.or_else(|| SongRating::from_status(&entity["likeStatus"]))
        })
    {
        return Some(rating);
    }

    // Older player overlays carry the target and rating directly.
    arr(&overlay["actions"]).iter().find_map(|a| {
        let button = &a["likeButtonRenderer"];
        (button["target"]["videoId"].as_str() == Some(video_id)).then(|| SongRating::from_status(&button["likeStatus"])).flatten()
    })
}

/// Like or un-like a song for the signed-in account.
pub async fn set_like(api: &Api, video_id: &str, like: bool) -> anyhow::Result<()> {
    let endpoint = if like { "like/like" } else { "like/removelike" };
    write(api, endpoint, json!({ "target": { "videoId": video_id } })).await?;
    Ok(())
}

/// Tell YouTube the account played a song, so it lands in watch history (and from
/// there in Recap, recommendations and "Listen again"), the way music.youtube.com does:
/// the signed-in player response carries a stats URL that the web player pings once
/// playback starts. Streams come from other clients, so this asks for the player
/// response only to get that URL. What it returns then reports how much of the song
/// was heard ([`report_watchtime`]), as the web player does while it plays.
///
/// `sts` is the current player's signatureTimestamp. Without it YouTube answers
/// UNPLAYABLE ("The page needs to be reloaded") and leaves the stats URL out.
pub async fn report_play(api: &Api, video_id: &str, sts: Option<u32>) -> anyhow::Result<Watchtime> {
    let player = api.call_signed_in("player", report_play_body(video_id, sts)).await?;
    let tracking = &player["playbackTracking"];
    let url = tracking["videostatsPlaybackUrl"]["baseUrl"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("no playback tracking URL ({})", player["playabilityStatus"]["status"].as_str().unwrap_or("?")))?;
    let cpn = cpn();
    api.get_signed_in(url, &[("ver", "2"), ("c", "WEB_REMIX"), ("cpn", &cpn)]).await?;
    Ok(Watchtime {
        url: tracking["videostatsWatchtimeUrl"]["baseUrl"].as_str().map(str::to_owned),
        cpn,
        flush_at: arr(&tracking["videostatsScheduledFlushWalltimeSeconds"]).iter().filter_map(Value::as_u64).collect(),
        flush_every: tracking["videostatsDefaultFlushIntervalSeconds"].as_u64().filter(|&s| s > 0).unwrap_or(40),
    })
}

pub(super) fn report_play_body(video_id: &str, sts: Option<u32>) -> Value {
    let mut body = json!({"videoId": video_id, "contentCheckOk": true, "racyCheckOk": true});
    if let Some(sts) = sts {
        body["playbackContext"] = json!({"contentPlaybackContext": {"signatureTimestamp": sts}});
    }
    body
}

/// One play's listening-time reports: where they go and when the web player sends them.
pub struct Watchtime {
    pub(super) url: Option<String>,
    pub(super) cpn: String,
    /// Seconds after the start for the first reports (10, 20, 30), then one every `flush_every`.
    pub flush_at: Vec<u64>,
    pub flush_every: u64,
}

/// Report the stretch of the song played since the last report, `from`..`to` seconds
/// in, like the web player's periodic pings; `last` once the song ends or is left.
pub async fn report_watchtime(api: &Api, w: &Watchtime, from: f64, to: f64, elapsed: f64, last: bool) -> anyhow::Result<()> {
    let Some(url) = &w.url else { return Ok(()) };
    let (st, et, rt) = (format!("{from:.3}"), format!("{to:.3}"), format!("{elapsed:.3}"));
    let mut query = vec![("ver", "2"), ("c", "WEB_REMIX"), ("cpn", w.cpn.as_str()), ("cmt", et.as_str()), ("st", st.as_str()), ("et", et.as_str()), ("rt", rt.as_str()), ("state", if last { "paused" } else { "playing" })];
    if last {
        query.push(("final", "1"));
    }
    api.get_signed_in(url, &query).await
}

/// A client playback nonce: 16 characters from the web player's alphabet.
pub(super) fn cpn() -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0x9e37_79b9_7f4a_7c15, |d| d.as_nanos() as u64) | 1;
    (0..16)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ALPHABET[(x & 63) as usize] as char
        })
        .collect()
}

/// Check the response here so a rejected edit never looks successful in the UI.
pub(super) async fn write(api: &Api, endpoint: &str, body: Value) -> anyhow::Result<Value> {
    let value = api.call_signed_in(endpoint, body).await?;
    if value["status"].as_str().is_some_and(|s| !s.contains("SUCCEEDED")) {
        anyhow::bail!("YouTube Music rejected the change");
    }
    Ok(value)
}

pub async fn create_playlist(api: &Api, title: &str, video_id: Option<&str>) -> anyhow::Result<String> {
    let mut body = json!({"title": title, "description": "", "privacyStatus": "PRIVATE"});
    if let Some(id) = video_id {
        body["videoIds"] = json!([id]);
    }
    let value = write(api, "playlist/create", body).await?;
    value["playlistId"].as_str().map(str::to_owned).ok_or_else(|| anyhow::anyhow!("YouTube Music did not return a playlist"))
}

/// Create a private playlist holding `video_ids` (a few hundred at most; add more with [`add_videos`]).
pub async fn create_playlist_with(api: &Api, title: &str, video_ids: &[String]) -> anyhow::Result<String> {
    // YouTube Music errors out on titles containing these.
    let title: String = title.chars().filter(|c| !matches!(c, '<' | '>')).collect();
    let value = write(api, "playlist/create", json!({"title": title, "description": "", "privacyStatus": "PRIVATE", "videoIds": video_ids})).await?;
    value["playlistId"].as_str().map(str::to_owned).ok_or_else(|| anyhow::anyhow!("YouTube Music did not return a playlist"))
}

/// What an add does with songs the playlist has already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Duplicates {
    /// Add nothing if any are there, and say so.
    Ask,
    /// Add only the songs it doesn't have.
    Skip,
    /// Add them all, a second time for some.
    Add,
}

/// Add songs to a playlist in one request: `Ok(false)` when [`Duplicates::Ask`] found
/// some there already, and none went in.
pub async fn add_videos(api: &Api, playlist_id: &str, video_ids: &[String], duplicates: Duplicates) -> anyhow::Result<bool> {
    // DEDUPE_OPTION_SKIP skips the check, not the songs: it's the one that adds twice.
    let option = match duplicates {
        Duplicates::Ask => "DEDUPE_OPTION_CHECK",
        Duplicates::Skip => "DEDUPE_OPTION_DROP_DUPLICATE",
        Duplicates::Add => "DEDUPE_OPTION_SKIP",
    };
    let actions: Vec<Value> = video_ids.iter().map(|v| json!({"action": "ACTION_ADD_VIDEO", "addedVideoId": v, "dedupeOption": option})).collect();
    let value = api.call_signed_in("browse/edit_playlist", json!({"playlistId": playlist_id, "actions": actions})).await?;
    if duplicates == Duplicates::Ask && asks_about_duplicates(&value) {
        return Ok(false);
    }
    anyhow::ensure!(!value["status"].as_str().is_some_and(|s| !s.contains("SUCCEEDED")), "YouTube Music rejected the change");
    Ok(true)
}

/// A refused add that offers to add the songs anyway (a toast for one, a dialog for
/// more): that offer is the same add with the check skipped, in any language.
pub(super) fn asks_about_duplicates(answer: &Value) -> bool {
    answer["status"].as_str().is_some_and(|s| !s.contains("SUCCEEDED")) && answer["actions"].to_string().contains("DEDUPE_OPTION_SKIP")
}

/// Subscribe to an artist's channel, or unsubscribe.
pub async fn set_subscribed(api: &Api, channel_id: &str, on: bool) -> anyhow::Result<()> {
    let endpoint = if on { "subscription/subscribe" } else { "subscription/unsubscribe" };
    write(api, endpoint, json!({"channelIds": [channel_id]})).await?;
    Ok(())
}

pub async fn edit_playlist(api: &Api, id: &str, title: &str, description: &str, privacy: Option<&str>) -> anyhow::Result<()> {
    let mut actions = vec![
        json!({"action": "ACTION_SET_PLAYLIST_NAME", "playlistName": title}),
        json!({"action": "ACTION_SET_PLAYLIST_DESCRIPTION", "playlistDescription": description}),
    ];
    if let Some(privacy) = privacy {
        actions.push(json!({"action": "ACTION_SET_PLAYLIST_PRIVACY", "playlistPrivacy": privacy}));
    }
    write(api, "browse/edit_playlist", json!({"playlistId": id, "actions": actions})).await?;
    Ok(())
}

/// Take entries out of a playlist, `(videoId, setVideoId)` pairs, in one request.
pub async fn remove_videos(api: &Api, playlist_id: &str, items: &[(String, String)]) -> anyhow::Result<()> {
    let actions: Vec<Value> = items.iter().map(|(v, set)| json!({"action": "ACTION_REMOVE_VIDEO", "removedVideoId": v, "setVideoId": set})).collect();
    write(api, "browse/edit_playlist", json!({"playlistId": playlist_id, "actions": actions})).await?;
    Ok(())
}

pub async fn delete_playlist(api: &Api, id: &str) -> anyhow::Result<()> {
    let response = write(api, "playlist/delete", json!({"playlistId": id})).await?;
    let deleted_id = arr(&response["command"]["commandExecutorCommand"]["commands"])
        .iter()
        .find_map(|command| command["handlePlaylistDeletionCommand"]["playlistId"].as_str());
    anyhow::ensure!(deleted_id == Some(id), "YouTube Music did not confirm playlist deletion");
    Ok(())
}

pub async fn save_collection(api: &Api, playlist_id: &str, save: bool) -> anyhow::Result<()> {
    let endpoint = if save { "like/like" } else { "like/removelike" };
    write(api, endpoint, json!({"target": {"playlistId": list_id(playlist_id)}})).await?;
    Ok(())
}

/// A playlist's collaboration settings, as music.youtube.com's Collaborate panel shows
/// them. YouTube adds collaborators by invite link only: whoever opens the link while
/// "Allow new collaborators" is on can add songs.
#[derive(Clone)]
pub struct Collaboration {
    pub playlist_id: String,
    /// Private playlists can't be collaborative.
    pub private: bool,
    pub on: bool,
    pub allow_new: bool,
    pub invite_link: Option<String>,
    pub collaborators: Vec<String>,
    /// The panel's own edits for each switch (`browse/edit_playlist` bodies).
    pub(super) turn_on: Option<Value>,
    pub(super) turn_off: Option<Value>,
    pub(super) allow: Option<Value>,
    pub(super) revoke: Option<Value>,
}

pub enum CollabChange {
    Collaborate(bool),
    AllowNew(bool),
}

pub async fn collaboration(api: &Api, playlist_id: &str) -> anyhow::Result<Collaboration> {
    let page = api.call_signed_in("browse", json!({"browseId": format!("VL{playlist_id}")})).await?;
    let header = find_key(&page, "musicPlaylistEditHeaderRenderer").ok_or_else(|| anyhow::anyhow!("only your own playlists can be shared for collaboration"))?;
    let private = header["privacy"].as_str() == Some("PRIVATE");
    let Some(params) = header["collaborationSettingsCommand"]["showEngagementPanelEndpoint"]["globalConfiguration"]["params"].as_str() else {
        // A private playlist has no panel until it's made visible: collaboration is off,
        // and turning it on goes through the plain edits.
        anyhow::ensure!(private, "YouTube Music doesn't offer collaboration on this playlist");
        return Ok(Collaboration { playlist_id: playlist_id.to_owned(), private, on: false, allow_new: false, invite_link: None, collaborators: Vec::new(), turn_on: None, turn_off: None, allow: None, revoke: None });
    };
    let panel = api.call_signed_in("get_panel", json!({"panelId": "PAplaylist_collaborate", "params": params})).await?;
    parse_collaboration(playlist_id, private, &panel).ok_or_else(|| anyhow::anyhow!("couldn't read the playlist's collaboration settings"))
}

pub(super) fn parse_collaboration(playlist_id: &str, private: bool, panel: &Value) -> Option<Collaboration> {
    let vm = find_key(panel, "playlistCollaborationViewModel")?;
    let values = &vm["playlistCollaborationFormSchema"]["initialValues"];
    let switch = |key: &str| &vm[key]["switchListItemViewModel"];
    // A switch's command: the edit itself, or inside a parallel command beside closing the dialog.
    let edit = |cmd: &Value| find_key(cmd, "playlistEditEndpoint").filter(|e| e["actions"].is_array()).cloned();
    let collaborate = switch("collaboratePlaylistCollaborationSetting");
    let allow_new = switch("allowNewCollaboratorsPlaylistCollaborationSetting");
    let link = find_key(&vm["copyLinkButton"], "copyLinkCommand").and_then(|c| c["shortUrl"].as_str()).filter(|u| !u.is_empty());
    // Each collaborator is a list item; its title is the name.
    let mut collaborators = Vec::new();
    collect_titles(&vm["playlistCollaborators"], &mut collaborators);
    Some(Collaboration {
        playlist_id: playlist_id.to_owned(),
        private,
        on: values["isCollaborationEnabled"].as_bool().or(collaborate["switchedOnByDefault"].as_bool()).unwrap_or(false),
        allow_new: values["isAllowNewCollaboratorsEnabled"].as_bool().or(allow_new["switchedOnByDefault"].as_bool()).unwrap_or(false),
        invite_link: link.map(str::to_owned),
        collaborators,
        turn_on: edit(&collaborate["switchOnCommand"]),
        turn_off: edit(&collaborate["switchOffCommand"]),
        allow: edit(&allow_new["switchOnCommand"]),
        revoke: edit(&allow_new["switchOffCommand"]),
    })
}

pub(super) fn collect_titles(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            if let Some(t) = m.get("title").and_then(|t| t["content"].as_str()) {
                out.push(t.to_owned());
                return;
            }
            m.values().for_each(|x| collect_titles(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| collect_titles(x, out)),
        _ => {}
    }
}

/// Switch collaboration (or new collaborators) on or off with the panel's own edit.
/// Turning it on for a private playlist first makes it unlisted, as it must be.
pub async fn set_collaboration(api: &Api, c: &Collaboration, change: CollabChange) -> anyhow::Result<()> {
    let id = c.playlist_id.as_str();
    let fallback = |action: Value| json!({"playlistId": id, "actions": [action]});
    let body = match change {
        CollabChange::Collaborate(true) if c.private => {
            write(api, "browse/edit_playlist", fallback(json!({"action": "ACTION_SET_PLAYLIST_PRIVACY", "playlistPrivacy": "UNLISTED"}))).await?;
            // For several seconds after that, YouTube still sees it as private and
            // refuses the invite link ("Precondition check failed").
            let invite = fallback(json!({"action": "ACTION_CREATE_COLLABORATION_INVITE_LINK"}));
            for _ in 0..8 {
                match write(api, "browse/edit_playlist", invite.clone()).await {
                    Err(e) if e.downcast_ref::<crate::ytmapi::ApiError>().is_some_and(|a| a.status == 400) => tokio::time::sleep(std::time::Duration::from_secs(2)).await,
                    r => return r.map(drop),
                }
            }
            invite
        }
        CollabChange::Collaborate(true) => c.turn_on.clone().unwrap_or_else(|| fallback(json!({"action": "ACTION_CREATE_COLLABORATION_INVITE_LINK"}))),
        CollabChange::Collaborate(false) => c.turn_off.clone().unwrap_or_else(|| fallback(json!({"action": "ACTION_SET_CLOSED_TO_CONTRIBUTIONS", "closedToContributions": true}))),
        CollabChange::AllowNew(true) => c.allow.clone().unwrap_or_else(|| fallback(json!({"action": "ACTION_CREATE_COLLABORATION_INVITE_LINK"}))),
        CollabChange::AllowNew(false) => c.revoke.clone().unwrap_or_else(|| fallback(json!({"action": "ACTION_REVOKE_COLLABORATION_TOKENS"}))),
    };
    write(api, "browse/edit_playlist", body).await?;
    Ok(())
}

// ------------------------------------------------------------------------ parsing

pub(super) fn continuation(sec: &Value) -> Option<String> {
    sec["continuations"][0]["nextContinuationData"]["continuation"].as_str().map(str::to_owned)
}

pub(super) fn shelves(contents: &Value) -> Vec<Shelf> {
    arr(contents).iter().filter_map(shelf).collect()
}

pub(super) fn shelf(s: &Value) -> Option<Shelf> {
    let r = &s["musicCarouselShelfRenderer"];
    if r.is_null() {
        return None;
    }
    let h = &r["header"]["musicCarouselShelfBasicHeaderRenderer"];
    let title = text(&h["title"])?;
    let strapline = text(&h["strapline"]);
    let strap_thumb = thumbs(&h["thumbnail"]["musicThumbnailRenderer"]).into_iter().next().map(|t| t.url);
    let items: Vec<&Value> = arr(&r["contents"]).iter().filter(|i| !is_video(i)).collect();
    let kind = if podcasts() && items.iter().any(|i| !i["musicMultiRowListItemRenderer"].is_null()) {
        let tracks: Vec<Track> = items.iter().filter_map(|i| episode(&i["musicMultiRowListItemRenderer"])).collect();
        let rows = r["numItemsPerColumn"].as_str().and_then(|n| n.parse().ok()).unwrap_or(3);
        ShelfKind::Songs { tracks, rows }
    } else if items.iter().any(|i| !i["musicResponsiveListItemRenderer"].is_null()) {
        let tracks: Vec<Track> = items.iter().filter_map(|i| list_item(&i["musicResponsiveListItemRenderer"])).collect();
        let rows = r["numItemsPerColumn"].as_str().and_then(|n| n.parse().ok()).unwrap_or(4);
        ShelfKind::Songs { tracks, rows }
    } else {
        ShelfKind::Cards(items.iter().filter_map(|i| two_row(&i["musicTwoRowItemRenderer"])).collect())
    };
    let empty = match &kind {
        ShelfKind::Cards(c) => c.is_empty(),
        ShelfKind::Songs { tracks, .. } => tracks.is_empty(),
    };
    (!empty).then_some(Shelf { title, strapline, strap_thumb, kind })
}

/// A square/round card (album, playlist, artist, or a song shown as a card).
pub(super) fn two_row(r: &Value) -> Option<Card> {
    let title = text(&r["title"])?;
    let subtitle = text(&r["subtitle"]).unwrap_or_default();
    let thumbs = thumbs(&r["thumbnailRenderer"]["musicThumbnailRenderer"]);
    let nav = &r["navigationEndpoint"];
    let target = if let Some(video_id) = nav["watchEndpoint"]["videoId"].as_str() {
        Target::Song(Track {
            id: video_id.to_owned(),
            title: title.clone(),
            artists: artist_links(&r["subtitle"]),
            thumbs: thumbs.clone(),
            music_video: music_video(&[nav]),
            video: has_video(&[nav]),
            explicit: explicit(&r["subtitleBadges"]),
            ..Default::default()
        })
    } else if let Some(playlist) = nav["watchPlaylistEndpoint"]["playlistId"].as_str() {
        Target::Playlist(playlist.to_owned())
    } else {
        target(nav)?
    };
    let round = matches!(target, Target::Artist(_));
    Some(Card { title, subtitle, thumbs, target, round, links: artist_links(&r["subtitle"]) })
}

/// What a browse endpoint opens.
pub(super) fn target(nav: &Value) -> Option<Target> {
    let id = nav["browseEndpoint"]["browseId"].as_str()?.to_owned();
    // Your uploads' own artist and album pages, whatever page type their links carry; Library
    // › Uploads' own tabs open another way.
    if id.starts_with(UPLOADS) {
        return match upload_kind(&id)? {
            "MUSIC_PAGE_TYPE_ALBUM" => Some(Target::Album(id)),
            _ => Some(Target::Artist(id)),
        };
    }
    Some(match page_type(nav)? {
        // An artist's songs in your library ("MPLA" and their channel): their own page opens.
        "MUSIC_PAGE_TYPE_LIBRARY_ARTIST" => Target::Artist(id.strip_prefix("MPLA").unwrap_or(&id).to_owned()),
        "MUSIC_PAGE_TYPE_ALBUM" | "MUSIC_PAGE_TYPE_AUDIOBOOK" => Target::Album(id),
        "MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL" => Target::Artist(id),
        "MUSIC_PAGE_TYPE_PLAYLIST" => Target::Playlist(id.strip_prefix("VL").unwrap_or(&id).to_owned()),
        // A show opens as the playlist it is, by its own page (see `list_id`).
        "MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE" if podcasts() => Target::Playlist(id),
        _ => return None,
    })
}

/// A list row that opens a page rather than playing (search results, chart artists).
pub(super) fn list_card(r: &Value) -> Option<Card> {
    let target = target(&r["navigationEndpoint"])?;
    let col = |i: usize| &r["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"];
    let title = text(col(0))?;
    let detail = col(1);
    let line: String = runs(detail).filter_map(|r| r["text"].as_str()).collect();
    let mut parts: Vec<&str> = line.split(" • ").filter(|p| !p.is_empty()).collect();
    // Search rows lead with the kind ("Artist • 239M monthly audience"); a card shows it already.
    if matches!(target, Target::Artist(_)) && parts.first() == Some(&"Artist") {
        parts.remove(0);
    }
    let subtitle = match &target {
        Target::Playlist(_) => std::iter::once("Playlist").chain(parts.iter().copied().filter(|p| *p != "Playlist")).collect::<Vec<_>>().join(" • "),
        Target::Artist(_) if parts.is_empty() => "Artist".into(),
        _ => parts.join(" • "),
    };
    let round = matches!(target, Target::Artist(_));
    Some(Card { title, subtitle, thumbs: thumbs(&r["thumbnail"]["musicThumbnailRenderer"]), target, round, links: artist_links(detail) })
}

/// A podcast episode as Home's Podcasts feed and a show's page list it: its show stands
/// where a song's artist does, linked to the show's page.
pub(super) fn episode(r: &Value) -> Option<Track> {
    let id = r["onTap"]["watchEndpoint"]["videoId"].as_str()?.to_owned();
    let length = runs(&r["playbackProgress"]["musicPlaybackProgressRenderer"]["durationText"]).filter_map(|run| run["text"].as_str()).find_map(spoken_duration);
    Some(Track { id, title: text(&r["title"])?, artists: show_links(&r["secondTitle"]), duration: length, thumbs: thumbs(&r["thumbnail"]["musicThumbnailRenderer"]), ..Default::default() })
}

/// An episode in search results: "Episode • Dec 28, 2025 • <its show>" where a song has
/// its artists, which is what `list_item` would take the date for.
pub(super) fn episode_row(r: &Value) -> Option<Track> {
    let mut t = list_item(r)?;
    t.artists = show_links(&r["flexColumns"][1]["musicResponsiveListItemFlexColumnRenderer"]["text"]);
    t.album = None;
    t.episode = true;
    Some(t)
}

/// The podcast shows named in a line of text, each linked to its page.
pub(super) fn show_links(v: &Value) -> Vec<Link> {
    runs(v)
        .filter(|run| page_type(run) == Some("MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE"))
        .map(|run| Link { name: run["text"].as_str().unwrap_or_default().to_owned(), id: browse_id(run) })
        .collect()
}

/// "3 hr 36 min", "49 min", "1 hr", "45 sec" → seconds.
pub(super) fn spoken_duration(s: &str) -> Option<u32> {
    let mut words = s.split_whitespace();
    let (mut total, mut any) = (0u32, false);
    while let (Some(n), Some(unit)) = (words.next(), words.next()) {
        let n: u32 = n.parse().ok()?;
        total += n * match unit.trim_end_matches('s') {
            "hr" | "hour" => 3600,
            "min" => 60,
            "sec" => 1,
            _ => return None,
        };
        any = true;
    }
    any.then_some(total)
}

/// A song row (playlists, search, history, album tracks, Quick picks).
/// Music videos and other uploaded videos (not songs). Feeds, charts and radios drop them;
/// your own playlists, likes and history keep what you put there.
pub(super) fn is_video(item: &Value) -> bool {
    // Only where the item itself plays: a playlist card can hold its first video's type too.
    let (two, row) = (&item["musicTwoRowItemRenderer"], &item["musicResponsiveListItemRenderer"]);
    let own = [&two["navigationEndpoint"], &row["overlay"], &row["flexColumns"][0], &item["navigationEndpoint"]];
    has_video(&own)
}

/// A video of any kind (an official music video, a channel's upload), not a song.
pub(super) fn has_video(parts: &[&Value]) -> bool {
    matches!(video_type(parts), Some("MUSIC_VIDEO_TYPE_OMV" | "MUSIC_VIDEO_TYPE_UGC" | "MUSIC_VIDEO_TYPE_OFFICIAL_SOURCE_MUSIC"))
}

/// The first `musicVideoType` under these parts of an item.
pub(super) fn video_type<'a>(parts: &[&'a Value]) -> Option<&'a str> {
    fn find(v: &Value) -> Option<&str> {
        match v {
            Value::Object(m) => m.get("musicVideoType").and_then(Value::as_str).or_else(|| m.values().find_map(find)),
            Value::Array(a) => a.iter().find_map(find),
            _ => None,
        }
    }
    parts.iter().find_map(|p| find(p))
}

/// An official music video (the label's upload of a song with its video), not the song
/// itself, a user upload or a cover.
pub(super) fn music_video(parts: &[&Value]) -> bool {
    video_type(parts) == Some("MUSIC_VIDEO_TYPE_OMV")
}

/// Marked explicit: an "E" among the item's badges (rows' `badges`, cards' `subtitleBadges`).
pub(super) fn explicit(badges: &Value) -> bool {
    arr(badges).iter().any(|b| b["musicInlineBadgeRenderer"]["icon"]["iconType"] == "MUSIC_EXPLICIT_BADGE")
}

pub(super) fn list_item(r: &Value) -> Option<Track> {
    let cols = arr(&r["flexColumns"]);
    let col = |i: usize| cols.get(i).map(|c| &c["musicResponsiveListItemFlexColumnRenderer"]["text"]);
    let title = text(col(0)?)?;
    let id = r["playlistItemData"]["videoId"]
        .as_str()
        .or_else(|| runs(col(0)?).find_map(|run| run["navigationEndpoint"]["watchEndpoint"]["videoId"].as_str()))?
        .to_owned();
    // The second column starts with the artists ("A & B", linked or not), then on
    // search rows " • Album • 3:22"; the rest hold plays, album and so on.
    let mut artists = Vec::new();
    let mut album = None;
    let mut duration = None;
    let mut plays = None;
    let mut in_artists = true;
    for c in 1..cols.len() {
        for (i, run) in runs(col(c)?).enumerate() {
            let name = run["text"].as_str().unwrap_or_default();
            // Uploads link their artist and album to the account's own pages of them.
            let (kind, id) = (upload_page(run).or_else(|| page_type(run)), browse_id(run));
            if c == 1 && in_artists {
                match name.trim() {
                    "•" => in_artists = false,
                    "" | "," | "&" => {}
                    "Song" | "Video" | "Episode" if i == 0 => {}
                    n if kind.is_none_or(|k| k == "MUSIC_PAGE_TYPE_ARTIST" || k == "MUSIC_PAGE_TYPE_USER_CHANNEL") && !looks_like_duration(n) && !n.ends_with(" plays") => {
                        artists.push(Link { name: n.to_owned(), id: id.clone() })
                    }
                    _ => {}
                }
                if in_artists {
                    continue;
                }
            }
            match kind {
                Some("MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL") if !artists.iter().any(|a| a.name == name) => {
                    artists.push(Link { name: name.to_owned(), id })
                }
                Some("MUSIC_PAGE_TYPE_ALBUM") => album = Some(Link { name: name.to_owned(), id }),
                // Search rows put the length in the text ("Artist • Album • 3:22").
                _ if duration.is_none() && looks_like_duration(name) => duration = parse_duration(name),
                _ if name.ends_with(" plays") => plays = count(name),
                _ => {}
            }
        }
        in_artists = false;
    }
    // Playlist rows carry the length ("3:45") in a fixed column.
    if let Some(d) = r["fixedColumns"][0]["musicResponsiveListItemFixedColumnRenderer"]["text"]["runs"][0]["text"].as_str().and_then(parse_duration) {
        duration = Some(d);
    }
    let track_nr = text(&r["index"]).and_then(|n| n.parse().ok());
    let parts = [&r["overlay"], &r["flexColumns"][0]];
    let (music_video, video) = (music_video(&parts), has_video(&parts));
    Some(Track { id, title, artists, album, duration, thumbs: thumbs(&r["thumbnail"]["musicThumbnailRenderer"]), track_nr, plays, music_video, video, explicit: explicit(&r["badges"]), episode: false })
}

/// A song in a radio / up-next panel.
pub(super) fn panel_item(r: &Value) -> Option<Track> {
    let id = r["videoId"].as_str()?.to_owned();
    let title = text(&r["title"])?;
    let byline = &r["longBylineText"];
    let mut artists = artist_links(byline);
    if artists.is_empty()
        && let Some(name) = runs(byline).next().and_then(|r| r["text"].as_str())
    {
        artists.push(Link { name: name.to_owned(), id: None });
    }
    let album = runs(byline)
        .find(|run| page_type(run) == Some("MUSIC_PAGE_TYPE_ALBUM"))
        .map(|run| Link { name: run["text"].as_str().unwrap_or_default().to_owned(), id: browse_id(run) });
    Some(Track {
        id,
        title,
        artists,
        album,
        duration: text(&r["lengthText"]).as_deref().and_then(parse_duration),
        thumbs: thumbs(r),
        track_nr: None,
        plays: None,
        music_video: music_video(&[&r["navigationEndpoint"]]),
        video: has_video(&[&r["navigationEndpoint"]]),
        explicit: explicit(&r["badges"]),
        episode: video_type(&[&r["navigationEndpoint"]]) == Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE"),
    })
}

pub(super) fn artist_links(v: &Value) -> Vec<Link> {
    runs(v)
        .filter(|run| matches!(upload_page(run).or_else(|| page_type(run)), Some("MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL")))
        .map(|run| Link { name: run["text"].as_str().unwrap_or_default().to_owned(), id: browse_id(run) })
        .collect()
}

/// Names in a header strapline, linked when they are.
pub(super) fn links(v: &Value) -> Vec<Link> {
    runs(v)
        .filter_map(|run| {
            let name = run["text"].as_str()?.trim();
            (!name.is_empty() && !matches!(name, "•" | "," | "&")).then(|| Link { name: name.to_owned(), id: browse_id(run) })
        })
        .collect()
}

pub(super) fn looks_like_duration(s: &str) -> bool {
    s.contains(':') && s.split(':').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

pub(super) fn parse_duration(s: &str) -> Option<u32> {
    s.split(':').try_fold(0u32, |acc, p| Some(acc * 60 + p.trim().parse::<u32>().ok()?))
}

/// "3.6B plays", "40.1M", "12K subscribers" → the number.
pub(super) fn count(s: &str) -> Option<u64> {
    let n = s.split_whitespace().next()?.replace(',', "");
    let (num, mult) = match n.chars().last()? {
        'K' => (&n[..n.len() - 1], 1e3),
        'M' => (&n[..n.len() - 1], 1e6),
        'B' => (&n[..n.len() - 1], 1e9),
        _ => (n.as_str(), 1.0),
    };
    Some((num.parse::<f64>().ok()? * mult).round() as u64)
}

pub(super) fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(super) fn runs(v: &Value) -> impl Iterator<Item = &Value> {
    arr(&v["runs"]).iter()
}

pub(super) fn text(v: &Value) -> Option<String> {
    let s: String = runs(v).filter_map(|r| r["text"].as_str()).collect();
    (!s.is_empty()).then_some(s)
}

pub(super) fn thumbs(r: &Value) -> Vec<Thumb> {
    arr(&r["thumbnail"]["thumbnails"])
        .iter()
        .filter_map(|t| {
            Some(Thumb {
                url: t["url"].as_str()?.to_owned(),
                width: t["width"].as_u64().unwrap_or(0) as u32,
                height: t["height"].as_u64().unwrap_or(0) as u32,
            })
        })
        .collect()
}

pub(super) fn page_type(v: &Value) -> Option<&str> {
    let nav = if v["navigationEndpoint"].is_null() { v } else { &v["navigationEndpoint"] };
    nav["browseEndpoint"]["browseEndpointContextSupportedConfigs"]["browseEndpointContextMusicConfig"]["pageType"].as_str()
}

pub(super) fn browse_id(run: &Value) -> Option<String> {
    run["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str().map(str::to_owned)
}

/// The account's uploads pages: Library › Uploads and its tabs, and an uploaded artist's
/// or album's own page.
pub(super) const UPLOADS: &str = "FEmusic_library_privately_owned_";

/// Which of your uploads' pages a browse id opens: an uploaded artist's
/// ("FEmusic_library_privately_owned_artist_detail…") or album's ("…_release_detail…"),
/// as the page type their links should carry. They don't always (an artist's is often
/// UNKNOWN).
pub(super) fn upload_kind(id: &str) -> Option<&'static str> {
    let rest = id.strip_prefix(UPLOADS)?;
    if rest.starts_with("artist_detail") {
        Some("MUSIC_PAGE_TYPE_ARTIST")
    } else if rest.starts_with("release_detail") {
        Some("MUSIC_PAGE_TYPE_ALBUM")
    } else {
        None
    }
}

/// An uploaded artist's or album's page, which only the account that uploaded it can see.
pub fn uploaded(id: &str) -> bool {
    upload_kind(id).is_some()
}

/// An uploaded song's artist or album run, read as the artist or album it names.
pub(super) fn upload_page(run: &Value) -> Option<&'static str> {
    upload_kind(run["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str()?)
}

// ------------------------------------------------------------- the playing video's own lyrics
//
// The two YouTube sources, fetched from the playing video itself like ForkChord's
// do (YouTubeLyrics.kt): its captions, timed; and the plain text of its Lyrics tab.

/// Timed captions for the exact playing video. `get_transcript` is asked with the
/// tiny protobuf that names the video (field 1, its length, the id), and its cue
/// renderers answer with a start and a line each.
pub async fn captions(api: &Api, video_id: &str) -> Vec<crate::lyrics::Lyrics> {
    if video_id.len() != 11 || !video_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return vec![];
    }
    let mut protobuf = vec![0x0au8, video_id.len() as u8];
    protobuf.extend_from_slice(video_id.as_bytes());
    use base64::Engine;
    let params = base64::engine::general_purpose::STANDARD.encode(&protobuf);
    let Ok(v) = api.call("get_transcript", json!({ "params": params }), false).await else {
        return vec![];
    };
    let mut cues: Vec<&Value> = Vec::new();
    collect_objects(&v, "transcriptSegmentRenderer", &mut cues);
    collect_objects(&v, "transcriptCueRenderer", &mut cues);
    let mut lines: Vec<crate::lyrics::Line> = cues
        .into_iter()
        .filter_map(|cue| {
            let start = number_in(&cue["startMs"]).or_else(|| number_in(&cue["startOffsetMs"]))?;
            let text = inner_text(&cue["cue"]).or_else(|| inner_text(&cue["snippet"])).unwrap_or_default();
            let text = text.trim_matches(|c: char| c.is_whitespace() || c == '♪' || c == '♫').trim().to_owned();
            (start >= 0 && !text.is_empty()).then(|| crate::lyrics::Line { start: start as i32, text, ..Default::default() })
        })
        .collect();
    lines.sort_by_key(|l| l.start);
    crate::lyrics::Lyrics::new(crate::lyrics::Provider::YoutubeCaptions, lines, None, vec![]).into_iter().collect()
}

/// Plain lyrics from the Lyrics tab of the exact playing video: the watch page's
/// Lyrics tab names its own browse (an `MPADb…` one), whose description shelf is
/// the lyrics.
pub async fn lyrics_tab(api: &Api, video_id: &str) -> Vec<crate::lyrics::Lyrics> {
    let Ok(v) = api.call("next", json!({ "videoId": video_id }), false).await else {
        return vec![];
    };
    let Some(browse_id) = lyrics_browse(&v) else { return vec![] };
    let Ok(page) = api.call("browse", json!({ "browseId": browse_id }), false).await else {
        return vec![];
    };
    let Some(shelf) = find_key(&page, "musicDescriptionShelfRenderer") else { return vec![] };
    let text = text(&shelf["description"]).unwrap_or_default();
    if text.trim().is_empty() {
        return vec![];
    }
    let lines = crate::lyrics::parse_plain(&text).into_iter().filter(|l| !l.text.trim().is_empty()).collect();
    crate::lyrics::Lyrics::new(crate::lyrics::Provider::YoutubePlain, lines, None, vec![]).into_iter().collect()
}

/// The Lyrics tab's browse: the tab titled so carries it; failing a named tab, any
/// browse whose id starts `MPADb` (the lyrics panel's prefix, unique to it).
pub(super) fn lyrics_browse(v: &Value) -> Option<String> {
    let tabs = &find_key(v, "watchNextTabbedResultsRenderer")?["tabs"];
    for tab in arr(tabs) {
        let t = &tab["tabRenderer"];
        if t["title"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("lyrics")) {
            if let Some(id) = t["endpoint"]["browseEndpoint"]["browseId"].as_str().filter(|s| !s.is_empty()) {
                return Some(id.to_owned());
            }
        }
    }
    browse_starting_with(v, "MPADb")
}

/// The first `browseId` anywhere in `v` that starts with `prefix`.
pub(super) fn browse_starting_with(v: &Value, prefix: &str) -> Option<String> {
    match v {
        Value::Object(m) => {
            for (key, x) in m {
                if key == "browseId" && x.as_str().is_some_and(|s| s.starts_with(prefix)) {
                    return x.as_str().map(str::to_owned);
                }
                if let Some(found) = browse_starting_with(x, prefix) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(a) => a.iter().find_map(|x| browse_starting_with(x, prefix)),
        _ => None,
    }
}

/// Every object anywhere in `v` stored under `key`, depth first (`objectsNamed`).
pub(super) fn collect_objects<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| collect_objects(x, key, out)),
        Value::Object(m) => {
            for (k, x) in m {
                if k == key && x.is_object() {
                    out.push(x);
                }
                collect_objects(x, key, out);
            }
        }
        _ => {}
    }
}

/// A number from a JSON string or number, however YouTube writes it.
pub(super) fn number_in(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// The text of a YouTube text node: a string, `simpleText`, `text`, or its runs.
pub(super) fn inner_text(v: &Value) -> Option<String> {
    if v.is_null() {
        return None;
    }
    if let Some(s) = v.as_str() {
        return (!s.trim().is_empty()).then(|| s.to_owned());
    }
    for key in ["simpleText", "text"] {
        if let Some(s) = v[key].as_str().filter(|s| !s.trim().is_empty()) {
            return Some(s.to_owned());
        }
    }
    if let Some(runs) = v["runs"].as_array() {
        let joined: String = runs.iter().filter_map(|r| r["text"].as_str()).collect();
        return (!joined.trim().is_empty()).then_some(joined);
    }
    None
}

