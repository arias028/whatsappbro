use super::*;

use super::*;

/// A call that rang here and whose end never arrived must not keep the account busy: the next
/// offer would be refused at once, and the caller would hear one ring and the call drop.
#[test]
fn a_ring_whose_end_never_came_does_not_refuse_the_next_call() {
    use crate::calls::test_offers::{GROUP, group_offer};
    let (mut worker, events, _, _) = super::super::receipt_tests::worker();
    let mut call = Call::ringing(GROUP.to_owned(), Box::new(group_offer(Vec::new())), false);
    call.rang_ago(calls::RING_LIMIT - std::time::Duration::from_secs(5));
    worker.call = Some(CallRuntime::new(call, None));

    // Still ringing: a second offer meets a busy account.
    assert!(
        worker.call_busy(),
        "a call that is still ringing holds the slot"
    );

    // Rung past any offer with no word of its end: the slot is free again.
    if let Some(runtime) = worker.call.as_mut() {
        runtime
            .call
            .rang_ago(calls::RING_LIMIT + std::time::Duration::from_secs(1));
    }
    assert!(!worker.call_busy(), "a lapsed ring frees the slot");
    assert!(worker.call.is_none());
    let ended = events
        .try_iter()
        .find_map(|event| match event {
            Event::Call(update) => Some(update),
            _ => None,
        })
        .expect("the window hears the ring ended");
    assert_eq!(ended.phase, calls::CallPhase::Failed);
    assert_eq!(ended.outcome, Some(calls::CallOutcome::Missed));
}

/// A second Accept clicked while the first answer was on its way reaches the worker after the
/// call is up. It leaves that call alone: no error, no teardown, no update (#1024).
#[tokio::test]
async fn a_second_answer_leaves_the_answered_call_up() {
    let (mut worker, events, _, _) = super::super::receipt_tests::worker();
    let call = Call::test_answered(crate::calls::test_offers::GROUP);
    worker.call = Some(CallRuntime::new(call, None));
    worker.answer_call().await;
    let call = &worker.call.as_ref().expect("the call is still here").call;
    assert_eq!(call.phase(), calls::CallPhase::Accepted);
    let events: Vec<Event> = events.try_iter().collect();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::Error(_) | Event::Call(_))),
        "nothing is reported for an answer that came twice"
    );
}

/// A group call reaches the window under the app's own ids, without our own roster entry, and
/// is filed in its group, under the member who rang, once it is over.
#[test]
fn a_group_call_is_drawn_and_filed_under_its_group() {
    use crate::calls::test_offers::{GROUP, group_offer, member};
    let (mut worker, events, _, _) = super::super::receipt_tests::worker();
    worker.archive.ensure_chat(GROUP, "Book club").unwrap();
    // The caller's privacy id is known to be this phone number; ours is our own.
    worker
        .lid_to_pn
        .insert("200000000000001".to_owned(), "15550002222".to_owned());
    worker.me_lid = Some("200000000000009@lid".to_owned());
    let incoming = group_offer(vec![
        member("200000000000001", true),
        member("200000000000002", true),
        member("200000000000009", true),
    ]);
    let call = Call::ringing(GROUP.to_owned(), Box::new(incoming), false);
    let update = call.update();
    worker.call = Some(CallRuntime::new(call, None));
    worker.emit_call(update);
    let drawn = events
        .try_iter()
        .find_map(|event| match event {
            Event::Call(update) => Some(update),
            _ => None,
        })
        .expect("the call rings");
    assert_eq!(drawn.chat, GROUP);
    let group = drawn.group.expect("a group call");
    assert_eq!(group.caller.as_deref(), Some("15550002222@s.whatsapp.net"));
    let ids: Vec<&str> = group.participants.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        ["15550002222@s.whatsapp.net", "200000000000002@lid"],
        "named by phone number where known, and without us"
    );

    // A member's picture reaches the window under their chat id, and turns their tile.
    let image = std::sync::Arc::new(egui::ColorImage::filled([2, 2], egui::Color32::BLACK));
    worker.call_frame(VideoTick::RemoteFrom {
        sender: "200000000000001:5@lid".parse().unwrap(),
        image,
    });
    let events: Vec<Event> = events.try_iter().collect();
    assert!(events.iter().any(|event| matches!(
        event,
        Event::CallVideo { from: Some(id), remote: Some(_), .. }
            if id == "15550002222@s.whatsapp.net"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        Event::Call(update) if update.group.as_ref().is_some_and(|group| group.participants[0].video)
    )));

    // The caller gives up before we answer: a missed group call, in the group.
    assert!(worker.call_resolved(crate::calls::test_offers::CALL_ID, None));
    let filed = worker.archive.call_log(10).unwrap();
    assert_eq!(filed.len(), 1);
    let entry = &filed[0];
    assert_eq!(entry.chat, GROUP);
    assert_eq!(entry.sender, "15550002222@s.whatsapp.net");
    assert!(!entry.from_me);
    assert!(matches!(
        entry.content,
        Content::Call {
            group: true,
            status: calls::CallOutcome::Missed,
            ..
        }
    ));
}

/// With group calls off, a group's offer never becomes this worker's call: the window is told
/// who is calling, nothing is sent back, the worker stays free for another call, and the call
/// is filed in its group as it ends, as one that rang here and was answered on the phone.
#[tokio::test]
async fn with_group_calls_off_a_group_call_rings_on_the_phone_only() {
    use crate::calls::test_offers::{CALL_ID, GROUP, group_offer, member};
    let _off = calls::override_group_calls(false);
    let (mut worker, events, _, _) = super::super::receipt_tests::worker();
    worker.archive.ensure_chat(GROUP, "Book club").unwrap();
    worker
        .lid_to_pn
        .insert("200000000000001".to_owned(), "15550002222".to_owned());
    let incoming = group_offer(vec![
        member("200000000000001", true),
        member("200000000000002", false),
    ]);
    worker.call_signaling(&incoming).await;
    assert!(worker.call.is_none(), "the worker stays free");
    let first: Vec<Event> = events.try_iter().collect();
    assert!(
        !first.iter().any(|event| matches!(event, Event::Call(_))),
        "no call screen"
    );
    let told = first
        .iter()
        .find_map(|event| match event {
            Event::PhoneOnlyCall(update) => Some(update),
            _ => None,
        })
        .expect("the window is told");
    assert_eq!(told.chat, GROUP);
    assert_eq!(told.phase, calls::CallPhase::Incoming);
    assert_eq!(
        told.group
            .as_ref()
            .and_then(|group| group.caller.as_deref()),
        Some("15550002222@s.whatsapp.net")
    );
    // The same offer again is the same call.
    worker.call_signaling(&incoming).await;
    assert_eq!(worker.phone_only_calls.len(), 1);

    // Answered on the phone: filed in the group, and the window takes its word back.
    assert!(worker.call_resolved(CALL_ID, Some(calls::CallOutcome::AnsweredElsewhere)));
    assert!(worker.phone_only_calls.is_empty());
    let filed = worker.archive.call_log(10).unwrap();
    assert_eq!(filed.len(), 1);
    assert_eq!(filed[0].chat, GROUP);
    assert_eq!(filed[0].sender, "15550002222@s.whatsapp.net");
    assert!(matches!(
        filed[0].content,
        Content::Call {
            group: true,
            status: calls::CallOutcome::AnsweredElsewhere,
            ..
        }
    ));
    assert!(events.try_iter().any(|event| matches!(
        event,
        Event::PhoneOnlyCall(update) if !update.phase.is_live()
    )));
}

/// With group calls off, a group call or a call link cannot be started here even if asked:
/// the window hears it was not placed, and a link says why.
#[tokio::test]
async fn with_group_calls_off_nothing_starts_a_group_call() {
    let _off = calls::override_group_calls(false);
    let (mut worker, events, _, _) = super::super::receipt_tests::worker();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    worker
        .start_call(
            "120363000000000009@g.us".to_owned(),
            false,
            7,
            cancel.clone(),
        )
        .await;
    worker
        .join_call_link("AbCdEf1234567890".to_owned(), true, 8, cancel)
        .await;
    assert!(worker.call.is_none());
    let events: Vec<Event> = events.try_iter().collect();
    for generation in [7, 8] {
        assert!(
            events.iter().any(|event| matches!(
                event,
                Event::Call(update) if update.generation == generation && !update.phase.is_live()
            )),
            "{generation} was not placed"
        );
    }
    assert!(events.iter().any(
        |event| matches!(event, Event::Error(message) if message == calls::CALL_LINKS_OFF)
    ));
}

/// A call joined through a link is filed under the id kept for such calls, which no chat
/// has, and reaches the Calls page without making a chat of it.
#[test]
fn a_call_link_call_is_filed_for_the_calls_page_only() {
    let (mut worker, events, _, _) = super::super::receipt_tests::worker();
    worker.file_call_entry(CallEntry {
        chat: crate::model::CALL_LINK_CHAT.to_owned(),
        caller: None,
        call_id: "LINKCALL".to_owned(),
        from_me: true,
        timestamp: 1_000,
        video: true,
        status: calls::CallOutcome::Answered,
        duration: 75,
        group: true,
        participants: None,
    });
    let filed = worker.archive.call_log(10).unwrap();
    assert_eq!(filed.len(), 1);
    assert_eq!(filed[0].chat, crate::model::CALL_LINK_CHAT);
    assert!(
        worker
            .archive
            .chat(crate::model::CALL_LINK_CHAT)
            .unwrap()
            .is_none(),
        "no chat is made for it"
    );
    let events: Vec<Event> = events.try_iter().collect();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::CallLog(_)))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::Messages { .. } | Event::ChatUpdated(_)))
    );
}

#[test]
fn a_group_call_rings_in_its_group_and_nowhere_else() {
    assert!(rings_in("15551234567@s.whatsapp.net", false));
    assert!(
        rings_in("15551234567@s.whatsapp.net", true),
        "a call with no group"
    );
    assert!(rings_in("12345-67890@g.us", true));
    assert!(
        !rings_in("12345-67890@g.us", false),
        "a one-to-one offer never rings as a group's"
    );
    assert!(!rings_in("1234567890@broadcast", true));
    assert!(!rings_in("1234567890@newsletter", true));
}

#[test]
fn only_a_one_to_one_chat_can_be_called() {
    assert!(callable_chat("15551234567@s.whatsapp.net"));
    assert!(callable_chat("123456789012345@lid"));
    assert!(!callable_chat("12345-67890@g.us"));
    assert!(!callable_chat("1234567890@broadcast"));
    assert!(!callable_chat("1234567890@newsletter"));
}

#[test]
fn the_phones_call_log_says_how_each_call_ended() {
    use calls::CallOutcome as Status;
    use wa::call_log_record::CallResult;
    let record = |result| {
        let mut record = wa::CallLogRecord::default();
        record.call_result = result;
        record
    };
    assert_eq!(
        record_status(&record(Some(CallResult::CONNECTED)), true),
        Some(Status::Answered)
    );
    assert_eq!(
        record_status(&record(Some(CallResult::REJECTED)), false),
        Some(Status::Declined)
    );
    assert_eq!(
        record_status(&record(Some(CallResult::ACCEPTEDELSEWHERE)), false),
        Some(Status::AnsweredElsewhere)
    );
    // A call nobody picked up: unanswered when we placed it, missed when
    // it rang here.
    assert_eq!(
        record_status(&record(Some(CallResult::CANCELLED)), true),
        Some(Status::NoAnswer)
    );
    assert_eq!(
        record_status(&record(Some(CallResult::CANCELLED)), false),
        Some(Status::Missed)
    );
    assert_eq!(
        record_status(&record(Some(CallResult::FAILED)), true),
        Some(Status::Failed)
    );
    // Calls still to come or still going on are not filed yet.
    assert_eq!(
        record_status(&record(Some(CallResult::ONGOING)), true),
        None
    );
    assert_eq!(record_status(&record(None), true), None);
}

#[test]
fn a_call_log_message_reads_as_a_call() {
    use wa::message::call_log_message::CallOutcome;
    let mut log = wa::message::CallLogMessage::default();
    log.is_video = Some(true);
    log.call_outcome = Some(CallOutcome::CONNECTED);
    log.duration_secs = Some(754);
    assert!(matches!(
        call_log_content(&log),
        Content::Call {
            video: true,
            status: calls::CallOutcome::Answered,
            duration: 754,
            group: false,
            participants: None,
        }
    ));
    let mut missed = wa::message::CallLogMessage::default();
    missed.call_outcome = Some(CallOutcome::MISSED);
    assert!(matches!(
        call_log_content(&missed),
        Content::Call {
            video: false,
            status: calls::CallOutcome::Missed,
            duration: 0,
            ..
        }
    ));
}

/// How many people a call's own record says were on it: the ids it lists as connected, each
/// person once, plus this account when the record says it was on the call. A record that names
/// nobody leaves the entry without a count rather than with zero people.
#[test]
fn a_records_people_are_counted_once_each() {
    let ids = [
        "4917000000001@lid",
        "4917000000001:4@lid",
        "not a jid",
        "4917000000002@s.whatsapp.net",
    ];
    assert_eq!(
        counted_people(ids.into_iter(), false),
        Some(2),
        "the same person under two device ids is one person, and a malformed id is nobody"
    );
    assert_eq!(
        counted_people(ids.into_iter(), true),
        Some(3),
        "the account is one of the people on the call"
    );
    assert_eq!(counted_people(["not a jid"].into_iter(), false), None);
    assert_eq!(counted_people(std::iter::empty(), false), None);
    assert_eq!(counted_people(std::iter::empty(), true), Some(1));
}

/// Whether the entry's own outcome puts this account on the call: a call that only rang, one
/// refused, and one that never connected did not.
#[test]
fn only_an_answered_call_puts_this_account_on_it() {
    use calls::CallOutcome as Status;
    for status in [
        Status::Answered,
        Status::AnsweredElsewhere,
        Status::ConnectionLost,
    ] {
        assert!(account_was_on_call(status), "{status:?}");
    }
    for status in [
        Status::Missed,
        Status::NoAnswer,
        Status::Declined,
        Status::DeclinedElsewhere,
        Status::Busy,
        Status::Failed,
    ] {
        assert!(!account_was_on_call(status), "{status:?}");
    }
}

/// A group's call-log message counts the people it lists as having connected, and only them:
/// a member who refused, a member named twice, and an id that is not one are not people who
/// were on the call.
#[test]
fn a_group_call_log_message_counts_who_connected() {
    use wa::message::call_log_message::{CallOutcome, CallParticipant};
    let participant = |jid: &str, outcome: CallOutcome| {
        let mut person = CallParticipant::default();
        person.jid = Some(jid.to_owned());
        person.call_outcome = Some(outcome);
        person
    };
    let mut log = wa::message::CallLogMessage::default();
    log.is_video = Some(true);
    log.call_outcome = Some(CallOutcome::CONNECTED);
    log.duration_secs = Some(754);
    log.participants = vec![
        participant("4917000000001@s.whatsapp.net", CallOutcome::CONNECTED),
        participant("4917000000001:4@s.whatsapp.net", CallOutcome::CONNECTED),
        participant("4917000000002@s.whatsapp.net", CallOutcome::REJECTED),
    ];
    assert!(
        matches!(
            call_log_content(&log),
            Content::Call {
                group: true,
                status: calls::CallOutcome::Answered,
                participants: Some(2),
                ..
            }
        ),
        "we were on it and so was one other person: {:?}",
        call_log_content(&log)
    );

    // Nobody connected: a missed group call shows no count rather than zero people.
    let mut missed = wa::message::CallLogMessage::default();
    missed.call_outcome = Some(CallOutcome::MISSED);
    missed.participants = vec![
        participant("4917000000001@s.whatsapp.net", CallOutcome::REJECTED),
        participant("4917000000002@s.whatsapp.net", CallOutcome::REJECTED),
    ];
    assert!(matches!(
        call_log_content(&missed),
        Content::Call {
            group: true,
            status: calls::CallOutcome::Missed,
            participants: None,
            ..
        }
    ));

    // A one-to-one call has nobody to count.
    let mut alone = wa::message::CallLogMessage::default();
    alone.call_outcome = Some(CallOutcome::CONNECTED);
    alone.participants = vec![participant(
        "4917000000001@s.whatsapp.net",
        CallOutcome::CONNECTED,
    )];
    assert!(matches!(
        call_log_content(&alone),
        Content::Call {
            group: false,
            participants: None,
            ..
        }
    ));
}

/// The phone's own record of a group call files how many people were on it, and only that:
/// no name, number, or id of anyone on the call is kept.
#[tokio::test]
async fn the_phones_group_record_files_how_many_were_on_the_call() {
    use wa::call_log_record::{CallResult, ParticipantInfo};
    let (mut worker, _events, _inbox, _wa) = super::super::receipt_tests::worker();
    let group = "120363000000000009@g.us";
    let person = |jid: &str, result: CallResult| {
        let mut info = ParticipantInfo::default();
        info.user_jid = Some(jid.to_owned());
        info.call_result = Some(result);
        info
    };
    let mut record = wa::CallLogRecord::default();
    record.call_result = Some(CallResult::CONNECTED);
    record.group_jid = Some(group.to_owned());
    record.duration = Some(754);
    record.start_time = Some(1_700_000_000);
    record.participants = vec![
        person("4917000000001@s.whatsapp.net", CallResult::CONNECTED),
        person("4917000000001:9@s.whatsapp.net", CallResult::CONNECTED),
        person("4917000000002@s.whatsapp.net", CallResult::REJECTED),
    ];
    worker.call_log_entry("CALLGROUP1", None, Some(true), &record);
    let filed = worker.archive.call_log(10).unwrap();
    assert_eq!(filed.len(), 1);
    assert_eq!(filed[0].chat, group);
    assert!(
        matches!(
            filed[0].content,
            Content::Call {
                group: true,
                status: calls::CallOutcome::Answered,
                participants: Some(2),
                ..
            }
        ),
        "this account and one other person: {:?}",
        filed[0].content
    );
    let stored = serde_json::to_string(&filed[0].content).unwrap();
    assert!(stored.contains("\"participants\":2"), "{stored}");
    assert!(
        !stored.contains("4917000000001") && !stored.contains("4917000000002"),
        "only the number is kept: {stored}"
    );
}

/// A group call this device handled is filed with how many people were on it. One answered
/// here counts this account with the members the roster named; one that only rang, and one
/// cut off before it came up, count the members and not us.
#[tokio::test]
async fn a_group_call_entry_says_how_many_people_were_on_it() {
    use crate::calls::test_offers::{CALL_ID, GROUP, group_offer, member};
    use calls::CallOutcome as Status;
    let _on = calls::override_group_calls(true);
    for (outcome, expected) in [
        (Some(Status::Answered), 2),
        (None, 1),
        (Some(Status::ConnectionLost), 1),
    ] {
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        worker.archive.ensure_chat(GROUP, "Book club").unwrap();
        worker.me_lid = Some("200000000000009@lid".to_owned());
        let incoming = group_offer(vec![
            member("200000000000001", true),
            member("200000000000002", false),
            member("200000000000009", true),
        ]);
        worker.call_signaling(&incoming).await;
        assert!(worker.call.is_some(), "the group's call rings here");
        assert!(worker.call_resolved(CALL_ID, outcome));
        let filed = worker.archive.call_log(10).unwrap();
        assert_eq!(filed.len(), 1);
        assert!(
            matches!(
                filed[0].content,
                Content::Call {
                    group: true,
                    participants: Some(count),
                    ..
                } if count == expected
            ),
            "{outcome:?}: the member on the roster, our own entry left out, and this account only when it answered: {:?}",
            filed[0].content
        );
    }
}

#[test]
fn only_missed_call_notices_become_calls() {
    use wa::web_message_info::StubType;
    assert!(matches!(
        missed_call_stub(StubType::CALL_MISSED_GROUP_VIDEO),
        Some(Content::Call {
            video: true,
            group: true,
            status: calls::CallOutcome::Missed,
            ..
        })
    ));
    assert!(matches!(
        missed_call_stub(StubType::CALL_MISSED_VOICE),
        Some(Content::Call {
            video: false,
            group: false,
            ..
        })
    ));
    assert!(missed_call_stub(StubType::GROUP_CREATE).is_none());
}
