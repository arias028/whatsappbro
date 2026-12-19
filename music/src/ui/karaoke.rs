//! Synced lyrics, ported from Better Lyrics' renderer (`@braccato/core` 1.16: engine.js,
//! inject.js, instrumental.js, lyrics.css, variables.css) to egui.
//!
//! What is the same as the extension, by construction:
//! - Timing: the clock is shown 150 ms ahead for word-synced lyrics and 115 ms for
//!   line-synced ones, and the view scrolls 0.5 s ahead of that.
//! - Words: every provider part is split on whitespace with its time pro-rated by
//!   characters; words between spaces form groups that never wrap unless longer than 20
//!   characters.
//! - Karaoke: each word has a lit copy over the dim one, revealed by a linear gradient
//!   (soft edge one tenth of the word wide) that runs from -0.2..-0.1 to 1.4..1.5 over 1.6×
//!   the word's duration, 10 % ahead of it. With letters split (the default "letter
//!   wave"), the gradient advances letter by letter in index space, each letter floats up
//!   as it is lit, and the word group gives a small sideways pop.
//! - Glow: `drop-shadow(0 0 0.8rem glow-color)` on the lit copy, decaying to nothing over
//!   max(1.2×, 1.2 s) with `ease`: a Gaussian blur of the lit glyph pixels only (never a box).
//! - Lines: scale 0.95 → 1 over 166 ms when they start, back when they end; lit words
//!   fade back to dim over 0.5 s once the next line starts.
//! - Scrolling: the view jumps to the new position and every line eases from where it was,
//!   lines further down taking a little longer (cubic-bezier(0.86, 0, 0.2, 1), 750 ms +).


mod render;
use render::*;
pub use render::{GlowJob, dev_off};












































































use std::collections::HashMap;
use std::sync::Arc;

use egui::epaint::Vertex;
use egui::epaint::text::FontsView;
use egui::layers::ShapeIdx;
use egui::{Color32, ColorImage, FontId, Galley, Mesh, Pos2, Rect, Shape, TextureHandle, TextureId, TextureOptions, Vec2, pos2, vec2};

use super::{glyphs, nowplaying, ratings, shell};
use crate::lyrics::{Line, Lyrics, Part, Sync, UnisonCredit};
use crate::preset::{BlurScope, Fill, LyricStyle, ThemeCss, Weight};
use crate::theme;

// ------------------------------------------------------------------ easing

/// A CSS `cubic-bezier()` timing function.
#[derive(Clone, Copy, Debug)]
pub struct Bezier(pub f32, pub f32, pub f32, pub f32);
impl Bezier {
    pub fn at(self, x: f32) -> f32 {
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        let Bezier(x1, y1, x2, y2) = self;
        let curve = |t: f32, a: f32, b: f32| {
            let u = 1.0 - t;
            3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
        };
        let slope = |t: f32, a: f32, b: f32| {
            let u = 1.0 - t;
            3.0 * u * u * a + 6.0 * u * t * (b - a) + 3.0 * t * t * (1.0 - b)
        };
        let mut t = x;
        for _ in 0..8 {
            let e = curve(t, x1, x2) - x;
            if e.abs() < 1e-6 {
                return curve(t, y1, y2);
            }
            let d = slope(t, x1, x2);
            if d.abs() < 1e-6 {
                break;
            }
            t = (t - e / d).clamp(0.0, 1.0);
        }
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        t = x;
        for _ in 0..40 {
            let v = curve(t, x1, x2);
            if (v - x).abs() < 1e-6 {
                break;
            }
            if v < x {
                lo = t;
            } else {
                hi = t;
            }
            t = (lo + hi) * 0.5;
        }
        curve(t, y1, y2)
    }
}
pub const EASE: Bezier = Bezier(0.25, 0.1, 0.25, 1.0);
pub const EASE_IN: Bezier = Bezier(0.42, 0.0, 1.0, 1.0);
pub const EASE_OUT: Bezier = Bezier(0.0, 0.0, 0.58, 1.0);
pub const EASE_IN_OUT: Bezier = Bezier(0.42, 0.0, 0.58, 1.0);
/// `--blyrics-lyric-scroll-timing-function`.
pub const SCROLL_EASE: Bezier = Bezier(0.86, 0.0, 0.2, 1.0);
/// `blyrics-decoration-in`.
pub(super) const DECO_EASE: Bezier = Bezier(0.25, 1.0, 0.5, 1.0);
// ------------------------------------------------------------------ theme values
/// `--blyrics-richsync-timing-offset` / `--blyrics-timing-offset`.
pub const RICHSYNC_OFFSET: f64 = 0.150;
pub const LINE_OFFSET: f64 = 0.115;
/// `--blyrics-scroll-timing-offset`.
pub(super) const SCROLL_OFFSET: f64 = 0.5;
/// `blyrics-early-scroll-consider-s`.
pub(super) const EARLY_SCROLL: f64 = 0.54;
/// `blyrics-lyric-ending-threshold-s`.
pub(super) const ENDING_THRESHOLD: f64 = 0.5;
pub(super) const TIME_JUMP: f64 = 0.5;
/// `blyrics-swipe-lead-ratio`, `blyrics-swipe-duration-ratio` and the swipe ramp.
pub(super) const SWIPE_LEAD: f64 = 0.1;
pub(super) const SWIPE_DURATION: f64 = 1.6;
pub(super) const SWIPE_START: (f32, f32) = (-0.2, 1.4);
pub(super) const SWIPE_END: (f32, f32) = (-0.1, 1.5);
pub(super) const GLOW_RATIO: f64 = 1.2;
pub(super) const GLOW_MIN: f64 = 1.2;
pub(super) const FADE_IN: f64 = 0.33;
pub(super) const FADE_OUT: f64 = 0.5;
pub(super) const SCALE_DURATION: f64 = 0.166;
pub(super) const WOBBLE_DURATION: f64 = 1.0;
pub(super) const LETTER_WAVE_CREST: f32 = 0.4;
/// `blyrics-long-word-threshold` (ms → s), where a held word's glow is all the way in
/// (am-lyrics: `0.45 × clamp((duration − 1) / 0.5, 0, 1)` — it ramps from one second).
pub(super) const LONG_WORD: f64 = 1.5;
/// `blyrics-line-synced-animation-delay`.
pub(super) const LINE_SYNC_DELAY: f64 = 0.05;
/// Word groups longer than twice `blyrics-long-word-wrap-threshold` may break.
pub(super) const LONG_GROUP_CHARS: usize = 20;
pub(super) const USER_SCROLL_RESUME: f64 = 25.0;
pub(super) const DECO_ENTRY: f64 = 0.35;
/// Resolved look for one frame: the extension's defaults, adjusted by the preset.
#[derive(Clone)]
pub(super) struct Cfg {
    pub(super) font: String,
    pub(super) weight: Weight,
    pub(super) size: f32,
    pub(super) active: Color32,
    /// A fixed ink for a compact view, over the theme's sung (and unsung) colours.
    pub(super) ink: Option<Color32>,
    /// Alpha of dim text on the line being sung.
    pub(super) inactive_alpha: f32,
    pub(super) glow: Color32,
    pub(super) glow_rem: f32,
    pub(super) scale: f32,
    pub(super) active_scale: f32,
    pub(super) padding: f32,
    pub(super) target_ratio: f32,
    pub(super) centered: bool,
    pub(super) fill: Fill,
    /// Only the row being sung can light, filling word by word (the mini player).
    pub(super) active_row: bool,
    /// The mini player's look: neighbor lines are dimmed and softly blurred, still
    /// readable (`soften_neighbors`).
    pub(super) soft: bool,
    pub(super) wave_crest: f32,
    pub(super) wave_settle: f32,
    pub(super) emphasis: f32,
    pub(super) upcoming_alpha: f32,
    pub(super) falloff: f32,
    pub(super) min_alpha: f32,
    pub(super) past_alpha: Option<f32>,
    pub(super) blur: f32,
    pub(super) blur_scope: BlurScope,
    /// One CSS rem in points (YouTube Music's 10 px when the theme sizes in rem).
    pub(super) rem: f32,
    /// `.blyrics-background-lyric` font size (em).
    pub(super) bg_em: f32,
    /// `.blyrics-container` inline padding (start, end).
    pub(super) pad: (f32, f32),
    /// Word wobble on (themes can set its transforms to identity).
    pub(super) wobble: bool,
    pub(super) wave_duration: f64,
    /// `--blyrics-glow-color` alpha on the container and on held words.
    pub(super) glow_alpha: f32,
    pub(super) long_glow_alpha: f32,
    /// The listener's intensive glow, 0 when off (the looks' own glow as-is).
    pub(super) glow_boost: f32,
    pub(super) css: Option<ThemeCss>,
}
/// `GLOW_INVISIBLE_ALPHA`: a glow colour this faint renders nothing and is skipped.
pub(super) const GLOW_INVISIBLE: f32 = 0.5 / 255.0;
/// The mini player's neighbors: [opacity, blur px] by distance from the line being
/// sung — light enough that words are still there to read.
pub(super) const SOFT_NEIGHBOURS: [[f32; 2]; 4] = [[0.86, 1.1], [0.6, 2.0], [0.38, 3.0], [0.22, 4.0]];
impl Cfg {
    /// The most a line is scaled up: while sung, or under a theme's hover scale.
    fn max_scale(&self) -> f32 {
        self.active_scale.max(self.css.as_ref().and_then(|c| c.hover_scale).unwrap_or(1.0)).max(1.0)
    }
    /// The mini player's neighbors: readable, but softly out of focus. The active line
    /// is untouched, and the theme's own (often heavier) dimming is replaced here only.
    fn soften_neighbors(&mut self) {
        self.soft = true;
        // The mini player's one-line window keeps the line being sung in the middle.
        self.target_ratio = 0.5;
    }
    fn new(s: &LyricStyle, accent: Color32, width: f32, viewport: f32, centered: bool, own: Own, glow_boost: f32) -> Self {
        let css = s.css.clone();
        // Font size and rem: a theme's own `--blyrics-font-size` steps in YouTube Music's
        // 10 px rem; otherwise 48 pt scaled by the preset with the extension's proportions.
        let (mut size, mut rem) = match css.as_ref().filter(|c| !c.font_rem.is_empty()) {
            Some(c) => {
                let r = c.font_rem.iter().filter(|st| viewport >= st[0]).map(|st| st[1]).next_back().unwrap_or(c.font_rem[0][1]);
                (r * 10.0, 10.0)
            }
            None => {
                let size = 48.0 * s.size.clamp(0.6, 1.6);
                (size, size / 3.0)
            }
        };
        // Kept to about a dozen CJK characters per row on narrow windows.
        let cap = (width / 10.5).max(22.0);
        if size > cap {
            rem *= cap / size;
            size = cap;
        }
        // A compact view pins its own size, keeping the theme's proportions in rem.
        if let Some(fixed) = own.size {
            let fixed = fixed.round().max(1.0);
            rem *= fixed / size.max(0.001);
            size = fixed;
        }
        // The listener's text size goes on top, everything in rem along with it
        // (romanization, translation, spacing), so the theme keeps its proportions.
        // Whole points: every new size fills the font atlas again (it never shrinks),
        // and resizing the window would otherwise make one per pixel of width.
        let rounded = (size * own.scale).round().max(1.0);
        rem *= rounded / size;
        size = rounded;
        let glow = s.glow.clamp(0.0, 1.0);
        let weight = match css.as_ref().and_then(|c| c.font_weight) {
            Some(w) if w >= 700 => Weight::Bold,
            Some(w) if w >= 550 => Weight::Semibold,
            Some(_) => Weight::Regular,
            None => s.weight,
        };
        let weight = own.weight.unwrap_or(weight);
        let wave = css.as_ref().and_then(|c| c.letter_wave).unwrap_or([0.05, 0.02, 0.9, 1.11]);
        // The app's own look: a letter rises by the preset's lift and stays there, so
        // the words already sung sit above the line being sung.
        let (crest, settle) = if css.is_some() { (wave[0], wave[1]) } else { (s.lift.clamp(0.0, 8.0) / size, s.lift.clamp(0.0, 8.0) / size) };
        let (glow_alpha, long_glow_alpha) = match css.as_ref().and_then(|c| c.glow_alpha) {
            Some(a) => (a, css.as_ref().and_then(|c| c.long_word_glow_alpha).unwrap_or(a)),
            // A look without a glow setting of its own glows only as much as its preset
            // asks, and by the held ramp: every sung word gets two fifths of it, words
            // sung long ride it the rest of the way in (am-lyrics' intensive glow).
            None => (glow * 0.4, glow),
        };
        // Intensive glow, the listener's own: the drop-shadow reaches further out and
        // burns harder, up to full, with the held ramp riding the strength as well.
        let k = glow_boost.clamp(0.0, 1.0);
        let (glow_alpha, long_glow_alpha) = if k > 0.0 {
            ((glow_alpha + (1.0 - glow_alpha) * k).min(1.0), (long_glow_alpha + (1.0 - long_glow_alpha) * k).min(1.0))
        } else {
            (glow_alpha, long_glow_alpha)
        };
        let pad = css.as_ref().and_then(|c| c.padding_inline).map_or((0.0, 0.0), |p| (p[0] * rem / 10.0, p[1] * rem / 10.0));
        Self {
            font: theme::effective_font(&s.font),
            weight,
            size,
            active: own.ink.unwrap_or_else(|| crate::preset::paint(&s.sung_color, accent)),
            ink: own.ink,
            inactive_alpha: s.active_alpha,
            glow: own.ink.unwrap_or_else(|| crate::preset::paint(&s.glow_color, accent)),
            glow_rem: if css.is_some() { 0.8 * (1.0 + k) } else { 0.8 * (1.0 + glow + 1.6 * k) },
            scale: 0.95,
            active_scale: s.active_scale.max(1.0),
            padding: own.padding.unwrap_or(rem * 2.0 * (s.line_gap / 0.6).clamp(0.2, 3.0)),
            target_ratio: own.anchor.unwrap_or(s.anchor).clamp(0.1, 0.7),
            centered,
            fill: s.fill,
            active_row: own.active_row,
            soft: false,
            wave_crest: crest,
            wave_settle: settle,
            emphasis: wave[3],
            upcoming_alpha: s.inactive_alpha,
            falloff: s.falloff,
            min_alpha: s.min_alpha,
            past_alpha: s.past_alpha,
            blur: s.blur,
            blur_scope: s.blur_scope,
            rem,
            bg_em: css.as_ref().and_then(|c| c.background_em).unwrap_or(0.75),
            pad,
            // A theme opts out of the sideways pop; the app's own look doesn't have it.
            wobble: css.as_ref().is_some_and(|c| !c.no_wobble),
            wave_duration: wave[2] as f64,
            glow_alpha,
            long_glow_alpha,
            glow_boost: k,
            css,
        }
    }
    fn rem(&self) -> f32 {
        self.rem
    }
    // Each takes the text it sets, so a line in a script the font lacks is all Inter.
    fn main_font(&self, text: &str) -> FontId {
        theme::lyric_font_for(&self.font, self.weight, self.size, text)
    }
    fn bg_font(&self, text: &str) -> FontId {
        theme::lyric_font_for(&self.font, Weight::Semibold, self.size * self.bg_em, text)
    }
    fn roman_font(&self, text: &str) -> FontId {
        theme::lyric_font_for(&self.font, Weight::Semibold, self.rem() * 2.0 / 1.25, text)
    }
    fn trans_font(&self, text: &str) -> FontId {
        theme::lyric_font_for(&self.font, Weight::Semibold, self.rem() * 2.0, text)
    }
}
// ------------------------------------------------------------------ layout
/// One animated word (`.blyrics--word`), relative to its line's content box.
#[derive(Clone)]
pub(super) struct Word {
    pub(super) text: String,
    pub(super) font: FontId,
    /// Laid out once, here at relayout: the paint path reads it every frame while the
    /// sweep runs, and `layout_no_wrap` per word cost a clone-and-hash of each one.
    pub(super) galley: std::sync::Arc<Galley>,
    pub(super) start: f64,
    pub(super) dur: f64,
    /// Zero-duration (line-synced) word: fades in instead of sweeping.
    pub(super) line_synced: bool,
    pub(super) bg: bool,
    /// Held: how far into the glow a word sung this long is, 0..1 (am-lyrics' ramp
    /// from one second of duration to `LONG_WORD`). Letters swell and the glow
    /// intensifies by it, rather than switching on at a threshold.
    pub(super) held: f32,
    pub(super) pos: Pos2,
    pub(super) w: f32,
    pub(super) h: f32,
    pub(super) group: usize,
    pub(super) letters: bool,
    /// Right-to-left letters: lit from the right.
    pub(super) rtl: bool,
}
/// A word group (`.blyrics-word-group`): what wobbles, driven by its first word.
#[derive(Clone)]
pub(super) struct Group {
    pub(super) first: usize,
    pub(super) words: std::ops::Range<usize>,
    /// Inline (long) groups can't be transformed.
    pub(super) wobbles: bool,
}
#[derive(Clone)]
pub(super) enum DecoBody {
    Timed { words: Vec<Word>, groups: Vec<Group> },
    Text(String, FontId),
}
#[derive(Clone)]
pub(super) struct Deco {
    pub(super) body: DecoBody,
    /// Box relative to the line's content origin (the pill, or the translation's text box).
    pub(super) rect: Rect,
    pub(super) pill: bool,
}
#[derive(Clone)]
pub(super) struct Block {
    /// Index into the lyrics' lines (`None` for the credits).
    pub(super) line: Option<usize>,
    pub(super) start: f64,
    pub(super) dur: f64,
    pub(super) instrumental: bool,
    /// `v2`/`v3` sing on the right, `v1000` (everyone) in the middle.
    pub(super) align: Align,
    pub(super) top: f32,
    pub(super) height: f32,
    pub(super) words: Vec<Word>,
    pub(super) groups: Vec<Group>,
    pub(super) decos: Vec<Deco>,
    /// Songwriter credits text.
    pub(super) credits: Option<(String, FontId)>,
    /// Unison's credit, under the songwriters: its terms ask every app for it.
    pub(super) unison: Option<UnisonCredit>,
    /// Generation of `View::atlas_gen` this block's cached word galleys belong to.
    pub(super) atlas_gen: u64,
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Align {
    Left,
    Right,
    Center,
}
pub(super) struct Layout {
    pub(super) key: u64,
    pub(super) width: f32,
    pub(super) blocks: Vec<Block>,
    pub(super) pad_top: f32,
    pub(super) content_h: f32,
    pub(super) richsync: bool,
}
/// A whitespace run or a piece of a part (`splitPartIntoTokens`).
pub(super) struct Tok {
    pub(super) text: String,
    pub(super) start: f64,
    pub(super) dur: f64,
    pub(super) bg: bool,
    pub(super) space: bool,
}
pub(super) fn split_part(p: &Part) -> Vec<Tok> {
    let mut chunks: Vec<(String, bool)> = Vec::new();
    for c in p.text.chars() {
        let ws = c.is_whitespace();
        match chunks.last_mut() {
            Some((s, w)) if *w == ws => s.push(c),
            _ => chunks.push((c.to_string(), ws)),
        }
    }
    let total: usize = chunks.iter().filter(|(_, w)| !*w).map(|(s, _)| s.chars().count()).sum();
    let mut cursor = 0usize;
    chunks
        .into_iter()
        .map(|(text, space)| {
            if space {
                return Tok { text, start: 0.0, dur: 0.0, bg: p.bg, space: true };
            }
            let n = text.chars().count();
            let (start_ms, end_ms) = if total == 0 {
                (p.start as f64, p.start as f64)
            } else {
                (
                    p.start as f64 + (p.dur as f64 * cursor as f64 / total as f64).round(),
                    p.start as f64 + (p.dur as f64 * (cursor + n) as f64 / total as f64).round(),
                )
            };
            cursor += n;
            Tok { text, start: start_ms / 1000.0, dur: (end_ms - start_ms) / 1000.0, bg: p.bg, space: false }
        })
        .collect()
}
/// `buildLineSyncedParts`: a line without timed parts becomes zero-duration words, each
/// 50 ms after the one before.
pub(super) fn line_synced_parts(l: &Line) -> Vec<Part> {
    let mut out = Vec::new();
    let mut word = 0;
    let mut chunks: Vec<(String, bool)> = Vec::new();
    for c in l.text.chars() {
        let ws = c.is_whitespace();
        match chunks.last_mut() {
            Some((s, w)) if *w == ws => s.push(c),
            _ => chunks.push((c.to_string(), ws)),
        }
    }
    for (text, ws) in chunks {
        let start = l.start + (word as f64 * LINE_SYNC_DELAY * 1000.0) as i32;
        out.push(Part { start, dur: 0, text, bg: false });
        if !ws {
            word += 1;
        }
    }
    out
}
/// Joining scripts (Arabic and friends) keep whole-word sweeps, as in the extension.
pub(super) fn joining_script(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x0600..=0x06FF | 0x0700..=0x074F | 0x0750..=0x077F | 0x0780..=0x07BF | 0x0840..=0x085F | 0x08A0..=0x08FF | 0x1800..=0x18AF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF))
}
pub(super) struct Flow {
    pub(super) words: Vec<Word>,
    pub(super) groups: Vec<Group>,
    pub(super) height: f32,
    pub(super) width: f32,
}
/// Lay out tokens the way inline formatting does it in the extension: groups between
/// spaces don't break (unless long), spaces do.
pub(super) fn text_size(fonts: &mut FontsView<'_>, s: &str, font: &FontId) -> Vec2 {
    layout_word(fonts, s, font).size()
}
pub(super) fn layout_word(fonts: &mut FontsView<'_>, s: &str, font: &FontId) -> std::sync::Arc<Galley> {
    fonts.layout_no_wrap(s.to_owned(), font.clone(), Color32::WHITE)
}
/// `rtl`: the line reads right to left, so each row is laid out from the right.
pub(super) fn flow(fonts: &mut FontsView<'_>, toks: Vec<Tok>, font: &FontId, max_w: f32, line_h: f32, align: Align, rtl: bool) -> Flow {
    // `groupTokensByWord`
    enum Item {
        Space,
        Group(Vec<Tok>),
    }
    let mut items: Vec<Item> = Vec::new();
    // A single piece wider than the line (a line-synced CJK phrase arrives as one, with no
    // spaces to break at) is split into its characters, sharing its time, so it can wrap.
    let toks = toks.into_iter().flat_map(|t| {
        // Not right-to-left words either: their letters, laid out one by one, would read backwards.
        if t.space || joining_script(&t.text) || crate::bidi::has_rtl(&t.text) || t.text.chars().count() < 2 || text_size(fonts, &t.text, font).x <= max_w {
            return vec![t];
        }
        let n = t.text.chars().count();
        t.text
            .chars()
            .enumerate()
            .map(|(i, c)| Tok { text: c.to_string(), start: t.start + t.dur * i as f64 / n as f64, dur: t.dur / n as f64, bg: t.bg, space: false })
            .collect()
    });
    for t in toks {
        if t.space {
            items.push(Item::Space);
            continue;
        }
        match items.last_mut() {
            Some(Item::Group(g)) if g[0].bg == t.bg => g.push(t),
            _ => items.push(Item::Group(vec![t])),
        }
    }
    let space_w = text_size(fonts, " ", font).x.max(font.size * 0.25);
    let mut words: Vec<Word> = Vec::new();
    let mut groups: Vec<Group> = Vec::new();
    let mut rows: Vec<(usize, f32)> = vec![(0, 0.0)]; // (first word index, width)
    let (mut x, mut row) = (0.0f32, 0usize);
    let mut pending_space = false;
    for item in items {
        match item {
            Item::Space => pending_space = !words.is_empty(),
            Item::Group(toks) => {
                let text: String = toks.iter().map(|t| t.text.as_str()).collect();
                let long = text.chars().count() > LONG_GROUP_CHARS;
                let rtl_group = crate::bidi::has_rtl(&text);
                let letters = !joining_script(&text) && !rtl_group;
                let laid: Vec<std::sync::Arc<Galley>> = toks.iter().map(|t| layout_word(fonts, &t.text, font)).collect();
                let w: f32 = laid.iter().map(|g| g.size().x).sum();
                let sp = if pending_space { space_w } else { 0.0 };
                pending_space = false;
                // A group that can't fit even on a row of its own breaks between its parts
                // rather than running off the side (the extension lets it overflow).
                let breakable = long || w > max_w;
                if x > 0.0 && x + sp + w > max_w && !breakable {
                    row += 1;
                    x = 0.0;
                    rows.push((words.len(), 0.0));
                } else {
                    x += sp;
                }
                let gi = groups.len();
                let first = words.len();
                for (t, g) in toks.iter().zip(laid) {
                    let size = g.size();
                    if breakable && x > 0.0 && x + size.x > max_w {
                        row += 1;
                        x = 0.0;
                        rows.push((words.len(), 0.0));
                    }
                    words.push(Word {
                        text: t.text.clone(),
                        font: font.clone(),
                        galley: g,
                        start: t.start,
                        dur: t.dur,
                        line_synced: t.dur <= 0.0,
                        bg: t.bg,
                        held: held_word(t.dur),
                        pos: pos2(x, row as f32 * line_h + (line_h - size.y) * 0.5),
                        w: size.x,
                        h: size.y,
                        group: gi,
                        letters,
                        rtl: crate::bidi::has_rtl(&t.text),
                    });
                    x += size.x;
                    rows[row].1 = x;
                }
                groups.push(Group { first, words: first..words.len(), wobbles: !long });
            }
        }
    }
    // Right to left: words go from the right of each row, except runs of left-to-right
    // ones (Latin, numbers), which keep their order; in a left-to-right line, the other
    // way round.
    for (r, &(first, rw)) in rows.iter().enumerate() {
        let end = rows.get(r + 1).map_or(words.len(), |n| n.0);
        let row = &mut words[first..end];
        if rtl {
            for w in row.iter_mut() {
                w.pos.x = rw - w.pos.x - w.w;
            }
        }
        let mut i = 0;
        while i < row.len() {
            let mut j = i;
            while j < row.len() && row[j].rtl != rtl {
                j += 1;
            }
            if j > i + 1 {
                let lo = row[i..j].iter().map(|w| w.pos.x).fold(f32::INFINITY, f32::min);
                let hi = row[i..j].iter().map(|w| w.pos.x + w.w).fold(f32::NEG_INFINITY, f32::max);
                for w in &mut row[i..j] {
                    w.pos.x = lo + hi - w.pos.x - w.w;
                }
            }
            i = j.max(i + 1);
        }
    }
    // Align rows to the right or centre.
    if align != Align::Left {
        for (r, &(first, rw)) in rows.iter().enumerate() {
            let end = rows.get(r + 1).map_or(words.len(), |n| n.0);
            let shift = if align == Align::Right { max_w - rw } else { (max_w - rw) * 0.5 };
            for w in &mut words[first..end] {
                w.pos.x += shift.max(0.0);
            }
        }
    }
    let width = rows.iter().map(|r| r.1).fold(0.0, f32::max);
    let height = if words.is_empty() { 0.0 } else { (row + 1) as f32 * line_h };
    Flow { words, groups, height, width }
}
/// Romanization for a line: timed (from the lyrics) or plain text.
pub enum Roman<'a> {
    Timed(&'a [Part], &'a str),
    Text(&'a str),
}
pub(super) fn hash<T: std::hash::Hash>(v: T) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}
#[allow(clippy::too_many_arguments)]
pub(super) fn build_block(fonts: &mut FontsView<'_>, cfg: &Cfg, l: &Line, index: usize, width: f32, roman: Option<Roman>, trans: Option<&str>, agent: Option<&str>) -> Block {
    let em = cfg.size;
    let rtl = crate::bidi::rtl_base(&l.text);
    let align = match agent {
        Some("v2" | "v3") => Align::Right,
        Some("v1000") => Align::Center,
        _ if cfg.centered => Align::Center,
        _ => Align::Left,
    };
    // Right-to-left lines start on the right (and the second singer's on the left).
    let align = match align {
        Align::Left if rtl => Align::Right,
        Align::Right if rtl => Align::Left,
        a => a,
    };
    // Wrapped to fit at the line's largest scale (sung, or a theme's hover), which grows
    // it about its aligned edge: wrapped at full width, a sung line ran off the side.
    let full_w = (width - em * 0.5).max(40.0);
    let content_w = (full_w / cfg.max_scale()).max(40.0);
    let line_h = em * 1.333;
    let mut y = cfg.padding;
    let mut block = Block {
        line: Some(index),
        start: l.start as f64 / 1000.0,
        dur: l.dur.max(0) as f64 / 1000.0,
        instrumental: l.instrumental,
        align,
        top: 0.0,
        height: 0.0,
        words: vec![],
        groups: vec![],
        decos: vec![],
        credits: None,
        unison: None,
        atlas_gen: 0,
    };
    if l.instrumental {
        block.height = cfg.padding * 2.0 + line_h;
        return block;
    }
    let parts = if l.parts.is_empty() { line_synced_parts(l) } else { l.parts.clone() };
    let toks: Vec<Tok> = parts.iter().flat_map(split_part).collect();
    let (main, bg): (Vec<Tok>, Vec<Tok>) = toks.into_iter().partition(|t| !t.bg);
    let joined = |toks: &[Tok]| toks.iter().map(|t| t.text.as_str()).collect::<String>();
    let font = cfg.main_font(&joined(&main));
    let f = flow(fonts, main, &font, content_w, line_h, align, rtl);
    for w in f.words {
        block.words.push(Word { pos: w.pos + vec2(0.0, y), ..w });
    }
    block.groups = f.groups;
    y += f.height;
    if bg.iter().any(|t| !t.space) {
        y += em * 0.1;
        let base = block.words.len();
        let g0 = block.groups.len();
        let font = cfg.bg_font(&joined(&bg));
        let f = flow(fonts, bg, &font, content_w, line_h, align, rtl);
        for w in f.words {
            block.words.push(Word { pos: w.pos + vec2(0.0, y), group: w.group + g0, ..w });
        }
        block.groups.extend(f.groups.into_iter().map(|g| Group { first: g.first + base, words: g.words.start + base..g.words.end + base, ..g }));
        y += f.height;
    }
    let gap = em / 6.0; // margin-top: 8px at 48 px
    if let Some(r) = roman {
        y += gap;
        let pad = vec2(cfg.rem() * 0.75, cfg.rem() * 0.25);
        let inner_w = content_w - pad.x * 2.0 - 2.0;
        let (body, inner) = match r {
            Roman::Timed(parts, text) => {
                let toks: Vec<Tok> = parts.iter().flat_map(split_part).collect();
                let font = cfg.roman_font(text);
                let lh = fonts.row_height(&font);
                let f = flow(fonts, toks, &font, inner_w, lh, Align::Left, false);
                (DecoBody::Timed { words: f.words, groups: f.groups }, vec2(f.width, f.height))
            }
            Roman::Text(t) => {
                let font = cfg.roman_font(t);
                let g = fonts.layout(t.to_owned(), font.clone(), Color32::WHITE, inner_w);
                (DecoBody::Text(t.to_owned(), font), g.size())
            }
        };
        let size = inner + pad * 2.0 + vec2(2.0, 2.0);
        let x = match align {
            Align::Left => 0.0,
            Align::Right => content_w - size.x,
            Align::Center => (content_w - size.x) * 0.5,
        };
        let rect = Rect::from_min_size(pos2(x, y), size);
        // Timed words sit inside the pill's padding.
        let body = match body {
            DecoBody::Timed { words, groups } => DecoBody::Timed { words: words.into_iter().map(|w| Word { pos: w.pos + rect.min.to_vec2() + pad + vec2(1.0, 1.0), ..w }).collect(), groups },
            b => b,
        };
        block.decos.push(Deco { body, rect, pill: true });
        y += size.y;
    }
    if let Some(t) = trans {
        y += gap;
        let font = cfg.trans_font(t);
        let g = fonts.layout(t.to_owned(), font.clone(), Color32::WHITE, content_w);
        let x = match align {
            Align::Left => 0.0,
            Align::Right => content_w - g.size().x,
            Align::Center => (content_w - g.size().x) * 0.5,
        };
        block.decos.push(Deco { body: DecoBody::Text(t.to_owned(), font), rect: Rect::from_min_size(pos2(x, y), g.size()), pill: false });
        y += g.size().y;
    }
    block.height = y + cfg.padding;
    // Back to the column's edge or centre, which the narrower wrap moved.
    let inset = match align {
        Align::Left => 0.0,
        Align::Right => full_w - content_w,
        Align::Center => (full_w - content_w) * 0.5,
    };
    if inset > 0.0 {
        let dx = vec2(inset, 0.0);
        for w in &mut block.words {
            w.pos += dx;
        }
        for d in &mut block.decos {
            d.rect = d.rect.translate(dx);
            if let DecoBody::Timed { words, .. } = &mut d.body {
                for w in words {
                    w.pos += dx;
                }
            }
        }
    }
    block
}
// ------------------------------------------------------------------ state
/// One scroll: every line eases from `delta` above/below its new place.
#[derive(Clone, Copy)]
pub(super) struct ScrollAnim {
    pub(super) start: f64,
    pub(super) delta: f32,
    pub(super) active: usize,
}
/// A line shifted by a relayout (a translation or romanization arriving).
#[derive(Clone, Copy)]
pub(super) struct Shift {
    pub(super) start: f64,
    pub(super) delta: f32,
}
/// A CSS transition on one value: eases from where it was to the new target, after a delay.
#[derive(Clone, Copy, Default)]
pub(super) struct Trans {
    pub(super) from: f32,
    pub(super) to: f32,
    pub(super) start: f64,
    pub(super) dur: f64,
    pub(super) delay: f64,
    pub(super) init: bool,
}
impl Trans {
    fn value(&self, now: f64) -> f32 {
        if !self.init {
            return self.to;
        }
        let p = ((now - self.start - self.delay) / self.dur.max(1e-3)).clamp(0.0, 1.0) as f32;
        lerp(self.from, self.to, EASE.at(p))
    }
    fn set(&mut self, to: f32, now: f64, dur: f64, delay: f64) {
        if !self.init {
            *self = Trans { from: to, to, start: now, dur, delay, init: true };
        } else if (to - self.to).abs() > 1e-4 {
            let from = self.value(now);
            *self = Trans { from, to, start: now, dur, delay, init: true };
        }
    }
    /// Land on `to` this frame, without a transition — the reader's wheel, which the
    /// sheet follows exactly.
    fn snap(&mut self, to: f32, now: f64) {
        *self = Trans { from: to, to, start: now, dur: 0.0, delay: 0.0, init: true };
    }
    fn moving(&self, now: f64) -> bool {
        self.init && (self.from - self.to).abs() > 1e-4 && now < self.start + self.delay + self.dur
    }
}
#[derive(Clone, Copy, Default)]
pub(super) struct LineState {
    /// Whole-line opacity and blur (the theme's line-state rules).
    pub(super) opacity: Trans,
    pub(super) blur: Trans,
    pub(super) selected: bool,
    /// Wall time the exit animations started (line scale back, lit words fading).
    pub(super) exit: Option<f64>,
    /// Song time at exit: which words had started.
    pub(super) exit_t: f64,
}
/// The lyrics view's state between frames.
#[derive(Default)]
pub struct View {
    pub(super) layout: Option<Layout>,
    pub(super) states: Vec<LineState>,
    pub(super) scroll_top: f32,
    pub(super) scroll_set: bool,
    /// The mini player's height last frame: its chrome slides, so the view's height
    /// changes under the line being sung and the scroll follows it by half of each change.
    pub(super) soft_h: f32,
    pub(super) scrolls: Vec<ScrollAnim>,
    pub(super) shifts: Vec<Vec<Shift>>,
    pub(super) last_scroll: Vec<usize>,
    /// The line taller than the view being sung, and its row: the view pages down with it.
    pub(super) page: Option<(usize, i32)>,
    pub(super) last_t: f64,
    pub(super) last_wall: f64,
    pub(super) user_until: f64,
    /// A finger's flick coasting on after it let go, points per second (down positive).
    pub(super) coast: f32,
    /// Reader scrolling was on last frame: when it ends, scroll back to the current line.
    pub(super) was_user: bool,
    pub(super) glow: Glow,
    /// Scratch for the words' glyph quads, so a frame doesn't allocate a Vec per word.
    pub(super) glyphs: Vec<GlyphQuad>,
    /// The light renderer's scroll: one eased offset, where the full renderer staggers
    /// every line's move (Sonora's single spring to its per-line ones).
    pub(super) light_scroll: Trans,
    /// The look as last resolved, and what it was resolved from: it's only built again
    /// when one of those changes, not on every frame.
    pub(super) cfg: Option<(CfgKey, String, std::sync::Arc<Cfg>)>,
    pub(super) credits_focused: bool,
    /// The frame (`cumulative_pass_nr`) the view was last drawn in; 0 once its textures
    /// are freed.
    pub(super) shown_pass: u64,
    /// Sentinel galley in `epaint`'s galley cache: when `epaint` clears its glyph atlas
    /// (e.g. >80% full, font change, or eviction while hidden), the cache returns a new
    /// `Arc` and we bump `atlas_gen` so visible blocks refresh their word galleys lazily.
    pub(super) atlas_probe: Option<Arc<Galley>>,
    pub(super) atlas_gen: u64,
}
/// Everything `Cfg::new` reads besides the listener's font, which is kept beside it.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct CfgKey {
    /// The theme's style, by address: it lives as long as the app does.
    pub(super) style: usize,
    pub(super) accent: Color32,
    /// Panel width, window width, text scale, glow boost.
    pub(super) sizes: [u32; 4],
    /// Typography and layout overrides, when the view sets them.
    pub(super) fixed_size: Option<u32>,
    pub(super) weight: Option<Weight>,
    pub(super) anchor: Option<u32>,
    pub(super) line_padding: Option<u32>,
    pub(super) ink: Option<Color32>,
    pub(super) active_row: bool,
    pub(super) centered: bool,
    pub(super) soft: bool,
}
pub struct Frame<'a> {
    pub lyrics: &'a Lyrics,
    /// Identifies the song, source, decorations and settings the layout depends on.
    pub key: u64,
    pub roman: Vec<Option<Roman<'a>>>,
    pub trans: Vec<Option<&'a str>>,
    /// Audible song position (s), already corrected for output latency and the
    /// listener's offsets.
    pub t: f64,
    pub playing: bool,
    pub now: f64,
    pub rect: Rect,
    pub style: &'a LyricStyle,
    pub accent: Color32,
    pub centered: bool,
    /// The view's own settings over the theme's (the mini player's compact view).
    pub own: Own,
    /// The listener's intensive glow strength, 0 when the toggle is off.
    pub glow_boost: f32,
    /// The light renderer (Settings › Appearance): Sonora's lyrics — whole words, a
    /// clipped sweep and one eased scroll, nothing per glyph.
    pub light: bool,
    /// The mini player's look: neighbor lines are dimmed and softly blurred, still readable.
    pub soft: bool,
}
/// A view's own settings over the theme's, for a compact one (the mini player's lyrics).
#[derive(Clone, Copy)]
pub struct Own {
    /// The listener's lyrics text size, a multiple of the theme's.
    pub scale: f32,
    pub weight: Option<Weight>,
    /// A fixed text size in points in place of the theme's, for a compact view.
    pub size: Option<f32>,
    /// A fixed anchor for the line being sung (0.5: the middle), in place of the theme's.
    pub anchor: Option<f32>,
    /// A fixed line padding in points in place of the theme's (0: lines packed close).
    pub padding: Option<f32>,
    /// A fixed ink for a compact view, over the theme's sung and unsung colours.
    pub ink: Option<Color32>,
    /// Keep the row containing the latest sung word at the anchor, scrolling the line
    /// through a one-line window as it is sung (the mini player's compact karaoke).
    pub follow: bool,
    /// Light only the row being sung, with its words filling as they are sung.
    pub active_row: bool,
}
impl Default for Own {
    fn default() -> Self {
        Self { scale: 1.0, weight: None, size: None, anchor: None, padding: None, ink: None, follow: false, active_row: false }
    }
}
pub struct Out {
    pub seek: Option<f64>,
    /// Something is moving: keep drawing frames.
    pub animating: bool,
    /// The reader scrolled away; a "resume" control can bring the view back.
    pub user_scrolling: bool,
    /// The line being sung's block height, for a one-line mini viewport.
    pub active_h: f32,
}
impl View {
    pub fn reset(&mut self) {
        *self = Self { glow: std::mem::take(&mut self.glow), ..Default::default() };
    }
    /// Drop GPU textures and glyph atlas references tied to the previous egui context.
    pub fn release_context_textures(&mut self) {
        self.glow = Glow::default();
        self.atlas_probe = None;
        self.shown_pass = 0;
    }
    /// Called every frame: once the view isn't drawn (another tab or page), its glows,
    /// blurred lines and atlas copy go; they're rebuilt as it comes back.
    pub fn release_hidden(&mut self, pass: u64) {
        if self.shown_pass != 0 && self.shown_pass + 1 < pass {
            self.glow = Glow::default();
            self.atlas_probe = None;
            self.shown_pass = 0;
        }
    }
    pub fn resume(&mut self) {
        self.user_until = 0.0;
        self.coast = 0.0;
    }
    /// CSS `text-shadow: 0 0 <blur>` for a laid-out text at `at`: the same Gaussian the
    /// lyric glow uses (σ = blur / 2), as a white mask to tint when painting.
    pub fn text_glow(&mut self, ctx: &egui::Context, g: Arc<Galley>, at: Pos2, blur: f32) -> Option<(TextureId, Rect, Rect)> {
        let atlas = ctx.fonts(|fv| fv.font_image_size());
        let ppp = ctx.pixels_per_point();
        // Cached per position, so a moved or resized view re-renders it.
        let key = (hash(("text-glow", at.x.round() as i32, at.y.round() as i32, g.job.text.as_str())), usize::MAX);
        self.glow.blurred_line(ctx, key, blur / 2.0, &[], &[(g, at, 1.0)], &[], 1.0, atlas, ppp)
    }
    pub fn show(&mut self, ui: &mut egui::Ui, f: Frame) -> Out {
        let rect = f.rect;
        let ctx = ui.ctx().clone();
        self.shown_pass = ctx.cumulative_pass_nr();
        let viewport = crate::screen_rect(&ctx).width();
        let cfg_key = CfgKey {
            style: std::ptr::from_ref(f.style) as usize,
            accent: f.accent,
            sizes: [rect.width().to_bits(), viewport.to_bits(), f.own.scale.to_bits(), f.glow_boost.to_bits()],
            fixed_size: f.own.size.map(f32::to_bits),
            weight: f.own.weight,
            anchor: f.own.anchor.map(f32::to_bits),
            line_padding: f.own.padding.map(f32::to_bits),
            ink: f.own.ink,
            active_row: f.own.active_row,
            centered: f.centered,
            soft: f.soft,
        };
        let cfg = match &self.cfg {
            Some((key, font, cfg)) if *key == cfg_key && theme::font_choice_is(font) => cfg.clone(),
            _ => {
                let mut soft = Cfg::new(f.style, f.accent, rect.width(), viewport, f.centered, f.own, f.glow_boost);
                if f.soft {
                    soft.soften_neighbors();
                }
                let cfg = std::sync::Arc::new(soft);
                self.cfg = Some((cfg_key, theme::font_choice(), cfg.clone()));
                cfg
            }
        };
        let probe = ctx.fonts_mut(|fv| fv.layout_no_wrap("a".to_owned(), FontId::proportional(10.0), Color32::WHITE));
        if self.atlas_probe.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &probe)) {
            self.atlas_gen = self.atlas_gen.wrapping_add(1);
            self.glow = Glow::default();
        }
        let layout_key = hash((f.key, rect.width().round() as i32, cfg.size.to_bits(), cfg.padding.to_bits(), cfg.max_scale().to_bits(), cfg.centered, &cfg.font, cfg.weight as u8, ui.ctx().pixels_per_point().to_bits()));
        if self.layout.as_ref().is_none_or(|l| l.key != layout_key) {
            self.relayout(ui, &cfg, &f, layout_key, rect);
        }
        self.atlas_probe = Some(probe);
        let atlas_gen = self.atlas_gen;
        let layout = self.layout.as_ref().unwrap();
        let richsync = layout.richsync;
        // Lines that aren't credits.
        let lines_n = layout.blocks.iter().filter(|b| b.line.is_some()).count();
        // Clock: the extension shows lyrics this far ahead of the media time.
        let t = f.t + if richsync { RICHSYNC_OFFSET } else { LINE_OFFSET };
        let jumped = (t - self.last_t - (f.now - self.last_wall)).abs() > TIME_JUMP || self.last_wall == 0.0;
        self.last_t = t;
        self.last_wall = f.now;
        // ---- selection and exits (tickView's per-line loop)
        let early = if f.playing { 2.0 } else { 0.0 };
        let mut animating = false;
        let mut active_h = 0.0;
        for i in 0..lines_n {
            let b = &layout.blocks[i];
            let next = layout.blocks.get(i + 1).filter(|n| n.line.is_some()).map_or(f64::INFINITY, |n| n.start);
            let end = next.max(b.start + b.dur + 0.05);
            let st = &mut self.states[i];
            let selected = t + early >= b.start && t < end;
            if selected && !st.selected {
                st.selected = true;
                st.exit = None;
            } else if !selected && st.selected {
                st.selected = false;
                let stale = end + FADE_OUT + 0.05;
                st.exit = if (f.playing || jumped) && t <= stale { Some(f.now) } else { None };
                st.exit_t = t;
            } else if !selected && jumped {
                st.exit = None;
            }
            if st.exit.is_some_and(|e| f.now - e > FADE_OUT.max(SCALE_DURATION)) {
                st.exit = None;
            }
            animating |= st.exit.is_some();
            if st.selected && t >= b.start {
                active_h = b.height;
            }
        }
        // ---- scrolling
        let view_h = rect.height();
        if f.soft {
            // The line being sung stays at the centre of the view: a height change moves
            // that centre by half of it, so the scroll moves by the same half.
            if self.scroll_set && self.soft_h > 0.0 {
                let d = view_h - self.soft_h;
                if d.abs() > 0.01 {
                    self.scroll_top -= d * 0.5;
                }
            }
            self.soft_h = view_h;
        } else {
            self.soft_h = 0.0;
        }
        let compact = f.soft || f.own.follow;
        let scroll_time = if compact { t } else { t + SCROLL_OFFSET };
        let user = f.now < self.user_until;
        let mut active: Vec<usize> = Vec::new();
        // Leaving reader scrolling (the button, or the timeout) returns to the current line now.
        let mut new_lyric = jumped || (self.was_user && !user);
        self.was_user = user;
        for i in 0..lines_n {
            let b = &layout.blocks[i];
            let next = layout.blocks.get(i + 1).filter(|n| n.line.is_some()).map_or(f64::INFINITY, |n| n.start);
            if scroll_time >= b.start - EARLY_SCROLL && (scroll_time < next || scroll_time < b.start + b.dur) {
                active.push(i);
                if !self.last_scroll.contains(&i) && scroll_time >= b.start {
                    new_lyric = true;
                }
            }
        }
        let active_real = !active.is_empty();
        let last_sung = (0..lines_n).rev().find(|&i| !layout.blocks[i].instrumental);
        let credits = layout.blocks.iter().position(|b| b.credits.is_some());
        let credits_focused = credits.is_some() && last_sung.is_some_and(|i| scroll_time >= layout.blocks[i].start + layout.blocks[i].dur);
        if credits_focused != self.credits_focused {
            self.credits_focused = credits_focused;
            new_lyric = true;
        }
        // How far down its line the singing is: the latest sung word's row, or for a
        // line-synced line, as far as its time has gone.
        let line_h = cfg.size * 1.333;
        let row_y = |i: usize| -> Option<f32> {
            let b = &layout.blocks[i];
            if scroll_time < b.start {
                return None;
            }
            let timed = timed_words(&b.words);
            Some(match timed.clone().next() {
                None => {
                    // The block also includes padding and decorations. Stop at the last
                    // foreground row's origin, before row_top adds half a row.
                    let last_row = b.words.iter().filter(|w| !w.bg)
                        .map(|w| w.pos.y + (w.h - line_h) * 0.5)
                        .max_by(f32::total_cmp)
                        .unwrap_or(cfg.padding);
                    let progress = ((scroll_time - b.start) / b.dur.max(0.001)).clamp(0.0, 1.0) as f32;
                    (b.height * progress).min(last_row)
                }
                Some(first) if compact => timed_row(&b.words, scroll_time).unwrap_or(first.pos.y),
                Some(_) => timed.filter(|w| w.start <= scroll_time).map(|w| w.pos.y).fold(0.0, f32::max),
            })
        };
        // A line taller than the view would run off the bottom while it's sung: the view
        // pages down with the singing.
        let sung_y = |i: usize| -> Option<f32> {
            let b = &layout.blocks[i];
            if b.height <= view_h { None } else { row_y(i) }
        };
        // A one-line window follows the sung row so the active part stays in the middle;
        // the bigger views keep the whole line centred.
        let compact_line = active.iter().copied().rev().find(|&i| layout.blocks[i].start <= t);
        let follow_line = if f.own.follow { compact_line } else { None };
        let card_line = if f.soft && !credits_focused { compact_line } else { None };
        let pos = |i: usize| layout.pad_top + layout.blocks[i].top;
        let row_top = |i, y, offset| pos(i) + y + line_h * 0.5 - offset;
        let row_page = |i: usize, y: f32| {
            let row = if compact && let Some(first) = timed_words(&layout.blocks[i].words).next() {
                ((y - first.pos.y) / line_h).round()
            } else {
                y / line_h
            };
            (i, row as i32)
        };
        let page = if let Some(i) = follow_line {
            row_y(i).map(|y| row_page(i, y))
        } else if let Some(i) = card_line {
            // A fitting block is a single page. Track it too so a line seen during
            // the lead-in is still centered when its singing actually starts.
            Some(sung_y(i).map_or((i, -1), |y| row_page(i, y)))
        } else {
            active.last().and_then(|&i| sung_y(i).map(|y| row_page(i, y)))
        };
        if page != self.page {
            self.page = page;
            new_lyric |= page.is_some() || f.soft;
        }
        let max_scroll = (layout.content_h - view_h).max(0.0);
        // The mini player gives the renderer just the line being sung: put it exactly in
        // the middle, whatever anchor the theme uses for its multi-line view.
        let single = f.soft && lines_n == 1 && !credits_focused;
        if single {
            let b = &layout.blocks[0];
            let centre = layout.pad_top + b.top + b.height / 2.0;
            self.scroll_top = match (f.own.follow, row_y(0)) {
                (_, Some(y)) if f.own.follow || b.height > view_h => row_top(0, y, view_h / 2.0),
                _ => centre - view_h / 2.0,
            };
            self.scroll_set = true;
            self.scrolls.clear();
            self.coast = 0.0;
            self.user_until = 0.0;
            self.last_scroll = active.clone();
        } else if !user && (new_lyric || !self.scroll_set) && lines_n > 0 {
            if active.is_empty() {
                active.push(0);
            }
            let offset = view_h * cfg.target_ratio;
            let last = *active.last().unwrap();
            let sung: Vec<usize> = active.iter().copied().enumerate().filter(|&(k, i)| scroll_time < layout.blocks[i].start + layout.blocks[i].dur - ENDING_THRESHOLD || k == active.len() - 1).map(|(_, i)| i).collect();
            let anchor = sung
                .iter()
                .rev()
                .find(|&&i| layout.blocks[i].start <= scroll_time && scroll_time < layout.blocks[i].start + layout.blocks[i].dur)
                .or_else(|| sung.iter().rev().find(|&&i| layout.blocks[i].start <= scroll_time))
                .copied()
                .unwrap_or(sung[0]);
            // `computeActiveLinesScrollTop`
            let (first, lastl) = (sung[0], *sung.last().unwrap());
            let centre = sung.iter().map(|&i| pos(i) + layout.blocks[i].height / 2.0).sum::<f32>() / sung.len() as f32;
            let h = |i: usize| layout.blocks[i].height;
            let mut top = centre - offset;
            top = top.max(pos(lastl) + h(lastl) - view_h);
            top = top.min(pos(lastl)).min(pos(first));
            top = top.max(pos(anchor) + h(anchor) - view_h);
            top = top.min(pos(anchor));
            if let Some(y) = sung_y(anchor) {
                // Keep the row being sung, and the one after it, in view.
                top = top.max(pos(anchor) + y + line_h * 2.0 - view_h);
            }
            if credits_focused && let (Some(c), Some(ls)) = (credits, last_sung) {
                top = (pos(c) + h(c) / 2.0 - offset).min(pos(ls));
            }
            let top = if let Some(i) = follow_line {
                // A one-line window: keep the row being sung in the middle as the line rolls on.
                row_y(i).map_or(centre - offset, |y| row_top(i, y, offset))
            } else if f.soft && credits_focused && let Some(c) = credits {
                // The mini player opens its band to the credits once the song is sung: centre them.
                pos(c) + h(c) / 2.0 - offset
            } else if let Some(i) = card_line.filter(|&i| h(i) > view_h) {
                row_top(i, row_y(i).unwrap_or(0.0), offset)
            } else if f.soft || f.own.anchor.is_some() {
                // The mini player: centre the line being sung even when it is the first or
                // last one, where the normal view stops at the lyrics' edge.
                centre - offset
            } else {
                top.clamp(0.0, max_scroll)
            };
            if !self.scroll_set {
                self.scroll_top = top;
                self.scroll_set = true;
                self.light_scroll.snap(top, f.now);
            } else if (top - self.scroll_top).abs() > 2.0 {
                self.scrolls.push(ScrollAnim { start: f.now, delta: top - self.scroll_top, active: last });
                // The light renderer's one spring: the duration the active line's own
                // move takes there (it staggers nothing).
                self.light_scroll.set(top, f.now, scroll_duration(0, top - self.scroll_top), 0.0);
                self.scroll_top = top;
            }
            self.last_scroll = active.clone();
        }
        // Reader scrolling.
        let hovered = ui.rect_contains_pointer(rect);
        let mut wheel = if hovered && !single { ui.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
        // A finger drags them too, as egui's scroll areas let it, and a flick coasts on.
        // Under the lines, which take only taps: a tap still jumps to its line.
        // egui finds the press target in the previous pass, before the first touch.
        let drag = ui.interact(rect, ui.id().with("lyr-drag"), egui::Sense::DRAG);
        if !single && drag.dragged() && ui.input(|i| i.any_touches()) {
            wheel += ui.input(|i| i.pointer.delta().y);
            self.coast = 0.0;
        }
        if !single && drag.drag_stopped() && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Touch { phase: egui::TouchPhase::End, .. }))) {
            self.coast = ui.input(|i| i.pointer.velocity().y).clamp(-6000.0, 6000.0);
        }
        if !single && self.coast != 0.0 {
            let dt = ui.input(|i| i.stable_dt).min(0.1);
            wheel += self.coast * dt;
            // Slowing to a stop in about a second, like a scroll area's coast.
            self.coast *= (1.0 - 3.0 * dt).max(0.0);
            if self.coast.abs() < 20.0 || self.scroll_top - wheel <= 0.0 || self.scroll_top - wheel >= max_scroll {
                self.coast = 0.0;
            }
            animating = true;
        }
        if wheel != 0.0 {
            self.scroll_top = (self.scroll_top - wheel).clamp(0.0, max_scroll);
            self.user_until = f.now + USER_SCROLL_RESUME;
            self.scrolls.clear();
            // The reader's hand is on the sheet: the light renderer follows it exactly.
            self.light_scroll.snap(self.scroll_top, f.now);
        }
        let user = f.now < self.user_until;
        // Scroll animations: per line, eased from where it was.
        self.scrolls.retain(|a| f.now - a.start < 2.0);
        animating |= !self.scrolls.is_empty();
        for s in &mut self.shifts {
            s.retain(|a| f.now - a.start < DECO_ENTRY);
            animating |= !s.is_empty();
        }
        let active_line = active.last().copied();
        // The light renderer (Settings › Appearance › Lyrics renderer): Sonora's way,
        // for older computers — whole words, a clipped sweep, one eased scroll.
        if f.light {
            let layout = self.layout.as_mut().unwrap();
            let (seek, moving) = light_paint(ui, &f, &cfg, layout, &mut self.states, &mut self.glow, &self.light_scroll, t, active_line, credits_focused, user, atlas_gen);
            animating |= moving || self.light_scroll.moving(f.now) || f.playing;
            return Out { seek, animating, user_scrolling: user, active_h: 0.0 };
        }
        // ---- paint
        let painter = ui.painter_at(rect);
        let first_shape = ctx.graphics(|g| g.get(painter.layer_id()).map_or(ShapeIdx(0), |l| l.next_idx()));
        let layout = self.layout.as_mut().unwrap();
        let origin_y = rect.top() - self.scroll_top + layout.pad_top;
        let x0 = rect.left() + cfg.pad.0;
        let line_w = rect.width() - cfg.pad.0 - cfg.pad.1;
        let ppp = ctx.pixels_per_point();
        let mut seek = None;
        let first_active = active.first().copied().filter(|_| active_real);
        let mut glow_work: Vec<GlowJob> = Vec::new();
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|p| rect.contains(*p));
        for (i, b) in layout.blocks.iter_mut().enumerate() {
            let mut dy = 0.0;
            for a in &self.scrolls {
                let rel = i as isize - a.active as isize;
                let d = scroll_duration(rel, a.delta);
                let p = ((f.now - a.start) / d).clamp(0.0, 1.0) as f32;
                dy += a.delta * (1.0 - SCROLL_EASE.at(p));
            }
            if let Some(shifts) = self.shifts.get(i) {
                for s in shifts {
                    let p = ((f.now - s.start) / DECO_ENTRY).clamp(0.0, 1.0) as f32;
                    dy += s.delta * (1.0 - DECO_EASE.at(p));
                }
            }
            let top = origin_y + b.top + dy;
            if top > rect.bottom() + 40.0 || top + b.height < rect.top() - 40.0 {
                continue;
            }
            refresh_block_galleys(&ctx, b, atlas_gen);
            let atlas = ctx.fonts(|fv| fv.font_image_size());
            let block_rect = Rect::from_min_size(pos2(x0, top), vec2(line_w, b.height));
            let content = pos2(x0 + cfg.size * 0.25, top);
            if let Some((text, font)) = &b.credits {
                let a = if credits_focused { 0.85 } else { 0.2 };
                let a = theme::anim(&ctx, ("lyr-credits", f.key), a, 0.35);
                // The mini player's own ink (black on a light one); white everywhere else.
                let ink = cfg.ink.unwrap_or(Color32::WHITE);
                let o = transform_origin(block_rect, b.align, content.x);
                let xf = Xf { origin: o, scale: cfg.scale, content };
                let color = theme::with_alpha(ink, a);
                let wrap = line_w - cfg.size * 0.5;
                let mut y = cfg.padding;
                if !text.is_empty() {
                    let g = ctx.fonts_mut(|fv| fv.layout(text.clone(), font.clone(), ink, wrap));
                    let h = g.size().y;
                    paint_galley(&painter, &g, pos2(0.0, y), &xf, color, atlas);
                    y += h + credit_gap(text, font);
                }
                if let Some(c) = &b.unison {
                    let parts = ctx.fonts_mut(|fv| unison_credit(fv, c, font, wrap, b.align)).0;
                    unison_links(ui, f.key, ink, a, &parts, |p| p + vec2(0.0, y), |p, s| xf.rect(Rect::from_min_size(p, s)).intersect(rect), |g, at, col| paint_galley(&painter, g, at, &xf, col, atlas));
                }
                continue;
            }
            let li = b.line.unwrap();
            let hovered = pointer.is_some_and(|p| block_rect.contains(p));
            let st = self.states[i];
            let sung_now = st.selected && t >= b.start;
            // Whole-line opacity and blur. A theme that styles lines by state (its CSS
            // `.blyrics--active` rules) gets those values and their transitions; the
            // others get the preset's approximations.
            let (dim, opacity, blur) = if cfg.soft {
                // The mini player's neighbors: readable, but softly out of focus. The
                // active line is untouched.
                let rel = active_line.map_or(1, |a| i as isize - a as isize);
                if sung_now || rel == 0 {
                    (cfg.inactive_alpha, 1.0, 0.0)
                } else {
                    let [op, bl] = SOFT_NEIGHBOURS[rel.unsigned_abs().min(SOFT_NEIGHBOURS.len() - 1)];
                    (op, 1.0, bl)
                }
            } else if let Some(css) = &cfg.css {
                let on = active.contains(&i) && active_real || st.selected;
                let target = if hovered || on {
                    (1.0, 0.0)
                } else {
                    match first_active {
                        Some(a) if i < a && !user => css.past.map_or((1.0, 0.0), |p| (p[0], p[1])),
                        Some(a) if i > a => css.upcoming.map_or((1.0, 0.0), |p| (p[0], p[1])),
                        _ => (1.0, 0.0),
                    }
                };
                let line_ms = b.dur;
                let (op_t, blur_t) = if hovered {
                    // `:hover { transition: all 0.3s ease }`
                    ((0.3, 0.0), (0.3, 0.0))
                } else {
                    let o = css.opacity_transition.unwrap_or([0.0, 0.0]);
                    let fl = css.filter_transition.unwrap_or([0.0, 0.0]);
                    ((line_ms * o[0] as f64, o[1] as f64), (line_ms * fl[0] as f64, fl[1] as f64))
                };
                let s = &mut self.states[i];
                s.opacity.set(target.0, f.now, op_t.0, op_t.1);
                s.blur.set(target.1, f.now, blur_t.0, blur_t.1);
                animating |= s.opacity.moving(f.now) || s.blur.moving(f.now);
                (cfg.inactive_alpha, s.opacity.value(f.now), s.blur.value(f.now))
            } else {
                let rel = active_line.map_or(1, |a| i as isize - a as isize);
                let past = rel < 0;
                let dist = rel.unsigned_abs() as f32;
                let upcoming = (cfg.upcoming_alpha - dist.min(6.0) * cfg.falloff).max(cfg.min_alpha.min(cfg.upcoming_alpha));
                let reveal = theme::anim_bool(&ctx, "lyr-reveal", user, 0.3);
                let dim = if sung_now || rel == 0 {
                    cfg.inactive_alpha
                } else if past {
                    lerp(cfg.past_alpha.unwrap_or(upcoming), upcoming, reveal)
                } else {
                    upcoming
                };
                let dim = theme::anim(&ctx, ("lyr-dim", f.key, i), dim, 0.3);
                let blur_on = match cfg.blur_scope {
                    BlurScope::All => true,
                    BlurScope::Past => past,
                    BlurScope::Upcoming => !past || reveal > 0.0,
                };
                let target = if cfg.blur > 0.0 && blur_on && !sung_now && rel != 0 { (cfg.blur * (1.0 + 0.35 * (dist - 1.0).clamp(0.0, 3.0))).min(9.0) } else { 0.0 };
                let s = &mut self.states[i];
                s.blur.set(target, f.now, 0.35, 0.0);
                animating |= s.blur.moving(f.now);
                (dim, 1.0, s.blur.value(f.now))
            };
            // Line scale: 0.95 at rest, 1 while sung (enter at its start, exit when it ends);
            // a theme's hover scale on lines not being sung.
            let mut scale = cfg.scale;
            if st.selected && t >= b.start {
                scale = lerp(cfg.scale, cfg.active_scale, EASE.at(((t - b.start) / SCALE_DURATION) as f32));
            } else if let Some(e) = st.exit {
                scale = lerp(cfg.active_scale, cfg.scale, EASE.at(((f.now - e) / SCALE_DURATION) as f32));
            } else if let Some(h) = cfg.css.as_ref().and_then(|c| c.hover_scale) {
                let k = theme::anim_bool(&ctx, ("lyr-hover", f.key, i), hovered, 0.3);
                scale = lerp(cfg.scale, h, EASE.at(k));
            }
            if st.selected && t >= b.start && t < b.start + SCALE_DURATION {
                // Kept: only while playing — paused, the scale-in doesn't move.
            }
            let origin = transform_origin(block_rect, b.align, content.x);
            let xf = Xf { origin, scale, content };
            let text_lit = if let Some(e) = st.exit {
                1.0 - EASE.at(((f.now - e) / FADE_OUT) as f32)
            } else if sung_now {
                EASE.at(((t - b.start) / FADE_IN) as f32)
            } else {
                0.0
            };
            let text_alpha = 0.6 * lerp(dim, 1.0, text_lit);
            // The pill belongs to its line: it fades out with the line's text.
            let fade = lerp(dim, 1.0, text_lit);
            if b.instrumental {
                paint_instrumental(&painter, &cfg, b, &xf, t, line_w - cfg.size * 0.5);
            } else {
                // A line being sung comes in sharp over its blurred copy as that clears: the copy
                // can't show words lit, and they'd all turn up at once when the blur ran out.
                let sharp = if blur <= 0.05 {
                    1.0
                } else if sung_now || st.selected {
                    // Against the most it can have been blurred by: the theme's own blur, or
                    // what its rules gave the lines around this one.
                    let from = if let Some(css) = &cfg.css {
                        [css.upcoming.map(|u| u[1]), css.past.map(|p| p[1])].into_iter().flatten().fold(cfg.blur.max(0.05), f32::max)
                    } else {
                        cfg.blur.max(0.05)
                    };
                    1.0 - (blur / from).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                if blur > 0.05 {
                    // `filter: blur()` on the whole line: its text, romanization and translation.
                    let r = (blur * 2.0).round() / 2.0;
                    // What the image shows besides the radius and scale `blurred_line` checks:
                    // the line's wrap and text size. The fade is applied when the image is
                    // drawn, never baked into it — Sonora's way — so a line dimming or
                    // sharpening keeps its picture instead of being blurred again per step.
                    let line_key = (hash((f.key, ppp.to_bits())), i);
                    // What goes in the image is only gathered when it has to be made.
                    let made = self.glow.cached_line(&ctx, line_key, r, scale).or_else(|| {
                        let deco_words: Vec<(&Word, f32)> = b
                            .decos
                            .iter()
                            .flat_map(|d| match &d.body {
                                DecoBody::Timed { words, .. } => words.iter().map(|w| (w, 1.0)).collect::<Vec<_>>(),
                                DecoBody::Text(..) => vec![],
                            })
                            .collect();
                        let texts: Vec<(Arc<Galley>, Pos2, f32)> = b
                            .decos
                            .iter()
                            .filter_map(|d| match &d.body {
                                DecoBody::Text(text, font) => {
                                    let g = ctx.fonts_mut(|fv| fv.layout(text.clone(), font.clone(), Color32::WHITE, d.rect.width() + 1.0));
                                    let pad = if d.pill { vec2(cfg.rem() * 0.75 + 1.0, cfg.rem() * 0.25 + 1.0) } else { Vec2::ZERO };
                                    Some((g, d.rect.min + pad, 0.6))
                                }
                                DecoBody::Timed { .. } => None,
                            })
                            .collect();
                        let words: Vec<(&Word, f32)> = b.words.iter().map(|w| (w, if w.bg { 0.78 } else { 1.0 })).chain(deco_words).collect();
                        // The romanization pill is part of the line, so it's blurred with it.
                        let pills: Vec<(Rect, f32, f32)> = b.decos.iter().filter(|d| d.pill).map(|d| (d.rect, cfg.rem(), 1.0)).collect();
                        self.glow.blurred_line(&ctx, line_key, r, &words, &texts, &pills, scale, atlas, ppp)
                    });
                    if let Some((tex, rr, uv)) = made {
                        // Rendered at the line's scale; snapped so it lands 1:1 on screen pixels.
                        let to = xf.rect(rr);
                        let snapped = (to.min.to_vec2() * ppp).round() / ppp;
                        painter.image(tex, to.translate(snapped - to.min.to_vec2()), uv, theme::with_alpha(cfg.ink.unwrap_or(Color32::WHITE), dim * opacity * (1.0 - sharp)));
                    }
                    animating |= st.exit.is_some();
                }
                if sharp > 0.0 {
                    let opacity = opacity * sharp;
                    let lit = LitState::new(&cfg, st, t, f.now, sung_now || st.selected);
                    paint_words(&painter, &cfg, &b.words, &b.groups, &xf, &lit, dim, opacity, atlas, &mut glow_work, &mut self.glyphs, (f.key, i, 0));
                    for (k, d) in b.decos.iter().enumerate() {
                        let dxf = xf;
                        let a = opacity;
                        if d.pill {
                            let r = dxf.rect(d.rect);
                            let radius = (cfg.rem() * scale).min(255.0) as u8;
                            painter.rect(r, radius, theme::with_alpha(Color32::WHITE, 0.05 * a * fade), egui::Stroke::new(1.0, theme::with_alpha(Color32::WHITE, 0.1 * a * fade)), egui::StrokeKind::Inside);
                        }
                        match &d.body {
                            DecoBody::Timed { words, groups } => {
                                paint_words(&painter, &cfg, words, groups, &dxf, &lit, dim, a, atlas, &mut glow_work, &mut self.glyphs, (f.key, i, k as u32 + 1));
                            }
                            DecoBody::Text(text, font) => {
                                let wrap = d.rect.width() + 1.0;
                                let g = ctx.fonts_mut(|fv| fv.layout(text.clone(), font.clone(), Color32::WHITE, wrap));
                                let pad = if d.pill { vec2(cfg.rem() * 0.75 + 1.0, cfg.rem() * 0.25 + 1.0) } else { Vec2::ZERO };
                                paint_galley(&painter, &g, d.rect.min + pad, &dxf, theme::with_alpha(Color32::WHITE, text_alpha * a), atlas);
                            }
                        }
                    }
                }
            }
            // Click a line to seek to it (the extension seeks to the line's time).
            let hit = block_rect.intersect(rect);
            if hit.is_positive() {
                let resp = ui.interact(hit, ui.id().with(("lyr-line", f.key, i)), egui::Sense::click());
                if resp.clicked() && f.lyrics.sync != Sync::None {
                    seek = Some(f.lyrics.lines[li].start as f64 / 1000.0);
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
        }
        // Glows (drop-shadows of the lit text) were queued while painting; draw them under
        // the lit text they belong to by inserting at the recorded positions.
        let atlas = ctx.fonts(|fv| fv.font_image_size());
        self.glow.finish(&ctx, &painter, glow_work, atlas, ppp);
        fade_edges(&ctx, painter.layer_id(), first_shape, rect, cfg.size);
        // Once the last line is sung, the credits block is what the one-line mini view
        // should open to: otherwise the songwriters are clipped.
        if credits_focused && let Some(c) = credits {
            active_h = layout.blocks[c].height;
        }
        // Everything that follows the song's time (the sweep, glows, letter waves, a line's
        // scale-in, the instrumental note) only moves while it plays; paused, the frame is
        // the same until a wall-clock transition (exits, scrolls, fades) or input.
        if f.playing {
            animating = true;
        }
        Out { seek, animating, user_scrolling: user, active_h }
    }
    fn relayout(&mut self, ui: &mut egui::Ui, cfg: &Cfg, f: &Frame, key: u64, rect: Rect) {
        let width = rect.width() - cfg.pad.0 - cfg.pad.1;
        let lyrics = f.lyrics;
        let mut blocks: Vec<Block> = ui.ctx().fonts_mut(|fonts| {
            lyrics
                .lines
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    let agent = if l.instrumental { nearest_agent(lyrics, i) } else { l.agent.clone() };
                    let roman = f.roman.get(i).and_then(|r| r.as_ref()).map(|r| match r {
                        Roman::Timed(p, t) => Roman::Timed(p, t),
                        Roman::Text(t) => Roman::Text(t),
                    });
                    let trans = f.trans.get(i).copied().flatten();
                    build_block(fonts, cfg, l, i, width, roman, trans, agent.as_deref())
                })
                .collect()
        });
        if !lyrics.songwriters.is_empty() || f.lyrics.unison.is_some() {
            let names = &lyrics.songwriters;
            let text = match names.len() {
                0 => String::new(),
                1 => format!("Written by {}", names[0]),
                n => format!("Written by {} & {}", names[..n - 1].join(", "), names[n - 1]),
            };
            let font = theme::regular((cfg.size * 0.4).max(12.0));
            let wrap = width - cfg.size * 0.5;
            let align = if cfg.centered { Align::Center } else { Align::Left };
            let h = ui.ctx().fonts_mut(|fv| {
                let writers = if text.is_empty() { 0.0 } else { fv.layout(text.clone(), font.clone(), Color32::WHITE, wrap).size().y };
                writers + f.lyrics.unison.as_ref().map_or(0.0, |c| credit_gap(&text, &font) + unison_credit(fv, c, &font, wrap, align).1)
            });
            blocks.push(Block {
                line: None,
                start: 0.0,
                dur: 0.0,
                instrumental: false,
                align,
                top: 0.0,
                height: h + cfg.padding * 2.0,
                words: vec![],
                groups: vec![],
                decos: vec![],
                credits: Some((text, font)),
                unison: f.lyrics.unison.clone(),
                atlas_gen: 0,
            });
        }
        let mut y = 0.0;
        let atlas_gen = self.atlas_gen;
        for b in &mut blocks {
            b.top = y;
            b.atlas_gen = atlas_gen;
            y += b.height;
        }
        let view_h = rect.height();
        // `computeScrollPadding`
        let first_h = blocks.first().map_or(0.0, |b| b.height);
        let pad_top = (view_h * cfg.target_ratio - first_h / 2.0).max(0.0);
        let last_centre = blocks.iter().rev().find(|b| b.line.is_some()).map(|b| b.top + b.height / 2.0);
        let last_h = blocks.iter().rev().find(|b| b.line.is_some()).map_or(0.0, |b| b.height);
        let content = y;
        let trailing = blocks.last().filter(|b| b.credits.is_some()).map_or(0.0, |b| b.height) + last_h / 2.0;
        let want = last_centre.map_or(view_h, |c| c + view_h * (1.0 - cfg.target_ratio));
        let pad_bottom = (want - content).max(view_h - content).max(view_h * (1.0 - cfg.target_ratio) - trailing).max(0.0);
        let richsync = lyrics.sync == Sync::Word;
        let same_song = self.layout.as_ref().is_some_and(|l| l.blocks.len() == blocks.len() && self.states.len() == blocks.len() && l.richsync == richsync && same_lines(l, &blocks));
        if same_song {
            // Decorations arrived (or the window resized): lines slide to their new places.
            let old = self.layout.as_ref().unwrap();
            let now = ui.input(|i| i.time);
            self.shifts.resize_with(blocks.len(), Vec::new);
            for (i, b) in blocks.iter().enumerate() {
                let delta = (old.pad_top + old.blocks[i].top) - (pad_top + b.top);
                if delta.abs() > 0.5 && (old.width - width).abs() < 1.0 {
                    self.shifts[i].push(Shift { start: now, delta });
                }
            }
        } else {
            let glow = std::mem::take(&mut self.glow);
            *self = Self { glow, atlas_gen, ..Default::default() };
            self.states = vec![LineState::default(); blocks.len()];
            self.shifts = vec![Vec::new(); blocks.len()];
        }
        self.layout = Some(Layout { key, width, blocks, pad_top, content_h: pad_top + content + pad_bottom, richsync });
    }
}
// -------------------------------------------------------------- light renderer
/// Space between the songwriters and Unison's credit under them.
pub(super) fn credit_gap(writers: &str, font: &FontId) -> f32 {
    if writers.is_empty() { 0.0 } else { font.size * 0.4 }
}
/// Unison's credit, a footnote to the songwriters: smaller and lighter than them.
pub(super) fn unison_font(writers: &FontId) -> FontId {
    theme::regular((writers.size * 0.7).max(11.0))
}
/// How much dimmer Unison's credit is than the songwriters, till a link in it is hovered.
pub(super) const UNISON_DIM: f32 = 0.6;
/// Unison's credit in its parts, each with its link: "Lyrics from Unison", linked to the
/// song's page there, and who submitted them, linked to theirs. What every view of it shows.
pub fn unison_parts(c: &UnisonCredit) -> Vec<(String, Option<String>)> {
    let mut parts = vec![("Lyrics from Unison".to_owned(), Some(c.song_url()))];
    if let Some((name, key)) = &c.submitter {
        parts.push((" · ".to_owned(), None));
        parts.push((format!("submitted by {name}"), Some(UnisonCredit::submitter_url(key))));
    }
    parts
}
/// A piece of Unison's credit: its galley, place and link.
pub(super) type CreditPart = (std::sync::Arc<Galley>, Pos2, Option<String>);
/// Unison's credit, its parts laid out within `wrap` (one row when they fit, else a row
/// each), set to `align` as the songwriters' block: each with its place and link, and the
/// height.
pub(super) fn unison_credit(fonts: &mut FontsView<'_>, c: &UnisonCredit, font: &FontId, wrap: f32, align: Align) -> (Vec<CreditPart>, f32) {
    let font = unison_font(font);
    let parts: Vec<_> = unison_parts(c).into_iter().map(|(t, url)| (fonts.layout(t, font.clone(), Color32::WHITE, wrap), url)).collect();
    let rows = if parts.iter().map(|(g, _)| g.size().x).sum::<f32>() <= wrap { vec![parts] } else { parts.into_iter().filter(|(_, url)| url.is_some()).map(|p| vec![p]).collect() };
    let (mut out, mut y) = (Vec::new(), 0.0);
    for row in rows {
        let w: f32 = row.iter().map(|(g, _)| g.size().x).sum();
        let mut x = match align {
            Align::Left => 0.0,
            Align::Center => (wrap - w).max(0.0) * 0.5,
            Align::Right => (wrap - w).max(0.0),
        };
        let h = row.iter().map(|(g, _)| g.size().y).fold(0.0, f32::max);
        for (g, url) in row {
            let gw = g.size().x;
            out.push((g, pos2(x, y), url));
            x += gw;
        }
        y += h;
    }
    (out, y)
}
/// Unison's credit's parts, hovered and opened, in either renderer: `at` maps a part's
/// place to where it paints, `rect_of` the same place to the rect it interacts as.
pub(super) fn unison_links(ui: &mut egui::Ui, key: u64, ink: Color32, a: f32, parts: &[CreditPart], at: impl Fn(Pos2) -> Pos2, rect_of: impl Fn(Pos2, Vec2) -> Rect, paint: impl Fn(&std::sync::Arc<Galley>, Pos2, Color32)) {
    let color = theme::with_alpha(ink, a);
    for (n, (g, p, url)) in parts.iter().enumerate() {
        let pos = at(*p);
        let dim = theme::with_alpha(ink, a * UNISON_DIM);
        let r = rect_of(pos, g.size());
        let Some(url) = url.as_ref().filter(|_| r.is_positive()) else {
            paint(g, pos, dim);
            continue;
        };
        let resp = ui.interact(r, ui.id().with(("lyr-unison", key, n)), egui::Sense::click());
        // Announced as the link it is.
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, g.text()));
        paint(g, pos, if resp.hovered() { color } else { dim });
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    }
}
/// The light renderer's sweep over one word: the full renderer's per-glyph gradient as
/// at most three clipped draws of the same galley — solid up to the edge, then the ramp
/// in two steps. Sonora clips a plain overlay the same way; a clip is O(1) where
/// meshing every glyph was the frame's work.

#[cfg(test)]
mod tests;
