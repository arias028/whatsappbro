use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::*;
use crate::account::Account;
use crate::audio::{Player, Recorder};
use crate::backend::{Backend, Command, Event, LinkStatus, Refusal, Unsent, Waker};
use crate::i18n::Locale;
use crate::image_preview::PreviewState;
use crate::model::{
    AccountId, Action, Chat, ChatFilter, ChatId, ChatMedia, Contact, Content, Delivery, Dialog,
    Gif, GifError, GifPage, InfoPanel, InfoView, Label, Media, MediaState, Message, Page, PickerTab,
    Scroll, SidebarDisplayMode, StickerPack, StickerShelf, Toast, ToastKind,
};
use crate::nav::{History, Location};
use crate::paths::AppDirs;
use crate::settings::{AccountRoster, NotificationSound, Settings, ThemeChoice};
use crate::single_instance::{ControlCommand, Guard};
use crate::theme::{self, Palette};

impl App {
    pub fn new(
        waker: &Waker,
        dirs: AppDirs,
        settings: Settings,
        options: AppOptions,
    ) -> std::io::Result<Self> {
        crate::proxy::configure(&settings.proxy);
        let mut roster = AccountRoster::load(&dirs.accounts_file())?;
        if roster.order.is_empty() {
            roster = AccountRoster::default();
        }
        let mut accounts = Vec::new();
        for id in &roster.order {
            let Some(id) = AccountId::parse(id) else {
                continue;
            };
            accounts.push(Account::spawn(&dirs, id, &settings, waker)?);
        }
        if accounts.is_empty() {
            accounts.push(Account::spawn(&dirs, AccountId::first(), &settings, waker)?);
            roster = AccountRoster::default();
        }
        let active = roster
            .order
            .iter()
            .position(|id| id == &roster.active)
            .unwrap_or(0)
            .min(accounts.len() - 1);
        let mut app = Self::with_accounts(dirs, settings, roster, accounts, active, waker.clone());
        app.pauses_media = true;
        app.call_tones = crate::call_tones::Tones::new(true);
        app.badge = Some(crate::notify::Badge::new(fastframe_desktop::desktop_entry(
            "whatsappbro",
        )));
        app.custom_themes
            .enable_desktop_themes(crate::theme::DESKTOP_THEMES);
        app.load_custom_themes();
        // Reading the desktop's font settings may wait on D-Bus; keep it off
        // the first frame.
        let text_waker = waker.clone();
        std::thread::Builder::new()
            .name("text-rendering".into())
            .spawn(move || crate::theme::follow_text_rendering(move || text_waker.wake()))
            .ok();
        let power_waker = waker.clone();
        app.power = fastframe_power::Power::spawn(move || power_waker.wake());
        #[cfg(target_os = "linux")]
        {
            let appearance_waker = waker.clone();
            app.system_appearance = Some(crate::appearance::SystemAppearance::spawn(move || {
                appearance_waker.wake()
            }));
        }
        app.tray_allowed = options.tray;
        app.spawn_tray_if_wanted();
        if cfg!(target_os = "macos") && options.tray {
            let dock_waker = waker.clone();
            app.dock = Some(fastframe_tray::Dock::spawn(move || dock_waker.wake()));
        }
        // The clock preference may wait on the desktop portal on Linux; keep
        // it off the first frame.
        std::thread::Builder::new()
            .name("clock-format".into())
            .spawn(|| {
                crate::util::twelve_hour_clock();
            })
            .ok();
        let folder = app.settings.download_folder.clone();
        for account in &app.accounts {
            account
                .backend
                .send(Command::SetDownloadFolder(folder.clone()));
            account.backend.send(Command::SetKeepChatsArchived(
                app.settings.keep_chats_archived,
            ));
        }
        let login_waker = waker.clone();
        app.login_item.read(move || login_waker.wake());
        let _ = app.roster.save_to(&app.files, &app.dirs.accounts_file());
        Ok(app)
    }

    /// Single-instance guard used by later launches.
    pub fn set_remote_control(&mut self, guard: &Guard) {
        self.control_commands = Some(guard.commands());
    }

    /// Creates a disconnected app and event sender for demos and tests.
    pub fn headless(dirs: AppDirs, settings: Settings) -> (Self, std::sync::mpsc::Sender<Event>) {
        let (account, events) = Account::detached(
            &dirs,
            AccountId::first(),
            crate::settings::AccountSettings::from_legacy(&settings),
        )
        .expect("test account folders");
        let roster = AccountRoster {
            active: account.id.0.clone(),
            ..AccountRoster::default()
        };
        let app = Self::with_accounts(dirs, settings, roster, vec![account], 0, Waker::default());
        (app, events)
    }

    /// Starts without a window (`--start-hidden`). The link and the archive
    /// start now: they otherwise wait for a first frame, which a hidden start
    /// only draws once the tray or another launch shows the window.
    pub fn start_hidden(&mut self) {
        self.hide_intent = true;
        // No window will attach the tray, which makes the macOS item; make
        // it now without bringing WhatsappBro forward.
        if let Some(tray) = &mut self.tray {
            tray.create_item();
        }
        for account in &mut self.accounts {
            if let Some(startup) = account.backend.take_startup() {
                let _ = startup.send(());
            }
        }
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(super) fn with_backend(dirs: AppDirs, settings: Settings, backend: Backend, waker: Waker) -> Self {
        let (account, _) = {
            let id = AccountId::first();
            let account_dirs = dirs.account(&id);
            let _ = account_dirs.ensure();
            (
                Account::new(
                    id,
                    account_dirs,
                    crate::settings::AccountSettings::from_legacy(&settings),
                    backend,
                ),
                (),
            )
        };
        let roster = AccountRoster {
            active: account.id.0.clone(),
            ..AccountRoster::default()
        };
        Self::with_accounts(dirs, settings, roster, vec![account], 0, waker)
    }

    pub(super) fn with_accounts(
        dirs: AppDirs,
        settings: Settings,
        roster: AccountRoster,
        accounts: Vec<Account>,
        active: usize,
        waker: Waker,
    ) -> Self {
        let palette = settings
            .cached_palette()
            .unwrap_or_else(|| match settings.theme {
                ThemeChoice::Light => Palette::light(),
                ThemeChoice::Messages => Palette::messages(),
                _ => Palette::dark(),
            });
        let locale = crate::i18n::resolve(settings.interface_language);
        // With a password set, WhatsappBro starts locked.
        let app_lock = crate::app_lock::AppLock::new(settings.app_lock_hash.is_some());
        let tray_lockable = settings.app_lock_hash.is_some();
        let mut app = Self {
            dirs,
            settings,
            locale,
            settings_dirty: false,
            last_settings_save: Instant::now(),
            files: fastframe_file::Writer::new(),
            clipboard_reader: ClipboardReader::default(),
            roster,
            accounts,
            active,
            adding_account: false,
            account_before_adding: None,
            account_menu: false,
            palette,
            custom_themes: theme::Catalog::default(),
            applied_dark: None,
            theme_transition: fastframe_theme::Transition::default(),
            reveal_theme_changes: !cfg!(test),
            zoom_applied: false,
            wallpaper_image: crate::wallpaper::CustomImage::default(),
            scroll_chats_to_top: false,
            stale_images: Vec::new(),
            composer: String::new(),
            composer_mentions: Vec::new(),
            composer_preview: None,
            preview_typed_at: None,
            preview_seen: None,
            preview_staged: false,
            emoji_start: None,
            emoji_selected: 0,
            mention_start: None,
            mention_selected: 0,
            reply_to: None,
            editing: None,
            unsent_voice: None,
            composing: false,
            last_keystroke: None,
            chat_search_open: false,
            info: None,
            info_media: None,
            info_media_pending: false,
            info_media_stale: false,
            info_textures: HashSet::new(),
            info_uris: Vec::new(),
            info_released: Vec::new(),
            info_media_request: 0,
            info_media_failed: false,
            info_members: None,
            info_invite: None,
            info_focus: None,
            chat_search: String::new(),
            chat_search_hits: Vec::new(),
            chat_search_truncated: false,
            chat_search_pending: false,
            chat_search_selected: None,
            chat_search_day: None,
            chat_search_month: crate::util::today(),
            chat_search_calendar: false,
            focus_chat_search: false,
            locked_folder: false,
            chat_lock_session: None,
            chat_lock_entry: String::new(),
            chat_lock_confirm: String::new(),
            chat_lock_error: false,
            new_chat_search: String::new(),
            chat_lock_check: Default::default(),
            message_receipts: None,
            receipts_watch: None,
            invite: None,
            unread_divider: None,
            selection: None,
            selection_anchor: None,
            sweep: None,
            dropping: false,
            paste_keys: PasteKeys::default(),
            picker: None,
            picker_anchor: None,
            picker_search: String::new(),
            picker_recent: None,
            picker_focus: false,
            reaction_target: None,
            reaction_anchor: None,
            reaction_beside_menu: false,
            open_message_menu: None,
            reaction_from_list: false,
            #[cfg(any(test, feature = "demo"))]
            open_chat_menu: None,
            #[cfg(any(test, feature = "demo"))]
            open_header_menu: None,
            #[cfg(any(test, feature = "demo"))]
            open_member_menu: None,
            #[cfg(any(test, feature = "demo"))]
            open_timer_menu: None,
            #[cfg(any(test, feature = "demo"))]
            open_selection_delete_menu: false,
            emoji_jump: None,
            pending: Vec::new(),
            pending_view_once: false,
            next_pending_id: 0,
            composer_tools_open: false,
            player: Player::new(waker.clone()),
            video: crate::video::Player::new(waker.clone()),
            video_chat: None,
            video_wanted: None,
            pending_follow: None,
            voice_chat: None,
            voice_clip_chat: None,
            voice_wanted: None,
            recording: None,
            media_hold: None,
            pauses_media: false,
            image_preview: None,
            motion_playing: None,
            sticker_audio_wanted: None,
            sticker_view: None,
            viewer_media: Vec::new(),
            viewer_media_chat: None,
            viewer_media_state: HashMap::new(),
            copy_rows: Default::default(),
            selection_view: Default::default(),
            gif_query: String::new(),
            gif_results: Vec::new(),
            gif_next_offset: None,
            gif_request: 0,
            gif_requested: HashSet::new(),
            gif_pending: false,
            gif_error: None,
            sticker_shelf: StickerShelf::default(),
            sticker_search: String::new(),
            sticker_emojis: std::collections::HashMap::new(),
            sticker_pack_name: String::new(),
            sticker_pack_created: None,
            sticker_preview: None,
            sticker_preview_pending: false,
            sticker_draft: None,
            picture_edit: None,
            picture_inspecting: None,
            picture_edit_followed: None,
            picture_applying: Default::default(),
            picture_origins: Default::default(),
            picture_texture: None,
            scrolling: fastframe_scroll::Scrolling::default(),
            scroll_route: ScrollRoute::default(),
            page: Page::Chats,
            dialog: None,
            nav_history: History::default(),
            forward_search: String::new(),
            forward_recipients: Vec::new(),
            forward_reviewing: false,
            forward_limit: crate::model::FORWARD_LIMIT,
            group_name_edit: None,
            group_description_edit: None,
            new_contact_to_phone: true,
            sidebar_visible: true,
            #[cfg(any(test, feature = "demo"))]
            open_list_menu: None,
            label_name: String::new(),
            label_color: crate::archive::DEFAULT_COLOR.to_owned(),
            label_editing: None,
            label_filter: None,
            unread_kept: HashSet::new(),
            toasts: Vec::new(),
            actions: Vec::new(),
            composer_undo_epoch: 0,
            prefilled: None,
            deferred_account_actions: Vec::new(),
            events_hidden: false,
            update: None,
            last_update_check: None,
            notified_update_version: None,
            update_notification_clicked: std::sync::Arc::new(
                std::sync::atomic::AtomicBool::new(false),
            ),
            show_update: false,
            update_checking: false,
            update_download: Default::default(),
            update_support: None,
            update_inspecting: false,
            update_arguments: Vec::new(),
            scroll_to_bottom: true,
            scroll_to_bottom_forced: false,
            scroll_page: None,
            at_bottom: true,
            scroll_anchor: None,
            jump_highlight: None,
            message_cursor: HashMap::new(),
            cursor_followed: None,
            reveal_cursor: false,
            messages_focused: false,
            focus_messages: false,
            list_focus_deferred: None,
            focus_composer: false,
            focus_search: false,
            settings_search: String::new(),
            focus_settings_search: false,
            quit_requested: false,
            window_focused: false,
            wants_attention: false,
            call: None,
            call_account: None,
            call_surface_until: None,
            call_devices: crate::calls::DeviceList::default(),
            call_devices_open: false,
            call_surface_hidden: false,
            call_fullscreen: false,
            call_notified: None,
            call_rings: None,
            call_answering: None,
            call_tones: Default::default(),
            call_dismissed: None,
            call_cancel: None,
            call_placed: None,
            call_local_frame: None,
            call_remote_frame: None,
            call_local_texture: None,
            call_remote_texture: None,
            call_member_frames: HashMap::new(),
            call_member_textures: HashMap::new(),
            start_with_system: None,
            login_item: Default::default(),
            waker,
            tray: None,
            tray_allowed: false,
            tray_failed: false,
            dock: None,
            tray_badge: 0,
            wants_focus: false,
            account_wheeled: None,
            tray_colour_checked: None,
            power: fastframe_power::Power::fixed(Default::default()),
            #[cfg(target_os = "linux")]
            system_appearance: None,
            #[cfg(test)]
            test_tray_shown: None,
            #[cfg(test)]
            test_raised: false,
            tray_lockable,
            window_hidden: false,
            hide_intent: false,
            wants_show: false,
            tray_wait: None,
            tray_clicked: None,
            has_focus: false,
            focus_left: None,
            wayland: wayland_session(),
            reopen: false,
            control_commands: None,
            notification_opens: Default::default(),
            notifications: Default::default(),
            badge: None,
            app_lock,
            announcer: Default::default(),
            announced_offline: false,
            announced_connecting: false,
            music: None,
        };
        // A hand-edited speed snaps to a supported one, so a speed control
        // always shows the speed that plays.
        app.settings.voice_speed = app.player.set_speed(app.settings.voice_speed);
        // The chip comes back with its account; a label is the window's.
        app.label_filter = app.remembered_label();
        app
    }

    pub fn account(&self) -> &Account {
        &self.accounts[self.active]
    }

    pub fn account_mut(&mut self) -> &mut Account {
        &mut self.accounts[self.active]
    }

    pub fn any_linked(&self) -> bool {
        self.accounts.iter().any(Account::is_linked)
    }

    /// Whether more than one number is (or is being) linked here, so the
    /// window names which one it shows.
    pub fn has_several_accounts(&self) -> bool {
        self.accounts.len() >= 2
    }

    /// Unread chats across every account, for the taskbar and the tray. A
    /// muted account is left out, as a muted chat is.
    pub fn unread_chat_count_everywhere(&self) -> u32 {
        self.accounts
            .iter()
            .filter(|account| account.settings.notifications)
            .map(Account::unread_chat_count)
            .fold(0, u32::saturating_add)
    }

    /// Unread chats in the accounts that are not on screen and not muted, for
    /// the mark on the account switcher.
    pub fn unread_chat_count_elsewhere(&self) -> u32 {
        self.accounts
            .iter()
            .enumerate()
            .filter(|(index, account)| *index != self.active && account.settings.notifications)
            .map(|(_, account)| account.unread_chat_count())
            .fold(0, u32::saturating_add)
    }

    pub(super) fn save_roster(&mut self) {
        self.roster.active = self.account().id.0.clone();
        self.roster.order = self
            .accounts
            .iter()
            .map(|account| account.id.0.clone())
            .collect();
        if let Err(error) = self.roster.save_to(&self.files, &self.dirs.accounts_file()) {
            log::warn!("could not save accounts.json: {error}");
        }
    }

    /// Text a link put in the composer, and the reader never changed. It is
    /// not their unsent text, so no path that saves the composer may keep it:
    /// the draft they wrote stays theirs.
    pub(super) fn is_untouched_prefill(&self, chat: &str, text: &str) -> bool {
        self.prefilled
            .as_ref()
            .is_some_and(|(prefilled_chat, prefilled)| prefilled_chat == chat && prefilled == text)
    }

    /// Parks the current account's text, mentions and attachments before switching accounts.
    pub(super) fn park_composer(&mut self) {
        if let Some(previous) = self.open_chat.clone() {
            self.save_attachment_draft(&previous);
            let draft = std::mem::take(&mut self.composer);
            if self.is_untouched_prefill(&previous, &draft) {
                // A link's text is not the reader's, so the draft they wrote
                // stays exactly as it was.
                self.composer_mentions.clear();
            } else if self.editing.take().is_some() || draft.trim().is_empty() {
                self.drafts.remove(&previous);
                self.draft_mentions.remove(&previous);
                self.composer_mentions.clear();
            } else {
                let mentions = std::mem::take(&mut self.composer_mentions);
                self.drafts.insert(previous.clone(), draft);
                self.draft_mentions.insert(previous.clone(), mentions);
            }
            self.stop_composing(&previous);
            let text = self.drafts.get(&previous).map_or("", String::as_str);
            self.store_draft(&previous, text);
        }
        self.picker = None;
        self.pending.clear();
        self.pending_view_once = false;
        self.forget_unstaged_pictures();
        self.reply_to = None;
        self.editing = None;
        self.recording = None;
        self.emoji_start = None;
        self.mention_start = None;
    }

    /// Restores the active account's remembered chat draft into the window composer.
    pub(super) fn restore_composer(&mut self) {
        // Whatever the composer held is not a link's text any more.
        self.prefilled = None;
        if let Some(id) = self.open_chat.clone() {
            self.open_draft_priority = self.parked_draft(&id);
            self.composer = self.drafts.remove(&id).unwrap_or_default();
            self.composer_mentions = self.draft_mentions.remove(&id).unwrap_or_default();
            let attachments = self.attachment_drafts.remove(&id).unwrap_or_default();
            self.pending = attachments.pending;
            self.pending_view_once = attachments.view_once;
            self.reply_to = attachments.quoting;
        } else {
            self.composer.clear();
            self.composer_mentions.clear();
            self.pending_view_once = false;
        }
        self.focus_composer = self.open_chat.is_some();
    }

    /// Moves one account along, at most once per [`ACCOUNT_WHEEL_REST`]: one
    /// turn of a wheel is several events, and a switch is heavy.
    pub(super) fn cycle_account(&mut self, step: i8, now: Instant) {
        if self
            .account_wheeled
            .is_some_and(|at| now.duration_since(at) < ACCOUNT_WHEEL_REST)
        {
            return;
        }
        let Some(next) = cycled(self.active, self.accounts.len(), step) else {
            return;
        };
        self.account_wheeled = Some(now);
        let id = self.accounts[next].id.clone();
        self.switch_account(&id);
    }

    pub(super) fn switch_account(&mut self, id: &AccountId) {
        let Some(index) = self.accounts.iter().position(|account| &account.id == id) else {
            return;
        };
        if index == self.active {
            return;
        }
        // An account left before it was linked was never really added.
        let abandoned =
            (self.adding_account && !self.is_linked()).then(|| self.account().id.clone());
        self.park_composer();
        self.clear_account_ui();
        self.active = index;
        self.adding_account = false;
        if let Some(abandoned) = abandoned {
            self.remove_account(abandoned);
        }
        self.restore_composer();
        // Labels belong to their account: show the one this account showed.
        self.label_filter = self.remembered_label();
        // The Calls and Muse AI tabs stay open on the other account's items.
        if self.page == Page::Calls {
            self.backend.send(Command::LoadCallLog);
        } else if self.page == Page::Ai {
            self.backend.send(Command::LoadAiBots);
        } else {
            self.page = Page::Chats;
        }
        self.save_roster();
        self.wallpaper_image.reload();
        self.report_presence();
        // Chats belong to the account that owns them; another account's chat
        // cannot be restored into this one.
        self.nav_history.clear();
    }

    /// Drops App-owned pointers into the previous account's chats and media.
    pub(super) fn clear_account_ui(&mut self) {
        self.invalidate_composer_undo();
        self.gif_request = self.gif_request.wrapping_add(1);
        self.gif_query.clear();
        self.gif_results.clear();
        self.gif_next_offset = None;
        self.gif_pending = false;
        self.gif_error = None;
        self.forward_recipients.clear();
        self.forward_reviewing = false;
        // The locked folder and the picker show the previous account's chats
        // and stickers.
        if self.locked_folder {
            self.close_locked_folder();
        }
        self.sticker_shelf = StickerShelf::default();
        self.sticker_emojis.clear();
        self.sticker_pack_created = None;
        self.account_menu = false;
        // The info panel shows the previous account's chat and its listing.
        self.close_info();
        self.chat_search_open = false;
        self.chat_search.clear();
        self.chat_search_hits.clear();
        self.chat_search_selected = None;
        self.chat_search_pending = false;
        self.selection = None;
        self.selection_anchor = None;
        self.sweep = None;
        self.reply_to = None;
        self.editing = None;
        self.reaction_target = None;
        self.reaction_anchor = None;
        self.picker = None;
        // GIF results and their cached previews belong to the account whose
        // backend fetched them.
        self.gif_query.clear();
        self.gif_results.clear();
        self.gif_requested.clear();
        self.gif_pending = false;
        self.gif_error = None;
        self.pending.clear();
        self.pending_view_once = false;
        self.forget_unstaged_pictures();
        self.invite = None;
        self.message_receipts = None;
        self.receipts_watch = None;
        self.unread_divider = None;
        self.scroll_anchor = None;
        self.dialog = None;
        self.player.stop();
        self.video.stop();
        self.video_chat = None;
        self.video_wanted = None;
        self.motion_playing = None;
        self.sticker_audio_wanted = None;
        self.voice_chat = None;
        self.voice_clip_chat = None;
        self.voice_wanted = None;
        self.recording = None;
        self.image_preview = None;
        self.viewer_media.clear();
        self.viewer_media_chat = None;
        self.viewer_media_state.clear();
        // The offline episode announced was the previous account's link.
        self.announced_offline = false;
        self.announced_connecting = false;
        // Messages and typing spoken for the previous account are not
        // left readable in the tree.
        self.announcer.forget_private();
        // A request for the message list to take focus was for the
        // previous account's chat.
        self.focus_messages = false;
        // So was a list focus waiting for a visible pass.
        self.list_focus_deferred = None;
        // Each chat's current message was the previous account's: accounts
        // can share a chat, and a hidden account's deletions do not move it.
        // The newest message the keys followed goes with it.
        self.message_cursor.clear();
        self.cursor_followed = None;
        // So was a message menu asked for and not drawn yet.
        self.open_message_menu = None;
        // A reaction picker the message list opened belongs to the chat
        // left behind.
        self.reaction_from_list = false;
        // So does a replied message still loading, as on a chat change.
        self.pending_follow = None;
    }

    pub(super) fn add_account(&mut self) {
        let id = self.roster.allocate();
        let account = if self
            .accounts
            .iter()
            .all(|account| account.backend.is_offline())
        {
            match Account::detached(&self.dirs, id, crate::settings::AccountSettings::default()) {
                Ok((account, _)) => account,
                Err(error) => {
                    self.toast_error(format!("Could not add an account: {error}"));
                    return;
                }
            }
        } else {
            match Account::spawn(&self.dirs, id, &self.settings, &self.waker) {
                Ok(account) => account,
                Err(error) => {
                    self.toast_error(format!("Could not add an account: {error}"));
                    return;
                }
            }
        };
        account.backend.send(Command::SetDownloadFolder(
            self.settings.download_folder.clone(),
        ));
        account.backend.send(Command::SetKeepChatsArchived(
            self.settings.keep_chats_archived,
        ));
        self.account_before_adding = Some(self.account().id.clone());
        self.park_composer();
        self.clear_account_ui();
        self.accounts.push(account);
        self.active = self.accounts.len() - 1;
        self.adding_account = true;
        self.page = Page::Chats;
        self.restore_composer();
        self.save_roster();
        self.report_presence();
        self.nav_history.clear();
    }

    /// Unlinks an account and, once its backend has stopped, deletes its
    /// folders. The last account is only unlinked: the window always shows
    /// one, even if it is waiting to be linked.
    pub(super) fn remove_account(&mut self, id: AccountId) {
        let Some(index) = self.accounts.iter().position(|account| account.id == id) else {
            return;
        };
        if self.accounts.len() <= 1 {
            self.accounts[index].backend.send(Command::Unlink);
            return;
        }
        self.accounts[index].backend.send(Command::RemoveAccount);
    }

    pub(super) fn finish_removed(&mut self, index: usize) {
        if self.accounts.len() <= 1 {
            // Another removal got there first. Keep this one listed and
            // linkable instead of leaving the window on a stopped backend.
            self.accounts[index].backend.send(Command::Unlink);
            return;
        }
        let removing_active = index == self.active;
        if removing_active {
            self.park_composer();
            self.clear_account_ui();
        }
        self.accounts[index].backend.shutdown();
        // The backend ends its call on the way out; the surface goes with it.
        let removed = self.accounts[index].id.clone();
        self.forget_call_of(&removed);
        let dirs = self.accounts[index].dirs.clone();
        // The key outlives the archive only by mistake: forget it once the
        // archive is gone, never before.
        let key = crate::archive::archive_key_identity(&dirs.archive_db()).ok();
        let state_error = std::fs::remove_dir_all(&dirs.state).err();
        let cache_error = std::fs::remove_dir_all(&dirs.cache)
            .err()
            .filter(|error| error.kind() != std::io::ErrorKind::NotFound);
        if let Some(identity) = key
            && !dirs.archive_db().exists()
            && cfg!(not(test))
            && let Err(error) = crate::archive::forget_archive_key(&identity)
        {
            log::warn!("could not delete a removed account's archive key: {error:#}");
        }
        self.accounts.remove(index);
        if index < self.active {
            self.active -= 1;
        } else if self.active >= self.accounts.len() {
            self.active = self.accounts.len() - 1;
        }
        if removing_active {
            self.adding_account = false;
            self.restore_composer();
            self.page = Page::Chats;
            self.wallpaper_image.reload();
            self.nav_history.clear();
        }
        self.save_roster();
        self.report_presence();
        if let Some(error) = state_error.or(cache_error) {
            let message =
                crate::i18n::gettext(self.locale, "Could not delete the removed account's files");
            self.toast_error(format!("{message}: {error}"));
        }
    }

    /// Updates the linked app while no window exists.
    pub fn window_gone(&mut self) {
        self.flush_open_draft();
        self.clear_chat_lock_entry();
        if self.dialog == Some(Dialog::UnlockLockedChats) {
            self.dialog = None;
        }
        if self.locked_folder || self.secret_code_matched() {
            self.close_locked_folder();
            self.search.clear();
            self.search_hits.clear();
        }
        self.window_hidden = true;
        self.window_focused = false;
        self.hide_intent = false;
        self.wants_show = false;
        // The window is gone with the full screen it was in; a new one starts
        // at its normal size.
        self.call_fullscreen = false;
        // Wayland's clipboard belongs to the client that made the selection,
        // and this one stops answering for it with its window: eframe keeps
        // the event loop for the next window without dispatching it, so other
        // apps would wait for their own timeout on a paste. Hand the text to
        // a source that keeps serving it (see `crate::clipboard`).
        #[cfg(target_os = "linux")]
        if let Some(clipboard) = self.clipboard_reader.wayland.take() {
            crate::clipboard::keep_after_window(clipboard);
        }
    }

    /// What the conversation shows behind its bubbles, for the chat and the
    /// wallpaper preview alike.
    pub fn wallpaper(&self) -> crate::wallpaper::Look {
        let mut color = self.settings.wallpaper_background(&self.palette);
        if self.palette.vibrant() {
            color = self.palette.vibrant_chat(color);
        }
        crate::wallpaper::Look {
            color,
            // Messages draws its conversations on a plain background.
            doodles: self.settings.show_wallpaper
                && self.palette.bubbles != crate::theme::BubbleStyle::Messages,
            image: self
                .account()
                .settings
                .wallpaper_image
                .is_some()
                .then(|| self.wallpaper_image.ready())
                .flatten(),
        }
    }

    /// Whether closing the window keeps WhatsappBro running, hidden.
    pub fn keeps_running_on_close(&self) -> bool {
        closing_keeps_running(
            self.dock.is_some(),
            self.tray_shown(),
            self.settings.keep_running_in_background,
        )
    }

    /// Asks the compositor to bring the existing window forward, which niri
    /// can do on Wayland; see [`fastframe_shell::window::raise_on_compositor`].
    pub(super) fn raise_on_compositor(&self) -> bool {
        #[cfg(test)]
        return self.test_raised;
        #[cfg(not(test))]
        fastframe_shell::window::raise_on_compositor()
    }

    /// Whether a panel shows the tray item now, so a hidden window can be
    /// brought back from it. On Linux the item exists before a panel shows
    /// it (WhatsappBro started at login before the panel), and on a desktop
    /// without one it never is.
    pub(super) fn tray_shown(&self) -> bool {
        #[cfg(test)]
        if let Some(shown) = self.test_tray_shown {
            return shown;
        }
        self.tray
            .as_ref()
            .is_some_and(fastframe_tray::Tray::is_shown)
    }

    /// Whether there is a tray item at all, shown by a panel or not.
    pub(super) fn has_tray(&self) -> bool {
        #[cfg(test)]
        if self.test_tray_shown.is_some() {
            return true;
        }
        self.tray.is_some()
    }

    /// Ends a hidden start's wait for a panel: a panel showing the tray item
    /// keeps the window hidden, and none by the deadline shows it, since
    /// nothing else could bring it back.
    pub(super) fn check_tray_wait(&mut self, now: Instant) {
        let Some(deadline) = self.tray_wait else {
            return;
        };
        if self.tray_shown() {
            self.tray_wait = None;
        } else if now >= deadline {
            log::info!("no panel showed the tray item; showing the window");
            self.tray_wait = None;
            self.wants_show = true;
        }
    }

    pub(super) fn handle_tray(&mut self) {
        self.sync_tray();
        let hidden = self.window_hidden;
        // A Dock click on macOS only ever shows the window.
        if let Some(dock) = &self.dock {
            let events = dock.events();
            self.actions.extend(
                events
                    .into_iter()
                    .filter_map(|event| tray_action(event, hidden)),
            );
        }
        let Some(events) = self.tray.as_ref().map(fastframe_tray::Tray::events) else {
            return;
        };
        for event in events {
            let action = if TRAY_CLICK_TOGGLES && event == fastframe_tray::Event::Show {
                self.tray_click(Instant::now())
            } else {
                tray_action(event, hidden)
            };
            self.actions.extend(action);
        }
    }

    /// What a click on the Windows tray icon asks for: hide the window when
    /// it is in front, or else bring it up (also when it is open behind
    /// others). The second release of a double-click asks for nothing.
    pub(super) fn tray_click(&mut self, now: Instant) -> Option<Action> {
        if self
            .tray_clicked
            .is_some_and(|clicked| now.duration_since(clicked) < TRAY_DOUBLE_CLICK)
        {
            return None;
        }
        self.tray_clicked = Some(now);
        let lost_focus_just_now = self
            .focus_left
            .is_some_and(|left| now.duration_since(left) < TRAY_FOCUS_GRACE);
        Some(
            if !self.window_hidden && (self.has_focus || lost_focus_just_now) {
                Action::HideWindow
            } else {
                Action::ShowWindow
            },
        )
    }

    /// Follows the window's own focus, which `window_focused` does not: that
    /// one stays false behind the app lock.
    pub(super) fn track_focus(&mut self, ctx: &egui::Context, now: Instant) {
        let focused =
            !self.window_hidden && ctx.input(|input| input.viewport().focused) == Some(true);
        if self.has_focus && !focused {
            self.focus_left = Some(now);
        }
        self.has_focus = focused;
    }

    /// Makes the tray item once "Keep running when the window closes" asks
    /// for it: only then does it have a window to bring back (#457).
    pub(super) fn spawn_tray_if_wanted(&mut self) {
        if !self.settings.keep_running_in_background {
            self.tray_failed = false;
        }
        if self.tray_failed
            || !wants_tray_item(
                self.tray_allowed,
                self.settings.keep_running_in_background,
                self.tray.is_some(),
            )
        {
            return;
        }
        let waker = self.waker.clone();
        self.tray =
            fastframe_tray::Tray::spawn(tray_config(self.tray_lockable), move || waker.wake());
        // No session bus, say: asked again only if the setting is turned
        // back on, not on every frame.
        self.tray_failed = self.tray.is_none();
        self.tray_badge = 0;
        self.tray_colour_checked = None;
    }

    /// Offers "Lock WhatsappBro" in the tray exactly while an app lock password
    /// is set, so setting or removing one changes the menu at once, and
    /// makes the item when the setting that wants it is turned on.
    pub(super) fn sync_tray(&mut self) {
        if self.tray.is_none() {
            self.spawn_tray_if_wanted();
            if !self.window_hidden
                && let Some(tray) = &mut self.tray
            {
                // Makes the macOS item, which needs a running window.
                tray.attach();
            }
        }
        let lockable = self.settings.app_lock_hash.is_some();
        if lockable != self.tray_lockable {
            self.tray_lockable = lockable;
            if let Some(tray) = &mut self.tray {
                tray.set_visible(TRAY_LOCK, lockable);
            }
        }
        self.sync_tray_colour(Instant::now());
        // The same count as the taskbar's; a new icon only when it shows.
        let count = self.unread_chat_count_everywhere();
        let level = crate::util::tray_badge_level(count);
        if level != self.tray_badge
            && let Some(tray) = &mut self.tray
        {
            let (icon, template) = crate::util::tray_icons(count);
            tray.set_icon(icon, Some(template));
            self.tray_badge = level;
        }
    }

    /// Keeps the tray icon monochrome against the panel, as the macOS menu
    /// bar does by itself (#518). Windows has no signal without a window, so
    /// this asks every few seconds.
    pub(super) fn sync_tray_colour(&mut self, now: Instant) {
        if self
            .tray_colour_checked
            .is_some_and(|checked| now.duration_since(checked) < TRAY_COLOUR_EVERY)
        {
            return;
        }
        self.tray_colour_checked = Some(now);
        let colour = tray_colour(self.panel_is_dark());
        if let Some(tray) = &mut self.tray {
            tray.set_icon_colour(colour);
        }
    }

    /// Whether the desktop's panel is dark, where that can be known. GNOME's
    /// top bar is dark in light mode too; other Linux panels follow the
    /// desktop's colour scheme.
    #[cfg(target_os = "linux")]
    pub(super) fn panel_is_dark(&self) -> Option<bool> {
        if fastframe_desktop::is_gnome() {
            return Some(true);
        }
        self.system_appearance.as_ref()?.dark()
    }

    /// Whether the taskbar is dark, which Windows sets apart from the apps'
    /// light or dark mode.
    #[cfg(windows)]
    pub(super) fn panel_is_dark(&self) -> Option<bool> {
        crate::util::windows_taskbar_dark()
    }

    /// The macOS menu bar recolours its template icon by itself.
    #[cfg(not(any(target_os = "linux", windows)))]
    pub(super) fn panel_is_dark(&self) -> Option<bool> {
        None
    }

    pub(super) fn handle_control_commands(&mut self) {
        let Some(queue) = &self.control_commands else {
            return;
        };
        let commands: Vec<ControlCommand> =
            std::mem::take(&mut *queue.lock().unwrap_or_else(|p| p.into_inner()));
        for command in commands {
            match command {
                ControlCommand::Show => self.actions.push(Action::ShowWindow),
                ControlCommand::ReloadThemes => self.actions.push(Action::ReloadThemes),
                ControlCommand::Quit => self.actions.push(Action::Quit),
                ControlCommand::Ping => {}
                ControlCommand::OpenInvite(code) => {
                    self.actions.push(Action::ShowWindow);
                    self.actions
                        .push(Action::OpenUrl(format!("https://chat.whatsapp.com/{code}")));
                }
                ControlCommand::OpenChat(request) => {
                    // The chat is only visible in a window, so a run
                    // started into the tray shows one first.
                    self.actions.push(Action::ShowWindow);
                    self.actions.push(Action::StartChat {
                        dismiss_dialog: true,
                        name: request.display_name(),
                        id: request.chat.clone(),
                    });
                    if let Some(text) = request.text {
                        self.actions.push(Action::PrefillComposer {
                            chat: request.chat.clone(),
                            text,
                        });
                    }
                }
            }
        }
    }

    /// Opens the messages announced by clicked notifications, creating a
    /// window when needed. The click carries the message, so the reader lands
    /// on what the notification showed, not on the end of the chat.
    pub(super) fn handle_notification_opens(&mut self) {
        if self
            .update_notification_clicked
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            self.actions.push(Action::ShowWindow);
            if self.update.is_some() {
                self.actions.push(Action::ShowUpdate);
            }
        }
        let opened: Vec<crate::notify::NotificationTarget> = std::mem::take(
            &mut *self
                .notification_opens
                .lock()
                .unwrap_or_else(|p| p.into_inner()),
        );
        for target in opened {
            // Behind the app lock nothing changes yet: the message, with its
            // account, opens once unlocked.
            if self.app_lock.is_locked() {
                self.app_lock
                    .defer(crate::app_lock::Deferred::Message(target));
                self.actions.push(Action::ShowWindow);
                continue;
            }
            self.switch_account(&target.account);
            match target.message {
                Some(message) => self.actions.push(Action::OpenMessage {
                    chat: target.chat,
                    message,
                }),
                // A call's notification brings the window up, where the call
                // is waiting.
                None => self.actions.push(Action::ReturnToCall),
            }
            self.actions.push(Action::ShowWindow);
        }
    }

    pub(super) fn clear_chat_notifications(&mut self, chat: &str) {
        let account = self.account().id.clone();
        self.notifications.clear(&account, chat);
    }

    /// The chat was looked at, so its next message may notify at once.
    pub(super) fn reset_notification_throttle(&mut self, chat: &str) {
        let account = self.account().id.clone();
        self.notifications.reset_throttle(&account, chat);
    }

    /// Sends a desktop notification for an unseen incoming message.
    pub(super) fn maybe_notify(&mut self, chat_id: &str, message: &Message) {
        if !self.account().settings.notifications || self.power.conditions().display_off {
            return;
        }
        let Some(chat) = self.chat(chat_id) else {
            return;
        };
        let now = crate::util::now();
        if !notification_eligible(chat, now, message.timestamp) {
            return;
        }
        let reading = !self.events_hidden
            && !self.window_hidden
            && self.window_focused
            && self.chat_view()
            && self.open_chat.as_deref() == Some(chat_id);
        if reading {
            return;
        }
        // A limited chat notifies once, then waits; opening it ends the wait.
        // A mention of us or a reply to us always notifies and leaves the wait alone.
        let for_us = chat.is_group() && self.addresses_us(message);
        let limited = !for_us
            && self
                .account()
                .settings
                .limit_notifications
                .applies(chat.is_group());
        let account = self.account().id.clone();
        if !self
            .notifications
            .allow(&account, chat_id, std::time::Instant::now(), limited)
        {
            return;
        }
        let Some(chat) = self.chat(chat_id) else {
            return;
        };
        if self.app_lock.is_locked() || !self.settings.notification_content {
            self.notify_without_content(chat_id, chat.is_group(), &message.id, limited);
            return;
        }
        let (name, is_group) = (self.chat_title(chat), chat.is_group());
        let chat_sound = chat.notification_sound.clone();
        let sender = self.display_name_or(&message.sender, message.sender_name.as_deref());
        // With several numbers linked, say which one was written to.
        let account = self
            .has_several_accounts()
            .then(|| self.account().display_label(self.locale));
        let (title, body) = crate::notify::lines(
            &name,
            is_group,
            &sender,
            &self.message_text(message),
            account.as_deref(),
        );
        // Prefer the chat picture, then the sender picture. Cached files work
        // before the chat list loads; new requests help later notifications.
        let sender = message.sender.clone();
        let picture = self
            .avatar(chat_id)
            .or_else(|| self.cached_avatar(chat_id))
            .or_else(|| self.avatar(&sender))
            .or_else(|| self.cached_avatar(&sender));
        let waker = self.waker.clone();
        let sound = notification_sound(&self.settings, chat_sound, is_group, for_us);
        self.notifications.show(
            title,
            body,
            picture,
            sound,
            crate::notify::NotificationTarget {
                account: self.account().id.clone(),
                chat: chat_id.to_owned(),
                message: Some(message.id.clone()),
            },
            std::sync::Arc::clone(&self.notification_opens),
            move || waker.wake(),
            limited,
        );
        self.wants_attention = true;
    }

    /// Announces a message while the app lock is on, or with notification
    /// content turned off: "New message" from WhatsappBro, without the chat, the
    /// sender, the text or a picture, so the desktop shows nothing the lock
    /// screen hides. A chat's own sound and the mention sound would tell who
    /// wrote, so only the message sound plays, still silent for groups when
    /// group sounds are off. The click target stays inside WhatsappBro: it opens
    /// the message, once unlocked behind the lock.
    pub(super) fn notify_without_content(
        &mut self,
        chat_id: &str,
        is_group: bool,
        message: &str,
        limited: bool,
    ) {
        self.wants_attention = true;
        let (title, body) = crate::notify::locked_lines(self.locale);
        let sound = notification_sound(&self.settings, None, is_group, false);
        let waker = self.waker.clone();
        self.notifications.show(
            title,
            body,
            None,
            sound,
            crate::notify::NotificationTarget {
                account: self.account().id.clone(),
                chat: chat_id.to_owned(),
                message: Some(message.to_owned()),
            },
            std::sync::Arc::clone(&self.notification_opens),
            move || waker.wake(),
            limited,
        );
    }

    /// Every id a member list may name us by: the phone number and, before
    /// the worker knows the pair, the privacy id.
    pub fn our_ids(&self) -> Vec<&str> {
        [self.me.as_deref(), self.me_lid.as_deref()]
            .into_iter()
            .flatten()
            .collect()
    }

    /// Whether a message mentions us or replies to one of our messages. A
    /// mention may name us by phone number or by privacy id; the worker files
    /// both under the phone number once it knows the pair, and the raw token
    /// keeps the privacy id recognisable before then.
    pub(super) fn addresses_us(&self, message: &Message) -> bool {
        let ours: Vec<&str> = [self.me.as_deref(), self.me_lid.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        let is_us = |id: &str| ours.contains(&id);
        let mentioned = message
            .mentions
            .iter()
            .any(|mention| crate::mentions::names_us(mention, &ours));
        mentioned
            || message
                .quoted
                .as_ref()
                .is_some_and(|quoted| is_us(&quoted.sender))
    }

    /// Binds attachment paste to the new window's existing Wayland data device.
    #[cfg(target_os = "linux")]
    pub fn attach_clipboard(&mut self, display: Option<raw_window_handle::RawDisplayHandle>) {
        self.clipboard_reader.wayland = match display {
            Some(raw_window_handle::RawDisplayHandle::Wayland(display)) => {
                winit::platform::wayland::Clipboard::for_display(display.display)
            }
            _ => None,
        };
    }

    /// Initializes a newly created window.
    pub fn attach(&mut self, ctx: &egui::Context) {
        // Texture handles belong to the window's egui context. Keep the
        // underlying pictures and recreate handles for the new window.
        self.call_local_texture = None;
        self.call_remote_texture = None;
        self.call_member_textures.clear();
        self.picture_texture = None;
        for staged in self.pending.iter_mut().chain(
            self.accounts
                .iter_mut()
                .flat_map(|account| account.attachment_drafts.values_mut())
                .flat_map(|draft| draft.pending.iter_mut()),
        ) {
            if let Pending::Picture { texture, .. } = &mut staged.item {
                *texture = None;
            }
        }
        self.video.attach(ctx);
        #[cfg(any(test, feature = "demo"))]
        for account in &self.accounts {
            account.backend.attach_demo_window(ctx);
        }
        // A window is here, so a hidden start's wait for a panel is over.
        self.tray_wait = None;
        self.wants_focus = true;
        // Register transcript copy formatting once per egui context.
        ctx.add_plugin(crate::transcript::CopyAnnotator {
            rows: std::sync::Arc::clone(&self.copy_rows),
        });
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new("copy-rows"),
                std::sync::Arc::clone(&self.copy_rows),
            );
        });
        ctx.add_plugin(crate::ui::conversation::SelectionLeash::new(
            std::sync::Arc::clone(&self.selection_view),
        ));
        // Colour emoji in labels, menus, tooltips and text fields; message
        // bodies paint their own over placeholders, which it leaves alone.
        ctx.add_plugin(crate::emoji::plugin());
        crate::theme::set_font(ctx, self.settings.font);
        crate::theme::install(ctx);
        // Zoom stays in the settings, so egui must not change it behind the
        // app's back: the shortcuts below go through `Action::ZoomBy`.
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
        // A keystroke that wraps the draft is applied in one pass, and the
        // bottom panel holding the composer only takes the new height in
        // the next: three passes keep it from showing a frame out of place.
        ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::new(3).unwrap());
        // Load and index the color emoji font outside the frame loop.
        std::thread::Builder::new()
            .name("emoji-font".into())
            .spawn(crate::emoji::warm_up)
            .ok();
        self.applied_dark = None;
        self.theme_transition = fastframe_theme::Transition::default();
        self.zoom_applied = false;
        self.window_hidden = false;
        self.paste_keys = PasteKeys::default();
        self.hide_intent = false;
        self.wants_show = false;
        self.reopen = false;
        // A new window starts with nothing focused: a message list that had
        // focus in the last one does not hold it back from the composer.
        self.messages_focused = false;
        self.refocus_composer(ctx);
        // Before the tray: muda keeps the first menu handler it is given, and
        // the tray installs one when it makes its item on the first window.
        // Ours hands the tray its own events (#215).
        #[cfg(target_os = "macos")]
        crate::macos::attach(ctx);
        // The Dock first: on the first window the tray's item takes the
        // Dock's clicks over, and both are read.
        if let Some(dock) = &mut self.dock {
            dock.attach();
        }
        if let Some(tray) = &mut self.tray {
            tray.attach();
        }
    }

}
