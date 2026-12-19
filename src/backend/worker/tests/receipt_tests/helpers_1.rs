use super::*;


pub(in crate::backend::worker) const ME: &str = "15550001111@s.whatsapp.net";
pub(in crate::backend::worker) const PEER: &str = "4917663430455@s.whatsapp.net";
pub(in crate::backend::worker) const PEER_LID: &str = "167650256810092@lid";

#[tokio::test]
async fn empty_group_metadata_preserves_titles_and_retries_with_backoff() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let chat = "fixture@g.us";
    worker.archive.ensure_chat(chat, "Weekend plans").unwrap();
    worker
        .handle_command(Command::GroupInfo {
            chat: chat.into(),
            name: Some(String::new()),
            description: String::new(),
            description_generation: 0,
            request_generation: 0,
            participants: vec![PEER.into()],
            read_only: false,
            ephemeral_expiration: None,
            ephemeral_setting_timestamp: None,
            leave_generation: 0,
            info_locked: false,
            admin: false,
            subject_generation: 0,
            settings: Default::default(),
            settings_generation: 0,
        })
        .await;
    assert_eq!(
        worker.archive.chat(chat).unwrap().unwrap().name,
        "Weekend plans"
    );
    assert_eq!(worker.group_info_retry.len(), 1);
    worker.request_group_info(chat, false);
    assert!(
        worker.group_info_queue.is_empty(),
        "incoming traffic must respect backoff"
    );
    worker
        .handle_command(Command::GroupInfo {
            chat: chat.into(),
            name: Some("Current title".into()),
            description: String::new(),
            description_generation: 0,
            request_generation: 0,
            participants: vec![PEER.into()],
            read_only: false,
            ephemeral_expiration: None,
            ephemeral_setting_timestamp: None,
            leave_generation: 0,
            info_locked: false,
            admin: false,
            subject_generation: 0,
            settings: Default::default(),
            settings_generation: 0,
        })
        .await;
    assert_eq!(
        worker.archive.chat(chat).unwrap().unwrap().name,
        "Current title"
    );
    assert!(worker.group_info_retry.is_empty());
}

#[tokio::test]
async fn a_stale_metadata_snapshot_cannot_undo_a_leave() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let chat = "fixture@g.us";
    worker.archive.ensure_chat(chat, "Weekend plans").unwrap();
    worker.me_pn = Some(ME.into());
    worker.archive.set_left(chat, true).unwrap();
    // The leave was confirmed after this request went out, so the answer
    // still lists us and must not resurrect the chat.
    worker.leave_generation.insert(chat.into(), 1);
    worker
        .handle_command(Command::GroupInfo {
            chat: chat.into(),
            name: Some("Weekend plans".into()),
            description: String::new(),
            description_generation: 0,
            request_generation: 0,
            participants: vec![PEER.into(), ME.into()],
            read_only: false,
            ephemeral_expiration: None,
            ephemeral_setting_timestamp: None,
            leave_generation: 0,
            info_locked: false,
            admin: false,
            subject_generation: 0,
            settings: Default::default(),
            settings_generation: 0,
        })
        .await;
    assert!(
        worker.archive.chat(chat).unwrap().unwrap().left,
        "the stale snapshot is ignored"
    );
    // A snapshot asked for after the leave is the phone's current word, so
    // it clears the leave when it lists us again.
    worker
        .handle_command(Command::GroupInfo {
            chat: chat.into(),
            name: Some("Weekend plans".into()),
            description: String::new(),
            description_generation: 0,
            request_generation: 0,
            participants: vec![PEER.into(), ME.into()],
            read_only: false,
            ephemeral_expiration: None,
            ephemeral_setting_timestamp: None,
            leave_generation: 1,
            info_locked: false,
            admin: false,
            subject_generation: 0,
            settings: Default::default(),
            settings_generation: 0,
        })
        .await;
    assert!(
        !worker.archive.chat(chat).unwrap().unwrap().left,
        "being listed again means we are back in"
    );
}

/// The metadata says who may edit the group's info, and a group whose
/// archive predates that is asked once more even when its name and
/// members are known.
#[tokio::test]
async fn group_metadata_records_who_may_edit_its_info() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let chat = "fixture@g.us";
    worker.archive.ensure_chat(chat, "Weekend plans").unwrap();
    worker
        .archive
        .set_group_info(chat, Some("Weekend plans"), &[PEER.into()], false)
        .unwrap();
    worker.request_group_info(chat, false);
    assert_eq!(
        worker.group_info_queue.pop_front().as_deref(),
        Some(chat),
        "the edit rights are not known yet"
    );
    worker.group_info_requested.clear();
    worker
        .handle_command(Command::GroupInfo {
            chat: chat.into(),
            name: Some("Weekend plans".into()),
            description: String::new(),
            description_generation: 0,
            request_generation: 0,
            participants: vec![PEER.into(), ME.into()],
            read_only: false,
            ephemeral_expiration: None,
            ephemeral_setting_timestamp: None,
            leave_generation: 0,
            info_locked: true,
            admin: true,
            subject_generation: 0,
            settings: Default::default(),
            settings_generation: 0,
        })
        .await;
    let row = worker.archive.chat(chat).unwrap().unwrap();
    assert_eq!(row.info_locked, Some(true));
    assert!(row.admin);
    assert!(row.can_edit_info());
    worker.request_group_info(chat, false);
    assert!(worker.group_info_queue.is_empty(), "nothing left to ask");
}

/// WhatsApp's lock and unlock notices change who may edit at once.
#[tokio::test]
async fn group_lock_notices_apply_before_the_refresh() {
    use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction;
    let (mut worker, _events, _inbox, _wa) = worker();
    let group = "123-456@g.us";
    worker.archive.ensure_chat(group, "Weekend plans").unwrap();
    worker
        .archive
        .set_group_rights(group, false, false)
        .unwrap();
    for (action, expected) in [
        (GroupNotificationAction::locked().build(), Some(true)),
        (GroupNotificationAction::Unlocked, Some(false)),
    ] {
        let update = wa_events::GroupUpdate::builder()
            .group_jid(group.parse().unwrap())
            .timestamp(whatsapp_rust::wacore::time::from_secs(100).unwrap())
            .is_lid_addressing_mode(false)
            .action(Box::new(action))
            .build();
        worker
            .handle_wa_event(Arc::new(wa_events::Event::GroupUpdate(update)))
            .await;
        assert_eq!(
            worker.archive.chat(group).unwrap().unwrap().info_locked,
            expected
        );
        assert_eq!(
            worker.group_info_queue.front().map(String::as_str),
            Some(group),
            "the metadata is refreshed too"
        );
    }
}

/// A group created on the phone gets a chat row before its first message.
#[tokio::test]
async fn created_group_notice_files_the_chat() {
    use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction;
    use whatsapp_rust::wacore_binary::Node;
    let (mut worker, _events, _inbox, _wa) = worker();
    let group = "123-789@g.us";
    assert!(worker.archive.chat(group).unwrap().is_none());
    let update = wa_events::GroupUpdate::builder()
        .group_jid(group.parse().unwrap())
        .timestamp(whatsapp_rust::wacore::time::from_secs(100).unwrap())
        .is_lid_addressing_mode(false)
        .action(Box::new(
            GroupNotificationAction::create()
                .raw(Node::default())
                .build(),
        ))
        .build();
    worker
        .handle_wa_event(Arc::new(wa_events::Event::GroupUpdate(update)))
        .await;
    let chat = worker.archive.chat(group).unwrap().unwrap();
    assert_eq!(chat.last_activity, 100, "dated by the notice, not last");
    assert_eq!(
        worker.group_info_queue.front().map(String::as_str),
        Some(group)
    );
}

/// A create notice never brings back a group deleted after it, nor
/// moves an existing chat's activity back in time.
#[tokio::test]
async fn created_group_notice_respects_removal_and_newer_activity() {
    use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction;
    use whatsapp_rust::wacore_binary::Node;
    let notice = |group: &str, at: i64| {
        wa_events::Event::GroupUpdate(
            wa_events::GroupUpdate::builder()
                .group_jid(group.parse().unwrap())
                .timestamp(whatsapp_rust::wacore::time::from_secs(at).unwrap())
                .is_lid_addressing_mode(false)
                .action(Box::new(
                    GroupNotificationAction::create()
                        .raw(Node::default())
                        .build(),
                ))
                .build(),
        )
    };
    let (mut worker, _events, _inbox, _wa) = worker();

    let deleted = "123-111@g.us";
    worker.archive.ensure_chat(deleted, "Deleted").unwrap();
    worker
        .archive
        .remove_chat_through(deleted, 200, true)
        .unwrap();
    assert!(worker.archive.chat(deleted).unwrap().is_none());
    worker.handle_wa_event(Arc::new(notice(deleted, 150))).await;
    assert!(
        worker.archive.chat(deleted).unwrap().is_none(),
        "a notice older than the deletion does not refile the chat"
    );

    let active = "123-222@g.us";
    worker.archive.ensure_chat(active, "Active").unwrap();
    worker.archive.touch_activity(active, 500).unwrap();
    worker.handle_wa_event(Arc::new(notice(active, 300))).await;
    assert_eq!(
        worker.archive.chat(active).unwrap().unwrap().last_activity,
        500,
        "an older notice never moves activity back"
    );
}

#[tokio::test]
async fn group_description_metadata_reaches_ui_without_repeated_queries() {
    let (mut worker, events, _inbox, _wa) = worker();
    let group = "fixture@g.us";
    worker.archive.ensure_chat(group, "Fixture").unwrap();
    for (description, expected) in [
        ("First line 🦀\nSecond line", "First line 🦀\nSecond line"),
        (" \n\t", ""),
    ] {
        worker
            .handle_command(Command::GroupInfo {
                chat: group.into(),
                name: Some("Fixture".into()),
                description: description.into(),
                description_generation: 0,
                request_generation: 0,
                participants: vec![PEER.into()],
                read_only: false,
                ephemeral_expiration: None,
                ephemeral_setting_timestamp: None,
                leave_generation: 0,
                info_locked: false,
                admin: false,
                subject_generation: 0,
                settings: Default::default(),
                settings_generation: 0,
            })
            .await;
        assert!(events.try_iter().any(|event| matches!(event,
            Event::ChatUpdated(row) if row.id == group && row.group_description.as_deref() == Some(expected)
        )));
        // A fresh worker's request set is empty too: the archive alone
        // must distinguish an absent description from an unknown one.
        worker.group_info_requested.clear();
        worker.request_group_info(group, false);
        assert!(worker.group_info_queue.is_empty());
    }
}

#[tokio::test]
async fn group_description_notices_change_and_remove_before_the_refresh() {
    use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction;
    let (mut worker, events, _inbox, _wa) = worker();
    let group = "fixture@g.us";
    for description in [
        Some("First description"),
        Some("Updated 🦀\nSecond line"),
        None,
    ] {
        let update = wa_events::GroupUpdate::builder()
            .group_jid(group.parse().unwrap())
            .timestamp(whatsapp_rust::wacore::time::from_secs(100).unwrap())
            .is_lid_addressing_mode(false)
            .action(Box::new(
                GroupNotificationAction::description()
                    .id("fixture-description".into())
                    .maybe_description(description.map(str::to_owned))
                    .build(),
            ))
            .build();
        worker
            .handle_wa_event(Arc::new(wa_events::Event::GroupUpdate(update)))
            .await;
        let expected = description.unwrap_or_default();
        assert_eq!(
            worker
                .archive
                .chat(group)
                .unwrap()
                .unwrap()
                .group_description
                .as_deref(),
            Some(expected)
        );
        assert!(events.try_iter().any(|event| matches!(event,
            Event::ChatUpdated(row) if row.group_description.as_deref() == Some(expected)
        )));
        assert_eq!(
            worker.group_info_queue.front().map(String::as_str),
            Some(group)
        );
    }
}

#[tokio::test]
async fn group_description_notice_survives_an_earlier_metadata_answer() {
    use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction;
    let (mut worker, _events, _inbox, _wa) = worker();
    let group = "fixture@g.us";
    worker.archive.ensure_chat(group, "Fixture").unwrap();
    let update = wa_events::GroupUpdate::builder()
        .group_jid(group.parse().unwrap())
        .timestamp(whatsapp_rust::wacore::time::from_secs(100).unwrap())
        .is_lid_addressing_mode(false)
        .action(Box::new(
            GroupNotificationAction::description()
                .id("fixture-description".into())
                .maybe_description(Some("New description".into()))
                .build(),
        ))
        .build();
    worker
        .handle_wa_event(Arc::new(wa_events::Event::GroupUpdate(update)))
        .await;
    worker
        .handle_command(Command::GroupInfo {
            chat: group.into(),
            name: Some("Fixture".into()),
            description: "Old description".into(),
            description_generation: 0,
            request_generation: worker
                .group_info_generation
                .get(group)
                .copied()
                .unwrap_or(0),
            participants: vec![PEER.into()],
            read_only: false,
            ephemeral_expiration: None,
            ephemeral_setting_timestamp: None,
            leave_generation: 0,
            info_locked: false,
            admin: false,
            subject_generation: 0,
            settings: Default::default(),
            settings_generation: 0,
        })
        .await;
    assert_eq!(
        worker
            .archive
            .chat(group)
            .unwrap()
            .unwrap()
            .group_description
            .as_deref(),
        Some("New description")
    );
}

#[tokio::test]
async fn group_description_cache_survives_failed_metadata_refreshes() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let group = "fixture@g.us";
    worker.archive.ensure_chat(group, "Fixture").unwrap();
    worker
        .archive
        .set_group_description(group, "Cached description")
        .unwrap();
    worker
        .handle_command(Command::GroupInfoFailed {
            chat: group.into(),
            permanent: false,
            request_generation: 0,
        })
        .await;
    assert_eq!(
        worker
            .archive
            .chat(group)
            .unwrap()
            .unwrap()
            .group_description
            .as_deref(),
        Some("Cached description")
    );
    assert_eq!(worker.group_info_retry.len(), 1);
}

#[tokio::test]
async fn superseded_group_metadata_replies_cannot_overwrite_description() {
    for newer_first in [true, false] {
        let (mut worker, events, _inbox, _wa) = worker();
        let group = "fixture@g.us";
        worker.archive.ensure_chat(group, "Fixture").unwrap();
        worker
            .archive
            .set_group_description(group, "Cached description")
            .unwrap();
        let snapshot = |request_generation, description: &str| Command::GroupInfo {
            chat: group.into(),
            request_generation,
            name: Some("Fixture".into()),
            description: description.into(),
            description_generation: 0,
            participants: vec![PEER.into()],
            read_only: false,
            ephemeral_expiration: None,
            ephemeral_setting_timestamp: None,
            leave_generation: 0,
            info_locked: false,
            admin: false,
            subject_generation: 0,
            settings: Default::default(),
            settings_generation: 0,
        };
        worker.request_group_info(group, true);
        let older = snapshot(
            worker
                .group_info_generation
                .get(group)
                .copied()
                .unwrap_or(0),
            "Old description",
        );
        worker.request_group_info(group, true);
        let newer = snapshot(
            worker
                .group_info_generation
                .get(group)
                .copied()
                .unwrap_or(0),
            "New description",
        );
        if newer_first {
            worker.handle_command(newer).await;
            events.try_iter().for_each(drop);
            worker.handle_command(older).await;
        } else {
            worker.handle_command(older).await;
            assert_eq!(
                worker
                    .archive
                    .chat(group)
                    .unwrap()
                    .unwrap()
                    .group_description
                    .as_deref(),
                Some("Cached description")
            );
            assert!(
                events.try_iter().next().is_none(),
                "a superseded reply must not reach the UI"
            );
            worker.handle_command(newer).await;
        }
        assert_eq!(
            worker
                .archive
                .chat(group)
                .unwrap()
                .unwrap()
                .group_description
                .as_deref(),
            Some("New description")
        );
        if newer_first {
            assert!(
                events.try_iter().next().is_none(),
                "a superseded reply must not reach the UI"
            );
        } else {
            assert!(events.try_iter().any(|event| matches!(event,
                Event::ChatUpdated(row) if row.group_description.as_deref() == Some("New description")
            )));
        }
    }
}

#[tokio::test]
async fn superseded_group_metadata_failures_cannot_reset_the_new_request() {
    for permanent in [false, true] {
        let (mut worker, _events, _inbox, _wa) = worker();
        let group = "fixture@g.us";
        worker.request_group_info(group, true);
        let older = worker
            .group_info_generation
            .get(group)
            .copied()
            .unwrap_or(0);
        worker.request_group_info(group, true);
        let newer = worker
            .group_info_generation
            .get(group)
            .copied()
            .unwrap_or(0);
        worker
            .handle_command(Command::GroupInfoFailed {
                chat: group.into(),
                request_generation: older,
                permanent,
            })
            .await;
        assert!(worker.group_info_requested.contains(group));
        assert!(
            worker.group_info_retry.is_empty(),
            "only the current operation may schedule a retry"
        );
        assert!(!worker.group_info_tries.contains_key(group));
        worker
            .handle_command(Command::GroupInfoFailed {
                chat: group.into(),
                request_generation: newer,
                permanent: false,
            })
            .await;
        assert_eq!(worker.group_info_retry.len(), 1);
    }
}

pub(in crate::backend::worker) fn errors(events: &std::sync::mpsc::Receiver<Event>) -> Vec<String> {
    events
        .try_iter()
        .filter_map(|event| match event {
            Event::Error(message) => Some(message),
            Event::GroupSaving { .. } | Event::TimerSaving { .. } => Some("saving".into()),
            _ => None,
        })
        .collect()
}

/// A rename or photo change goes out only when we may make it, with a
/// name WhatsApp accepts; empty or unchanged names do nothing at all.
#[tokio::test]
async fn a_group_description_is_filed_once_whatsapp_accepts_it() {
    let (mut worker, events, _inbox, _wa) = worker();
    let chat = "fixture@g.us";
    worker.archive.ensure_chat(chat, "Weekend plans").unwrap();
    worker.archive.set_group_rights(chat, false, false).unwrap();
    worker.archive.set_group_description(chat, "Old").unwrap();
    let edit = |description: &str| Command::SetGroupDescription {
        chat: chat.into(),
        description: description.into(),
    };
    // The same text asks nothing of WhatsApp.
    worker.handle_command(edit(" Old ")).await;
    assert!(errors(&events).is_empty());
    worker
        .handle_command(edit(&"x".repeat(crate::model::GROUP_DESCRIPTION_LIMIT + 1)))
        .await;
    assert_eq!(errors(&events).len(), 1, "too long");
    let generation = |worker: &Worker| worker.description_generation.get(chat).copied();
    let stored = |worker: &Worker| {
        worker
            .archive
            .chat(chat)
            .unwrap()
            .unwrap()
            .group_description
    };
    worker
        .handle_command(Command::GroupEdited {
            chat: chat.into(),
            edit: GroupEdit::Description("New".into()),
            session: worker.account_session,
            result: Err("refused".into()),
        })
        .await;
    assert_eq!(stored(&worker).as_deref(), Some("Old"));
    assert_eq!(generation(&worker), None);
    worker
        .handle_command(Command::GroupEdited {
            chat: chat.into(),
            edit: GroupEdit::Description("New".into()),
            session: worker.account_session,
            result: Ok(()),
        })
        .await;
    assert_eq!(stored(&worker).as_deref(), Some("New"));
    assert_eq!(
        generation(&worker),
        Some(1),
        "older metadata cannot undo it"
    );
}

#[tokio::test]
async fn group_edits_check_the_rights_and_the_name_first() {
    let (mut worker, events, _inbox, _wa) = worker();
    let chat = "fixture@g.us";
    worker.archive.ensure_chat(chat, "Weekend plans").unwrap();
    worker.archive.set_group_rights(chat, true, false).unwrap();
    for name in ["", "   ", "Weekend plans", " Weekend plans "] {
        worker
            .handle_command(Command::SetGroupName {
                chat: chat.into(),
                name: name.into(),
            })
            .await;
    }
    assert!(errors(&events).is_empty(), "nothing to change");

    let rename = |name: &str| Command::SetGroupName {
        chat: chat.into(),
        name: name.into(),
    };
    worker.handle_command(rename("Trip")).await;
    worker
        .handle_command(Command::SetGroupPicture {
            chat: chat.into(),
            jpeg: None,
        })
        .await;
    assert_eq!(
        errors(&events),
        vec![GROUP_EDIT_REFUSED.to_owned(), GROUP_EDIT_REFUSED.to_owned()],
        "a locked group is for admins"
    );

    worker.archive.set_group_rights(chat, true, true).unwrap();
    worker
        .handle_command(rename(&"x".repeat(crate::model::GROUP_NAME_LIMIT + 1)))
        .await;
    worker
        .handle_command(rename(&"é".repeat(crate::model::GROUP_NAME_LIMIT)))
        .await;
    let said = errors(&events);
    assert!(said[0].contains("at most 100 characters"), "{said:?}");
    // The longest name passes and only the missing link stops it.
    assert!(said[1].starts_with("Connect to WhatsApp"), "{said:?}");
    assert_eq!(said.len(), 2, "nothing was sent: {said:?}");
    assert_eq!(
        worker.archive.chat(chat).unwrap().unwrap().name,
        "Weekend plans"
    );
}

/// The new name lands once WhatsApp accepts it, and metadata asked for
/// before that cannot bring the old name back; a later snapshot still
/// carries renames made on the phone.
#[tokio::test]
async fn an_accepted_rename_outlives_a_stale_metadata_snapshot() {
    let (mut worker, events, _inbox, _wa) = worker();
    let chat = "fixture@g.us";
    worker.archive.ensure_chat(chat, "Weekend plans").unwrap();
    worker.archive.set_group_rights(chat, false, false).unwrap();
    let snapshot = |name: &str, subject_generation| Command::GroupInfo {
        chat: chat.into(),
        name: Some(name.into()),
        description: String::new(),
        description_generation: 0,
        request_generation: 0,
        participants: vec![PEER.into(), ME.into()],
        read_only: false,
        ephemeral_expiration: None,
        ephemeral_setting_timestamp: None,
        leave_generation: 0,
        info_locked: false,
        admin: false,
        subject_generation,
        settings: Default::default(),
        settings_generation: 0,
    };
    worker
        .handle_command(Command::GroupEdited {
            chat: chat.into(),
            edit: GroupEdit::Name("Trip".into()),
            session: 0,
            result: Ok(()),
        })
        .await;
    let said: Vec<_> = events.try_iter().collect();
    assert!(said.iter().any(|event| matches!(event,
        Event::ChatUpdated(row) if row.name == "Trip")));
    assert!(
        said.iter()
            .any(|event| matches!(event, Event::GroupSaving { saving: false, .. }))
    );
    worker.handle_command(snapshot("Weekend plans", 0)).await;
    assert_eq!(worker.archive.chat(chat).unwrap().unwrap().name, "Trip");
    worker
        .handle_command(snapshot("Renamed on the phone", 1))
        .await;
    assert_eq!(
        worker.archive.chat(chat).unwrap().unwrap().name,
        "Renamed on the phone"
    );
}

/// A refused change keeps the old name, says why, and asks WhatsApp who
/// may edit now; any other failure says what did not happen.
#[tokio::test]
async fn a_refused_group_edit_keeps_the_old_value_and_relearns_the_rights() {
    let (mut worker, events, _inbox, _wa) = worker();
    let chat = "fixture@g.us";
    worker.archive.ensure_chat(chat, "Weekend plans").unwrap();
    worker.archive.set_group_rights(chat, false, false).unwrap();
    worker
        .handle_command(Command::GroupEdited {
            chat: chat.into(),
            edit: GroupEdit::Name("Trip".into()),
            session: 0,
            result: Err("received a server error response: code=403, text='forbidden'".into()),
        })
        .await;
    assert_eq!(
        errors(&events),
        vec!["saving".to_owned(), GROUP_EDIT_REFUSED.to_owned()]
    );
    assert_eq!(
        worker.archive.chat(chat).unwrap().unwrap().name,
        "Weekend plans"
    );
    assert_eq!(
        worker.group_info_queue.front().map(String::as_str),
        Some(chat)
    );

    // A refused timer names the timer, not the group's name and photo,
    // and relearns the rights the same way.
    worker.group_info_queue.clear();
    worker.group_info_requested.clear();
    worker
        .handle_command(Command::GroupEdited {
            chat: chat.into(),
            edit: GroupEdit::Timer(604_800),
            session: 0,
            result: Err("received a server error response: code=403, text='forbidden'".into()),
        })
        .await;
    assert_eq!(
        errors(&events),
        vec![
            "saving".to_owned(),
            "Only admins can change disappearing messages.".to_owned()
        ]
    );
    assert_eq!(
        worker.group_info_queue.front().map(String::as_str),
        Some(chat)
    );

    worker.group_info_queue.clear();
    worker.group_info_requested.clear();
    for (edit, said) in [
        (
            GroupEdit::Name("Trip".into()),
            "Could not rename the group.",
        ),
        (
            GroupEdit::Picture { removed: false },
            "Could not change the group's photo.",
        ),
        (
            GroupEdit::Picture { removed: true },
            "Could not remove the group's photo.",
        ),
        (
            GroupEdit::Timer(604_800),
            "Could not change disappearing messages.",
        ),
    ] {
        worker
            .handle_command(Command::GroupEdited {
                chat: chat.into(),
                edit,
                session: 0,
                result: Err("IQ request timed out".into()),
            })
            .await;
        assert_eq!(errors(&events), vec!["saving".to_owned(), said.to_owned()]);
    }
    assert!(
        worker.group_info_queue.is_empty(),
        "the rights were not the problem"
    );
}

/// A removed group photo clears both cached sizes at once.
#[tokio::test]
async fn a_removed_group_photo_clears_the_pictures() {
    let (mut worker, events, _inbox, _wa) = worker();
    let chat = "fixture@g.us";
    worker
        .handle_command(Command::GroupEdited {
            chat: chat.into(),
            edit: GroupEdit::Picture { removed: true },
            session: 0,
            result: Ok(()),
        })
        .await;
    let cleared: Vec<bool> = events
        .try_iter()
        .filter_map(|event| match event {
            Event::Avatar {
                id,
                full,
                path: None,
            } if id == chat => Some(full),
            _ => None,
        })
        .collect();
    assert_eq!(cleared, vec![false, true]);
}

/// A photo WhatsApp accepted from us shows in both sizes from the bytes
/// we sent, at once, without a lookup the server may still answer with
/// the old picture. One it refused is forgotten.
#[tokio::test]
async fn an_accepted_group_photo_shows_what_was_sent() {
    let (mut worker, events, _inbox, _wa) = worker();
    let chat = "fixture@g.us";
    let jpeg = b"\xff\xd8 new photo".to_vec();
    worker.group_pictures_sent.insert(chat.into(), jpeg.clone());
    worker
        .handle_command(Command::GroupEdited {
            chat: chat.into(),
            edit: GroupEdit::Picture { removed: false },
            session: 0,
            result: Ok(()),
        })
        .await;
    let shown: Vec<(bool, PathBuf)> = events
        .try_iter()
        .filter_map(|event| match event {
            Event::Avatar {
                id,
                full,
                path: Some(path),
            } if id == chat => Some((full, path)),
            _ => None,
        })
        .collect();
    assert_eq!(
        shown.iter().map(|(full, _)| *full).collect::<Vec<_>>(),
        vec![false, true]
    );
    for (_, path) in &shown {
        assert_eq!(std::fs::read(path).unwrap(), jpeg);
    }
    assert!(worker.group_pictures_sent.is_empty());

    worker.group_pictures_sent.insert(chat.into(), jpeg.clone());
    worker
        .handle_command(Command::GroupEdited {
            chat: chat.into(),
            edit: GroupEdit::Picture { removed: false },
            session: 0,
            result: Err("IQ request timed out".into()),
        })
        .await;
    assert!(worker.group_pictures_sent.is_empty());
}

/// Stores a text whose raw protobuf carries `score`, or none at all.
pub(in crate::backend::worker) fn store_forwarded(worker: &Worker, id: &str, score: Option<u32>) {
    let raw = score.map(|score| {
        let mut context = wa::ContextInfo::default();
        context.is_forwarded = Some(true);
        context.forwarding_score = Some(score);
        wa::Message::text_with_context("Forwarded fixture", context).encode_to_vec()
    });
    worker
        .archive
        .insert_message(&own_message(id, 1), raw.as_deref())
        .unwrap();
}

#[tokio::test]
async fn a_batch_over_the_forwarding_limit_is_refused_whole() {
    for (score, recipients) in [(Some(127), 2), (None, 6)] {
        let (mut worker, events, _inbox, _wa) = worker();
        worker.privacy_ready = true;
        store_forwarded(&worker, "source", score);
        let to_chats: Vec<ChatId> = (0..recipients)
            .map(|index| format!("1555000{index:04}@s.whatsapp.net"))
            .collect();
        worker
            .handle_command(Command::Forward {
                from_chat: PEER.into(),
                messages: vec!["source".into()],
                to_chats: to_chats.clone(),
            })
            .await;
        let errors: Vec<String> = events
            .try_iter()
            .filter_map(|event| match event {
                Event::Error(error) => Some(error),
                _ => None,
            })
            .collect();
        let expected = if score.is_some() {
            "Messages forwarded many times can be forwarded to only one chat"
        } else {
            "Messages can be forwarded to up to 5 chats at once"
        };
        assert_eq!(errors, [expected]);
        for chat in &to_chats {
            assert!(worker.archive.messages(chat, None, 10).unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn the_forwarding_limit_is_answered_for_the_dialog() {
    let (mut worker, events, _inbox, _wa) = worker();
    store_forwarded(&worker, "many", Some(127));
    worker
        .handle_command(Command::ForwardLimit {
            from_chat: PEER.into(),
            messages: vec!["many".into()],
        })
        .await;
    assert!(events.try_iter().any(|event| matches!(
        event,
        Event::ForwardLimit { from_chat, messages, limit: 1 }
            if from_chat == PEER && messages == ["many"]
    )));
}

/// A batch belongs to the session that was sending it. The proxy-change
/// reconnect stops the bot and starts another, and every send is its own
/// task, so one can report its tick after the stop, inside the window the
/// connection teardown waits for. Dropping the queue with the session is
/// what keeps that tick from resuming the batch through the one after it.
#[tokio::test]
async fn stopping_the_bot_drops_a_running_forward_batch() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let to_chat = PEER.to_owned();
    let jid = Jid::pn(PEER);
    let mut queue = ForwardQueue::new();
    let running = queue
        .push(vec![
            (
                "a".to_owned(),
                (to_chat.clone(), jid.clone(), wa::Message::default(), None),
            ),
            (
                "b".to_owned(),
                (to_chat.clone(), jid.clone(), wa::Message::default(), None),
            ),
        ])
        .expect("the first job of the batch");
    assert_eq!(running.0, "a");
    worker.forward_queue = Some(queue);
    for id in ["a", "b"] {
        let pending = Message {
            status: Delivery::Pending,
            ..own_message(id, 1)
        };
        worker.store_message(pending, None, None);
    }

    worker.stop_bot().await;

    // Nothing resends a pending message, so the one that never started is
    // failed, visibly; the running one still reports for itself.
    let status = |worker: &Worker, id| {
        worker
            .archive
            .message(PEER, id)
            .expect("read")
            .expect("stored")
            .status
    };
    assert_eq!(status(&worker, "b"), Delivery::Failed);
    assert_eq!(status(&worker, "a"), Delivery::Pending);

    assert!(
        worker.forward_queue.is_none(),
        "the batch goes with the session that was sending it"
    );
    // The stale tick therefore has nothing to advance, whichever job it
    // names: the queue it belonged to is gone.
    worker.advance_serial_forward("a");
    assert!(worker.forward_queue.is_none());
}

pub(in crate::backend::worker) fn worker() -> (
    Worker,
    std::sync::mpsc::Receiver<Event>,
    mpsc::UnboundedReceiver<Command>,
    mpsc::UnboundedReceiver<RuntimeEvent>,
) {
    let (events, events_rx) = std::sync::mpsc::channel();
    let (commands, inbox) = mpsc::unbounded_channel();
    let (wa_sender, wa_events) = mpsc::unbounded_channel();
    // Each worker gets its own directory: tests run in parallel, and one
    // test's cached avatar or download must not answer another's lookup.
    pub(in crate::backend::worker) static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root =
        std::env::temp_dir().join(format!("whatsappbro-worker-test-{}-{n}", std::process::id()));
    let worker = Worker {
        privacy_ready: true,
        privacy_confirmed: true,
        privacy_snapshot: false,
        privacy_reveal_at: None,
        privacy_attempts: 0,
        privacy_warned: false,
        privacy_recovering: false,
        privacy_generation: 0,
        blocklist: Default::default(),
        message_removals_in_flight: HashSet::new(),
        contact_generation: 0,
        privacy_retry: Instant::now(),
        star_generation: HashMap::new(),
        star_session: 0,
        archive_requests: HashMap::new(),
        archive_sequence: 0,
        account_session: 0,
        early_acks: HashMap::new(),
        pin_generation: HashMap::new(),
        withheld_pages: Vec::new(),
        dirs: crate::paths::AppDirs::under(&root).as_account(),
        events,
        commands,
        waker: Waker::default(),
        archive: Archive::in_memory().expect("archive"),
        client: None,
        handle: None,
        call: None,
        phone_only_calls: Vec::new(),
        call_devices: crate::calls::DeviceList::default(),
        wa_sender,
        me_pn: Some(ME.to_owned()),
        me_lid: None,
        me_name: None,
        me_about: None,
        lid_to_pn: HashMap::new(),
        contacts: HashMap::new(),
        status: LinkStatus::Connected,
        pairing_phone: None,
        pair_code: None,
        qr: None,
        syncing: false,
        sync_deadline: None,
        group_info_requested: HashSet::new(),
        leave_generation: HashMap::new(),
        subject_generation: HashMap::new(),
        settings_generation: HashMap::new(),
        group_pictures_sent: HashMap::new(),
        description_generation: HashMap::new(),
        group_info_generation: HashMap::new(),
        edits: HashMap::new(),
        edit_sequence: 0,
        group_info_queue: std::collections::VecDeque::new(),
        group_info_tries: HashMap::new(),
        group_info_retry: Vec::new(),
        presence_subscribed: HashSet::new(),
        download_folder: None,
        cleaned_download_folders: HashSet::new(),
        keep_chats_archived: true,
        phone_unarchive_chats: None,
        phone_unarchive_unread: false,
        link_previews_disabled: false,
        link_previews_unknown: false,
        link_previews_reading: false,
        preview_fetch: None,
        online_wanted: false,
        online_changed: Instant::now(),
        online_sent: None,
        presence_in_flight: false,
        presence_refresh_pending: false,
        presence_generation: 0,
        channel_list_generation: 0,
        pending_older: HashMap::new(),
        older_warned: HashSet::new(),
        pending_avatars: HashMap::new(),
        channel_pictures: Default::default(),
        sticker_fetches: HashSet::new(),
        sticker_downloads: HashSet::new(),
        recent_hashes: HashMap::new(),
        emoji_cache: HashMap::new(),
        favorite_fetches: HashSet::new(),
        sticker_pace: Default::default(),
        sticker_failed: HashSet::new(),
        sticker_download_failed: HashSet::new(),
        sticker_resume: false,
        sticker_clicked: HashSet::new(),
        sticker_retried: HashSet::new(),
        sticker_arrivals: 0,
        favorites_pushing: false,
        favorites_again: false,
        favorites_recovered: true,
        favorites_recovering: false,
        first_names_recovered: true,
        first_names_recovering: false,
        stars_recovered: true,
        stars_recovering: false,
        downloads: HashSet::new(),
        read_sync: ReadSync::default(),
        favorite_chats: Default::default(),
        poll_decrypting: 0,
        poll_history: Default::default(),
        poll_sending: HashSet::new(),
        prefetch: prefetch::State::default(),
        chat_export: chat_export::State::default(),
        older_serial: 0,
        late_older: VecDeque::new(),
        older_ids_match: false,
        interactive_sending: HashMap::new(),
        awaiting_ack: HashMap::new(),
        ai_bots: HashMap::new(),
        ai_bots_loading: false,
        wasa_secrets: HashMap::new(),
        hatch_identity: None,
        hatch_bootstrapped: false,
        send_turns: HashMap::new(),
        receipts_watch: None,
        receipts_pruned: Instant::now(),
        early: Default::default(),
        link_watch: Default::default(),
        forward_queue: None,
    };
    worker.archive.set_meta("me_pn", ME).unwrap();
    (worker, events_rx, inbox, wa_events)
}

pub(in crate::backend::worker) fn own_message(id: &str, timestamp: i64) -> Message {
    Message {
        id: id.into(),
        chat: PEER.into(),
        sender: ME.into(),
        sender_name: None,
        from_me: true,
        timestamp,
        content: Content::text("hi"),
        status: Delivery::Sent,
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

pub(in crate::backend::worker) fn receipt(chat: &str, ids: &[&str], kind: ReceiptType) -> wa_events::Receipt {
    let chat: Jid = chat.parse().expect("jid");
    wa_events::Receipt::builder()
        .message_ids(ids.iter().map(|id| (*id).into()).collect())
        .source(MessageSource {
            chat: chat.clone(),
            sender: chat,
            ..Default::default()
        })
        .timestamp(whatsapp_rust::wacore::time::now_utc())
        .r#type(kind)
        .offline(false)
        .build()
}

pub(in crate::backend::worker) fn sent_elsewhere(chat: &str, id: &str, timestamp: i64) -> (Arc<wa::Message>, MessageInfo) {
    let chat: Jid = chat.parse().unwrap();
    let info = MessageInfo {
        id: id.into(),
        source: MessageSource {
            chat: chat.clone(),
            sender: ME.parse().unwrap(),
            is_from_me: true,
            is_group: chat.is_group(),
            ..Default::default()
        },
        timestamp: whatsapp_rust::wacore::time::from_secs(timestamp).unwrap(),
        ..Default::default()
    };
    let message = {
        let mut proto = wa::Message::default();
        proto.conversation = Some("sent from the phone".into());
        proto
    };
    (Arc::new(message), info)
}

#[tokio::test]
async fn a_group_message_sent_elsewhere_takes_the_current_members_as_its_audience() {
    let (mut worker, events, _inbox, _wa) = worker();
    let group = "123-456@g.us";
    let other = "12025550123@s.whatsapp.net";
    let now = crate::util::now();
    worker.archive.ensure_chat(group, "Group").unwrap();
    worker
        .archive
        .set_group_info(group, None, &[ME.into(), PEER.into(), other.into()], false)
        .unwrap();
    let send = |worker: &mut Worker, sender: &str, alt: Option<&str>, kind| {
        let mut receipt = receipt(group, &["phone"], kind);
        receipt.source.sender = sender.parse().unwrap();
        receipt.source.sender_alt = alt.map(|alt| alt.parse().unwrap());
        receipt.source.is_group = true;
        worker.on_receipt(&receipt);
    };
    // A privacy-id reader, before the message itself arrives.
    send(&mut worker, PEER_LID, Some(PEER), ReceiptType::Read);
    let (message, info) = sent_elsewhere(group, "phone", now);
    worker.ingest(&message, &info);
    let status = |worker: &Worker| {
        worker
            .archive
            .message(group, "phone")
            .unwrap()
            .unwrap()
            .status
    };
    assert_eq!(status(&worker), Delivery::Sent);
    worker
        .handle_command(Command::WatchReceipts(Some((group.into(), "phone".into()))))
        .await;
    let latest = |events: &std::sync::mpsc::Receiver<Event>| {
        events
            .try_iter()
            .filter_map(|event| match event {
                Event::Receipts(receipts) => Some(receipts),
                _ => None,
            })
            .last()
            .expect("receipts")
    };
    let receipts = latest(&events);
    assert!(receipts.audience_known());
    assert_eq!(receipts.read().len(), 1);
    assert_eq!(
        receipts.read()[0].id,
        PEER,
        "the privacy id maps to the number"
    );
    assert_eq!(receipts.remaining(), 1);
    send(&mut worker, other, None, ReceiptType::Delivered);
    let receipts = latest(&events);
    assert_eq!(receipts.delivered()[0].id, other);
    assert_eq!(receipts.remaining(), 0);
    assert_eq!(status(&worker), Delivery::Delivered);
    send(&mut worker, other, None, ReceiptType::Read);
    assert_eq!(status(&worker), Delivery::Read);
    assert_eq!(latest(&events).read().len(), 2);
    worker.handle_command(Command::WatchReceipts(None)).await;
    send(&mut worker, other, None, ReceiptType::Played);
    assert!(
        !events
            .try_iter()
            .any(|event| matches!(event, Event::Receipts(_))),
        "a closed dialog is not followed"
    );
}

pub(in crate::backend::worker) fn history_entry(
    chat: &str,
    id: &str,
    from_me: bool,
    participant: Option<&str>,
    message: wa::Message,
    reactions: Vec<wa::Reaction>,
    secret: Option<Vec<u8>>,
) -> wa::HistorySyncMsg {
    {
        let mut proto = wa::HistorySyncMsg::default();
        proto.message = MessageField::some({
            let mut proto = wa::WebMessageInfo::default();
            proto.key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.remote_jid = Some(chat.into());
                proto.from_me = Some(from_me);
                proto.id = Some(id.into());
                proto.participant = participant.map(str::to_owned);
                proto
            });
            proto.message = MessageField::some(message);
            proto.message_timestamp = Some(100);
            proto.reactions = reactions;
            proto.message_secret = secret;
            proto
        });
        proto
    }
}

/// A pin for everyone of the message "target".
pub(in crate::backend::worker) fn target_pin() -> wa::message::PinInChatMessage {
    let mut pin = wa::message::PinInChatMessage::default();
    pin.key = MessageField::some({
        let mut key = wa::MessageKey::default();
        key.id = Some("target".into());
        key
    });
    pin.r#type = Some(wa::message::pin_in_chat_message::Type::PinForAll);
    pin
}

pub(in crate::backend::worker) fn file_history_entries(worker: &mut Worker, messages: Vec<wa::HistorySyncMsg>) {
    file_history_entries_for(worker, PEER, messages);
}

pub(in crate::backend::worker) fn file_history_entries_for(
    worker: &mut Worker,
    chat: &str,
    messages: Vec<wa::HistorySyncMsg>,
) {
    worker.apply_history(
        ParsedHistory {
            chats: vec![parse_conversation({
                let mut proto = wa::Conversation::default();
                proto.id = chat.into();
                proto.messages = messages;
                proto
            })],
            push_names: Vec::new(),
            lids: Vec::new(),
            stickers: Vec::new(),
        },
        false,
    );
}

/// An edit WhatsApp sealed with the original's secret, as history carries
/// one made before linking (#582). The author edits, so the author is
/// both the original's sender and the editor.
pub(in crate::backend::worker) fn sealed_edit(target: &str, author: &str, secret: &[u8], text: &str) -> wa::Message {
    use whatsapp_rust::wacore::message_edit::{MessageEditContext, encrypt_message_edit};
    let inner = {
        let mut proto = wa::Message::default();
        proto.protocol_message = MessageField::some({
            let mut proto = wa::message::ProtocolMessage::default();
            proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
            proto.key = MessageField::some({
                let mut proto = wa::MessageKey::default();
                proto.id = Some(target.into());
                proto
            });
            proto.edited_message = MessageField::some(wa::Message::text(text));
            proto
        });
        proto
    };
    let (payload, iv) = encrypt_message_edit(
        &inner,
        secret,
        &MessageEditContext {
            original_msg_id: target,
            original_sender_jid: author,
            editor_jid: author,
        },
    )
    .unwrap();
    let mut proto = wa::Message::default();
    proto.secret_encrypted_message = MessageField::some({
        let mut proto = wa::message::SecretEncryptedMessage::default();
        proto.secret_enc_type =
            Some(wa::message::secret_encrypted_message::SecretEncType::MESSAGE_EDIT);
        proto.target_message_key = MessageField::some({
            let mut proto = wa::MessageKey::default();
            proto.id = Some(target.into());
            proto.remote_jid = Some(author.into());
            proto
        });
        proto.enc_payload = Some(payload);
        proto.enc_iv = Some(iv.to_vec());
        proto
    });
    proto
}

#[tokio::test]
async fn group_timer_updates_work_before_history_and_keep_disable_versions() {
    let (mut worker, _events, _inbox, _wa) = worker();
    let group = "123-456@g.us";
    for (expiration, timestamp, stored, badge) in [
        (86_400, 200, Some(86_400), Some(86_400)),
        (0, 300, Some(0), None),
        (604_800, 250, Some(0), None),
    ] {
        let update = wa_events::GroupUpdate::builder()
            .group_jid(group.parse().unwrap())
            .timestamp(whatsapp_rust::wacore::time::from_secs(timestamp).unwrap())
            .is_lid_addressing_mode(false)
            .action(Box::new(
                whatsapp_rust::wacore::stanza::groups::GroupNotificationAction::ephemeral()
                    .expiration(expiration)
                    .build(),
            ))
            .build();
        worker
            .handle_wa_event(Arc::new(wa_events::Event::GroupUpdate(update)))
            .await;
        let chat = worker.archive.chat(group).unwrap().unwrap();
        assert_eq!(chat.ephemeral_expiration, stored, "stored at {timestamp}");
        assert_eq!(chat.disappearing_timer(), badge, "badge at {timestamp}");
    }
}

#[tokio::test]
async fn default_timer_notifications_never_rewrite_existing_chat_timers() {
    let (mut worker, _events, _inbox, _wa) = worker();
    worker.ensure_chat(PEER, None);
    worker.archive.set_ephemeral(PEER, 604_800, 100).unwrap();
    for (from, duration, timestamp) in [
        (PEER, 86_400, 200),
        (ME, 86_400, 200),
        (ME, 0, 300),
        (ME, 604_800, 250),
    ] {
        let update = wa_events::DisappearingModeChanged::builder()
            .from(from.parse().unwrap())
            .duration(duration)
            .setting_timestamp(whatsapp_rust::wacore::time::from_secs(timestamp).unwrap())
            .build();
        worker
            .handle_wa_event(Arc::new(wa_events::Event::DisappearingModeChanged(update)))
            .await;
    }
    assert_eq!(worker.ephemeral_expiration(PEER), Some(604_800));
    assert_eq!(worker.default_ephemeral_expiration(), Some(0));
    assert!(worker.archive.chat(ME).unwrap().is_none());
}

#[tokio::test]
async fn own_typing_is_hidden_in_self_direct_and_group_chats() {
    let (mut worker, events, _inbox, _wa) = worker();
    let device = ME.replacen('@', ":2@", 1);
    let own_lid = "9000001@lid";
    worker.me_lid = Some(own_lid.into());
    for (chat, sender) in [ME, PEER, "123-456@g.us"]
        .into_iter()
        .flat_map(|chat| [ME, device.as_str(), own_lid, PEER].map(|sender| (chat, sender)))
    {
        let presence = wa_events::ChatPresenceUpdate::builder()
            .source(MessageSource {
                chat: chat.parse().unwrap(),
                sender: sender.parse().unwrap(),
                is_group: chat.ends_with("@g.us"),
                ..Default::default()
            })
            .state(ChatActivity::Typing)
            .build();
        worker
            .handle_wa_event(Arc::new(wa_events::Event::ChatPresence(presence)))
            .await;
    }
    let senders: Vec<_> = events
        .try_iter()
        .filter_map(|event| match event {
            Event::Typing { sender, .. } => Some(sender),
            _ => None,
        })
        .collect();
    assert_eq!(senders, [PEER, PEER, PEER]);
}

#[tokio::test]
async fn recording_audio_stays_distinct_from_typing() {
    let (mut worker, events, _inbox, _wa) = worker();
    for state in [
        ChatActivity::Typing,
        ChatActivity::RecordingAudio,
        ChatActivity::Idle,
    ] {
        let presence = wa_events::ChatPresenceUpdate::builder()
            .source(MessageSource {
                chat: PEER.parse().unwrap(),
                sender: PEER.parse().unwrap(),
                ..Default::default()
            })
            .state(state)
            .build();
        worker
            .handle_wa_event(Arc::new(wa_events::Event::ChatPresence(presence)))
            .await;
    }
    let activities: Vec<_> = events
        .try_iter()
        .filter_map(|event| match event {
            Event::Typing { activity, .. } => Some(activity),
            _ => None,
        })
        .collect();
    assert_eq!(
        activities,
        [
            Some(crate::model::ChatActivity::Typing),
            Some(crate::model::ChatActivity::RecordingAudio),
            None,
        ]
    );
}

/// After the cache is emptied, the archive forgets the files that went,
/// so they download again, and keeps a file in a chosen download folder.
#[tokio::test]
async fn a_cleared_cache_is_forgotten_by_the_archive_only_where_it_was() {
    use crate::model::{Media, MediaState};
    let (mut worker, events, _inbox, _wa) = receipt_tests::worker();
    let elsewhere = tempfile::tempdir().expect("temp");
    let cache = worker.dirs.media_cache_dir();
    std::fs::create_dir_all(&cache).expect("cache");
    let cached = cache.join("photo.jpg");
    let kept = elsewhere.path().join("kept.jpg");
    for (id, path) in [("photo", &cached), ("kept", &kept)] {
        std::fs::write(path, b"jpeg").expect("file");
        let mut picture = incoming(id, 100);
        picture.content = Content::Image {
            motion: None,
            media: Media {
                mime: "image/jpeg".into(),
                size: 4,
                width: None,
                height: None,
                album: None,
                path: None,
                state: MediaState::Idle,
            },
            caption: None,
        };
        worker.store_message(picture, None, None);
        worker
            .archive
            .set_media_path(PEER, id, path)
            .expect("path")
            .expect("row");
    }
    clear_media(&cache).expect("cleared");
    worker
        .handle_command(Command::StorageMeasured {
            stats: Some(measure_media(&cache).expect("measured")),
            token: 7,
            cleared: true,
        })
        .await;
    let path = |id: &str| {
        worker
            .archive
            .message(PEER, id)
            .expect("read")
            .expect("row")
            .content
            .media()
            .and_then(|media| media.path.clone())
    };
    assert_eq!(path("photo"), None, "the cached photo downloads again");
    assert_eq!(
        path("kept"),
        Some(kept.clone()),
        "a chosen folder's file stays"
    );
    assert!(kept.exists());
    assert!(events.try_iter().any(|event| matches!(
        event,
        Event::StorageStats { token: 7, cleared: true, stats: Some(stats) }
            if stats.files_total() == 0
    )));
}

/// A duplicate delivery or a history replay reclassifies the same message,
/// and a fresh classification carries no local path. Replacing the row with
/// it dropped the file that is already on the computer, so the bubble went
/// back to offering the download.
#[tokio::test]
async fn a_duplicate_delivery_keeps_the_downloaded_file() {
    use crate::model::{Media, MediaState};
    let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
    let mut picture = incoming("photo", 100);
    picture.content = Content::Image {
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
    };
    worker.store_message(picture.clone(), None, None);
    let chat = PEER.to_owned();
    let downloaded = std::path::PathBuf::from("/tmp/whatsappbro-photo.jpg");
    worker
        .archive
        .set_media_path(&chat, "photo", &downloaded)
        .expect("path")
        .expect("row");

    // The same message arrives again, as history replay or a redelivery.
    worker.store_message(picture, None, None);

    let stored = worker
        .archive
        .message(&chat, "photo")
        .expect("read")
        .expect("row");
    let Some(media) = stored.content.media() else {
        panic!("the picture is still a picture");
    };
    assert_eq!(
        media.path.as_deref(),
        Some(downloaded.as_path()),
        "the file on the computer survives the replay"
    );

    // And again through history sync, which files messages on its own path.
    let history = parse_conversation({
        let mut proto = wa::Conversation::default();
        proto.id = PEER.into();
        proto.messages = vec![{
            let mut proto = wa::HistorySyncMsg::default();
            proto.message = MessageField::some({
                let mut proto = wa::WebMessageInfo::default();
                proto.key = MessageField::some({
                    let mut proto = wa::MessageKey::default();
                    proto.id = Some("photo".into());
                    proto.from_me = Some(false);
                    proto
                });
                proto.message = MessageField::some({
                    let mut proto = wa::Message::default();
                    proto.image_message = MessageField::some({
                        let mut proto = wa::message::ImageMessage::default();
                        proto.mimetype = Some("image/jpeg".into());
                        proto.file_length = Some(10);
                        proto
                    });
                    proto
                });
                proto.message_timestamp = Some(100);
                proto
            });
            proto
        }];
        proto
    });
    worker.apply_history(
        ParsedHistory {
            chats: vec![history],
            push_names: Vec::new(),
            lids: Vec::new(),
            stickers: Vec::new(),
        },
        false,
    );
    let stored = worker
        .archive
        .message(&chat, "photo")
        .expect("read")
        .expect("row");
    assert_eq!(
        stored
            .content
            .media()
            .and_then(|media| media.path.as_deref()),
        Some(downloaded.as_path()),
        "the file on the computer survives history sync"
    );
}

pub(in crate::backend::worker) fn incoming(id: &str, timestamp: i64) -> Message {
    Message {
        from_me: false,
        sender: PEER.into(),
        status: Delivery::None,
        ..own_message(id, timestamp)
    }
}

pub(in crate::backend::worker) fn unread(worker: &Worker) -> u32 {
    worker.archive.chat(PEER).unwrap().unwrap().unread
}

pub(in crate::backend::worker) fn history(unread: u32) -> ParsedHistory {
    ParsedHistory {
        chats: vec![parse_conversation({
            let mut proto = wa::Conversation::default();
            proto.id = PEER.into();
            proto.unread_count = Some(unread);
            proto.conversation_timestamp = Some(200);
            proto
        })],
        push_names: Vec::new(),
        lids: Vec::new(),
        stickers: Vec::new(),
    }
}
