use super::*;

/// Extracts quote and mention context from a message.
pub(super) fn context_of(base: &wa::Message) -> Option<&wa::ContextInfo> {
    if let Some(inner) = bot_replies::invoked(base) {
        return context_of(inner);
    }
    if let Some(reply) = base.rich_response_message.as_option() {
        return reply.context_info.as_option();
    }
    if let Some(text) = base.extended_text_message.as_option() {
        return text.context_info.as_option();
    }
    if let Some(image) = base.image_message.as_option() {
        return image.context_info.as_option();
    }
    if let Some(video) = base
        .video_message
        .as_option()
        .or(base.ptv_message.as_option())
    {
        return video.context_info.as_option();
    }
    if let Some(audio) = base.audio_message.as_option() {
        return audio.context_info.as_option();
    }
    if let Some(document) = base.document_message.as_option() {
        return document.context_info.as_option();
    }
    if let Some(sticker) = sticker_of(base) {
        return sticker.context_info.as_option();
    }
    if let Some(location) = base.location_message.as_option() {
        return location.context_info.as_option();
    }
    if let Some(location) = base.live_location_message.as_option() {
        return location.context_info.as_option();
    }
    if let Some(contact) = base.contact_message.as_option() {
        return contact.context_info.as_option();
    }
    if let Some(contacts) = base.contacts_array_message.as_option() {
        return contacts.context_info.as_option();
    }
    if let Some(poll) = base
        .poll_creation_message
        .as_option()
        .or(base.poll_creation_message_v2.as_option())
        .or(base.poll_creation_message_v3.as_option())
    {
        return poll.context_info.as_option();
    }
    interactive::context(base)
}

/// Returns raw JIDs mentioned by a message.
pub(super) fn mentioned_of(base: &wa::Message) -> Vec<String> {
    context_of(base)
        .map(|context| context.mentioned_jid.clone())
        .unwrap_or_default()
}

/// Participant JIDs plus [`crate::mentions::ALL_ID`] when everyone was notified.
pub(super) fn recorded_mention_ids(base: &wa::Message) -> Vec<String> {
    let mut ids = mentioned_of(base);
    if crate::mentions::flagged(context_of(base).and_then(|context| context.non_jid_mentions)) {
        crate::mentions::push_everyone_id(&mut ids);
    }
    ids
}

/// Whether WhatsApp shows this message as forwarded many times. whatsapp-rust
/// raises the score of a forward to its frequently-forwarded sentinel (127)
/// once it reaches 5, the threshold WhatsApp Web uses.
pub(super) fn frequently_forwarded(base: &wa::Message) -> bool {
    const FREQUENTLY_FORWARDED_SCORE: u32 = 5;
    context_of(base)
        .and_then(|context| context.forwarding_score)
        .is_some_and(|score| score >= FREQUENTLY_FORWARDED_SCORE)
}

pub(super) fn forwarded_of(base: &wa::Message) -> bool {
    context_of(base).is_some_and(|context| {
        context.is_forwarded.unwrap_or(false) || context.forwarding_score.unwrap_or(0) > 0
    })
}

/// Extracts the attachment or link-preview thumbnail.
pub(super) fn thumbnail_of(base: &wa::Message) -> Option<Vec<u8>> {
    let bytes = if let Some(image) = base.image_message.as_option() {
        image.jpeg_thumbnail.clone()
    } else if let Some(video) = base
        .video_message
        .as_option()
        .or(base.ptv_message.as_option())
    {
        video.jpeg_thumbnail.clone()
    } else if let Some(document) = base.document_message.as_option() {
        document.jpeg_thumbnail.clone()
    } else if let Some(location) = base.location_message.as_option() {
        location.jpeg_thumbnail.clone()
    } else if let Some(live) = base.live_location_message.as_option() {
        live.jpeg_thumbnail.clone()
    } else if let Some(text) = base.extended_text_message.as_option() {
        text.jpeg_thumbnail.clone()
    } else {
        interactive::image(base).and_then(|image| image.jpeg_thumbnail.clone())
    };
    bytes.filter(|bytes| !bytes.is_empty())
}

/// Builds the live location content for a message, plus the id of the
/// message it quotes, which may be the start of the share it continues.
pub(super) fn live_location_of(base: &wa::Message) -> Option<(Content, Option<String>)> {
    if let Some(live) = base.live_location_message.as_option() {
        let reference = live
            .context_info
            .as_option()
            .and_then(|context| context.stanza_id.clone())
            .filter(|id| !id.is_empty());
        return Some((live_location_content(live, false), reference));
    }
    if let Some(location) = base.location_message.as_option()
        && location.is_live == Some(true)
    {
        return Some((
            Content::LiveLocation {
                latitude: location.degrees_latitude.unwrap_or(0.0),
                longitude: location.degrees_longitude.unwrap_or(0.0),
                accuracy_m: location.accuracy_in_meters,
                speed_mps: location.speed_in_mps,
                heading_deg: location.degrees_clockwise_from_magnetic_north,
                sequence: 0,
                ended: false,
                updated: 0,
                newer_on_phone: false,
            },
            None,
        ));
    }
    None
}

pub(super) fn live_location_content(live: &wa::message::LiveLocationMessage, ended: bool) -> Content {
    Content::LiveLocation {
        latitude: live.degrees_latitude.unwrap_or(0.0),
        longitude: live.degrees_longitude.unwrap_or(0.0),
        accuracy_m: live.accuracy_in_meters,
        speed_mps: live.speed_in_mps,
        heading_deg: live.degrees_clockwise_from_magnetic_north,
        sequence: live.sequence_number.unwrap_or(0),
        ended,
        updated: 0,
        newer_on_phone: false,
    }
}

/// Carries a stored live location's notice about the positions the phone
/// keeps to itself into a replayed classification of the same message. A
/// replay brings no newer readable position, so the notice stands; only an
/// advancing position or a share the phone reports as finished takes it back.
pub(super) fn keep_live_location_notice(incoming: &mut Content, existing: &Message) {
    if !matches!(incoming, Content::LiveLocation { .. }) {
        return;
    }
    let stored = matches!(
        existing.content,
        Content::LiveLocation {
            newer_on_phone: true,
            ..
        }
    );
    // `live_location_newer` needs the share, so decide before borrowing the
    // incoming content's own fields.
    let advances = live_location_newer(existing, incoming);
    let ended = matches!(incoming, Content::LiveLocation { ended: true, .. });
    let Content::LiveLocation { newer_on_phone, .. } = incoming else {
        return;
    };
    *newer_on_phone = stored && !advances && !ended;
}

/// The last position of a share that history reports as finished.
pub(super) fn finished_live_location(last: &wa::message::LiveLocationMessage, sent: i64) -> Content {
    let mut content = live_location_content(last, true);
    if let Content::LiveLocation { updated, .. } = &mut content {
        *updated = sent + i64::from(last.time_offset.unwrap_or(0));
    }
    content
}

/// How long a sender's live location may go without a position before a
/// position that names no message starts a new share instead of moving it.
pub(super) const LIVE_LOCATION_GAP: i64 = 15 * 60;

/// Unix seconds of a stored live location's latest position.
pub(super) fn live_location_time(message: &Message) -> i64 {
    match message.content {
        Content::LiveLocation { updated, .. } if updated > 0 => updated,
        _ => message.timestamp,
    }
}

/// Whether `incoming` moves the stored live location `share` forward. An
/// ended share takes no more positions. Sequence numbers order positions
/// when both carry one, and arrival time orders the rest.
pub(super) fn live_location_newer(share: &Message, incoming: &Content) -> bool {
    let (
        Content::LiveLocation {
            sequence: old,
            ended,
            ..
        },
        Content::LiveLocation {
            sequence: new,
            updated,
            ..
        },
    ) = (&share.content, incoming)
    else {
        return false;
    };
    if *ended {
        false
    } else if *old > 0 && *new > 0 {
        new > old
    } else {
        *updated > live_location_time(share)
    }
}

/// Lottie and sound stickers wrap their `StickerMessage` inside a
/// `FutureProofMessage` (`lottieStickerMessage` / `audioStickerMessage`).
/// Use the same extraction for both classification and downloads.
pub(super) fn sticker_of(base: &wa::Message) -> Option<&wa::message::StickerMessage> {
    base.sticker_message
        .as_option()
        .or_else(|| {
            base.lottie_sticker_message
                .as_option()?
                .message
                .as_option()?
                .sticker_message
                .as_option()
        })
        .or_else(|| {
            base.audio_sticker_message
                .as_option()?
                .message
                .as_option()?
                .sticker_message
                .as_option()
        })
}

/// Extracts the embedded `AudioMessage` carried by a WhatsApp sound sticker.
pub(super) fn sticker_audio_of(sticker: &wa::message::StickerMessage) -> Option<&wa::message::AudioMessage> {
    match sticker.audio.as_ref()? {
        wa::message::sticker_message::Audio::AudioMessage(audio) => Some(audio.as_ref()),
        _ => None,
    }
}

/// Converts a protocol message to visible content, or `None` for internal
/// traffic. Takes the whole message, wrappers included: view-once media
/// arrives wrapped, and WhatsApp keeps it for the phone, so a linked device
/// shows a placeholder instead of an attachment that cannot be fetched.
pub(super) fn classify(message: &wa::Message) -> Option<Content> {
    if is_hd_message(message) || motion_photo_child(message) {
        return None;
    }
    if message.associated_child_message.is_set() {
        return Some(Content::Unsupported {
            what: "message".to_owned(),
        });
    }
    let content = classify_base(message.get_base_message())?;
    // Interactive messages travel in the same wrapper, so only media turns
    // into a placeholder.
    if message.is_view_once()
        && let Some(kind) = crate::model::OnceMedia::of(&content)
    {
        return Some(Content::PhoneOnly {
            view_once: true,
            live_location: false,
            once: Some(kind),
        });
    }
    Some(content)
}

/// [`classify`] for a message with its wrappers already removed.
pub(super) fn classify_base(base: &wa::Message) -> Option<Content> {
    if let Some(inner) = bot_replies::invoked(base) {
        return classify_base(inner);
    }
    if let Some(text) = base.text_content() {
        let preview = base.extended_text_message.as_option().and_then(|extended| {
            let title = non_empty(&extended.title);
            let description = non_empty(&extended.description);
            let has_picture = extended
                .jpeg_thumbnail
                .as_ref()
                .is_some_and(|bytes| !bytes.is_empty());
            if title.is_none() && description.is_none() && !has_picture {
                return None;
            }
            let url = non_empty(&extended.matched_text)
                .and_then(|url| crate::safety::preview_url(&url))
                .or_else(|| {
                    crate::safety::first_link(text).and_then(|url| crate::safety::preview_url(&url))
                })?;
            Some(LinkPreview {
                url,
                title,
                description,
            })
        });
        return Some(Content::Text {
            text: text.to_owned(),
            preview,
        });
    }
    if hd_copy(base) {
        return None;
    }
    if let Some(image) = base.image_message.as_option() {
        let parent = image
            .context_info
            .as_option()
            .and_then(|context| context.paired_media_type)
            == Some(wa::context_info::PairedMediaType::MOTION_PHOTO_PARENT);
        return Some(Content::Image {
            motion: parent.then(Default::default),
            caption: non_empty(&image.caption),
            media: album_media(
                base,
                media(
                    image.mimetype.as_ref(),
                    image.file_length,
                    image.width,
                    image.height,
                ),
            ),
        });
    }
    if let Some(video) = base
        .video_message
        .as_option()
        .or(base.ptv_message.as_option())
    {
        return Some(Content::Video {
            caption: non_empty(&video.caption),
            media: album_media(
                base,
                media(
                    video.mimetype.as_ref(),
                    video.file_length,
                    video.width,
                    video.height,
                ),
            ),
            seconds: video.seconds,
            gif: video.gif_playback.unwrap_or(false),
            note: base.video_message.as_option().is_none(),
        });
    }
    if let Some(audio) = base.audio_message.as_option() {
        return Some(Content::Audio {
            media: media(audio.mimetype.as_ref(), audio.file_length, None, None),
            seconds: audio.seconds,
            voice_note: audio.ptt.unwrap_or(false),
            waveform: audio.waveform.clone().unwrap_or_default(),
        });
    }
    if let Some(document) = base.document_message.as_option() {
        let file_name = non_empty(&document.file_name)
            .or_else(|| non_empty(&document.title))
            .unwrap_or_else(|| "Document".to_owned());
        return Some(Content::Document {
            media: media(document.mimetype.as_ref(), document.file_length, None, None),
            file_name,
            caption: non_empty(&document.caption),
            pages: document.page_count,
        });
    }
    if let Some(sticker) = sticker_of(base) {
        let lottie = base.lottie_sticker_message.is_set()
            || sticker.is_lottie.unwrap_or(false)
            || sticker.mimetype.as_deref() == Some("application/was");
        let mut attachment = media(
            sticker.mimetype.as_ref(),
            sticker.file_length,
            sticker.width,
            sticker.height,
        );
        if lottie {
            attachment.mime = "application/was".to_owned();
        }
        let audio = sticker_audio_of(sticker).map(|audio| crate::model::StickerAudio {
            mime: audio
                .mimetype
                .clone()
                .unwrap_or_else(|| "audio/ogg; codecs=opus".to_owned()),
            seconds: audio.seconds,
            path: None,
            state: crate::model::MediaState::Idle,
        });
        return Some(Content::Sticker {
            media: attachment,
            animated: lottie || sticker.is_animated.unwrap_or(false),
            audio,
        });
    }
    if let Some(location) = base.location_message.as_option() {
        if location.is_live == Some(true) {
            return live_location_of(base).map(|(content, _)| content);
        }
        return Some(Content::Location {
            latitude: location.degrees_latitude.unwrap_or(0.0),
            longitude: location.degrees_longitude.unwrap_or(0.0),
            name: non_empty(&location.name),
            address: non_empty(&location.address),
        });
    }
    if base.live_location_message.is_set() {
        return live_location_of(base).map(|(content, _)| content);
    }
    if let Some(contact) = base.contact_message.as_option() {
        return Some(Content::Contact {
            display_name: non_empty(&contact.display_name).unwrap_or_else(|| "Contact".to_owned()),
            vcard: contact.vcard.clone().unwrap_or_default(),
        });
    }
    if let Some(contacts) = base.contacts_array_message.as_option() {
        let count = contacts.contacts.len();
        return Some(Content::Contact {
            display_name: non_empty(&contacts.display_name)
                .unwrap_or_else(|| format!("{count} contacts")),
            vcard: contacts
                .contacts
                .iter()
                .filter_map(|contact| contact.vcard.clone())
                .collect::<Vec<_>>()
                .join("\n"),
        });
    }
    if let Some(poll) = base
        .poll_creation_message
        .as_option()
        .or(base.poll_creation_message_v2.as_option())
        .or(base.poll_creation_message_v3.as_option())
    {
        return Some(Content::Poll {
            question: non_empty(&poll.name).unwrap_or_else(|| "Poll".to_owned()),
            state: crate::model::PollState {
                selectable: poll.selectable_options_count.unwrap_or(0) as usize,
                ..Default::default()
            },
            options: poll
                .options
                .iter()
                .map(|option| option.option_name.clone().unwrap_or_default())
                .collect(),
        });
    }
    if base.placeholder_message.is_set() {
        // The phone masks some messages from linked devices, live locations
        // among them, and sends this stand-in so the chat still shows them.
        return Some(Content::PhoneOnly {
            view_once: false,
            live_location: false,
            once: None,
        });
    }
    if let Some(reply) = base.rich_response_message.as_option() {
        return Some(bot_replies::content(reply));
    }
    if let Some(edited) = base.edited_message.as_option().and_then(|w| w.message.as_option()) {
        return classify(edited);
    }
    let unsupported = |what: &str| {
        Some(Content::Unsupported {
            what: what.to_owned(),
        })
    };
    if base.album_message.is_set()
        || motion_photo_child(base)
        || group_status_mention(base)
    {
        return None;
    }
    if base.group_invite_message.is_set() {
        return unsupported("group invite");
    }
    if base.event_message.is_set() {
        return unsupported("event");
    }
    if let Some(pack) = base.sticker_pack_message.as_option() {
        return Some(stickers::sticker_pack_content(pack));
    }
    if let Some(content) = interactive::classify(base) {
        return Some(content);
    }
    if base.product_message.is_set() || base.order_message.is_set() {
        return unsupported("product");
    }
    if base.send_payment_message.is_set()
        || base.request_payment_message.is_set()
        || base.payment_invite_message.is_set()
        || base.invoice_message.is_set()
    {
        return unsupported("payment");
    }
    if let Some(log) = base.call_log_messsage.as_option() {
        return Some(calls::call_log_content(log));
    }
    if base.scheduled_call_creation_message.is_set() {
        return unsupported("call");
    }
    if base.poll_update_message.is_set()
        || base.enc_reaction_message.is_set()
        || base.enc_comment_message.is_set()
        || base.enc_event_response_message.is_set()
        || base.keep_in_chat_message.is_set()
        || base.pin_in_chat_message.is_set()
        || base.sender_key_distribution_message.is_set()
        || base
            .fast_ratchet_key_sender_key_distribution_message
            .is_set()
        || base.sticker_sync_rmr_message.is_set()
        || base.device_sent_message.is_set()
        || base.secret_encrypted_message.is_set()
        || base.message_history_bundle.is_set()
        || base.message_history_notice.is_set()
        || base.bot_invoke_message.is_set()
        || base.group_root_key_share.is_set()
        || base.root_secret_distribute_message.is_set()
        || base.poll_add_option_message.is_set()
        || base.bot_task_message.is_set()
        || base.status_notification_message.is_set()
    {
        return None;
    }
    // Most messages carry `message_context_info` (secrets, bot metadata), so
    // it marks nothing on its own: content beside it that is not recognised
    // above is shown as unsupported rather than dropped.
    let without_metadata = {
        let mut proto = base.clone();
        proto.message_context_info = MessageField::none();
        proto
    };
    if without_metadata == wa::Message::default() {
        return None;
    }
    unsupported("message")
}

/// Whether `base` carries the video half of a motion photo. The photo is a
/// message of its own, so the clip beside it is not a second message.
pub(super) fn motion_photo_child(base: &wa::Message) -> bool {
    use wa::context_info::PairedMediaType;
    use wa::message_association::AssociationType;
    let Some(child) = base
        .associated_child_message
        .as_option()
        .and_then(|wrapper| wrapper.message.as_option())
    else {
        return false;
    };
    let associated = |message: &wa::Message| {
        message
            .message_context_info
            .as_option()
            .and_then(|context| context.message_association.as_option())
            .and_then(|association| association.association_type)
            == Some(AssociationType::MOTION_PHOTO)
    };
    associated(base)
        || associated(child)
        || child
            .video_message
            .as_option()
            .and_then(|video| video.context_info.as_option())
            .and_then(|context| context.paired_media_type)
            == Some(PairedMediaType::MOTION_PHOTO_CHILD)
}

/// Whether `base` is the notice that someone mentioned this group in their
/// status. The phone and WhatsApp for Mac show no message for it in the
/// group, and its status is not something a linked device can open (#595).
pub(super) fn group_status_mention(base: &wa::Message) -> bool {
    base.group_status_mention_message.is_set()
}

/// Whether `message` (at any wrapper layer before `get_base_message` peels
/// `associated_child_message`) carries a dual-upload HD/HEVC copy.
pub(super) fn is_hd_message(message: &wa::Message) -> bool {
    let mut current = message;
    for _ in 0..8 {
        if hd_copy(current) {
            return true;
        }
        let next = current
            .device_sent_message
            .as_option()
            .and_then(|w| w.message.as_option())
            .or_else(|| {
                current
                    .ephemeral_message
                    .as_option()
                    .and_then(|w| w.message.as_option())
            })
            .or_else(|| {
                current
                    .view_once_message
                    .as_option()
                    .and_then(|w| w.message.as_option())
            })
            .or_else(|| {
                current
                    .view_once_message_v2
                    .as_option()
                    .and_then(|w| w.message.as_option())
            })
            .or_else(|| {
                current
                    .view_once_message_v2_extension
                    .as_option()
                    .and_then(|w| w.message.as_option())
            })
            .or_else(|| {
                current
                    .document_with_caption_message
                    .as_option()
                    .and_then(|w| w.message.as_option())
            })
            .or_else(|| {
                current
                    .edited_message
                    .as_option()
                    .and_then(|w| w.message.as_option())
            })
            .or_else(|| {
                current
                    .associated_child_message
                    .as_option()
                    .and_then(|w| w.message.as_option())
            });
        match next {
            Some(inner) => current = inner,
            None => break,
        }
    }
    false
}

/// Whether `base` carries the HD copy of a photo or video that was also sent
/// in standard quality. The standard copy is the message, so the HD copy
/// beside it is not a second one.
pub(super) fn hd_copy(base: &wa::Message) -> bool {
    use wa::context_info::PairedMediaType;
    use wa::message_association::AssociationType;
    let dual_upload = |message: &wa::Message| {
        matches!(
            message
                .message_context_info
                .as_option()
                .and_then(|context| context.message_association.as_option())
                .and_then(|association| association.association_type),
            Some(
                AssociationType::HD_IMAGE_DUAL_UPLOAD
                    | AssociationType::HD_VIDEO_DUAL_UPLOAD
                    | AssociationType::HEVC_VIDEO_DUAL_UPLOAD
            )
        )
    };
    let paired_hd_child = |message: &wa::Message| {
        let paired = message
            .image_message
            .as_option()
            .and_then(|image| image.context_info.as_option())
            .or_else(|| {
                message
                    .video_message
                    .as_option()
                    .and_then(|video| video.context_info.as_option())
            })
            .or_else(|| {
                message
                    .ptv_message
                    .as_option()
                    .and_then(|video| video.context_info.as_option())
            })
            .and_then(|context| context.paired_media_type);
        matches!(
            paired,
            Some(
                PairedMediaType::HD_IMAGE_CHILD
                    | PairedMediaType::HD_VIDEO_CHILD
                    | PairedMediaType::HEVC_VIDEO_CHILD
            )
        )
    };
    let child = base
        .associated_child_message
        .as_option()
        .and_then(|wrapper| wrapper.message.as_option());
    dual_upload(base)
        || paired_hd_child(base)
        || child.is_some_and(|child| dual_upload(child) || paired_hd_child(child))
}

/// The id of the photo a motion photo's clip belongs to, and the clip as a
/// bare video message: what a later download needs and nothing else.
pub(super) fn motion_clip(base: &wa::Message) -> Option<(String, Vec<u8>)> {
    if !motion_photo_child(base) {
        return None;
    }
    let child = base
        .associated_child_message
        .as_option()?
        .message
        .as_option()?;
    let video = child.video_message.as_option()?;
    let parent = [base, child].into_iter().find_map(|message| {
        message
            .message_context_info
            .as_option()?
            .message_association
            .as_option()?
            .parent_message_key
            .as_option()?
            .id
            .clone()
            .filter(|id| !id.is_empty())
    })?;
    let clip = {
        let mut proto = wa::Message::default();
        proto.video_message = MessageField::some(video.clone());
        proto
    };
    Some((parent, clip.encode_to_vec()))
}

/// Builds synthetic album attachments with explicit protocol parent ids.
pub(super) fn album_media(base: &wa::Message, mut media: Media) -> Media {
    media.album = base
        .message_context_info
        .as_option()
        .and_then(|context| context.message_association.as_option())
        .filter(|association| {
            association.association_type
                == Some(wa::message_association::AssociationType::MEDIA_ALBUM)
        })
        .and_then(|association| association.parent_message_key.as_option())
        .and_then(|key| key.id.clone());
    media
}

/// Uploaded attachment protobuf and archive content.
pub(super) struct Prepared {
    pub(super) message: wa::Message,
    pub(super) content: Content,
    pub(super) thumbnail: Option<Vec<u8>>,
    pub(super) bytes: Vec<u8>,
    pub(super) mime: String,
    pub(super) file_name: Option<String>,
}

pub(super) fn encode_jpeg(image: &image::DynamicImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality);
    encoder
        .encode_image(&image.to_rgb8())
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

/// Downloads a picture through the proxy settings into the avatar cache.
/// The picture already on disk, however old. An empty file stands for a
/// person known to have none.
pub(super) fn last_avatar(path: &Path) -> Option<PathBuf> {
    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.len() > 0)
        .then(|| path.to_path_buf())
}

pub(super) async fn download_avatar(url: String, path: PathBuf) -> Result<PathBuf, String> {
    let bytes = tokio::task::spawn_blocking(move || {
        crate::proxy::agent()
            .get(&url)
            .call()
            .and_then(|mut response| response.body_mut().read_to_vec())
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())??;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| error.to_string())?;
    }
    tokio::fs::write(&path, &bytes)
        .await
        .map_err(|error| error.to_string())?;
    Ok(path)
}

/// Crops a picture file to a centred square and encodes it at the size
/// WhatsApp uses for profile and group pictures.
pub(super) fn profile_picture_jpeg(path: &std::path::Path) -> Result<Vec<u8>, String> {
    square_picture_jpeg(&image::open(path).map_err(|error| error.to_string())?)
}

/// Crops a picture to a centred square, scales it down to 640 pixels (a
/// smaller one keeps its size), and encodes it as JPEG.
pub(super) fn square_picture_jpeg(image: &image::DynamicImage) -> Result<Vec<u8>, String> {
    let side = image.width().min(image.height());
    let square = image.crop_imm(
        (image.width() - side) / 2,
        (image.height() - side) / 2,
        side,
        side,
    );
    let size = side.min(PROFILE_PICTURE_SIDE);
    let resized = square.resize_exact(size, size, image::imageops::FilterType::Lanczos3);
    encode_jpeg(&resized, 85)
}

/// What a refused change to a group's info says.
pub(super) const GROUP_EDIT_REFUSED: &str = "Only admins can change this group's name and photo.";

/// Whether WhatsApp refused a group change because we may not make it,
/// rather than failing to carry it out.
pub(super) fn group_edit_refused(error: &str) -> bool {
    ["forbidden", "not-authorized", "code=401", "code=403"]
        .iter()
        .any(|word| error.contains(word))
}

/// Builds the pre-download attachment thumbnail.
pub(super) fn thumbnail_jpeg(image: &image::DynamicImage) -> Option<Vec<u8>> {
    let small = image.thumbnail(THUMBNAIL_SIDE, THUMBNAIL_SIDE);
    encode_jpeg(&small, 60).ok()
}

/// A file being sent, shown in its chat's transcript from before it is
/// prepared until this (or its moved `UploadEnd`) drops.
pub(super) struct Uploading {
    pub(super) progress: Arc<std::sync::Mutex<Progress>>,
    /// Shared with the UI: a cancel stops the upload at its next
    /// read, and `Worker::outbound` settles it against the send.
    pub(super) gate: UploadGate,
    pub(super) end: Option<crate::backend::UploadEnd>,
}

impl Uploading {
    pub(super) fn new(
        events: std::sync::mpsc::Sender<Event>,
        waker: Waker,
        gate: UploadGate,
        chat: ChatId,
        name: String,
        meta: Option<crate::model::UploadMeta>,
    ) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let end = crate::backend::UploadEnd {
            id,
            events: events.clone(),
            waker: waker.clone(),
        };
        let shown = gate.clone();
        let meta_events = events.clone();
        let meta_waker = waker.clone();
        let meta_chat = chat.clone();
        let meta_name = name.clone();
        let meta_gate = gate.clone();
        let progress = Progress::new(events, waker, move |percent, seconds_left| {
            Event::UploadProgress {
                id,
                gate: shown.clone(),
                chat: chat.clone(),
                name: name.clone(),
                percent,
                seconds_left,
                meta: None,
            }
        });
        let _ = meta_events.send(Event::UploadProgress {
            id,
            gate: meta_gate,
            chat: meta_chat,
            name: meta_name,
            percent: 0,
            seconds_left: None,
            meta: meta.map(Box::new),
        });
        meta_waker.wake();
        Self {
            progress: Arc::new(std::sync::Mutex::new(progress)),
            gate,
            end: Some(end),
        }
    }

    pub(super) fn take_end(&mut self) -> Option<crate::backend::UploadEnd> {
        self.end.take()
    }

    pub(super) fn cancelled(&self) -> bool {
        self.gate.is_cancelled()
    }
}

impl Drop for Uploading {
    fn drop(&mut self) {
        drop(self.end.take());
    }
}

/// Encrypted media for `upload_stream` whose reads report how much has gone
/// out.
pub(super) struct Counted {
    pub(super) data: Arc<Vec<u8>>,
    pub(super) progress: Arc<std::sync::Mutex<Progress>>,
    pub(super) gate: UploadGate,
}

impl whatsapp_rust::wacore::upload::UploadSource for Counted {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }

    fn reader_from(&self, offset: u64) -> io::Result<Box<dyn io::Read + Send>> {
        Ok(Box::new(CountedReader {
            data: Arc::clone(&self.data),
            position: usize::try_from(offset)
                .map_or(self.data.len(), |offset| offset.min(self.data.len())),
            progress: Arc::clone(&self.progress),
            gate: self.gate.clone(),
        }))
    }
}

pub(super) struct CountedReader {
    data: Arc<Vec<u8>>,
    position: usize,
    progress: Arc<std::sync::Mutex<Progress>>,
    gate: UploadGate,
}

impl io::Read for CountedReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.gate.is_cancelled() {
            return Err(io::Error::other(UPLOAD_CANCELLED));
        }
        let rest = &self.data[self.position..];
        let count = rest.len().min(buffer.len());
        buffer[..count].copy_from_slice(&rest[..count]);
        self.position += count;
        self.progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .report(self.position as u64, self.data.len() as u64);
        Ok(count)
    }
}

/// Why a cancelled upload stopped; it never reaches the reader.
pub(super) const UPLOAD_CANCELLED: &str = "Upload cancelled";

/// Uploads like `Client::upload`, telling `uploading` how much has gone out.
pub(super) async fn upload_media(
    client: &Client,
    bytes: Vec<u8>,
    media_type: MediaType,
    uploading: Option<&Uploading>,
) -> Result<whatsapp_rust::upload::UploadResponse, String> {
    let Some(uploading) = uploading else {
        return client
            .upload(bytes, media_type, UploadOptions::default())
            .await
            .map_err(|error| error.to_string());
    };
    if uploading.cancelled() {
        return Err(UPLOAD_CANCELLED.to_owned());
    }
    let file_length = bytes.len() as u64;
    let encrypted = tokio::task::spawn_blocking(move || {
        whatsapp_rust::wacore::upload::encrypt_media_with_key_and_sidecar(
            &bytes, media_type, None, None,
        )
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())?;
    let info = whatsapp_rust::wacore::upload::EncryptedMediaInfo {
        media_key: encrypted.media_key,
        file_sha256: encrypted.file_sha256,
        file_enc_sha256: encrypted.file_enc_sha256,
        file_length,
        streaming_sidecar: encrypted.streaming_sidecar,
    };
    let source = Counted {
        data: Arc::new(encrypted.data_to_upload),
        progress: Arc::clone(&uploading.progress),
        gate: uploading.gate.clone(),
    };
    client
        .upload_stream(source, info, media_type)
        .await
        .map_err(|error| error.to_string())
}

/// Uploads a recording and builds a push-to-talk message with waveform.
pub(super) async fn prepare_voice(
    client: &Client,
    bytes: Vec<u8>,
    seconds: u32,
    waveform: Vec<u8>,
    context: Option<Box<wa::ContextInfo>>,
) -> Result<Prepared, String> {
    let mime = "audio/ogg; codecs=opus".to_owned();
    let size = bytes.len() as u64;
    let upload = client
        .upload(bytes.clone(), MediaType::Audio, UploadOptions::default())
        .await
        .map_err(|error| error.to_string())?;
    let message = audio_message(upload, {
        let mut options = AudioOptions::default()
            .with_mimetype(mime.clone())
            .with_duration_seconds(seconds)
            .with_ptt(true)
            .with_waveform(waveform.clone());
        options.context_info = context;
        options
    });
    Ok(Prepared {
        message,
        content: Content::Audio {
            media: media(Some(&mime), Some(size), None, None),
            seconds: Some(seconds),
            voice_note: true,
            waveform,
        },
        thumbnail: None,
        bytes,
        mime,
        file_name: None,
    })
}

/// The mimetype an attached audio file is sent under as an audio message,
/// or `None` when phones cannot play it inline (WAV, FLAC, AIFF, WMA and the
/// like), so it goes as a document and arrives as the original file (#162).
/// WhatsApp's audio messages are MP3, AAC, M4A, AMR and OGG.
pub(super) fn whatsapp_audio_mime(mime: &str) -> Option<&'static str> {
    match mime {
        "audio/mpeg" | "audio/mp3" => Some("audio/mpeg"),
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => Some("audio/mp4"),
        "audio/aac" => Some("audio/aac"),
        "audio/amr" => Some("audio/amr"),
        "audio/ogg" => Some("audio/ogg"),
        _ => None,
    }
}

/// Whether an attached video goes as a video message. Phones play only MP4
/// inline, and WhatsApp drops a video message in another container (a
/// QuickTime `.mov`, WebM, MKV, AVI) without telling either side, so the
/// recipient gets nothing (#553). Those go as documents and arrive as the
/// original file; WhatsappBro does not transcode.
pub(super) fn whatsapp_video_mime(mime: &str) -> bool {
    mime == "video/mp4"
}

/// Uploads a file and builds its message. Images are encoded as JPEG.
pub(super) async fn prepare_media(
    client: &Client,
    bytes: Vec<u8>,
    mime: &str,
    file_name: Option<&str>,
    gif: bool,
    uploading: Option<&Uploading>,
) -> Result<Prepared, String> {
    let is_picture = matches!(
        mime,
        "image/jpeg" | "image/png" | "image/webp" | "image/bmp" | "image/tiff"
    );
    if is_picture {
        let decoded = tokio::task::spawn_blocking({
            let bytes = bytes.clone();
            move || image::load_from_memory(&bytes).map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())??;
        let (width, height) = (decoded.width(), decoded.height());
        let jpeg = if mime == "image/jpeg" {
            bytes
        } else {
            encode_jpeg(&decoded, 88)?
        };
        let thumbnail = thumbnail_jpeg(&decoded);
        let upload = upload_media(client, jpeg.clone(), MediaType::Image, uploading).await?;
        let mut message = image_message(upload, {
            let mut options = ImageOptions::default().with_mimetype("image/jpeg");
            options.jpeg_thumbnail = thumbnail.clone();
            options
        });
        if let Some(image) = message.image_message.as_option_mut() {
            image.width = Some(width);
            image.height = Some(height);
        }
        return Ok(Prepared {
            message,
            content: Content::Image {
                motion: None,
                caption: None,
                media: media(
                    Some(&"image/jpeg".to_owned()),
                    Some(jpeg.len() as u64),
                    Some(width),
                    Some(height),
                ),
            },
            thumbnail,
            bytes: jpeg,
            mime: "image/jpeg".to_owned(),
            file_name: None,
        });
    }
    let size = bytes.len() as u64;
    let mime_owned = mime.to_owned();
    if whatsapp_video_mime(mime) {
        // The picture, size, and length phones show before downloading it.
        // Reading a second of frames takes a moment, so off the runtime.
        let poster = {
            let bytes = bytes.clone();
            tokio::task::spawn_blocking(move || crate::animation::poster(&bytes))
                .await
                .ok()
                .flatten()
        };
        let thumbnail = poster
            .as_ref()
            .and_then(|poster| poster.picture.clone())
            .and_then(|picture| thumbnail_jpeg(&image::DynamicImage::ImageRgb8(picture)));
        let size_in_pixels = poster.as_ref().map(|poster| (poster.width, poster.height));
        let seconds = poster.as_ref().map(|poster| poster.seconds);
        let upload = upload_media(client, bytes.clone(), MediaType::Video, uploading).await?;
        let mut message = video_message(upload, {
            let mut options = VideoOptions::default()
                .with_mimetype(mime_owned.clone())
                .with_gif_playback(gif);
            options.jpeg_thumbnail = thumbnail.clone();
            options.duration_seconds = seconds;
            options
        });
        if let (Some(video), Some((width, height))) =
            (message.video_message.as_option_mut(), size_in_pixels)
        {
            video.width = Some(width);
            video.height = Some(height);
        }
        return Ok(Prepared {
            message,
            content: Content::Video {
                caption: None,
                media: media(
                    Some(&mime_owned),
                    Some(size),
                    size_in_pixels.map(|(width, _)| width),
                    size_in_pixels.map(|(_, height)| height),
                ),
                seconds,
                gif,
                note: false,
            },
            thumbnail,
            bytes,
            mime: mime_owned,
            file_name: file_name.map(str::to_owned),
        });
    }
    if let Some(audio_mime) = whatsapp_audio_mime(mime) {
        let mime_owned = audio_mime.to_owned();
        let upload = upload_media(client, bytes.clone(), MediaType::Audio, uploading).await?;
        let message = audio_message(
            upload,
            AudioOptions::default()
                .with_mimetype(mime_owned.clone())
                .with_ptt(false),
        );
        return Ok(Prepared {
            message,
            content: Content::Audio {
                media: media(Some(&mime_owned), Some(size), None, None),
                seconds: None,
                voice_note: false,
                waveform: Vec::new(),
            },
            thumbnail: None,
            bytes,
            mime: mime_owned,
            file_name: file_name.map(str::to_owned),
        });
    }
    prepare_document(client, bytes, mime, file_name, uploading).await
}

/// Uploads a file as a document: its own bytes, name and type, whatever it
/// holds, so a picture keeps its quality, transparency and metadata.
pub(super) async fn prepare_document(
    client: &Client,
    bytes: Vec<u8>,
    mime: &str,
    file_name: Option<&str>,
    uploading: Option<&Uploading>,
) -> Result<Prepared, String> {
    let size = bytes.len() as u64;
    let mime_owned = mime.to_owned();
    let upload = upload_media(client, bytes.clone(), MediaType::Document, uploading).await?;
    let name = file_name.unwrap_or("file").to_owned();
    let message = document_message(
        upload,
        DocumentOptions::default()
            .with_mimetype(mime_owned.clone())
            .with_file_name(name.clone())
            .with_title(name.clone()),
    );
    Ok(Prepared {
        message,
        content: Content::Document {
            media: media(Some(&mime_owned), Some(size), None, None),
            file_name: name.clone(),
            caption: None,
            pages: None,
        },
        thumbnail: None,
        bytes,
        mime: mime_owned,
        file_name: Some(name),
    })
}

/// Uploads a WebP sticker (and optional embedded sound track) and builds its message.
pub(super) async fn prepare_sticker(
    client: &Client,
    bytes: Vec<u8>,
    sound: Option<(Vec<u8>, String, Option<u32>, PathBuf)>,
) -> Result<Prepared, String> {
    let (animated, width, height) = tokio::task::spawn_blocking({
        let bytes = bytes.clone();
        move || {
            let decoder = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&bytes))
                .map_err(|error| error.to_string())?;
            let animated = decoder.has_animation();
            let (width, height) = image::ImageDecoder::dimensions(&decoder);
            Ok::<_, String>((animated, width, height))
        }
    })
    .await
    .map_err(|error| error.to_string())??;
    let upload = client
        .upload(bytes.clone(), MediaType::Sticker, UploadOptions::default())
        .await
        .map_err(|error| error.to_string())?;
    let mut sticker_proto = wa::message::StickerMessage::default();
    sticker_proto.url = Some(upload.url);
    sticker_proto.direct_path = Some(upload.direct_path);
    sticker_proto.media_key = Some(upload.media_key.to_vec());
    sticker_proto.file_enc_sha256 = Some(upload.file_enc_sha256.to_vec());
    sticker_proto.file_sha256 = Some(upload.file_sha256.to_vec());
    sticker_proto.file_length = Some(upload.file_length);
    sticker_proto.mimetype = Some("image/webp".to_owned());
    sticker_proto.media_key_timestamp = Some(upload.media_key_timestamp);
    sticker_proto.is_animated = Some(animated);
    sticker_proto.width = Some(width);
    sticker_proto.height = Some(height);

    let mut content_audio = None;
    if let Some((audio_bytes, audio_mime, audio_seconds, sound_path)) = sound {
        let audio_upload = client
            .upload(audio_bytes, MediaType::Audio, UploadOptions::default())
            .await
            .map_err(|error| error.to_string())?;
        let mut audio_proto = wa::message::AudioMessage::default();
        audio_proto.url = Some(audio_upload.url);
        audio_proto.direct_path = Some(audio_upload.direct_path);
        audio_proto.media_key = Some(audio_upload.media_key.to_vec());
        audio_proto.file_enc_sha256 = Some(audio_upload.file_enc_sha256.to_vec());
        audio_proto.file_sha256 = Some(audio_upload.file_sha256.to_vec());
        audio_proto.file_length = Some(audio_upload.file_length);
        audio_proto.mimetype = Some(audio_mime.clone());
        audio_proto.media_key_timestamp = Some(audio_upload.media_key_timestamp);
        sticker_proto.emojis = Some("🔊".to_owned());
        sticker_proto.audio = Some(wa::message::sticker_message::Audio::AudioMessage(Box::new(
            audio_proto,
        )));
        content_audio = Some(crate::model::StickerAudio {
            mime: audio_mime,
            seconds: audio_seconds,
            path: Some(sound_path),
            state: crate::model::MediaState::Idle,
        });
    }

    let mut message = wa::Message::default();
    message.sticker_message = MessageField::some(sticker_proto);
    Ok(Prepared {
        message,
        content: Content::Sticker {
            media: media(
                Some(&"image/webp".to_owned()),
                Some(bytes.len() as u64),
                Some(width),
                Some(height),
            ),
            animated,
            audio: content_audio,
        },
        thumbnail: None,
        bytes,
        mime: "image/webp".to_owned(),
        file_name: None,
    })
}

pub(super) fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A search result with its still and animated renditions.
type GifResult = (Gif, Option<String>, Option<(String, &'static str)>);

/// Searches GIPHY and downloads result stills. Animated previews are fetched
/// when their tiles first show. Empty queries list trending GIFs.
pub(super) fn search_gifs(query: &str, key: &str, dir: &Path, offset: usize) -> Result<GifPage, GifError> {
    let plain = |message: String| GifError {
        message,
        bad_key: false,
    };
    if key.is_empty() {
        return Err(GifError {
            message: "GIF search needs a GIPHY API key.".to_owned(),
            bad_key: true,
        });
    }
    let url = if query.trim().is_empty() {
        format!(
            "https://api.giphy.com/v1/gifs/trending?api_key={key}&limit=24&offset={offset}&rating=pg-13"
        )
    } else {
        format!(
            "https://api.giphy.com/v1/gifs/search?api_key={key}&q={}&limit=24&offset={offset}&rating=pg-13",
            percent_encode(query.trim())
        )
    };
    let body = match crate::proxy::agent()
        .get(&url)
        .config()
        .timeout_global(Some(GIF_TIMEOUT))
        .build()
        .call()
    {
        Ok(mut response) => response
            .body_mut()
            .read_to_string()
            .map_err(|error| plain(format!("GIPHY request failed: {error}")))?,
        // Treat 401 and 403 as API-key failures for the picker.
        Err(ureq::Error::StatusCode(code @ (401 | 403))) => {
            return Err(GifError {
                message: format!("GIPHY rejected the API key (error {code})."),
                bad_key: true,
            });
        }
        Err(error) => return Err(plain(format!("GIPHY request failed: {error}"))),
    };
    let json: serde_json::Value = serde_json::from_str(&body)
        .map_err(|error| plain(format!("Invalid GIPHY response: {error}")))?;
    if let Some(message) = json["meta"]["msg"].as_str()
        && let Some(status) = json["meta"]["status"]
            .as_u64()
            .filter(|status| *status >= 400)
    {
        return Err(GifError {
            message: format!("GIPHY: {message}"),
            bad_key: status == 401 || status == 403,
        });
    }
    let data = json["data"]
        .as_array()
        .ok_or_else(|| plain("GIPHY response contained no results".to_owned()))?;
    std::fs::create_dir_all(dir).map_err(|error| plain(error.to_string()))?;
    let mut gifs: Vec<GifResult> = data
        .iter()
        .filter_map(|item| {
            let id = item["id"].as_str()?.to_owned();
            let images = &item["images"];
            let pick = |names: &[&str], field: &str| {
                names
                    .iter()
                    .find_map(|name| images[*name][field].as_str().map(str::to_owned))
            };
            let mp4 = pick(&["fixed_width", "downsized_small", "original"], "mp4")?;
            let still = pick(
                &[
                    "fixed_width_small_still",
                    "fixed_width_still",
                    "original_still",
                ],
                "url",
            );
            // A small WebP preview decodes in-process; an MP4 is the fallback.
            let animated = gif_rendition(images);
            let animated_source = animated
                .as_ref()
                .map(|(url, extension)| (url.clone(), (*extension).to_owned()));
            let number = |name: &str| {
                images["fixed_width"][name]
                    .as_str()
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(200)
            };
            Some((
                Gif {
                    id,
                    still: None,
                    animated: None,
                    animated_source,
                    mp4,
                    width: number("width"),
                    height: number("height"),
                },
                still,
                animated,
            ))
        })
        .collect();
    std::thread::scope(|scope| {
        for (gif, still, animated) in &mut gifs {
            let still_path = still.as_ref().map(|_| gif_path(dir, &gif.id, "jpg"));
            let animated_path = animated
                .as_ref()
                .map(|(_, extension)| gif_path(dir, &gif.id, extension));
            if let Some(path) = &still_path
                && path.exists()
            {
                gif.still = Some(path.clone());
            }
            if let Some(path) = &animated_path
                && path.exists()
            {
                gif.animated = Some(path.clone());
            }
            if still.is_none() || gif.still.is_some() {
                continue;
            }
            let still = still.take();
            let still_slot = &mut gif.still;
            scope.spawn(move || {
                if let Some(url) = still
                    && let Some(path) = still_path
                {
                    *still_slot = fetch_gif(&url, &path);
                }
            });
        }
    });
    Ok(GifPage {
        gifs: gifs.into_iter().map(|(gif, _, _)| gif).collect(),
        next_offset: gif_next_offset(
            query,
            offset,
            data.len(),
            json["pagination"]["total_count"].as_u64(),
        ),
    })
}

/// Where one GIF result's rendition lives in the search cache.
pub(super) fn gif_path(dir: &Path, id: &str, extension: &str) -> PathBuf {
    dir.join(format!("{}.{}", sanitize(id), safe_extension(extension)))
}

/// The animated rendition for a result tile: a small WebP, else an MP4.
pub(super) fn gif_rendition(images: &serde_json::Value) -> Option<(String, &'static str)> {
    let pick = |names: &[&str], field: &str| {
        names
            .iter()
            .find_map(|name| images[*name][field].as_str().map(str::to_owned))
    };
    pick(&["fixed_width_small", "fixed_width"], "webp")
        .map(|url| (url, "webp"))
        .or_else(|| pick(&["fixed_width_small", "fixed_width"], "mp4").map(|url| (url, "mp4")))
}

/// Downloads one GIF thumbnail, returning its path once written.
pub(super) fn fetch_gif(url: &str, path: &Path) -> Option<PathBuf> {
    let bytes = crate::proxy::agent()
        .get(url)
        .config()
        .timeout_global(Some(GIF_TIMEOUT))
        .build()
        .call()
        .and_then(|mut response| response.body_mut().read_to_vec())
        .ok()?;
    store_gif(path, &bytes)
}

/// Stores a downloaded GIF thumbnail only after all of its bytes are on disk.
pub(super) fn store_gif(path: &Path, bytes: &[u8]) -> Option<PathBuf> {
    let temporary = temporary_attachment_path(path);
    let _staged = Staged(temporary.clone());
    std::fs::write(&temporary, bytes).ok()?;
    // Windows does not replace an existing destination during rename. A file
    // already at the cache path came from another completed fetch.
    if std::fs::rename(&temporary, path).is_err() && !path.is_file() {
        return None;
    }
    Some(path.to_path_buf())
}

/// Copies a sent attachment to media storage and builds its archive row.
/// Attaches a reply's quote to a prepared attachment, then builds its
/// outgoing row like [`file_outbound`]. An attachment that cannot carry the
/// quote is not sent at all.
#[allow(clippy::too_many_arguments)]
pub(super) async fn quoted_outbound(
    client: &Client,
    chat: &str,
    me: &str,
    dir: &Path,
    mut prepared: Prepared,
    caption: Option<String>,
    mentions: Vec<String>,
    quote: Option<(wa::ContextInfo, Quoted)>,
) -> Result<(Message, Vec<u8>), String> {
    let shown = attach_quote(&mut prepared.message, quote)?;
    let (mut row, raw) = file_outbound(client, chat, me, dir, prepared, caption, mentions).await?;
    row.quoted = shown;
    Ok((row, raw))
}

/// What a reply quotes of a view-once message, whose body this device never
/// had: an empty view-once message of its kind, so that WhatsApp draws the
/// quote as it draws one made on the phone. Nothing says which kind a bare
/// placeholder was, so its quote is a photo's, the commonest.
pub(super) fn quoted_view_once(kind: Option<crate::model::OnceMedia>) -> wa::Message {
    use crate::model::OnceMedia;
    use whatsapp_rust::prelude::MessageField;
    let mut inner = wa::Message::default();
    match kind {
        Some(OnceMedia::Video) => {
            let mut video = wa::message::VideoMessage::default();
            video.view_once = Some(true);
            inner.video_message = MessageField::some(video);
        }
        Some(kind @ (OnceMedia::Voice | OnceMedia::Audio)) => {
            let mut audio = wa::message::AudioMessage::default();
            audio.view_once = Some(true);
            audio.ptt = Some(kind == OnceMedia::Voice);
            inner.audio_message = MessageField::some(audio);
        }
        Some(OnceMedia::Photo) | None => {
            let mut image = wa::message::ImageMessage::default();
            image.view_once = Some(true);
            inner.image_message = MessageField::some(image);
        }
    }
    let mut wrapper = wa::message::FutureProofMessage::default();
    wrapper.message = MessageField::some(inner);
    let mut message = wa::Message::default();
    message.view_once_message_v2 = MessageField::some(wrapper);
    message
}

/// Puts a reply's quote on an outgoing message, returning what the reply's
/// row shows. A message kind that cannot carry a quote is an error.
pub(super) fn attach_quote(
    message: &mut wa::Message,
    quote: Option<(wa::ContextInfo, Quoted)>,
) -> Result<Option<Quoted>, String> {
    let Some((context, shown)) = quote else {
        return Ok(None);
    };
    if !message.set_context_info(context) {
        return Err("Could not attach the reply context".to_owned());
    }
    Ok(Some(shown))
}

/// Mentions people in an attachment, keeping a reply context it carries.
///
/// [`crate::mentions::ALL_ID`] sets the everyone bit and is left out of
/// `mentioned_jid`.
pub(super) fn add_mentions(message: &mut wa::Message, mentions: &[String]) {
    let (jids, mention_all) = participant_mentions(mentions);
    if jids.is_empty() && !mention_all {
        return;
    }
    let mut context = context_of(message).cloned().unwrap_or_default();
    if !jids.is_empty() {
        context.mentioned_jid = jids;
    }
    if mention_all {
        context.non_jid_mentions = Some(crate::mentions::with_flag(context.non_jid_mentions));
    }
    message.set_context_info(context);
}

/// Marks a prepared photo for WhatsApp's view-once send path. The protocol
/// library recognizes this field when it builds the outgoing stanza metadata.
pub(super) fn mark_view_once_photo(prepared: &mut Prepared) -> Result<(), String> {
    if !matches!(&prepared.content, Content::Image { .. }) {
        return Err("View once is only available for photos".to_owned());
    }
    let Some(image) = prepared.message.image_message.as_option_mut() else {
        return Err("View once is only available for photos".to_owned());
    };
    image.view_once = Some(true);
    Ok(())
}

/// Keeps the outgoing photo's thumbnail on the wire, but out of its local archive.
/// Prepared attachments carry their photo directly in `image_message`.
pub(super) fn attachment_archive_raw(message: &wa::Message) -> Vec<u8> {
    if message.is_view_once() {
        let mut archived = message.clone();
        if let Some(image) = archived.image_message.as_option_mut() {
            image.jpeg_thumbnail = None;
        }
        archived.encode_to_vec()
    } else {
        message.encode_to_vec()
    }
}

pub(super) async fn file_outbound(
    client: &Client,
    chat: &str,
    me: &str,
    dir: &Path,
    mut prepared: Prepared,
    caption: Option<String>,
    mentions: Vec<String>,
) -> Result<(Message, Vec<u8>), String> {
    if let Some(caption) = caption.filter(|caption| !caption.trim().is_empty()) {
        match &mut prepared.content {
            Content::Image { caption: slot, .. }
            | Content::Video { caption: slot, .. }
            | Content::Document { caption: slot, .. } => *slot = Some(caption.clone()),
            _ => {}
        }
        if let Some(image) = prepared.message.image_message.as_option_mut() {
            image.caption = Some(caption.clone());
        }
        if let Some(video) = prepared.message.video_message.as_option_mut() {
            video.caption = Some(caption.clone());
        }
        if let Some(document) = prepared.message.document_message.as_option_mut() {
            document.caption = Some(caption);
        }
    }
    add_mentions(&mut prepared.message, &mentions);
    let id = client.generate_message_id().into_string();
    let mut content = prepared.content;
    let thumbnail = if prepared.message.is_view_once() {
        let once = crate::model::OnceMedia::of(&content)
            .filter(|kind| *kind == crate::model::OnceMedia::Photo)
            .ok_or_else(|| "View once is only available for photos".to_owned())?;
        content = Content::PhoneOnly {
            view_once: true,
            live_location: false,
            once: Some(once),
        };
        None
    } else {
        let path = media_path(
            dir,
            chat,
            &id,
            &prepared.mime,
            prepared.file_name.as_deref(),
        );
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|error| error.to_string())?;
        tokio::fs::write(&path, &prepared.bytes)
            .await
            .map_err(|error| error.to_string())?;
        if let Some(media) = content.media_mut() {
            media.path = Some(path);
        }
        prepared.thumbnail
    };
    let row = Message {
        id,
        chat: chat.to_owned(),
        sender: me.to_owned(),
        sender_name: None,
        from_me: true,
        timestamp: crate::util::now(),
        content,
        status: Delivery::Pending,
        delivered_at: None,
        read_at: None,
        quoted: None,
        reactions: Vec::new(),
        history_order: None,
        edited: false,
        mentions: mentions
            .into_iter()
            .filter_map(|id| {
                if id == crate::mentions::ALL_ID {
                    return Some(crate::mentions::everyone_ref());
                }
                let user = id.split('@').next()?.to_owned();
                (!user.is_empty()).then_some(MentionRef { user, id })
            })
            .collect(),
        forwarded: false,
        thumbnail,
    };
    Ok((row, prepared.message.encode_to_vec()))
}

/// Decodes a history chunk off the worker thread.
pub(super) fn parse_history(compressed: &[u8]) -> Result<(ParsedHistory, Vec<wa::WebMessageInfo>), String> {
    let mut stream = HistorySyncStream::new(compressed, MAX_DECOMPRESSED);
    let mut chats = Vec::new();
    loop {
        let conversation = match stream.next_conversation() {
            Ok(Some(conversation)) => conversation,
            Ok(None) => break,
            Err(error) => return Err(error.to_string()),
        };
        chats.push(parse_conversation(conversation));
    }
    let remainder = stream.remainder().map_err(|error| error.to_string())?;
    let push_names = remainder
        .pushnames
        .iter()
        .filter_map(|entry| Some((entry.id.clone()?, entry.pushname.clone()?)))
        .collect();
    let lids = remainder
        .phone_number_to_lid_mappings
        .iter()
        .filter_map(|entry| Some((entry.lid_jid.clone()?, entry.pn_jid.clone()?)))
        .collect();
    let history_statuses = remainder.status_v3_messages;
    Ok((
        ParsedHistory {
            chats,
            push_names,
            lids,
            stickers: remainder.recent_stickers,
        },
        history_statuses,
    ))
}

/// Gives a history row opened from an encrypted edit the edited body, as a
/// full snapshot: its content, reply, mentions and raw message, keeping the
/// history entry's time and order. False when the body shows nothing.
pub(super) fn fill_from_edit(message: &mut ParsedMessage, body: &wa::Message, secret: Vec<u8>) -> bool {
    let Some(content) = classify(body) else {
        return false;
    };
    let base = body.get_base_message();
    message.content = content;
    message.quoted = history_quote(base);
    message.mentions = recorded_mention_ids(base);
    message.forwarded = forwarded_of(base);
    message.thumbnail = thumbnail_of(base);
    message.raw = body.encode_to_vec();
    message.poll_secret = Some(secret);
    message.edited = true;
    true
}

/// The message a history message replies to, as its context names it.
pub(super) fn history_quote(base: &wa::Message) -> Option<Quoted> {
    let context = context_of(base)?;
    let id = context.stanza_id.clone().filter(|id| !id.is_empty())?;
    let content = context.quoted_message.as_option().and_then(classify);
    Some(Quoted {
        labelled: content.as_ref().map(Content::labelled),
        chat: context.remote_jid.clone(),
        mentions: Vec::new(),
        id,
        sender: context.participant.clone().unwrap_or_default(),
        sender_name: None,
        summary: content.as_ref().map(Content::summary).unwrap_or_default(),
    })
}

