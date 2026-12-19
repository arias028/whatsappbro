use super::*;


#[cfg(test)]
pub(super) mod chat_removal_tests {
    use super::*;
    use crate::model::{Content, Delivery};

    const CHAT: &str = "4915700000001@s.whatsapp.net";

    /// An incoming confirmation survives failed cleanup and recovers offline.
    #[tokio::test]
    async fn incoming_confirmation_is_recoverable_after_storage_failure() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        worker.apply_history(history(CHAT, &[100, 200]), true);
        crate::archive::tests::set_message_deletion_failure(&worker.archive, true);
        worker
            .handle_wa_event(Arc::new(wa_events::Event::DeleteMessageForMeUpdate(
                wa_events::DeleteMessageForMeUpdate::builder()
                    .chat_jid(CHAT.parse().unwrap())
                    .message_id("m100".to_owned())
                    .from_me(true)
                    .timestamp(whatsapp_rust::wacore::time::now_utc())
                    .action(Box::default())
                    .from_full_sync(false)
                    .build(),
            )))
            .await;
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::Error(_)))
        );
        assert_eq!(
            worker
                .archive
                .confirmed_message_removals(&worker.me())
                .unwrap()
                .len(),
            1
        );
        assert!(
            worker
                .archive
                .pending_message_removals(&worker.me())
                .unwrap()
                .is_empty()
        );
        assert!(worker.archive.message_removed(CHAT, "m100").unwrap());
        worker.apply_history(history(CHAT, &[100, 200]), false);
        crate::archive::tests::set_message_deletion_failure(&worker.archive, false);
        assert!(worker.client.is_none());
        worker.retry_confirmed_message_removals();
        assert_eq!(stored(&worker, CHAT), ["m200"]);
        assert!(
            worker
                .archive
                .confirmed_message_removals(&worker.me())
                .unwrap()
                .is_empty()
        );
        assert!(worker.archive.message_removed(CHAT, "m100").unwrap());
    }

    /// A callback from the old bot stays fenced even when delivered after unlink.
    #[tokio::test]
    async fn stale_incoming_deletion_does_not_repopulate_an_unlinked_archive() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        let (sender, mut inbox) = mpsc::unbounded_channel();
        let old = UiEvents {
            sender: sender.clone(),
            generation: 0,
            session: worker.account_session,
        };
        worker.privacy_generation = 1;
        worker.archive.clear().unwrap();
        let deletion = |id: &str| {
            Arc::new(wa_events::Event::DeleteMessageForMeUpdate(
                wa_events::DeleteMessageForMeUpdate::builder()
                    .chat_jid(CHAT.parse().unwrap())
                    .message_id(id.to_owned())
                    .from_me(true)
                    .timestamp(whatsapp_rust::wacore::time::now_utc())
                    .action(Box::default())
                    .from_full_sync(false)
                    .build(),
            ))
        };
        wa_events::EventHandler::handle_event(&old, deletion("m100"));
        let RuntimeEvent::MessageRemoval { generation, event } = inbox.try_recv().unwrap() else {
            panic!("deletion must be session tagged");
        };
        worker.handle_session_deletion(generation, event).await;
        assert!(!worker.archive.message_removed(CHAT, "m100").unwrap());
        assert!(
            events
                .try_iter()
                .all(|event| !matches!(event, Event::MessageDeleted { .. }))
        );
        worker.apply_history(history(CHAT, &[100, 200]), true);
        assert_eq!(stored(&worker, CHAT), ["m100", "m200"]);
        let current = UiEvents {
            sender,
            generation: 1,
            session: worker.account_session,
        };
        wa_events::EventHandler::handle_event(&current, deletion("m200"));
        let RuntimeEvent::MessageRemoval { generation, event } = inbox.try_recv().unwrap() else {
            panic!("deletion must be session tagged");
        };
        worker.handle_session_deletion(generation, event).await;
        assert_eq!(stored(&worker, CHAT), ["m100"]);
        assert!(worker.archive.message_removed(CHAT, "m200").unwrap());
    }

    /// Mapping discovered after canonical acceptance also removes the old copy.
    #[tokio::test]
    async fn deletion_before_mapping_reconciles_the_original_copy() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        worker.apply_history(history(CHAT, &[100, 200]), true);
        worker
            .archive
            .insert_message(
                &crate::archive::tests::message("9@lid", "m100", 100, true),
                None,
            )
            .unwrap();
        worker
            .archive
            .queue_message_removal(&worker.me(), "9@lid", "m100")
            .unwrap();
        worker
            .handle_wa_event(Arc::new(wa_events::Event::DeleteMessageForMeUpdate(
                wa_events::DeleteMessageForMeUpdate::builder()
                    .chat_jid(CHAT.parse().unwrap())
                    .message_id("m100".to_owned())
                    .from_me(true)
                    .timestamp(whatsapp_rust::wacore::time::now_utc())
                    .action(Box::default())
                    .from_full_sync(false)
                    .build(),
            )))
            .await;
        events.try_iter().for_each(drop);
        worker.learn_lid("9", CHAT.split('@').next().unwrap());
        assert!(worker.archive.message("9@lid", "m100").unwrap().is_none());
        assert!(worker.archive.message_removed("9@lid", "m100").unwrap());
        assert!(
            worker
                .archive
                .pending_message_removals(&worker.me())
                .unwrap()
                .is_empty()
        );
        assert_eq!(stored(&worker, CHAT), ["m200"]);
        assert!(events.try_iter().any(|event| matches!(event, Event::MessageDeleted { chat, id } if chat == "9@lid" && id == "m100")));
    }

    /// Incoming acceptance cleans every alias even after the local reply is lost.
    #[tokio::test]
    async fn incoming_deletion_reconciles_all_known_aliases() {
        for source in [CHAT, "9@lid"] {
            let (mut worker, events, _, _) = receipt_tests::worker();
            worker.apply_history(history(CHAT, &[100, 200]), true);
            for lid in ["9@lid", "10@lid"] {
                worker
                    .archive
                    .insert_message(
                        &crate::archive::tests::message(lid, "m100", 100, true),
                        None,
                    )
                    .unwrap();
                worker
                    .archive
                    .queue_message_removal(&worker.me(), lid, "m100")
                    .unwrap();
                worker
                    .handle_command(Command::MessageDeletedForMe {
                        generation: 0,
                        chat: lid.into(),
                        id: "m100".into(),
                        outcome: MessageRemovalOutcome::Uncertain,
                    })
                    .await;
                worker.learn_lid(
                    lid.split('@').next().unwrap(),
                    CHAT.split('@').next().unwrap(),
                );
            }
            events.try_iter().for_each(drop);
            worker
                .handle_wa_event(Arc::new(wa_events::Event::DeleteMessageForMeUpdate(
                    wa_events::DeleteMessageForMeUpdate::builder()
                        .chat_jid(source.parse().unwrap())
                        .message_id("m100".to_owned())
                        .from_me(true)
                        .timestamp(whatsapp_rust::wacore::time::now_utc())
                        .action(Box::default())
                        .from_full_sync(false)
                        .build(),
                )))
                .await;
            assert!(
                worker
                    .archive
                    .pending_message_removals(&worker.me())
                    .unwrap()
                    .is_empty()
            );
            let notified: HashSet<_> = events
                .try_iter()
                .filter_map(|event| match event {
                    Event::MessageDeleted { chat, id } if id == "m100" => Some(chat),
                    _ => None,
                })
                .collect();
            for chat in [CHAT, "9@lid", "10@lid"] {
                assert!(worker.archive.message(chat, "m100").unwrap().is_none());
                assert!(worker.archive.message_removed(chat, "m100").unwrap());
                assert!(notified.contains(chat));
                worker
                    .archive
                    .insert_message(
                        &crate::archive::tests::message(chat, "m100", 100, true),
                        None,
                    )
                    .unwrap();
                assert!(worker.archive.message(chat, "m100").unwrap().is_none());
            }
            assert_eq!(stored(&worker, CHAT), ["m200"]);
        }
    }

    /// Lost acknowledgements retain intent and rows until acceptance is known.
    #[tokio::test]
    async fn uncertain_deletion_remains_recoverable() {
        use whatsapp_rust::AppStateError;
        let (mut worker, events, _, _) = receipt_tests::worker();
        worker.apply_history(history(CHAT, &[100]), true);
        worker
            .archive
            .queue_message_removal(&worker.me(), CHAT, "m100")
            .unwrap();
        for error in [
            AppStateError::NotConnected,
            AppStateError::Internal(anyhow::anyhow!("fixture lost acknowledgement").into()),
            AppStateError::InvalidRequest("no app state sync key available".into()),
        ] {
            worker
                .message_removals_in_flight
                .insert((CHAT.into(), "m100".into()));
            let outcome = message_removal_outcome(Err(error));
            assert_eq!(outcome, MessageRemovalOutcome::Uncertain);
            worker
                .handle_command(Command::MessageDeletedForMe {
                    generation: 0,
                    chat: CHAT.into(),
                    id: "m100".into(),
                    outcome,
                })
                .await;
            assert!(!worker.message_removal_in_flight(CHAT, "m100"));
            assert_eq!(stored(&worker, CHAT), ["m100"]);
            assert!(!worker.archive.message_removed(CHAT, "m100").unwrap());
            worker.retry_message_removals();
            assert_eq!(
                worker
                    .archive
                    .pending_message_removals(&worker.me())
                    .unwrap()
                    .len(),
                1
            );
        }
        assert!(
            events
                .try_iter()
                .all(|event| !matches!(event, Event::MessageDeleted { .. }))
        );
        let outcome = message_removal_outcome(Ok(()));
        assert_eq!(outcome, MessageRemovalOutcome::Accepted);
        worker
            .handle_command(Command::MessageDeletedForMe {
                generation: 0,
                chat: CHAT.into(),
                id: "m100".into(),
                outcome,
            })
            .await;
        assert!(
            worker
                .archive
                .pending_message_removals(&worker.me())
                .unwrap()
                .is_empty()
        );
        assert!(stored(&worker, CHAT).is_empty());
        assert!(worker.archive.message_removed(CHAT, "m100").unwrap());
    }

    #[tokio::test]
    async fn deletion_resolves_a_mapping_known_only_to_the_protocol_library() {
        let directory = tempfile::tempdir().unwrap();
        let store = whatsapp_rust::store::SqliteStore::open(
            &directory.path().join("fixture.db").to_string_lossy(),
        )
        .await
        .unwrap();
        // Build only: never run or spawn this bot, so the fixture stays offline.
        let bot = Bot::builder().with_backend(store).build().await.unwrap();
        let client = bot.client();
        client
            .add_lid_pn_mapping(
                "100000000001",
                "4915700000001",
                whatsapp_rust::wacore::types::lid_pn::LearningSource::Usync,
            )
            .await
            .unwrap();
        let (mut worker, _, _, _) = receipt_tests::worker();
        worker.client = Some(client);
        assert!(worker.lid_to_pn.is_empty());
        assert_eq!(
            worker
                .canonical_sync_chat(&"100000000001@lid".parse().unwrap())
                .await,
            CHAT
        );
        assert_eq!(
            worker.lid_to_pn.get("100000000001").map(String::as_str),
            Some("4915700000001")
        );
    }

    #[tokio::test]
    async fn live_deletion_with_an_empty_range_removes_the_cached_chat() {
        for timestamp in [None, Some(0), Some(200), Some(200_000_000_000)] {
            let (mut worker, events, _, _) = receipt_tests::worker();
            worker.apply_history(history(CHAT, &[100, 200]), true);
            while events.try_recv().is_ok() {}
            worker
                .handle_wa_event(Arc::new(wa_events::Event::DeleteChatUpdate(
                    wa_events::DeleteChatUpdate::builder()
                        .jid(CHAT.parse().unwrap())
                        .delete_media(false)
                        .timestamp(whatsapp_rust::wacore::time::from_secs(300).unwrap())
                        .action(Box::new({
                            let mut proto = wa::sync_action_value::DeleteChatAction::default();
                            proto.message_range = Some({
                                let mut proto =
                                    wa::sync_action_value::SyncActionMessageRange::default();
                                proto.last_message_timestamp = timestamp;
                                proto
                            })
                            .into();
                            proto
                        }))
                        .from_full_sync(false)
                        .build(),
                )))
                .await;
            assert!(worker.archive.chat(CHAT).unwrap().is_none());
            assert!(
                std::iter::from_fn(|| events.try_recv().ok())
                    .any(|event| matches!(event, Event::ChatRemoved { chat } if chat == CHAT))
            );
        }
    }

    /// A history chunk holding one chat with a message at each timestamp.
    pub(in crate::backend::worker) fn history(chat: &str, timestamps: &[i64]) -> ParsedHistory {
        ParsedHistory {
            chats: vec![ParsedChat {
                diagnostics: HistoryDiagnostics::default(),
                id: chat.to_owned(),
                name: Some("Somebody".into()),
                unread: None,
                marked_unread: None,
                archived: None,
                pinned_at: None,
                muted_until: None,
                locked: None,
                ephemeral_expiration: None,
                ephemeral_setting_timestamp: None,
                last_activity: timestamps.iter().copied().max().unwrap_or(0),
                pn_jid: None,
                lid_jid: None,
                more_on_phone: None,
                messages: timestamps
                    .iter()
                    .map(|&at| ParsedMessage {
                        id: format!("m{at}"),
                        sender: Some(chat.to_owned()),
                        from_me: false,
                        push_name: None,
                        timestamp: at,
                        history_order: None,
                        edited: false,
                        content: Content::text(format!("sent at {at}")),
                        status: Delivery::None,
                        quoted: None,
                        reactions: Vec::new(),
                        mentions: Vec::new(),
                        forwarded: false,
                        thumbnail: None,
                        raw: Vec::new(),
                        poll_secret: None,
                        poll_votes: Vec::new(),
                        receipts: Vec::new(),
                        sealed_edit: None,
                    })
                    .collect(),
                revoked: Vec::new(),
                clips: Vec::new(),
                poll_updates: Vec::new(),
                reactions: Vec::new(),
                pins: Vec::new(),
            }],
            push_names: Vec::new(),
            lids: Vec::new(),
            stickers: Vec::new(),
        }
    }

    fn stored(worker: &Worker, chat: &str) -> Vec<String> {
        worker
            .archive
            .messages(chat, None, 50)
            .expect("messages")
            .into_iter()
            .map(|message| message.id)
            .collect()
    }

    #[test]
    fn history_that_arrives_after_a_deletion_does_not_bring_the_chat_back() {
        let (mut worker, _events, _, _) = receipt_tests::worker();
        worker.apply_history(history(CHAT, &[100, 200]), true);
        assert!(worker.archive.chat(CHAT).expect("chat").is_some());

        worker.remove_chat(CHAT, 200, false);
        // A phone-history page requested before the deletion lands afterwards.
        worker.apply_history(history(CHAT, &[50, 150, 200]), false);
        assert!(worker.archive.chat(CHAT).expect("chat").is_none());

        // A message sent after the deletion reopens the chat, as on the phone.
        worker.apply_history(history(CHAT, &[300]), false);
        assert_eq!(stored(&worker, CHAT), ["m300"]);
    }

    #[test]
    fn history_that_arrives_after_a_clear_does_not_refill_the_chat() {
        let (mut worker, _events, _, _) = receipt_tests::worker();
        worker.apply_history(history(CHAT, &[100, 200]), true);

        assert!(worker.empty_chat(CHAT, 200, false));
        worker.apply_history(history(CHAT, &[150]), false);
        assert!(worker.archive.chat(CHAT).expect("chat").is_some());
        assert!(stored(&worker, CHAT).is_empty());

        worker.apply_history(history(CHAT, &[300]), false);
        assert_eq!(stored(&worker, CHAT), ["m300"]);
    }

    #[tokio::test]
    /// Offline and refused account writes keep the row; acceptance blocks replay.
    async fn individual_deletion_waits_for_sync_and_blocks_replay() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        worker.apply_history(history(CHAT, &[100, 200]), true);
        worker
            .handle_command(Command::DeleteLocal {
                chat: CHAT.into(),
                id: "m100".into(),
            })
            .await;
        assert_eq!(stored(&worker, CHAT), ["m100", "m200"]);
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::Error(_)))
        );
        worker
            .handle_command(Command::MessageDeletedForMe {
                generation: 0,
                chat: CHAT.into(),
                id: "m100".into(),
                outcome: MessageRemovalOutcome::Uncertain,
            })
            .await;
        assert_eq!(stored(&worker, CHAT), ["m100", "m200"]);
        worker
            .handle_command(Command::MessageDeletedForMe {
                generation: 0,
                chat: CHAT.into(),
                id: "m100".into(),
                outcome: MessageRemovalOutcome::Accepted,
            })
            .await;
        assert_eq!(stored(&worker, CHAT), ["m200"]);
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::MessageDeleted { id, .. } if id == "m100"))
        );
        worker.apply_history(history(CHAT, &[100, 200]), false);
        worker.store_message(
            crate::archive::tests::message(CHAT, "m100", 100, false),
            None,
            None,
        );
        assert_eq!(stored(&worker, CHAT), ["m200"]);
    }

    #[tokio::test]
    /// An incoming deletion may precede the phone's first history page.
    async fn phone_deletion_before_history_prevents_message_import() {
        let (mut worker, _events, _, _) = receipt_tests::worker();
        worker
            .handle_wa_event(Arc::new(
                whatsapp_rust::types::events::Event::DeleteMessageForMeUpdate(
                    whatsapp_rust::types::events::DeleteMessageForMeUpdate::builder()
                        .chat_jid(CHAT.parse().unwrap())
                        .message_id("m100".to_owned())
                        .from_me(false)
                        .timestamp(whatsapp_rust::wacore::time::now_utc())
                        .action(Box::default())
                        .from_full_sync(true)
                        .build(),
                ),
            ))
            .await;
        worker.apply_history(history(CHAT, &[100, 200]), true);
        assert_eq!(stored(&worker, CHAT), ["m200"]);
    }

    /// A deletion says what it did to the copy here, for the phone's log line.
    #[test]
    fn a_deletion_reports_what_it_found_here() {
        let (mut worker, _events, _, _) = receipt_tests::worker();
        worker.apply_history(history(CHAT, &[100, 200]), true);
        worker
            .archive
            .set_content(CHAT, "m200", &Content::Revoked, false)
            .unwrap();
        assert_eq!(
            worker.delete_message_here(CHAT, "m100"),
            RemovalHere::Removed { revoked: false }
        );
        assert_eq!(
            worker.delete_message_here(CHAT, "m200"),
            RemovalHere::Removed { revoked: true }
        );
        assert_eq!(
            worker.delete_message_here(CHAT, "m300"),
            RemovalHere::NotFound
        );
        assert!(stored(&worker, CHAT).is_empty());
    }

    /// Late mappings remove an already visible canonical copy and notify the UI.
    #[test]
    fn privacy_mapping_updates_visible_deletions() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        worker.apply_history(history(CHAT, &[100, 200]), true);
        worker.archive.delete_message("9@lid", "m100").unwrap();
        worker.learn_lid("9", CHAT.split('@').next().unwrap());
        assert_eq!(stored(&worker, CHAT), ["m200"]);
        assert!(events.try_iter().any(|event|
            matches!(event, Event::MessageDeleted { chat, id } if chat == CHAT && id == "m100")));
    }

    /// A completion from an unlinked account cannot delete the new account's row.
    #[tokio::test]
    async fn stale_deletion_completion_preserves_the_current_account() {
        let (mut worker, _events, _, _) = receipt_tests::worker();
        worker.apply_history(history(CHAT, &[100]), true);
        worker
            .archive
            .queue_message_removal(&worker.me(), CHAT, "m100")
            .unwrap();
        worker.privacy_generation = 1;
        worker
            .handle_command(Command::MessageDeletedForMe {
                generation: 0,
                chat: CHAT.into(),
                id: "m100".into(),
                outcome: MessageRemovalOutcome::Accepted,
            })
            .await;
        assert_eq!(stored(&worker, CHAT), ["m100"]);
        assert_eq!(
            worker
                .archive
                .pending_message_removals(&worker.me())
                .unwrap()
                .len(),
            1
        );
        worker.retry_message_removals();
        assert_eq!(
            worker
                .archive
                .pending_message_removals(&worker.me())
                .unwrap()
                .len(),
            1,
            "offline recovery keeps the intent"
        );
        worker
            .handle_command(Command::MessageDeletedForMe {
                generation: 1,
                chat: CHAT.into(),
                id: "m100".into(),
                outcome: MessageRemovalOutcome::Accepted,
            })
            .await;
        assert!(stored(&worker, CHAT).is_empty());
        assert!(
            worker
                .archive
                .pending_message_removals(&worker.me())
                .unwrap()
                .is_empty()
        );
    }

    /// A mapping learned during a request updates both identities on acceptance.
    #[tokio::test]
    async fn in_flight_deletion_follows_a_new_privacy_mapping() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        let lid = "9@lid";
        worker.apply_history(history(CHAT, &[100, 200]), true);
        worker
            .archive
            .insert_message(
                &crate::archive::tests::message(lid, "m100", 100, true),
                None,
            )
            .unwrap();
        worker
            .archive
            .queue_message_removal(&worker.me(), lid, "m100")
            .unwrap();
        worker
            .message_removals_in_flight
            .insert((lid.into(), "m100".into()));
        worker.learn_lid("9", CHAT.split('@').next().unwrap());
        assert!(worker.message_removal_in_flight(CHAT, "m100"));
        events.try_iter().for_each(drop);
        worker
            .handle_command(Command::DeleteLocal {
                chat: CHAT.into(),
                id: "m100".into(),
            })
            .await;
        worker.retry_message_removals();
        assert!(
            events.try_iter().next().is_none(),
            "overlapping attempts never reach the client"
        );
        worker
            .handle_command(Command::MessageDeletedForMe {
                generation: 0,
                chat: lid.into(),
                id: "m100".into(),
                outcome: MessageRemovalOutcome::Accepted,
            })
            .await;
        assert!(!worker.message_removal_in_flight(CHAT, "m100"));
        assert!(worker.archive.message_removed(CHAT, "m100").unwrap());
        assert!(worker.archive.message_removed(lid, "m100").unwrap());
        assert_eq!(stored(&worker, CHAT), ["m200"]);
        assert!(
            worker
                .archive
                .pending_message_removals(&worker.me())
                .unwrap()
                .is_empty()
        );
        assert!(events.try_iter().any(|event|
            matches!(event, Event::MessageDeleted { chat, id } if chat == CHAT && id == "m100")));
        worker.apply_history(history(CHAT, &[100, 200]), false);
        assert_eq!(stored(&worker, CHAT), ["m200"]);
    }

    /// Recovery never submits a surviving request belonging to another account.
    #[test]
    fn deletion_recovery_skips_other_accounts() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        worker.apply_history(history(CHAT, &[100]), true);
        worker
            .archive
            .queue_message_removal("old-account", CHAT, "m100")
            .unwrap();
        events.try_iter().for_each(drop);
        worker.retry_message_removals();
        assert!(events.try_iter().next().is_none());
        assert_eq!(
            worker
                .archive
                .pending_message_removals("old-account")
                .unwrap()
                .len(),
            1
        );
        assert_eq!(stored(&worker, CHAT), ["m100"]);
    }

    /// Own group messages use the account deletion event without a participant key.
    #[tokio::test]
    async fn own_group_deletion_keeps_other_messages_and_other_chats() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        let group = "1-1@g.us";
        let other = "2-2@g.us";
        for chat in [group, other] {
            worker.archive.ensure_chat(chat, "Synthetic group").unwrap();
            for id in ["own", "kept"] {
                worker
                    .archive
                    .insert_message(&crate::archive::tests::message(chat, id, 100, true), None)
                    .unwrap();
            }
        }
        worker
            .handle_wa_event(Arc::new(wa_events::Event::DeleteMessageForMeUpdate(
                wa_events::DeleteMessageForMeUpdate::builder()
                    .chat_jid(group.parse().unwrap())
                    .message_id("own".to_owned())
                    .from_me(true)
                    .timestamp(whatsapp_rust::wacore::time::now_utc())
                    .action(Box::default())
                    .from_full_sync(false)
                    .build(),
            )))
            .await;
        assert_eq!(stored(&worker, group), ["kept"]);
        assert_eq!(stored(&worker, other).len(), 2);
        assert!(events.try_iter().any(|event|
            matches!(event, Event::MessageDeleted { chat, id } if chat == group && id == "own")));
        worker.store_message(
            crate::archive::tests::message(group, "own", 100, true),
            None,
            None,
        );
        assert_eq!(stored(&worker, group), ["kept"]);
    }

    /// A deletion that keeps the newer messages takes older pictures,
    /// documents and links with it, so the info panel is told; a deletion
    /// that removes the chat closes the panel through `ChatRemoved`.
    #[test]
    fn a_partial_deletion_reports_a_media_change() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        worker.archive.ensure_chat(CHAT, "Somebody").expect("chat");
        let mut photo = crate::archive::tests::message(CHAT, "photo", 100, false);
        photo.content = crate::model::Content::Image {
            motion: None,
            caption: None,
            media: crate::model::Media {
                album: None,
                mime: "image/jpeg".into(),
                size: 1,
                width: None,
                height: None,
                path: None,
                state: Default::default(),
            },
        };
        worker.store_message(photo, None, None);
        let text = crate::archive::tests::message(CHAT, "text", 300, false);
        worker.store_message(text, None, None);
        let changes = |events: &std::sync::mpsc::Receiver<Event>| -> Vec<String> {
            events
                .try_iter()
                .filter_map(|event| match event {
                    Event::ChatSharedChanged(chat) => Some(chat),
                    _ => None,
                })
                .collect()
        };
        changes(&events);
        worker.remove_chat(CHAT, 200, false);
        assert_eq!(stored(&worker, CHAT), ["text"], "the newer text survives");
        assert_eq!(changes(&events), [CHAT], "the deleted picture is reported");
        worker.remove_chat(CHAT, i64::MAX, false);
        assert!(worker.archive.chat(CHAT).expect("chat").is_none());
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::ChatRemoved { chat } if chat == CHAT)),
            "a full removal closes the panel through ChatRemoved"
        );
    }

    #[test]
    fn a_live_message_older_than_the_deletion_is_dropped() {
        let (mut worker, _events, _, _) = receipt_tests::worker();
        worker.archive.ensure_chat(CHAT, "Somebody").expect("chat");
        worker.remove_chat(CHAT, 200, false);

        let late = crate::archive::tests::message(CHAT, "late", 150, false);
        worker.store_message(late, None, None);
        assert!(worker.archive.chat(CHAT).expect("chat").is_none());

        let fresh = crate::archive::tests::message(CHAT, "fresh", 250, false);
        worker.store_message(fresh, None, None);
        assert_eq!(stored(&worker, CHAT), ["fresh"]);
    }

    #[test]
    fn a_deleted_group_is_no_longer_asked_for_metadata() {
        let (mut worker, _events, _, _) = receipt_tests::worker();
        let group = "1-1@g.us";
        worker.archive.ensure_chat(group, "Group").expect("chat");
        worker.request_group_info(group, false);
        assert_eq!(worker.group_info_queue.len(), 1);

        worker.remove_chat(group, 100, false);
        assert!(worker.group_info_queue.is_empty());
        assert!(!worker.group_info_requested.contains(group));

        // A request already out fails afterwards and schedules a retry; once
        // due, the group is gone and nothing is asked again.
        worker.handle_failed_group(group.to_owned(), false);
        for (due, _) in &mut worker.group_info_retry {
            *due = Instant::now();
        }
        worker.pump_group_info();
        assert!(worker.group_info_queue.is_empty());
        assert!(worker.group_info_retry.is_empty());
    }

    #[tokio::test]
    async fn a_chat_is_deleted_here_only_after_the_phone_deleted_it() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        worker.archive.ensure_chat(CHAT, "Somebody").expect("chat");

        // Without a phone connection nothing is deleted anywhere.
        worker
            .handle_command(Command::DeleteChat(CHAT.into()))
            .await;
        assert!(worker.archive.chat(CHAT).expect("chat").is_some());
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::Error(_)))
        );

        worker
            .handle_command(Command::ChatDeleted {
                chat: CHAT.into(),
                deleted: false,
                through: 200,
            })
            .await;
        assert!(worker.archive.chat(CHAT).expect("chat").is_some());
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::Error(_)))
        );

        worker
            .handle_command(Command::ChatDeleted {
                chat: CHAT.into(),
                deleted: true,
                through: 200,
            })
            .await;
        assert!(worker.archive.chat(CHAT).expect("chat").is_none());
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::ChatRemoved { chat } if chat == CHAT))
        );
    }

    #[tokio::test]
    async fn a_chat_is_cleared_here_only_after_the_phone_cleared_it() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        worker.apply_history(history(CHAT, &[100, 200]), true);

        // Without a phone connection nothing is cleared anywhere.
        worker.handle_command(Command::ClearChat(CHAT.into())).await;
        assert_eq!(stored(&worker, CHAT), ["m100", "m200"]);
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::Error(_)))
        );

        worker
            .handle_command(Command::ChatCleared {
                chat: CHAT.into(),
                cleared: false,
                through: 200,
            })
            .await;
        assert_eq!(stored(&worker, CHAT), ["m100", "m200"]);
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::Error(_)))
        );

        worker
            .handle_command(Command::ChatCleared {
                chat: CHAT.into(),
                cleared: true,
                through: 200,
            })
            .await;
        // The chat stays listed; only its messages go.
        assert!(worker.archive.chat(CHAT).expect("chat").is_some());
        assert!(stored(&worker, CHAT).is_empty());
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::ChatCleared { chat, .. } if chat == CHAT))
        );
    }

    /// A boundary that cannot be read is not `now`: clearing the phone through
    /// a guessed time would leave the two sides apart while the dialog said
    /// they matched. An archive with no messages still has one.
    #[test]
    fn a_boundary_that_cannot_be_read_is_not_guessed() {
        assert_eq!(
            clear_boundary(Err(rusqlite::Error::QueryReturnedNoRows)),
            None,
            "no boundary means nothing is cleared anywhere"
        );
        let empty: Vec<Message> = Vec::new();
        assert!(
            clear_boundary(Ok(empty)).is_some(),
            "an empty archive clears through now"
        );
    }

    #[tokio::test]
    async fn a_late_star_event_does_not_cancel_the_inflight_request() {
        let (mut worker, _events, _, _) = receipt_tests::worker();
        const CHAT: &str = "1@s.whatsapp.net";
        worker.archive.ensure_chat(CHAT, "Ada").unwrap();
        let now = whatsapp_rust::wacore::time::now_utc();
        worker
            .archive
            .star(CHAT, "m1", now.as_secs() + 10_000)
            .unwrap();
        worker.star_generation.insert((CHAT.into(), "m1".into()), 3);
        let stale = wa_events::StarUpdate::builder()
            .chat_jid(CHAT.parse().unwrap())
            .message_id("m1".into())
            .from_me(false)
            .timestamp(now)
            .from_full_sync(false)
            .action(Box::new({
                let mut action = wa::sync_action_value::StarAction::default();
                action.starred = Some(false);
                action
            }))
            .build();
        worker.star_update(&stale);
        assert_eq!(
            worker
                .star_generation
                .get(&(CHAT.into(), "m1".into()))
                .copied(),
            Some(3)
        );
        assert!(worker.archive.starred_ids(CHAT).unwrap().contains("m1"));
    }

    #[tokio::test]
    async fn a_star_answer_from_the_previous_account_does_not_write() {
        let (mut worker, _events, _, _) = receipt_tests::worker();
        const CHAT: &str = "1@s.whatsapp.net";
        worker.archive.ensure_chat(CHAT, "Ada").unwrap();
        // The request that is about to answer belongs to the account that
        // left. The next account starts its own generations at one, so the
        // generation alone cannot tell the two apart.
        worker.star_session = 0;
        worker.star_generation.insert((CHAT.into(), "m1".into()), 1);
        worker.star_session = 1;
        worker
            .handle_command(Command::Starred {
                chat: CHAT.into(),
                message: "m1".into(),
                starred: true,
                generation: 1,
                session: 0,
                result: Ok(()),
            })
            .await;
        assert!(worker.archive.starred_ids(CHAT).unwrap().is_empty());
    }

    /// The same for a pin: an answer that outlives a logout belongs to the
    /// account that left.
    #[tokio::test]
    async fn a_pin_answer_from_the_previous_account_does_not_write() {
        let (mut worker, _events, _, _) = receipt_tests::worker();
        const CHAT: &str = "1@s.whatsapp.net";
        worker.archive.ensure_chat(CHAT, "Ada").unwrap();
        worker
            .archive
            .insert_message(
                &crate::archive::tests::message(CHAT, "m1", 100, false),
                None,
            )
            .unwrap();
        worker.star_session = 1;
        worker.pin_generation.insert((CHAT.into(), "m1".into()), 1);
        worker
            .handle_command(Command::MessagePinned {
                chat: CHAT.into(),
                message: "m1".into(),
                pinned: true,
                at: 100,
                generation: 1,
                session: 0,
                expires_at: i64::MAX,
                result: Ok(()),
            })
            .await;
        assert!(worker.archive.pinned_ids(CHAT, 200).unwrap().is_empty());
    }
}

#[cfg(test)]
mod missing_attachment_tests {
    use super::*;

    fn stored(worker: &Worker, path: &Path) -> Message {
        let mut row = receipt_tests::own_message("file", 100);
        row.edited = true;
        let mut attachment = media(None, None, None, None);
        attachment.path = Some(path.to_owned());
        row.content = Content::Image {
            motion: None,
            caption: None,
            media: attachment,
        };
        worker.archive.insert_message(&row, Some(b"keys")).unwrap();
        row
    }

    fn path_of(worker: &Worker, row: &Message) -> Option<PathBuf> {
        let row = worker.archive.message(&row.chat, &row.id).unwrap().unwrap();
        row.content.media().unwrap().path.clone()
    }

    #[test]
    fn a_failed_open_gives_the_message_its_download_back() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        worker.privacy_ready = true;
        let cache = worker.dirs.media_cache_dir();
        std::fs::create_dir_all(&cache).unwrap();
        let gone = cache.join("gone.jpg");
        let row = stored(&worker, &gone);
        worker.attachment_missing(&row.chat, &row.id, None, &gone);
        assert_eq!(path_of(&worker, &row), None);
        let kept = worker.archive.message(&row.chat, &row.id).unwrap().unwrap();
        assert!(kept.edited, "the rest of the message stays");
        assert_eq!(
            worker.archive.raw(&row.chat, &row.id).unwrap().as_deref(),
            Some(b"keys".as_slice()),
            "and the keys to fetch it again"
        );
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::MessageUpdated(_)))
        );
    }

    #[test]
    fn a_failed_open_repoints_a_moved_file() {
        let (mut worker, _, _, _) = receipt_tests::worker();
        worker.privacy_ready = true;
        let cache = worker.dirs.media_cache_dir();
        std::fs::create_dir_all(&cache).unwrap();
        let copy = cache.join("moved.jpg");
        std::fs::write(&copy, b"jpeg").unwrap();
        let gone = cache.join("old").join("moved.jpg");
        let row = stored(&worker, &gone);
        worker.attachment_missing(&row.chat, &row.id, None, &gone);
        assert_eq!(path_of(&worker, &row), Some(copy));
    }

    #[test]
    fn only_the_file_still_named_and_really_gone_counts() {
        let (mut worker, _, _, _) = receipt_tests::worker();
        worker.privacy_ready = true;
        let cache = worker.dirs.media_cache_dir();
        std::fs::create_dir_all(&cache).unwrap();
        let newer = cache.join("newer.jpg");
        std::fs::write(&newer, b"jpeg").unwrap();
        let row = stored(&worker, &newer);
        worker.attachment_missing(&row.chat, &row.id, None, &newer);
        assert_eq!(path_of(&worker, &row).as_ref(), Some(&newer), "it exists");
        let other = cache.join("other.jpg");
        worker.attachment_missing(&row.chat, &row.id, None, &other);
        assert_eq!(path_of(&worker, &row), Some(newer), "another file");
    }
}

#[cfg(test)]
mod send_order_tests {
    use super::*;
    use tokio::sync::oneshot::error::TryRecvError;

    #[test]
    fn attachments_to_one_chat_go_out_one_after_another() {
        let (mut worker, _, _, _) = receipt_tests::worker();
        let chat: ChatId = "1@s.whatsapp.net".into();
        let (first_waits, first) = worker.send_turn(&chat);
        assert!(first_waits.is_none());
        let (second_waits, _second) = worker.send_turn(&chat);
        let mut second_waits = second_waits.expect("the second waits for the first");
        assert!(matches!(second_waits.try_recv(), Err(TryRecvError::Empty)));
        let (other_waits, _) = worker.send_turn(&"2@s.whatsapp.net".into());
        assert!(other_waits.is_none(), "another chat does not wait");
        first.done.send(()).unwrap();
        assert!(second_waits.try_recv().is_ok());
    }

    #[test]
    fn an_attachment_that_cannot_go_out_lets_the_next_one_go() {
        let (mut worker, _, _, _) = receipt_tests::worker();
        let chat: ChatId = "1@s.whatsapp.net".into();
        let (_, turn) = worker.send_turn(&chat);
        let (next, _) = worker.send_turn(&chat);
        let mut next = next.unwrap();
        let row = crate::archive::tests::message(&chat, "attachment", 100, true);
        // The test worker has no client, so `outbound` gives up and drops `done`.
        worker.outbound(chat, row, Vec::new(), Some(turn));
        assert!(matches!(next.try_recv(), Err(TryRecvError::Closed)));
    }

    /// The race: the upload finished and its `Command::Outbound` is queued
    /// when the reader clicks. The strip has left, so the queued message must
    /// not be archived or sent, and the next attachment still gets its turn.
    #[test]
    fn a_cancel_beats_an_outbound_already_queued() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        let chat: ChatId = "1@s.whatsapp.net".into();
        let (_, turn) = worker.send_turn(&chat);
        let (next, _) = worker.send_turn(&chat);
        let mut next = next.unwrap();
        assert!(turn.gate.cancel(), "nothing has committed the send yet");
        let cache = worker.dirs.media_cache_dir();
        std::fs::create_dir_all(&cache).unwrap();
        let cached = cache.join("synthetic-upload.jpg");
        std::fs::write(&cached, b"jpeg").unwrap();
        let mut row = crate::archive::tests::message(&chat, "attachment", 100, true);
        let mut attachment = media(None, None, None, None);
        attachment.path = Some(cached.clone());
        row.content = Content::Image {
            motion: None,
            caption: None,
            media: attachment,
        };
        worker.outbound(chat.clone(), row, Vec::new(), Some(turn));
        assert!(matches!(next.try_recv(), Err(TryRecvError::Closed)));
        assert!(
            worker
                .archive
                .message(&chat, "attachment")
                .unwrap()
                .is_none(),
            "a cancelled attachment is never filed"
        );
        assert!(!cached.exists(), "and its cached copy goes with it");
        assert!(
            events.try_iter().next().is_none(),
            "and nothing is reported"
        );
    }

    /// The other order: once the worker has committed, a cancel fails, so the
    /// window keeps the strip until the send ends instead of claiming a stop.
    #[test]
    fn a_cancel_after_the_commitment_changes_nothing() {
        let (mut worker, _, _, _) = receipt_tests::worker();
        let chat: ChatId = "1@s.whatsapp.net".into();
        let (_, turn) = worker.send_turn(&chat);
        let gate = turn.gate.clone();
        let row = crate::archive::tests::message(&chat, "attachment", 100, true);
        worker.outbound(chat, row, Vec::new(), Some(turn));
        assert!(!gate.cancel());
        assert!(!gate.is_cancelled());
    }

    #[test]
    fn an_attachment_staged_before_a_sign_out_is_dropped() {
        let (mut worker, events, _, _) = receipt_tests::worker();
        let chat: ChatId = "1@s.whatsapp.net".into();
        let (_, turn) = worker.send_turn(&chat);
        let (next, _) = worker.send_turn(&chat);
        let mut next = next.unwrap();
        worker.privacy_generation = worker.privacy_generation.wrapping_add(1);
        let row = crate::archive::tests::message(&chat, "attachment", 100, true);
        worker.outbound(chat.clone(), row, Vec::new(), Some(turn));
        assert!(matches!(next.try_recv(), Err(TryRecvError::Closed)));
        // Dropped before the connection is looked at, so nothing is reported.
        assert!(
            !events
                .try_iter()
                .any(|event| matches!(event, Event::Error(_)))
        );
        assert!(
            worker
                .archive
                .message(&chat, "attachment")
                .unwrap()
                .is_none()
        );
    }
}

#[cfg(test)]
mod saved_download_tests {
    use super::*;
    use crate::model::{InteractiveCard, MediaState, Motion};

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Target {
        Document,
        Carousel,
        Motion,
    }

    /// Synthetic completion targets exercise the shared callback and the separate clip callback.
    fn fixture(target: Target) -> Message {
        let mut message = receipt_tests::own_message("saved-file", 100);
        message.edited = true;
        let media = Media {
            mime: "application/octet-stream".into(),
            size: 7,
            width: None,
            height: None,
            album: None,
            path: None,
            state: MediaState::Idle,
        };
        message.content = match target {
            Target::Document => Content::Document {
                media,
                file_name: "fixture.bin".into(),
                caption: None,
                pages: None,
            },
            Target::Carousel => Content::Interactive {
                text: "Fixture".into(),
                card: Some(Box::new(InteractiveCard {
                    carousel: vec![InteractiveCard {
                        image: Some(media),
                        ..Default::default()
                    }],
                    ..Default::default()
                })),
            },
            Target::Motion => Content::Image {
                caption: None,
                media,
                motion: Some(Motion::default()),
            },
        };
        message
    }

    /// Completes through production routing, without any connection to WhatsApp.
    async fn finish(worker: &mut Worker, target: Target, result: Result<PathBuf, String>) {
        let message = fixture(target);
        if target == Target::Motion {
            worker
                .handle_command(Command::MotionDownloaded {
                    chat: message.chat,
                    id: message.id,
                    result,
                })
                .await;
        } else {
            worker.downloaded(
                message.chat,
                message.id,
                (target == Target::Carousel).then_some(0),
                result,
            );
        }
    }

    /// Returns the durable path of the exact attachment slot under test.
    fn stored_path(message: &Message, target: Target) -> Option<&Path> {
        match (&message.content, target) {
            (
                Content::Image {
                    motion: Some(motion),
                    ..
                },
                Target::Motion,
            ) => motion.path.as_deref(),
            (
                Content::Interactive {
                    card: Some(card), ..
                },
                Target::Carousel,
            ) => card.carousel.first()?.image.as_ref()?.path.as_deref(),
            (_, Target::Document) => message.content.media()?.path.as_deref(),
            _ => None,
        }
    }

    /// Extracts the existing interface completion event, not a test-only success signal.
    fn outcome(events: &std::sync::mpsc::Receiver<Event>) -> Result<PathBuf, String> {
        events
            .try_iter()
            .find_map(|event| match event {
                Event::Media { result, .. } | Event::Motion { result, .. } => Some(result),
                _ => None,
            })
            .expect("a completion event")
    }

    /// A write refusal is a failure; the verified bytes, edit and original keys survive.
    #[tokio::test]
    async fn completion_waits_for_the_archive_and_preserves_the_downloaded_file() {
        for target in [Target::Document, Target::Carousel, Target::Motion] {
            let (mut worker, events, _, _) = receipt_tests::worker();
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), b"fixture").unwrap();
            let message = fixture(target);
            worker
                .archive
                .insert_message(&message, Some(b"synthetic download keys"))
                .unwrap();
            crate::archive::tests::set_derived_update_failure(&worker.archive, true);
            finish(&mut worker, target, Err("fixture transfer failure".into())).await;
            assert_eq!(outcome(&events).unwrap_err(), "fixture transfer failure");
            if target != Target::Motion {
                worker.downloads.insert((
                    message.chat.clone(),
                    message.id.clone(),
                    (target == Target::Carousel).then_some(0),
                ));
            }
            finish(&mut worker, target, Ok(file.path().to_owned())).await;
            assert!(outcome(&events).unwrap_err().contains("file has been kept"));
            assert!(
                worker.downloads.is_empty(),
                "failed persistence releases the active transfer"
            );
            assert!(
                stored_path(
                    &worker
                        .archive
                        .message(&message.chat, &message.id)
                        .unwrap()
                        .unwrap(),
                    target
                )
                .is_none()
            );
            assert_eq!(std::fs::read(file.path()).unwrap(), b"fixture");
            crate::archive::tests::set_derived_update_failure(&worker.archive, false);
            finish(&mut worker, target, Ok(file.path().to_owned())).await;
            assert_eq!(outcome(&events).unwrap(), file.path());
            let stored = worker
                .archive
                .message(&message.chat, &message.id)
                .unwrap()
                .unwrap();
            assert_eq!(stored_path(&stored, target), Some(file.path()));
            assert!(stored.edited);
            assert_eq!(
                worker
                    .archive
                    .raw(&message.chat, &message.id)
                    .unwrap()
                    .as_deref(),
                Some(b"synthetic download keys".as_slice())
            );
        }
    }

    /// A late completion cannot claim success for a deleted or replaced attachment.
    #[tokio::test]
    async fn missing_and_replaced_rows_cannot_report_a_saved_download() {
        for target in [Target::Document, Target::Carousel, Target::Motion] {
            let (mut worker, events, _, _) = receipt_tests::worker();
            let file = tempfile::NamedTempFile::new().unwrap();
            finish(&mut worker, target, Ok(file.path().to_owned())).await;
            assert!(outcome(&events).is_err());
            let mut message = fixture(target);
            assert!(
                worker
                    .archive
                    .message(&message.chat, &message.id)
                    .unwrap()
                    .is_none()
            );
            message.content = Content::text("Replacement fixture");
            worker.archive.insert_message(&message, None).unwrap();
            finish(&mut worker, target, Ok(file.path().to_owned())).await;
            assert!(outcome(&events).is_err());
            assert_eq!(
                worker
                    .archive
                    .message(&message.chat, &message.id)
                    .unwrap()
                    .unwrap()
                    .content,
                message.content
            );
            assert!(file.path().is_file());
        }
    }

    /// A storage error does not enter the picker's retry/re-upload path or refill the same file.
    #[tokio::test]
    async fn picker_storage_failure_does_not_retry_the_network_download() {
        let (mut worker, events, mut commands, _) = receipt_tests::worker();
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut message = fixture(Target::Document);
        message.content = Content::Sticker {
            media: message.content.media().unwrap().clone(),
            animated: false,
            audio: None,
        };
        worker.archive.insert_message(&message, None).unwrap();
        let key = (message.chat.clone(), message.id.clone());
        worker.sticker_downloads.insert(key.clone());
        worker.sticker_clicked.insert(key.clone());
        worker
            .downloads
            .insert((message.chat.clone(), message.id.clone(), None));
        crate::archive::tests::set_derived_update_failure(&worker.archive, true);
        finish(&mut worker, Target::Document, Ok(file.path().to_owned())).await;
        assert!(outcome(&events).is_err());
        assert!(worker.sticker_download_failed.contains(&key));
        assert!(!worker.sticker_retried.contains(&key));
        assert!(worker.downloads.is_empty() && worker.sticker_downloads.is_empty());
        assert!(commands.try_recv().is_err());
        assert!(file.path().is_file());
    }
}
