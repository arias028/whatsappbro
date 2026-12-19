use super::*;


#[cfg(test)]
mod media_path_tests {
    use super::*;
    use crate::model::{Content, Delivery, Media, MediaState};

    /// Builds a synthetic archived picture fixture for local-path preservation tests.
    fn picture(id: &str) -> Message {
        Message {
            id: id.into(),
            chat: "a@s.whatsapp.net".into(),
            sender: "a@s.whatsapp.net".into(),
            sender_name: None,
            from_me: false,
            timestamp: 1,
            content: Content::Image {
                motion: None,
                media: Media {
                    mime: "image/jpeg".into(),
                    size: 10,
                    width: None,
                    height: None,
                    album: None,
                    path: None,
                    state: MediaState::Idle,
                },
                caption: None,
            },
            status: Delivery::None,
            delivered_at: None,
            read_at: None,
            quoted: None,
            reactions: Vec::new(),
            history_order: None,
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        }
    }

    /// A recorded path whose file is gone is not a downloaded attachment: the
    /// viewer would draw a dead frame and offer Save and Play instead of
    /// Download, so the album reports it as missing. The page comes back
    /// oldest first, and a document is not an album item at all.
    #[test]
    fn the_album_keeps_a_photo_and_forgets_a_missing_file() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("photo.jpg");
        std::fs::write(&file, b"jpeg").unwrap();

        let archive = Archive::in_memory().expect("opens");
        archive.ensure_chat("a@s.whatsapp.net", "A").expect("chat");
        archive
            .insert_message(&picture("p1"), None)
            .expect("inserted");
        let mut later = picture("p2");
        later.timestamp = 2;
        archive.insert_message(&later, None).expect("inserted");
        archive
            .set_media_path("a@s.whatsapp.net", "p1", &file)
            .expect("filed");
        archive
            .set_media_path("a@s.whatsapp.net", "p2", Path::new("/gone/photo.jpg"))
            .expect("filed");

        let album = archive
            .gallery_media("a@s.whatsapp.net", GALLERY_PAGE)
            .expect("album");
        assert_eq!(album.len(), 2);
        assert_eq!(album[0].id, "p1", "the page is oldest first");
        assert_eq!(album[0].path.as_deref(), Some(file.as_path()));
        assert_eq!(
            album[1].path, None,
            "the file that is gone is not a downloaded attachment"
        );

        // One item is a page too: the newest one, which is where a chat's
        // album is looked at.
        let page = archive.gallery_media("a@s.whatsapp.net", 1).expect("album");
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].id, "p2");
    }

    /// A downloaded file the viewer cannot decode is not a tile. A bmp opens
    /// in the system viewer from the bubble; the album must not hand it to
    /// the in-app decoder. A photo that is not downloaded yet stays, so the
    /// tile can still offer Download.
    #[test]
    fn the_album_skips_a_downloaded_file_the_viewer_cannot_decode() {
        let root = tempfile::tempdir().unwrap();
        let jpeg = root.path().join("photo.jpg");
        let bmp = root.path().join("scan.bmp");
        std::fs::write(&jpeg, b"jpeg").unwrap();
        std::fs::write(&bmp, b"bmp").unwrap();

        let archive = Archive::in_memory().expect("opens");
        archive.ensure_chat("a@s.whatsapp.net", "A").expect("chat");
        archive
            .insert_message(&picture("p1"), None)
            .expect("inserted");
        let mut later = picture("p2");
        later.timestamp = 2;
        archive.insert_message(&later, None).expect("inserted");
        let mut waiting = picture("p3");
        waiting.timestamp = 3;
        archive.insert_message(&waiting, None).expect("inserted");
        archive
            .set_media_path("a@s.whatsapp.net", "p1", &jpeg)
            .expect("filed");
        archive
            .set_media_path("a@s.whatsapp.net", "p2", &bmp)
            .expect("filed");

        let album = archive
            .gallery_media("a@s.whatsapp.net", GALLERY_PAGE)
            .expect("album");
        let ids: Vec<_> = album.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["p1", "p3"]);
    }

    /// The album around one message holds it with its neighbours on both sides,
    /// oldest first, so a viewer opened on a photo older than the newest page
    /// can still step through it.
    /// An interactive message's downloaded card pictures are album items of
    /// their own, in the card's order and among the chat's photos, so the
    /// viewer reaches them as it reaches any other picture. A card picture
    /// that is not downloaded is left out: the card fetches its own.
    #[test]
    fn the_album_holds_downloaded_card_pictures_in_their_order() {
        let root = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            let path = root.path().join(name);
            std::fs::write(&path, b"picture").unwrap();
            path
        };
        let image = |path: Option<std::path::PathBuf>| Media {
            album: None,
            mime: "image/jpeg".into(),
            size: 10,
            width: None,
            height: None,
            path,
            state: MediaState::Idle,
        };
        let archive = Archive::in_memory().expect("opens");
        archive.ensure_chat("a@s.whatsapp.net", "A").expect("chat");
        archive
            .insert_message(&picture("p1"), None)
            .expect("inserted");
        let mut card = picture("card");
        card.timestamp = 2;
        card.content = Content::Interactive {
            text: String::new(),
            card: Some(Box::new(crate::model::InteractiveCard {
                image: Some(image(Some(file("header.jpg")))),
                carousel: vec![
                    crate::model::InteractiveCard {
                        image: Some(image(Some(file("first.jpg")))),
                        ..Default::default()
                    },
                    crate::model::InteractiveCard {
                        image: Some(image(None)),
                        ..Default::default()
                    },
                    crate::model::InteractiveCard {
                        image: Some(image(Some(file("third.png")))),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            })),
        };
        archive.insert_message(&card, None).expect("inserted");
        let mut later = picture("p2");
        later.timestamp = 3;
        archive.insert_message(&later, None).expect("inserted");

        let album = archive
            .gallery_media("a@s.whatsapp.net", GALLERY_PAGE)
            .expect("album");
        let items: Vec<_> = album
            .iter()
            .map(|item| (item.id.as_str(), item.card))
            .collect();
        assert_eq!(
            items,
            [
                ("p1", None),
                ("card", None),
                ("card", Some(0)),
                ("card", Some(2)),
                ("p2", None),
            ]
        );
        assert!(album[2..4].iter().all(|item| !item.video));
        let around = archive
            .gallery_around("a@s.whatsapp.net", "card", 4)
            .expect("album");
        let items: Vec<_> = around
            .iter()
            .map(|item| (item.id.as_str(), item.card))
            .collect();
        assert_eq!(
            items,
            [
                ("card", None),
                ("card", Some(0)),
                ("card", Some(2)),
                ("p2", None),
            ],
            "a page keeps a message's card pictures together, in the card's order"
        );
    }

    #[test]
    fn the_album_around_a_message_holds_it_with_its_neighbours() {
        let archive = Archive::in_memory().expect("opens");
        archive.ensure_chat("a@s.whatsapp.net", "A").expect("chat");
        for n in 0..10 {
            let mut row = picture(&format!("p{n}"));
            row.timestamp = n;
            archive.insert_message(&row, None).expect("inserted");
        }

        // A page of four centred on p5 holds two either side of it.
        let around = archive
            .gallery_around("a@s.whatsapp.net", "p5", 4)
            .expect("album");
        let ids: Vec<&str> = around.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(
            ids,
            ["p4", "p5", "p6", "p7"],
            "oldest first, around the item"
        );

        // A message the album does not hold falls back to the newest page.
        let fallback = archive
            .gallery_around("a@s.whatsapp.net", "gone", 3)
            .expect("album");
        assert_eq!(fallback.len(), 3);
        assert_eq!(fallback.last().unwrap().id, "p9", "the newest page");
    }

    #[test]
    fn attachment_paths_can_be_listed_moved_and_forgotten() {
        let archive = Archive::in_memory().expect("opens");
        archive.ensure_chat("a@s.whatsapp.net", "A").expect("chat");
        archive
            .insert_message(&picture("p1"), None)
            .expect("inserted");
        assert!(archive.media_paths().expect("lists").is_empty());
        archive
            .set_media_path("a@s.whatsapp.net", "p1", Path::new("/old/media/p1.jpg"))
            .expect("filed");
        let listed = archive.media_paths().expect("lists");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].2, Path::new("/old/media/p1.jpg"));
        archive
            .clear_media_path("a@s.whatsapp.net", "p1")
            .expect("cleared");
        assert!(archive.media_paths().expect("lists").is_empty());
    }

    /// The info panel's media, documents and links come from one chat only,
    /// newest first, without stickers, audio, deleted or phone-only rows, and
    /// without text that holds no link.
    #[test]
    fn a_chats_media_rows_are_scoped_filtered_and_ordered() {
        let archive = Archive::in_memory().expect("opens");
        let chat = "1@s.whatsapp.net";
        let other = "2@s.whatsapp.net";
        archive.ensure_chat(chat, "Ada").expect("chat");
        archive.ensure_chat(other, "Grace").expect("chat");
        let media = || crate::model::Media {
            album: None,
            mime: "image/jpeg".into(),
            size: 1,
            width: None,
            height: None,
            path: None,
            state: Default::default(),
        };
        let rows = [
            (
                chat,
                "photo",
                10,
                Content::Image {
                    motion: None,
                    caption: None,
                    media: media(),
                },
            ),
            (
                chat,
                "sticker",
                11,
                Content::Sticker {
                    media: media(),
                    animated: false,
                    audio: None,
                },
            ),
            (
                chat,
                "voice",
                12,
                Content::Audio {
                    media: media(),
                    seconds: None,
                    voice_note: true,
                    waveform: Vec::new(),
                },
            ),
            (chat, "deleted", 13, Content::Revoked),
            (
                chat,
                "view-once",
                14,
                Content::PhoneOnly {
                    view_once: true,
                    live_location: false,
                    once: None,
                },
            ),
            (chat, "plain", 15, Content::text("nothing to open. really")),
            (
                chat,
                "doc",
                16,
                Content::Document {
                    media: media(),
                    file_name: "Notes.pdf".into(),
                    caption: None,
                    pages: Some(2),
                },
            ),
            // A bare domain is only listed with a preview: the query keeps
            // to rows with a scheme or a preview.
            (chat, "bare", 16, Content::text("see engine.rocks")),
            (chat, "link", 17, Content::text("see https://engine.rocks")),
            (
                chat,
                "clip",
                18,
                Content::Video {
                    caption: None,
                    media: media(),
                    seconds: Some(3),
                    gif: false,
                    note: false,
                },
            ),
            (
                other,
                "elsewhere",
                19,
                Content::Image {
                    motion: None,
                    caption: None,
                    media: media(),
                },
            ),
            (
                chat,
                "preview",
                20,
                Content::Text {
                    text: "look".into(),
                    preview: Some(crate::model::LinkPreview {
                        url: "https://spotifast.rocks/".into(),
                        title: None,
                        description: None,
                    }),
                },
            ),
        ];
        for (chat, id, timestamp, content) in rows {
            let mut row = super::tests::message(chat, id, timestamp, false);
            row.content = content;
            row.thumbnail = Some(vec![1, 2, 3]);
            archive.insert_message(&row, None).expect("stored");
        }
        let ids = |rows: Vec<Message>| rows.into_iter().map(|row| row.id).collect::<Vec<_>>();
        let rows = archive.media_docs_links(chat, 10).expect("rows");
        // Text rows leave their preview blob behind: the panel never draws it.
        for row in &rows {
            let text = matches!(row.content, Content::Text { .. });
            assert_eq!(row.thumbnail.is_none(), text, "{}", row.id);
        }
        assert_eq!(ids(rows), ["preview", "clip", "link", "doc", "photo"]);
        // The limit applies to each kind, so a chat full of photos still
        // lists its documents and links.
        assert_eq!(
            ids(archive.media_docs_links(chat, 1).expect("rows")),
            ["preview", "clip", "doc"]
        );
    }

    /// Text that only looks like a link in SQL never takes the place of an
    /// older link: the limit counts rows that hold one.
    #[test]
    fn rows_that_hold_no_link_do_not_use_up_the_limit() {
        let archive = Archive::in_memory().expect("opens");
        let chat = "1@s.whatsapp.net";
        archive.ensure_chat(chat, "Ada").expect("chat");
        let rows = [
            ("link", 1, "see https://engine.rocks"),
            ("scheme", 2, "type http:// first"),
            ("prefix", 3, "a www. and nothing"),
            ("bare", 4, "http://x"),
        ];
        for (id, timestamp, text) in rows {
            let mut row = super::tests::message(chat, id, timestamp, false);
            row.content = Content::text(text);
            archive.insert_message(&row, None).expect("stored");
        }
        let ids = |rows: Vec<Message>| rows.into_iter().map(|row| row.id).collect::<Vec<_>>();
        assert_eq!(
            ids(archive.media_docs_links(chat, 2).expect("rows")),
            ["link"]
        );
    }
}
