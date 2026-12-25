//! A repeatable tour driven through the real pointer and keyboard handlers.

mod calls;
mod capture;
mod feeds;
pub(super) mod media;
mod session;
mod whats_new;
mod whats_new_21;

pub use capture::Capture;
pub use session::respond;

use crate::{
    app::App,
    model::{Content, Page, StickerShelf},
    settings::ThemeChoice,
    ui::focus::Stop,
};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use serde::Serialize;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const PHOTO_CAPTION: &str = "Launch day ⚡";
/// Length of the input-driven launch tour, excluding its optional start delay.
pub const DURATION: Duration = Duration::from_secs(41);

/// Which scripted tour to play.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Script {
    /// The 41-second launch tour: search, replies, GIFs, stickers, themes.
    #[default]
    Launch,
    /// What WhatsappBro 0.16 added, about 90 seconds.
    WhatsNew,
    /// A one-to-one video call, a voice call answered, and a group's video
    /// call, about 40 seconds.
    Calls,
    /// What WhatsappBro 0.21 added, about 45 seconds.
    WhatsNew21,
}

impl Script {
    /// Names accepted by `--demo-tour-script`.
    pub const NAMES: [&str; 4] = ["launch", "whats-new", "calls", "whats-new-21"];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "launch" => Some(Self::Launch),
            "whats-new" => Some(Self::WhatsNew),
            "calls" => Some(Self::Calls),
            "whats-new-21" => Some(Self::WhatsNew21),
            _ => None,
        }
    }

    /// Length of the tour, excluding its optional start delay.
    pub fn duration(self) -> Duration {
        match self {
            Self::Launch => DURATION,
            Self::WhatsNew => whats_new::DURATION,
            Self::Calls => calls::DURATION,
            Self::WhatsNew21 => whats_new_21::DURATION,
        }
    }

    /// Sets up the opening shot. Call only on an app populated with demo data.
    pub fn prepare(self, app: &mut App) {
        match self {
            Self::Launch => prepare(app),
            Self::WhatsNew => whats_new::prepare(app),
            Self::Calls => calls::prepare(app),
            Self::WhatsNew21 => whats_new_21::prepare(app),
        }
    }

    fn cues(self) -> Vec<Cue> {
        match self {
            Self::Launch => script(),
            Self::WhatsNew => whats_new::script(),
            Self::Calls => calls::script(),
            Self::WhatsNew21 => whats_new_21::script(),
        }
    }

    /// Wheel scrolls over the transcript: from, until, and points a second.
    fn scrolls(self) -> &'static [(f32, f32, f32)] {
        match self {
            Self::Launch => &[(3.6, 4.6, 340.0)],
            Self::WhatsNew | Self::Calls | Self::WhatsNew21 => &[],
        }
    }
}

/// Sets up the launch tour's opening shot. Call only on an app populated
/// with demo data.
pub fn prepare(app: &mut App) {
    common_setup(app);
    super::apply_flags(app, Some("voice"));
    show_photos(app, super::stock::LAUNCH, PHOTO_CAPTION);
    if let Some(quote) = app
        .conversations
        .get_mut(super::SAMPLES[0].id)
        .and_then(|chat| chat.message_mut("ada-reply"))
        .and_then(|row| row.quoted.as_mut())
    {
        quote.summary = "Voice message (0:06)".into();
    }
    // Keep the launch footage focused on this app.
    if let Some(row) = app
        .conversations
        .get_mut(super::SAMPLES[0].id)
        .and_then(|chat| chat.message_mut("ada-link"))
    {
        row.content = Content::text("The desktop app is ready! https://github.com/arias028/whatsappbro");
        row.thumbnail = None;
        let summary = row.summary();
        if let Some(last) = app.chats.first_mut().and_then(|chat| chat.last.as_mut()) {
            last.summary = summary;
        }
    }
}

/// The state every tour opens from: offline, dark, the first chat open, and
/// local stickers and GIFs in place of downloads.
fn common_setup(app: &mut App) {
    assert!(app.backend.is_offline(), "a tour requires an offline app");
    // `WHATSAPPBRO_DEMO_FONT=inter` draws the tour in the bundled Inter, the same
    // on every machine, instead of the platform's font.
    if std::env::var("WHATSAPPBRO_DEMO_FONT").is_ok_and(|font| font.eq_ignore_ascii_case("inter")) {
        app.settings.font = crate::settings::FontChoice::Inter;
    }
    app.settings.theme = ThemeChoice::Dark;
    app.settings.keep_running_in_background = false;
    app.page = Page::Chats;
    app.dialog = None;
    app.picker = None;
    app.search.clear();
    app.search_hits.clear();
    app.composer.clear();
    app.drafts.clear();
    app.reply_to = None;
    app.typing.clear();
    app.actions.clear();
    app.open_chat = Some(super::SAMPLES[0].id.to_owned());
    app.scroll_to_bottom = true;
    app.scroll_anchor = None;
    app.focus_composer = false;
    app.sidebar_visible = true;
    app.show_archived = false;
    app.backend.record_demo_commands();
    media::populate(app).expect("bundled demo media");
    let saved_sticker = app.stickers_saved.first().cloned();
    if let Some(row) = app
        .conversations
        .get_mut(super::SAMPLES[0].id)
        .and_then(|chat| chat.message_mut("ada-sticker"))
        && let Content::Sticker {
            media, animated, ..
        } = &mut row.content
    {
        media.path = saved_sticker;
        *animated = false;
    }
}

/// Shows fully loaded photos, `photo` with `caption` as Ada's, instead of
/// the deliberately blurry download previews used by the screenshot fixtures.
fn show_photos(app: &mut App, photo: super::stock::Photo, caption: &str) {
    let dir = app.dirs.media_cache_dir();
    for (chat, id, photo, caption) in [
        (super::SAMPLES[0].id, "ada-photo", photo, caption),
        (
            super::SAMPLES[1].id,
            "group-photo",
            super::stock::VENUE,
            "Tonight's meetup, doors at 18:30",
        ),
    ] {
        if let Some(row) = app
            .conversations
            .get_mut(chat)
            .and_then(|chat| chat.message_mut(id))
            && let Content::Image {
                media,
                caption: text,
                ..
            } = &mut row.content
        {
            media.path = Some(super::stock::save_photo(&dir, photo));
            media.width = Some(photo.width);
            media.height = Some(photo.height);
            row.thumbnail = Some(super::stock::thumbnail(photo));
            *text = Some(caption.to_owned());
        }
    }
}

#[derive(Clone, Copy)]
enum Target {
    Label(&'static str),
    Widget(&'static str),
    Bubble(&'static str),
    /// Inside a bubble's lower corner, in its margin, clear of the text and
    /// media that take clicks for themselves.
    BubbleCorner(&'static str),
    Picker,
    Gif,
    Sticker,
    /// An icon control without text, by its place in the Tab order.
    Stop(Stop),
    /// The chat search calendar's day of the newest result.
    NewestHitDay,
    /// The oldest result in the chat search pane.
    OldestHit,
    /// A sticker shelf tab: 0 recent, 1 favorites, then the packs.
    Shelf(usize),
    /// An icon button without text, by its tooltip.
    Button(&'static str),
    /// The reactions under a message in the open chat.
    Reactions(&'static str),
}

enum Gesture {
    Key(Key, Modifiers, &'static str),
    /// A key without a caption, for editing text.
    Press(Key, Modifiers),
    Text(char),
    Move(Target),
    Click(PointerButton),
    /// A click with modifiers held, captioned.
    ClickWith(PointerButton, Modifiers, &'static str),
    /// Turns the wheel where the pointer is, by points; negative scrolls down.
    Wheel(f32),
    /// What the other side of a call or the network does, which no input
    /// here causes: the demo backend's part, delivered as the worker would.
    Remote(fn(&mut App)),
    /// Drops files from the tour's media folder where the pointer is,
    /// captioned.
    Drop(&'static [&'static str], &'static str),
}

struct Cue {
    at: f32,
    gesture: Gesture,
}

fn command() -> Modifiers {
    Modifiers {
        command: true,
        ctrl: !cfg!(target_os = "macos"),
        mac_cmd: cfg!(target_os = "macos"),
        ..Modifiers::NONE
    }
}

fn script() -> Vec<Cue> {
    use Gesture::*;
    use Target::*;
    let mut cues = Vec::new();
    let mut add = |at, gesture| cues.push(Cue { at, gesture });
    let left = PointerButton::Primary;
    add(0.0, Key(egui::Key::K, command(), "Ctrl + K · Search chats"));
    add(0.8, Move(Label("Rust Berlin")));
    add(1.15, Click(left));
    add(
        1.7,
        Key(
            egui::Key::Escape,
            Modifiers::NONE,
            "Esc · Return to the chat",
        ),
    );
    add(
        2.1,
        Key(
            egui::Key::ArrowUp,
            Modifiers::ALT,
            "Alt + ↑ · Previous chat",
        ),
    );
    add(
        2.6,
        Key(egui::Key::ArrowDown, Modifiers::ALT, "Alt + ↓ · Next chat"),
    );
    add(
        3.1,
        Key(
            egui::Key::ArrowUp,
            Modifiers::ALT,
            "Alt + ↑ · Previous chat",
        ),
    );
    add(
        4.8,
        Key(egui::Key::End, command(), "Ctrl + End · Latest messages"),
    );
    add(5.4, Move(Bubble("ada-voice")));
    add(5.8, Click(PointerButton::Secondary));
    add(6.25, Move(Label("Reply")));
    add(6.7, Click(left));
    add(
        8.1,
        Key(egui::Key::Enter, Modifiers::NONE, "Enter · Complete emoji"),
    );
    add(
        8.7,
        Key(egui::Key::Enter, Modifiers::NONE, "Enter · Send reply"),
    );
    add(9.4, Move(Picker));
    add(9.8, Click(left));
    add(10.5, Move(Label("GIF")));
    add(10.9, Click(left));
    add(11.5, Move(Widget("gif-search")));
    add(11.9, Click(left));
    add(
        12.6,
        Key(egui::Key::Enter, Modifiers::NONE, "Enter · Search GIFs"),
    );
    add(13.3, Move(Gif));
    add(
        13.8,
        Key(egui::Key::Escape, Modifiers::NONE, "Esc · Close GIF search"),
    );
    add(15.9, Move(Picker));
    add(16.3, Click(left));
    add(17.0, Move(Label("Stickers")));
    add(17.4, Click(left));
    add(18.0, Move(Sticker));
    add(18.5, Click(left));
    add(
        20.2,
        Key(egui::Key::ArrowDown, Modifiers::ALT, "Alt + ↓ · Next chat"),
    );
    add(
        21.6,
        Key(
            egui::Key::Enter,
            Modifiers::NONE,
            "Enter · Complete mention",
        ),
    );
    add(
        23.0,
        Key(egui::Key::Enter, Modifiers::NONE, "Enter · Send message"),
    );
    add(
        24.0,
        Key(egui::Key::B, command(), "Ctrl + B · Hide chat list"),
    );
    add(
        25.0,
        Key(egui::Key::B, command(), "Ctrl + B · Show chat list"),
    );
    add(26.0, Move(Label("Rust Berlin")));
    add(26.5, Click(left));
    add(
        28.0,
        Key(egui::Key::Escape, Modifiers::NONE, "Esc · Close group info"),
    );
    add(
        28.6,
        Key(egui::Key::Slash, command(), "Ctrl + / · Keyboard shortcuts"),
    );
    add(
        31.8,
        Key(egui::Key::Escape, Modifiers::NONE, "Esc · Close shortcuts"),
    );
    add(
        32.5,
        Key(egui::Key::Comma, command(), "Ctrl + , · Settings"),
    );
    add(33.0, Move(Label("Dark")));
    add(33.35, Click(left));
    add(33.5, Move(Label("Light")));
    add(33.85, Click(left));
    add(
        34.5,
        Key(egui::Key::Escape, Modifiers::NONE, "Esc · Back to chats"),
    );
    add(
        36.0,
        Key(
            egui::Key::ArrowUp,
            Modifiers::ALT,
            "Alt + ↑ · Previous chat",
        ),
    );
    add(
        37.5,
        Key(egui::Key::Comma, command(), "Ctrl + , · Settings"),
    );
    add(38.0, Move(Label("Light")));
    add(38.35, Click(left));
    add(38.5, Move(Label("Dark")));
    add(38.85, Click(left));
    add(
        39.2,
        Key(egui::Key::Escape, Modifiers::NONE, "Esc · Back to chats"),
    );
    for (start, text) in [
        (0.2, "Rust"),
        (7.1, "See you tonight! :smile"),
        (12.1, "party"),
        (20.8, "@mi"),
        (21.9, " see you in the front row!"),
    ] {
        for (index, character) in text.chars().enumerate() {
            cues.push(Cue {
                at: start + index as f32 * 0.025,
                gesture: Text(character),
            });
        }
    }
    cues.sort_by(|a, b| a.at.total_cmp(&b.at));
    cues
}

#[derive(Serialize)]
struct Trace {
    at: f32,
    #[serde(flatten)]
    event: TraceEvent,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TraceEvent {
    Pointer {
        x: f32,
        y: f32,
    },
    Click {
        x: f32,
        y: f32,
        button: &'static str,
    },
    Keys {
        label: String,
    },
}

/// Supplies ordinary egui input. The optional trace is rendered onto video later.
pub struct Tour {
    script: Script,
    delay: Option<Duration>,
    start: Option<Instant>,
    cues: Vec<Cue>,
    next: usize,
    previous: f32,
    pointer: Pos2,
    motion: Option<(f32, Pos2, Pos2)>,
    labels: HashMap<String, Pos2>,
    trace: Vec<Trace>,
    trace_path: Option<PathBuf>,
    saved: bool,
    failed: bool,
    capture: Option<capture::Frames>,
    /// The capture's tour time for the frame in progress.
    capture_at: Option<f32>,
    /// Modifier keys held for a click, with its button until released.
    holding: Option<(Option<PointerButton>, Modifiers)>,
    /// What a video call's tiles show.
    feeds: feeds::Feeds,
}

impl Tour {
    /// The launch tour.
    pub fn new(delay: Option<Duration>, trace_path: Option<PathBuf>) -> Self {
        Self::scripted(Script::Launch, delay, trace_path, None)
    }

    /// `script`, started by Space or after `delay`, or with `capture`, played
    /// on a virtual clock and saved frame by frame.
    pub fn scripted(
        script: Script,
        delay: Option<Duration>,
        trace_path: Option<PathBuf>,
        capture: Option<Capture>,
    ) -> Self {
        let capture = capture.and_then(|capture| match capture::Frames::new(capture) {
            Ok(frames) => Some(frames),
            Err(error) => {
                log::error!("could not start the frame capture: {error:#}");
                None
            }
        });
        Self {
            script,
            delay,
            start: None,
            cues: script.cues(),
            next: 0,
            previous: 0.0,
            pointer: pos2(680.0, 440.0),
            motion: None,
            labels: HashMap::new(),
            trace: Vec::new(),
            trace_path,
            saved: false,
            failed: false,
            capture,
            capture_at: None,
            holding: None,
            feeds: feeds::Feeds::from_env(),
        }
    }

    pub fn input(&mut self, app: &mut App, ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(frames) = self.capture.as_mut() {
            self.capture_at = frames.begin(input);
            if let Some(at) = self.capture_at {
                self.input_at(app, ctx, input, at);
            }
            return;
        }
        let replay = input.events.iter().any(|event| {
            matches!(event,
            Event::Key { key: Key::Space, pressed: true, repeat: false, modifiers, .. }
                if modifiers.is_none())
        });
        if replay {
            input.events.retain(|event| {
                !matches!(
                    event,
                    Event::Key {
                        key: Key::Space,
                        ..
                    } | Event::Text(_)
                )
            });
            super::populate(app);
            self.script.prepare(app);
            self.start = Some(Instant::now());
            self.delay = None;
            self.next = 0;
            self.previous = 0.0;
            self.motion = None;
            self.trace.clear();
            self.saved = false;
            self.failed = false;
        }
        if let Some(start) = self.start
            && Instant::now() >= start
        {
            self.input_at(app, ctx, input, start.elapsed().as_secs_f32());
        }
    }

    fn target(&self, target: Target, app: &App, ctx: &egui::Context) -> Option<Pos2> {
        match target {
            Target::Label(label) => self.labels.get(label).copied(),
            Target::Widget(id) => ctx
                .read_response(egui::Id::new(id))
                .map(|r| r.rect.center()),
            Target::Bubble(message) => Self::bubble(app, ctx, message).map(|rect| rect.center()),
            Target::BubbleCorner(message) => {
                let rect = Self::bubble(app, ctx, message)?;
                Some(rect.right_bottom() - vec2(5.0, 2.0))
            }
            Target::Picker => app.picker_anchor.map(|rect| rect.center()),
            Target::Gif => ctx
                .read_response(egui::Id::new("gif-search"))
                .map(|r| r.rect.left_bottom() + vec2(60.0, 55.0)),
            Target::Sticker => ctx
                .data(|d| d.get_temp::<Rect>(crate::ui::picker::first_tile_id()))
                .map(|rect| rect.center()),
            Target::Stop(stop) => ctx
                .read_response(crate::ui::focus::control(ctx, stop)?)
                .map(|r| r.rect.center()),
            Target::NewestHitDay => {
                let day = crate::util::day_key(app.chat_search_hits.first()?.timestamp)?;
                let id = egui::Id::new(("chat-search-day", day.year(), day.month(), day.day()));
                ctx.read_response(id).map(|r| r.rect.center())
            }
            // The pane's row for the oldest result, by where it was drawn
            // rather than by its text, which another font may lay out apart.
            Target::OldestHit => {
                let key = crate::ui::pane::hit_row_id(&app.chat_search_hits.last()?.id);
                let row = ctx.data(|data| data.get_temp::<egui::Id>(key))?;
                ctx.read_response(row).map(|r| r.rect.center())
            }
            Target::Shelf(index) => {
                let shelf = match index {
                    0 => StickerShelf::Recent,
                    1 => StickerShelf::Favorites,
                    pack => StickerShelf::Pack(app.sticker_packs.get(pack - 2)?.dir.clone()),
                };
                ctx.data(|d| d.get_temp::<Rect>(crate::ui::picker::shelf_tab_id(&shelf)))
                    .map(|rect| rect.center())
            }
            Target::Button(tooltip) => ctx
                .read_response(crate::ui::focus::named_button(ctx, tooltip)?)
                .map(|r| r.rect.center()),
            Target::Reactions(message) => {
                let id = crate::ui::conversation::bubble_id(app.open_chat.as_deref()?, message)
                    .with("reactions");
                ctx.read_response(id).map(|r| r.rect.center())
            }
        }
    }

    /// The part of a bubble in the open chat that the transcript shows.
    fn bubble(app: &App, ctx: &egui::Context, message: &str) -> Option<Rect> {
        let id =
            crate::ui::conversation::bubble_id(app.open_chat.as_deref()?, message).with("rect");
        let rect = ctx.data(|d| d.get_temp::<Rect>(id))?;
        let view = (*app.selection_view.lock().unwrap_or_else(|p| p.into_inner()))?;
        let rect = rect.intersect(view);
        rect.is_positive().then_some(rect)
    }

    fn input_at(
        &mut self,
        app: &mut App,
        ctx: &egui::Context,
        input: &mut egui::RawInput,
        at: f32,
    ) {
        if self.failed {
            return;
        }
        // The button comes up a frame after it went down, and the keys a
        // frame after that, so the click reads them where it lands.
        match self.holding.take() {
            Some((Some(button), modifiers)) => {
                input.events.push(Event::PointerButton {
                    pos: self.pointer,
                    button,
                    pressed: false,
                    modifiers,
                });
                self.holding = Some((None, modifiers));
            }
            Some((None, _)) => input.events.push(Event::ModifiersChanged(Modifiers::NONE)),
            None => {}
        }
        while self.next < self.cues.len() && at >= self.cues[self.next].at {
            match self.cues[self.next].gesture {
                Gesture::Move(target) => {
                    let Some(end) = self.target(target, app, ctx) else {
                        self.failed = true;
                        log::error!("tour stopped: missing UI target at step {}", self.next);
                        return;
                    };
                    self.motion = Some((at, self.pointer, end));
                }
                Gesture::Click(button) => self.click(input, at, button),
                Gesture::ClickWith(button, modifiers, label) => {
                    // The click reads the held keys from the input state,
                    // which keeps them until the next change. Pressed and
                    // released in one frame, it would not count as a click
                    // on a message.
                    input.events.push(Event::ModifiersChanged(modifiers));
                    input.events.push(Event::PointerButton {
                        pos: self.pointer,
                        button,
                        pressed: true,
                        modifiers,
                    });
                    self.holding = Some((Some(button), modifiers));
                    self.trace_click(at, button);
                    self.caption(at, label);
                }
                Gesture::Press(key, modifiers) => press(input, key, modifiers),
                Gesture::Key(key, modifiers, label) => {
                    press(input, key, modifiers);
                    self.caption(at, label);
                }
                Gesture::Text(character) => input.events.push(Event::Text(character.to_string())),
                Gesture::Wheel(points) => input.events.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, points),
                    modifiers: Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                }),
                Gesture::Remote(act) => act(app),
                Gesture::Drop(names, label) => {
                    let dir = media::dir(app);
                    input.dropped_files.extend(names.iter().map(|name| {
                        Arc::new(Dropped(dir.join(name)))
                            as Arc<dyn egui::DroppedFile + Send + Sync>
                    }));
                    self.caption(at, label);
                }
            }
            self.next += 1;
        }
        self.feeds.show(app, at);
        if let Some((began, from, to)) = self.motion {
            let t = ((at - began) / 0.28).clamp(0.0, 1.0);
            self.pointer = from.lerp(to, t * t * (3.0 - 2.0 * t));
            if t == 1.0 {
                self.motion = None;
            }
        }
        for &(from, until, speed) in self.script.scrolls() {
            let scroll = (at.min(until) - self.previous.max(from)).max(0.0) * speed;
            if scroll > 0.0
                && let Some(view) = *app.selection_view.lock().unwrap_or_else(|p| p.into_inner())
            {
                self.pointer = view.center();
                input.events.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, scroll),
                    modifiers: Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                });
            }
        }
        input.events.insert(0, Event::PointerMoved(self.pointer));
        if self.trace.last().is_none_or(|event| {
            !matches!(event.event,
            TraceEvent::Pointer { x, y } if x == self.pointer.x && y == self.pointer.y)
        }) {
            self.trace.push(Trace {
                at,
                event: TraceEvent::Pointer {
                    x: self.pointer.x,
                    y: self.pointer.y,
                },
            });
        }
        self.previous = at;
    }

    fn click(&mut self, input: &mut egui::RawInput, at: f32, button: PointerButton) {
        for pressed in [true, false] {
            input.events.push(Event::PointerButton {
                pos: self.pointer,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        self.trace_click(at, button);
    }

    fn trace_click(&mut self, at: f32, button: PointerButton) {
        self.trace.push(Trace {
            at,
            event: TraceEvent::Click {
                x: self.pointer.x,
                y: self.pointer.y,
                button: if button == PointerButton::Secondary {
                    "right"
                } else {
                    "left"
                },
            },
        });
    }

    fn caption(&mut self, at: f32, label: &str) {
        self.trace.push(Trace {
            at,
            event: TraceEvent::Keys {
                label: crate::ui::keys::label(label),
            },
        });
    }

    pub fn drive(&mut self, _app: &mut App, ctx: &egui::Context) {
        if let Some(frames) = self.capture.as_mut() {
            let duration = self.script.duration().as_secs_f32();
            if frames.end(ctx, self.capture_at, duration, self.failed) {
                self.save_trace(ctx);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        let now = Instant::now();
        if let Some(delay) = self.delay.take() {
            self.start = Some(now + delay);
        }
        let Some(start) = self.start else {
            return;
        };
        if now < start {
            ctx.request_repaint_after(start - now);
        } else if start.elapsed() < self.script.duration() && !self.failed {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            self.save_trace(ctx);
        }
    }

    fn save_trace(&mut self, ctx: &egui::Context) {
        if std::mem::replace(&mut self.saved, true) {
            return;
        }
        if let Some(path) = &self.trace_path {
            let data = serde_json::json!({ "width": ctx.content_rect().width(),
                "height": ctx.content_rect().height(),
                "duration": self.script.duration().as_secs(),
                "complete": !self.failed, "events": self.trace });
            if let Err(error) = std::fs::write(path, data.to_string()) {
                log::error!("could not write tour input trace: {error}");
            }
        }
    }

    /// Finds click targets in the actual painted UI; no view-specific hooks or
    /// hard-coded menu coordinates are needed. Called after frame_ui.
    pub fn observe(&mut self, app: &mut App, ctx: &egui::Context) {
        session::respond(app);
        self.labels.clear();
        let layers: Vec<_> = ctx.memory(|memory| memory.layer_ids().collect());
        for layer in layers {
            let transform = ctx.layer_transform_to_global(layer).unwrap_or_default();
            ctx.graphics(|graphics| {
                if let Some(list) = graphics.get(layer) {
                    for clipped in list.all_entries() {
                        if let egui::Shape::Text(text) = &clipped.shape {
                            let rect = Rect::from_min_size(text.pos, text.galley.size());
                            if rect.intersects(clipped.clip_rect) {
                                let spot = transform * rect.center();
                                self.labels.insert(text.galley.text().to_owned(), spot);
                            }
                        }
                    }
                }
            });
        }
    }
}

/// A file the tour drops on the window, from its own media folder.
#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|error| error.to_string())
    }
}

/// Presses and releases `key`.
fn press(input: &mut egui::RawInput, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        input.events.push(Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        });
    }
}

#[cfg(test)]
mod tests;
