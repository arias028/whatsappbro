use super::*;


/// Publishing bytes is not success until their archive reference has been accepted.
pub(super) fn confirmed_download(
    path: PathBuf,
    saved: crate::archive::Result<bool>,
) -> Result<PathBuf, String> {
    match saved {
        Ok(true) => Ok(path),
        Ok(false) => Err("This attachment is no longer in the archive".to_owned()),
        Err(_) => {
            log::warn!("could not store a downloaded attachment's path");
            Err(
                "Could not record the downloaded file in the archive. The file has been kept"
                    .to_owned(),
            )
        }
    }
}

/// How long a download of `size` bytes may take, re-upload request included.
pub(super) fn attachment_deadline(size: Option<u64>) -> Duration {
    ATTACHMENT_TIMEOUT + Duration::from_secs(size.unwrap_or(0) / ATTACHMENT_SLOWEST_RATE)
}

pub(super) async fn with_attachment_deadline<T>(
    duration: Duration,
    operation: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::time::timeout(duration, operation)
        .await
        .unwrap_or_else(|_| Err("Download timed out".to_owned()))
}

/// Tells the window how far an attachment transfer has got, and how long the
/// rest should take, at most once per percent: a large file would otherwise
/// send an event for every read.
#[derive(Clone)]
pub(super) struct Progress {
    events: std::sync::mpsc::Sender<Event>,
    waker: Waker,
    event: Arc<dyn Fn(u8, Option<u32>) -> Event + Send + Sync>,
    shown: Option<u8>,
    /// When the transfer of this total began, and how much it had then.
    start: Option<(Instant, u64, u64)>,
}

impl Progress {
    pub(super) fn new(
        events: std::sync::mpsc::Sender<Event>,
        waker: Waker,
        event: impl Fn(u8, Option<u32>) -> Event + Send + Sync + 'static,
    ) -> Self {
        Self {
            events,
            waker,
            event: Arc::new(event),
            shown: None,
            start: None,
        }
    }

    pub(super) fn report(&mut self, done: u64, total: u64) {
        let Some(percent) = percent(done, total) else {
            return;
        };
        let now = Instant::now();
        // Preparing reports out of a placeholder total; timing starts with the real one.
        let (started, from) = match self.start {
            Some((started, from, known)) if known == total => (started, from),
            _ => {
                self.start = Some((now, done, total));
                (now, done)
            }
        };
        if self.shown != Some(percent) {
            self.shown = Some(percent);
            let left = seconds_left(
                now - started,
                done.saturating_sub(from),
                total - done.min(total),
            );
            let _ = self.events.send((self.event)(percent, left));
            self.waker.wake();
        }
    }
}

/// `done` out of `total` as a whole percent, or nothing for an unknown size.
pub(super) fn percent(done: u64, total: u64) -> Option<u8> {
    (total > 0).then(|| (u128::from(done.min(total)) * 100 / u128::from(total)) as u8)
}

/// How long `rest` bytes take at the pace `moved` took `elapsed`, once a
/// second has passed: earlier the pace is mostly noise.
pub(super) fn seconds_left(elapsed: Duration, moved: u64, rest: u64) -> Option<u32> {
    (elapsed >= Duration::from_secs(1) && moved > 0)
        .then(|| (elapsed.as_secs_f64() * rest as f64 / moved as f64).ceil() as u32)
}

/// A streaming download sink that refuses to grow beyond the attachment limit.
///
/// WhatsApp's declared file length is useful to reject an oversized attachment
/// before connecting, but it is not trusted as the enforcement point.
pub(super) struct LimitedWriter<W> {
    inner: W,
    limit: u64,
    /// Reports how much of the declared length has arrived.
    progress: Option<(Progress, u64)>,
}

impl<W> LimitedWriter<W> {
    pub(super) fn new(inner: W, limit: u64, progress: Option<(Progress, u64)>) -> Self {
        Self {
            inner,
            limit,
            progress,
        }
    }
}

impl<W: Write + Seek> Write for LimitedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let position = self.inner.stream_position()?;
        let remaining = self.limit.saturating_sub(position);
        if bytes.len() as u64 > remaining {
            return Err(io::Error::other(ATTACHMENT_LIMIT_ERROR));
        }
        let written = self.inner.write(bytes)?;
        if let Some((progress, total)) = &mut self.progress {
            progress.report(position + written as u64, *total);
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Seek> Seek for LimitedWriter<W> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.inner.seek(position)
    }
}

impl<W: DownloadWriter> DownloadWriter for LimitedWriter<W> {
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        if len > self.limit {
            return Err(io::Error::other(ATTACHMENT_LIMIT_ERROR));
        }
        self.inner.truncate(len)
    }
}

pub(super) fn attachment_is_too_large(size: Option<u64>) -> bool {
    size.is_some_and(|size| size > ATTACHMENT_DOWNLOAD_LIMIT)
}

/// Streams a verified attachment to disk without accepting more than `limit`
/// bytes: 64 MiB for automatic downloads, unlimited for one the reader asked
/// for.
pub(super) async fn download_attachment(
    client: &Client,
    downloadable: &dyn Downloadable,
    dir: &Path,
    path: &Path,
    limit: u64,
) -> Result<PathBuf, String> {
    fetch_attachment(client, downloadable, dir, path, limit, false, None, None).await
}

/// [`download_attachment`], and with `keep_others` a file already at `path`
/// stays: the download takes the first free `name (n).ext` instead, as in
/// the reader's own download folder. `progress` hears how much of a known
/// length has arrived. Returns where the file landed.
#[allow(clippy::too_many_arguments)]
pub(super) async fn fetch_attachment(
    client: &Client,
    downloadable: &dyn Downloadable,
    dir: &Path,
    path: &Path,
    limit: u64,
    keep_others: bool,
    cache: Option<&Path>,
    progress: Option<Progress>,
) -> Result<PathBuf, String> {
    if downloadable.file_length().is_some_and(|size| size > limit) {
        return Err(ATTACHMENT_LIMIT_ERROR.to_owned());
    }
    debug_assert_eq!(path.parent(), Some(dir));
    let (target, temporary, file) = stage_attachment(path, cache).await?;
    let _staged = Staged(temporary.clone());
    let result = client
        .download_to_writer(
            downloadable,
            LimitedWriter::new(file, limit, progress.zip(downloadable.file_length())),
            Default::default(),
        )
        .await;
    match result {
        Ok(writer) => {
            // Close the verified file before publishing it, including on Windows.
            drop(writer);
            // The staging file is removed on the way out if it was not
            // published.
            publish_download(&temporary, &target, keep_others && target == path, cache).await
        }
        Err(error) => {
            let error = error.to_string();
            if error.contains(ATTACHMENT_LIMIT_ERROR) {
                Err(ATTACHMENT_LIMIT_ERROR.to_owned())
            } else {
                Err(error)
            }
        }
    }
}

/// Opens the actual staging file before downloading, trying the cache on local failure.
pub(super) async fn stage_attachment(
    path: &Path,
    cache: Option<&Path>,
) -> Result<(PathBuf, PathBuf, std::fs::File), String> {
    let mut failure = String::new();
    for target in std::iter::once(path).chain(cache.filter(|cache| *cache != path)) {
        let staged = async {
            let dir = target.parent().ok_or("attachment has no parent folder")?;
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|error| error.to_string())?;
            temporary_attachment_file(target)
        }
        .await;
        match staged {
            Ok((temporary, file)) => return Ok((target.to_owned(), temporary, file)),
            Err(error) => failure = error,
        }
    }
    Err(failure)
}

/// A publication failure saves the verified bytes in the cache without another transfer.
pub(super) async fn publish_download(
    temporary: &Path,
    path: &Path,
    keep_others: bool,
    cache: Option<&Path>,
) -> Result<PathBuf, String> {
    let published = if keep_others {
        publish_beside(temporary, path)
            .await
            .map_err(|error| error.to_string())
    } else {
        publish_attachment(temporary, path)
            .await
            .map(|()| path.to_owned())
    };
    match published {
        Ok(path) => Ok(path),
        Err(error) => {
            let Some(cache) = cache.filter(|cache| *cache != path) else {
                return Err(error);
            };
            let (_, staging, file) = stage_attachment(cache, None).await?;
            let _staged = Staged(staging.clone());
            drop(file);
            tokio::fs::copy(temporary, &staging)
                .await
                .map_err(|error| error.to_string())?;
            publish_attachment(&staging, cache).await?;
            Ok(cache.to_owned())
        }
    }
}

/// Publishes a complete attachment only after its download has been verified.
pub(super) async fn publish_attachment(temporary: &Path, path: &Path) -> Result<(), String> {
    // Windows does not replace an existing destination during rename. A stale
    // cache file has no archive reference, and active downloads are deduplicated.
    #[cfg(windows)]
    if path.exists() {
        tokio::fs::remove_file(path)
            .await
            .map_err(|error| error.to_string())?;
    }
    tokio::fs::rename(temporary, path)
        .await
        .map_err(|error| error.to_string())
}

/// Publishes a complete attachment at `path`, or at the first free
/// `name (n).ext` beside it, never replacing a file already there: the
/// reader's download folder holds their own files too. A hard link claims
/// the name atomically; on a file system without them (FAT, some network
/// shares) an empty file reserves it first.
pub(super) async fn publish_beside(temporary: &Path, path: &Path) -> io::Result<PathBuf> {
    let (temporary, path) = (temporary.to_path_buf(), path.to_path_buf());
    tokio::task::spawn_blocking(move || {
        for candidate in (0..1000).map(|n| numbered_path(&path, n)) {
            match std::fs::hard_link(&temporary, &candidate) {
                Ok(()) => {
                    let _ = std::fs::remove_file(&temporary);
                    return Ok(candidate);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(_) => {}
            }
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(reserved) => {
                    drop(reserved);
                    // Windows renames only onto a free name; the reserved
                    // file is ours to remove.
                    #[cfg(windows)]
                    std::fs::remove_file(&candidate)?;
                    return match std::fs::rename(&temporary, &candidate) {
                        Ok(()) => Ok(candidate),
                        Err(error) => {
                            let _ = std::fs::remove_file(&candidate);
                            Err(error)
                        }
                    };
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other("no free file name for the download"))
    })
    .await
    .map_err(io::Error::other)?
}

/// `path` itself for 0, then `name (n).ext`, as file managers number copies.
pub(super) fn numbered_path(path: &Path, n: u32) -> PathBuf {
    if n == 0 {
        return path.to_path_buf();
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("download");
    let numbered = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => format!("{stem} ({n}).{extension}"),
        _ => format!("{name} ({n})"),
    };
    path.with_file_name(numbered)
}

/// A hidden, per-attempt path in the destination directory, so a verified
/// download can replace the cache file atomically.
pub(super) fn temporary_attachment_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("media");
    path.with_file_name(format!(".{name}.{:016x}.part", rand::random::<u64>()))
}

/// Creates an exclusive temporary file, retrying a vanishingly unlikely name
/// collision without ever opening another download's staging file.
pub(super) fn temporary_attachment_file(path: &Path) -> Result<(PathBuf, std::fs::File), String> {
    for _ in 0..8 {
        let temporary = temporary_attachment_path(path);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("Could not create a unique attachment staging file".to_owned())
}

/// Removes a download's staging file when it ends, whichever way that is:
/// published away (the removal then finds nothing), failed, or cancelled by
/// its deadline, which drops the download without running its error path.
/// The download's writer is dropped first, closing the file, so the removal
/// also works on Windows.
pub(super) struct Staged(pub(super) PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Adds up the files under `dir`, the account's media cache. Downloads still
/// being written (hidden `.part` files) are left out.
pub(crate) fn measure_media(dir: &Path) -> io::Result<crate::model::StorageStats> {
    let mut stats = crate::model::StorageStats::default();
    walk_media(dir, &mut |path, metadata| {
        stats.add(path, metadata.len());
        Ok(())
    })?;
    Ok(stats)
}

/// Deletes the files under `dir`, the account's media cache, leaving the
/// folders and any download still being written.
pub(crate) fn clear_media(dir: &Path) -> io::Result<()> {
    let mut failed = None;
    walk_media(dir, &mut |path, _| {
        if let Err(error) = std::fs::remove_file(path) {
            failed = Some(error);
        }
        Ok(())
    })?;
    failed.map_or(Ok(()), Err)
}

/// Visits every finished file under `dir`, an absent folder being empty.
pub(super) fn walk_media(
    dir: &Path,
    visit: &mut dyn FnMut(&Path, &std::fs::Metadata) -> io::Result<()>,
) -> io::Result<()> {
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let metadata = entry.metadata()?;
            let path = entry.path();
            if metadata.is_dir() {
                folders.push(path);
            } else if metadata.is_file() && !is_staging(&path) {
                visit(&path, &metadata)?;
            }
        }
    }
    Ok(())
}

/// Whether `path` is a download still being written.
pub(super) fn is_staging(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    name.starts_with('.') && name.ends_with(".part")
}

/// Removes incomplete, unreferenced downloads left by an interrupted process.
pub(super) fn discard_attachment_staging(dir: &Path) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(_) => {
            log::warn!("could not list attachment staging files");
            return;
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.')
            && name.ends_with(".part")
            && entry.path().is_file()
            && let Err(_) = std::fs::remove_file(entry.path())
        {
            log::warn!("could not remove incomplete attachment");
        }
    }
}


impl Worker {
    pub(super) fn download(&mut self, chat: ChatId, id: String) {
        self.download_media(chat, id, None, false);
    }

    /// Downloads an attachment. A `manual` one, asked for by the reader, has
    /// no size limit; every download's deadline grows with its size.
    pub(super) fn download_media(&mut self, chat: ChatId, id: String, card: Option<usize>, manual: bool) {
        if !self.downloads.insert((chat.clone(), id.clone(), card)) {
            // A click while only the picker is fetching it: the picker's
            // download skips the re-upload, so remember to ask if it fails.
            let key = (chat, id);
            if card.is_none() && self.sticker_downloads.contains(&key) {
                self.sticker_clicked.insert(key);
            }
            return;
        }
        let Some(client) = self.client.clone() else {
            self.downloaded(chat, id, card, Err("Not connected to WhatsApp".to_owned()));
            return;
        };
        let raw = self.archive.raw(&chat, &id).ok().flatten();
        let Some(message) = raw.and_then(|raw| wa::Message::decode_from_slice(&raw).ok()) else {
            self.downloaded(
                chat,
                id,
                card,
                Err("Attachment download keys are missing".to_owned()),
            );
            return;
        };
        let original = message.get_base_message();
        let base = match interactive::image_at(original, card) {
            Some(image) => {
                let mut proto = wa::Message::default();
                proto.image_message = MessageField::some(image.clone());
                proto
            }
            None if card.is_none() => original.clone(),
            None => {
                self.downloaded(
                    chat,
                    id,
                    card,
                    Err("This card has no downloadable image".to_owned()),
                );
                return;
            }
        };
        let (downloadable, mime, file_name): (Box<dyn Downloadable>, String, Option<String>) =
            if let Some(image) = base.image_message.as_option() {
                (
                    Box::new(image.clone()),
                    image.mimetype.clone().unwrap_or_default(),
                    None,
                )
            } else if let Some(video) = base
                .video_message
                .as_option()
                .or(base.ptv_message.as_option())
            {
                (
                    Box::new(video.clone()),
                    video.mimetype.clone().unwrap_or_default(),
                    None,
                )
            } else if let Some(audio) = base.audio_message.as_option() {
                (
                    Box::new(audio.clone()),
                    audio.mimetype.clone().unwrap_or_default(),
                    None,
                )
            } else if let Some(document) = base.document_message.as_option() {
                (
                    Box::new(document.clone()),
                    document.mimetype.clone().unwrap_or_default(),
                    document.file_name.clone(),
                )
            } else if let Some(sticker) = sticker_of(&base) {
                (
                    Box::new(sticker.clone()),
                    if base.lottie_sticker_message.is_set() || sticker.is_lottie == Some(true) {
                        "application/was".to_owned()
                    } else {
                        sticker.mimetype.clone().unwrap_or_default()
                    },
                    None,
                )
            } else {
                self.downloaded(
                    chat,
                    id,
                    card,
                    Err("This message has no downloadable file".to_owned()),
                );
                return;
            };
        if !manual && attachment_is_too_large(downloadable.file_length()) {
            self.downloaded(chat, id, card, Err(ATTACHMENT_LIMIT_ERROR.to_owned()));
            return;
        }
        let limit = if manual {
            u64::MAX
        } else {
            ATTACHMENT_DOWNLOAD_LIMIT
        };
        let deadline = attachment_deadline(downloadable.file_length());
        // Keep metadata needed for one media re-upload request and retry.
        let media_key = base
            .image_message
            .as_option()
            .and_then(|media| media.media_key.clone())
            .or_else(|| {
                base.video_message
                    .as_option()
                    .or(base.ptv_message.as_option())
                    .and_then(|media| media.media_key.clone())
            })
            .or_else(|| {
                base.audio_message
                    .as_option()
                    .and_then(|media| media.media_key.clone())
            })
            .or_else(|| {
                base.document_message
                    .as_option()
                    .and_then(|media| media.media_key.clone())
            })
            .or_else(|| sticker_of(&base).and_then(|media| media.media_key.clone()))
            .unwrap_or_default();
        // A sticker only the picker wanted is not worth a re-upload request:
        // the picker fetches in the background, and each request counts
        // toward the server's rate limit (#405). A click on its bubble asks.
        let reupload = !self.sticker_downloads.contains(&(chat.clone(), id.clone()));
        let jid = Self::jid_of(&chat);
        let row = self.archive.message(&chat, &id).ok().flatten();
        let is_from_me = row.as_ref().is_some_and(|row| row.from_me);
        let participant = match (&jid, &row) {
            (Some(jid), Some(row)) if jid.is_group() => Self::jid_of(&row.sender),
            _ => None,
        };
        let mut fresh_base = base;
        let mut refreshed = move |direct: String| -> Option<Box<dyn Downloadable>> {
            if let Some(media) = fresh_base.image_message.as_option_mut() {
                media.direct_path = Some(direct);
                media.url = None;
                return Some(Box::new(media.clone()));
            }
            if let Some(media) = fresh_base
                .video_message
                .as_option_mut()
                .or(fresh_base.ptv_message.as_option_mut())
            {
                media.direct_path = Some(direct);
                media.url = None;
                return Some(Box::new(media.clone()));
            }
            if let Some(media) = fresh_base.audio_message.as_option_mut() {
                media.direct_path = Some(direct);
                media.url = None;
                return Some(Box::new(media.clone()));
            }
            if let Some(media) = fresh_base.document_message.as_option_mut() {
                media.direct_path = Some(direct);
                media.url = None;
                return Some(Box::new(media.clone()));
            }
            if let Some(media) = fresh_base.sticker_message.as_option_mut() {
                media.direct_path = Some(direct);
                media.url = None;
                return Some(Box::new(media.clone()));
            }
            if let Some(media) = fresh_base
                .lottie_sticker_message
                .as_option_mut()
                .and_then(|wrapper| wrapper.message.as_option_mut())
                .and_then(|inner| inner.sticker_message.as_option_mut())
            {
                media.direct_path = Some(direct);
                media.url = None;
                return Some(Box::new(media.clone()));
            }
            if let Some(media) = fresh_base
                .audio_sticker_message
                .as_option_mut()
                .and_then(|wrapper| wrapper.message.as_option_mut())
                .and_then(|inner| inner.sticker_message.as_option_mut())
            {
                media.direct_path = Some(direct);
                media.url = None;
                return Some(Box::new(media.clone()));
            }
            None
        };
        let dir = self.download_dir(&chat);
        let cache = self.dirs.media_cache_dir();
        // In the reader's own folder a document keeps the name it was sent
        // with (#363); the cache keeps names unique by message.
        let own_folder = dir != self.dirs.media_cache_dir();
        let commands = self.commands.clone();
        // A card's picture is small and has no ring of its own.
        let progress = card.is_none().then(|| {
            let (chat, message) = (chat.clone(), id.clone());
            Progress::new(
                self.events.clone(),
                self.waker.clone(),
                move |percent, _| Event::DownloadProgress {
                    chat: chat.clone(),
                    message: message.clone(),
                    percent,
                },
            )
        });
        tokio::spawn(async move {
            let cache_id = card.map_or_else(|| id.clone(), |index| format!("{id}-card-{index}"));
            let cache_path = media_path(&cache, &chat, &cache_id, &mime, file_name.as_deref());
            let named = file_name
                .as_deref()
                .filter(|_| own_folder)
                .and_then(|name| named_media_path(&dir, &mime, name));
            let keep_others = named.is_some();
            let path = named
                .unwrap_or_else(|| media_path(&dir, &chat, &cache_id, &mime, file_name.as_deref()));
            let result = with_attachment_deadline(deadline, async {
                match fetch_attachment(
                    &client,
                    &*downloadable,
                    &dir,
                    &path,
                    limit,
                    keep_others,
                    Some(&cache_path),
                    progress.clone(),
                )
                .await
                {
                    Ok(path) => Ok(path),
                    Err(error) => {
                        let text = error.to_string();
                        let expired = ["403", "404", "410"].iter().any(|code| text.contains(code));
                        match (&jid, expired && reupload && !media_key.is_empty()) {
                            (Some(jid), true) => {
                                // Ask the phone to re-upload expired media, then retry once.
                                let target = whatsapp_rust::MessageId::new(&id).and_then(|id| {
                                    whatsapp_rust::MessageRef::new(
                                        jid,
                                        id,
                                        participant.as_ref(),
                                        is_from_me,
                                    )
                                });
                                let (Ok(target), Ok(media_key)) =
                                    (target, <&[u8; 32]>::try_from(media_key.as_slice()))
                                else {
                                    return Err(text);
                                };
                                let request = MediaReuploadRequest { target, media_key };
                                match client.media_reupload().request(&request).await {
                                    Ok(MediaRetryResult::Success { direct_path, .. }) => {
                                        match refreshed(direct_path) {
                                            Some(again) => {
                                                fetch_attachment(
                                                    &client,
                                                    &*again,
                                                    &dir,
                                                    &path,
                                                    limit,
                                                    keep_others,
                                                    Some(&cache_path),
                                                    progress,
                                                )
                                                .await
                                            }
                                            None => Err(text),
                                        }
                                    }
                                    Ok(_) => {
                                        Err("No longer available on WhatsApp's servers".to_owned())
                                    }
                                    Err(_error) => {
                                        log::info!("media re-upload was not granted");
                                        Err("No longer available on WhatsApp's servers".to_owned())
                                    }
                                }
                            }
                            _ => Err(text),
                        }
                    }
                }
            })
            .await;
            let _ = commands.send(Command::Downloaded {
                card,
                chat,
                id,
                result,
            });
        });
    }

    /// Keeps a motion photo's clip for its photo, which may not be here yet.
    pub(super) fn file_motion_clip(&mut self, chat: &str, parent: &str, sender: &str, clip: &[u8]) {
        match self.archive.put_motion_clip(chat, parent, sender, clip) {
            Ok(true) => self.emit_message(chat, parent),
            Ok(false) => {}
            Err(error) => log::warn!("could not store a motion clip: {error}"),
        }
    }

    /// Downloads a motion photo's clip into the cache. It is fetched like any
    /// attachment: verified, under the size limit, and within the deadline.
    pub(super) fn download_motion(&mut self, chat: ChatId, id: String) {
        let clip = self.archive.motion_clip(&chat, &id).ok().flatten();
        let video = clip
            .and_then(|raw| wa::Message::decode_from_slice(&raw).ok())
            .and_then(|message| message.video_message.into_option());
        let (client, video) = match (self.client.clone(), video) {
            (Some(client), Some(video)) if !attachment_is_too_large(video.file_length) => {
                (client, video)
            }
            (client, video) => {
                let error = match (client, video) {
                    (None, _) => "Not connected to WhatsApp",
                    (_, None) => "The clip has not arrived",
                    _ => ATTACHMENT_LIMIT_ERROR,
                };
                self.emit(Event::Motion {
                    chat,
                    message: id,
                    result: Err(error.to_owned()),
                });
                return;
            }
        };
        let dir = self.dirs.media_cache_dir();
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let path = media_path(&dir, &chat, &format!("{id}-motion"), "video/mp4", None);
            let result = with_attachment_deadline(
                attachment_deadline(video.file_length),
                download_attachment(&client, &video, &dir, &path, ATTACHMENT_DOWNLOAD_LIMIT),
            )
            .await;
            let _ = commands.send(Command::MotionDownloaded { chat, id, result });
        });
    }

    /// Downloads a sound sticker's embedded `audioMessage` track into the cache.
    pub(super) fn download_sticker_audio(&mut self, chat: ChatId, id: String) {
        /// Matches WhatsApp Web's `MAX_STICKER_AUDIO_BYTES` (1 MB).
        const MAX_STICKER_AUDIO_BYTES: u64 = 1_000_000;
        let extracted = self
            .archive
            .raw(&chat, &id)
            .ok()
            .flatten()
            .and_then(|raw| wa::Message::decode_from_slice(&raw).ok())
            .and_then(|msg| {
                let sticker = sticker_of(msg.get_base_message())?;
                let audio = sticker_audio_of(sticker)?.clone();
                let hash = sticker_hash(sticker.file_sha256.as_deref(), None);
                Some((audio, hash))
            });
        let (client, audio, hash) = match (self.client.clone(), extracted) {
            (Some(client), Some((audio, hash)))
                if audio.file_length.unwrap_or(0) <= MAX_STICKER_AUDIO_BYTES =>
            {
                (client, audio, hash)
            }
            (client, extracted) => {
                let error = match (client, extracted) {
                    (None, _) => "Not connected to WhatsApp",
                    (_, None) => "Sticker sound data is missing",
                    _ => "Sticker sound exceeds 1 MB limit",
                };
                self.emit(Event::StickerAudio {
                    chat,
                    message: id,
                    result: Err(error.to_owned()),
                });
                return;
            }
        };
        let dir = self.dirs.media_cache_dir();
        let stickers_dir = self.dirs.saved_sticker_dir();
        let mime = audio
            .mimetype
            .clone()
            .unwrap_or_else(|| "audio/ogg; codecs=opus".to_owned());
        let path = media_path(&dir, &chat, &format!("{id}-sound"), &mime, None);
        if path.is_file() {
            if let Some(hash) = hash.as_deref() {
                let _ = crate::backend::sticker_store::save_sound(&stickers_dir, hash, &mime, &path);
            }
            self.emit(Event::StickerAudio {
                chat,
                message: id,
                result: Ok(path),
            });
            return;
        }
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let result = with_attachment_deadline(
                attachment_deadline(audio.file_length),
                download_attachment(&client, &audio, &dir, &path, MAX_STICKER_AUDIO_BYTES),
            )
            .await;
            if let Ok(saved) = &result
                && let Some(hash) = hash.as_deref()
            {
                let _ = crate::backend::sticker_store::save_sound(&stickers_dir, hash, &mime, saved);
            }
            let _ = commands.send(Command::StickerAudioDownloaded { chat, id, result });
        });
    }

    /// Files the result and releases any picker request that started it.
    pub(super) fn downloaded(
        &mut self,
        chat: ChatId,
        id: String,
        card: Option<usize>,
        result: Result<PathBuf, String>,
    ) {
        self.downloads.remove(&(chat.clone(), id.clone(), card));
        let key = (chat.clone(), id.clone());
        let for_picker = self.sticker_downloads.remove(&key);
        let clicked = self.sticker_clicked.remove(&key);
        let retried = self.sticker_retried.remove(&key);
        if for_picker && let Err(error) = &result {
            if sticker_pace::rate_limited(error) {
                log::warn!("sticker downloads paused: the server asked to slow down");
                self.sticker_pace.limited(Instant::now());
                self.sticker_resume = true;
            } else if clicked {
                // Asked for in its chat meanwhile: try again as that click,
                // which may ask the phone to re-upload it.
                self.sticker_retried.insert(key);
                self.download(chat, id);
                self.fetch_missing_stickers();
                return;
            } else {
                self.sticker_download_failed.insert(key);
            }
        }
        let transferred = result.is_ok();
        let result = result.and_then(|path| {
            let saved = self
                .archive
                .put_media_path_at(&chat, &id, card, Some(&path))
                .map(|message| message.is_some());
            confirmed_download(path, saved)
        });
        if for_picker && transferred && result.is_err() {
            // A local write failure must not schedule a phone retry or another
            // automatic transfer of a file which has already arrived.
            self.sticker_download_failed
                .insert((chat.clone(), id.clone()));
        }
        let result_ok = result.is_ok();
        let prefetch_sound_for = (result_ok && card.is_none()).then(|| {
            let is_sound = self
                .archive
                .raw(&chat, &id)
                .ok()
                .flatten()
                .and_then(|raw| wa::Message::decode_from_slice(&raw).ok())
                .and_then(|msg| sticker_of(msg.get_base_message()).and_then(sticker_audio_of).map(|_| ()))
                .is_some();
            is_sound.then(|| (chat.clone(), id.clone()))
        }).flatten();
        self.emit(Event::Media {
            card,
            chat,
            message: id,
            result,
        });
        if let Some((sound_chat, sound_id)) = prefetch_sound_for {
            self.download_sticker_audio(sound_chat, sound_id);
        }
        if retried && !for_picker && result_ok {
            self.emit_stickers();
        }
        if for_picker {
            // The next missing ones take the freed places.
            self.fetch_missing_stickers();
            self.picker_sticker_settled(result_ok);
        }
    }

    /// Sends the picker its shelves after a picker download settles: once
    /// every [`SHELF_REFRESH_EVERY`] arrivals, and when none is left in
    /// flight. Listing the shelves scans the archive, and Recent is sorted
    /// by use, so each arrival lands mid-grid and shifts the tiles after it:
    /// a refresh per arrival would keep a send queued behind the scans and
    /// reshuffle the open picker under the reader (#165).
    pub(super) fn picker_sticker_settled(&mut self, arrived: bool) {
        if arrived {
            self.sticker_arrivals += 1;
        }
        if self.picker_downloads() == 0 || self.sticker_arrivals >= SHELF_REFRESH_EVERY {
            self.sticker_arrivals = 0;
            self.emit_stickers();
        }
    }

    /// Picker downloads in flight, recent and chat stickers together, which
    /// share one limit.
    pub(super) fn picker_downloads(&self) -> usize {
        self.sticker_fetches.len() + self.sticker_downloads.len()
    }

    /// Fetches the stickers a rate limit left behind, once its pause is over.
    pub(super) fn resume_sticker_fetches(&mut self) {
        if self.sticker_resume && self.sticker_pace.open(Instant::now()) {
            self.sticker_resume = false;
            self.fetch_missing_stickers();
        }
    }

    /// Downloads missing recent and archived stickers for the picker.
    pub(super) fn fetch_missing_stickers(&mut self) {
        let Some(client) = self.client.clone() else {
            return;
        };
        // A few at a time, and none while the server asked to wait: each
        // arrival starts the next (#298).
        if !self.sticker_pace.open(Instant::now()) {
            return;
        }
        let phone = match self.archive.phone_stickers() {
            Ok(list) => list,
            Err(error) => {
                log::warn!("could not list the phone's stickers: {error}");
                Vec::new()
            }
        };
        let dir = self.dirs.sticker_cache_dir();
        for sticker in phone.into_iter().filter(|sticker| sticker.path.is_none()) {
            if self.picker_downloads() >= sticker_pace::IN_FLIGHT {
                break;
            }
            if self.sticker_failed.contains(&sticker.hash)
                || !self.sticker_fetches.insert(sticker.hash.clone())
            {
                continue;
            }
            let Ok(meta) = wa::StickerMetadata::decode_from_slice(&sticker.raw) else {
                self.sticker_fetches.remove(&sticker.hash);
                continue;
            };
            if attachment_is_too_large(meta.file_length) {
                self.sticker_fetches.remove(&sticker.hash);
                log::info!("recent sticker exceeds the attachment download limit");
                continue;
            }
            let client = client.clone();
            let commands = self.commands.clone();
            let dir = dir.clone();
            let hash = sticker.hash;
            tokio::spawn(async move {
                // The shelf waits for the whole batch, so none may hang.
                let deadline = attachment_deadline(meta.file_length);
                let result = with_attachment_deadline(deadline, async {
                    let path = dir.join(format!("{hash}.webp"));
                    let sticker = PhoneSticker(meta);
                    download_attachment(&client, &sticker, &dir, &path, ATTACHMENT_DOWNLOAD_LIMIT)
                        .await
                })
                .await;
                let _ = commands.send(Command::StickerFetched { hash, result });
            });
        }
        // Rows that failed this session are skipped below; asking for that
        // many more keeps them from filling the window and hiding the rest.
        let limit = STICKER_FETCH_LIMIT + self.sticker_download_failed.len();
        match self.archive.stickers_without_file(limit) {
            Ok(list) => {
                for key in list {
                    if self.picker_downloads() >= sticker_pace::IN_FLIGHT {
                        break;
                    }
                    // One already downloading for its chat is not the picker's.
                    let downloading =
                        self.downloads
                            .contains(&(key.0.clone(), key.1.clone(), None));
                    if downloading
                        || self.sticker_download_failed.contains(&key)
                        || !self.sticker_downloads.insert(key.clone())
                    {
                        continue;
                    }
                    let (chat, id) = key;
                    self.download(chat, id);
                }
            }
            Err(error) => log::warn!("could not list unfetched stickers: {error}"),
        }
    }

    /// Root directory for sticker packs.
    pub(super) fn packs_dir(&self) -> PathBuf {
        self.dirs.saved_sticker_dir().join("packs")
    }

    /// Returns sticker packs, newest first.
    pub(super) fn sticker_packs(&self) -> Vec<crate::model::StickerPack> {
        crate::backend::sticker_store::packs(&self.packs_dir())
    }

    /// Returns saved sticker files, newest first.
    pub(super) fn saved_stickers(&self) -> Vec<PathBuf> {
        crate::backend::sticker_store::saved(&self.dirs.saved_sticker_dir())
    }

    pub(super) fn avatar_file(&self, id: &str, full: bool) -> PathBuf {
        self.dirs.avatar_file(id, full)
    }

    /// Drops the cached pictures of a chat whose picture changed, and fetches
    /// the new one unless it was removed.
    pub(super) fn refresh_avatar(&mut self, id: String, removed: bool) {
        let _ = std::fs::remove_file(self.avatar_file(&id, false));
        let _ = std::fs::remove_file(self.avatar_file(&id, true));
        if removed {
            self.emit(Event::Avatar {
                id: id.clone(),
                full: false,
                path: None,
            });
            self.emit(Event::Avatar {
                id,
                full: true,
                path: None,
            });
        } else {
            self.fetch_avatar(id.clone(), false);
            self.fetch_avatar(id, true);
        }
    }

    /// Shows a picture WhatsApp just accepted from us as the chat's own, in
    /// both sizes, without asking the server for it back: a lookup right after
    /// the change can still answer with the old one. The cached copies stay
    /// fresh for [`AVATAR_FRESH`] like any fetched picture.
    pub(super) fn show_sent_picture(&mut self, id: String, jpeg: Vec<u8>) {
        for full in [false, true] {
            let path = self.avatar_file(&id, full);
            let written = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&path, &jpeg));
            if written.is_err() {
                // The server has it either way.
                let _ = std::fs::remove_file(&path);
                self.fetch_avatar(id.clone(), full);
                continue;
            }
            self.emit(Event::Avatar {
                id: id.clone(),
                full,
                path: Some(path),
            });
        }
    }

    pub(super) fn fetch_avatar(&mut self, id: String, full: bool) {
        let path = self.avatar_file(&id, full);
        if let Ok(metadata) = std::fs::metadata(&path)
            && metadata
                .modified()
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age < AVATAR_FRESH)
        {
            let path = (metadata.len() > 0).then_some(path);
            self.emit(Event::Avatar { id, full, path });
            return;
        }
        // An older picture shows at once, and through a lookup that fails:
        // the initials are for people without one (#661).
        if let Some(path) = last_avatar(&path) {
            self.emit(Event::Avatar {
                id: id.clone(),
                full,
                path: Some(path),
            });
        }
        if id.ends_with("@newsletter") {
            self.fetch_channel_avatar(id, full);
            return;
        }
        if id == bot_replies::HATCH_BOT_FBID_JID {
            if let Some(media) = self
                .hatch_identity
                .as_ref()
                .and_then(|h| h.secure_image.clone())
            {
                self.spawn_hatch_avatar_download(media);
                return;
            }
            self.maybe_bootstrap_hatch();
            return;
        }
        // Try both of our ids for our profile picture.
        let candidates: Vec<Jid> = if self.is_me(&id) || id == self.me() {
            [self.me_pn.clone(), self.me_lid.clone()]
                .into_iter()
                .flatten()
                .filter_map(|id| Self::jid_of(&id))
                .collect()
        } else {
            Self::jid_of(&id).into_iter().collect()
        };
        if candidates.is_empty() {
            let path = last_avatar(&path);
            self.emit(Event::Avatar { id, full, path });
            return;
        }
        let connected = self
            .client
            .as_ref()
            .is_some_and(|client| client.is_socket_connected());
        let Some(client) = self.client.clone().filter(|_| connected) else {
            // Defer profile-picture lookup until connected.
            self.pending_avatars.entry((id, full)).or_insert(0);
            return;
        };
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let fetched = async {
                let mut picture = None;
                let mut failed = false;
                'lookup: for jid in &candidates {
                    for preview in [!full, false] {
                        let target = if jid.is_group() {
                            whatsapp_rust::ProfilePictureTarget::Group(jid)
                        } else {
                            whatsapp_rust::ProfilePictureTarget::Contact(jid)
                        };
                        let size = if preview {
                            whatsapp_rust::ProfilePictureType::Preview
                        } else {
                            whatsapp_rust::ProfilePictureType::Full
                        };
                        let request = whatsapp_rust::ProfilePictureRequest::new(target, size);
                        match client
                            .pictures()
                            .lookup(request)
                            .await
                            .map(|lookup| lookup.into_found())
                        {
                            Ok(Some(found)) => {
                                picture = Some(found);
                                break 'lookup;
                            }
                            Ok(None) => {}
                            Err(error) => {
                                log::debug!("picture lookup failed: {error}");
                                failed = true;
                            }
                        }
                    }
                }
                let Some(picture) = picture else {
                    return if failed {
                        Err("lookup failed".to_owned())
                    } else {
                        Ok(None)
                    };
                };
                download_avatar(picture.url, path).await.map(Some)
            }
            .await;
            match fetched {
                Ok(path) => {
                    let _ = commands.send(Command::AvatarFetched { id, full, path });
                }
                Err(error) => {
                    log::debug!("no picture for {id} yet: {error}");
                    let _ = commands.send(Command::AvatarFailed { id, full });
                }
            }
        });
    }

    /// Retries deferred or failed profile-picture requests.
    pub(super) fn retry_avatars(&mut self) {
        if !self
            .client
            .as_ref()
            .is_some_and(|client| client.is_socket_connected())
        {
            return;
        }
        let due: Vec<(String, bool)> = self.pending_avatars.keys().cloned().collect();
        for (id, full) in due {
            let attempts = self
                .pending_avatars
                .remove(&(id.clone(), full))
                .unwrap_or(0);
            if attempts >= 3 {
                let path = last_avatar(&self.avatar_file(&id, full));
                self.emit(Event::Avatar { id, full, path });
                continue;
            }
            self.fetch_avatar(id, full);
        }
    }

    /// How many in-chat matches the pane lists. One more is asked for, so a
    /// full page can be told apart from a truncated one.
    pub(super) const CHAT_SEARCH_LIMIT: usize = 80;

    /// Answers the info panel with a chat's media, documents and links, or
    /// with why they could not be listed. A listing asked for while private
    /// content is withheld waits, as a transcript page does, so the panel is
    /// answered once content is shown instead of waiting forever.
    pub(super) fn load_chat_media(&mut self, chat: ChatId, request: u64) {
        use crate::model::{ChatMedia, MEDIA_LIST_LIMIT};
        if self.withhold(WithheldPage::Media(chat.clone(), request)) {
            return;
        }
        let result = match self.archive.media_docs_links(&chat, MEDIA_LIST_LIMIT + 1) {
            Ok(mut rows) => {
                for row in &mut rows {
                    self.polish(row);
                }
                Ok(ChatMedia::collect(chat, rows, MEDIA_LIST_LIMIT))
            }
            Err(error) => {
                log::warn!("could not list a chat's media: {error}");
                Err(error.to_string())
            }
        };
        self.emit(Event::ChatShared { request, result });
    }

}
