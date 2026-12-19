use super::*;

#[cfg(test)]
mod toast_tests {
    #[test]
    fn toasts_leave_request_urls_out() {
        let msg = "Home failed: error sending request for url (https://music.youtube.com/youtubei/v1/browse?prettyPrint=false)";
        assert_eq!(super::without_urls(msg.into()), "Home failed: error sending request");
        // Every one, and what's around them stays.
        let chain = "HTTP status server error (500 Internal Server Error) for url (https://a.example/x?q=(1)): retried for url (http://b.example/)";
        assert_eq!(super::without_urls(chain.into()), "HTTP status server error (500 Internal Server Error): retried");
        for kept in ["Couldn't play \u{201c}Song\u{201d}: no data for 20 s", "Added to (my) playlist", "a for url (unclosed"] {
            assert_eq!(super::without_urls(kept.into()), kept);
        }
    }
}

#[cfg(test)]
mod time_tests {
    use super::{fmt_end, fmt_running};

    #[test]
    fn the_time_left_adds_up_to_the_length() {
        assert_eq!(fmt_end(36.7, 87.9, false), "1:27");
        assert_eq!(fmt_end(36.7, 87.9, true), "-0:51");
        assert_eq!(fmt_end(0.0, 3725.0, true), "-62:05");
        // At the very end, and a position a hair past it.
        assert_eq!(fmt_end(87.9, 87.9, true), "-0:00");
        assert_eq!(fmt_end(90.0, 87.9, true), "-0:00");
        // A known length under a second is still one, with its time left.
        assert_eq!(fmt_end(0.2, 0.9, true), "-0:00");
        // No length (a live stream, or not known yet): nothing negative.
        assert_eq!(fmt_end(12.0, 0.0, true), "0:00");
        assert_eq!(fmt_end(f32::NAN, f32::NAN, true), "0:00");
    }

    #[test]
    fn one_label_counts_down_its_left_side() {
        assert_eq!(fmt_running(193.4, 236.2, false), "3:13 / 3:56");
        assert_eq!(fmt_running(193.4, 236.2, true), "-0:43 / 3:56");
        assert_eq!(fmt_running(240.0, 236.2, true), "-0:00 / 3:56");
        // No length: the time so far, as before.
        assert_eq!(fmt_running(12.0, 0.0, true), "0:12 / 0:00");
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;

    #[test]
    fn sessions_saved_before_song_versions_still_load() {
        let old = r#"{"queue":[{"id":"a","title":"A","artists":[],"album":null,"duration":null,"thumbs":[],"track_nr":null,"plays":null}],"index":0,"position_ms":5000,"duration_ms":0}"#;
        let s: Session = serde_json::from_str(old).unwrap();
        assert!(!s.queue[0].music_video && !s.queue[0].explicit && !s.queue[0].episode && s.playing_as.is_none());
        // A song (or a session without a song version) saves as before, so an older
        // version, or a jam guest on one, reads it too.
        let saved = serde_json::to_string(&s).unwrap();
        assert!(!saved.contains("music_video") && !saved.contains("explicit") && !saved.contains("episode") && !saved.contains("playing_as"), "{saved}");
        let video = Track { music_video: true, explicit: true, ..s.queue[0].clone() };
        let back: Track = serde_json::from_str(&serde_json::to_string(&video).unwrap()).unwrap();
        assert!(back.music_video && back.explicit);
        let episode = Track { episode: true, ..s.queue[0].clone() };
        let back: Track = serde_json::from_str(&serde_json::to_string(&episode).unwrap()).unwrap();
        assert!(back.episode);
    }
}
