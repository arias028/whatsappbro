use super::*;

impl Worker {
    /// Takes the chat's next place for an attachment: the first value resolves
    /// once the attachment queued before it has gone out or failed, and the
    /// second goes in its `Command::Outbound` for the one queued after.
    pub(super) fn send_turn(&mut self, chat: &ChatId) -> (Option<oneshot::Receiver<()>>, SendTurn) {
        let (done, next) = oneshot::channel();
        let turn = SendTurn {
            done,
            generation: self.privacy_generation,
            gate: UploadGate::default(),
            upload_end: None,
        };
        (self.send_turns.insert(chat.clone(), next), turn)
    }

    /// Dispatches selected files with the first attachment carrying the caption and quote.
    pub(super) fn send_files(
        &mut self,
        chat: ChatId,
        paths: Vec<PathBuf>,
        options: FileSendOptions,
        caption: Option<String>,
        mentions: Vec<String>,
        quoting: Option<crate::model::ReplyTarget>,
    ) {
        let FileSendOptions {
            documents,
            view_once,
        } = options;
        let unsent = |paths, caption| Unsent::Files {
            paths,
            documents,
            view_once,
            caption,
        };
        if view_once
            && (documents
                || paths.len() != 1
                || !paths
                    .first()
                    .is_some_and(|path| crate::app::Pending::is_view_once_photo_file(path)))
        {
            self.refuse(
                chat,
                quoting,
                unsent(paths, caption),
                Refusal::UnsupportedViewOnce,
            );
            return;
        }
        let mut quote = match self.quote_target(&chat, quoting.as_ref()) {
            Ok(quote) => quote,
            Err(reason) => {
                self.refuse(chat, quoting, unsent(paths, caption), reason);
                return;
            }
        };
        let Some(client) = self.connected_client() else {
            self.refuse(chat, quoting, unsent(paths, caption), Refusal::Offline);
            return;
        };
        let mut mentions = mentions;
        if caption
            .as_deref()
            .is_some_and(|text| self.wants_mention_all(&chat, text))
        {
            crate::mentions::push_everyone_id(&mut mentions);
        }
        for (index, path) in paths.into_iter().enumerate() {
            let client = client.clone();
            // Like the caption, the reply belongs to the first file.
            let quote = quote.take();
            let commands = self.commands.clone();
            let chat = chat.clone();
            let dir = self.dirs.media_cache_dir();
            let me = self.me();
            // Attach the caption to the first file.
            let caption = if index == 0 { caption.clone() } else { None };
            let mentions = if index == 0 {
                mentions.clone()
            } else {
                Vec::new()
            };
            let (previous, mut turn) = self.send_turn(&chat);
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mime = mime_guess2::from_path(&path)
                .first_or_octet_stream()
                .to_string();
            let file_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let kind = if !documents
                && matches!(
                    mime.as_str(),
                    "image/jpeg" | "image/png" | "image/webp" | "image/bmp" | "image/tiff"
                ) {
                let dims = image::image_dimensions(&path).ok();
                crate::model::UploadKind::Image {
                    path: Some(path.clone()),
                    preview: None,
                    width: dims.map(|(w, _)| w),
                    height: dims.map(|(_, h)| h),
                }
            } else if !documents && whatsapp_video_mime(&mime) {
                crate::model::UploadKind::Video {
                    path: path.clone(),
                    width: None,
                    height: None,
                    seconds: None,
                    gif: false,
                    size: file_size,
                }
            } else {
                crate::model::UploadKind::Document {
                    path: path.clone(),
                    file_name: if name.is_empty() {
                        "file".to_owned()
                    } else {
                        name.clone()
                    },
                    mime: mime.clone(),
                    size: file_size,
                }
            };
            let mut uploading = Uploading::new(
                self.events.clone(),
                self.waker.clone(),
                turn.gate.clone(),
                chat.clone(),
                name,
                Some(crate::model::UploadMeta {
                    kind: Some(kind),
                    caption: caption.clone(),
                    timestamp: crate::util::now(),
                }),
            );
            tokio::spawn(async move {
                let outcome = async {
                    let bytes = tokio::fs::read(&path)
                        .await
                        .map_err(|error| format!("{}: {error}", path.display()))?;
                    let file_name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned());
                    let mut prepared = if documents {
                        prepare_document(
                            &client,
                            bytes,
                            &mime,
                            file_name.as_deref(),
                            Some(&uploading),
                        )
                        .await?
                    } else {
                        prepare_media(
                            &client,
                            bytes,
                            &mime,
                            file_name.as_deref(),
                            false,
                            Some(&uploading),
                        )
                        .await?
                    };
                    if view_once {
                        mark_view_once_photo(&mut prepared)?;
                    }
                    if uploading.cancelled() {
                        return Err(UPLOAD_CANCELLED.to_owned());
                    }
                    quoted_outbound(
                        &client, &chat, &me, &dir, prepared, caption, mentions, quote,
                    )
                    .await
                }
                .await;
                // Files go out in the order they were picked, whichever was
                // ready first.
                if let Some(previous) = previous {
                    let _ = previous.await;
                }
                match outcome {
                    Ok((mut row, raw)) => {
                        // Stamped now, after the one before it, so it sorts after it.
                        row.timestamp = crate::util::now();
                        turn.upload_end = uploading.take_end();
                        let _ = commands.send(Command::Outbound {
                            chat,
                            row: Box::new(row),
                            raw,
                            turn: Some(turn),
                        });
                    }
                    // Cancelled on purpose: nothing to tell.
                    Err(_) if uploading.cancelled() => {}
                    Err(error) => {
                        let _ = commands.send(Command::Sent {
                            chat,
                            id: String::new(),
                            error: Some(format!("Could not send the file: {error}")),
                        });
                    }
                }
            });
        }
    }

    /// Encodes and dispatches pasted image pixels while preserving the quote for a refused send.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn send_pasted_image(
        &mut self,
        chat: ChatId,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        view_once: bool,
        caption: Option<String>,
        mentions: Vec<String>,
        quoting: Option<crate::model::ReplyTarget>,
    ) {
        let unsent = |rgba, caption| Unsent::Image {
            width,
            height,
            rgba,
            view_once,
            caption,
        };
        let quote = match self.quote_target(&chat, quoting.as_ref()) {
            Ok(quote) => quote,
            Err(reason) => {
                self.refuse(chat, quoting, unsent(rgba, caption), reason);
                return;
            }
        };
        let Some(client) = self.connected_client() else {
            self.refuse(chat, quoting, unsent(rgba, caption), Refusal::Offline);
            return;
        };
        let mut mentions = mentions;
        if caption
            .as_deref()
            .is_some_and(|text| self.wants_mention_all(&chat, text))
        {
            crate::mentions::push_everyone_id(&mut mentions);
        }
        let (previous, mut turn) = self.send_turn(&chat);
        let commands = self.commands.clone();
        let dir = self.dirs.media_cache_dir();
        let me = self.me();
        let preview = image::RgbaImage::from_raw(width, height, rgba.clone())
            .and_then(|img| thumbnail_jpeg(&image::DynamicImage::ImageRgba8(img)))
            .map(Arc::new);
        // A pasted picture has no name; the bubble shows its preview with loader.
        let mut uploading = Uploading::new(
            self.events.clone(),
            self.waker.clone(),
            turn.gate.clone(),
            chat.clone(),
            String::new(),
            Some(crate::model::UploadMeta {
                kind: Some(crate::model::UploadKind::Image {
                    path: None,
                    preview,
                    width: Some(width),
                    height: Some(height),
                }),
                caption: caption.clone(),
                timestamp: crate::util::now(),
            }),
        );
        tokio::spawn(async move {
            let outcome = async {
                let encoded = tokio::task::spawn_blocking(move || {
                    let image = image::RgbaImage::from_raw(width, height, rgba)
                        .ok_or_else(|| "Clipboard image data is invalid".to_owned())?;
                    encode_jpeg(&image::DynamicImage::ImageRgba8(image), 88)
                })
                .await
                .map_err(|error| error.to_string())??;
                let mut prepared = prepare_media(
                    &client,
                    encoded,
                    "image/jpeg",
                    None,
                    false,
                    Some(&uploading),
                )
                .await?;
                if view_once {
                    mark_view_once_photo(&mut prepared)?;
                }
                if uploading.cancelled() {
                    return Err(UPLOAD_CANCELLED.to_owned());
                }
                quoted_outbound(
                    &client, &chat, &me, &dir, prepared, caption, mentions, quote,
                )
                .await
            }
            .await;
            // Pictures go out in the order they were staged.
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            match outcome {
                Ok((mut row, raw)) => {
                    // Stamped now, after the one before it, so it sorts after it.
                    row.timestamp = crate::util::now();
                    turn.upload_end = uploading.take_end();
                    let _ = commands.send(Command::Outbound {
                        chat,
                        row: Box::new(row),
                        raw,
                        turn: Some(turn),
                    });
                }
                Err(_) if uploading.cancelled() => {}
                Err(error) => {
                    let _ = commands.send(Command::Sent {
                        chat,
                        id: String::new(),
                        error: Some(format!("Could not send the picture: {error}")),
                    });
                }
            }
        });
    }

    /// Encodes and sends an OGG/Opus voice message with optional quote.
    pub(super) fn send_voice(
        &mut self,
        chat: ChatId,
        samples: Vec<f32>,
        quoting: Option<crate::model::ReplyTarget>,
    ) {
        let (context, shown) = match self.quote_target(&chat, quoting.as_ref()) {
            Ok(Some((context, shown))) => (Some(Box::new(context)), Some(shown)),
            Ok(None) => (None, None),
            Err(reason) => {
                self.refuse(chat, quoting, Unsent::Voice(samples), reason);
                return;
            }
        };
        let Some(client) = self.connected_client() else {
            self.refuse(chat, quoting, Unsent::Voice(samples), Refusal::Offline);
            return;
        };
        let commands = self.commands.clone();
        let dir = self.dirs.media_cache_dir();
        let me = self.me();
        tokio::spawn(async move {
            let outcome = async {
                let (bytes, seconds, waveform) = tokio::task::spawn_blocking(move || {
                    let mut samples = samples;
                    crate::voice::normalize(&mut samples);
                    let seconds = (samples.len() as f64 / f64::from(crate::voice::RATE))
                        .round()
                        .max(1.0) as u32;
                    let waveform = crate::voice::waveform(&samples);
                    crate::voice::encode(&samples).map(|bytes| (bytes, seconds, waveform))
                })
                .await
                .map_err(|error| error.to_string())??;
                let prepared = prepare_voice(&client, bytes, seconds, waveform, context).await?;
                file_outbound(&client, &chat, &me, &dir, prepared, None, Vec::new()).await
            }
            .await;
            match outcome {
                Ok((mut row, raw)) => {
                    row.quoted = shown;
                    let _ = commands.send(Command::Outbound {
                        chat,
                        row: Box::new(row),
                        raw,
                        turn: None,
                    });
                }
                Err(error) => {
                    let _ = commands.send(Command::Sent {
                        chat,
                        id: String::new(),
                        error: Some(format!("Could not send the voice message: {error}")),
                    });
                }
            }
        });
    }

    /// Sends a played receipt for an incoming voice message.
    pub(super) fn mark_played(&mut self, chat: ChatId, message: String, sender: String) {
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            return;
        };
        // A message received through a broadcast list is played back to the
        // list, with its sender, like a group's.
        let list = self
            .archive
            .broadcast_list(&chat, &message)
            .ok()
            .flatten()
            .and_then(|list| list.parse::<Jid>().ok());
        let sender = if jid.is_group() || list.is_some() {
            sender.parse::<Jid>().ok()
        } else {
            None
        };
        let to = list.unwrap_or_else(|| jid.clone());
        let commands = self.commands.clone();
        tokio::spawn(async move {
            if !played_receipt_allowed(&client, &jid, &commands).await {
                return;
            }
            if let Err(error) = client
                .mark_as_played(&to, sender.as_ref(), &[message.as_str()])
                .await
            {
                log::debug!("played receipt not sent: {error}");
            }
        });
    }

    /// Dispatches a sticker with its explicit quote and returns both on refusal.
    pub(super) fn send_sticker(
        &mut self,
        chat: ChatId,
        path: PathBuf,
        quoting: Option<crate::model::ReplyTarget>,
    ) {
        let quote = match self.quote_target(&chat, quoting.as_ref()) {
            Ok(quote) => quote,
            Err(reason) => {
                self.refuse(chat, quoting, Unsent::Sticker, reason);
                return;
            }
        };
        let Some(client) = self.connected_client() else {
            self.refuse(chat, quoting, Unsent::Sticker, Refusal::Offline);
            return;
        };
        let commands = self.commands.clone();
        let dir = self.dirs.media_cache_dir();
        let stickers_dir = self.dirs.saved_sticker_dir();
        let me = self.me();
        let stem_hash = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned);
        let file_hash = stem_hash.or_else(|| {
            std::fs::read(&path)
                .ok()
                .map(|bytes| crate::backend::sticker_store::content_hash(&bytes))
        });
        let cached_sound = file_hash
            .as_deref()
            .and_then(|hash| crate::backend::sticker_store::sound_path(&stickers_dir, hash));
        let archived_audio = if cached_sound.is_none() {
            file_hash
                .as_deref()
                .and_then(|hash| self.archived_sticker_audio(hash))
        } else {
            None
        };
        tokio::spawn(async move {
            let outcome = async {
                let bytes = tokio::fs::read(&path)
                    .await
                    .map_err(|error| error.to_string())?;
                let sound = if let Some((sound_path, mime)) = cached_sound {
                    tokio::fs::read(&sound_path)
                        .await
                        .ok()
                        .map(|audio_bytes| (audio_bytes, mime.to_owned(), None, sound_path))
                } else if let Some(audio) = archived_audio {
                    const MAX_STICKER_AUDIO_BYTES: u64 = 1_000_000;
                    let mime = audio
                        .mimetype
                        .clone()
                        .unwrap_or_else(|| "audio/ogg; codecs=opus".to_owned());
                    let hash = file_hash
                        .clone()
                        .unwrap_or_else(|| crate::backend::sticker_store::content_hash(&bytes));
                    let tmp = media_path(&dir, &chat, &format!("{hash}-sound"), &mime, None);
                    match with_attachment_deadline(
                        attachment_deadline(audio.file_length),
                        download_attachment(&client, &audio, &dir, &tmp, MAX_STICKER_AUDIO_BYTES),
                    )
                    .await
                    {
                        Ok(downloaded) => {
                            let saved = crate::backend::sticker_store::save_sound(
                                &stickers_dir,
                                &hash,
                                &mime,
                                &downloaded,
                            )
                            .unwrap_or(downloaded);
                            tokio::fs::read(&saved)
                                .await
                                .ok()
                                .map(|audio_bytes| (audio_bytes, mime, audio.seconds, saved))
                        }
                        Err(error) => {
                            log::warn!("could not fetch archived sound sticker audio: {error}");
                            None
                        }
                    }
                } else {
                    None
                };
                let prepared = prepare_sticker(&client, bytes, sound).await?;
                quoted_outbound(&client, &chat, &me, &dir, prepared, None, Vec::new(), quote).await
            }
            .await;
            match outcome {
                Ok((row, raw)) => {
                    let _ = commands.send(Command::Outbound {
                        chat,
                        row: Box::new(row),
                        raw,
                        turn: None,
                    });
                }
                Err(error) => {
                    let _ = commands.send(Command::Sent {
                        chat,
                        id: String::new(),
                        error: Some(format!("Could not send the sticker: {error}")),
                    });
                }
            }
        });
    }

    /// Dispatches a selected GIF with its explicit quote and returns both on refusal.
    pub(super) fn send_gif(&mut self, chat: ChatId, gif: Gif, quoting: Option<crate::model::ReplyTarget>) {
        let quote = match self.quote_target(&chat, quoting.as_ref()) {
            Ok(quote) => quote,
            Err(reason) => {
                self.refuse(chat, quoting, Unsent::Gif, reason);
                return;
            }
        };
        let Some(client) = self.connected_client() else {
            self.refuse(chat, quoting, Unsent::Gif, Refusal::Offline);
            return;
        };
        let commands = self.commands.clone();
        let dir = self.dirs.media_cache_dir();
        let me = self.me();
        tokio::spawn(async move {
            let outcome = async {
                let url = gif.mp4.clone();
                let bytes = tokio::task::spawn_blocking(move || {
                    crate::proxy::agent()
                        .get(&url)
                        .call()
                        .and_then(|mut response| response.body_mut().read_to_vec())
                        .map_err(|error| error.to_string())
                })
                .await
                .map_err(|error| error.to_string())??;
                let mut prepared =
                    prepare_media(&client, bytes, "video/mp4", None, true, None).await?;
                if let Content::Video { media, .. } = &mut prepared.content {
                    media.width = Some(gif.width);
                    media.height = Some(gif.height);
                }
                if let Some(video) = prepared.message.video_message.as_option_mut() {
                    video.width = Some(gif.width);
                    video.height = Some(gif.height);
                }
                quoted_outbound(&client, &chat, &me, &dir, prepared, None, Vec::new(), quote).await
            }
            .await;
            match outcome {
                Ok((row, raw)) => {
                    let _ = commands.send(Command::Outbound {
                        chat,
                        row: Box::new(row),
                        raw,
                        turn: None,
                    });
                }
                Err(error) => {
                    let _ = commands.send(Command::Sent {
                        chat,
                        id: String::new(),
                        error: Some(format!("Could not send the GIF: {error}")),
                    });
                }
            }
        });
    }

    /// Archives and sends an uploaded attachment message, then resolves its turn.
    pub(super) fn outbound(&mut self, chat: ChatId, row: Message, raw: Vec<u8>, turn: Option<SendTurn>) {
        let (done, _upload_end) = match turn {
            // Staged before a sign-out: the account it was meant for is gone.
            // Dropping `done` lets the next one in line go.
            Some(turn) if turn.generation != self.privacy_generation => return,
            // The reader cancelled first, even if this was already queued: the
            // upload bubble has left, so nothing may reach the chat. Past this point
            // a cancel finds the message committed and changes nothing.
            Some(turn) if !turn.gate.commit() => {
                if let Some(path) = row.content.media().and_then(|media| media.path.clone()) {
                    self.drop_cached_media(&[path]);
                }
                return;
            }
            Some(turn) => (Some(turn.done), turn.upload_end),
            None => (None, None),
        };
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            self.emit(Event::Error("Not connected to WhatsApp".to_owned()));
            return;
        };
        let Ok(mut message) = wa::Message::decode_from_slice(&raw) else {
            self.emit(Event::Error("Could not encode the attachment".to_owned()));
            return;
        };
        let expiration = self.apply_ephemeral(&chat, &mut message);
        let raw = attachment_archive_raw(&message);
        let id = row.id.clone();
        self.store_message(row, Some(raw), None);
        let extra = self.outgoing_options_for(&chat);
        tokio::spawn(send_outgoing(
            client,
            self.commands.clone(),
            chat,
            jid,
            id,
            message,
            expiration,
            done,
            extra,
        ));
    }

    pub(super) fn outgoing_options_for(&self, chat: &str) -> OutgoingOptions {
        let bot = self.ai_bots.get(chat);
        let hatch_secret = if chat == bot_replies::HATCH_BOT_FBID_JID {
            self.wasa_secrets.get(chat).cloned()
        } else {
            None
        };
        OutgoingOptions {
            bot_persona_id: bot.and_then(|b| b.persona_id.clone()),
            bot_is_muse: bot.is_some_and(|b| b.is_muse),
            hatch_secret,
            me_lid: self.me_lid.clone(),
            force_refresh: false,
        }
    }

    /// Syncs WASA root secrets from `regular_high` AppState so outbound Hatch
    /// messages can be wrapped in `secretEncryptedMessage` and inbound
    /// `<enc type="msmsg">` replies decrypt automatically.
    pub(super) fn sync_wasa_secrets(&mut self) {
        let Some(client) = self.connected_client() else {
            return;
        };
        let cached = self.wasa_secrets.clone();
        let me_lid = self
            .me_lid
            .clone()
            .or_else(|| client.lid().map(|j| j.to_non_ad_string()));
        let me_pn = self
            .me_pn
            .clone()
            .or_else(|| client.pn().map(|j| j.to_non_ad_string()));
        let commands = self.commands.clone();
        tokio::spawn(async move {
            if !cached.is_empty() {
                hatch::seed_msg_secrets_store(&client, &cached, me_lid.as_deref(), me_pn.as_deref())
                    .await;
            }
            match hatch::sync_wasa_root_secrets(&client, me_lid.as_deref(), me_pn.as_deref()).await
            {
                Ok(secrets) if !secrets.is_empty() => {
                    let list = secrets
                        .into_iter()
                        .map(|(chat, s)| (chat, s.target_id, s.secret, s.epoch))
                        .collect();
                    let _ = commands.send(Command::WasaSecretsLoaded { secrets: list });
                }
                Ok(_) => {}
                Err(error) => {
                    log::debug!("WASA root secret sync unavailable: {error}");
                }
            }
        });
        self.maybe_bootstrap_hatch();
    }

    pub(super) fn wasa_secrets_loaded(&mut self, secrets: Vec<(ChatId, String, [u8; 32], i64)>) {
        if secrets.is_empty() {
            return;
        }
        for (chat, target_id, secret, epoch) in secrets {
            self.wasa_secrets.insert(
                chat,
                hatch::WasaRootSecret {
                    target_id,
                    secret,
                    epoch,
                },
            );
        }
        if let Ok(json) = serde_json::to_string(&self.wasa_secrets) {
            let _ = self.archive.set_meta(hatch::WASA_SECRETS_META_KEY, &json);
        }
        self.maybe_bootstrap_hatch();
        if self.wasa_secrets.contains_key(bot_replies::HATCH_BOT_FBID_JID)
            && !self.ai_bots.contains_key(bot_replies::HATCH_BOT_FBID_JID)
        {
            self.load_ai_bots();
        }
    }

    /// Sends one WASA-encrypted `channel.bootstrap` request to Hatch so it
    /// pushes `identity.updated` (real assistant name and encrypted avatar).
    pub(super) fn maybe_bootstrap_hatch(&mut self) {
        if self.hatch_bootstrapped {
            return;
        }
        let Some(client) = self.connected_client() else {
            return;
        };
        let Some(root) = self.wasa_secrets.get(bot_replies::HATCH_BOT_FBID_JID).cloned() else {
            return;
        };
        let Some(me_lid) = self
            .me_lid
            .clone()
            .or_else(|| client.lid().map(|j| j.to_non_ad_string()))
        else {
            return;
        };
        self.hatch_bootstrapped = true;
        tokio::spawn(async move {
            if let Err(error) = hatch::send_bootstrap(&client, &me_lid, &root).await {
                log::debug!("Hatch channel.bootstrap request failed: {error}");
            }
        });
    }

    /// Applies an incoming E2EE `HatchMetadataSync` (`identity.updated`)
    /// update: persists the real name & encrypted avatar descriptor, renames
    /// the chat, refreshes the Muse AI list, and downloads the real photo.
    pub(super) fn handle_hatch_metadata_sync(&mut self, sync: &wa::HatchMetadataSync) {
        let Some(update) = hatch::parse_hatch_metadata_sync(sync) else {
            return;
        };
        let mut identity = self.hatch_identity.clone().unwrap_or_default();
        identity.linked = true;
        if let Some(name) = update.name.filter(|n| !n.is_empty()) {
            identity.name = name;
        }
        let avatar_updated = if let Some(media) = update.secure_image {
            let changed = identity.secure_image.as_ref() != Some(&media);
            identity.secure_image = Some(media);
            changed
        } else {
            false
        };
        if let Ok(json) = serde_json::to_string(&identity) {
            let _ = self.archive.set_meta(hatch::HATCH_IDENTITY_META_KEY, &json);
        }
        self.hatch_identity = Some(identity.clone());

        let hatch_id = bot_replies::HATCH_BOT_FBID_JID;
        if !identity.name.is_empty() {
            if let Ok(Some(chat)) = self.archive.chat(hatch_id)
                && chat.name != identity.name
                && self.archive.rename_chat(hatch_id, &identity.name).is_ok()
            {
                self.emit_chat(hatch_id);
            }
            if let Some(bot) = self.ai_bots.get_mut(hatch_id) {
                bot.name = identity.name.clone();
            } else {
                self.ai_bots.insert(
                    hatch_id.to_owned(),
                    crate::model::AiBot {
                        jid: hatch_id.to_owned(),
                        name: identity.name.clone(),
                        description: Some("Muse AI personal assistant".to_owned()),
                        product: "Muse AI".to_owned(),
                        persona_id: None,
                        avatar_url: None,
                        emoji: None,
                        is_muse: true,
                    },
                );
            }
            let mut bots: Vec<_> = self.ai_bots.values().cloned().collect();
            bots.sort_by_key(|bot| (!bot.is_muse, bot.jid != bot_replies::META_AI_FBID_JID));
            self.emit(Event::AiBots {
                bots,
                loading: self.ai_bots_loading,
                error: None,
            });
        }
        if let Some(media) = identity.secure_image
            && (avatar_updated || last_avatar(&self.avatar_file(hatch_id, false)).is_none())
        {
            self.spawn_hatch_avatar_download(media);
        }
    }

    pub(super) fn spawn_hatch_avatar_download(&mut self, media: hatch::HatchSecureMedia) {
        let Some(client) = self.connected_client() else {
            return;
        };
        let id = bot_replies::HATCH_BOT_FBID_JID.to_owned();
        let thumb_path = self.avatar_file(&id, false);
        let full_path = self.avatar_file(&id, true);
        let commands = self.commands.clone();
        tokio::spawn(async move {
            match hatch::download_hatch_avatar(&client, &media, thumb_path, full_path).await {
                Ok((thumb, full)) => {
                    let _ = commands.send(Command::AvatarFetched {
                        id: id.clone(),
                        full: false,
                        path: Some(thumb),
                    });
                    let _ = commands.send(Command::AvatarFetched {
                        id,
                        full: true,
                        path: Some(full),
                    });
                }
                Err(error) => {
                    log::debug!("Hatch avatar download failed: {error}");
                }
            }
        });
    }

    /// Queries WhatsApp's Hatch/WASS (Muse AI) and first-party Meta AI directories.
    pub(super) fn load_ai_bots(&mut self) {
        if self.ai_bots_loading {
            return;
        }
        let Some(client) = self.connected_client() else {
            let bots: Vec<_> = self.ai_bots.values().cloned().collect();
            self.emit(Event::AiBots {
                bots,
                loading: false,
                error: Some("Not connected to WhatsApp".to_owned()),
            });
            return;
        };
        self.ai_bots_loading = true;
        let existing: Vec<_> = self.ai_bots.values().cloned().collect();
        self.emit(Event::AiBots {
            bots: existing,
            loading: true,
            error: None,
        });
        let cached_hatch = self.hatch_identity.clone();
        let has_hatch_chat = self
            .archive
            .chat(bot_replies::HATCH_BOT_FBID_JID)
            .ok()
            .flatten()
            .is_some()
            || self
                .wasa_secrets
                .contains_key(bot_replies::HATCH_BOT_FBID_JID);
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let (bots, error) =
                bot_replies::fetch_ai_bots(&client, cached_hatch, has_hatch_chat).await;
            let _ = commands.send(Command::AiBotsLoaded { bots, error });
        });
    }

    pub(super) fn ai_bots_loaded(&mut self, mut bots: Vec<crate::model::AiBot>, error: Option<String>) {
        self.ai_bots_loading = false;
        self.ai_bots.clear();
        for bot in &mut bots {
            if bot.jid == bot_replies::HATCH_BOT_FBID_JID
                && let Some(identity) = self.hatch_identity.as_ref()
                && !identity.name.is_empty()
            {
                bot.name = identity.name.clone();
            }
            self.ai_bots.insert(bot.jid.clone(), bot.clone());
            // Hydrate existing archived @bot chats whose name was still a raw id
            // or generic pushname (e.g. `~Meta AI` for Hatch).
            if let Ok(Some(chat)) = self.archive.chat(&bot.jid)
                && (chat.name == fallback_name(&bot.jid)
                    || chat.name.chars().all(|ch| ch.is_ascii_digit())
                    || (bot.jid == bot_replies::HATCH_BOT_FBID_JID
                        && matches!(chat.name.as_str(), "Meta AI" | "~Meta AI" | "Muse")))
                && chat.name != bot.name
                && self.archive.rename_chat(&bot.jid, &bot.name).is_ok()
            {
                self.emit_chat(&bot.jid);
            }
            if bot.jid == bot_replies::HATCH_BOT_FBID_JID {
                self.maybe_bootstrap_hatch();
                if let Some(media) = self
                    .hatch_identity
                    .as_ref()
                    .and_then(|h| h.secure_image.clone())
                {
                    self.spawn_hatch_avatar_download(media);
                }
            } else if bot.avatar_url.is_some() {
                self.fetch_avatar(bot.jid.clone(), false);
            }
        }
        self.emit(Event::AiBots {
            bots,
            loading: false,
            error,
        });
    }

    pub(super) fn react(&mut self, chat: ChatId, id: String, emoji: String) {
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            self.emit(Event::Error("Not connected to WhatsApp".to_owned()));
            return;
        };
        let Ok(Some(target)) = self.archive.message(&chat, &id) else {
            return;
        };
        let me = self.me();
        if let Ok(Some(updated)) = self.archive.set_reaction(&chat, &id, &me, true, &emoji) {
            self.emit(Event::MessageUpdated(Box::new(updated)));
        }
        let key = {
            let mut proto = wa::MessageKey::default();
            proto.remote_jid = Some(chat.clone());
            proto.from_me = Some(target.from_me);
            proto.id = Some(id);
            proto.participant = (jid.is_group() && !target.from_me).then(|| target.sender.clone());
            proto
        };
        tokio::spawn(async move {
            if client.send_reaction_raw(jid, key, &emoji).await.is_err() {
                log::warn!("could not send a reaction");
            }
        });
    }

    /// Pins or unpins one message for everyone in the chat, for seven days.
    /// The archive is written only once WhatsApp answers, so a request that
    /// never reaches the phone leaves nothing behind.
    pub(super) fn next_pin_generation(&mut self, chat: &str, id: &str) -> u64 {
        let slot = self
            .pin_generation
            .entry((chat.to_owned(), id.to_owned()))
            .or_insert(0);
        *slot = slot.wrapping_add(1);
        *slot
    }

    pub(super) fn set_pin(&mut self, chat: ChatId, id: String, pinned: bool) {
        let generation = self.next_pin_generation(&chat, &id);
        let session = self.star_session;
        let commands = self.commands.clone();
        let now = crate::util::now();
        if pinned && self.archive.pin_full(&chat, &id, now).unwrap_or(true) {
            self.emit(Event::Error(
                "This chat already has three pinned messages".to_owned(),
            ));
            return;
        }
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            let _ = commands.send(Command::MessagePinned {
                chat,
                message: id,
                pinned,
                at: now,
                generation,
                session,
                expires_at: now + PIN_SECS,
                result: Err("Not connected to WhatsApp".to_owned()),
            });
            return;
        };
        let Ok(Some(target)) = self.archive.message(&chat, &id) else {
            let _ = commands.send(Command::MessagePinned {
                chat,
                message: id,
                pinned,
                at: now,
                generation,
                session,
                expires_at: now + PIN_SECS,
                result: Err("This message is not stored on this computer".to_owned()),
            });
            return;
        };
        let from_me = target.from_me;
        let participant = (jid.is_group() && !from_me)
            .then(|| target.sender.clone())
            .and_then(|sender| Self::jid_of(&sender));
        let expires_at = now + PIN_SECS;
        tokio::spawn(async move {
            let target = whatsapp_rust::MessageId::new(&id).and_then(|message_id| {
                whatsapp_rust::MessageRef::new(&jid, message_id, participant.as_ref(), from_me)
            });
            let result = match target {
                Ok(target) if pinned => client
                    .pin_message(&target, PinDuration::Days7)
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string()),
                Ok(target) => client
                    .unpin_message(&target)
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string()),
                // Only an empty id or a group message without its author fails here.
                Err(error) => Err(error.to_string()),
            };
            let _ = commands.send(Command::MessagePinned {
                chat,
                message: id,
                pinned,
                at: now,
                generation,
                session,
                expires_at,
                result,
            });
        });
    }

    /// Stores a pin or an unpin that arrived as a message of its own, from
    /// this account's other device or from anyone in the chat.
    pub(super) fn ingest_pin(
        &mut self,
        chat: &str,
        pin: &wa::message::PinInChatMessage,
        base: &wa::Message,
        at: i64,
        sender: &str,
        from_me: bool,
    ) {
        let duration = base
            .message_context_info
            .as_option()
            .and_then(|context| context.message_add_on_duration_in_secs)
            .unwrap_or(0);
        let Some((id, pinned, duration)) = pin_action(pin, duration) else {
            return;
        };
        self.next_pin_generation(chat, &id);
        let by = crate::archive::Pinner {
            by_me: from_me,
            sender: sender.to_owned(),
        };
        let written = if pinned {
            let secs = if duration == 0 {
                PIN_SECS
            } else {
                i64::from(duration)
            };
            self.archive
                .pin_from(chat, &id, at, at.saturating_add(secs), &by)
        } else {
            // The notice names whoever made it, so an unpin keeps it too.
            self.archive.set_pin(chat, &id, false, at, 0, &by)
        };
        match written {
            Ok(true) => self.emit_pins(chat),
            Ok(false) => {}
            Err(error) => self.emit(Event::Error(error.to_string())),
        }
    }

    /// Hands one chat's active pins to the interface.
    pub(super) fn emit_pins(&self, chat: &str) {
        match self.archive.chat_pins(chat, crate::util::now()) {
            Ok(items) => self.emit(Event::Pins {
                chat: chat.to_owned(),
                items,
            }),
            Err(error) => self.emit(Event::Error(error.to_string())),
        }
    }
}


// --- free helpers ----------------------------------------------------------

pub(super) fn outgoing_forward(
    original: &wa::Message,
    expiration: Option<u32>,
    own: bool,
) -> (wa::Message, Option<u32>) {
    let mut message = original.get_base_message().prepare_for_forward();
    if let Some(mut context) = context_of(&message).cloned() {
        // A forward belongs to the destination chat. The library retains the
        // source timer, including when the destination has no timer at all.
        context.expiration = None;
        context.ephemeral_setting_timestamp = None;
        context.ephemeral_shared_secret = None;
        // A forward keeps the visible `@all` and drops the notify bit, so the
        // destination chat is not mentioned. Other bits stay.
        silence_everyone(&mut context);
        if own {
            context.is_forwarded = None;
            context.forwarding_score = None;
        }
        message.set_context_info(context);
    }
    let expiration = apply_ephemeral_expiration(&mut message, expiration);
    (message, expiration)
}

/// Spells out the mentions in an outgoing forward's text or caption.
pub(super) fn spell_out_body(message: &mut wa::Message, names: &[(String, String)]) {
    if names.is_empty() {
        return;
    }
    let spell = |text: &mut Option<String>| {
        if let Some(text) = text.as_mut() {
            *text = crate::mentions::spell_out(text, names);
        }
    };
    spell(&mut message.conversation);
    if let Some(text) = message.extended_text_message.as_option_mut() {
        spell(&mut text.text);
    }
    if let Some(image) = message.image_message.as_option_mut() {
        spell(&mut image.caption);
    }
    for video in [
        message.video_message.as_option_mut(),
        message.ptv_message.as_option_mut(),
    ]
    .into_iter()
    .flatten()
    {
        spell(&mut video.caption);
    }
    if let Some(document) = message.document_message.as_option_mut() {
        spell(&mut document.caption);
    }
}

/// Spells out the mentions in our stored copy of a forward, as sent.
pub(super) fn spell_out_content(content: &mut Content, names: &[(String, String)]) {
    if names.is_empty() {
        return;
    }
    match content {
        Content::Text { text, .. } => *text = crate::mentions::spell_out(text, names),
        Content::Image {
            caption: Some(caption),
            ..
        }
        | Content::Video {
            caption: Some(caption),
            ..
        }
        | Content::Document {
            caption: Some(caption),
            ..
        } => *caption = crate::mentions::spell_out(caption, names),
        _ => {}
    }
}

pub(super) fn apply_ephemeral_expiration(message: &mut wa::Message, expiration: Option<u32>) -> Option<u32> {
    let expiration = expiration.filter(|expiration| *expiration > 0)?;
    message
        .set_ephemeral_expiration(expiration)
        .then_some(expiration)
}

#[derive(Clone, Debug, Default)]
pub(super) struct OutgoingOptions {
    bot_persona_id: Option<String>,
    bot_is_muse: bool,
    hatch_secret: Option<hatch::WasaRootSecret>,
    me_lid: Option<String>,
    force_refresh: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn send_outgoing(
    client: Arc<Client>,
    commands: mpsc::UnboundedSender<Command>,
    chat: ChatId,
    jid: Jid,
    id: String,
    mut message: wa::Message,
    ephemeral_expiration: Option<u32>,
    done: Option<oneshot::Sender<()>>,
    extra: OutgoingOptions,
) {
    let wire_jid = bot_replies::wire_jid_for_send(&jid);
    if wire_jid.is_bot() {
        bot_replies::attach_bot_metadata(&mut message, extra.bot_persona_id.as_deref(), &wire_jid);
    }
    let bot_nodes = bot_replies::bot_send_stanza_nodes(&wire_jid, extra.bot_is_muse);
    // Hatch/Muse (`1807055946647697@bot`) works with normal bot metadata and
    // stanza nodes; wrapping outbound messages in `secretEncryptedMessage`
    // (`wrap_hatch_outbound`) causes the phone to reject them as unsupported.
    let is_hatch = false;

    let result = async {
        let mut stanza_type_override: Option<whatsapp_rust::wacore::send::StanzaType> = None;
        if is_hatch {
            let me_lid = extra
                .me_lid
                .clone()
                .or_else(|| client.lid().map(|j| j.to_non_ad_string()));
            let me_pn = client.pn().map(|j| j.to_non_ad_string());
            let root = match extra.hatch_secret.clone() {
                Some(secret) => Some(secret),
                None => {
                    match hatch::sync_wasa_root_secrets(&client, me_lid.as_deref(), me_pn.as_deref())
                        .await
                    {
                        Ok(secrets) => {
                            let found = secrets.get(bot_replies::HATCH_BOT_FBID_JID).cloned();
                            if !secrets.is_empty() {
                                let list = secrets
                                    .into_iter()
                                    .map(|(chat, s)| (chat, s.target_id, s.secret, s.epoch))
                                    .collect();
                                let _ = commands.send(Command::WasaSecretsLoaded { secrets: list });
                            }
                            found
                        }
                        Err(error) => {
                            log::warn!("could not fetch WASA root secret before Hatch send: {error}");
                            None
                        }
                    }
                }
            };
            if let (Some(lid), Some(root)) = (me_lid.as_deref(), root.as_ref()) {
                stanza_type_override = Some(hatch::stanza_type_for(&message));
                message = hatch::wrap_hatch_outbound(
                    &message,
                    &id,
                    lid,
                    bot_replies::HATCH_BOT_FBID_JID,
                    root,
                )?;
            } else {
                log::warn!("sending to Hatch bot without WASA root secret or LID");
            }
        }
        if wire_jid.is_group() {
            // Uses whatsapp-rust's send cache; only a miss queries the server,
            // exactly as encryption would. No separate burst of metadata queries.
            let group = client
                .groups()
                .routing_info(&wire_jid)
                .await
                .map_err(|error| error.to_string())?;
            let lids = group
                .participants
                .iter()
                .filter(|jid| jid.is_lid())
                .filter_map(|lid| {
                    group
                        .phone_jid_for_lid_user(lid.user_base())
                        .map(|pn| (lid.user_base().to_owned(), pn.user_base().to_owned()))
                })
                .collect();
            let recipients = group
                .participants
                .iter()
                .map(Jid::to_non_ad_string)
                .collect();
            let (stored, mut saved) = mpsc::unbounded_channel();
            commands
                .send(Command::GroupRecipients {
                    chat: chat.clone(),
                    id: id.clone(),
                    recipients,
                    lids,
                    stored,
                })
                .map_err(|_| "The application is shutting down".to_owned())?;
            if saved.recv().await != Some(true) {
                return Err("Could not save the group message recipients".to_owned());
            }
        }
        let message_id = whatsapp_rust::MessageId::new(&id).map_err(|error| error.to_string())?;
        let mut options = SendOptions::default().with_message_id(message_id);
        if let Some(expiration) = ephemeral_expiration {
            options = options.with_ephemeral_expiration(expiration);
        }
        if let Some(stanza_type) = stanza_type_override {
            options = options.with_stanza_type_override(stanza_type);
        }
        if !bot_nodes.is_empty() {
            options = options.with_extra_stanza_nodes(bot_nodes);
        }
        if extra.force_refresh {
            options = options
                .with_group_metadata_freshness(whatsapp_rust::Freshness::Refresh)
                .with_device_freshness(whatsapp_rust::Freshness::Refresh);
        }
        client
            .send(whatsapp_rust::SendRequest::new(&wire_jid, message).with_options(options))
            .await
            .map_err(|error| error.to_string())?;
        Ok(())
    }
    .await;
    if let Some(done) = done {
        let _ = done.send(());
    }
    let _ = commands.send(Command::Sent {
        chat,
        id,
        error: result.err(),
    });
}

pub(super) fn forwarded_row(
    mut source: Message,
    chat: ChatId,
    sender: String,
    id: String,
    timestamp: i64,
    mentions: Vec<MentionRef>,
    thumbnail: Option<Vec<u8>>,
) -> Message {
    source.id = id;
    source.chat = chat;
    source.sender = sender;
    source.sender_name = None;
    source.from_me = true;
    source.timestamp = timestamp;
    source.status = Delivery::Pending;
    source.delivered_at = None;
    source.read_at = None;
    source.quoted = None;
    source.reactions.clear();
    source.edited = false;
    source.mentions = mentions;
    source.forwarded = true;
    source.thumbnail = thumbnail;
    source
}

/// Read receipts grouped by where they go, each with the message ids it
/// names. A group's carry each message's sender. A message received through
/// a broadcast list goes back to that list with its sender, which is how
/// WhatsApp addresses a list message's receipt; the others go to the chat.
pub(super) fn read_receipt_batches(
    is_group: bool,
    ids: Vec<(String, String, Option<String>)>,
) -> BTreeMap<(Option<String>, Option<String>), Vec<String>> {
    let mut batches: BTreeMap<_, Vec<String>> = BTreeMap::new();
    for (id, sender, list) in ids {
        let sender = (is_group || list.is_some()).then_some(sender);
        batches.entry((list, sender)).or_default().push(id);
    }
    batches
}

/// The message an edit, a deletion or a reaction names.
pub(super) fn message_target(message: &wa::Message) -> Option<String> {
    match message.protocol_message.as_option() {
        Some(protocol) => protocol.key.as_option().and_then(|key| key.id.clone()),
        None => reaction_target(message),
    }
}

/// The message a reaction names, plain or encrypted.
pub(super) fn reaction_target(message: &wa::Message) -> Option<String> {
    if let Some(reaction) = message.reaction_message.as_option() {
        return reaction.key.as_option().and_then(|key| key.id.clone());
    }
    if !message.enc_reaction_message.is_set() {
        return None;
    }
    extract_secret_encrypted(message)
        .filter(|env| env.kind == SecretEncKind::EncReaction)
        .and_then(|env| env.target_id().map(str::to_owned))
}

/// The broadcast list a contact's message came through, when it is one: the
/// list it was addressed to, which its receipts go back to.
pub(super) fn received_through_list(source: &MessageSource) -> Option<String> {
    (source.chat.is_broadcast_list() && !source.is_from_me).then(|| source.chat.to_non_ad_string())
}

/// Fallback chat name from a phone number or bare id.
pub(super) fn fallback_name(id: &str) -> String {
    match crate::model::phone_of(id) {
        Some(digits) => crate::util::phone(digits),
        None if ChatKind::from_id(id) == ChatKind::Group => String::new(),
        None => id.split('@').next().unwrap_or(id).to_owned(),
    }
}

/// Whether a chat's stored name outranks one rebuilt from contacts: a group's
/// subject, or a channel's name from the server. A channel still showing its
/// bare id may be renamed.
pub(super) fn keeps_its_name(chat: &Chat) -> bool {
    chat.kind == ChatKind::Group || (chat.is_channel() && chat.name != fallback_name(&chat.id))
}

/// Normalizes WhatsApp timestamps to seconds.
/// Where a deleted or cleared chat ends: the last message the deleting device
/// knew about, or the moment of the action when it sent no message range.
pub(super) fn removal_point(last_message: Option<i64>, action: i64) -> i64 {
    last_message
        .filter(|timestamp| *timestamp > 0)
        .map_or(action, seconds)
}

pub(super) fn seconds(timestamp: i64) -> i64 {
    if timestamp > 100_000_000_000 {
        timestamp / 1000
    } else {
        timestamp.max(0)
    }
}

pub(super) fn sanitize(id: &str) -> String {
    id.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// Reject the whole extension instead of repairing path syntax or truncating it.
/// This alphabet is safe on both Unix and Windows, regardless of the host OS.
pub(super) fn safe_extension(extension: &str) -> String {
    if extension.is_empty()
        || extension.len() > 16
        || !extension
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return "bin".to_owned();
    }
    extension.to_ascii_lowercase()
}

pub(super) fn extension_for(mime: &str, file_name: Option<&str>) -> String {
    // Inspect the complete suffix, without host-specific Path parsing that could
    // discard separators within it. The rest of the name is sanitized separately.
    if let Some(extension) = file_name
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension)
    {
        return safe_extension(extension);
    }
    let mime = mime.split(';').next().unwrap_or(mime);
    safe_extension(match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "video/mp4" => "mp4",
        "video/3gpp" => "3gp",
        "audio/ogg" => "ogg",
        "audio/mpeg" => "mp3",
        "audio/mp4" => "m4a",
        "audio/aac" => "aac",
        "audio/wav" => "wav",
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        // Split at the first slash so extra slashes remain and are rejected.
        _ => mime.split_once('/').map_or("bin", |(_, subtype)| subtype),
    })
}

/// A document's own name in the reader's download folder, made safe for
/// every platform's file system: no path, no characters Windows refuses, no
/// device names, no leading dot, at most 120 characters before a validated
/// extension. `None` when nothing of the name is left.
pub(super) fn named_media_path(dir: &Path, mime: &str, file_name: &str) -> Option<PathBuf> {
    let extension = extension_for(mime, Some(file_name));
    // Only the last component of whatever path the sender's name holds.
    let name = file_name.rsplit(['/', '\\']).next().unwrap_or_default();
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let stem: String = stem
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .take(120)
        .collect();
    let stem = stem
        .trim_start_matches(['.', ' '])
        .trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        return None;
    }
    let device = stem.split('.').next().unwrap_or(stem).to_ascii_uppercase();
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((device.starts_with("COM") || device.starts_with("LPT"))
            && device.len() == 4
            && device[3..].chars().all(|c| c.is_ascii_digit()));
    let stem = if reserved {
        format!("_{stem}")
    } else {
        stem.to_owned()
    };
    Some(dir.join(format!("{stem}.{extension}")))
}

pub(super) fn media_path(dir: &Path, chat: &str, id: &str, mime: &str, file_name: Option<&str>) -> PathBuf {
    let extension = extension_for(mime, file_name);
    let stem = match file_name.and_then(|name| Path::new(name).file_stem()?.to_str()) {
        Some(name) => format!("{}-{}", sanitize(id), sanitize(name)),
        None => format!("{}-{}", sanitize(chat), sanitize(id)),
    };
    // The stem contains only ASCII alphanumerics, '_' and '-', and the validated
    // extension only alphanumerics and '-'. The single literal dot cannot create
    // a path component, drive prefix or alternate data stream on either OS.
    dir.join(format!("{stem}.{extension}"))
}

/// Reserve each destination atomically, including when another save is racing
/// us. Checking existence before fs::copy could still overwrite a user's file.
pub(super) fn save_album_copy(source: &Path, folder: &Path, name: &str) -> std::io::Result<PathBuf> {
    use std::io::ErrorKind;
    let name = Path::new(name)
        .file_name()
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "Invalid attachment name"))?;
    let path = Path::new(name);
    let stem = path.file_stem().unwrap_or(name).to_string_lossy();
    let extension = path
        .extension()
        .map(|value| format!(".{}", value.to_string_lossy()))
        .unwrap_or_default();
    let mut input = std::fs::File::open(source)?;
    let mut number = 1usize;
    loop {
        let target = if number == 1 {
            folder.join(name)
        } else {
            folder.join(format!("{stem} ({number}){extension}"))
        };
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut output) => {
                if let Err(error) = std::io::copy(&mut input, &mut output) {
                    drop(output);
                    let _ = std::fs::remove_file(&target);
                    return Err(error);
                }
                return Ok(target);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error),
        }
    }
}

/// Converts optional protocol dimensions and file size into local attachment metadata.
pub(super) fn media(
    mime: Option<&String>,
    size: Option<u64>,
    width: Option<u32>,
    height: Option<u32>,
) -> Media {
    Media {
        mime: mime.cloned().unwrap_or_default(),
        size: size.unwrap_or(0),
        width,
        height,
        album: None,
        path: None,
        state: Default::default(),
    }
}

pub(super) fn non_empty(text: &Option<String>) -> Option<String> {
    text.clone().filter(|text| !text.trim().is_empty())
}

/// Builds a text body with optional quote and mention context.
///
/// [`crate::mentions::ALL_ID`] in `mentions` sets the everyone bit and is not
/// written as a participant JID.
pub(super) fn outgoing_text(
    text: String,
    mut context: Option<wa::ContextInfo>,
    mentions: &[String],
) -> wa::Message {
    let (jids, mention_all) = participant_mentions(mentions);
    if !jids.is_empty() || mention_all {
        let ctx = context.get_or_insert_default();
        if !jids.is_empty() {
            ctx.mentioned_jid = jids;
        }
        if mention_all {
            ctx.non_jid_mentions = Some(crate::mentions::with_flag(ctx.non_jid_mentions));
        }
    }
    match context {
        Some(context) => wa::Message::text_with_context(text, context),
        None => wa::Message::text(text),
    }
}

/// Puts a link preview on an outgoing text, keeping its quote and mentions.
/// `matched` is the link as it appears in the text.
pub(super) fn attach_preview(
    message: &mut wa::Message,
    matched: &str,
    preview: &crate::model::ComposedPreview,
) {
    use wa::message::extended_text_message::PreviewType;
    let mut extended = message.extended_text_message.take().unwrap_or_default();
    if let Some(text) = message.conversation.take() {
        extended.text = Some(text);
    }
    extended.matched_text = Some(matched.to_owned());
    extended.title = preview.preview.title.clone();
    extended.description = preview.preview.description.clone();
    if let Some(bytes) = &preview.thumbnail {
        let size = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .ok()
            .and_then(|reader| reader.into_dimensions().ok());
        extended.jpeg_thumbnail = Some(bytes.clone());
        extended.thumbnail_width = size.map(|(width, _)| width);
        extended.thumbnail_height = size.map(|(_, height)| height);
    }
    extended.preview_type = Some(PreviewType::NONE);
    message.extended_text_message = MessageField::some(extended);
}

/// JIDs to put in `mentioned_jid`, and whether everyone should be notified.
pub(super) fn participant_mentions(mentions: &[String]) -> (Vec<String>, bool) {
    let mention_all = mentions.iter().any(|id| id == crate::mentions::ALL_ID);
    let jids = mentions
        .iter()
        .filter(|id| id.as_str() != crate::mentions::ALL_ID)
        .cloned()
        .collect();
    (jids, mention_all)
}

/// Drops the everyone notify bit from a context and from the message it quotes.
pub(super) fn silence_everyone(context: &mut wa::ContextInfo) {
    context.non_jid_mentions = crate::mentions::without_flag(context.non_jid_mentions);
    let Some(quoted) = context.quoted_message.as_option_mut() else {
        return;
    };
    // Quotes may retain protocol wrappers, while set_context_info operates on
    // the core body. Keep that body when replacing the quoted copy.
    let mut base = quoted.get_base_message().clone();
    let Some(mut inner) = context_of(&base).cloned() else {
        return;
    };
    let silenced = crate::mentions::without_flag(inner.non_jid_mentions);
    if silenced == inner.non_jid_mentions {
        return;
    }
    inner.non_jid_mentions = silenced;
    if base.set_context_info(inner) {
        *quoted = base;
    }
}

/// A location message: the coordinates and nothing else, because a computer
/// has no place name to send. A quote rides inside the location, where a
/// phone puts it.
pub(super) fn outgoing_location(
    latitude: f64,
    longitude: f64,
    context: Option<wa::ContextInfo>,
) -> wa::Message {
    let mut message = wa::Message::default();
    let mut location = wa::message::LocationMessage::default();
    location.degrees_latitude = Some(latitude);
    location.degrees_longitude = Some(longitude);
    message.location_message = MessageField::some(location);
    if let Some(context) = context {
        let _ = message.set_context_info(context);
    }
    message
}
