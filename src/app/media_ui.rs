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
    pub(super) fn return_from_reaction_picker(&mut self, picker_open: bool) {
        if std::mem::take(&mut self.reaction_from_list) && picker_open {
            self.focus_composer = false;
            self.focus_messages = true;
        }
    }

    /// Scrolls the open chat to message `id`, loading older history toward it
    /// when it is not loaded; `follow` also makes it the list's current one.
    /// Returns whether it asked for that history.
    pub(super) fn scroll_to_message(&mut self, id: String, follow: bool) -> bool {
        self.scroll_to_bottom = false;
        let Some(chat) = self.open_chat.clone() else {
            return false;
        };
        let asked = self.load_until(&chat, &id);
        if follow {
            self.follow_message(&chat, &id);
        }
        self.jump_highlight = Some(JumpHighlight::new(chat, id.clone()));
        self.scroll_anchor = Some(id);
        asked
    }

    /// Asks for older archive pages down to message `id` when it is not
    /// loaded and no older page is already on its way. Returns whether it
    /// asked.
    pub(super) fn load_until(&mut self, chat: &str, id: &str) -> bool {
        // Load older archive pages toward the target.
        let load = {
            let conversation = self.conversations.entry(chat.to_owned()).or_default();
            if conversation.message(id).is_none() && !conversation.loading_older {
                conversation.messages.first().map(|oldest| {
                    conversation.loading_older = true;
                    (oldest.timestamp, oldest.id.clone())
                })
            } else {
                None
            }
        };
        let Some(before) = load else {
            return false;
        };
        self.backend.send(Command::LoadUntil {
            chat: chat.to_owned(),
            id: id.to_owned(),
            before,
        });
        true
    }

    /// An older page arrived in `chat`: the replied message the keys wait for
    /// is followed once it is there. Another page (one already on its way when
    /// G was pressed, or the phone's) only lets the wait ask for its own; the
    /// answer to its own request is the one that can say the message is not
    /// there, as can a `complete` page, after which there is no older history
    /// to bring it.
    pub(super) fn settle_pending_follow(&mut self, chat: &str, empty: bool, complete: bool) {
        let Some(mut pending) = self.pending_follow.clone() else {
            return;
        };
        if pending.chat != chat {
            return;
        }
        let found = self
            .conversations
            .get(chat)
            .is_some_and(|conversation| conversation.message(&pending.message).is_some());
        if found {
            self.pending_follow = None;
            self.follow_message(chat, &pending.message);
        } else if complete {
            // The chat's history is all here, and the message is not in it.
            self.pending_follow = None;
            let text = crate::i18n::gettext(self.locale, "Replied message not found");
            self.announcer.say(crate::announcer::Category::Status, text);
        } else if !pending.asked {
            pending.asked = self.load_until(chat, &pending.message);
            self.pending_follow = Some(pending);
        } else if empty {
            // Its own request found nothing more toward it: once this
            // frame's events are in, `end_pending_follow` says the message
            // is not found. A request that failed says why instead
            // (`Event::HistoryUnavailable`). Nothing else may come to draw
            // that frame before the next key, which would end the wait
            // unsaid, so it is asked for.
            pending.answered = true;
            self.pending_follow = Some(pending);
            self.waker.wake();
        }
    }

    /// Ends the replied message's wait quietly once the reader moved on: to
    /// another chat, to another widget, behind the lock, or with a key or
    /// text after the one that asked. A key held down is not a new one: its
    /// repeats, and the text they type, leave the wait alone. An answer that
    /// came empty says the message is not there.
    pub(super) fn end_pending_follow(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_follow.as_ref() else {
            return;
        };
        let typed = ctx.cumulative_frame_nr() > pending.frame
            && ctx.input(|input| {
                let events = &input.raw.events;
                let held = events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            pressed: true,
                            repeat: true,
                            ..
                        }
                    )
                });
                events.iter().any(|event| match event {
                    egui::Event::Key {
                        pressed: true,
                        repeat,
                        ..
                    } => !repeat,
                    egui::Event::Text(_) => !held,
                    egui::Event::Paste(_) => true,
                    _ => false,
                })
            });
        let moved_on = self.open_chat.as_deref() != Some(pending.chat.as_str())
            || ctx.memory(|memory| memory.focused()) != pending.focus
            || self.app_lock.is_locked()
            || typed;
        let answered = pending.answered;
        if moved_on {
            self.pending_follow = None;
        } else if answered {
            self.pending_follow = None;
            let text = crate::i18n::gettext(self.locale, "Replied message not found");
            self.announcer.say(crate::announcer::Category::Status, text);
        }
    }

    /// Makes `message` the current one in `chat`'s message list, where the
    /// app just took the reader on its own (the next voice message, a quote,
    /// a search result), so the list and the view agree. A focused list also
    /// scrolls it into view.
    pub fn follow_message(&mut self, chat: &str, message: &str) {
        // The reader went somewhere: a replied message still loading does
        // not take the list back later.
        self.pending_follow = None;
        self.message_cursor
            .insert(chat.to_owned(), message.to_owned());
        if self.messages_focused && self.open_chat.as_deref() == Some(chat) {
            self.reveal_cursor = true;
        }
    }

    /// About how many messages fill the open chat's view: its height over
    /// the median height of the rows laid out so far, at least one. PgUp and
    /// PgDn move the message list's cursor by this many; 8 before the list
    /// has been measured.
    pub fn message_page_rows(&self, ctx: &egui::Context, chat: &str) -> usize {
        let viewport = ctx
            .data(|data| {
                data.get_temp::<(f32, f32)>(crate::ui::conversation::scroll_metrics_id(
                    &chat.to_owned(),
                ))
            })
            .map(|(_, height)| height);
        let mut heights: Vec<f32> = self
            .conversations
            .get(chat)
            .map(|conversation| {
                conversation
                    .rows
                    .values()
                    // An album's later items take no height of their own.
                    .filter(|row| row.pass.is_some() && row.height > 0.0)
                    .map(|row| row.height)
                    .collect()
            })
            .unwrap_or_default();
        heights.sort_by(f32::total_cmp);
        match (viewport, heights.get(heights.len() / 2)) {
            (Some(viewport), Some(&median)) if median > 0.0 => {
                ((viewport / median).floor() as usize).max(1)
            }
            _ => 8,
        }
    }

    /// Stops and sends a recording unless it is under one second. With no
    /// recorder running, sends the open chat's refused voice message again;
    /// it quotes whatever the reply banner shows now, so a reply the worker
    /// refused for its missing original is only sent unquoted after the
    /// user cancels the reply.
    pub(super) fn send_recording(&mut self) {
        let Some(recorder) = self.recording.take() else {
            if let Some(chat) = self.open_chat.clone()
                && self
                    .unsent_voice
                    .as_ref()
                    .is_some_and(|(unsent, _)| *unsent == chat)
            {
                if self
                    .reply_to
                    .as_ref()
                    .is_some_and(|target| !self.reply_source_visible(target, &chat))
                {
                    self.send_refused(
                        chat,
                        self.reply_to.clone(),
                        Unsent::Text(String::new()),
                        Refusal::QuoteUnavailable,
                    );
                    return;
                }
                let Some((_, samples)) = self.unsent_voice.take() else {
                    return;
                };
                let quoting = self.reply_to.take();
                self.backend.send(Command::SendVoice {
                    chat,
                    samples,
                    quoting,
                });
                self.follow_outgoing();
            }
            return;
        };
        let Some(chat) = self.open_chat.clone() else {
            return;
        };
        match recorder.finish() {
            Ok(samples) if samples.len() < crate::voice::RATE as usize / 2 => {}
            Ok(samples) => {
                if self
                    .reply_to
                    .as_ref()
                    .is_some_and(|target| !self.reply_source_visible(target, &chat))
                {
                    self.send_refused(
                        chat,
                        self.reply_to.clone(),
                        Unsent::Voice(samples),
                        Refusal::QuoteUnavailable,
                    );
                    return;
                }
                let quoting = self.reply_to.take();
                self.backend.send(Command::SendVoice {
                    chat,
                    samples,
                    quoting,
                });
                self.follow_sent_chat();
            }
            Err(error) => self.recording_failed(&error),
        }
    }

    pub(super) fn recording_failed(&mut self, error: &str) {
        // Microphone errors name only the device and its stream, never what
        // was said, so the log keeps them for bug reports (#382).
        log::warn!("recording failed: {error}");
        self.toast_error(format!("Could not record: {error}"));
    }

    /// Replace a macOS window when the selected theme needs a different surface.
    #[cfg(target_os = "macos")]
    pub fn match_window_transparency(&mut self, ctx: &egui::Context, transparent: bool) {
        let wanted = crate::backdrop::transparent_window(
            self.palette.vibrant(),
            self.palette.window.a() < 255,
        );
        if wanted != transparent && !self.reopen && !self.window_hidden {
            self.reopen = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    pub fn frame_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        // Some window managers leave a new window behind the last app (#755).
        if std::mem::take(&mut self.wants_focus) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        self.settle_pending_reply();
        self.copy_rows
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        *self
            .selection_view
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
        self.apply_theme(ctx);
        let user_input = ctx.input(|input| input.events.iter().any(is_user_input));
        if user_input {
            self.app_lock.note_input();
        }
        let _cursor_style = crate::motion::idle_text_cursor(ui, user_input);
        let locked = self.app_lock.is_locked();
        // Behind the lock screen nobody is reading; unlocking counts as
        // coming back to the window.
        let focused = ctx.input(|input| input.viewport().focused.unwrap_or(true)) && !locked;
        let regained_focus = focused && !self.window_focused;
        // Mark messages received while hidden as read on window return.
        if regained_focus
            && self.chat_view()
            && let Some(open) = self.open_chat.clone()
            && self.chat(&open).is_some_and(|chat| chat.unread > 0)
        {
            self.mark_read(&open);
        }
        // Coming back to the window (Alt+Tab, a screen reader dialog) leaves
        // the reader on whatever had focus, in any section: egui keeps it
        // while the window is away. Only with nothing focused does the
        // message field take it. Unlocking counts as coming back, and the
        // lock screen's field, gone now, is nothing to return to.
        if regained_focus
            && ctx
                .memory(|memory| memory.focused())
                .is_none_or(|id| id == egui::Id::new(crate::ui::lock::PASSWORD_ID))
        {
            self.refocus_composer(ctx);
        }
        self.window_focused = focused;
        self.report_presence();
        if locked {
            // Files dropped or pasted on the lock screen go nowhere.
            self.dropping = false;
        } else {
            self.apply_scroll(ctx);
            self.route_scroll(ctx);
            Self::paste_shift_insert(ctx);
            self.take_drops_and_pastes(ctx);
        }
        crate::ui::show(self, ui);
        self.apply_actions(ctx);
        // After the view and its actions, so a change this frame starts the
        // pause from now. Nobody types behind the lock screen.
        if !locked && let Some(wait) = self.watch_link_preview(ctx.input(|input| input.time)) {
            ctx.request_repaint_after(wait);
        }
        crate::ui::overlay::settle(self, ctx);
        // The old colours, if a change is being revealed, go over everything.
        self.theme_transition.paint(ctx);
        // Release the image caches of everything that scrolled away.
        crate::image_cache::sweep(ctx);
        // Only fading info toasts animate. Errors wait for the reader.
        if self
            .toasts
            .iter()
            .any(|toast| toast.kind == ToastKind::Info)
        {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    pub(super) fn request_gif_page(&mut self, offset: usize) {
        self.gif_request = self.gif_request.wrapping_add(1);
        self.gif_pending = true;
        self.gif_error = None;
        self.backend.send(Command::SearchGifs {
            query: self.gif_query.clone(),
            key: self.settings.effective_giphy_key().unwrap_or_default(),
            offset,
            request: self.gif_request,
        });
    }

    pub(super) fn format_composer(
        &mut self,
        ctx: &egui::Context,
        format: crate::model::ComposerFormat,
        start: usize,
        end: usize,
    ) {
        if self.open_chat.is_none()
            || self.current_chat().is_some_and(|chat| !chat.can_send())
            || start >= end
            || end > self.composer.chars().count()
        {
            return;
        }
        let spans = composer_format_spans(&self.composer, start, end, format);
        let (Some(first), Some(last)) = (spans.first(), spans.last()) else {
            return;
        };
        let marker = format.marker();
        let selected = (
            first.0 + marker.len(),
            last.1 + marker.len() * (2 * spans.len() - 1),
        );
        let byte = |at| {
            self.composer
                .char_indices()
                .nth(at)
                .map_or(self.composer.len(), |(byte, _)| byte)
        };
        let bytes: Vec<(usize, usize)> = spans
            .iter()
            .map(|&(from, to)| (byte(from), byte(to)))
            .collect();
        let id = egui::Id::new("composer-text");
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let original = egui::text::CCursorRange::two(
            egui::text::CCursor::new(start),
            egui::text::CCursor::new(end),
        );
        let mut undo = state.undoer();
        undo.add_undo(&(original, self.composer.clone()));
        // From the end, so each insertion leaves the offsets before it valid.
        for &(from, to) in bytes.iter().rev() {
            self.composer.insert_str(to, marker);
            self.composer.insert_str(from, marker);
        }
        let range = egui::text::CCursorRange::two(
            egui::text::CCursor::new(selected.0),
            egui::text::CCursor::new(selected.1),
        );
        // Feeding the edited state clears redos left by an earlier Undo.
        undo.feed_state(
            ctx.input(|input| input.time),
            &(range, self.composer.clone()),
        );
        state.set_undoer(undo);
        state.cursor.set_char_range(Some(range));
        egui::TextEdit::store_state(ctx, id, state);
        ctx.memory_mut(|memory| memory.request_focus(id));
        self.emoji_start = None;
        self.mention_start = None;
        self.focus_composer = true;
    }

    /// Inserts text at the composer cursor or end.
    pub(super) fn insert_in_composer(&mut self, ctx: &egui::Context, text: &str) {
        let id = egui::Id::new("composer-text");
        let at = egui::TextEdit::load_state(ctx, id)
            .and_then(|state| state.cursor.char_range())
            .map(|range| range.primary.index.0)
            .unwrap_or_else(|| self.composer.chars().count());
        let at = at.min(self.composer.chars().count());
        let byte = self
            .composer
            .char_indices()
            .nth(at)
            .map_or(self.composer.len(), |(byte, _)| byte);
        self.composer.insert_str(byte, text);
        self.set_composer_cursor(ctx, at + text.chars().count());
    }

    pub(super) fn invalidate_composer_undo(&mut self) {
        self.composer_undo_epoch = self.composer_undo_epoch.wrapping_add(1);
    }

    /// Keep the fixed editor id for focus/cursor handling, but discard undo
    /// snapshots before keyboard input reaches a different composer owner.
    pub(crate) fn prepare_composer_undo(&self, ctx: &egui::Context) {
        let id = egui::Id::new("composer-text");
        let owner_id = id.with("undo-owner");
        let owner = (
            self.account().id.clone(),
            self.open_chat.clone(),
            self.editing.clone(),
            self.composer_undo_epoch,
        );
        let previous = ctx.data(|data| {
            data.get_temp::<(AccountId, Option<ChatId>, Option<String>, u64)>(owner_id)
        });
        if previous.as_ref() != Some(&owner) {
            if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
                state.clear_undoer();
                egui::TextEdit::store_state(ctx, id, state);
            }
            ctx.data_mut(|data| data.insert_temp(owner_id, owner));
        }
    }

    pub(super) fn set_composer_cursor(&self, ctx: &egui::Context, at: usize) {
        let id = egui::Id::new("composer-text");
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(at),
            )));
        egui::TextEdit::store_state(ctx, id, state);
    }

    pub(super) fn remember_emoji(&mut self, emoji: &str) {
        self.settings.recent_emoji.retain(|known| known != emoji);
        self.settings.recent_emoji.insert(0, emoji.to_owned());
        self.settings.recent_emoji.truncate(36);
        self.mark_settings_dirty();
    }

    /// Pastes the clipboard's text on Shift+Insert, as Linux applications do.
    ///
    /// egui-winit turns only Ctrl/Cmd+V into a `Paste` event, but on Wayland
    /// espanso pastes clipboard-based expansions (non-ASCII text, long
    /// replacements) with Shift+Insert, so without this their trigger is
    /// deleted and nothing appears.
    pub(super) fn paste_shift_insert(ctx: &egui::Context) {
        if !ctx.text_edit_focused() {
            return;
        }
        let is_shift_insert = |event: &egui::Event| {
            matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Insert,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.shift && !modifiers.command && !modifiers.alt
            )
        };
        if !ctx.input(|input| input.events.iter().any(&is_shift_insert)) {
            return;
        }
        // Tests inject fixtures and must never read the system clipboard.
        let text = if cfg!(test) {
            ctx.data_mut(|data| data.remove_temp::<String>(egui::Id::new("fixture-clipboard-text")))
        } else {
            clipboard_text()
        };
        let text = text.filter(|text| !text.is_empty());
        // Replacing the key event where it is keeps the paste's place in the
        // frame's event order, ahead of anything typed after it.
        ctx.input_mut(|input| {
            input.events.retain_mut(|event| {
                if !is_shift_insert(event) {
                    return true;
                }
                match &text {
                    Some(text) => {
                        *event = egui::Event::Paste(text.clone());
                        true
                    }
                    None => false,
                }
            });
        });
    }

    /// Handles dropped files and pasted images for the open chat.
    pub(super) fn take_drops_and_pastes(&mut self, ctx: &egui::Context) {
        let (dropped, hovering) = ctx.input(|input| {
            let dropped: Vec<PathBuf> = input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect();
            let hovering = !input.raw.hovered_files.is_empty();
            (dropped, hovering)
        });
        self.dropping = hovering && self.open_chat.is_some();
        let frame = ctx.cumulative_frame_nr();
        let drop_id = egui::Id::new("dropped-files-input-frame");
        let already_staged = ctx.data(|data| data.get_temp::<u64>(drop_id) == Some(frame));
        if !dropped.is_empty() && !already_staged {
            ctx.data_mut(|data| data.insert_temp(drop_id, frame));
            self.stage_clipboard(ctx, ClipboardPaste::Files(dropped));
        }
        // A text paste reads the clipboard too, and finding no file or
        // picture there is then nothing to report.
        let text = ctx.input(|input| {
            input
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::Paste(_)))
        });
        // Tests inject fixtures and must never read the system clipboard.
        let clipboard = self.clipboard_reader.clone();
        self.take_clipboard_paste(ctx, || {
            let contents = if cfg!(test) {
                clipboard_contents(
                    || {
                        ctx.data_mut(|data| {
                            data.remove_temp::<Vec<PathBuf>>(egui::Id::new(
                                "fixture-clipboard-files",
                            ))
                        })
                        .ok_or_else(|| "no fixture files".to_owned())
                    },
                    || {
                        ctx.data_mut(|data| {
                            data.remove_temp::<(usize, usize, Vec<u8>)>(egui::Id::new(
                                "fixture-clipboard-image",
                            ))
                        })
                        .ok_or_else(|| "no fixture picture".to_owned())
                    },
                )
            } else {
                clipboard_contents(|| clipboard.files(), || clipboard.image())
            };
            contents
                .inspect_err(|why| {
                    if !text {
                        // Only the reason: never the paths or the pixels.
                        log::info!("Ctrl+V found nothing to attach: {why}");
                    }
                })
                .ok()
        });
    }

    /// Stages only detected attachments before drawing; queued view actions
    /// remain deferred until the frame ends.
    pub(super) fn stage_clipboard(&mut self, ctx: &egui::Context, contents: ClipboardPaste) {
        match contents {
            ClipboardPaste::Files(paths) => self.stage_files(paths),
            ClipboardPaste::Image {
                width,
                height,
                rgba,
            } => {
                if self.open_chat.is_some() {
                    self.stage(Pending::Picture {
                        width,
                        height,
                        rgba: std::sync::Arc::new(rgba),
                        texture: None,
                    });
                }
            }
        }
        if !self.pending.is_empty() {
            self.focus_composer = true;
            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("composer-text")));
        }
    }

    /// Stages pasted files or a pasted picture for the open chat.
    pub(super) fn take_clipboard_paste(
        &mut self,
        ctx: &egui::Context,
        read_clipboard: impl FnOnce() -> Option<ClipboardPaste>,
    ) {
        let frame = ctx.cumulative_frame_nr();
        let frame_id = egui::Id::new("clipboard-input-frame");
        if let Some((last, staged)) = ctx.data(|data| data.get_temp::<(u64, bool)>(frame_id))
            && last == frame
        {
            if staged {
                ctx.input_mut(|input| {
                    input
                        .events
                        .retain(|event| !matches!(event, egui::Event::Paste(_)))
                });
            }
            return;
        }
        ctx.data_mut(|data| data.insert_temp(frame_id, (frame, false)));
        let requested = ctx.input(|input| self.paste_keys.read(input));
        // A message or button may retain keyboard focus after clicking it.
        // Other text fields still own their clipboard input.
        let editing_text = ctx.text_edit_focused();
        let composing = ctx.memory(|memory| {
            memory.has_focus(egui::Id::new("composer-text"))
                || (!editing_text
                    && !memory.has_focus(egui::Id::new("search"))
                    && !memory.has_focus(egui::Id::new("chat-search")))
        });
        if requested
            && composing
            && self.chat_view()
            && self.dialog.is_none()
            && self.image_preview.is_none()
            && self.picker.is_none()
            && self.reaction_target.is_none()
            && self.recording.is_none()
            && !egui::Popup::is_any_open(ctx)
            && !self.show_update
            && self
                .open_chat
                .as_deref()
                .and_then(|id| self.chat(id))
                .is_some_and(Chat::can_send)
            && let Some(contents) = read_clipboard()
        {
            ctx.data_mut(|data| data.insert_temp(frame_id, (frame, true)));
            // A browser can offer both pixels and its source URL, and a file
            // manager both paths and their text. Consume the text before the
            // composer sees it, keeping any existing caption.
            ctx.input_mut(|input| {
                input
                    .events
                    .retain(|event| !matches!(event, egui::Event::Paste(_)))
            });
            self.stage_clipboard(ctx, contents);
        }
    }

    /// Points scrolled per discrete mouse-wheel notch. Moderate native desktop
    /// distance (~3–4 chat lines), replacing egui's 40 pt default without
    /// fastframe-scroll's large 120 pt jumps.
    pub(super) const WHEEL_SCROLL_STEP: f32 = 80.0;

    /// Applies wheel/trackpad scrolling directly without egui's exponential
    /// `unprocessed_wheel_delta` smoothing tail, so scrolling stops the moment
    /// the wheel or fingers stop instead of coasting extra distance.
    pub(super) fn apply_scroll(&mut self, ctx: &egui::Context) {
        let default = egui::InputOptions::default().line_scroll_speed;
        if ctx.options(|options| options.input_options.line_scroll_speed) == default {
            ctx.options_mut(|options| options.input_options.line_scroll_speed = Self::WHEEL_SCROLL_STEP);
        }
        self.scrolling.apply(ctx);
        Self::apply_direct_wheel_scroll(ctx, &self.scrolling);
    }

    pub(super) fn apply_direct_wheel_scroll(ctx: &egui::Context, scrolling: &fastframe_scroll::Scrolling) {
        // Keep Linux touchpad glide when fastframe-scroll is actively gliding.
        if scrolling.gliding() {
            return;
        }
        let options = ctx.options(|options| options.input_options);
        let viewport_height = ctx.input(|input| input.viewport_rect().height());
        let first_pass = ctx.current_pass_index() == 0;
        let mut direct = egui::Vec2::ZERO;
        let mut saw_zoom = false;
        if first_pass {
            ctx.input(|input| {
                for event in &input.events {
                    if let egui::Event::MouseWheel {
                        unit,
                        delta,
                        phase,
                        modifiers,
                    } = event
                    {
                        if matches!(phase, egui::TouchPhase::End | egui::TouchPhase::Cancel) {
                            continue;
                        }
                        if modifiers.matches_any(options.zoom_modifier) {
                            saw_zoom = true;
                            continue;
                        }
                        let mut step = match unit {
                            egui::MouseWheelUnit::Point => *delta,
                            egui::MouseWheelUnit::Line => options.line_scroll_speed * *delta,
                            egui::MouseWheelUnit::Page => viewport_height * *delta,
                        };
                        let horizontal = modifiers.matches_any(options.horizontal_scroll_modifier);
                        let vertical = modifiers.matches_any(options.vertical_scroll_modifier);
                        if horizontal && !vertical {
                            step = egui::vec2(step.x + step.y, 0.0);
                        } else if !horizontal && vertical {
                            step = egui::vec2(0.0, step.x + step.y);
                        }
                        direct += step;
                    }
                }
            });
        }
        if saw_zoom {
            return;
        }
        ctx.input_mut(|input| {
            let prev = input.smooth_scroll_delta;
            let mut out = direct;
            if cfg!(target_os = "linux") && scrolling.from_trackpad() {
                out *= fastframe_scroll::TOUCHPAD_SCALE;
            }
            if out.x != 0.0 && out.y != 0.0 {
                if prev.x == 0.0 && prev.y != 0.0 {
                    out.x = 0.0;
                } else if prev.y == 0.0 && prev.x != 0.0 {
                    out.y = 0.0;
                }
            }
            input.smooth_scroll_delta = out;
        });
    }

    /// Keeps this frame's scrolling with the pane its gesture began over,
    /// after fastframe-scroll's axis lock and glide have had their say.
    pub(super) fn route_scroll(&mut self, ctx: &egui::Context) {
        let (moved, lifted) = ctx.input(|input| {
            input
                .events
                .iter()
                .fold((false, false), |(moved, lifted), event| match event {
                    egui::Event::MouseWheel { delta, phase, .. } => (
                        moved || *delta != egui::Vec2::ZERO,
                        lifted || matches!(phase, egui::TouchPhase::End | egui::TouchPhase::Cancel),
                    ),
                    _ => (moved, lifted),
                })
        });
        let gliding = self.scrolling.gliding();
        self.scroll_route.route(ctx, moved, lifted, gliding);
    }

    pub fn init_music(&mut self, ctx: &egui::Context, gl: Option<&eframe::glow::Context>) {
        if let Some(music) = &mut self.music {
            music.rebind_context(ctx, gl);
            return;
        }
        let dir = self.dirs.state.join("music");
        match whatsappbro_music::MusicHost::new(ctx, gl, dir) {
            Ok(host) => self.music = Some(host),
            Err(error) => log::warn!("could not start embedded Music player: {error:#}"),
        }
    }

    pub fn destroy_music_gl(&mut self, gl: Option<&eframe::glow::Context>) {
        if let Some(music) = &mut self.music {
            music.destroy_gl(gl);
        }
    }

    pub fn has_music_track(&self) -> bool {
        self.music.as_ref().is_some_and(|m| m.has_track())
    }

    pub fn show_music_page(&mut self, ui: &mut egui::Ui) {
        let dark = self.palette.dark;
        if let Some(music) = &mut self.music {
            music.sync_host_theme(dark);
            music.show_page(ui);
        } else {
            ui.centered_and_justified(|ui| {
                ui.label("Music player unavailable in headless mode.");
            });
        }
    }

    pub fn show_music_mini_bar(&mut self, ui: &mut egui::Ui) -> bool {
        let p = self.palette;
        self.music
            .as_mut()
            .is_some_and(|m| m.show_mini_bar(ui, p.text, p.secondary, p.dim, p.accent, p.dark))
    }

    pub fn music_modal_open(&self) -> bool {
        self.music.as_ref().is_some_and(|m| m.is_modal_open())
    }

    pub fn show_music_modal(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        let dark = self.palette.dark;
        if let Some(music) = &mut self.music {
            music.sync_host_theme(dark);
            music.show_modal(ctx, rect);
        }
    }

    pub fn save_state(&mut self) {
        if let Some(music) = &mut self.music {
            music.save();
        }
        if self.settings_dirty {
            self.save_settings();
        }
        for account in &mut self.accounts {
            if account.settings_dirty {
                account.save_settings(&self.files);
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.call_tones.set(None);
        self.save_state();
        self.flush_open_draft();
        self.recording = None;
        // A background resume would die with the process.
        if self.media_hold.take().is_some() {
            crate::media_pause::settle(Duration::from_secs(2));
        }
        // Every account stops at once, and none holds quitting up for good.
        for account in &mut self.accounts {
            account.backend.request_shutdown();
        }
        let deadline = Instant::now() + QUIT_WAIT;
        for account in &mut self.accounts {
            account.backend.wait_for_shutdown(deadline);
        }
        self.files.flush(fastframe_file::FLUSH_TIMEOUT);
    }

    /// Stores the open chat's unsent text, which otherwise only moves into
    /// the archive when another chat opens.
    pub(super) fn flush_open_draft(&self) {
        if let Some(chat) = self.open_chat.as_deref()
            && self.editing.is_none()
            && !self.is_untouched_prefill(chat, &self.composer)
        {
            self.store_draft(chat, &self.composer);
        }
    }

    /// Returns attachment state for a loaded message.
    pub fn media_of(&self, chat: &str, id: &str) -> Option<&Media> {
        self.conversations.get(chat)?.message(id)?.content.media()
    }

    pub(super) fn handle_clipboard_image(
        &mut self,
        result: Result<crate::model::DecodedImage, String>,
        writer: impl FnOnce(&crate::model::DecodedImage) -> Result<(), String>,
    ) {
        match result {
            Ok(image) => match writer(&image) {
                Ok(()) => self.toast(crate::i18n::gettext(self.locale, "Copied image")),
                Err(error) => {
                    log::warn!("failed to write image to clipboard: {error}");
                    self.toast_error(crate::i18n::gettext(self.locale, "Failed to copy image"));
                }
            },
            Err(error) => {
                log::warn!("failed to decode image for clipboard: {error}");
                self.toast_error(crate::i18n::gettext(self.locale, "Failed to copy image"));
            }
        }
    }
}
