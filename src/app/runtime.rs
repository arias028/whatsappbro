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
    pub(super) fn tick(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.tick_call(ctx);
        if self.composing
            && let Some(last) = self.last_keystroke
            && now.duration_since(last) > COMPOSING_TIMEOUT
            && let Some(chat) = self.open_chat.clone()
        {
            self.stop_composing(&chat);
        }
        for typers in self.typing.values_mut() {
            typers.retain(|(_, _, since)| now.duration_since(*since) < TYPING_TIMEOUT);
        }
        self.typing.retain(|_, typers| !typers.is_empty());
        self.toasts.retain(|toast| {
            toast.kind == ToastKind::Error || toast.created.elapsed() < INFO_TOAST_LIFETIME
        });
        if self.settings.check_for_updates
            && !self.backend.is_offline()
            && !self.update_checking
            && self
                .last_update_check
                .is_none_or(|at| at.elapsed() >= crate::updates::CHECK_INTERVAL)
        {
            self.last_update_check = Some(now);
            self.update_checking = true;
            self.backend.send(Command::CheckForUpdates { manual: false });
        }
        self.maybe_download_update();
        if self.settings_dirty && self.last_settings_save.elapsed() > Duration::from_secs(2) {
            self.save_settings();
        }
        // The chat list's search scans the archive once the reader stops
        // typing: a whole-history scan takes seconds, so one per word rather
        // than one per letter.
        if let Some(due) = self.search_due {
            let left = due.saturating_duration_since(now);
            if left.is_zero() {
                self.request_search();
            } else {
                ctx.request_repaint_after(left);
            }
        }
        for account in &mut self.accounts {
            if account.settings_dirty {
                account.save_settings(&self.files);
            }
        }
        if !self.typing.is_empty() || self.composing {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        // A pin that has run out its seven days is no longer on the message,
        // and the worker only speaks when a pin changes. Drop it from the
        // cache the footer and the message menu read, so an expired pin stops
        // painting its mark and stops offering Unpin.
        let stamp = crate::util::now();
        let account = &mut **self;
        for (chat, rows) in &account.chat_pins {
            let Some(ids) = account.pins.get_mut(chat) else {
                continue;
            };
            ids.retain(|id| {
                rows.iter()
                    .any(|row| row.id == *id && row.expires_at > stamp)
            });
        }
    }

    pub(super) fn inspect_update(&mut self) {
        if self.update_support.is_none() && !self.update_inspecting {
            self.update_inspecting = true;
            self.backend.send(Command::InspectUpdate);
        }
    }

    pub(super) fn maybe_download_update(&mut self) {
        if !self.settings.check_for_updates
            || !self.settings.download_updates_automatically
            || self.update.is_none()
            || !matches!(self.update_download, crate::updates::DownloadState::Idle)
        {
            return;
        }
        self.inspect_update();
        if matches!(self.update_support, Some(Ok(_))) {
            self.download_update();
        }
    }

    pub(super) fn download_update(&mut self) {
        if !matches!(
            self.update_download,
            crate::updates::DownloadState::Idle | crate::updates::DownloadState::Failed(_)
        ) || !matches!(self.update_support, Some(Ok(_)))
        {
            return;
        }
        if let Some(release) = self.update.clone() {
            self.update_download = crate::updates::DownloadState::Downloading {
                received: 0,
                total: 0,
            };
            self.backend.send(Command::DownloadUpdate {
                release,
                source: crate::updates::Source::github(),
            });
        }
    }

    pub fn mark_settings_dirty(&mut self) {
        self.settings_dirty = true;
    }

    /// A lock cancels exports for every account, including those off screen.
    pub(super) fn sync_chat_export_permission(&mut self) {
        let allowed = !self.app_lock.is_locked();
        for account in &mut self.accounts {
            if account.chat_export_allowed_sent != Some(allowed) {
                account.backend.send(Command::SetChatExportAllowed(allowed));
                account.chat_export_allowed_sent = Some(allowed);
            }
        }
    }

    /// Tells each account's worker whether it may fetch older history in the
    /// background, and which chat is on screen so it goes first. Only the
    /// account on screen has one: a hidden account's remembered chat is not
    /// being read. Sent only when it changes, so it can run every frame and
    /// follow every way a chat opens, closes or disappears.
    pub(super) fn sync_prefetch(&mut self) {
        let active = self.active;
        for (index, account) in self.accounts.iter_mut().enumerate() {
            let wanted = (
                account.settings.history_prefetch,
                (index == active)
                    .then(|| account.open_chat.clone())
                    .flatten(),
            );
            if account.prefetch_sent.as_ref() != Some(&wanted) {
                account.backend.send(Command::SetHistoryPrefetch {
                    on: wanted.0,
                    focused: wanted.1.clone(),
                });
                account.prefetch_sent = Some(wanted);
            }
        }
    }

    pub(super) fn save_settings(&mut self) {
        self.settings_dirty = false;
        self.last_settings_save = Instant::now();
        if let Err(error) = self
            .settings
            .save_to(&self.files, &self.dirs.settings_file())
        {
            log::warn!("could not save settings: {error}");
        }
    }

    /// Remembers the window's size, position and maximized state in the
    /// settings, in logical pixels, so a window saved while zoomed opens at
    /// the same size; see [`fastframe_shell::window::Geometry`].
    pub(super) fn sync_window_state(&mut self, ctx: &egui::Context) {
        let mut geometry = self.settings.window_geometry();
        if geometry.remember(ctx) {
            self.settings.set_window_geometry(geometry);
            self.mark_settings_dirty();
        }
    }

    /// What must happen in every pass of an open window, including the
    /// passes eframe runs without `ui` for a minimized or covered one. Call it
    /// from `eframe::App::logic`, after [`Self::background_frame`].
    pub fn window_logic(&mut self, ctx: &egui::Context) {
        self.sync_window_state(ctx);
        let dark = self.palette.dark;
        if let Some(music) = &mut self.music {
            music.sync_host_theme(dark);
            music.tick(ctx, self.page == Page::Music);
        }
        // Close the window and continue headless when background mode is
        // enabled. Decided here rather than in `frame_ui`, which eframe skips
        // for a minimized window: closing one from the taskbar quit instead.
        if ctx.input(|input| input.viewport().close_requested())
            && !self.quit_requested
            && self.keeps_running_on_close()
        {
            self.hide_intent = true;
        }
    }

    pub fn load_custom_themes(&mut self) {
        let waker = self.waker.clone();
        self.custom_themes.start(
            self.dirs.config.join("themes"),
            self.settings.custom_theme.clone(),
            &fastframe_theme::Waker::new(move || waker.wake()),
        );
    }

    pub(super) fn poll_custom_themes(&mut self) {
        if self.custom_themes.needs_reload() {
            self.load_custom_themes();
        }
        if self.custom_themes.poll() {
            self.cache_custom_themes();
        }
    }

    /// Keeps the selected and the desktop's palettes in settings, so the
    /// last usable appearance survives a missing file or a slow scan.
    pub(super) fn cache_custom_themes(&mut self) {
        let mut changed = false;
        if let Some(filename) = &self.settings.custom_theme
            && let Some(theme) = self.custom_themes.find(filename)
            && self.settings.custom_theme_cache.as_ref() != Some(theme)
        {
            self.settings.custom_theme_cache = Some(theme.clone());
            changed = true;
        }
        if self.custom_themes.follows_omarchy() {
            if let Some(theme) = self.custom_themes.system_theme()
                && self.settings.system_theme_cache.as_ref() != Some(theme)
            {
                self.settings.system_theme_cache = Some(theme.clone());
                changed = true;
            }
        } else if self.settings.system_theme_cache.take().is_some() {
            changed = true;
        }
        if changed {
            self.mark_settings_dirty();
        }
    }

    pub(super) fn apply_theme(&mut self, ctx: &egui::Context) {
        let preference = self.settings.cached_palette().map_or_else(
            || match self.settings.theme {
                ThemeChoice::Dark => egui::ThemePreference::Dark,
                ThemeChoice::Light => egui::ThemePreference::Light,
                // Messages follows the system's appearance, as Messages does.
                ThemeChoice::System | ThemeChoice::Messages => egui::ThemePreference::System,
            },
            |palette| {
                if palette.dark {
                    egui::ThemePreference::Dark
                } else {
                    egui::ThemePreference::Light
                }
            },
        );
        if !self.zoom_applied {
            ctx.set_zoom_factor(self.settings.zoom);
            self.zoom_applied = true;
        }
        // winit reports no system theme on Linux, so "Follow system" falls
        // back to what the desktop portal says, for our palette and egui's
        // own controls alike.
        #[cfg(target_os = "linux")]
        if let Some(dark) = self
            .system_appearance
            .as_ref()
            .and_then(crate::appearance::SystemAppearance::dark)
        {
            let theme = if dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            };
            if ctx.options(|options| options.fallback_theme) != theme {
                ctx.options_mut(|options| options.fallback_theme = theme);
            }
        }
        // Resolved here rather than after `set_theme`, so a change can keep the
        // old colours, egui's own controls included, while it is revealed.
        let dark = match preference {
            egui::ThemePreference::Dark => true,
            egui::ThemePreference::Light => false,
            egui::ThemePreference::System => {
                ctx.system_theme()
                    .unwrap_or_else(|| ctx.options(|options| options.fallback_theme))
                    == egui::Theme::Dark
            }
        };
        let palette = self.settings.cached_palette().unwrap_or_else(|| {
            if self.settings.theme == ThemeChoice::Messages {
                if dark {
                    Palette::messages()
                } else {
                    Palette::messages_light()
                }
            } else if dark {
                Palette::dark()
            } else {
                Palette::light()
            }
        });
        if crate::theme::apply_text_rendering_change(ctx) {
            self.applied_dark = None;
        }
        // A change of colours after the window's first is revealed from the
        // middle outwards, as Omarchy does; the old palette stays until the
        // window's picture of it arrives.
        // A vibrant window's picture misses the desktop behind it, so changes
        // to or from one switch at once.
        if self.applied_dark.is_some()
            && self.palette != palette
            && self.reveal_theme_changes
            && !self.palette.vibrant()
            && !palette.vibrant()
        {
            self.theme_transition.begin(ctx);
            if self.theme_transition.holding(ctx) {
                return;
            }
        }
        // Use the same preference for our palette and egui's native controls.
        ctx.set_theme(preference);
        if self.applied_dark.is_none() || self.palette != palette {
            self.palette = palette;
            crate::theme::apply(ctx, &self.palette);
            self.applied_dark = Some(dark);
        }
    }

    pub(super) fn toast_said(&self, message: &str) -> String {
        if !self.events_hidden {
            return message.to_owned();
        }
        let account = self.account().display_label(self.locale);
        // Translators: an announcement from an account that is not on screen:
        // the account's name, then what it announced.
        let template = crate::i18n::gettext(self.locale, "{}: {}");
        let mut parts = template.splitn(3, "{}");
        format!(
            "{}{}{}{}{}",
            parts.next().unwrap_or_default(),
            account,
            parts.next().unwrap_or_default(),
            message,
            parts.next().unwrap_or_default(),
        )
    }

    /// Sends the group the New chat dialog put together to WhatsApp.
    pub(super) fn create_group(&mut self) {
        let Some(draft) = self.new_group.as_mut() else {
            return;
        };
        if draft.stage != crate::new_group::Stage::Naming || draft.creating {
            return;
        }
        if let Some(problem) = draft.problem() {
            let said = problem.message(self.locale);
            self.toast_error(said);
            return;
        }
        draft.creating = true;
        let subject = draft.subject().to_owned();
        let members = draft.members.clone();
        let picture = draft.picture.clone();
        self.new_group_sequence = self.new_group_sequence.wrapping_add(1);
        let request = self.new_group_sequence;
        self.new_group_request = Some(request);
        self.backend.send(Command::CreateGroup {
            request,
            subject,
            members,
            picture,
        });
    }

    /// WhatsApp answered `CreateGroup`: the new group opens, or the dialog
    /// says why not and stays for another try. An answer the window no
    /// longer waits for opens nothing; its group is filed all the same.
    pub(super) fn group_created(
        &mut self,
        request: u64,
        result: Result<crate::new_group::Created, crate::new_group::CreateFailure>,
        live: bool,
    ) {
        if self.new_group_request != Some(request) {
            return;
        }
        self.new_group_request = None;
        match result {
            Ok(created) => {
                self.new_group = None;
                if !live {
                    return;
                }
                if self.dialog == Some(Dialog::NewChat) {
                    self.dialog = None;
                }
                self.actions.push(Action::OpenChat(created.chat));
                if !created.unadded.is_empty() {
                    let names: Vec<String> = created
                        .unadded
                        .iter()
                        .map(|id| self.display_name(id))
                        .collect();
                    let said = crate::new_group::unadded_message(self.locale, &names);
                    self.toast(said);
                }
            }
            Err(failure) => {
                if let Some(draft) = self.new_group.as_mut() {
                    draft.creating = false;
                }
                if live {
                    let said = failure.message(self.locale);
                    self.toast_error(said);
                }
            }
        }
    }

    /// WhatsApp answered for a group's invite link: the panel's row shows
    /// it, and a reset says so.
    pub(super) fn group_invite_link(
        &mut self,
        chat: ChatId,
        reset: bool,
        result: Result<crate::group_admin::InviteLink, crate::group_admin::Failure>,
        live: bool,
    ) {
        use crate::group_admin::LinkState;
        // The panel is the window's: another account's answer is not for it.
        if !live
            || self
                .info_invite
                .as_ref()
                .is_none_or(|(shown, _)| shown != &chat)
        {
            return;
        }
        match result {
            Ok(link) => {
                self.info_invite = Some((chat, LinkState::Known(link)));
                if reset {
                    let said = crate::i18n::gettext(
                        self.locale,
                        "The old link no longer works. Here is a new one.",
                    );
                    self.toast(said.into_owned());
                }
            }
            Err(failure) => {
                self.info_invite = Some((chat, LinkState::Failed(failure)));
                if reset {
                    let said = failure.message(self.locale);
                    self.toast_error(said);
                }
            }
        }
    }

    /// WhatsApp answered Add members: the dialog closes, and the toasts say
    /// who joined and who could not be added, by name.
    pub(super) fn group_members_added(
        &mut self,
        chat: ChatId,
        result: Result<crate::group_admin::Added, crate::group_admin::Failure>,
        live: bool,
    ) {
        let waiting = self
            .new_group
            .as_ref()
            .is_some_and(|draft| draft.adding.as_deref() == Some(chat.as_str()));
        match result {
            Ok(added) => {
                if waiting {
                    self.new_group = None;
                    if self.dialog == Some(Dialog::AddGroupMembers(chat.clone())) {
                        self.dialog = None;
                    }
                }
                if !live {
                    return;
                }
                if !added.added.is_empty() {
                    let count = added.added.len();
                    let said = crate::i18n::ngettext(
                        self.locale,
                        "{count} person added to the group",
                        "{count} people added to the group",
                        count as u32,
                    )
                    .replace("{count}", &count.to_string());
                    self.toast(said);
                }
                let refused: Vec<(String, crate::group_admin::Refusal)> = added
                    .refused
                    .iter()
                    .map(|(id, why)| (self.display_name(id), *why))
                    .collect();
                for said in crate::group_admin::refused_messages(self.locale, &refused) {
                    self.toast(said);
                }
            }
            Err(failure) => {
                if waiting && let Some(draft) = self.new_group.as_mut() {
                    draft.creating = false;
                }
                if live {
                    let said = failure.message(self.locale);
                    self.toast_error(said);
                }
            }
        }
    }

    pub fn toast(&mut self, message: impl Into<String>) {
        let message = message.into();
        let said = self.toast_said(&message);
        self.announcer.say(crate::announcer::Category::Toast, said);
        self.toasts.push(Toast {
            message,
            kind: ToastKind::Info,
            created: Instant::now(),
        });
        while self
            .toasts
            .iter()
            .filter(|toast| toast.kind == ToastKind::Info)
            .count()
            > 4
        {
            if let Some(oldest) = self
                .toasts
                .iter()
                .position(|toast| toast.kind == ToastKind::Info)
            {
                self.toasts.remove(oldest);
            }
        }
    }

    /// A message still names a file that has gone from disk. Its folder would
    /// not help (#662): say so, and have the worker give the bubble back its
    /// download control. A row out of view is mended at the next startup.
    pub(super) fn attachment_missing(&mut self, path: PathBuf) {
        self.toast_error(crate::i18n::gettext(
            self.locale,
            "This file is no longer on this computer. Download it again.",
        ));
        let found = self.open_chat.as_ref().and_then(|chat| {
            let shown = &self.conversations.get(chat)?.messages;
            shown.iter().find_map(|message| {
                let card = message.content.place_of_file(&path)?;
                Some((chat.clone(), message.id.clone(), card))
            })
        });
        if let Some((chat, message, card)) = found {
            self.backend.send(Command::AttachmentMissing {
                chat,
                message,
                card,
                path,
            });
        }
    }

    pub fn toast_error(&mut self, message: impl Into<String>) {
        let message = message.into();
        let said = self.toast_said(&message);
        self.announcer.say(crate::announcer::Category::Error, said);
        log::warn!("an operation failed; details are shown in the window");
        // Errors stay until dismissed: a repeat moves to the end instead of
        // stacking, and only the newest few are kept.
        self.toasts
            .retain(|toast| toast.kind != ToastKind::Error || toast.message != message);
        while self
            .toasts
            .iter()
            .filter(|toast| toast.kind == ToastKind::Error)
            .count()
            >= MAX_ERROR_TOASTS
        {
            let oldest = self
                .toasts
                .iter()
                .position(|toast| toast.kind == ToastKind::Error)
                .expect("counted above");
            self.toasts.remove(oldest);
        }
        self.toasts.push(Toast {
            message,
            kind: ToastKind::Error,
            created: Instant::now(),
        });
    }

    /// Starts the quote a starred row asked for, once the message it points at
    /// is in the open chat. The composer drops a quote whose message has not
    /// loaded, so waiting for it here keeps Reply working from the list.
    pub(super) fn settle_pending_reply(&mut self) {
        let Some((chat, id)) = self.reply_when_loaded.clone() else {
            return;
        };
        let loaded = self.open_chat.as_deref() == Some(chat.as_str())
            && self
                .conversations
                .get(&chat)
                .is_some_and(|conversation| conversation.message(&id).is_some());
        if !loaded {
            return;
        }
        self.reply_when_loaded = None;
        self.reply_to = Some(id.into());
        self.focus_composer = true;
    }

    /// Asks the worker for the starred list again, for the one on screen. A
    /// message that changed in the archive is a stale row otherwise.
    pub(super) fn reload_lists(&mut self) {
        if self.show_starred {
            self.backend.send(Command::LoadStarred);
        }
    }

    /// Drops the star of a message that no longer exists. A message deleted
    /// here, and one revoked for everyone, keep no star: the mark would stay
    /// in the conversation and the open list would hold a row with nothing
    /// left to unstar.
    pub(super) fn forget_star(&mut self, chat: &str, id: &str) {
        if let Some(ids) = self.stars.get_mut(chat) {
            ids.remove(id);
        }
        self.reload_lists();
    }

    /// Chats pinned to the top, counted the way WhatsApp limits them.
    pub(super) fn pinned_count(&self) -> usize {
        self.chats
            .iter()
            .filter(|chat| chat.pinned && !chat.archived)
            .count()
    }

    /// Tells the backend whether the person is looking at the app, so the
    /// phone keeps its notifications while they are not.
    pub(super) fn report_presence(&mut self) {
        let looking =
            self.window_focused && !self.window_hidden && !self.power.conditions().display_off;
        let active = self.active;
        for (index, account) in self.accounts.iter_mut().enumerate() {
            let online = looking && index == active;
            if account.reported_online != Some(online) {
                account.reported_online = Some(online);
                account.backend.send(Command::SetOnline(online));
            }
        }
    }

    /// Processes app state shared by windowed and headless modes.
    pub fn background_frame(&mut self, ctx: &egui::Context) {
        // Events are drained before frame_ui observes focus. Losing focus in
        // this frame must take effect before an incoming chat update can read it.
        if self.window_hidden || ctx.input(|input| input.viewport().focused) == Some(false) {
            self.window_focused = false;
        }
        self.tick_app_lock(ctx);
        self.tick_login_item();
        // Nobody reads behind the lock screen: messages stay unread, the
        // phone keeps notifying, and notifications here say nothing.
        if self.app_lock.is_locked() {
            self.window_focused = false;
        }
        self.report_presence();
        self.handle_power();
        self.track_focus(ctx, Instant::now());
        self.handle_tray();
        #[cfg(target_os = "macos")]
        self.actions.extend(crate::macos::drain(self.window_hidden));
        self.handle_control_commands();
        self.poll_custom_themes();
        let wallpaper = self.account().settings.wallpaper_image.clone();
        self.wallpaper_image.sync(wallpaper.as_deref(), &self.waker);
        self.handle_notification_opens();
        // Before this frame's pages: a reader who moved on ends the wait.
        self.end_pending_follow(ctx);
        self.handle_events();
        for uri in std::mem::take(&mut self.stale_images) {
            crate::image_cache::forget(ctx, &uri);
        }
        self.tick(ctx);
        self.tick_audio(ctx);
        self.tick_video(ctx);
        self.apply_actions(ctx);
        self.sync_chat_export_permission();
        self.sync_prefetch();
        self.hold_media();
        self.follow_receipts();
        self.sync_badge();
        self.request_attention(ctx);
    }

    /// Answers the system's sleep and wake. Every account reconnects its link
    /// after a wake (Linux and Windows report it; macOS does not yet, so
    /// there the worker's link watch notices the sleep on its own). Settings
    /// waiting for their debounced save are saved before the machine sleeps
    /// or the session ends.
    pub(super) fn handle_power(&mut self) {
        for event in self.power.events() {
            match event {
                fastframe_power::Event::Suspending(ack)
                | fastframe_power::Event::EndingSession(ack) => {
                    self.save_state();
                    // Within the time the system waits for the app.
                    self.files.flush(Duration::from_millis(1500));
                    ack.done();
                }
                fastframe_power::Event::Resumed => {
                    for account in &self.accounts {
                        account.backend.send(Command::Resumed);
                    }
                }
            }
        }
    }

    /// Highlights the taskbar entry for a message that notified while the
    /// window is open behind others, as KDE Plasma's task manager shows for
    /// chat apps. The desktop clears it once the window is focused. Linux
    /// only: elsewhere it would bounce the Dock or flash the taskbar. Asks the
    /// viewport too, since `window_focused` stays false behind the app lock
    /// even while the lock screen has the focus.
    pub(super) fn request_attention(&mut self, ctx: &egui::Context) {
        let skip = fastframe_desktop::is_gnome()
            || hyprland(
                std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some(),
                std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref(),
            );
        self.request_attention_on(ctx, skip);
    }

    /// [`Self::request_attention`] on a desktop that marks no taskbar entry
    /// for the request (`skip`) or one that does. GNOME shows its own "is
    /// ready" notice instead (#466), and Hyprland focuses the window when
    /// `misc:focus_on_activate` is on (#530).
    pub(super) fn request_attention_on(&mut self, ctx: &egui::Context, skip: bool) {
        if std::mem::take(&mut self.wants_attention)
            && cfg!(target_os = "linux")
            && !skip
            && !self.window_hidden
            && !self.window_focused
            && ctx.input(|input| input.viewport().focused) != Some(true)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
    }

    /// Collects a finished read or change of the login item.
    pub(super) fn tick_login_item(&mut self) {
        let Some(outcome) = self.login_item.poll() else {
            return;
        };
        match outcome.state {
            Ok(state) => {
                self.start_with_system = crate::autostart::switch(state);
                if outcome.changed && matches!(state, fastframe_autostart::State::NeedsApproval(_))
                {
                    self.toast("Allow WhatsappBro in System Settings, under Login Items.");
                }
            }
            Err(error) => {
                if outcome.changed {
                    self.toast_error(format!("Could not change the login item: {error}"));
                }
            }
        }
    }

    /// Collects a finished password check, and locks once WhatsappBro has gone
    /// unused for the chosen time. Inactivity counts while the window is
    /// hidden too: only input in the window restarts it.
    pub(super) fn tick_app_lock(&mut self, ctx: &egui::Context) {
        if let Some(outcome) = self.app_lock.poll() {
            self.app_lock_outcome(outcome);
        }
        if self.settings.app_lock_hash.is_none() {
            // Nothing to unlock with; never leave the window stuck.
            if self.app_lock.is_locked() {
                self.app_lock.release();
            }
            return;
        }
        if self.app_lock.is_locked() {
            return;
        }
        // Recording a voice message is using WhatsappBro, keys or not.
        if self.recording.is_some() {
            self.app_lock.note_input();
        }
        let left = self
            .app_lock
            .idle_left(self.settings.app_lock_after.duration());
        if left.is_zero() {
            self.lock_app();
        } else {
            ctx.request_repaint_after(left);
        }
    }

    /// Hides everything behind the lock screen. What was open stays open
    /// for after the unlock, except what plays, records, or shows beyond the
    /// window: media stops, a recording is discarded, the locked-chats folder
    /// closes, and notifications already on the desktop are withdrawn.
    pub fn lock_app(&mut self) {
        if self.settings.app_lock_hash.is_none() || self.app_lock.is_locked() {
            return;
        }
        self.app_lock.lock();
        // Nothing private stays readable in the tree behind the lock screen.
        self.announcer.forget_private();
        self.window_focused = false;
        self.flush_open_draft();
        self.recording = None;
        self.player.stop();
        self.video.stop();
        self.voice_chat = None;
        self.voice_wanted = None;
        self.video_wanted = None;
        // A replied message is never found over the lock screen.
        self.pending_follow = None;
        self.dropping = false;
        self.notifications.clear_all();
        self.clear_chat_lock_entry();
        if self.dialog == Some(Dialog::UnlockLockedChats) {
            self.dialog = None;
        }
        if self.locked_folder || self.secret_code_matched() {
            self.close_locked_folder();
            self.search.clear();
            self.search_hits.clear();
        }
        self.copy_rows
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    /// Queues what a request held by the app lock asked for, in its own
    /// account: a notification's, or `here` for a link. The switch is queued
    /// too, so each request lands in its account after the ones before it.
    pub(super) fn replay_deferred(&mut self, request: crate::app_lock::Deferred, here: &AccountId) {
        use crate::app_lock::Deferred;
        let account = match &request {
            Deferred::Message(target) => target.account.clone(),
            Deferred::Chat(_) | Deferred::Invite(_) => here.clone(),
        };
        self.actions.push(Action::SwitchAccount(account));
        match request {
            Deferred::Message(target) => {
                // A call's notification has no message: switching to its
                // account is all it asked for.
                if let Some(message) = target.message {
                    self.actions.push(Action::OpenMessage {
                        chat: target.chat,
                        message,
                    });
                }
            }
            Deferred::Chat(request) => {
                self.actions.push(Action::ShowWindow);
                self.actions.push(Action::StartChat {
                    dismiss_dialog: true,
                    name: request.display_name(),
                    id: request.chat.clone(),
                });
                if let Some(text) = request.text {
                    self.actions.push(Action::PrefillComposer {
                        chat: request.chat,
                        text,
                    });
                }
            }
            Deferred::Invite(code) => {
                self.actions
                    .push(Action::OpenUrl(format!("https://chat.whatsapp.com/{code}")));
            }
        }
    }

    /// Applies what the password thread worked out.
    pub(super) fn app_lock_outcome(&mut self, outcome: crate::app_lock::Outcome) {
        use crate::app_lock::{FormError, Outcome};
        match outcome {
            Outcome::Unlock(matched) => {
                if !self.app_lock.is_locked() {
                    return;
                }
                self.app_lock.unlocked(matched);
                if matched {
                    // In the order they were asked for, so the last one is
                    // what the reader finds on screen. Nothing switches
                    // accounts while locked, so a link was meant for the
                    // account on screen now.
                    let here = self.account().id.clone();
                    for request in std::mem::take(&mut self.app_lock.deferred) {
                        self.replay_deferred(request, &here);
                    }
                }
            }
            Outcome::WrongCurrent => {
                if let Some(form) = &mut self.app_lock.form {
                    form.busy = false;
                    form.error = Some(FormError::WrongCurrent);
                }
            }
            Outcome::Set(verifier) => {
                if self.app_lock.form.take().is_none() {
                    return;
                }
                self.settings.app_lock_hash = Some(verifier);
                self.app_lock.note_input();
                self.save_settings();
                self.toast(crate::i18n::gettext(self.locale, "App lock password saved"));
            }
            Outcome::TurnOff => {
                if self.app_lock.form.take().is_none() {
                    return;
                }
                self.settings.app_lock_hash = None;
                self.save_settings();
                self.toast(crate::i18n::gettext(self.locale, "App lock turned off"));
            }
        }
    }

    /// Forgets the app lock password and lifts the lock: after unlinking,
    /// when nothing is left behind it.
    pub(super) fn forget_app_lock(&mut self) {
        self.app_lock.form = None;
        self.app_lock.deferred.clear();
        self.app_lock.release();
        if self.settings.app_lock_hash.take().is_some() {
            self.save_settings();
        }
    }

    /// Mirrors the unread chat count onto the taskbar icon, where the desktop
    /// reads it. The badge ignores repeats, so calling this each frame is cheap.
    pub(super) fn sync_badge(&mut self) {
        let count = self.unread_chat_count_everywhere();
        if let Some(badge) = &mut self.badge {
            badge.set(count);
        }
    }

    /// The unread chat count for the Windows taskbar overlay, which the window
    /// applies itself; `None` in demo and test runs.
    #[cfg(target_os = "windows")]
    pub fn taskbar_badge_count(&self) -> Option<u32> {
        self.badge.as_ref()?.count()
    }

    /// Pauses other apps' music while recording or playing audio, as the
    /// settings allow, and resumes it once neither needs quiet.
    pub(super) fn hold_media(&mut self) {
        let wanted = self.pauses_media && self.wants_quiet();
        if wanted != self.media_hold.is_some() {
            self.media_hold = wanted.then(crate::media_pause::hold);
        }
    }

    /// Whether recording or playback needs other apps' media paused now. A
    /// run of voice messages keeps it paused while the next clip downloads, so
    /// music does not resume and pause again between clips, but only for a
    /// while.
    pub(super) fn wants_quiet(&self) -> bool {
        let fetching_next = self
            .voice_wanted
            .as_ref()
            .is_some_and(|(_, _, since)| since.elapsed() < VOICE_FETCH_HOLD);
        self.settings.pause_other_media
            && (self.recording.is_some()
                || self.call_live()
                || self.player.is_playing()
                || fetching_next
                || self.video.is_active() && !self.video.muted())
    }

    /// Keeps the backend following receipts for exactly the group message
    /// whose "Message info" is open. A direct message's times are on its row.
    pub(super) fn follow_receipts(&mut self) {
        let wanted = match &self.dialog {
            Some(Dialog::MessageInfo { chat, message })
                if crate::model::ChatKind::from_id(chat) == crate::model::ChatKind::Group =>
            {
                Some((chat.clone(), message.clone()))
            }
            _ => None,
        };
        if wanted == self.receipts_watch {
            return;
        }
        self.message_receipts = None;
        self.receipts_watch = wanted.clone();
        self.backend.send(Command::WatchReceipts(wanted));
    }

    /// Polls audio state and schedules repaints while it changes.
    pub(super) fn tick_audio(&mut self, ctx: &egui::Context) {
        if let Err(error) = self.player.poll() {
            self.toast_error(error);
        }
        if let Some(finished) = self.player.take_finished() {
            self.continue_voice(&finished);
        }
        if let Some(error) = self.recording.as_ref().and_then(Recorder::failure) {
            self.recording = None;
            self.recording_failed(&error);
        }
        // The playback bar, the recording light and the waveform only show
        // progress, so they step while a screen reader is attached.
        let stepped = crate::motion::screen_reader_attached(ctx);
        if let Some(recorder) = &self.recording {
            recorder.set_stepped(stepped);
        }
        if self.player.is_playing() || self.recording.is_some() {
            self.waker.wake_after(if stepped {
                crate::motion::STEP
            } else {
                Duration::from_millis(40)
            });
        }
        // Let the media hold lapse on time if the next clip never lands.
        if let Some((_, _, since)) = &self.voice_wanted {
            let left = VOICE_FETCH_HOLD.saturating_sub(since.elapsed());
            if !left.is_zero() {
                self.waker.wake_after(left);
            }
        }
    }

    /// Shows the playing video's frames, stops it once its chat is left, and
    /// hands a video it cannot decode to the system player.
    pub(super) fn tick_video(&mut self, ctx: &egui::Context) {
        let playing_status_video = self.video_chat.as_deref() == Some("status@broadcast");
        if self.video.message().is_some()
            && if playing_status_video {
                self.status_viewer.is_none()
            } else {
                self.video_chat != self.open_chat
            }
        {
            self.video.stop();
            if playing_status_video {
                self.video_chat = None;
            }
        }
        // The viewer shows the open chat's media, and leaves with it.
        if self
            .image_preview
            .as_ref()
            .is_some_and(|preview| self.open_chat.as_deref() != Some(preview.chat()))
        {
            self.image_preview = None;
            self.viewer_media.clear();
            self.viewer_media_chat = None;
            self.viewer_media_state.clear();
        }
        // Larger frames while the viewer or status viewer shows the clip, the
        // bubble's size otherwise.
        self.video
            .set_expanded(self.image_preview.is_some() || self.status_viewer.is_some());
        if let Some(crate::video::Notice::Unsupported(path)) = self.video.poll(ctx) {
            self.toast(crate::i18n::gettext(
                self.locale,
                "This video opens in your system player",
            ));
            self.actions.push(Action::OpenFile(path));
        }
    }

    /// Plays or pauses a video in its message. A video message, the round
    /// kind, sends its played receipt like a voice message.
    pub(super) fn play_video(&mut self, message: String, path: PathBuf) {
        let Some(chat) = self.open_chat.clone() else {
            return;
        };
        // One sound at a time; a video also ends a run of voice messages.
        self.player.stop();
        self.voice_chat = None;
        self.voice_wanted = None;
        let starting = self.video.message() != Some(message.as_str());
        self.video.toggle(&message, &path);
        self.video_chat = Some(chat.clone());
        let note = self
            .conversations
            .get(&chat)
            .and_then(|conversation| conversation.message(&message))
            .is_some_and(|row| matches!(row.content, Content::Video { note: true, .. }));
        if starting && note {
            self.tell_played(message);
        }
    }

    /// Opens the full-window viewer on `preview`, and asks for the album
    /// around it, so stepping through the chat's photos and clips works from
    /// the first frame.
    pub(super) fn open_viewer(&mut self, preview: PreviewState, ctx: &egui::Context) {
        // The viewer takes the screen: a clip playing in the chat behind it
        // would keep its sound over whatever opens here.
        if self.video.message() != Some(preview.message()) {
            self.video.stop();
        }
        self.viewer_media.clear();
        self.viewer_media_state.clear();
        self.viewer_media_chat = Some(preview.chat().to_owned());
        self.backend.send(Command::LoadChatMedia {
            chat: preview.chat().to_owned(),
            around: Some(preview.message().to_owned()),
        });
        self.image_preview = Some(preview);
        self.dialog = None;
        self.picker = None;
        // egui drops the focus of widgets behind a modal only from the frame
        // after it first shows; until then a focused composer would still
        // take Enter and send the draft. Opened from the keys or for a screen
        // reader, anything else keeps focus until the viewer takes it, in the
        // pass that shows it (`ui::overlay`): let go now, focus would be on
        // the window meanwhile.
        let composer = crate::ui::conversation::composer_id();
        let followed = crate::ui::overlay::followed(ctx);
        ctx.memory_mut(|memory| {
            if let Some(focused) = memory.focused()
                && (focused == composer || !followed)
            {
                memory.surrender_focus(focused);
            }
        });
    }

    /// Plays a video, or a motion photo's clip, across the window: in the
    /// viewer, which opens on it unless it is already showing that message.
    pub(super) fn expand_video(&mut self, message: String, path: PathBuf, ctx: &egui::Context) {
        let Some(chat) = self.open_chat.clone() else {
            return;
        };
        // A motion photo's clip plays over its photo, which stays the item.
        let photo = self
            .conversations
            .get(&chat)
            .and_then(|conversation| conversation.message(&message))
            .and_then(|row| match &row.content {
                Content::Image {
                    media,
                    motion: Some(motion),
                    ..
                } if motion.path.as_deref() == Some(path.as_path()) => media.path.clone(),
                _ => None,
            });
        let showing = self
            .image_preview
            .as_ref()
            .is_some_and(|preview| preview.chat() == chat && preview.message() == message);
        if !showing {
            let preview = match &photo {
                Some(photo) => PreviewState::new(Some(photo.clone()), chat, message.clone()),
                None => PreviewState::new_clip(path.clone(), chat, message.clone()),
            };
            self.open_viewer(preview, ctx);
        }
        if photo.is_some()
            && let Some(preview) = &mut self.image_preview
        {
            preview.play_motion(path.clone());
        }
        self.video.set_expanded(true);
        if self.video.message() != Some(message.as_str())
            || self.video.path() != Some(path.as_path())
        {
            self.play_video(message, path);
        }
        if self.video.message().is_some() {
            self.video.resume();
        }
    }

    /// Plays or pauses audio and sends the first played receipt when needed.
    pub(super) fn play_voice(&mut self, message: String, path: PathBuf) {
        self.video.stop();
        self.voice_wanted = None;
        self.voice_chat = self.open_chat.clone();
        self.voice_clip_chat = self.open_chat.clone();
        self.sync_voice_speed();
        if let Err(error) = self.player.toggle(&message, &path) {
            self.toast_error(error);
            return;
        }
        self.tell_played(message);
    }

    /// Gives `chat` its own voice message speed, or `None` to follow
    /// Settings.
    pub(super) fn set_chat_voice_speed(&mut self, chat: ChatId, speed: Option<f32>) {
        let speed = speed.map(crate::audio::supported_speed);
        if let Some(known) = self.chat_mut(&chat) {
            known.voice_speed = speed;
        }
        self.sync_voice_speed();
        self.backend
            .send(Command::SetChatVoiceSpeed { chat, speed });
    }

    /// Plays the clip in the player at the speed of its own chat, which may
    /// not be the one on screen.
    pub(super) fn sync_voice_speed(&mut self) {
        let chat = self.voice_clip_chat.clone().or(self.open_chat.clone());
        self.player.set_speed(self.voice_speed_in(chat.as_deref()));
    }

    /// The clip in the player and its chat, while that chat is not the one
    /// on screen, whose bubble has the controls.
    pub fn voice_elsewhere(&self) -> Option<(ChatId, String)> {
        let message = self.player.current()?;
        let chat = self.voice_clip_chat.as_ref()?;
        let on_screen =
            self.chat_view() && self.current_chat().is_some_and(|open| open.id == *chat);
        (!on_screen).then(|| (chat.clone(), message.to_owned()))
    }

    /// What the bar for a clip in `chat` calls it. A locked chat stays
    /// unnamed while its folder is closed.
    pub fn voice_chat_title(&self, chat: &str) -> String {
        match self.chat(chat) {
            Some(known) if known.locked && !self.locked_folder_open() => {
                crate::i18n::gettext(self.locale, "Locked chat").into_owned()
            }
            Some(known) => self.chat_title(known),
            None => crate::i18n::gettext(self.locale, "Voice message").into_owned(),
        }
    }

    /// Files the clip in the player under `chat`, as playing it there would.
    #[cfg(any(test, feature = "demo"))]
    pub fn play_clip_from(&mut self, chat: &str) {
        self.voice_clip_chat = Some(chat.to_owned());
    }

    pub(super) fn tell_played(&mut self, message: String) {
        let Some(chat) = self.open_chat.clone() else {
            return;
        };
        if self.played_told.contains(&message) {
            return;
        }
        let Some(row) = self
            .conversations
            .get(&chat)
            .and_then(|conversation| conversation.message(&message))
        else {
            return;
        };
        // Played on another device: the phone already told the sender.
        if row.from_me || row.status == Delivery::Played {
            return;
        }
        let sender = row.sender.clone();
        self.played_told.insert(message.clone());
        self.backend.send(Command::MarkPlayed {
            chat,
            message,
            sender,
            receipts: self.account().settings.send_read_receipts,
        });
    }

    /// Starts the next unheard voice message after one plays to its end, as
    /// the phone does. Only a clip that finished in the chat the reader is
    /// still in carries on. A clip that is not downloaded yet is fetched first
    /// and plays when it lands.
    pub(super) fn continue_voice(&mut self, finished: &str) {
        let Some(chat) = self.open_chat.clone() else {
            return;
        };
        if self.voice_chat.as_ref() != Some(&chat) {
            return;
        }
        let Some(next) = self.next_voice_after(&chat, finished) else {
            return;
        };
        self.follow_message(&chat, &next);
        match self
            .conversations
            .get(&chat)
            .and_then(|conversation| conversation.message(&next))
            .and_then(|message| message.content.media())
            .and_then(|media| media.path.clone())
        {
            Some(path) => self.actions.push(Action::PlayVoice {
                message: next,
                path,
            }),
            None => {
                self.voice_wanted = Some((chat.clone(), next.clone(), Instant::now()));
                self.actions.push(Action::Download {
                    manual: false,
                    card: None,
                    chat,
                    message: next,
                });
            }
        }
    }

    /// The next voice message after `finished` that the reader has not heard
    /// yet. As on the phone, the run goes through consecutive voice messages:
    /// the reader's own and those already played here are passed over, and
    /// anything else, an audio file included, ends it.
    pub(super) fn next_voice_after(&self, chat: &str, finished: &str) -> Option<String> {
        let conversation = self.conversations.get(chat)?;
        let position = conversation
            .messages
            .iter()
            .position(|message| message.id == finished)?;
        let voice_note = |message: &Message| {
            matches!(
                message.content,
                Content::Audio {
                    voice_note: true,
                    ..
                }
            )
        };
        if !voice_note(&conversation.messages[position]) {
            return None;
        }
        conversation.messages[position + 1..]
            .iter()
            .take_while(|message| voice_note(message))
            .find(|message| {
                !message.from_me
                    && message.status != Delivery::Played
                    && !self.played_told.contains(&message.id)
            })
            .map(|message| message.id.clone())
    }
}
