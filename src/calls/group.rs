use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupRefusal {
    /// WhatsApp has not turned on group calls from linked devices for this account: the call
    /// service refuses such an offer with 427 ("group call not enabled"). Another member can
    /// start the call, and this device answer it.
    pub not_enabled: bool,
    /// The library's own words, for the log and the generic failure.
    pub detail: String,
}

impl GroupRefusal {
    /// Reads a failed group offer. `gate` is the account's `enable_web_group_calling` flag, when
    /// the server has sent it.
    ///
    /// whatsapp-rust does not hand over the code the call service refused an offer with: a 427
    /// ack carries a `group_info` without the counters an accepted one has, and the library reports
    /// only that it could not read it, as a call-service response error. So such an error reads as
    /// the 427 when the account's gate is off, or when the library names the code itself (as its
    /// other call acks do, "... rejected with error 427"). Anything else is an ordinary failure.
    pub fn of(error: &whatsapp_rust::CallError, gate: Option<bool>) -> Self {
        let detail = error.to_string();
        let not_enabled = match error {
            whatsapp_rust::CallError::Response(message) => {
                message.contains("error 427") || gate == Some(false)
            }
            _ => false,
        };
        Self {
            not_enabled,
            detail,
        }
    }
}
/// in [`Call::update`]; the worker then files each id under the app's own chat ids.
#[derive(Clone, Debug, Default)]
pub(super) struct GroupRoster {
    /// Who rang us: the offer's sender, or the member who added us to a running call.
    pub(super) caller: Option<Jid>,
    /// The transaction of the newest snapshot applied. A snapshot is the whole roster, and the call
    /// service numbers them, so one that arrives late never replaces a newer one.
    pub(super) transaction: Option<u32>,
    pub(super) participants: Vec<GroupCallParticipant>,
    /// The members whose pictures are arriving, by their roster JID.
    pub(super) video: Vec<Jid>,
    /// Whether we joined through a call link.
    pub(super) link: bool,
    /// Us (our privacy id and phone number), on a call we started: the roster lists our own entry
    /// as on the call from the start, which is not anyone answering.
    pub(super) own: Vec<Jid>,
    /// The people the service has reported as on the call, one record per person, as the snapshot
    /// that first named them did, so someone who leaves before the end is still counted as having
    /// been on it.
    pub(super) seen: Vec<GroupCallParticipant>,
}

/// Whether two roster records are the same person. The service names one person by phone number
/// in one snapshot and by privacy id in another, or by both at once.
pub(super) fn same_person(first: &GroupCallParticipant, second: &GroupCallParticipant) -> bool {
    let ids = |person: &GroupCallParticipant| {
        std::iter::once(person.jid.to_non_ad()).chain(person.pn.as_ref().map(Jid::to_non_ad))
    };
    let theirs: Vec<Jid> = ids(second).collect();
    ids(first).any(|id| theirs.contains(&id))
}

impl GroupRoster {
    /// Whether anyone but us is on the call: what answers a group call we started.
    pub(super) fn others_joined(&self) -> bool {
        self.participants.iter().any(|person| {
            let ours = |own: &Jid| {
                person.jid.user == own.user
                    || person.pn.as_ref().is_some_and(|pn| pn.user == own.user)
            };
            person.is_connected() && !self.own.iter().any(ours)
        })
    }

    /// Notes everyone a newer snapshot puts on the call. A snapshot is the whole roster, so a
    /// member who has left is in none that follows: they are remembered here, where the call's
    /// history entry is what needs them, while `participants` stays the newest word on who is on
    /// the call now. Our own entry is remembered with the rest; the worker, which knows which id
    /// is ours, leaves it out of the count.
    pub(super) fn note_joined(&mut self, update: &GroupCallUpdate) {
        for person in &update.participants {
            if !person.is_connected() {
                continue;
            }
            if self.seen.iter().any(|known| same_person(known, person)) {
                continue;
            }
            self.seen.push(person.clone());
        }
    }

    /// The roster an offer rang with: `None` unless the offer is a group call's.
    ///
    /// A group offer names its group (`group-jid`), carries the call's roster, or both; a call
    /// among several people with no group behind it carries the roster alone.
    pub(super) fn of_offer(incoming: &IncomingCall) -> Option<Self> {
        let named = matches!(
            &incoming.action,
            CallAction::Offer {
                group_jid: Some(_),
                ..
            }
        );
        if incoming.group.is_none() && !named {
            return None;
        }
        let mut roster = Self {
            caller: Some(offer_caller(incoming)),
            ..Self::default()
        };
        if let Some(update) = incoming.group.as_deref() {
            roster.apply(update);
        }
        Some(roster)
    }

    /// Takes a newer snapshot of the roster; an older one is ignored. Returns whether it changed.
    pub(super) fn apply(&mut self, update: &GroupCallUpdate) -> bool {
        if self
            .transaction
            .is_some_and(|applied| update.transaction_id < applied)
        {
            return false;
        }
        self.transaction = Some(update.transaction_id);
        self.note_joined(update);
        if self.participants == update.participants {
            return false;
        }
        self.participants = update.participants.clone();
        // A member who left sends no picture; one who comes back says so with a new first frame.
        let participants = &self.participants;
        self.video.retain(|jid| {
            participants
                .iter()
                .any(|person| &person.jid.to_non_ad() == jid && person.is_connected())
        });
        true
    }

    /// The roster entry a media sender or a signaling source belongs to: the same user, whatever
    /// the device, by privacy id or by phone number.
    pub(super) fn member(&self, sender: &Jid) -> Option<&GroupCallParticipant> {
        let same = |jid: &Jid| jid.user == sender.user && jid.server == sender.server;
        self.participants
            .iter()
            .find(|person| same(&person.jid) || person.pn.as_ref().is_some_and(same))
    }

    /// Notes a picture from `sender`: the id its tile is drawn under, and whether it is the first
    /// since their video began. `None` for a sender the roster does not name, who has no tile.
    pub(super) fn picture_from(&mut self, sender: &Jid) -> Option<(String, bool)> {
        let person = self.member(sender)?;
        let (jid, id) = (person.jid.to_non_ad(), participant_id(person));
        let first = !self.video.contains(&jid);
        if first {
            self.video.push(jid);
        }
        Some((id, first))
    }

    /// Notes that `source` stopped sending video. Returns whether that changed anything.
    pub(super) fn video_stopped(&mut self, source: &Jid) -> bool {
        let Some(jid) = self.member(source).map(|person| person.jid.to_non_ad()) else {
            return false;
        };
        let before = self.video.len();
        self.video.retain(|known| known != &jid);
        self.video.len() != before
    }

    pub(super) fn view(&self) -> GroupCall {
        GroupCall {
            link: self.link,
            caller: self.caller.as_ref().map(Jid::to_non_ad_string),
            participants: self
                .participants
                .iter()
                .map(|person| Participant {
                    id: participant_id(person),
                    joined: person.is_connected(),
                    video: self.video.contains(&person.jid.to_non_ad()),
                })
                .collect(),
        }
    }
}

/// The id a roster entry is drawn under: the phone number when the roster carries it, so the
/// person is named the way their chat is; otherwise their privacy id.
pub(super) fn participant_id(person: &GroupCallParticipant) -> String {
    person.pn.as_ref().unwrap_or(&person.jid).to_non_ad_string()
}

/// Who rang us with `incoming`: the member named on the call wrapper when the call service sent it
/// (an invitation into a call already running), else the device that sent the offer, else the call's
/// creator.
pub(super) fn offer_caller(incoming: &IncomingCall) -> Jid {
    let from_service = matches!(incoming.from.server, whatsapp_rust::prelude::Server::Call);
    let caller = if from_service {
        incoming.participant.as_ref()
    } else {
        Some(&incoming.from)
    };
    caller
        .unwrap_or_else(|| incoming.action.call_creator())
        .to_non_ad()
}

/// The group an offer belongs to, when it names one.
pub fn offer_group(incoming: &IncomingCall) -> Option<Jid> {
    match &incoming.action {
        CallAction::Offer {
            group_jid: Some(group),
            ..
        } => Some(group.clone()),
        _ => incoming
            .group
            .as_deref()
            .and_then(|update| update.group_jid.clone()),
    }
}

/// Whether an offer is a group call's, which rings under its group rather than its sender.
pub fn offer_is_group(incoming: &IncomingCall) -> bool {
    GroupRoster::of_offer(incoming).is_some()
}

