//! YouTube Music pages and actions, read from the InnerTube responses music.youtube.com
//! itself gets (see `ytmapi.rs` for the transport): home feed, search, albums,
//! playlists, artists, radio, charts, the library, and edits to it.


mod parsers;
use parsers::*;
pub use parsers::{song, resolve, server_queue, ServerQueue, Charts, charts, new_albums, saved_playlists, saved_podcasts, saved_albums, subscribed_artists, account, Channel, channels, history, uploads, SongRating, song_rating, set_like, report_play, Watchtime, report_watchtime, create_playlist, create_playlist_with, Duplicates, add_videos, set_subscribed, edit_playlist, remove_videos, delete_playlist, save_collection, Collaboration, CollabChange, collaboration, set_collaboration, uploaded, captions, lyrics_tab};




































































































use serde_json::{Value, json};

use crate::backend::{ArtistPage, Collection, ShelfLink};
use crate::model::{Card, Chip, Link, Shelf, ShelfKind, Target, Thumb, Track};
use crate::ytmapi::Api;

pub struct HomePage {
    pub chips: Vec<Chip>,
    pub shelves: Vec<Shelf>,
    pub continuation: Option<String>,
}
pub async fn home(api: &Api, params: Option<&str>, auth: bool) -> anyhow::Result<HomePage> {
    let mut body = json!({ "browseId": "FEmusic_home" });
    if let Some(p) = params {
        body["params"] = json!(p);
    }
    Ok(parse_home(&api.call("browse", body, auth).await?))
}
pub(super) fn parse_home(v: &Value) -> HomePage {
    let sec = &v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"];
    let chips = arr(&sec["header"]["chipCloudRenderer"]["chips"])
        .iter()
        .filter_map(|c| {
            let c = &c["chipCloudChipRenderer"];
            let selected = c["isSelected"].as_bool().unwrap_or(false);
            // A selected chip's own endpoint re-selects it; deselecting returns to the default feed.
            let ep = if selected { &c["onDeselectedCommand"] } else { &c["navigationEndpoint"] };
            Some(Chip { title: text(&c["text"])?, params: ep["browseEndpoint"]["params"].as_str().map(str::to_owned), selected })
        })
        .filter(|c: &Chip| podcasts() || c.title != "Podcasts")
        .collect();
    HomePage { chips, shelves: shelves(&sec["contents"]), continuation: continuation(sec) }
}
pub async fn home_more(api: &Api, token: &str, auth: bool) -> anyhow::Result<HomePage> {
    let v = api.call("browse", json!({ "continuation": token }), auth).await?;
    let sec = &v["continuationContents"]["sectionListContinuation"];
    Ok(HomePage { chips: vec![], shelves: shelves(&sec["contents"]), continuation: continuation(sec) })
}
// --------------------------------------------------------------- moods & genres
/// A group of Explore's Moods & genres ("Moods & moments", "Genres").
pub struct MoodGroup {
    pub title: String,
    pub moods: Vec<Mood>,
}
/// One of its categories: its browse params, and the colour of its stripe (ARGB).
pub struct Mood {
    pub title: String,
    pub params: String,
    pub color: u32,
}
/// A category's page: shelves of playlists.
pub struct MoodPage {
    pub params: String,
    pub title: String,
    pub shelves: Vec<Shelf>,
}
pub async fn moods(api: &Api, auth: bool) -> anyhow::Result<Vec<MoodGroup>> {
    Ok(parse_moods(&api.call("browse", json!({ "browseId": "FEmusic_moods_and_genres" }), auth).await?))
}
pub(super) fn parse_moods(v: &Value) -> Vec<MoodGroup> {
    let sec = &v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"];
    arr(&sec["contents"])
        .iter()
        .filter_map(|s| {
            let g = &s["gridRenderer"];
            let title = text(&g["header"]["gridHeaderRenderer"]["title"])?;
            let moods: Vec<Mood> = arr(&g["items"])
                .iter()
                .filter_map(|i| {
                    let b = &i["musicNavigationButtonRenderer"];
                    let params = b["clickCommand"]["browseEndpoint"]["params"].as_str()?.to_owned();
                    Some(Mood { title: text(&b["buttonText"])?, params, color: b["solid"]["leftStripeColor"].as_u64().unwrap_or(0) as u32 })
                })
                .collect();
            (!moods.is_empty()).then_some(MoodGroup { title, moods })
        })
        .collect()
}
pub async fn mood(api: &Api, params: &str, auth: bool) -> anyhow::Result<MoodPage> {
    let v = api.call("browse", json!({ "browseId": "FEmusic_moods_and_genres_category", "params": params }), auth).await?;
    Ok(parse_mood(&v, params))
}
pub(super) fn parse_mood(v: &Value, params: &str) -> MoodPage {
    let sec = &v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"];
    MoodPage { params: params.to_owned(), title: text(&v["header"]["musicHeaderRenderer"]["title"]).unwrap_or_default(), shelves: shelves(&sec["contents"]) }
}
/// Whether podcasts are shown (Settings › Playback › Show podcasts). Off, the app is as
/// it was before it knew of them: no Podcasts chip on Home, and shows and episodes are
/// left out wherever YouTube Music lists them.
pub(super) static PODCASTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_podcasts(on: bool) {
    PODCASTS.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub fn podcasts() -> bool {
    PODCASTS.load(std::sync::atomic::Ordering::Relaxed)
}
/// A podcast show's page id is "MPSP" and its playlist's id. It's kept whole as the
/// playlist's id here, since the show's page is what lists its episodes; this is the
/// playlist id itself, for what YouTube takes that by (saving it, sharing it).
pub fn list_id(id: &str) -> &str {
    id.strip_prefix(SHOW_PREFIX).unwrap_or(id)
}
pub(super) const SHOW_PREFIX: &str = "MPSP";
// ----------------------------------------------------------------------- search
/// `search` filters, as the chips on music.youtube.com's results set them.
pub enum Filter {
    Songs,
    Albums,
    Artists,
    /// Playlists made by YouTube Music (not the community ones).
    Playlists,
    /// Playlists made by YouTube Music's listeners, which the site keeps on their own
    /// shelf.
    Community,
    Videos,
    /// Podcast shows.
    Podcasts,
    /// Podcast episodes.
    Episodes,
}
impl Filter {
    fn params(&self) -> &'static str {
        match self {
            Filter::Songs => "EgWKAQIIAWoQEAMQBBAJEAoQBRAREBAQFQ%3D%3D",
            Filter::Albums => "EgWKAQIYAWoQEAMQBBAJEAoQBRAREBAQFQ%3D%3D",
            Filter::Artists => "EgWKAQIgAWoQEAMQBBAJEAoQBRAREBAQFQ%3D%3D",
            Filter::Playlists => "EgeKAQQoADgBahIQAxAEEAkQDhAKEAUQERAQEBU%3D",
            Filter::Community => "EgeKAQQoAEABahIQAxAEEAkQDhAKEAUQERAQEBU%3D",
            Filter::Videos => "EgWKAQIQAWoQEAMQBBAJEAoQBRAREBAQFQ%3D%3D",
            Filter::Podcasts => "EgWKAQJQAWoQEAMQBBAJEAoQBRAREBAQFQ%3D%3D",
            Filter::Episodes => "EgWKAQJIAWoQEAMQBBAJEAoQBRAREBAQFQ%3D%3D",
        }
    }
}
pub(super) async fn search_as(api: &Api, query: &str, filter: Filter, auth: bool) -> anyhow::Result<Vec<Value>> {
    let mut v = api.call("search", json!({ "query": query, "params": filter.params() }), auth).await?;
    let sections = &mut v["contents"]["tabbedSearchResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"];
    // Rows are taken out of the response rather than cloned: a search fans out over six
    // filters at once, and each row's JSON is deep.
    let mut rows = Vec::new();
    let mut token = None;
    if let Some(sections) = sections.as_array_mut() {
        for s in sections {
            if token.is_none() {
                token = s["musicShelfRenderer"]["continuations"][0]["nextContinuationData"]["continuation"]
                    .as_str()
                    .map(str::to_owned);
            }
            if let Some(contents) = s["musicShelfRenderer"]["contents"].as_array_mut() {
                rows.append(contents);
            }
        }
    }
    if let Some(token) = token
        && let Ok(mut next) = api.call("search", json!({ "continuation": token }), auth).await
        && let Some(contents) = next["continuationContents"]["musicShelfContinuation"]["contents"].as_array_mut()
    {
        rows.append(contents);
    }
    Ok(rows)
}
/// `auth`: as the signed-in account, which adds the query to its search history.
pub async fn search_songs(api: &Api, query: &str, auth: bool) -> anyhow::Result<Vec<Track>> {
    Ok(search_as(api, query, Filter::Songs, auth).await?.iter().filter_map(|i| list_item(&i["musicResponsiveListItemRenderer"])).collect())
}
/// Videos for a search: music videos and plain uploads, which song results leave out.
pub async fn search_videos(api: &Api, query: &str, auth: bool) -> anyhow::Result<Vec<Track>> {
    Ok(search_as(api, query, Filter::Videos, auth).await?.iter().filter_map(|i| list_item(&i["musicResponsiveListItemRenderer"])).collect())
}
/// Podcast episodes for a search.
pub async fn search_episodes(api: &Api, query: &str, auth: bool) -> anyhow::Result<Vec<Track>> {
    Ok(search_as(api, query, Filter::Episodes, auth).await?.iter().filter_map(|i| episode_row(&i["musicResponsiveListItemRenderer"])).collect())
}
/// Song or video rows, searched as the signed-in account: signed-out searches miss
/// some major-label releases entirely (the Spotify transfer needs those).
pub async fn search_tracks_signed_in(api: &Api, query: &str, filter: Filter) -> anyhow::Result<Vec<Track>> {
    Ok(search_as(api, query, filter, true).await?.iter().filter_map(|i| list_item(&i["musicResponsiveListItemRenderer"])).collect())
}
pub async fn search_cards(api: &Api, query: &str, filter: Filter, auth: bool) -> anyhow::Result<Vec<Card>> {
    Ok(search_as(api, query, filter, auth).await?.iter().filter_map(|i| list_card(&i["musicResponsiveListItemRenderer"])).collect())
}
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub text: String,
    /// A past search of the signed-in account: the token that removes it from the
    /// account's search history.
    pub forget: Option<String>,
}
/// Search terms for `input`, and the songs, videos, artists and albums it most likely
/// means. Signed in, the account's matching past searches come first, and an empty
/// `input` gives just those (its recent searches).
pub async fn suggestions(api: &Api, input: &str, auth: bool) -> anyhow::Result<(Vec<Suggestion>, Vec<Card>)> {
    let v = api.call("music/get_search_suggestions", json!({ "input": input }), auth).await?;
    Ok((parse_suggestions(&v), parse_suggested_hits(&v)))
}
/// The answer's second section: what the typed words most likely mean, as rows.
pub(super) fn parse_suggested_hits(v: &Value) -> Vec<Card> {
    parse_suggested_hits_with(v, podcasts())
}
/// [`parse_suggested_hits`], with podcasts shown or not.
pub(super) fn parse_suggested_hits_with(v: &Value, podcasts: bool) -> Vec<Card> {
    arr(&v["contents"][1]["searchSuggestionsSectionRenderer"]["contents"]).iter().filter_map(|i| suggested_hit(&i["musicResponsiveListItemRenderer"], podcasts)).collect()
}
/// An artist or album opens its page; a song, video or episode plays. Episodes only
/// with podcasts shown, by their show as search results have them.
pub(super) fn suggested_hit(r: &Value, podcasts: bool) -> Option<Card> {
    if let Some(c) = list_card(r) {
        return Some(c);
    }
    let detail = &r["flexColumns"][1]["musicResponsiveListItemFlexColumnRenderer"]["text"];
    let subtitle = || runs(detail).filter_map(|r| r["text"].as_str()).collect::<String>();
    // An episode names its show where a song names its artists.
    if !show_links(detail).is_empty() {
        let t = episode_row(r).filter(|_| podcasts)?;
        return Some(Card { title: t.title.clone(), subtitle: subtitle(), thumbs: t.thumbs.clone(), round: false, links: t.artists.clone(), target: Target::Song(t) });
    }
    let mut t = list_item(r)?;
    // These rows lead with their kind ("Song • Daft Punk • 401M plays"), in the language
    // asked for: not an artist, whatever it's called.
    let mut lead = runs(detail);
    if let (Some(kind), Some(dot)) = (lead.next(), lead.next())
        && kind["navigationEndpoint"].is_null()
        && dot["text"].as_str().is_some_and(|s| s.trim() == "•")
    {
        let kind = kind["text"].as_str().unwrap_or_default();
        if t.artists.first().is_some_and(|a| a.id.is_none() && a.name == kind) {
            t.artists.remove(0);
        }
    }
    Some(Card { title: t.title.clone(), subtitle: subtitle(), thumbs: t.thumbs.clone(), round: false, links: t.artists.clone(), target: Target::Song(t) })
}
pub(super) fn parse_suggestions(v: &Value) -> Vec<Suggestion> {
    let items = &v["contents"][0]["searchSuggestionsSectionRenderer"]["contents"];
    arr(items)
        .iter()
        .filter_map(|i| {
            let past = &i["historySuggestionRenderer"];
            let r = if past.is_null() { &i["searchSuggestionRenderer"] } else { past };
            Some(Suggestion {
                text: text(&r["suggestion"])?,
                forget: past["serviceEndpoint"]["feedbackEndpoint"]["feedbackToken"].as_str().map(str::to_owned),
            })
        })
        .collect()
}
/// Remove a past search from the account's search history.
pub async fn forget_search(api: &Api, token: &str) -> anyhow::Result<()> {
    let v = api.call_signed_in("feedback", json!({ "feedbackTokens": [token] })).await?;
    anyhow::ensure!(v["feedbackResponses"][0]["isProcessed"] == true, "YouTube Music didn't remove it");
    Ok(())
}
// ------------------------------------------------------------- albums, playlists
pub async fn album(api: &Api, id: &str) -> anyhow::Result<Collection> {
    if uploaded(id) {
        return upload_album(api, id).await;
    }
    let v = api.call("browse", json!({ "browseId": id }), false).await?;
    let (mut a, videos) = parse_album(&v, id).ok_or_else(|| anyhow::anyhow!("YouTube Music returned an empty album"))?;
    if !videos.is_empty() {
        songs_for_videos(&mut a, &videos).await;
    }
    Ok(a)
}
// ------------------------------------------------------------- song versions
/// The song version of a music video from YouTube's own pair: for Premium accounts, the
/// queue wraps a music video together with its song (`counterpart`). Other accounts get
/// no pairs, so this is `None` for them.
pub async fn paired_song(api: &Api, video_id: &str) -> anyhow::Result<Option<Track>> {
    let body = json!({"videoId": video_id, "isAudioOnly": true, "enablePersistentPlaylistPanel": true});
    let v = api.call_signed_in("next", body).await?;
    Ok(parse_paired_song(&v, video_id))
}
pub(super) fn parse_paired_song(v: &Value, video_id: &str) -> Option<Track> {
    counterparts(v, video_id).map(half).find(|r| video_type(&[&r["navigationEndpoint"]]) == Some("MUSIC_VIDEO_TYPE_ATV")).and_then(panel_item)
}
/// A song's music video, and where the song's start comes in it.
#[derive(Clone, Debug, PartialEq)]
pub struct MusicVideo {
    pub video: Track,
    /// The video's place at the song's start, in milliseconds: later for an intro before
    /// the song, earlier for a song that opens with what the video cut. 0 when not known.
    pub offset_ms: i64,
}
/// The music video of a song from YouTube's own pair, as [`paired_song`] the other way
/// round: Premium accounts only, `None` for others.
pub async fn paired_video(api: &Api, song_id: &str) -> anyhow::Result<Option<MusicVideo>> {
    let body = json!({"videoId": song_id, "isAudioOnly": true, "enablePersistentPlaylistPanel": true});
    let v = api.call_signed_in("next", body).await?;
    Ok(parse_paired_video(&v, song_id))
}
pub(super) fn parse_paired_video(v: &Value, song_id: &str) -> Option<MusicVideo> {
    let c = counterparts(v, song_id).find(|c| music_video(&[&half(c)["navigationEndpoint"]]))?;
    let video = panel_item(half(c))?;
    // The pair lines the two up: this far into the song is that far into the video.
    let seg = &c["segmentMap"]["segment"][0];
    let ms = |key: &str| seg[key].as_str().and_then(|n| n.parse::<i64>().ok());
    let offset_ms = ms("counterpartVideoStartTimeMilliseconds").zip(ms("primaryVideoStartTimeMilliseconds")).map_or(0, |(video, song)| video - song);
    Some(MusicVideo { video, offset_ms })
}
/// The other version itself, in a pair from [`counterparts`].
pub(super) fn half(counterpart: &Value) -> &Value {
    &counterpart["counterpartRenderer"]["playlistPanelVideoRenderer"]
}
/// What a `next` answer pairs with `video_id`: its other version, on Premium accounts,
/// with the `segmentMap` that lines the two up.
pub(super) fn counterparts<'a>(v: &'a Value, video_id: &str) -> impl Iterator<Item = &'a Value> {
    let panel = &v["contents"]["singleColumnMusicWatchNextResultsRenderer"]["tabbedRenderer"]["watchNextTabbedResultsRenderer"]["tabs"][0]
        ["tabRenderer"]["content"]["musicQueueRenderer"]["content"]["playlistPanelRenderer"];
    let id = video_id.to_owned();
    arr(&panel["contents"])
        .iter()
        .map(|i| &i["playlistPanelVideoWrapperRenderer"])
        .filter(move |w| w["primaryRenderer"]["playlistPanelVideoRenderer"]["videoId"] == id.as_str())
        .flat_map(|w| arr(&w["counterpart"]))
}
/// The song version of a music video, by a signed-out search (a signed-in one would
/// land in the account's search history). Only a sure match counts: [`same_song`], and with
/// `clean` only one that isn't explicit (an album's clean edit is often among the hits).
pub async fn searched_song(api: &Api, video: &Track, clean: bool) -> anyhow::Result<Option<Track>> {
    let title = without_artist(&song_title(&video.title), video);
    let query = match video.artists.first() {
        Some(a) => format!("{title} {}", a.name),
        None => return Ok(None),
    };
    let hits = search_songs(api, &query, false).await?;
    Ok(hits.into_iter().take(5).find(|h| same_song(video, h) && !(clean && h.explicit)))
}
/// The song Shazam heard (its title, and its artists in one line), by a signed-out search:
/// every call this app makes is in English, and Shazam's titles aren't translated. A sure
/// match ([`heard_as`]) if there is one, else the top hit (`Err`), if any.
pub async fn recognized_song(api: &Api, title: &str, artist: &str) -> anyhow::Result<Result<Track, Option<Track>>> {
    let mut hits = search_songs(api, &format!("{title} {artist}"), false).await?;
    Ok(match hits.iter().take(5).position(|h| heard_as(title, artist, h)) {
        Some(i) => Ok(hits.swap_remove(i)),
        None => Err(hits.into_iter().next()),
    })
}
/// Whether `hit` is the song Shazam calls `title` by `artist`: [`same_song`]'s checks on
/// the title, and the song's lead artist credited in Shazam's line ("Calvin Harris feat.
/// Rihanna"): a guest alone could be on another song of that name. Not its length check:
/// Shazam doesn't say how long the song is.
pub(super) fn heard_as(title: &str, artist: &str, hit: &Track) -> bool {
    let base = base_title(title);
    let credit = Link { name: artist.to_owned(), id: None };
    !hit.music_video
        && !base.is_empty()
        && base == base_title(&hit.title)
        && variants(title) == variants(&hit.title)
        && qualifiers_agree(title, &hit.title)
        && hit.artists.first().is_some_and(|a| same_artist(a, &credit))
}
/// The music video of a song, by a signed-out videos search (signed in, it would land in
/// the account's search history). Only an official music video that's a sure match
/// counts: [`same_song`], the other way round.
pub async fn searched_video(api: &Api, song: &Track) -> anyhow::Result<Option<Track>> {
    let Some(artist) = song.artists.first().filter(|_| song.duration.is_some() && !song.has_video()) else { return Ok(None) };
    let hits = search_videos(api, &format!("{} {}", song.title, artist.name), false).await?;
    Ok(sure_video(song, hits))
}
/// Among the first few hits only: further down, a match is more likely another recording.
pub(super) fn sure_video(song: &Track, hits: Vec<Track>) -> Option<Track> {
    hits.into_iter().take(5).find(|h| h.music_video && same_song(h, song))
}
/// Where a search looks, as the tabs over music.youtube.com's results do: all of YouTube
/// Music, or only the signed-in account's library or its uploads.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Scope {
    #[default]
    Everywhere,
    Library,
    Uploads,
}
/// What a search of your library or your uploads found: rows that play (episodes apart,
/// with podcasts shown) and the pages it can open.
#[derive(Default)]
pub struct ScopedResults {
    pub tracks: Vec<Track>,
    pub episodes: Vec<Track>,
    pub cards: Vec<Card>,
}
/// Search only your library or only your uploads, as the account (so the query goes into
/// its search history, as on the website).
pub async fn search_in(api: &Api, query: &str, scope: Scope) -> anyhow::Result<ScopedResults> {
    let params = match scope {
        Scope::Everywhere => anyhow::bail!("not a search of your own music"),
        Scope::Library => "agIYBA%3D%3D",
        Scope::Uploads => "agIYAw%3D%3D",
    };
    let v = api.call_signed_in("search", json!({ "query": query, "params": params })).await?;
    Ok(parse_scoped(&v))
}
pub(super) fn parse_scoped(v: &Value) -> ScopedResults {
    let mut out = ScopedResults::default();
    // Only the picked tab holds results; the others are links to their own search.
    let tabs = arr(&v["contents"]["tabbedSearchResultsRenderer"]["tabs"]);
    let Some(tab) = tabs.iter().map(|t| &t["tabRenderer"]).find(|t| t["selected"] == true) else { return out };
    let sections = arr(&tab["content"]["sectionListRenderer"]["contents"]);
    for r in sections.iter().flat_map(|s| arr(&s["musicShelfRenderer"]["contents"])).map(|i| &i["musicResponsiveListItemRenderer"]) {
        if !r["navigationEndpoint"].is_null() {
            out.cards.extend(list_card(r));
        } else if video_type(&[&r["overlay"], &r["flexColumns"][0]]) == Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE") {
            out.episodes.extend(episode_row(r).filter(|_| podcasts()));
        } else {
            out.tracks.extend(list_item(r));
        }
    }
    out
}
/// Whether `hit` (a song from a search) is the song of the music video `video`: the same
/// title once the video's own markings are off, the same kind of recording (no live,
/// remix, cover, clean… on one side only), everyone on the video credited on the song,
/// and a length that fits. A video can run longer (an intro, a skit), and often shorter:
/// many are cut down from the song.
pub(super) fn same_song(video: &Track, hit: &Track) -> bool {
    let title = without_artist(&song_title(&video.title), video);
    let base = base_title(&title);
    let fits = match (video.duration, hit.duration) {
        (Some(v), Some(s)) => s + 30.max(v / 5) >= v && s <= v * 2,
        _ => false,
    };
    !hit.music_video
        && !base.is_empty()
        && base == base_title(&hit.title)
        // The whole title: "Song | Acoustic Version" says what the cut-off part is.
        && variants(&video.title) == variants(&hit.title)
        && qualifiers_agree(&title, &hit.title)
        && !video.artists.is_empty()
        && video.artists.iter().all(|a| hit.artists.iter().any(|b| same_artist(a, b)))
        && fits
}
/// Bracketed parts on one title only must be ones that don't change the recording: a
/// featured artist, where it's from, a remaster. "(Clean)" against "(Explicit)", "(A Deal
/// With God)" or "(7" Mix)" on one side only: not sure enough.
pub(super) fn qualifiers_agree(a: &str, b: &str) -> bool {
    let harmless = |q: &String| {
        let w: Vec<&str> = q.split(' ').collect();
        matches!(w.first(), Some(&("feat" | "ft" | "featuring" | "with" | "from")))
            || w.iter().any(|w| w.starts_with("remaster"))
            || w.iter().all(|w| w.bytes().all(|c| c.is_ascii_digit()))
    };
    let (qa, qb) = (qualifiers(a), qualifiers(b));
    qa.iter().filter(|q| !qb.contains(q)).chain(qb.iter().filter(|q| !qa.contains(q))).all(harmless)
}
/// The words of each bracketed part of a title.
pub(super) fn qualifiers(title: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut depth, mut part) = (0u32, String::new());
    for c in title.chars() {
        match c {
            '(' | '[' => {
                if depth == 0 {
                    part.clear();
                }
                depth += 1;
            }
            ')' | ']' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.push(words(&part));
                }
            }
            _ if depth > 0 => part.push(c),
            _ => {}
        }
    }
    out
}
/// A title without the "Artist - " some music videos lead with.
pub(super) fn without_artist(title: &str, video: &Track) -> String {
    let Some((lead, rest)) = title.split_once(" - ") else { return title.to_owned() };
    let lead = words(lead);
    if !rest.trim().is_empty() && video.artists.iter().any(|a| words(&a.name) == lead) { rest.trim().to_owned() } else { title.to_owned() }
}
/// The same artist: the same artist page, or the same name, also as one of the names
/// in an unlinked credit ("Asha Bhosle | Bhupinder"). Not a name inside a longer one
/// ("Queen Tribute Band").
pub(super) fn same_artist(a: &Link, b: &Link) -> bool {
    if a.id.is_some() && a.id == b.id {
        return true;
    }
    let name = words(&a.name);
    let lower = b.name.to_lowercase();
    let parts = [" | ", " & ", ", ", " x ", " feat. ", " ft. ", " and ", " with "].iter().fold(vec![lower.as_str()], |parts, sep| parts.iter().flat_map(|p| p.split(sep)).collect());
    // The whole credit too: "Simon & Garfunkel" is one artist.
    !name.is_empty() && std::iter::once(lower.as_str()).chain(parts).any(|p| words(p) == name)
}
/// A music video's title without what marks it as a video: "(Official Video)", "[4K]",
/// "| Lyric Video", "Official Music Video" at the end.
pub(super) fn song_title(title: &str) -> String {
    const VIDEO_WORDS: &[&str] = &[
        "official", "video", "music", "lyric", "lyrics", "lyrical", "audio", "visualizer", "visualiser", "hd", "4k", "hq", "mv", "clip", "videoclip",
        "officiel", "full", "song", "with",
    ];
    const TRAILING: &[&str] = &["official music video", "official lyric video", "official video", "official audio", "official visualizer", "music video", "lyric video", "lyrical video", "video song", "full video"];
    let mut parts = title.split(" | ");
    let mut t = parts.next().unwrap_or(title).to_owned();
    for part in parts {
        if !words(part).split_whitespace().all(|w| VIDEO_WORDS.contains(&w)) {
            t.push_str(" | ");
            t.push_str(part);
        }
    }
    // Bracketed parts only about the video ("(Remix Official Video)" says more: it stays).
    let mut out = String::new();
    let mut rest = t.as_str();
    while let Some(open) = rest.find(['(', '[']) {
        let close = if rest[open..].starts_with('(') { ')' } else { ']' };
        let Some(len) = rest[open..].find(close) else { break };
        let inner = &rest[open + 1..open + len];
        out.push_str(&rest[..open]);
        if !words(inner).split(' ').all(|w| VIDEO_WORDS.contains(&w)) {
            out.push_str(&rest[open..=open + len]);
        }
        rest = &rest[open + len + 1..];
    }
    out.push_str(rest);
    t = out.trim().to_owned();
    loop {
        let ends_with = |p: &&str| t.len() >= p.len() && t.is_char_boundary(t.len() - p.len()) && t[t.len() - p.len()..].eq_ignore_ascii_case(p);
        let Some(cut) = TRAILING.iter().find(|p| ends_with(p)).map(|p| t.len() - p.len()) else { break };
        let shorter = t[..cut].trim_end_matches(|c: char| c.is_whitespace() || "-–|:\"'".contains(c)).to_owned();
        if shorter.is_empty() {
            break;
        }
        t = shorter;
    }
    t
}
/// The title's words without anything in brackets ("(feat. X)", "(2009 Remaster)").
pub(super) fn base_title(title: &str) -> String {
    let mut out = String::new();
    let mut depth = 0u32;
    for c in title.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    words(&out)
}
/// Words that make a recording something other than the song itself.
pub(super) fn variants(title: &str) -> Vec<String> {
    const VARIANTS: &[&str] = &[
        "live", "acoustic", "remix", "remixed", "cover", "instrumental", "karaoke", "sped", "slowed", "reverb", "nightcore", "8d", "demo",
        "unplugged", "orchestral", "extended", "version", "mashup", "rehearsal", "edit", "mix", "rework", "bootleg",
    ];
    let mut found: Vec<String> = words(title).split(' ').filter(|w| VARIANTS.contains(w)).map(str::to_owned).collect();
    found.sort();
    found.dedup();
    found
}
/// Lowercase words, punctuation dropped ("Don't" = "dont").
pub(super) fn words(s: &str) -> String {
    let kept: String = s.to_lowercase().chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}
/// Some albums list music videos where the album has the songs too (all of Tame
/// Impala's Currents does): swap in the album's song at the same position. The Android
/// VR client lists an album's playlist as the album's songs, in album order, without a
/// sign-in; one request for the whole album.
pub(super) async fn songs_for_videos(a: &mut Collection, videos: &[usize]) {
    let Some(list) = a.save_id.clone().filter(|l| l.starts_with("OLAK")) else { return };
    let songs = match crate::innertube::album_queue(&crate::proxy::http(), &list).await {
        Ok(q) => album_songs(&q),
        Err(e) => {
            log::debug!("album {}: Android VR song list failed: {e:#}", a.id);
            None
        }
    };
    // All or nothing on the count: a row the page leaves out would shift every pair after it.
    let Some(songs) = songs.filter(|s| s.len() == a.tracks.len()) else {
        log::info!("album {}: no song list that lines up with its {} rows; playing as listed", a.id, a.tracks.len());
        return;
    };
    let swapped = swap_songs(a, videos, &songs);
    log::info!("album {}: {swapped} of {} music videos swapped for the songs", a.id, videos.len());
}
/// A song of an album, as the Android VR client lists it.
#[derive(Debug, PartialEq)]
pub(super) struct AlbumSong {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) duration: Option<u32>,
}
/// The songs of an album in album order, from [`crate::innertube::album_queue`]. `None`
/// unless every entry reads: they're matched to the page's rows by position.
pub(super) fn album_songs(v: &Value) -> Option<Vec<AlbumSong>> {
    let list = &v["contents"]["singleColumnWatchNextResults"]["playlist"]["playlist"];
    // The same id also opens the album artist's Top Songs ("Song - …").
    if !list["title"].as_str()?.starts_with("Album") {
        return None;
    }
    arr(&list["contents"])
        .iter()
        .map(|e| {
            let r = &e["playlistPanelVideoRenderer"];
            Some(AlbumSong {
                id: r["videoId"].as_str()?.to_owned(),
                title: text(&r["title"])?,
                duration: text(&r["lengthText"]).and_then(|l| parse_duration(&l)),
            })
        })
        .collect()
}
/// Swaps each music video row (`videos`) for the song at its position in `songs` (one
/// per row), when the titles agree. Returns how many changed.
pub(super) fn swap_songs(a: &mut Collection, videos: &[usize], songs: &[AlbumSong]) -> usize {
    let mut swapped = 0;
    for &i in videos {
        let (Some(t), Some(s)) = (a.tracks.get_mut(i), songs.get(i)) else { continue };
        if t.id != s.id && same_title(&t.title, &s.title) {
            (t.id, t.duration) = (s.id.clone(), s.duration.or(t.duration));
            (t.music_video, t.video) = (false, false);
            swapped += 1;
        }
    }
    swapped
}
/// Titles equal but for case, punctuation ("Don't" = "Dont"), spacing and the guests: the
/// song list leaves out "(feat. …)" ("Levitating" for "Levitating (feat. DaBaby)").
pub(super) fn same_title(a: &str, b: &str) -> bool {
    let (a, b) = (words(without_guests(a)), words(without_guests(b)));
    !a.is_empty() && a == b
}
/// The title without a closing "(feat. …)", "(ft. …)" or "[featuring …]".
pub(super) fn without_guests(s: &str) -> &str {
    let s = s.trim_end();
    if let Some(open) = s.rfind(['(', '['])
        && s.ends_with([')', ']'])
    {
        let inner = s[open + 1..].to_lowercase();
        if ["feat", "ft."].iter().any(|p| inner.starts_with(p)) {
            return s[..open].trim_end();
        }
    }
    s
}
/// What to look a song's lyrics up by where only names match (LRCLib): its title without
/// what marks a music video, a leading "Artist - " or a closing "(feat. …)", and its first
/// artist.
pub fn lyrics_names(t: &Track) -> (String, String) {
    let title = without_artist(&song_title(&t.title), t);
    (without_guests(&title).to_owned(), t.artists.first().map(|a| a.name.clone()).unwrap_or_default())
}
/// The album, and which of its rows are music videos rather than songs.
pub(super) fn parse_album(v: &Value, id: &str) -> Option<(Collection, Vec<usize>)> {
    let two = &v["contents"]["twoColumnBrowseResultsRenderer"];
    let h = header(two)?;
    let title = text(&h["title"])?;
    let words: Vec<String> = runs(&h["subtitle"]).filter_map(|r| r["text"].as_str()).filter(|t| t.trim() != "•").map(str::to_owned).collect();
    let kind = words.first().cloned().unwrap_or_else(|| "Album".into());
    let year = words.iter().rev().find(|w| w.len() == 4 && w.bytes().all(|b| b.is_ascii_digit())).cloned();
    let artists = links(&h["straplineTextOne"]);
    let names = artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
    let subtitle = [Some(kind), (!names.is_empty()).then_some(names), year].into_iter().flatten().collect::<Vec<_>>().join(" • ");
    let thumbs = thumbs(&h["thumbnail"]["musicThumbnailRenderer"]);
    let link = Link { name: title.clone(), id: Some(id.to_owned()) };
    let rows = arr(&two["secondaryContents"]["sectionListRenderer"]["contents"]).iter().flat_map(|s| arr(&s["musicShelfRenderer"]["contents"]));
    let rows: Vec<(Track, bool)> = rows.filter_map(|i| Some((list_item(&i["musicResponsiveListItemRenderer"])?, is_video(i)))).collect();
    let videos = rows.iter().enumerate().filter(|(_, (_, video))| *video).map(|(i, _)| i).collect();
    let tracks = rows.into_iter().map(|(t, _)| album_song(t, &thumbs, &artists, &link)).collect();
    // The album's playlist ID, which saving it to the library needs.
    let save_id = arr(&h["buttons"]).iter().find_map(|b| {
        let play = &b["musicPlayButtonRenderer"]["playNavigationEndpoint"];
        [&play["watchPlaylistEndpoint"], &play["watchEndpoint"], &b["downloadButtonRenderer"]["command"]["offlinePlaylistEndpoint"]]
            .iter()
            .find_map(|e| e["playlistId"].as_str())
            .map(str::to_owned)
    });
    let a = Collection {
        id: id.to_owned(),
        is_album: true,
        save_id,
        title,
        subtitle,
        artists,
        description: text(&h["description"]["musicDescriptionShelfRenderer"]["description"]),
        thumbs,
        tracks,
        set_ids: Vec::new(),
        count: None,
        owned: false,
        sorts: Vec::new(),
    };
    Some((a, videos))
}
/// An album's row, with what it leaves out because the header already says it.
pub(super) fn album_song(mut t: Track, thumbs: &[Thumb], artists: &[Link], album: &Link) -> Track {
    if t.thumbs.is_empty() {
        t.thumbs = thumbs.to_vec();
    }
    if t.artists.is_empty() {
        t.artists = artists.to_vec();
    }
    t.album.get_or_insert_with(|| album.clone());
    t
}
/// A playlist (including mixes and Liked Music), with up to `limit` tracks (`None`: all of them).
pub async fn playlist(api: &Api, id: &str, auth: bool, limit: Option<usize>) -> anyhow::Result<Collection> {
    let (mut pl, mut token, limit) = playlist_start(api, id, auth, limit).await?;
    while pl.tracks.len() < limit {
        let Some(t) = token.take() else { break };
        let (more, ids, next) = playlist_more(api, &t, auth).await?;
        if more.is_empty() {
            break;
        }
        pl.tracks.extend(more);
        pl.set_ids.extend(ids);
        token = next;
    }
    pl.tracks.truncate(limit);
    pl.set_ids.truncate(limit);
    Ok(pl)
}
/// The songs saved to the library, as Library › Songs lists them on the website: liked
/// ones, and the songs of albums and playlists saved there too. Loaded and kept like a
/// playlist, under this id.
pub const LIBRARY_SONGS: &str = "FEmusic_liked_videos";
/// A playlist's first page (about 100 songs), the next page's token, and how many
/// songs to stop at: `limit` (`None`: all), or fewer when the header says so.
pub async fn playlist_start(api: &Api, id: &str, auth: bool, limit: Option<usize>) -> anyhow::Result<(Collection, Option<String>, usize)> {
    if id == LIBRARY_SONGS {
        let v = api.call_signed_in("browse", json!({ "browseId": LIBRARY_SONGS })).await?;
        anyhow::ensure!(!crate::ytmapi::logged_out(&v), "Your YouTube sign-in has expired");
        let (c, token) = parse_library_songs(&v);
        return Ok((c, token, limit.unwrap_or(usize::MAX)));
    }
    // A podcast show's own page lists its episodes; a playlist's is "VL" and its id.
    let browse = if id.starts_with(SHOW_PREFIX) { id.to_owned() } else { format!("VL{id}") };
    let v = api.call("browse", json!({ "browseId": browse }), auth).await?;
    let Some((mut pl, token, count)) = parse_playlist(&v, id) else {
        // A session Google has revoked still gets answers, just signed-out ones.
        anyhow::ensure!(!(auth && api.account().is_some() && crate::ytmapi::logged_out(&v)), "Your YouTube sign-in has expired");
        anyhow::bail!("YouTube Music returned an empty playlist");
    };
    // Mixes (RD…) continue without end: stop at the length the header gives, or at 500.
    let all = count.map_or(if id.starts_with("RD") { 500 } else { usize::MAX }, |c| c as usize);
    let limit = limit.map_or(all, |l| l.min(all));
    pl.tracks.truncate(limit);
    pl.set_ids.truncate(limit);
    Ok((pl, token, limit))
}
/// Library › Songs' first page (a "Shuffle all" row, then the songs) and the next page's
/// token; the later pages continue as a playlist's do. None saved yet: no songs.
pub(super) fn parse_library_songs(v: &Value) -> (Collection, Option<String>) {
    let sections = arr(&v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"]);
    let shelf = sections.iter().map(|s| &s["musicShelfRenderer"]).find(|s| !s.is_null());
    let (tracks, set_ids, token) = shelf.map(|s| list_page(arr(&s["contents"]))).unwrap_or_default();
    let token = token.or_else(|| shelf.and_then(continuation));
    let c = Collection {
        id: LIBRARY_SONGS.to_owned(),
        is_album: false,
        save_id: None,
        title: String::new(),
        subtitle: String::new(),
        artists: Vec::new(),
        description: None,
        thumbs: Vec::new(),
        tracks,
        set_ids,
        count: None,
        owned: false,
        sorts: Vec::new(),
    };
    (c, token)
}
/// The playlist page after `token`: its songs, their entry ids, and the next token.
/// Each page names the next, so they can only be read one after another.
pub async fn playlist_more(api: &Api, token: &str, auth: bool) -> anyhow::Result<(Vec<Track>, Vec<Option<String>>, Option<String>)> {
    let v = api.call("browse", json!({ "continuation": token }), auth).await?;
    Ok(playlist_continuation(&v))
}
/// The page, the next page's token, and the song count from the header.
pub(super) fn parse_playlist(v: &Value, id: &str) -> Option<(Collection, Option<String>, Option<u64>)> {
    let two = &v["contents"]["twoColumnBrowseResultsRenderer"];
    let h = header(two)?;
    let shelf = &two["secondaryContents"]["sectionListRenderer"]["contents"][0];
    let shelf = if shelf["musicPlaylistShelfRenderer"].is_null() { &shelf["musicShelfRenderer"] } else { &shelf["musicPlaylistShelfRenderer"] };
    let (tracks, set_ids, token) = list_page(arr(&shelf["contents"]));
    let token = token.or_else(|| continuation(shelf));
    // The owner: a channel avatar row on newer pages, a strapline on older ones.
    let face = &h["facepile"]["avatarStackViewModel"];
    let owner = face["text"]["content"].as_str().map(|name| Link {
        name: name.to_owned(),
        id: face["rendererContext"]["commandContext"]["onTap"]["innertubeCommand"]["browseEndpoint"]["browseId"].as_str().map(str::to_owned),
    });
    let owners: Vec<Link> = owner.into_iter().chain(links(&h["straplineTextOne"])).collect();
    let count = runs(&h["secondSubtitle"])
        .filter_map(|r| r["text"].as_str())
        .find(|t| ["song", "track", "episode", "video"].iter().any(|w| t.contains(w)))
        .and_then(|t| t.split_whitespace().next()?.replace(',', "").parse::<u64>().ok());
    let sub: Vec<String> = owners.first().map(|o| o.name.clone()).into_iter().collect();
    let count = count.or(Some(tracks.len() as u64));
    let thumb = &h["thumbnail"];
    let thumb = if thumb["musicThumbnailRenderer"].is_null() { &thumb["croppedSquareThumbnailRenderer"] } else { &thumb["musicThumbnailRenderer"] };
    Some((
        Collection {
            id: id.to_owned(),
            is_album: false,
            save_id: None,
            title: text(&h["title"])?,
            subtitle: sub.join(" • "),
            count,
            artists: owners.into_iter().filter(|o| o.id.is_some()).collect(),
            description: text(&h["description"]["musicDescriptionShelfRenderer"]["description"]),
            thumbs: thumbs(thumb),
            tracks,
            set_ids,
            owned: owned(two),
            sorts: sorts(shelf),
        },
        token,
        count,
    ))
}
/// Your own playlist's sort menu, with what each order sends to save it. Other lists'
/// menus (Liked Music's, others' playlists') can't be saved, so they're left out.
pub(super) fn sorts(shelf: &Value) -> Vec<crate::backend::PlaylistSort> {
    let menu = &shelf["header"]["musicSideAlignedItemRenderer"]["startItems"][0]["sortFilterSubMenuRenderer"]["subMenuItems"];
    arr(menu)
        .iter()
        .filter_map(|item| {
            let actions = &item["serviceEndpoint"]["playlistEditEndpoint"]["actions"];
            Some(crate::backend::PlaylistSort {
                name: item["title"].as_str()?.to_owned(),
                on: item["selected"].as_bool() == Some(true),
                manual: actions[0]["playlistVideoOrder"] == 0,
                actions: actions.is_array().then(|| actions.clone())?,
            })
        })
        .collect()
}
/// Save one of a playlist's sort orders to it (see [`crate::backend::PlaylistSort`]).
pub async fn sort_playlist(api: &Api, id: &str, actions: Value) -> anyhow::Result<()> {
    let answer = write(api, "browse/edit_playlist", json!({"playlistId": id, "actions": actions})).await?;
    anyhow::ensure!(answer["status"].as_str().is_some_and(|s| s.contains("SUCCEEDED")), "YouTube Music didn't confirm the order");
    Ok(())
}
/// The header of an album or playlist page; your own playlists wrap it in an editable one.
pub(super) fn header(two: &Value) -> Option<&Value> {
    let c = &two["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"][0];
    [&c["musicResponsiveHeaderRenderer"], &c["musicEditablePlaylistDetailHeaderRenderer"]["header"]["musicResponsiveHeaderRenderer"]]
        .into_iter()
        .find(|h| !h.is_null())
}
/// Your own playlists have the editable header.
pub(super) fn owned(two: &Value) -> bool {
    !two["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"][0]["musicEditablePlaylistDetailHeaderRenderer"].is_null()
}
pub(super) fn playlist_continuation(v: &Value) -> (Vec<Track>, Vec<Option<String>>, Option<String>) {
    let items = &v["onResponseReceivedActions"][0]["appendContinuationItemsAction"]["continuationItems"];
    if !items.is_null() {
        return list_page(arr(items));
    }
    let cont = &v["continuationContents"];
    // A podcast show's episodes continue as a plain shelf.
    let shelf = if cont["musicPlaylistShelfContinuation"].is_null() { &cont["musicShelfContinuation"] } else { &cont["musicPlaylistShelfContinuation"] };
    let (tracks, ids, token) = list_page(arr(&shelf["contents"]));
    (tracks, ids, token.or_else(|| continuation(shelf)))
}
/// Song rows, each one's playlist entry id (`setVideoId`, what removing it takes), and the
/// token for the next page when the list continues.
pub(super) fn list_page(items: &[Value]) -> (Vec<Track>, Vec<Option<String>>, Option<String>) {
    let (tracks, ids) = items
        .iter()
        .filter_map(|i| {
            let r = &i["musicResponsiveListItemRenderer"];
            if r.is_null() {
                // A podcast show's page lists its episodes this way.
                return Some((episode(&i["musicMultiRowListItemRenderer"])?, None));
            }
            Some((list_item(r)?, r["playlistItemData"]["playlistSetVideoId"].as_str().map(str::to_owned)))
        })
        .unzip();
    (tracks, ids, item_token(items))
}
// ----------------------------------------------------------------------- artists
/// `auth`: ask as the account, so the page says whether it's subscribed.
pub async fn artist(api: &Api, id: &str, auth: bool) -> anyhow::Result<ArtistPage> {
    if uploaded(id) {
        return upload_artist(api, id).await;
    }
    let asked = std::time::Instant::now();
    let body = json!({ "browseId": id });
    // The page is anyone's to see: a session YouTube turns away gets it signed out, the
    // way a revoked one is answered anyway.
    let (v, fell_back) = match api.call("browse", body.clone(), auth).await {
        Err(e) if auth && api.account().is_some() && crate::ytmapi::session_refused(&e) => {
            log::warn!("artist {id} signed in: {e:#}; asking signed out");
            (api.call("browse", body, false).await?, true)
        }
        r => (r?, false),
    };
    let mut page = parse_artist(&v, id).ok_or_else(|| anyhow::anyhow!("YouTube Music returned an empty artist page"))?;
    page.asked = asked;
    if auth && api.account().is_some() && answered_signed_out(fell_back, &v) {
        unknown_subscription(&mut page);
    }
    Ok(page)
}
/// A signed-in ask answered as no one: by the fallback, or a session Google revoked.
pub(super) fn answered_signed_out(fell_back: bool, v: &Value) -> bool {
    fell_back || crate::ytmapi::logged_out(v)
}
/// Whether the account subscribes isn't known: no pill, rather than a Subscribe that
/// would only fail.
pub(super) fn unknown_subscription(page: &mut ArtistPage) {
    page.subscribed = false;
    page.channel_id = None;
}
pub(super) fn parse_artist(v: &Value, id: &str) -> Option<ArtistPage> {
    let h = ["musicImmersiveHeaderRenderer", "musicVisualHeaderRenderer"].iter().map(|k| &v["header"][*k]).find(|h| !h.is_null())?;
    let name = text(&h["title"])?;
    let sub = &h["subscriptionButton"]["subscribeButtonRenderer"];
    let subscribers = text(&sub["subscriberCountText"]).or_else(|| text(&sub["shortSubscriberCountText"])).and_then(|t| count(&t));
    let sections = arr(&v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"]);
    let me = Link { name: name.clone(), id: Some(id.to_owned()) };
    let mut page = ArtistPage {
        id: id.to_owned(),
        banner: thumbs(&h["thumbnail"]["musicThumbnailRenderer"]),
        // The microformat carries the channel's square picture, which the header's
        // (the banner) doesn't.
        avatar: arr(&v["microformat"]["microformatDataRenderer"]["thumbnail"]["thumbnails"]).iter().filter_map(|t| {
            Some(Thumb { url: t["url"].as_str()?.to_owned(), width: t["width"].as_u64().unwrap_or(0) as u32, height: t["height"].as_u64().unwrap_or(0) as u32 })
        }).collect(),
        subscribers,
        subscribed: sub["subscribed"].as_bool().unwrap_or(false),
        channel_id: sub["channelId"].as_str().map(str::to_owned),
        asked: std::time::Instant::now(),
        description: text(&h["description"]),
        top: Vec::new(),
        top_playlist: None,
        albums: Vec::new(),
        library: Vec::new(),
        singles: Vec::new(),
        playlists: Vec::new(),
        similar: Vec::new(),
        videos: Vec::new(),
        albums_more: None,
        singles_more: None,
        name,
    };
    for s in sections {
        let shelf = &s["musicShelfRenderer"];
        if !shelf.is_null() && page.top.is_empty() {
            page.top = arr(&shelf["contents"]).iter().filter_map(|i| list_item(&i["musicResponsiveListItemRenderer"])).collect();
            let ep = if shelf["bottomEndpoint"].is_null() { &shelf["title"]["runs"][0]["navigationEndpoint"] } else { &shelf["bottomEndpoint"] };
            page.top_playlist = ep["browseEndpoint"]["browseId"].as_str().map(|b| b.strip_prefix("VL").unwrap_or(b).to_owned());
            continue;
        }
        if page.description.is_none() {
            page.description = text(&s["musicDescriptionShelfRenderer"]["description"]);
        }
        let carousel = &s["musicCarouselShelfRenderer"];
        let header = &carousel["header"]["musicCarouselShelfBasicHeaderRenderer"];
        // "From your library": its title leads to the artist's songs in your library ("MPLA"
        // and their channel), whatever language it's in.
        if header["title"]["runs"][0]["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str().is_some_and(|b| b.starts_with("MPLA")) {
            page.library = arr(&carousel["contents"]).iter().filter_map(|i| two_row(&i["musicTwoRowItemRenderer"])).collect();
            continue;
        }
        let title = text(&header["title"]).unwrap_or_default();
        // Release shelves list just the year; spell out the kind and artist like elsewhere.
        // Singles (and EPs) keep their own shelf, so each gets its own Show all.
        let singles_shelf = title.starts_with("Single") || title.starts_with("EP");
        let kind = if singles_shelf { "Single" } else { "Album" };
        // The shelf's More button, where YouTube lists everything the artist has for this
        // kind of release (a discography browse). Only the release shelves get one that
        // leads there; other shelves' More opens a playlist or videos, not a discography.
        let more = if singles_shelf || title.starts_with("Album") { more_link(carousel) } else { None };
        let sink = if singles_shelf { &mut page.singles } else { &mut page.albums };
        for card in arr(&carousel["contents"]).iter().filter_map(|i| two_row(&i["musicTwoRowItemRenderer"])) {
            match card.target {
                Target::Album(_) => {
                    let subtitle = [kind, me.name.as_str(), card.subtitle.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" • ");
                    let links = if card.links.is_empty() { vec![me.clone()] } else { card.links.clone() };
                    sink.push(Card { subtitle, links, ..card });
                }
                Target::Playlist(_) => page.playlists.push(card),
                Target::Artist(_) => page.similar.push(card),
                // A video shelf's song cards — covers on user channels are songs (ATV) —
                // stand in for Top songs on a page without any.
                Target::Song(_) => page.videos.push(card),
            }
        }
        // An empty shelf is dropped later; its More survives, since a discography can
        // hold releases the shelf's first ten cards didn't.
        if singles_shelf {
            page.singles_more = more.or(page.singles_more.take());
        } else {
            page.albums_more = more.or(page.albums_more.take());
        }
    }
    Some(page)
}
/// A carousel's More button (`moreContentButton.buttonRenderer`), where it opens a
/// discography browse: the browseId and params that list the whole shelf.
pub(super) fn more_link(carousel: &Value) -> Option<ShelfLink> {
    let nav = &carousel["header"]["musicCarouselShelfBasicHeaderRenderer"]["moreContentButton"]["buttonRenderer"]["navigationEndpoint"];
    let browse_id = nav["browseEndpoint"]["browseId"].as_str()?.trim().to_owned();
    if browse_id.is_empty() {
        return None;
    }
    Some(ShelfLink {
        browse_id,
        params: nav["browseEndpoint"]["params"].as_str().unwrap_or_default().trim().to_owned(),
    })
}
/// An artist shelf's Show all: everything the artist has for that shelf, from the
/// discography browse its More button opens. YouTube answers with a grid of cards
/// (`gridRenderer`); any trailing pages are followed, bounded, so "all" means all.
pub async fn discography(api: &Api, browse_id: &str, params: &str) -> anyhow::Result<Vec<Card>> {
    let mut body = json!({ "browseId": browse_id });
    if !params.is_empty() {
        body["params"] = json!(params);
    }
    let v = api.call("browse", body, false).await?;
    let mut cards = discog_cards(&v);
    // A shelf long enough to page (rare: YouTube mostly answers in one grid) — follow
    // its continuations, bounded, so a very long discography still ends somewhere.
    let mut token = find_key(&v, "nextGridContinuationData").and_then(|c| c["continuation"].as_str()).map(str::to_owned);
    for _ in 0..10 {
        let Some(t) = token.filter(|t| !t.is_empty()) else { break };
        let more = api.call("browse", json!({ "continuation": t }), false).await?;
        let page = find_key(&more, "gridContinuation");
        let Some(page) = page else { break };
        let added = discog_cards(page);
        let done = added.is_empty();
        cards.extend(added);
        token = find_key(page, "nextGridContinuationData").and_then(|c| c["continuation"].as_str()).map(str::to_owned);
        if done {
            break;
        }
    }
    Ok(cards)
}
/// The cards of a discography grid (`gridRenderer`, or a shelf's list or carousel when
/// YouTube answers with one of those instead).
pub(super) fn discog_cards(v: &Value) -> Vec<Card> {
    static EMPTY: [Value; 0] = [];
    let items = if let Some(g) = find_key(v, "gridRenderer") {
        arr(&g["items"])
    } else if let Some(shelf) = find_key(v, "musicShelfRenderer") {
        arr(&shelf["contents"])
    } else if let Some(carousel) = find_key(v, "musicCarouselShelfRenderer") {
        arr(&carousel["contents"])
    } else {
        &EMPTY[..]
    };
    items.iter().filter_map(|i| two_row(&i["musicTwoRowItemRenderer"]).or_else(|| list_card(&i["musicResponsiveListItemRenderer"]))).collect()
}
// ------------------------------------------------------------- radio and explore
/// Songs to play after `video_id` (its radio), at least `limit` when there are enough.
/// A music video's radio is music videos only (a song's is songs): then those, rather
/// than nothing. Its song's radio is the one to ask for.
/// A song's first page of comments: its Comments tab (Up next, Lyrics, Comments, Related)
/// holds the token for it. `None`: the song has comments turned off (the tab is then just
/// a message) or has no such tab.
pub async fn comments(api: &Api, video_id: &str, auth: bool) -> anyhow::Result<Option<Value>> {
    let watch = api.call("next", json!({ "videoId": video_id }), auth).await?;
    let tabs = &watch["contents"]["singleColumnMusicWatchNextResultsRenderer"]["tabbedRenderer"]["watchNextTabbedResultsRenderer"]["tabs"];
    let tab = tabs.as_array().into_iter().flatten().find(|t| t["tabRenderer"]["title"] == "Comments");
    let Some(token) = tab.and_then(|t| first_string(&t["tabRenderer"]["content"], "continuation")) else { return Ok(None) };
    api.call("next", json!({ "continuation": token }), auth).await.map(Some)
}
/// The first string keyed `key` anywhere under `v`.
pub(super) fn first_string(v: &Value, key: &str) -> Option<String> {
    match v {
        Value::Object(m) => m.get(key).and_then(Value::as_str).map(str::to_owned).or_else(|| m.values().find_map(|x| first_string(x, key))),
        Value::Array(a) => a.iter().find_map(|x| first_string(x, key)),
        _ => None,
    }
}
pub async fn radio(api: &Api, video_id: &str, auth: bool, limit: usize) -> anyhow::Result<Vec<Track>> {
    radio_playlist_for(api, Some(video_id), &format!("RDAMVM{video_id}"), None, auth, limit).await
}
/// A radio's queue, whatever seeded it — a song's (`RDAMVM…`) or an artist's
/// (`RDATAR…`). The same `next` panel, the same paging; Home's "More like" rows
/// grow from the artist ones.
pub async fn radio_playlist(api: &Api, playlist_id: &str, auth: bool, limit: usize) -> anyhow::Result<Vec<Track>> {
    radio_playlist_for(api, None, playlist_id, None, auth, limit).await
}

/// Album radio (matching ArchiveTune's `YouTubeAlbumRadio`): calls `next` with
/// `playlistId` and `params = "wAEB"`, then drops the album's own `album_song_count`
/// tracks to return only the recommended continuation tracks.
pub async fn album_radio(api: &Api, playlist_id: &str, album_song_count: usize, auth: bool, limit: usize) -> anyhow::Result<Vec<Track>> {
    let tracks = radio_playlist_for(api, None, playlist_id, Some("wAEB"), auth, limit + album_song_count).await?;
    Ok(tracks.into_iter().skip(album_song_count).collect())
}

async fn radio_playlist_for(
    api: &Api,
    video_id: Option<&str>,
    playlist_id: &str,
    params: Option<&str>,
    auth: bool,
    limit: usize,
) -> anyhow::Result<Vec<Track>> {
    let mut body = json!({
        "playlistId": playlist_id,
        "params": params.unwrap_or("wAEB8gECeAE%3D"),
        "enablePersistentPlaylistPanel": true,
        "isAudioOnly": true,
        "tunerSettingValue": "AUTOMIX_SETTING_NORMAL",
    });
    if let Some(vid) = video_id {
        body["videoId"] = json!(vid);
    }
    let v = api.call("next", body, auth).await?;
    let panel = &v["contents"]["singleColumnMusicWatchNextResultsRenderer"]["tabbedRenderer"]["watchNextTabbedResultsRenderer"]["tabs"][0]
        ["tabRenderer"]["content"]["musicQueueRenderer"]["content"]["playlistPanelRenderer"];
    let (mut items, mut token) = panel_page(panel);
    while radio_tracks(&items).count() < limit {
        let Some(t) = token.take() else { break };
        let body = json!({ "continuation": t, "enablePersistentPlaylistPanel": true, "isAudioOnly": true });
        let v = api.call("next", body, auth).await?;
        let (more, next) = panel_page(&v["continuationContents"]["playlistPanelContinuation"]);
        if more.is_empty() {
            break;
        }
        items.extend(more);
        token = next;
    }
    Ok(radio_tracks(&items).cloned().collect())
}
/// The mix YouTube itself lines up after `video_id` — the watch page's up-next
/// panel, following `automixPreviewVideoRenderer` when present (ArchiveTune's
/// `followAutomixPreview`).
pub async fn up_next(api: &Api, video_id: &str, auth: bool, limit: usize) -> anyhow::Result<Vec<Track>> {
    let body = json!({ "videoId": video_id, "isAudioOnly": true, "enablePersistentPlaylistPanel": true });
    let v = api.call("next", body, auth).await?;
    let panel = &v["contents"]["singleColumnMusicWatchNextResultsRenderer"]["tabbedRenderer"]["watchNextTabbedResultsRenderer"]["tabs"][0]
        ["tabRenderer"]["content"]["musicQueueRenderer"]["content"]["playlistPanelRenderer"];
    let (mut items, mut token) = panel_page(panel);
    if radio_tracks(&items).count() <= 1 && token.is_none()
        && let Some((automix_pl, automix_params)) = panel_automix(panel)
        && let Ok(more) = radio_playlist_for(api, Some(video_id), &automix_pl, automix_params.as_deref(), auth, limit).await
        && !more.is_empty()
    {
        return Ok(more);
    }
    while radio_tracks(&items).count() < limit {
        let Some(t) = token.take() else { break };
        let body = json!({ "continuation": t, "isAudioOnly": true });
        let v = api.call("next", body, auth).await?;
        let (more, next) = panel_page(&v["continuationContents"]["playlistPanelContinuation"]);
        if more.is_empty() {
            break;
        }
        items.extend(more);
        token = next;
    }
    Ok(radio_tracks(&items).cloned().collect())
}
/// A radio's songs, without its videos (`is_video`); all of it when it's videos only.
pub(super) fn radio_tracks(items: &[(Track, bool)]) -> impl Iterator<Item = &Track> {
    let songs = items.iter().any(|(_, video)| !video);
    items.iter().filter(move |(_, video)| !songs || !video).map(|(t, _)| t)
}

#[cfg(test)]
mod tests;
