//! UI models for chats, messages, and view actions.
//!
//! The backend translates protocol types into these models, keeping protobufs
//! out of views and giving the archive a stable shape.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// Chat JID string: `<phone>@s.whatsapp.net`, `<id>@g.us`, or `<id>@lid`.
pub type ChatId = String;

/// Live activity another participant is performing in a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatActivity {
    Typing,
    RecordingAudio,
}

/// Stable folder name for a linked WhatsApp account on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AccountId(pub String);

impl AccountId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn first() -> Self {
        Self("1".into())
    }

    /// Folder name allocated by the roster: one or more digits, no leading
    /// zero, so it cannot be an absolute path or climb out of `accounts/`.
    pub fn is_safe(value: &str) -> bool {
        let mut chars = value.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        first.is_ascii_digit() && first != '0' && chars.all(|character| character.is_ascii_digit())
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::is_safe(value).then(|| Self(value.to_owned()))
    }
}

impl std::fmt::Display for AccountId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for AccountId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

/// A composer quote, optionally from a different chat (a private group reply).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyTarget {
    pub id: String,
    pub chat: Option<ChatId>,
}

impl ReplyTarget {
    /// Returns the explicit group source, or the destination for an ordinary same-chat reply.
    pub fn source_chat<'a>(&'a self, destination: &'a str) -> &'a str {
        self.chat.as_deref().unwrap_or(destination)
    }
}

impl From<String> for ReplyTarget {
    /// Wraps a same-chat message id without inventing a cross-chat source.
    fn from(id: String) -> Self {
        Self { id, chat: None }
    }
}

impl From<&str> for ReplyTarget {
    /// Wraps a same-chat message id without inventing a cross-chat source.
    fn from(id: &str) -> Self {
        id.to_owned().into()
    }
}

impl std::ops::Deref for ReplyTarget {
    type Target = str;

    /// Exposes the message id for existing transcript lookup helpers.
    fn deref(&self) -> &str {
        &self.id
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatKind {
    Direct,
    Group,
    /// Read-only newsletter or broadcast list.
    Broadcast,
}

impl ChatKind {
    pub fn from_id(id: &str) -> Self {
        match id.rsplit('@').next() {
            Some("g.us") => Self::Group,
            Some("newsletter") | Some("broadcast") => Self::Broadcast,
            _ => Self::Direct,
        }
    }
}

/// A local chat label: a name, a colour, and nothing that leaves this computer.
/// Not a WhatsApp Business label; WhatsappBro neither reads nor syncs those.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub id: String,
    pub name: String,
    /// `#rrggbb`, lower case.
    pub color_hex: String,
    pub created_at: i64,
}

/// Chat-list filter chosen from the chips under the search field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChatFilter {
    #[default]
    All,
    Unread,
    /// One-to-one chats: neither groups nor broadcasts.
    Private,
    /// Chats marked as a favorite, here or on the phone.
    Favorites,
    Groups,
    /// Followed channels (newsletters), kept out of the other filters as in
    /// the official apps.
    Channels,
}

/// The chat list's filter as settings keep it: a chip or a label. `None` is
/// the All chip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListFilter {
    Chip(ChatFilter),
    Label(String),
}

impl ListFilter {
    const LABEL: &'static str = "label:";

    /// The text stored for this filter; `None` for showing every chat.
    pub fn key(chip: ChatFilter, label: Option<&str>) -> Option<String> {
        if let Some(label) = label {
            return Some(format!("{}{label}", Self::LABEL));
        }
        let key = match chip {
            ChatFilter::All => return None,
            ChatFilter::Unread => "unread",
            ChatFilter::Private => "private",
            ChatFilter::Favorites => "favorites",
            ChatFilter::Groups => "groups",
            ChatFilter::Channels => "channels",
        };
        Some(key.to_owned())
    }

    /// Reads a stored filter. Anything unknown, as a later version may
    /// write, shows every chat.
    pub fn parse(key: &str) -> Option<Self> {
        if let Some(label) = key.strip_prefix(Self::LABEL) {
            return (!label.is_empty()).then(|| Self::Label(label.to_owned()));
        }
        let chip = match key {
            "unread" => ChatFilter::Unread,
            "private" => ChatFilter::Private,
            "favorites" => ChatFilter::Favorites,
            "groups" => ChatFilter::Groups,
            "channels" => ChatFilter::Channels,
            _ => return None,
        };
        Some(Self::Chip(chip))
    }
}

impl ChatFilter {
    pub const EVERY: [Self; 6] = [
        Self::All,
        Self::Unread,
        Self::Private,
        Self::Favorites,
        Self::Groups,
        Self::Channels,
    ];

    pub fn label(self, locale: crate::i18n::Locale) -> std::borrow::Cow<'static, str> {
        use crate::i18n::gettext;
        match self {
            Self::All => gettext(locale, "All"),
            Self::Unread => gettext(locale, "Unread"),
            Self::Private => gettext(locale, "Private"),
            Self::Favorites => gettext(locale, "Favorites"),
            Self::Groups => gettext(locale, "Groups"),
            Self::Channels => gettext(locale, "Channels"),
        }
    }

    pub fn matches(self, chat: &Chat) -> bool {
        match self {
            Self::All => !chat.is_channel(),
            Self::Unread => chat.looks_unread() && !chat.is_channel(),
            Self::Private => chat.kind == ChatKind::Direct,
            Self::Favorites => chat.favorite && !chat.is_channel(),
            Self::Groups => chat.kind == ChatKind::Group,
            Self::Channels => chat.is_channel(),
        }
    }
}

/// Call-history filter chosen from the chips under the Calls page's search
/// field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallFilter {
    #[default]
    All,
    /// Calls to us that nobody took, group calls included.
    Missed,
}

impl CallFilter {
    pub const EVERY: [Self; 2] = [Self::All, Self::Missed];

    pub fn label(self, locale: crate::i18n::Locale) -> std::borrow::Cow<'static, str> {
        use crate::i18n::gettext;
        match self {
            Self::All => gettext(locale, "All"),
            Self::Missed => gettext(locale, "Missed"),
        }
    }

    /// The text settings keep for this filter; `None` for every call.
    pub fn key(self) -> Option<String> {
        match self {
            Self::All => None,
            Self::Missed => Some("missed".to_owned()),
        }
    }

    /// Reads a stored filter. Anything unknown, as a later version may
    /// write, shows every call.
    pub fn parse(key: Option<&str>) -> Self {
        match key {
            Some("missed") => Self::Missed,
            _ => Self::All,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub id: ChatId,
    /// Best known address-book, push, or phone-number name.
    pub name: String,
    /// Distinguishes an actual subject "Group" from older cached placeholders.
    pub group_subject_known: bool,
    pub kind: ChatKind,
    /// Latest-message Unix timestamp used for ordering.
    pub last_activity: i64,
    pub unread: u32,
    /// Marked unread here or on another device: the empty unread dot, with no
    /// pending count. Synced with the phone.
    pub marked_unread: bool,
    pub archived: bool,
    pub pinned: bool,
    /// Pin time in Unix milliseconds; zero for older archives with no ordering.
    pub pinned_at: i64,
    /// Mute end as Unix seconds; `Some(0)` means indefinite.
    pub muted_until: Option<i64>,
    /// Latest message shown in the chat list.
    pub last: Option<LastMessage>,
    /// Whether the chat is one of the favorites, which sync with the phone.
    /// It is not a WhatsApp pin.
    pub favorite: bool,
    /// Place in the phone's favorites list, which orders the Favorites chip.
    pub favorite_position: u32,
    /// Canonical group-member ids, empty until loaded.
    pub participants: Vec<String>,
    /// Group description: `None` until metadata is fetched, `Some("")`
    /// when fetched without a description, otherwise the original text.
    pub group_description: Option<String>,
    /// Whether this is an announcement group where we cannot post.
    pub read_only: bool,
    /// Whether we confirmed leaving this group or channel. Kept apart from
    /// `read_only`, which an announcement group also carries and which a later
    /// metadata refresh rewrites.
    pub left: bool,
    /// Whether only admins may change the group's name and photo (WhatsApp's
    /// "Edit group settings"); `None` until the group's metadata has said.
    pub info_locked: Option<bool>,
    /// Whether we are an admin of this group, as its metadata last said.
    pub admin: bool,
    /// Who may do what in the group, and who its admins are; `None` until
    /// the group's metadata has said.
    pub group_settings: Option<GroupSettings>,
    /// Hidden while WhatsApp chat lock is enabled on the phone.
    pub locked: bool,
    /// Disappearing-message duration in seconds. `Some(0)` is the timer
    /// WhatsApp turned off, which is not the same as never having heard about
    /// it: `None` means nobody has said.
    pub ephemeral_expiration: Option<u32>,
    /// Labels worn by this chat, in creation order. Local to this computer.
    pub labels: Vec<String>,
    /// This chat's own notification sound; `None` follows Settings.
    pub notification_sound: Option<crate::settings::NotificationSound>,
    /// The oldest unread message that mentions us (or everyone), which the
    /// chat list marks with "@" and opening the chat shows.
    pub unread_mention: Option<String>,
    /// This chat's own voice message speed; `None` follows Settings.
    pub voice_speed: Option<f32>,
}

/// A group's permissions and admins, as its metadata says. Kept in the
/// archive with the chat; a change made here lands once WhatsApp accepts it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupSettings {
    /// Only admins may send messages (WhatsApp's announcement mode).
    pub announce: bool,
    /// Every member may add people, not only admins.
    pub members_add: bool,
    /// Admins approve people who join through the link.
    pub approval: bool,
    /// Every member may see and share the invite link, not only admins.
    pub members_share_link: bool,
    /// The admins under canonical chat ids, the creator included.
    pub admins: Vec<String>,
    /// The creator (WhatsApp's super admin), under canonical chat ids.
    pub super_admins: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LastMessage {
    pub from_me: bool,
    pub sender: String,
    /// Group-message sender.
    pub sender_name: Option<String>,
    pub summary: String,
    /// The whole message behind `summary`, every line of it: the chat row
    /// shows it in a tooltip when the one-line preview cannot.
    pub full: String,
    /// Whether `summary` and `full` start with a content label such as
    /// "Photo" rather than the message's own text.
    pub labelled: bool,
    pub status: Delivery,
}

impl LastMessage {
    /// `summary` with its content label in `locale`.
    pub fn summary_in(&self, locale: crate::i18n::Locale) -> std::borrow::Cow<'_, str> {
        self.localized(locale, &self.summary)
    }

    /// `full` with its content label in `locale`.
    pub fn full_in(&self, locale: crate::i18n::Locale) -> std::borrow::Cow<'_, str> {
        self.localized(locale, &self.full)
    }

    fn localized<'a>(
        &self,
        locale: crate::i18n::Locale,
        text: &'a str,
    ) -> std::borrow::Cow<'a, str> {
        if self.labelled {
            localized_summary(locale, text)
        } else {
            std::borrow::Cow::Borrowed(text)
        }
    }
}

impl Chat {
    pub fn new(id: ChatId, name: String) -> Self {
        let kind = ChatKind::from_id(&id);
        Self {
            id,
            name,
            group_subject_known: false,
            kind,
            last_activity: 0,
            unread: 0,
            marked_unread: false,
            archived: false,
            pinned: false,
            pinned_at: 0,
            muted_until: None,
            last: None,
            favorite: false,
            favorite_position: 0,
            participants: Vec::new(),
            group_description: None,
            read_only: false,
            left: false,
            info_locked: None,
            admin: false,
            group_settings: None,
            locked: false,
            ephemeral_expiration: None,
            labels: Vec::new(),
            notification_sound: None,
            unread_mention: None,
            voice_speed: None,
        }
    }

    /// Newsletter publishing permissions are not supported by this client.
    pub fn can_send(&self) -> bool {
        !self.read_only && !self.left && self.kind != ChatKind::Broadcast
    }

    /// A followed WhatsApp channel (newsletter).
    pub fn is_channel(&self) -> bool {
        self.id.ends_with("@newsletter")
    }

    /// A Meta AI, Muse AI, or other WhatsApp AI bot conversation.
    pub fn is_bot(&self) -> bool {
        is_bot_jid(&self.id)
    }

    pub fn is_group(&self) -> bool {
        self.kind == ChatKind::Group
    }

    /// Never held a message: history sync files such a conversation for
    /// many contacts, and the phone lists none of them.
    pub fn never_messaged(&self) -> bool {
        self.last.is_none() && self.last_activity == 0
    }

    /// Counted unread, or marked unread with nothing pending.
    pub fn looks_unread(&self) -> bool {
        self.unread > 0 || self.marked_unread
    }

    /// Whether Leave is offered. `ours` holds every id we may be listed
    /// under (phone number and privacy id). An empty group member list, or no
    /// known id of ours, means the membership is not known yet, so the group
    /// still offers it. A channel stays leaveable until leaving marks it.
    pub fn can_leave(&self, ours: &[&str]) -> bool {
        // A chat we already left has nothing to leave, even when the phone
        // never told us who was in it. `read_only` cannot say this on its own:
        // an announcement group we are still in carries it too.
        if self.left {
            return false;
        }
        if self.is_channel() {
            return !self.read_only;
        }
        if !self.is_group() {
            return false;
        }
        ours.is_empty() || self.participants.is_empty() || self.lists_any(ours)
    }

    /// Whether we may change the group's name and photo: any member while the
    /// group's info is open to everyone, only admins once it is locked. Until
    /// the metadata says which, nothing is offered, and a group we left is
    /// not ours to edit.
    pub fn can_edit_info(&self) -> bool {
        self.is_group() && !self.left && (self.admin || self.info_locked == Some(false))
    }

    /// Whether we may add people to the group: admins always, other members
    /// only while the group lets every member add (WhatsApp's "Add other
    /// members"). Nothing is offered until the metadata says.
    pub fn can_add_members(&self) -> bool {
        self.is_group()
            && !self.left
            && (self.admin
                || self
                    .group_settings
                    .as_ref()
                    .is_some_and(|settings| settings.members_add))
    }

    /// Whether the group's invite link is shown: to admins, and to every
    /// member while the group lets members share it.
    pub fn can_share_invite_link(&self) -> bool {
        self.is_group()
            && !self.left
            && (self.admin
                || self
                    .group_settings
                    .as_ref()
                    .is_some_and(|settings| settings.members_share_link))
    }

    /// Whether we run the group: its permissions, resetting its link, and
    /// what its members may be made. Only admins do.
    pub fn can_manage_group(&self) -> bool {
        self.is_group() && !self.left && self.admin
    }

    /// Whether `member` is one of the group's admins, as its metadata said.
    pub fn is_group_admin(&self, member: &str) -> bool {
        self.group_settings
            .as_ref()
            .is_some_and(|settings| settings.admins.iter().any(|id| id == member))
    }

    /// Whether `member` created the group, whom nobody can dismiss or remove.
    pub fn is_group_creator(&self, member: &str) -> bool {
        self.group_settings
            .as_ref()
            .is_some_and(|settings| settings.super_admins.iter().any(|id| id == member))
    }

    /// Whether we may mention everyone. A group of at most
    /// [`crate::mentions::OPEN_LIMIT`] people allows any member who can post.
    /// A larger group allows only admins. An empty member list means the
    /// phone has not said who is in, so nothing is offered yet.
    pub fn can_mention_everyone(&self) -> bool {
        self.is_group()
            && self.can_send()
            && !self.participants.is_empty()
            && (self.participants.len() <= crate::mentions::OPEN_LIMIT || self.admin)
    }

    /// Whether the member list names any of `ours`.
    pub fn lists_any(&self, ours: &[&str]) -> bool {
        self.participants
            .iter()
            .any(|id| ours.contains(&id.as_str()))
    }

    pub fn muted(&self, now: i64) -> bool {
        matches!(self.muted_until, Some(0)) || self.muted_until.is_some_and(|until| until > now)
    }

    /// The chat's disappearing-message duration, and only while the timer is
    /// on. A timer WhatsApp turned off is a fact about the chat, not a timer,
    /// so it reads as none here.
    pub fn disappearing_timer(&self) -> Option<u32> {
        self.ephemeral_expiration.filter(|seconds| *seconds > 0)
    }

    /// Direct-chat phone number as digits.
    pub fn phone(&self) -> Option<&str> {
        phone_of(&self.id)
    }
}

/// Extracts digits from a `<phone>@s.whatsapp.net` id.
pub fn phone_of(id: &str) -> Option<&str> {
    let (user, server) = id.split_once('@')?;
    (server == "s.whatsapp.net" && user.chars().all(|c| c.is_ascii_digit())).then_some(user)
}

/// Outgoing-message delivery state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    /// Incoming message without outgoing receipts.
    #[default]
    None,
    /// Sent to the backend but not acknowledged by the server.
    Pending,
    Sent,
    Delivered,
    Read,
    Played,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// WhatsApp message id, unique within a chat.
    pub id: String,
    pub chat: ChatId,
    /// Sender JID, including our own for outgoing messages.
    pub sender: String,
    /// Group sender's push name at receipt time.
    pub sender_name: Option<String>,
    pub from_me: bool,
    /// Unix seconds.
    pub timestamp: i64,
    /// The phone's order within a history conversation, used to break timestamp
    /// ties. Live messages and older archives may not have one.
    #[serde(default)]
    pub history_order: Option<i64>,
    pub content: Content,
    pub status: Delivery,
    /// First delivered-receipt Unix timestamp for outgoing messages.
    #[serde(default)]
    pub delivered_at: Option<i64>,
    /// First read or played receipt Unix timestamp.
    #[serde(default)]
    pub read_at: Option<i64>,
    pub quoted: Option<Quoted>,
    pub reactions: Vec<Reaction>,
    pub edited: bool,
    /// Mentions in the text or caption.
    #[serde(default)]
    pub mentions: Vec<MentionRef>,
    /// Forwarded from another chat.
    #[serde(default)]
    pub forwarded: bool,
    /// JPEG preview sent with an attachment or link.
    #[serde(default)]
    pub thumbnail: Option<Vec<u8>>,
}

/// Raw WhatsApp mention token and its canonical id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MentionRef {
    pub user: String,
    pub id: String,
}

/// Link metadata attached by WhatsApp.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinkPreview {
    pub url: String,
    pub title: Option<String>,
    pub description: Option<String>,
}

/// A link preview made here for an outgoing message, with its picture as JPEG.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComposedPreview {
    pub preview: LinkPreview,
    pub thumbnail: Option<Vec<u8>>,
}

impl Message {
    /// Whether WhatsApp also holds this row under an id it can be named by. A
    /// send still pending or failed here may never have reached it, and a
    /// disappearing-timer notice is filed under an id it never issued. Neither
    /// may be named in a message range sent to the phone.
    pub fn known_to_phone(&self) -> bool {
        !timer_notice_id(&self.id)
            && !(self.from_me && matches!(self.status, Delivery::Pending | Delivery::Failed))
    }

    /// Returns a valid individual sender only for an incoming, non-revoked group message.
    pub fn private_reply_recipient(&self) -> Option<&str> {
        (!self.from_me
            && ChatKind::from_id(&self.chat) == ChatKind::Group
            && !matches!(self.content, Content::Revoked)
            && self.sender.split_once('@').is_some_and(|(user, server)| {
                !user.is_empty() && matches!(server, "s.whatsapp.net" | "lid")
            }))
        .then_some(self.sender.as_str())
    }
    /// One-line summary used in chat rows and quotes.
    pub fn summary(&self) -> String {
        self.content.summary()
    }

    /// [`Self::summary`] with its content label in `locale`.
    pub fn summary_in(&self, locale: crate::i18n::Locale) -> String {
        self.content.summary_in(locale)
    }

    /// The line of this message that contains `query`, for a search result's
    /// preview. The archive matches the whole text, so a hit on a later line
    /// would otherwise show a first line the query is nowhere in.
    pub fn text_matching(&self, query: &str) -> Option<String> {
        self.content.text_matching(query)
    }
}

/// A web link in a chat's messages, for the info panel's Links tab.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatLink {
    /// The message it was written in.
    pub message: String,
    pub timestamp: i64,
    pub url: String,
    /// The preview's title, when WhatsApp attached one for this address.
    pub title: Option<String>,
}

/// How many pictures and videos, documents, and links the info panel lists
/// for a chat, each. The worker asks the archive for one more, so a full
/// list can be told apart from a cut one.
pub const MEDIA_LIST_LIMIT: usize = 500;

/// What the info panel lists for one chat: its pictures and videos, its
/// documents, and the web links in its text, each newest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatMedia {
    pub chat: ChatId,
    pub media: Vec<Message>,
    pub docs: Vec<Message>,
    pub links: Vec<ChatLink>,
    /// Whether the archive held more than each list carries.
    pub media_truncated: bool,
    pub docs_truncated: bool,
    pub links_truncated: bool,
}

impl ChatMedia {
    /// Files `rows` under their tabs, newest first, each list cut at
    /// `limit`. Stickers, audio, deleted and phone-only messages, and text
    /// without a web link are left out.
    pub fn collect(chat: ChatId, mut rows: Vec<Message>, limit: usize) -> Self {
        rows.sort_by_key(|row| std::cmp::Reverse(row.timestamp));
        let mut media = Self {
            chat,
            ..Self::default()
        };
        for row in rows {
            match &row.content {
                Content::Image { .. } | Content::Video { .. } => media.media.push(row),
                Content::Document { .. } => media.docs.push(row),
                Content::Text { .. } => {
                    for (url, title) in row.content.web_links() {
                        media.links.push(ChatLink {
                            message: row.id.clone(),
                            timestamp: row.timestamp,
                            url,
                            title,
                        });
                    }
                }
                _ => {}
            }
        }
        media.media_truncated = media.media.len() > limit;
        media.docs_truncated = media.docs.len() > limit;
        media.links_truncated = media.links.len() > limit;
        media.media.truncate(limit);
        media.docs.truncate(limit);
        media.links.truncate(limit);
        media
    }

    /// Whether any list was cut.
    pub fn truncated(&self) -> bool {
        self.media_truncated || self.docs_truncated || self.links_truncated
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Quoted {
    /// Source chat for a cross-chat quote, absent for ordinary replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatId>,
    pub id: String,
    pub sender: String,
    pub sender_name: Option<String>,
    pub summary: String,
    /// Whether `summary` starts with a content label such as "Photo" rather
    /// than quoting text. `None` for quotes archived before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labelled: Option<bool>,
    /// Mentions in quoted text.
    #[serde(default)]
    pub mentions: Vec<MentionRef>,
}

impl Quoted {
    /// `summary` with its content label in `locale`. A quote archived before
    /// `labelled` was kept translates a label it starts with.
    pub fn summary_in(&self, locale: crate::i18n::Locale) -> std::borrow::Cow<'_, str> {
        if self.labelled == Some(false) {
            std::borrow::Cow::Borrowed(&self.summary)
        } else {
            localized_summary(locale, &self.summary)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reaction {
    pub sender: String,
    pub from_me: bool,
    pub emoji: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Content {
    Text {
        text: String,
        #[serde(default)]
        preview: Option<LinkPreview>,
    },
    /// Readable text plus presentation metadata. Raw protocol data stays in the worker.
    Interactive {
        text: String,
        #[serde(default)]
        card: Option<Box<InteractiveCard>>,
    },
    Image {
        caption: Option<String>,
        media: Media,
        /// The short clip of a motion photo.
        #[serde(default)]
        motion: Option<Motion>,
    },
    Video {
        caption: Option<String>,
        media: Media,
        seconds: Option<u32>,
        gif: bool,
        /// A round video message, which WhatsApp calls PTV.
        #[serde(default)]
        note: bool,
    },
    Audio {
        media: Media,
        seconds: Option<u32>,
        voice_note: bool,
        /// Sender-provided 64-bar voice waveform.
        #[serde(default)]
        waveform: Vec<u8>,
    },
    Document {
        media: Media,
        file_name: String,
        caption: Option<String>,
        pages: Option<u32>,
    },
    Sticker {
        media: Media,
        animated: bool,
        /// Embedded sound track for WhatsApp sound stickers (`audioStickerMessage`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audio: Option<StickerAudio>,
    },
    /// A WhatsApp sticker pack shared in a chat. Its stickers download when
    /// someone opens it.
    #[serde(rename = "sticker_pack")]
    StickerPack {
        name: String,
        publisher: String,
        count: u32,
        caption: Option<String>,
    },
    Location {
        latitude: f64,
        longitude: f64,
        name: Option<String>,
        address: Option<String>,
    },
    /// A live location that updates in place as the sender moves. The map
    /// preview rides in `Message.thumbnail`; the shared `(chat, id)` upsert
    /// keeps one bubble per session.
    LiveLocation {
        latitude: f64,
        longitude: f64,
        /// Position accuracy reported by the sender, in metres.
        #[serde(default)]
        accuracy_m: Option<u32>,
        /// Speed in metres per second.
        #[serde(default)]
        speed_mps: Option<f32>,
        /// Heading, degrees clockwise from magnetic north.
        #[serde(default)]
        heading_deg: Option<u32>,
        /// Monotonic ordering guard against out-of-order updates.
        #[serde(default)]
        sequence: i64,
        /// Whether the sender has stopped sharing.
        #[serde(default)]
        ended: bool,
        /// Unix seconds of the latest position, or 0 before any update. The
        /// message keeps its start time so updates do not reorder the chat.
        #[serde(default)]
        updated: i64,
        /// Whether the sender's phone has posted positions this device cannot
        /// read. WhatsApp keeps live locations off linked devices, so the
        /// card holds the last position it was given and says where the
        /// newer ones are.
        #[serde(default)]
        newer_on_phone: bool,
    },
    Contact {
        display_name: String,
        vcard: String,
    },
    Poll {
        question: String,
        options: Vec<String>,
        #[serde(default)]
        state: PollState,
    },
    /// "This message was deleted."
    Revoked,
    /// A disappearing-message timer change, drawn as a centred system row
    /// rather than a bubble. The message's `from_me` and `sender` say who
    /// changed it.
    #[serde(rename = "disappearing_timer")]
    DisappearingTimer {
        /// The new duration in seconds; `0` means the timer was turned off.
        seconds: u32,
    },
    /// Unsupported content with a user-facing description.
    Unsupported {
        what: String,
    },
    /// A message WhatsApp only delivers to the phone, such as view-once
    /// media. Linked devices receive a placeholder that never fills in.
    PhoneOnly {
        view_once: bool,
        /// A live location, which WhatsApp shows only on the phone.
        #[serde(default)]
        live_location: bool,
        /// What a view-once message holds, when it arrived as media this
        /// device may not open rather than as a bare placeholder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        once: Option<OnceMedia>,
    },
    /// A call in this chat, where it falls among the messages, as WhatsApp
    /// shows it. `from_me` on the message says who placed it. Entries WhatsappBro
    /// writes itself carry an id that starts with [`CALL_ENTRY_PREFIX`] and are
    /// never sent anywhere.
    Call {
        video: bool,
        status: CallStatus,
        /// Seconds the call was up; zero when it never was.
        #[serde(default)]
        duration: u64,
        /// A group call.
        #[serde(default)]
        group: bool,
        /// How many people were on the call, this account counted once. `None`
        /// for a one-to-one call, and for a group call whose record does not
        /// name who took part (one filed before this was kept, or a missed-call
        /// notice that carries no roster). Only the number is kept, never who:
        /// no name, number, or id of anyone on the call is stored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        participants: Option<u32>,
    },
}

/// The id prefix of the call entries WhatsappBro files from call records: the
/// calls it handled and the phone's call log. They are local, so no receipt,
/// reaction or deletion is ever sent for them.
pub const CALL_ENTRY_PREFIX: &str = "whatsappbro-call-";

/// The chat id the entries of calls joined through a call link are filed
/// under. No chat has it: such a call belongs to none, so its entries show on
/// the Calls page alone, never in the chat list.
pub const CALL_LINK_CHAT: &str = "whatsappbro-call-link";

/// The id prefix of the disappearing-timer notices WhatsappBro files from live
/// setting changes. They are local system rows, never sent anywhere.
pub const TIMER_NOTICE_PREFIX: &str = "whatsappbro-timer-";

/// Whether `id` is one WhatsappBro made up for a row of its own, which no server
/// ever issued: a call entry, or a disappearing-timer notice. Nothing sent to
/// WhatsApp may name such an id.
pub fn local_message_id(id: &str) -> bool {
    id.starts_with(CALL_ENTRY_PREFIX) || timer_notice_id(id)
}

/// Whether `id` names a disappearing-timer notice.
pub fn timer_notice_id(id: &str) -> bool {
    id.starts_with(TIMER_NOTICE_PREFIX)
}

/// How far apart, in seconds, two entries for one call may be: the phone's
/// call-log message and the call's record are stamped by different clocks.
pub const CALL_ENTRY_WINDOW: i64 = 120;

/// What became of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallStatus {
    /// The two sides talked, so the call's length is real.
    Answered,
    /// Another of this account's devices took it.
    AnsweredElsewhere,
    /// An incoming call nobody picked up.
    Missed,
    /// Refused, by either side.
    Declined,
    /// Another of this account's devices refused it.
    DeclinedElsewhere,
    /// The other phone was on another call.
    Busy,
    /// It never came up, for no reason above.
    Failed,
    /// Outgoing, and nobody answered.
    NoAnswer,
    /// The line went while the call was up.
    ConnectionLost,
}

impl CallStatus {
    /// Whether the call is one to notice: missed, refused, or never up.
    pub fn is_bad(self) -> bool {
        !matches!(self, Self::Answered | Self::AnsweredElsewhere)
    }
}

/// Embedded audio track attached to a WhatsApp sound sticker (`audioStickerMessage`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StickerAudio {
    #[serde(default)]
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(skip)]
    pub state: MediaState,
}

/// The kind of media a view-once message holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnceMedia {
    Photo,
    Video,
    Voice,
    Audio,
}

impl OnceMedia {
    /// The kind of view-once media `content` would be, if it is media that
    /// can be sent to be viewed once.
    pub fn of(content: &Content) -> Option<Self> {
        match content {
            Content::Image { .. } => Some(Self::Photo),
            Content::Video { .. } => Some(Self::Video),
            Content::Audio {
                voice_note: true, ..
            } => Some(Self::Voice),
            Content::Audio { .. } => Some(Self::Audio),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InteractiveCard {
    /// Message text without the action labels, which have their own rows.
    pub body: String,
    pub buttons: Vec<InteractiveButton>,
    pub image: Option<Media>,
    /// Unrenderable attachments, forms, or missing message text.
    pub needs_phone: bool,
    /// Independent carousel cards, in wire order. No protocol ids or keys.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carousel: Vec<InteractiveCard>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InteractiveButton {
    pub label: String,
    /// Validated HTTP(S) target, also retained for older archived cards.
    pub url: Option<String>,
    /// Non-link action. Protocol option ids stay in the worker.
    #[serde(default)]
    pub action: InteractiveAction,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum InteractiveAction {
    #[default]
    Unavailable,
    Reply,
    Copy(String),
    Select(Vec<InteractiveOption>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InteractiveOption {
    pub section: String,
    pub title: String,
    pub description: String,
}

/// Poll information safe to send to the interface; encryption keys stay in the worker.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PollState {
    pub selectable: usize,
    pub counts: Vec<usize>,
    pub selected: Vec<usize>,
    pub voters: usize,
    pub can_vote: bool,
    pub history_complete: bool,
    pub refresh_needed: bool,
    pub refreshing: bool,
    pub refresh_failed: bool,
    /// Latest decrypted votes only. Derived on load, never stored in content JSON.
    #[serde(skip)]
    pub votes: Vec<PollVoter>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PollVoter {
    pub id: String,
    pub name: String,
    pub from_me: bool,
    pub timestamp: i64,
    pub choices: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PollDraft {
    pub question: String,
    pub options: Vec<String>,
    pub multiple: bool,
}

impl Default for PollDraft {
    fn default() -> Self {
        Self {
            question: String::new(),
            options: vec![String::new(); 2],
            multiple: true,
        }
    }
}

impl PollDraft {
    pub fn validated(&self) -> Result<Self, &'static str> {
        let question = self.question.trim().to_owned();
        let options: Vec<String> = self
            .options
            .iter()
            .map(|option| option.trim().to_owned())
            .collect();
        if question.is_empty() || question.chars().count() > 255 {
            return Err("Enter a question of up to 255 characters.");
        }
        if !(2..=12).contains(&options.len())
            || options
                .iter()
                .any(|option| option.is_empty() || option.chars().count() > 100)
        {
            return Err("Add 2–12 answers, each with 1–100 characters.");
        }
        let mut unique = std::collections::HashSet::new();
        if options.iter().any(|option| !unique.insert(option)) {
            return Err("Each answer must be different.");
        }
        Ok(Self {
            question,
            options,
            multiple: self.multiple,
        })
    }

    pub fn selectable(&self) -> usize {
        if self.multiple { self.options.len() } else { 1 }
    }
}

/// The longest group name WhatsApp accepts, in characters.
pub const GROUP_NAME_LIMIT: usize = whatsapp_rust::wacore::iq::groups::GROUP_SUBJECT_MAX_LENGTH;
/// The longest group description WhatsApp takes.
pub const GROUP_DESCRIPTION_LIMIT: usize =
    whatsapp_rust::wacore::iq::groups::GROUP_DESCRIPTION_MAX_LENGTH;

/// WhatsApp's longest live location share, in seconds.
pub const LIVE_LOCATION_LIMIT: i64 = 8 * 60 * 60;

/// One photo or playable clip of a chat, as the archive lists them for the
/// full-window viewer's album (`Command::LoadChatMedia`): what it is, when it
/// arrived, and what a strip or grid needs to draw it before the file itself
/// is loaded. Any view that lists a chat's photos and clips reads these.
#[derive(Clone, Debug)]
pub struct MediaItem {
    pub id: String,
    /// For an interactive message's picture, which one: `None` for the
    /// message's own attachment or a card's header image, and the carousel
    /// card's index otherwise, as `Action::Download` counts them.
    pub card: Option<usize>,
    pub timestamp: i64,
    pub video: bool,
    /// `None` until the attachment is downloaded.
    pub path: Option<std::path::PathBuf>,
    /// The stored thumbnail, drawn instead of decoding the file.
    pub thumbnail: Option<Vec<u8>>,
}

impl MediaItem {
    /// The album items one message holds, in the order it shows them: a photo
    /// or a playable clip, or an interactive message's card images.
    ///
    /// `exists` is asked once per recorded path: an attachment that was deleted
    /// or moved is reported as missing, so the item offers Download again
    /// instead of drawing a dead frame. A downloaded file the viewer cannot
    /// decode (a bmp, a tif) is not an item: the bubble sends it to the system
    /// viewer. A card image is an item only once it is downloaded, as the card
    /// downloads its own pictures.
    pub fn of_content(
        id: &str,
        timestamp: i64,
        content: &Content,
        thumbnail: Option<&[u8]>,
        exists: impl Fn(&Path) -> bool,
    ) -> Vec<MediaItem> {
        let item = |card, video, path, thumbnail: Option<&[u8]>| MediaItem {
            id: id.to_owned(),
            card,
            timestamp,
            video,
            path,
            thumbnail: thumbnail.map(<[u8]>::to_vec),
        };
        if let Some(kind) = content.gallery_kind() {
            let path = content
                .media()
                .and_then(|media| media.path.clone())
                .filter(|path| exists(path));
            if path
                .as_ref()
                .is_some_and(|path| gallery_kind_for_path(path).is_none())
            {
                return Vec::new();
            }
            return vec![item(None, kind == GalleryKind::Video, path, thumbnail)];
        }
        let Content::Interactive {
            card: Some(card), ..
        } = content
        else {
            return Vec::new();
        };
        std::iter::once((None, &**card))
            .chain(
                card.carousel
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| (Some(index), entry)),
            )
            .filter_map(|(index, entry)| {
                let path = entry.image.as_ref()?.path.clone().filter(|path| {
                    gallery_kind_for_path(path) == Some(GalleryKind::Photo) && exists(path)
                })?;
                // Each card keeps its own preview; the header image may only
                // have the message's.
                let preview = entry
                    .thumbnail
                    .as_deref()
                    .or(thumbnail.filter(|_| index.is_none()));
                Some(item(index, false, Some(path), preview))
            })
            .collect()
    }

    /// The album items of a message already in memory, checking its files.
    pub fn of_message(message: &Message) -> Vec<MediaItem> {
        Self::of_content(
            &message.id,
            message.timestamp,
            &message.content,
            message.thumbnail.as_deref(),
            Path::is_file,
        )
    }
}

/// A photo or a playable video, as the in-app viewer album counts them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryKind {
    Photo,
    Video,
}

impl Content {
    /// Whether a live location sent at `sent` has stopped by `now`: its
    /// sender ended it, or it has outlived the longest share.
    pub fn live_location_over(&self, sent: i64, now: i64) -> bool {
        match self {
            Self::LiveLocation { ended, .. } => *ended || now - sent > LIVE_LOCATION_LIMIT,
            _ => false,
        }
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            preview: None,
        }
    }

    /// The first line of the text the archive search looks at that contains
    /// `query`, trimmed, or `None` when no line has it.
    pub fn text_matching(&self, query: &str) -> Option<String> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return None;
        }
        self.searchable_fields()
            .into_iter()
            .flat_map(str::lines)
            .find(|line| line.to_lowercase().contains(&needle))
            .map(|line| line.trim().to_owned())
    }

    /// The text fields the archive search matches (its `SEARCHED_TEXT`), so
    /// a preview is built from the same set.
    fn searchable_fields(&self) -> Vec<&str> {
        match self {
            Self::Text { text, .. } | Self::Interactive { text, .. } => vec![text],
            Self::Image { caption, .. } | Self::Video { caption, .. } => {
                caption.as_deref().into_iter().collect()
            }
            Self::Document {
                file_name, caption, ..
            } => std::iter::once(file_name.as_str())
                .chain(caption.as_deref())
                .collect(),
            Self::StickerPack { name, caption, .. } => std::iter::once(name.as_str())
                .chain(caption.as_deref())
                .collect(),
            Self::Poll { question, .. } => vec![question],
            Self::Contact { display_name, .. } => vec![display_name],
            Self::Location { name, .. } => name.as_deref().into_iter().collect(),
            _ => Vec::new(),
        }
    }

    /// The whole message as [`Self::summary`] would label it: every line of
    /// a text or a photo or video caption. Other content has nothing more
    /// to say than its summary.
    pub fn full_summary(&self) -> String {
        let captioned = |label: &str, caption: &Option<String>| match caption.as_deref() {
            Some(caption) if !caption.trim().is_empty() => format!("{label}: {caption}"),
            _ => label.to_owned(),
        };
        match self {
            Self::Text { text, .. } | Self::Interactive { text, .. } => text.clone(),
            Self::Image { caption, .. } => captioned("Photo", caption),
            Self::Video {
                caption, gif, note, ..
            } => captioned(video_label(*gif, *note), caption),
            _ => self.summary(),
        }
    }

    /// The web addresses in a text message: the preview's, with its title,
    /// then the others written in the text, each once.
    pub fn web_links(&self) -> Vec<(String, Option<String>)> {
        let Self::Text { text, preview } = self else {
            return Vec::new();
        };
        // The preview's address was normalised when it was archived; the
        // ones found in the text are normalised the same way, so an address
        // typed without its scheme is not listed beside its preview.
        let normalise =
            |url: &str| crate::safety::preview_url(url).unwrap_or_else(|| url.to_owned());
        let mut links: Vec<(String, Option<String>)> = Vec::new();
        if let Some(preview) = preview {
            let title = preview
                .title
                .clone()
                .filter(|title| !title.trim().is_empty());
            links.push((normalise(&preview.url), title));
        }
        for url in crate::markup::links(text) {
            let url = normalise(&url);
            if !links.iter().any(|(known, _)| *known == url) {
                links.push((url, None));
            }
        }
        links
    }

    /// Whether the info panel lists this message: a picture, a video, a
    /// document, or text with a web link.
    pub fn listable(&self) -> bool {
        match self {
            Self::Image { .. } | Self::Video { .. } | Self::Document { .. } => true,
            Self::Text { .. } => !self.web_links().is_empty(),
            _ => false,
        }
    }

    /// Whether [`Self::summary`] starts with a content label such as "Photo"
    /// rather than the message's own text.
    pub fn labelled(&self) -> bool {
        !matches!(self, Self::Text { .. } | Self::Interactive { .. })
    }

    /// [`Self::summary`] with its content label in `locale`.
    pub fn summary_in(&self, locale: crate::i18n::Locale) -> String {
        // The duration after the label is a phrase of its own, so the whole
        // line is built in the reader's language rather than only its label.
        if let Self::DisappearingTimer { seconds } = self {
            return disappearing_summary(locale, *seconds);
        }
        let summary = self.summary();
        if self.labelled() {
            localized_summary(locale, &summary).into_owned()
        } else {
            summary
        }
    }

    /// [`Self::full_summary`] with its content label in `locale`.
    pub fn full_summary_in(&self, locale: crate::i18n::Locale) -> String {
        if matches!(self, Self::DisappearingTimer { .. }) {
            return self.summary_in(locale);
        }
        let summary = self.full_summary();
        if self.labelled() {
            localized_summary(locale, &summary).into_owned()
        } else {
            summary
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Text { text, .. } | Self::Interactive { text, .. } => {
                text.lines().next().unwrap_or_default().to_owned()
            }
            Self::Image { caption, .. } => with_caption("Photo", caption),
            Self::Video {
                caption, gif, note, ..
            } => with_caption(video_label(*gif, *note), caption),
            Self::Audio {
                voice_note,
                seconds,
                ..
            } => {
                let label = if *voice_note {
                    "Voice message"
                } else {
                    "Audio"
                };
                match seconds {
                    Some(seconds) => format!("{label} ({})", crate::util::duration(*seconds)),
                    None => label.to_owned(),
                }
            }
            Self::Document { file_name, .. } => format!("Document: {file_name}"),
            Self::Sticker { .. } => "Sticker".to_owned(),
            Self::StickerPack { name, .. } => format!("Sticker pack: {name}"),
            Self::Location { name, .. } => match name {
                Some(name) => format!("Location: {name}"),
                None => "Location".to_owned(),
            },
            Self::LiveLocation { ended, .. } => {
                if *ended {
                    "Live location ended".to_owned()
                } else {
                    "Live location".to_owned()
                }
            }
            Self::Contact { display_name, .. } => format!("Contact: {display_name}"),
            Self::Poll { question, .. } => format!("Poll: {question}"),
            Self::DisappearingTimer { seconds } => {
                crate::util::disappearing_line(crate::i18n::Locale::English, Some(*seconds))
                    .unwrap_or_else(|| "Disappearing messages changed".to_owned())
            }
            Self::Revoked => "This message was deleted".to_owned(),
            Self::Unsupported { what } => format!("Unsupported message ({what})"),
            Self::PhoneOnly {
                live_location: true,
                ..
            } => "Live location".to_owned(),
            Self::PhoneOnly {
                once: Some(kind), ..
            } => match kind {
                OnceMedia::Photo => "View once photo",
                OnceMedia::Video => "View once video",
                OnceMedia::Voice => "View once voice message",
                OnceMedia::Audio => "View once audio",
            }
            .to_owned(),
            Self::PhoneOnly {
                view_once: true, ..
            } => "View once message".to_owned(),
            Self::PhoneOnly { .. } => "Message on your phone".to_owned(),
            Self::Call {
                video,
                status,
                duration,
                ..
            } => {
                let label = match (status, video) {
                    (CallStatus::Missed, false) => "Missed voice call",
                    (CallStatus::Missed, true) => "Missed video call",
                    (_, false) => "Voice call",
                    (_, true) => "Video call",
                };
                if *status == CallStatus::Answered && *duration > 0 {
                    format!(
                        "{label} ({})",
                        // Summaries are English, as every other one is.
                        crate::util::call_length(crate::i18n::Locale::English, *duration)
                    )
                } else {
                    label.to_owned()
                }
            }
        }
    }

    /// Whether this stands in for a message this device could not open.
    pub fn is_placeholder(&self) -> bool {
        matches!(self, Self::Unsupported { .. } | Self::PhoneOnly { .. })
    }

    pub fn media(&self) -> Option<&Media> {
        match self {
            Self::Image { media, .. }
            | Self::Video { media, .. }
            | Self::Audio { media, .. }
            | Self::Document { media, .. }
            | Self::Sticker { media, .. } => Some(media),
            Self::Interactive {
                card: Some(card), ..
            } => card.image.as_ref(),
            _ => None,
        }
    }

    pub fn media_at_mut(&mut self, card_index: Option<usize>) -> Option<&mut Media> {
        match card_index {
            None => self.media_mut(),
            Some(index) => match self {
                Self::Interactive {
                    card: Some(card), ..
                } => card.carousel.get_mut(index)?.image.as_mut(),
                _ => None,
            },
        }
    }

    /// Where this message keeps `path`: `Some(None)` for its own attachment,
    /// `Some(Some(index))` for a carousel card's picture.
    pub fn place_of_file(&self, path: &std::path::Path) -> Option<Option<usize>> {
        let holds = |media: &Media| media.path.as_deref() == Some(path);
        if self.media().is_some_and(holds) {
            return Some(None);
        }
        let Self::Interactive {
            card: Some(card), ..
        } = self
        else {
            return None;
        };
        card.carousel
            .iter()
            .position(|item| item.image.as_ref().is_some_and(holds))
            .map(Some)
    }

    /// Whether this message belongs in the viewer album, and as what.
    ///
    /// A GIF is not a video here: it plays inline as an animation, so it is
    /// left out.
    pub fn gallery_kind(&self) -> Option<GalleryKind> {
        match self {
            Self::Image { .. } => Some(GalleryKind::Photo),
            Self::Video { gif: false, .. } => Some(GalleryKind::Video),
            _ => None,
        }
    }

    /// Carries downloaded file paths over from `old` when rederiving content
    /// from the raw protobuf: the main attachment and each carousel card's image.
    pub fn keep_local_paths(&mut self, old: &Content) {
        if let (Some(new), Some(old)) = (self.media_mut(), old.media()) {
            new.path = old.path.clone();
        }
        if let (
            Self::Image { motion: new, .. },
            Self::Image {
                motion: Some(old), ..
            },
        ) = (&mut *self, old)
        {
            *new = Some(old.clone());
        }
        if let (
            Self::Interactive {
                card: Some(new), ..
            },
            Self::Interactive {
                card: Some(old), ..
            },
        ) = (self, old)
        {
            for (new, old) in new.carousel.iter_mut().zip(&old.carousel) {
                if let (Some(new), Some(old)) = (&mut new.image, &old.image) {
                    new.path = old.path.clone();
                }
            }
        }
    }

    /// Takes the files that `other`, another copy of the same message,
    /// downloaded where this copy has none: the attachment, a motion photo's
    /// clip, and each carousel card's image. A file this copy has stays.
    pub fn fill_local_paths(&mut self, other: &Content) {
        if let (Some(new), Some(old)) = (self.media_mut(), other.media())
            && new.path.is_none()
        {
            new.path = old.path.clone();
        }
        if let (
            Self::Image { motion: new, .. },
            Self::Image {
                motion: Some(old), ..
            },
        ) = (&mut *self, other)
            && new
                .as_ref()
                .is_none_or(|new| new.path.is_none() && old.path.is_some())
        {
            *new = Some(old.clone());
        }
        if let (
            Self::Interactive {
                card: Some(new), ..
            },
            Self::Interactive {
                card: Some(old), ..
            },
        ) = (self, other)
        {
            for (new, old) in new.carousel.iter_mut().zip(&old.carousel) {
                if let (Some(new), Some(old)) = (&mut new.image, &old.image)
                    && new.path.is_none()
                {
                    new.path = old.path.clone();
                }
            }
        }
    }

    /// Forgets every downloaded file of this message kept under `dir`, so
    /// it downloads again: the attachment, a motion photo's clip, and each
    /// carousel card's picture. Files elsewhere, such as a chosen download
    /// folder, are kept.
    pub fn forget_files_in(&mut self, dir: &std::path::Path) {
        let forget = |path: &mut Option<PathBuf>, state: &mut MediaState| {
            if path.as_deref().is_some_and(|path| path.starts_with(dir)) {
                *path = None;
                *state = MediaState::Idle;
            }
        };
        if let Some(media) = self.media_mut() {
            forget(&mut media.path, &mut media.state);
        }
        match self {
            Self::Image {
                motion: Some(motion),
                ..
            } => forget(&mut motion.path, &mut motion.state),
            Self::Interactive {
                card: Some(card), ..
            } => {
                for item in &mut card.carousel {
                    if let Some(media) = item.image.as_mut() {
                        forget(&mut media.path, &mut media.state);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn media_mut(&mut self) -> Option<&mut Media> {
        match self {
            Self::Image { media, .. }
            | Self::Video { media, .. }
            | Self::Audio { media, .. }
            | Self::Document { media, .. }
            | Self::Sticker { media, .. } => Some(media),
            Self::Interactive {
                card: Some(card), ..
            } => card.image.as_mut(),
            _ => None,
        }
    }
}

/// The viewer kind of a file on disk, from its name alone.
pub(crate) fn gallery_kind_for_path(path: &Path) -> Option<GalleryKind> {
    gallery_file(&path.file_name()?.to_string_lossy())
}

/// The viewer kind of a file, from its name. A GIF is an inline animation, not
/// a clip, so it is left out, and a photo is only a format the image crate is
/// built to draw (`jpeg`, `png`, `webp`): a `bmp` or a `tif` opens the viewer
/// and fails to decode, where the system viewer draws it.
fn gallery_file(file_name: &str) -> Option<GalleryKind> {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())?;
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" => Some(GalleryKind::Photo),
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "3gp" | "3gpp" => Some(GalleryKind::Video),
        _ => None,
    }
}

/// What a video is called in previews.
fn video_label(gif: bool, note: bool) -> &'static str {
    if gif {
        "GIF"
    } else if note {
        "Video message"
    } else {
        "Video"
    }
}

/// The labels a summary of content other than text starts with. Summaries
/// are made in English where the archive and the worker build them, and
/// [`localized_summary`] translates the label when one is shown.
const SUMMARY_LABELS: [&str; 26] = [
    "Photo",
    "Video",
    "GIF",
    "Video message",
    "Voice message",
    "Audio",
    "Document",
    "Sticker",
    "Sticker pack",
    "Location",
    "Live location",
    "Live location ended",
    "Contact",
    "Poll",
    "This message was deleted",
    "Unsupported message",
    "View once photo",
    "View once video",
    "View once voice message",
    "View once audio",
    "View once message",
    "Message on your phone",
    "Missed voice call",
    "Missed video call",
    "Voice call",
    "Video call",
];

/// A summary label in `locale`. Literal calls, so xgettext extracts each.
fn summary_label(
    locale: crate::i18n::Locale,
    label: &'static str,
) -> std::borrow::Cow<'static, str> {
    use crate::i18n::gettext;
    match label {
        "Photo" => gettext(locale, "Photo"),
        "Video" => gettext(locale, "Video"),
        "GIF" => gettext(locale, "GIF"),
        "Video message" => gettext(locale, "Video message"),
        "Voice message" => gettext(locale, "Voice message"),
        "Audio" => gettext(locale, "Audio"),
        "Document" => gettext(locale, "Document"),
        "Sticker" => gettext(locale, "Sticker"),
        "Sticker pack" => gettext(locale, "Sticker pack"),
        "Location" => gettext(locale, "Location"),
        "Live location" => gettext(locale, "Live location"),
        "Live location ended" => gettext(locale, "Live location ended"),
        "Contact" => gettext(locale, "Contact"),
        "Poll" => gettext(locale, "Poll"),
        "This message was deleted" => gettext(locale, "This message was deleted"),
        "Unsupported message" => gettext(locale, "Unsupported message"),
        "View once photo" => gettext(locale, "View once photo"),
        "View once video" => gettext(locale, "View once video"),
        "View once voice message" => gettext(locale, "View once voice message"),
        "View once audio" => gettext(locale, "View once audio"),
        "View once message" => gettext(locale, "View once message"),
        "Message on your phone" => gettext(locale, "Message on your phone"),
        "Missed voice call" => gettext(locale, "Missed voice call"),
        "Missed video call" => gettext(locale, "Missed video call"),
        "Voice call" => gettext(locale, "Voice call"),
        "Video call" => gettext(locale, "Video call"),
        _ => std::borrow::Cow::Borrowed(label),
    }
}

/// A timer change's line in `locale`, as the chat list and a notification
/// show it: "Disappearing messages: 7 days", both parts translated.
fn disappearing_summary(locale: crate::i18n::Locale, seconds: u32) -> String {
    // A known duration always reads, so the label alone is only a fallback.
    crate::util::disappearing_line(locale, Some(seconds))
        .unwrap_or_else(|| crate::i18n::gettext(locale, "Disappearing messages").into_owned())
}

/// `summary` with the content label it starts with, such as "Photo" or
/// "Voice message", in `locale`. What follows the label (a caption, a file
/// name, a length) stays as it is. A summary of text must not come here: a
/// message that reads "Location: home" is the sender's words.
pub fn localized_summary(locale: crate::i18n::Locale, summary: &str) -> std::borrow::Cow<'_, str> {
    // The longest label that fits, so "Video message" is not read as "Video".
    let label = SUMMARY_LABELS
        .into_iter()
        .filter(|label| {
            summary.strip_prefix(label).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with(": ") || rest.starts_with(" (")
            })
        })
        .max_by_key(|label| label.len());
    let Some(label) = label else {
        return std::borrow::Cow::Borrowed(summary);
    };
    let translated = summary_label(locale, label);
    if translated == label {
        return std::borrow::Cow::Borrowed(summary);
    }
    std::borrow::Cow::Owned(format!("{translated}{}", &summary[label.len()..]))
}

/// `label: caption` with the caption whole, for a row that wraps it.
fn with_caption(label: &str, caption: &Option<String>) -> String {
    match caption
        .as_deref()
        .and_then(|caption| caption.lines().next())
    {
        Some(caption) if !caption.is_empty() => format!("{label}: {caption}"),
        _ => label.to_owned(),
    }
}

/// Maximum size of an attachment downloaded without the reader asking.
pub(crate) const ATTACHMENT_DOWNLOAD_LIMIT: u64 = 64 * 1024 * 1024;

mod types;
pub use types::*;

#[cfg(test)]
mod tests;
