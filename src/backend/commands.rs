use super::*;

#[derive(Debug)]
pub enum Command {
    FetchBlocklist,
    SetBlocked {
        chat: ChatId,
        blocked: bool,
    },
    /// Internal replies from the library, bound to the requesting session.
    BlocklistFetched {
        generation: u64,
        result: Result<Vec<ChatId>, ()>,
    },
    BlockedSet {
        generation: u64,
        chat: ChatId,
        blocked: bool,
        result: Result<(), ()>,
    },
    RefreshPoll {
        chat: ChatId,
        message: String,
    },
    PollHistoryFailed {
        chat: ChatId,
        message: String,
        requested: std::time::Instant,
    },
    CreatePoll {
        chat: ChatId,
        draft: PollDraft,
    },
    PollCreated {
        chat: ChatId,
        draft: PollDraft,
        result: Result<CreatedPoll, String>,
    },
    VotePoll {
        chat: ChatId,
        message: String,
        choices: Vec<usize>,
    },
    PollVoted {
        chat: ChatId,
        message: String,
        choices: Vec<usize>,
        at: i64,
        result: Result<String, String>,
    },
    PollDecoded {
        vote: crate::archive::PollVote,
        choices: Option<Vec<usize>>,
    },
    SendText {
        chat: ChatId,
        text: String,
        quoting: Option<crate::model::ReplyTarget>,
        mentions: Vec<String>,
        /// A preview built here for the first link in `text`.
        preview: Option<crate::model::ComposedPreview>,
    },
    /// Reads the page behind a link in the composer; answered by
    /// [`Event::LinkPreview`]. A newer request replaces an unfinished one.
    FetchLinkPreview {
        url: String,
    },
    SendLocation {
        chat: ChatId,
        latitude: f64,
        longitude: f64,
        quoting: Option<crate::model::ReplyTarget>,
    },
    ReplyInteractive {
        chat: ChatId,
        message: String,
        button: usize,
        choice: Option<usize>,
    },
    /// Forwards archived messages to each chat in `to_chats`, oldest first.
    /// The whole batch is refused when it names more chats than
    /// [`forward_limit`](crate::model::forward_limit) allows for these messages.
    Forward {
        from_chat: ChatId,
        messages: Vec<String>,
        to_chats: Vec<ChatId>,
    },
    /// Asks how many chats these messages may be forwarded to at once,
    /// answered with [`Event::ForwardLimit`].
    ForwardLimit {
        from_chat: ChatId,
        messages: Vec<String>,
    },
    /// Updates our typing state in a chat.
    Composing {
        chat: ChatId,
        composing: bool,
    },
    SetChatExportAllowed(bool),
    ExportChat {
        request: u64,
        chat: ChatId,
        include_media: bool,
    },
    CancelChatExport,
    ChatExportTarget {
        request: u64,
        include_media: bool,
        target: Option<PathBuf>,
    },
    ChatExportProgress {
        request: u64,
        counts: crate::archive::chat_export::Counts,
    },
    ChatExportFinished {
        request: u64,
        result: Result<Option<(PathBuf, crate::archive::chat_export::Counts)>, String>,
    },
    /// Stores the open chat's unsent text, so it survives a restart.
    SaveDraft {
        chat: ChatId,
        text: String,
    },
    /// Marks a visible chat read and optionally sends receipts.
    MarkRead {
        chat: ChatId,
        receipts: bool,
    },
    /// Marks a chat with nothing pending as unread, here and on the phone.
    MarkUnread(ChatId),
    /// Follows one of our group messages' receipts while "Message info" is
    /// open, or stops following with `None`.
    WatchReceipts(Option<(ChatId, String)>),
    /// Result of a private read-state update to the other linked devices.
    ReadSyncFinished {
        chat: ChatId,
        through: i64,
        success: bool,
    },
    /// Result of an unread mark sent to the other linked devices, keyed by
    /// when the mark was made.
    UnreadSyncFinished {
        chat: ChatId,
        marked_at: i64,
        success: bool,
    },
    /// Loads archived chat messages before an optional boundary.
    LoadChat {
        chat: ChatId,
        before: Option<PageKey>,
    },
    /// Asks for one chat's active pins, for the line under its header.
    LoadPins(ChatId),
    /// Requests messages before the archive's earliest message. `explicit`
    /// marks a request the reader made by scrolling to the top: only those
    /// report a phone that did not answer, since automatic requests (short
    /// or empty chats) are often legitimately left unanswered.
    FetchOlder {
        chat: ChatId,
        explicit: bool,
    },
    /// Requests phone history immediately before an archived message to repair
    /// gaps or ordering inside an already loaded conversation.
    ReloadHistory {
        chat: ChatId,
        message: String,
    },
    /// Whether the background may fetch older history, and the chat the reader
    /// has open, so it is asked for its older messages first.
    SetHistoryPrefetch {
        on: bool,
        focused: Option<ChatId>,
    },
    /// A page of the chat's photos and playable videos, answered by
    /// `Event::ChatMedia`. `None` asks for the newest page; `around` centres it
    /// on one message, so a viewer opened on a photo older than the newest
    /// page still has an album to step through. Any view that lists a chat's
    /// photos and clips (the viewer's album, a chat's media panel) asks this
    /// way and tells its answer apart by `chat` and `around`.
    LoadChatMedia {
        chat: ChatId,
        around: Option<String>,
    },
    Download {
        /// Asked for by the reader: no size limit, a deadline that grows
        /// with the file.
        manual: bool,
        card: Option<usize>,
        chat: ChatId,
        message: String,
    },
    /// Downloads a motion photo's clip.
    DownloadMotion {
        chat: ChatId,
        message: String,
    },
    /// Downloads a sound sticker's embedded audio track into the cache.
    DownloadStickerAudio {
        chat: ChatId,
        message: String,
    },
    /// Requests a profile picture; `full` selects the info-dialog size.
    FetchAvatar {
        id: String,
        full: bool,
    },
    /// Loads archived messages from `id` through the current page.
    LoadUntil {
        chat: ChatId,
        id: String,
        before: PageKey,
    },
    /// Searches visible archived message text.
    SearchMessages {
        query: String,
    },
    /// Searches one chat, optionally inside a Unix-second day range.
    SearchChatMessages {
        chat: ChatId,
        query: String,
        from: Option<i64>,
        until: Option<i64>,
    },
    /// Stars or unstars one archived message.
    SetStar {
        chat: ChatId,
        message: String,
        starred: bool,
    },
    /// Asks for the starred messages.
    LoadStarred,
    /// Result of a star or unstar request.
    Starred {
        chat: ChatId,
        message: String,
        starred: bool,
        /// Which attempt this answer belongs to. A later click or a phone
        /// update wins, and this answer is ignored.
        generation: u64,
        /// The account that asked. A request that outlives its account must
        /// not write the next one, whose generations start over.
        session: u64,
        result: Result<(), String>,
    },
    /// Lists one chat's pictures, videos, documents and links for the info
    /// panel. `request` comes back with the answer, so a late answer to an
    /// earlier request is told apart from the one being waited for.
    ListChatShared {
        chat: ChatId,
        request: u64,
    },
    /// Creates an archive chat before its first message is sent.
    EnsureChat {
        chat: ChatId,
        name: String,
    },
    /// Internal: the id a phone-history request went out under, which the
    /// phone's answer names. `serial` is the worker's number for the request.
    OlderSent {
        chat: ChatId,
        serial: u64,
        request: String,
    },
    /// Internal result for a failed phone-history request.
    OlderFailed {
        chat: ChatId,
        serial: u64,
        error: String,
    },
    /// Internal group-metadata failure.
    GroupInfoFailed {
        chat: ChatId,
        request_generation: u64,
        /// Whether the server refusal is permanent.
        permanent: bool,
    },
    EditText {
        chat: ChatId,
        id: String,
        text: String,
        mentions: Vec<String>,
    },
    /// Internal: WhatsApp's answer to an edit sent from here. The archive
    /// takes the new text only once WhatsApp accepts it.
    EditSettled {
        chat: ChatId,
        id: String,
        /// Orders edits sent from here, so a late answer to an older one
        /// cannot replace a newer one.
        generation: u64,
        accepted: Result<(crate::model::Content, Vec<crate::model::MentionRef>), String>,
    },
    Revoke {
        chat: ChatId,
        id: String,
    },
    DeleteLocal {
        chat: ChatId,
        id: String,
    },
    /// Completion of the account's deletion sync, before removing our copy.
    MessageDeletedForMe {
        generation: u64,
        chat: ChatId,
        id: String,
        outcome: MessageRemovalOutcome,
    },
    /// Selects files with the desktop picker for the composer. `documents`
    /// stages them to go as documents, pictures included.
    PickFiles {
        chat: ChatId,
        documents: bool,
    },
    /// Sends files with the caption on the first.
    SendFiles {
        chat: ChatId,
        paths: Vec<PathBuf>,
        /// Sends every file as a document with its original bytes, instead
        /// of turning pictures, videos and audio into media messages.
        documents: bool,
        /// Sends the one supported photo as a WhatsApp view-once message.
        view_once: bool,
        caption: Option<String>,
        mentions: Vec<String>,
        /// The message the first file replies to.
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Sends a clipboard image as straight-alpha RGBA.
    SendImage {
        chat: ChatId,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        /// Sends this pasted picture as a WhatsApp view-once message.
        view_once: bool,
        caption: Option<String>,
        mentions: Vec<String>,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Syncs chat mute state. `Some(0)` is indefinite and `None` unmutes.
    SetMuted(ChatId, Option<i64>),
    /// Locks or unlocks a chat (the locked folder).
    SetLocked(ChatId, bool),
    /// Creates a label; the worker owns the clock for its id.
    CreateLabel {
        name: String,
        color_hex: String,
    },
    /// Renames and recolours a label.
    UpdateLabel {
        id: String,
        name: String,
        color_hex: String,
    },
    /// Deletes a label and takes it off every chat.
    DeleteLabel(String),
    /// Replaces the labels of one chat.
    SetChatLabels {
        chat: ChatId,
        labels: Vec<String>,
    },
    /// Normalizes, encodes, and sends mono 48 kHz push-to-talk audio.
    SendVoice {
        chat: ChatId,
        samples: Vec<f32>,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Places a 1:1 call, or starts a call in a group for a group chat, offering video from the
    /// first frame when asked.
    ///
    /// `generation` is the one the window already drew the call under, and `cancel` is set when
    /// the reader hangs up before the offer has gone out, so the peer is never rung for it.
    StartCall {
        chat: ChatId,
        video: bool,
        generation: u64,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    },
    /// Joins a call link by its token, with video for a video call's link. `generation` and
    /// `cancel` are what [`Command::StartCall`] carries.
    JoinCallLink {
        token: String,
        video: bool,
        generation: u64,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    },
    /// Answers the ringing incoming call with the real `<accept>`.
    AnswerCall,
    /// Declines the ringing incoming call with the real `<reject>`.
    DeclineCall,
    /// Ends the current call.
    HangupCall,
    /// Mutes or unmutes the current call's microphone through the engine.
    SetCallMuted(bool),
    /// Turns the current call's camera on or off.
    SetCallCamera(bool),
    /// Rebinds the current call's microphone; `None` is the system default.
    SetCallMicrophone(Option<String>),
    /// Rebinds the current call's speaker; `None` is the system default.
    SetCallSpeaker(Option<String>),
    /// Switches the current call's camera node.
    SetCallCameraDevice(Option<String>),
    /// Lists the microphones, speakers and cameras the call screen offers.
    RefreshCallDevices,
    /// Reads the account's call entries for the Calls page.
    LoadCallLog,
    /// Queries WhatsApp's WASS (Muse AI) and first-party bot directories.
    LoadAiBots,
    /// Worker-internal reply once [`Command::LoadAiBots`] finishes.
    AiBotsLoaded {
        bots: Vec<crate::model::AiBot>,
        error: Option<String>,
    },
    /// Worker-internal reply once WASA root secrets have been synced from
    /// `regular_high` AppState for Hatch / Muse AI chats.
    WasaSecretsLoaded {
        /// `(chat_jid, active_target_id, root_secret, epoch)`.
        secrets: Vec<(ChatId, String, [u8; 32], i64)>,
    },
    /// Loads active (24-hour) WhatsApp Status updates from the archive.
    LoadStatuses,
    /// Marks one status viewed locally and sends a read receipt to WhatsApp.
    MarkStatusViewed {
        author: ChatId,
        id: String,
    },
    /// Downloads media (photo or video) for an incoming status update.
    DownloadStatusMedia {
        id: String,
    },
    /// Worker-internal reply once a status media download finishes.
    StatusMediaDownloaded {
        id: String,
        result: Result<PathBuf, String>,
    },
    /// Posts a new text status update to the account's status audience.
    PostTextStatus {
        text: String,
        background_argb: u32,
        font: i32,
    },
    /// Posts a new photo or video status update from disk.
    PostMediaStatus {
        path: PathBuf,
        caption: String,
    },
    /// Worker-internal reply once a status post succeeds.
    StatusPosted {
        item: crate::model::StatusItem,
        raw: Vec<u8>,
    },
    /// Worker-internal reply when a status post fails.
    StatusPostFailed {
        error: String,
    },
    /// Deletes (revokes) one of our own status updates.
    DeleteStatus {
        id: String,
    },
    /// Replies to a contact's status by sending a quoted DM to the author.
    ReplyToStatus {
        author: ChatId,
        status_id: String,
        text: String,
    },
    /// Sends a played receipt for a voice message.
    MarkPlayed {
        chat: ChatId,
        message: String,
        sender: String,
        receipts: bool,
    },
    /// Sends a WebP sticker.
    SendSticker {
        chat: ChatId,
        path: PathBuf,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Saves a sticker file.
    SaveSticker {
        path: PathBuf,
    },
    /// Internal: the phone received one favorite change, or refused it.
    FavoritePushed {
        hash: String,
        updated_at: i64,
        result: Result<Vec<u8>, String>,
    },
    /// Internal: every queued favorite change was sent.
    FavoritesPushed,
    /// Internal: the one-time replay of the phone's favorites finished.
    FavoritesRecovered {
        complete: bool,
    },
    /// Internal: the one-time replay of the phone's contacts, for the first
    /// names saved before WhatsappBro kept them, finished.
    FirstNamesRecovered {
        complete: bool,
    },
    /// Internal: the one-time replay of the phone's stars, for those made
    /// before WhatsappBro followed them, finished.
    StarsRecovered {
        complete: bool,
    },
    /// Internal: a favorite from the phone finished downloading.
    FavoriteFetched {
        hash: String,
        result: Result<PathBuf, String>,
    },
    /// Takes a sticker out of Recent here and on the phone.
    RemoveRecentSticker {
        path: PathBuf,
    },
    /// Removes a saved sticker.
    ForgetSticker {
        path: PathBuf,
    },
    /// Imports a pack from a signal.art link.
    ImportStickerUrl {
        url: String,
    },
    /// Selects and imports a .wastickers or zip archive.
    PickStickerArchive,
    /// Asks for an audio file to use as a notification sound.
    PickNotificationSound {
        mention: bool,
    },
    /// Stores a chat's own notification sound.
    SetChatSound {
        chat: ChatId,
        sound: Option<crate::settings::NotificationSound>,
    },
    /// Asks for an audio file for one chat's notifications.
    PickChatSound(ChatId),
    /// Stores a chat's own voice message speed.
    SetChatVoiceSpeed {
        chat: ChatId,
        speed: Option<f32>,
    },
    /// Changes a chat's disappearing-message timer; `0` turns it off.
    SetDisappearingTimer {
        chat: ChatId,
        seconds: u32,
    },
    /// Internal: a disappearing-timer change went out. `Ok` carries the sent
    /// message's id and setting time, whose server ack decides whether the
    /// timer is written. `session` identifies the account this completion
    /// belongs to.
    TimerSet {
        chat: ChatId,
        session: u64,
        seconds: u32,
        result: Result<(String, i64), String>,
    },
    /// Asks for a folder for new downloads.
    PickDownloadFolder,
    /// Asks for a wallpaper image and copies it into the state directory.
    PickWallpaperImage,
    /// Deletes the copied wallpaper image.
    RemoveWallpaperImage,
    /// Changes our display name and About text; `None` keeps the current one.
    SetProfile {
        name: Option<String>,
        about: Option<String>,
    },
    /// Asks for a picture and makes it our profile picture.
    PickProfilePicture,
    /// Internal: a picked picture, cropped and encoded as JPEG.
    SetProfilePicture(Vec<u8>),
    /// Renames a group on WhatsApp, for everyone in it.
    SetGroupName {
        chat: ChatId,
        name: String,
    },
    /// Changes a group's description on WhatsApp; empty removes it.
    SetGroupDescription {
        chat: ChatId,
        description: String,
    },
    /// Asks for a picture and makes it the group's photo.
    PickGroupPicture(ChatId),
    /// Sets the group's photo to a JPEG, or removes it with `None`.
    SetGroupPicture {
        chat: ChatId,
        jpeg: Option<Vec<u8>>,
    },
    /// Asks for a picture for a group being created, and answers with
    /// `Event::NewGroupPicture`: cropped and encoded as a group photo is.
    PickNewGroupPicture,
    /// Creates a group with us as its admin, answered by `Event::GroupCreated`.
    /// `members` are canonical chat ids; `picture` a staged JPEG from
    /// `PickNewGroupPicture`, set once the group exists.
    CreateGroup {
        request: u64,
        subject: String,
        members: Vec<ChatId>,
        picture: Option<std::path::PathBuf>,
    },
    /// Internal: WhatsApp answered `CreateGroup`.
    GroupCreated {
        request: u64,
        result: Result<CreatedGroup, crate::new_group::CreateFailure>,
        picture: Option<std::path::PathBuf>,
    },
    /// Asks for a group's invite link, answered by `Event::GroupInviteLink`;
    /// `reset` revokes the old link first, for admins.
    GroupInviteLink {
        chat: ChatId,
        reset: bool,
    },
    /// Adds people to a group, answered by `Event::GroupMembersAdded`.
    /// `members` are canonical chat ids.
    AddGroupMembers {
        chat: ChatId,
        members: Vec<ChatId>,
    },
    /// Changes one of a group's permissions, for its admins: `members`
    /// true lets every member (for approval, turns it on).
    SetGroupPermission {
        chat: ChatId,
        permission: crate::group_admin::Permission,
        members: bool,
    },
    /// Makes a member an admin, dismisses one, or removes them.
    ChangeGroupMember {
        chat: ChatId,
        member: ChatId,
        change: crate::group_admin::MemberChange,
    },
    /// Internal: WhatsApp answered one of the group management commands.
    GroupManaged {
        chat: ChatId,
        answer: GroupAnswer,
    },
    /// Internal: WhatsApp answered a change to a group's name, photo or
    /// timer. `session` is the account session the change was sent under; a
    /// completion from a departed session is discarded.
    GroupEdited {
        chat: ChatId,
        edit: GroupEdit,
        session: u64,
        result: Result<(), String>,
    },
    /// Internal: the server accepted a profile change.
    ProfileSaved {
        name: Option<String>,
        about: Option<String>,
        picture: bool,
    },
    /// Where new downloads go; `None` is the cache.
    SetDownloadFolder(Option<std::path::PathBuf>),
    /// Whether archived chats stay archived when a new message arrives or is
    /// sent; when not, a new message unarchives the chat here.
    SetKeepChatsArchived(bool),
    /// The machine woke up from sleep: a link open across it can still look
    /// established while nothing arrives, so reconnect it now.
    Resumed,
    /// Asks where to save a copy of an attachment, then copies it there.
    SaveAttachmentAs {
        source: std::path::PathBuf,
        name: String,
    },
    /// The reader tried to open this message's attachment and its file is
    /// gone: finds it again or lets it download again.
    AttachmentMissing {
        chat: ChatId,
        message: String,
        card: Option<usize>,
        path: PathBuf,
    },
    /// Opens the log, or shows it in its folder, off the interface thread;
    /// only a failure reports back.
    OpenLog(PathBuf),
    /// Asks for one folder, then saves every named attachment into it.
    SaveAttachments {
        files: Vec<(std::path::PathBuf, String)>,
    },
    /// Reads and decodes an image file off the UI thread for clipboard writing.
    PrepareClipboardImage(PathBuf),
    /// Deletes an imported pack directory.
    DeleteStickerPack {
        dir: PathBuf,
    },
    /// Internal pack-import result. An empty error means the picker was canceled.
    StickerPackImported {
        result: Result<String, String>,
    },
    /// Downloads a sticker pack shared in a chat so it can be viewed.
    ViewStickerPack {
        chat: ChatId,
        message: String,
    },
    /// Internal: a shared sticker pack finished downloading.
    StickerPackViewed {
        result: Result<(StickerPack, String), String>,
    },
    /// Copies a viewed pack into the packs here.
    AddStickerPack {
        dir: PathBuf,
        name: String,
    },
    /// Sends a pack as a WhatsApp sticker pack message.
    SendStickerPack {
        chat: ChatId,
        dir: PathBuf,
    },
    /// Chooses a picture to make a sticker from.
    PickStickerPicture,
    /// Internal: the chosen picture, its size, and whether it has see-through
    /// pixels; or an empty error when the choice was cancelled.
    StickerPicturePicked {
        result: Result<(PathBuf, u32, u32, bool), String>,
    },
    /// Makes a sticker from a picture, then adds it to favorites or, with a
    /// chat, sends it there.
    MakeSticker {
        source: PathBuf,
        crop: crate::model::StickerCrop,
        transparent: bool,
        emojis: Vec<String>,
        chat: Option<ChatId>,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Internal: a made sticker, and where it goes.
    StickerMade {
        result: Result<PathBuf, String>,
        chat: Option<ChatId>,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Builds a bounded pasted-picture preview away from the UI thread.
    PreparePicturePreview {
        target: crate::app::AttachmentId,
        width: usize,
        height: usize,
        rgba: Arc<Vec<u8>>,
    },
    /// Internal: the bounded preview produced by a blocking worker.
    PicturePreviewReady {
        target: crate::app::AttachmentId,
        image: Option<egui::ColorImage>,
    },
    /// Reads a staged picture's size, so the cropper can open on it.
    InspectPicture {
        target: crate::app::AttachmentId,
        path: PathBuf,
    },
    /// Internal: the inspected picture's size, or why it could not be read.
    PictureInspected {
        target: crate::app::AttachmentId,
        result: Result<(u32, u32), String>,
    },
    /// Turns and crops a staged picture, writing the result beside the media
    /// cache so it can be sent in place of the original.
    ApplyPictureEdit {
        target: crate::app::AttachmentId,
        source: crate::model::PictureSource,
        width: u32,
        height: u32,
        crop: crate::model::PictureCrop,
        turns: u8,
    },
    /// Internal: the edited picture, ready to replace the staged attachment.
    PictureEdited {
        target: crate::app::AttachmentId,
        result: Result<PathBuf, String>,
    },
    /// Creates an empty local sticker pack under the given name.
    CreateStickerPack {
        name: String,
    },
    /// Files a sticker into a local pack by its content, or takes it out.
    /// The sticker's own file stays where it is.
    SetStickerPack {
        pack: PathBuf,
        sticker: PathBuf,
        member: bool,
    },
    /// Saves a name through contact sync. `first_name` is the short display
    /// name; `to_phone` also adds it to the phone's address book.
    SaveContact {
        id: String,
        full_name: String,
        first_name: Option<String>,
        to_phone: bool,
    },
    /// Internal contact-save result.
    ContactSaved {
        generation: u64,
        id: String,
        name: String,
        first_name: Option<String>,
        error: Option<String>,
    },
    /// Checks a number, optionally saves it, and opens its chat.
    NewContact {
        request: u64,
        phone: String,
        full_name: Option<String>,
        first_name: Option<String>,
        to_phone: bool,
    },
    /// Internal number-lookup result.
    ContactChecked {
        generation: u64,
        request: u64,
        phone: String,
        full_name: Option<String>,
        first_name: Option<String>,
        to_phone: bool,
        /// The number WhatsApp has the account under, which can differ from `phone`; `None`
        /// when the number is not on WhatsApp.
        registered: Result<Option<String>, String>,
    },
    /// Downloads and sends a GIF as a short looping video.
    SendGif {
        chat: ChatId,
        gif: Gif,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Searches GIPHY or lists trending results for an empty query.
    SearchGifs {
        query: String,
        key: String,
        offset: usize,
        request: u64,
    },
    /// Downloads one GIF result's animated preview when its tile shows.
    FetchGifAnimation {
        id: String,
        url: String,
        extension: String,
    },
    /// Loads recent and saved stickers for the picker.
    RecentStickers,
    React {
        chat: ChatId,
        message: String,
        emoji: String,
    },
    SetArchived(ChatId, bool),
    Archived {
        chat: ChatId,
        archived: bool,
        at: i64,
        request: u64,
        result: Result<(), ()>,
    },
    /// Leaves a group or channel. `archive` also hides the chat in Archived.
    LeaveGroup {
        chat: ChatId,
        archive: bool,
    },
    /// Deletes a chat on the phone, then here once the phone agreed.
    DeleteChat(ChatId),
    /// Whether the phone deleted a chat requested through `DeleteChat`.
    ChatDeleted {
        chat: ChatId,
        deleted: bool,
        through: i64,
    },
    /// Clears a chat's messages on the phone, then here once the phone
    /// agreed. The chat itself stays.
    ClearChat(ChatId),
    /// Whether the phone cleared a chat requested through `ClearChat`.
    ChatCleared {
        chat: ChatId,
        cleared: bool,
        through: i64,
    },
    SetPinned(ChatId, bool),
    /// Pins or unpins one message for everyone in the chat.
    SetMessagePinned {
        chat: ChatId,
        message: String,
        pinned: bool,
    },
    /// Result of a pin or unpin request.
    MessagePinned {
        chat: ChatId,
        message: String,
        pinned: bool,
        /// When the click was made. An older answer cannot overwrite a newer one.
        at: i64,
        /// Which attempt this answer belongs to.
        generation: u64,
        /// The link the request was sent on: an answer that outlives a
        /// logout must not write the next account's archive.
        session: u64,
        expires_at: i64,
        result: Result<(), String>,
    },
    /// Marks a chat as a favorite, or removes the mark, here and on the phone.
    SetFavorite(ChatId, bool),
    /// The phone answered a favorites list sent at `at` holding the queued
    /// changes up to `through`.
    FavoritesSent {
        through: i64,
        at: i64,
        success: bool,
    },
    PairWithPhone(String),
    /// Unlinks the device remotely and locally.
    Unlink,
    /// Unlinks this account and deletes its local folders.
    RemoveAccount,
    Reconnect,
    /// Starts a fresh WhatsApp client over the same device store, for a link
    /// the library ended for good (a spent QR-only pairing) and that a
    /// reconnect therefore cannot revive.
    Relink,
    /// Use this proxy setting and reconnect. Empty follows the environment.
    SetProxy(String),
    /// Sets aside an unreadable archive and the linked session, then starts
    /// over with a new archive and a new link.
    StartOverArchive,
    /// Whether the person is looking at WhatsappBro. While they are not, the
    /// linked phone keeps receiving push notifications.
    SetOnline(bool),
    Shutdown,
    /// Internal send result.
    Sent {
        chat: ChatId,
        id: String,
        error: Option<String>,
    },
    /// Internal attachment-download result.
    Downloaded {
        card: Option<usize>,
        chat: ChatId,
        id: String,
        result: Result<PathBuf, String>,
    },
    /// Internal motion-clip download result.
    MotionDownloaded {
        chat: ChatId,
        id: String,
        result: Result<PathBuf, String>,
    },
    /// Internal sound-sticker audio download result.
    StickerAudioDownloaded {
        chat: ChatId,
        id: String,
        result: Result<PathBuf, String>,
    },
    /// Internal recent-sticker download result.
    StickerFetched {
        hash: String,
        result: Result<PathBuf, String>,
    },
    /// Internal profile-picture result.
    AvatarFetched {
        id: String,
        full: bool,
        path: Option<PathBuf>,
    },
    /// Internal retryable profile-picture failure.
    AvatarFailed {
        id: String,
        full: bool,
    },
    /// Internal account about-text result.
    MeInfo {
        about: Option<String>,
    },
    /// Internal GIPHY result.
    GifResults {
        query: String,
        offset: usize,
        request: u64,
        results: Result<GifPage, GifError>,
    },
    /// Internal GIF animated-preview result.
    GifAnimated {
        id: String,
        path: Option<PathBuf>,
    },
    /// Measures this account's media cache for Settings, answered by
    /// `Event::StorageStats` with the same `token`.
    LoadStorageStats {
        token: u64,
    },
    /// Deletes the files in this account's media cache, never the archive,
    /// so attachments download again when viewed. Answered like
    /// `LoadStorageStats`, with `cleared` set.
    ClearMediaCache {
        token: u64,
    },
    /// Internal: a measurement made off the runtime, after a clear when
    /// `cleared`.
    StorageMeasured {
        stats: Option<StorageStats>,
        token: u64,
        cleared: bool,
    },
    /// Internal file-picker result.
    Picked {
        chat: ChatId,
        paths: Vec<PathBuf>,
        documents: bool,
    },
    /// Internal uploaded attachment ready for archiving and sending.
    Outbound {
        chat: ChatId,
        row: Box<Message>,
        raw: Vec<u8>,
        /// Its place in the chat's line, for an attachment that waits for the
        /// one staged before it.
        turn: Option<SendTurn>,
    },
    /// Phone numbers a group's metadata named, as (privacy id, number).
    LearnNumbers(Vec<(String, String)>),
    /// Internal send audience. The sender waits for it to be archived.
    GroupRecipients {
        chat: ChatId,
        id: String,
        recipients: Vec<String>,
        lids: Vec<(String, String)>,
        stored: tokio::sync::mpsc::UnboundedSender<bool>,
    },
    /// Internal group metadata result.
    GroupInfo {
        chat: ChatId,
        /// Metadata request operation that produced this reply.
        request_generation: u64,
        name: Option<String>,
        description: String,
        /// Description notice generation when this metadata was requested.
        description_generation: u64,
        participants: Vec<String>,
        read_only: bool,
        ephemeral_expiration: Option<u32>,
        ephemeral_setting_timestamp: Option<i64>,
        /// The chat's leave generation when this metadata was asked for. A
        /// snapshot older than a confirmed leave cannot undo it.
        leave_generation: u64,
        /// Whether only admins may edit the group's name and photo.
        info_locked: bool,
        /// Whether we are an admin of the group.
        admin: bool,
        /// The chat's rename generation when this metadata was asked for. A
        /// snapshot older than a rename made here cannot restore the old name.
        subject_generation: u64,
        /// The group's permissions and admins.
        settings: crate::model::GroupSettings,
        /// The chat's management generation when this metadata was asked
        /// for. A snapshot older than a permission or member change made here
        /// cannot undo it.
        settings_generation: u64,
    },
    /// Internal pairing-code result.
    PairCode {
        result: Result<String, String>,
    },
    /// Internal account read-receipt setting.
    ReceiptsPrivacy {
        disabled: bool,
    },
    /// Full account privacy snapshot, or a failed fetch.
    AccountPrivacy {
        values: Vec<(crate::privacy::PrivacyKind, crate::privacy::PrivacyChoice)>,
        failed: bool,
    },
    /// Asks the phone for the account privacy snapshot again.
    FetchAccountPrivacy,
    /// Writes one account privacy category on the phone.
    SetAccountPrivacy {
        kind: crate::privacy::PrivacyKind,
        choice: crate::privacy::PrivacyChoice,
    },
    /// A confirmed SET for one category.
    AccountPrivacySaved {
        kind: crate::privacy::PrivacyKind,
    },
    /// A failed SET; the interface restores the last snapshot.
    AccountPrivacyFailed {
        kind: crate::privacy::PrivacyKind,
    },
    /// Internal: followed channels and whether each is muted on the server.
    ChannelMutes(Vec<(String, bool)>),
    /// Internal: every followed channel and the name the server gives it
    /// (blank when it has none), from the query numbered `generation`.
    ChannelNames {
        generation: u64,
        names: Vec<(String, String)>,
    },
    /// Internal: the pictures of followed channels, or `None` when the list
    /// could not be read.
    ChannelPictures(Option<Vec<(ChatId, ChannelPicture)>>),
    /// Looks up the group behind an invite code without joining.
    PreviewInvite(String),
    /// Joins the group behind an invite code.
    JoinInvite(String),
    /// Internal result of joining through an invite.
    InviteJoined {
        code: String,
        result: Result<(ChatId, bool), String>,
    },
    /// Ask GitHub whether a newer release exists.
    CheckForUpdates {
        manual: bool,
    },
    InspectUpdate,
    DownloadUpdate {
        release: crate::updates::Release,
        source: crate::updates::Source,
    },
    InstallUpdate {
        prepared: Box<crate::updates::Prepared>,
        arguments: Vec<String>,
    },
}

