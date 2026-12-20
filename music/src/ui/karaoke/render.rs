use super::*;

pub(super) fn light_sweep(painter: &egui::Painter, w: &Word, at: Pos2, look: &WordLook, color: Color32, view: Rect) {
    let (left, right) = (at.x, at.x + w.w);
    // Where the gradient's 1 and its 0 sit across the word (lit_gradient's word mode).
    let (full, zero) = if w.rtl {
        (right - w.w * look.start, right - w.w * look.end - 1.0)
    } else {
        (left + w.w * look.start, left + w.w * look.end + 1.0)
    };
    // Nothing lit yet, or the ramp hasn't reached the word.
    if w.rtl && zero >= right || !w.rtl && zero <= left {
        return;
    }
    let slice = |x0: f32, x1: f32, k: f32| {
        let (x0, x1) = (x0.max(left).min(right), x1.max(left).min(right));
        if x1 <= x0 {
            return;
        }
        let clip = Rect::from_min_max(pos2(x0, view.top()), pos2(x1, view.bottom()));
        painter.with_clip_rect(clip).galley_with_override_text_color(at, w.galley.clone(), theme::with_alpha(color, k));
    };
    let mid = (full + zero) * 0.5;
    if w.rtl {
        // Lit from the right: the ramp climbs towards `full`, solid beyond it.
        slice(zero, mid, 0.25);
        slice(mid, full, 0.75);
        slice(full, right, 1.0);
    } else {
        slice(left, full, 1.0);
        slice(full, mid, 0.75);
        slice(mid, zero, 0.25);
    }
}

/// The light renderer (Settings › Appearance › Lyrics renderer): Sonora's lyrics over
/// this app's layout — whole words drawn as they were laid out, the sweep a clip over
/// the line being sung, the scroll one eased offset, and a line's blur a stepped,
/// cached picture. Nothing is done per glyph: no letter waves, no wobble, no line
/// swell, no word glows — a frame costs a fraction of the full renderer's, for much
/// the same look. A theme's own line rules (its CSS) are the full renderer's to honour.
pub(super) fn refresh_block_galleys(ctx: &egui::Context, b: &mut Block, atlas_gen: u64) {
    if b.atlas_gen == atlas_gen {
        return;
    }
    ctx.fonts_mut(|fonts| {
        for w in &mut b.words {
            w.galley = layout_word(fonts, &w.text, &w.font);
        }
        for d in &mut b.decos {
            if let DecoBody::Timed { words, .. } = &mut d.body {
                for w in words {
                    w.galley = layout_word(fonts, &w.text, &w.font);
                }
            }
        }
    });
    b.atlas_gen = atlas_gen;
}

#[allow(clippy::too_many_arguments)]
pub(super) fn light_paint(
    ui: &mut egui::Ui,
    f: &Frame,
    cfg: &Cfg,
    layout: &mut Layout,
    states: &[LineState],
    glow: &mut Glow,
    scroll: &Trans,
    t: f64,
    active_line: Option<usize>,
    credits_focused: bool,
    user: bool,
    atlas_gen: u64,
) -> (Option<f64>, bool) {
    let ctx = ui.ctx().clone();
    let rect = f.rect;
    let painter = ui.painter_at(rect);
    let first_shape = ctx.graphics(|g| g.get(painter.layer_id()).map_or(ShapeIdx(0), |l| l.next_idx()));
    let origin_y = rect.top() - scroll.value(f.now) + layout.pad_top;
    let x0 = rect.left() + cfg.pad.0;
    let line_w = rect.width() - cfg.pad.0 - cfg.pad.1;
    let ppp = ctx.pixels_per_point();
    let reveal = theme::anim_bool(&ctx, "lyr-reveal", user, 0.3);
    let mut seek = None;
    let mut animating = false;

    for (i, b) in layout.blocks.iter_mut().enumerate() {
        let top = origin_y + b.top;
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
            let ink = cfg.ink.unwrap_or(Color32::WHITE);
            let color = theme::with_alpha(ink, a);
            let wrap = line_w - cfg.size * 0.5;
            let mut y = content.y + cfg.padding;
            if !text.is_empty() {
                let g = ctx.fonts_mut(|fv| fv.layout(text.clone(), font.clone(), ink, wrap));
                let h = g.size().y;
                painter.galley_with_override_text_color(pos2(content.x, y), g, color);
                y += h + credit_gap(text, font);
            }
            if let Some(c) = &b.unison {
                let parts = ctx.fonts_mut(|fv| unison_credit(fv, c, font, wrap, b.align)).0;
                unison_links(ui, f.key, ink, a, &parts, |p| pos2(content.x + p.x, y + p.y), Rect::from_min_size, |g, at, col| painter.galley_with_override_text_color(at, g.clone(), col));
            }
            continue;
        }
        let li = b.line.unwrap();
        let st = states[i];
        let sung_now = st.selected && t >= b.start;
        animating |= st.exit.is_some();

        // The preset's own dimming, by distance from the line being sung.
        let rel = active_line.map_or(1, |a| i as isize - a as isize);
        let past = rel < 0;
        let dist = rel.unsigned_abs() as f32;
        let upcoming = (cfg.upcoming_alpha - dist.min(6.0) * cfg.falloff).max(cfg.min_alpha.min(cfg.upcoming_alpha));
        let dim = if sung_now || rel == 0 {
            cfg.inactive_alpha
        } else if past {
            lerp(cfg.past_alpha.unwrap_or(upcoming), upcoming, reveal)
        } else {
            upcoming
        };
        let dim = theme::anim(&ctx, ("lyr-dim", f.key, i), dim, 0.3);

        if b.instrumental {
            // No per-line transform here: the identity maps content coordinates
            // straight onto the screen.
            let xf = Xf { origin: pos2(0.0, 0.0), scale: 1.0, content };
            paint_instrumental(&painter, cfg, b, &xf, t, line_w - cfg.size * 0.5);
        } else {
            // Sonora's haze: the blur is stepped, never animated — a line holds its
            // picture and snaps to the next radius, so each blurs once per distance
            // it's shown at, not once per frame of a fade.
            let blur_on = match cfg.blur_scope {
                BlurScope::All => true,
                BlurScope::Past => past,
                BlurScope::Upcoming => !past || reveal > 0.0,
            };
            let target = if cfg.blur > 0.0 && blur_on && !sung_now && rel != 0 { (cfg.blur * (1.0 + 0.35 * (dist - 1.0).clamp(0.0, 3.0))).min(9.0) } else { 0.0 };
            let r = (target * 2.0).round() / 2.0;
            if r >= 0.75 {
                let line_key = (hash((f.key, ppp.to_bits())), i);
                let made = glow.cached_line(&ctx, line_key, r, 1.0).or_else(|| {
                    let deco_words: Vec<(&Word, f32)> = b.decos.iter().flat_map(|d| match &d.body {
                        DecoBody::Timed { words, .. } => words.iter().map(|w| (w, 1.0)).collect::<Vec<_>>(),
                        DecoBody::Text(..) => vec![],
                    }).collect();
                    let texts: Vec<(std::sync::Arc<Galley>, Pos2, f32)> = b.decos.iter().filter_map(|d| match &d.body {
                        DecoBody::Text(text, font) => {
                            let g = ctx.fonts_mut(|fv| fv.layout(text.clone(), font.clone(), Color32::WHITE, d.rect.width() + 1.0));
                            let pad = if d.pill { vec2(cfg.rem() * 0.75 + 1.0, cfg.rem() * 0.25 + 1.0) } else { Vec2::ZERO };
                            Some((g, d.rect.min + pad, 0.6))
                        }
                        DecoBody::Timed { .. } => None,
                    }).collect();
                    let words: Vec<(&Word, f32)> = b.words.iter().map(|w| (w, if w.bg { 0.78 } else { 1.0 })).chain(deco_words).collect();
                    let pills: Vec<(Rect, f32, f32)> = b.decos.iter().filter(|d| d.pill).map(|d| (d.rect, cfg.rem(), 1.0)).collect();
                    glow.blurred_line(&ctx, line_key, r, &words, &texts, &pills, 1.0, atlas, ppp)
                });
                if let Some((tex, rr, uv)) = made {
                    // Snapped so it lands 1:1 on screen pixels.
                    let to = rr.translate(content.to_vec2());
                    let snapped = (to.min.to_vec2() * ppp).round() / ppp;
                    painter.image(tex, to.translate(snapped - to.min.to_vec2()), uv, theme::with_alpha(Color32::WHITE, dim));
                }
            } else {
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
                let lit = LitState::new(cfg, st, t, f.now, sung_now || st.selected);
                let word = |w: &Word| {
                    let at = content + w.pos.to_vec2();
                    let a = dim * if w.bg { 0.78 } else { 1.0 };
                    if a > 0.004 {
                        painter.galley_with_override_text_color(at, w.galley.clone(), theme::with_alpha(Color32::WHITE, a));
                    }
                    let look = word_look(w, &lit, cfg);
                    if look.opacity > 0.0 && look.end > 0.0 {
                        light_sweep(&painter, w, at, &look, theme::with_alpha(cfg.active, look.opacity), rect);
                    }
                };
                for w in &b.words {
                    word(w);
                }
                for d in &b.decos {
                    if d.pill {
                        let pr = Rect::from_min_size(content + d.rect.min.to_vec2(), d.rect.size());
                        let radius = cfg.rem().min(255.0) as u8;
                        painter.rect(pr, radius, theme::with_alpha(Color32::WHITE, 0.05 * fade), egui::Stroke::new(1.0, theme::with_alpha(Color32::WHITE, 0.1 * fade)), egui::StrokeKind::Inside);
                    }
                    match &d.body {
                        DecoBody::Timed { words, .. } => {
                            for w in words {
                                word(w);
                            }
                        }
                        DecoBody::Text(text, font) => {
                            let g = ctx.fonts_mut(|fv| fv.layout(text.clone(), font.clone(), Color32::WHITE, d.rect.width() + 1.0));
                            let pad = if d.pill { vec2(cfg.rem() * 0.75 + 1.0, cfg.rem() * 0.25 + 1.0) } else { Vec2::ZERO };
                            painter.galley_with_override_text_color(content + (d.rect.min + pad).to_vec2(), g, theme::with_alpha(Color32::WHITE, text_alpha));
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
    fade_edges(&ctx, painter.layer_id(), first_shape, rect, cfg.size);
    (seek, animating)
}

pub(super) fn same_lines(l: &Layout, blocks: &[Block]) -> bool {
    l.blocks.iter().zip(blocks).all(|(a, b)| a.line == b.line && a.start == b.start && a.words.len() == b.words.len())
}

/// `findNearestAgent`: an instrumental break takes the side of the singer nearest it.
pub(super) fn nearest_agent(l: &Lyrics, i: usize) -> Option<String> {
    l.lines[i + 1..].iter().chain(l.lines[..i].iter().rev()).find(|x| !x.instrumental && x.agent.is_some()).and_then(|x| x.agent.clone())
}

pub(super) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Duration of one line's part in a scroll, by its distance from the active line
/// (`LINE_SCROLL_AFTER_FUNCTION` and the `above` variant).
pub(super) fn scroll_duration(rel: isize, delta: f32) -> f64 {
    let up = delta < 0.0;
    let above = (rel < 0 && !up) || (rel > 0 && up);
    let i = rel.unsigned_abs() as f64;
    if above { (750.0 + i.min(6.0) * 20.0) / 1000.0 } else { (750.0 + (i + 2.0).ln() * 80.0 + (i + 1.0) * 20.0) / 1000.0 }
}

pub(super) fn transform_origin(block: Rect, align: Align, content_left: f32) -> Pos2 {
    match align {
        Align::Left => pos2(block.left(), block.center().y),
        Align::Right => pos2(block.right(), block.center().y),
        Align::Center => pos2(block.center().x.max(content_left), block.center().y),
    }
}

/// The line's transform: content-relative positions → screen, scaled about `origin`.
#[derive(Clone, Copy)]
pub(super) struct Xf {
    pub(super) origin: Pos2,
    pub(super) scale: f32,
    pub(super) content: Pos2,
}

impl Xf {
    pub(super) fn point(&self, p: Pos2) -> Pos2 {
        let s = self.content + p.to_vec2();
        self.origin + (s - self.origin) * self.scale
    }
    pub(super) fn rect(&self, r: Rect) -> Rect {
        Rect::from_min_max(self.point(r.min), self.point(r.max))
    }
}

/// Lines fade out over the top and bottom edges of the view instead of being cut off
/// there. Geometry crossing an edge zone is sliced into thin horizontal bands, each
/// dimmed by its own height, so the fade is smooth and reaches zero exactly at the edge
/// (per-vertex alpha alone interpolates across a glyph and leaves a visible cut).
pub(super) fn fade_edges(ctx: &egui::Context, layer: egui::LayerId, from: ShapeIdx, rect: Rect, size: f32) {
    let zone = (size * 1.6).min(rect.height() * 0.15).max(1.0);
    let edge = EdgeFade { rect, zone };
    ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        for i in from.0..list.next_idx().0 {
            list.mutate_shape(ShapeIdx(i), |c| edge.shape(&mut c.shape));
        }
    });
}

pub(super) struct EdgeFade {
    pub(super) rect: Rect,
    pub(super) zone: f32,
}

impl EdgeFade {
    pub(super) fn k(&self, y: f32) -> f32 {
        let s = |d: f32| {
            let x = (d / self.zone).clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x)
        };
        s(y - self.rect.top()) * s(self.rect.bottom() - y)
    }

    pub(super) fn shape(&self, shape: &mut Shape) {
        match shape {
            Shape::Mesh(m) => {
                let (top, bottom) = (self.rect.top() + self.zone, self.rect.bottom() - self.zone);
                if m.vertices.iter().any(|v| v.pos.y < top || v.pos.y > bottom) {
                    *m = Arc::new(self.mesh(m));
                }
            }
            Shape::Rect(r) => {
                let f = self.k(r.rect.center().y);
                r.fill = r.fill.gamma_multiply(f);
                r.stroke.color = r.stroke.color.gamma_multiply(f);
            }
            Shape::Text(t) => t.opacity_factor *= self.k(t.pos.y + t.galley.size().y / 2.0),
            Shape::Vec(v) => v.iter_mut().for_each(|s| self.shape(s)),
            _ => {}
        }
    }

    pub(super) fn mesh(&self, m: &Mesh) -> Mesh {
        use egui::epaint::Vertex;
        const BAND: f32 = 2.0;
        let (r, z) = (self.rect, self.zone);
        let mut cuts = Vec::new();
        for (a, b) in [(r.top(), r.top() + z), (r.bottom() - z, r.bottom())] {
            let n = ((b - a) / BAND).ceil().max(1.0) as usize;
            cuts.extend((0..=n).map(|i| a + (b - a) * i as f32 / n as f32));
        }
        let lerp = |a: &Vertex, b: &Vertex, t: f32| Vertex {
            pos: a.pos + (b.pos - a.pos) * t,
            uv: a.uv + (b.uv - a.uv) * t,
            color: a.color.lerp_to_gamma(b.color, t),
        };
        // The part of a polygon on one side of a horizontal line.
        let clip = |poly: &[Vertex], y: f32, keep_below: bool| -> Vec<Vertex> {
            let inside = |v: &Vertex| if keep_below { v.pos.y >= y } else { v.pos.y <= y };
            let mut out = Vec::with_capacity(poly.len() + 2);
            for i in 0..poly.len() {
                let (a, b) = (&poly[i], &poly[(i + 1) % poly.len()]);
                if inside(a) {
                    out.push(*a);
                }
                if inside(a) != inside(b) {
                    out.push(lerp(a, b, (y - a.pos.y) / (b.pos.y - a.pos.y)));
                }
            }
            out
        };
        let mut out = Mesh::with_texture(m.texture_id);
        for tri in m.indices.as_chunks::<3>().0 {
            let poly = [m.vertices[tri[0] as usize], m.vertices[tri[1] as usize], m.vertices[tri[2] as usize]];
            let lo = poly.iter().map(|v| v.pos.y).fold(f32::INFINITY, f32::min);
            let hi = poly.iter().map(|v| v.pos.y).fold(f32::NEG_INFINITY, f32::max);
            if hi <= r.top() || lo >= r.bottom() {
                continue;
            }
            let mut ys: Vec<f32> = cuts.iter().copied().filter(|&y| y > lo && y < hi).collect();
            ys.insert(0, lo.max(r.top()));
            ys.push(hi.min(r.bottom()));
            for w in ys.windows(2) {
                let piece = clip(&clip(&poly, w[0], true), w[1], false);
                if piece.len() < 3 {
                    continue;
                }
                let base = out.vertices.len() as u32;
                out.vertices.extend(piece.iter().map(|v| Vertex { color: v.color.gamma_multiply(self.k(v.pos.y)), ..*v }));
                for i in 1..piece.len() as u32 - 1 {
                    out.indices.extend([base, base + i, base + i + 1]);
                }
            }
        }
        out
    }
}

/// A laid-out galley drawn through a line transform, as glyph quads on the font texture.
pub(super) fn paint_galley(painter: &egui::Painter, g: &Galley, at: Pos2, xf: &Xf, color: Color32, atlas: [usize; 2]) {
    let mut mesh = Mesh::with_texture(TextureId::default());
    let none: [f32; 0] = [];
    for row in &g.rows {
        for gl in &row.row.glyphs {
            let uv = gl.uv_rect;
            if uv.is_nothing() {
                continue;
            }
            let r = Rect::from_min_size(at + row.pos.to_vec2() + gl.pos.to_vec2() + uv.offset, uv.size);
            let uvr = Rect::from_min_max(
                pos2(uv.min[0] as f32 / atlas[0] as f32, uv.min[1] as f32 / atlas[1] as f32),
                pos2(uv.max[0] as f32 / atlas[0] as f32, uv.max[1] as f32 / atlas[1] as f32),
            );
            push_quad(&mut mesh, xf.rect(r), uvr, color, &|_| 1.0, &none);
        }
    }
    painter.add(Shape::mesh(mesh));
}

// ------------------------------------------------------------------ words

/// Where a line's highlight animations are this frame.
pub(super) struct LitState {
    /// Line still running its animations (song time drives them).
    pub(super) live: bool,
    /// Exit: wall time since it started, and the song time it happened at.
    pub(super) exit: Option<(f32, f64)>,
    pub(super) t: f64,
    pub(super) fill: Fill,
}

impl LitState {
    pub(super) fn new(cfg: &Cfg, st: LineState, t: f64, now: f64, live: bool) -> Self {
        Self { live: live && st.exit.is_none(), exit: st.exit.map(|e| ((now - e) as f32, st.exit_t)), t, fill: cfg.fill }
    }
}

/// What a word looks like this frame.
pub(super) struct WordLook {
    /// Lit layer opacity.
    pub(super) opacity: f32,
    /// Gradient start/end, as fractions of the word (or letter-index space).
    pub(super) start: f32,
    pub(super) end: f32,
    /// Glow radius in points (0 = none).
    pub(super) glow: f32,
    /// Alpha of this word's `--blyrics-glow-color`.
    pub(super) glow_alpha: f32,
}

pub(super) fn word_look(w: &Word, lit: &LitState, cfg: &Cfg) -> WordLook {
    // am-lyrics' held-word glow: how intensive it gets rides on how long the word is
    // sung — no glow for words under a second, all the way in at `LONG_WORD` — between
    // the look's own glow alpha and its held-word one (`0.45 × clamp((d − 1)/0.5, 0, 1)`
    // there; here the preset's two alphas take those places).
    let glow_alpha = lerp(cfg.glow_alpha, cfg.long_glow_alpha, w.held);
    let none = WordLook { opacity: 0.0, start: SWIPE_START.0, end: SWIPE_END.0, glow: 0.0, glow_alpha };
    let full = |opacity: f32| WordLook { opacity, start: SWIPE_START.1, end: SWIPE_END.1, glow: 0.0, glow_alpha };
    if let Some((since, exit_t)) = lit.exit {
        // Words already sung fade back over 0.5 s; the rest were reset.
        if exit_t < w.start {
            return none;
        }
        return full(1.0 - EASE.at(since / FADE_OUT as f32));
    }
    if !lit.live {
        return none;
    }
    let e = lit.t - w.start;
    if e < 0.0 {
        return none;
    }
    // `resolveLineGlowSuppression`: a glow colour too faint to see isn't animated at all.
    // A held word's glow reaches further out as well as harder: the radius rides `held`
    // up by two fifths (a little more under the listener's intensive glow), so the
    // deep-hold words read as the intensive glow they are.
    let glow_rem = if glow_alpha < GLOW_INVISIBLE { 0.0 } else { cfg.glow_rem * cfg.rem() * (1.0 + (0.4 + 0.6 * cfg.glow_boost) * w.held) };
    match lit.fill {
        Fill::Line | Fill::Word => {
            // Word: a colour flip with a short transition (`data-word-state`);
            // Line: the line-synced fade.
            let d = if lit.fill == Fill::Word { 0.18 } else { FADE_IN };
            let p = EASE.at((e / d) as f32);
            WordLook { glow: glow_radius(e, GLOW_MIN, glow_rem), ..full(p) }
        }
        Fill::Sweep if w.line_synced => {
            let p = EASE.at((e / FADE_IN) as f32);
            WordLook { glow: glow_radius(e, GLOW_MIN, glow_rem), ..full(p) }
        }
        Fill::Sweep => {
            let d = w.dur.max(0.0);
            let sd = d * SWIPE_DURATION;
            let p = if sd <= 0.0 { 1.0 } else { ((e + d * SWIPE_LEAD) / sd).clamp(0.0, 1.0) as f32 };
            WordLook {
                opacity: 1.0,
                start: lerp(SWIPE_START.0, SWIPE_START.1, p),
                end: lerp(SWIPE_END.0, SWIPE_END.1, p),
                glow: glow_radius(e, (d * GLOW_RATIO).max(GLOW_MIN), glow_rem),
                glow_alpha,
            }
        }
    }
}

/// How far into the held-word glow a word of `dur` seconds is, 0..1: am-lyrics'
/// `clamp((duration − 1) / 0.5, 0, 1)` — nothing under a second sung, all of it at
/// `LONG_WORD` (its ramp is the second to that mark).
pub(super) fn held_word(dur: f64) -> f32 {
    let ramp = (LONG_WORD - 1.0).max(0.001);
    ((dur - 1.0) / ramp).clamp(0.0, 1.0) as f32
}

/// `drop-shadow` radius: 0.8rem → 0 with `ease`, then gone.
pub(super) fn glow_radius(e: f64, dur: f64, from: f32) -> f32 {
    if e < 0.0 || e >= dur {
        return 0.0;
    }
    from * (1.0 - EASE.at((e / dur) as f32))
}

/// `planLetterWave` on the default swipe ramp: (delay, duration) per letter, seconds.
pub(super) fn letter_waves(n: usize, d: f64, float: f64) -> Vec<(f64, f64)> {
    let sd = d * SWIPE_DURATION;
    let lead = d * SWIPE_LEAD;
    let rise = float * LETTER_WAVE_CREST as f64;
    (0..n)
        .map(|i| {
            if sd <= 0.0 {
                return (0.0, float);
            }
            let (sf, st) = (SWIPE_START.0 as f64, SWIPE_START.1 as f64);
            let (ef, et) = (SWIPE_END.0 as f64, SWIPE_END.1 as f64);
            let begin = (sd * (i as f64 / n as f64 - ef) / (et - ef)).clamp(0.0, sd);
            let finish = (sd * ((i + 1) as f64 / n as f64 - sf) / (st - sf)).clamp(0.0, sd);
            let dur = (finish - begin).max(0.001);
            let touched = begin - lead;
            let lit = touched + dur;
            if lit - rise > touched { (touched, (lit - touched) / LETTER_WAVE_CREST as f64) } else { (lit - rise, float) }
        })
        .collect()
}

/// A letter's float this frame: (lift in em, scale). `held` (0..1) is how far into the
/// glow its word is: the deeper the hold, the higher and larger the crest (am-lyrics'
/// `emphasis`, which its long words' letters ride instead of switching on).
pub(super) fn letter_float(e: f64, wave: (f64, f64), held: f32, cfg: &Cfg) -> (f32, f32) {
    let p = (e - wave.0) / wave.1;
    if p < 0.0 {
        return (0.0, 1.0);
    }
    let p = p.min(1.0) as f32;
    let peak = lerp(1.0, cfg.emphasis, held);
    if p < LETTER_WAVE_CREST {
        let k = EASE_IN_OUT.at(p / LETTER_WAVE_CREST);
        (cfg.wave_crest * k, lerp(1.0, peak, k))
    } else {
        let k = EASE_OUT.at((p - LETTER_WAVE_CREST) / (1.0 - LETTER_WAVE_CREST));
        (lerp(cfg.wave_crest, cfg.wave_settle, k), lerp(peak, 1.0, k))
    }
}

/// The group's sideways pop: (translateX in em, scaleX).
pub(super) fn wobble(e: f64) -> (f32, f32) {
    if !(0.0..WOBBLE_DURATION).contains(&e) {
        return (0.0, 1.0);
    }
    let p = EASE.at((e / WOBBLE_DURATION) as f32);
    let peak = (0.05, 1.025);
    if p < 0.125 {
        let k = p / 0.125;
        (peak.0 * k, lerp(1.0, peak.1, k))
    } else if p < 0.75 {
        let k = EASE_IN_OUT.at((p - 0.125) / 0.625);
        (lerp(peak.0, 0.0, k), lerp(peak.1, 1.0, k))
    } else {
        (0.0, 1.0)
    }
}

/// One glyph of a word, positioned for this frame.
pub(crate) struct GlyphQuad {
    pub(super) rect: Rect,
    pub(super) uv: Rect,
    /// Letter index and count, for the letter-space gradient.
    pub(super) letter: usize,
    pub(super) letters: usize,
}

/// A word's glyphs this frame, in content coordinates (before the line transform):
/// letter floats applied, then the group's wobble. Laid out once, at the font's size,
/// and scaled with the line: a second size would put a second copy of every glyph in
/// the shared font atlas, which only ever grows. Appended into `out`, which the caller
/// keeps across words and frames.
pub(super) fn word_glyphs(w: &Word, lit: &LitState, cfg: &Cfg, wob: Option<(f32, f32, f32)>, atlas: [usize; 2], out: &mut Vec<GlyphQuad>) {
    let g = &w.galley;
    let n: usize = g.rows.iter().map(|r| r.row.glyphs.len()).sum();
    let waves = if w.letters && lit.live && lit.exit.is_none() { Some(letter_waves(n, w.dur.max(0.0), cfg.wave_duration)) } else { None };
    let e = lit.t - w.start;
    let em = w.font.size;
    let mut k = 0;
    for row in &g.rows {
        for gl in &row.row.glyphs {
            let idx = k;
            k += 1;
            let uv = gl.uv_rect;
            if uv.is_nothing() {
                continue;
            }
            let mut r = Rect::from_min_size(w.pos + row.pos.to_vec2() + gl.pos.to_vec2() + uv.offset, uv.size);
            if let Some(waves) = &waves {
                let (lift, s) = letter_float(e, waves[idx], w.held, cfg);
                // Letters scale about their own centre (`.blyrics--letter` box).
                let c = pos2(w.pos.x + row.pos.x + gl.pos.x + gl.advance_width * 0.5, r.center().y);
                r = Rect::from_min_max(c + (r.min - c) * s, c + (r.max - c) * s).translate(vec2(0.0, -lift * em));
            }
            if let Some((cx, tx, sx)) = wob {
                let f = |x: f32| cx + (x - cx) * sx + tx;
                r = Rect::from_x_y_ranges(f(r.left())..=f(r.right()), r.y_range());
            }
            let uvr = Rect::from_min_max(
                pos2(uv.min[0] as f32 / atlas[0] as f32, uv.min[1] as f32 / atlas[1] as f32),
                pos2(uv.max[0] as f32 / atlas[0] as f32, uv.max[1] as f32 / atlas[1] as f32),
            );
            out.push(GlyphQuad { rect: r, uv: uvr, letter: idx, letters: n });
        }
    }
}

/// Draw a glyph quad, alpha following the lit gradient: 1 left of `a`, 0 right of `b`
/// (screen x), linear between, so the soft edge is exact and never a box.
pub(super) fn push_quad(mesh: &mut Mesh, r: Rect, uv: Rect, color: Color32, alpha: &dyn Fn(f32) -> f32, cuts: &[f32]) {
    // The two ends and at most the two cuts, on the stack: this runs per glyph of every
    // word, and a Vec per call was the lyrics' busiest allocation.
    let mut xs = [r.left(), 0.0, 0.0, r.right()];
    let mut n = 1;
    for &c in cuts {
        if c > r.left() && c < r.right() {
            xs[n] = c;
            n += 1;
        }
    }
    xs[n] = r.right();
    n += 1;
    for s in 0..n - 1 {
        let (x0, x1) = (xs[s], xs[s + 1]);
        if x1 - x0 <= 0.0 {
            continue;
        }
        let (a0, a1) = (alpha(x0), alpha(x1));
        if a0 <= 0.0 && a1 <= 0.0 {
            continue;
        }
        let u = |x: f32| uv.left() + (x - r.left()) / r.width().max(1e-6) * uv.width();
        let base = mesh.vertices.len() as u32;
        let c = |a: f32| theme::with_alpha(color, a);
        mesh.vertices.push(Vertex { pos: pos2(x0, r.top()), uv: pos2(u(x0), uv.top()), color: c(a0) });
        mesh.vertices.push(Vertex { pos: pos2(x1, r.top()), uv: pos2(u(x1), uv.top()), color: c(a1) });
        mesh.vertices.push(Vertex { pos: pos2(x1, r.bottom()), uv: pos2(u(x1), uv.bottom()), color: c(a1) });
        mesh.vertices.push(Vertex { pos: pos2(x0, r.bottom()), uv: pos2(u(x0), uv.bottom()), color: c(a0) });
        mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

/// The lit gradient over one glyph, in screen x: alpha 1 up to `xs` and 0 from `xe`,
/// linear between (the other way round for a right-to-left word). A value rather than
/// a closure, so a lit word costs nothing to build.
#[derive(Clone, Copy)]
pub(super) struct LitMask {
    pub(super) xs: f32,
    pub(super) xe: f32,
    pub(super) rtl: bool,
}

impl LitMask {
    pub(super) fn at(&self, x: f32) -> f32 {
        if self.rtl {
            if x >= self.xs { 1.0 } else if x <= self.xe { 0.0 } else { 1.0 - (self.xs - x) / (self.xs - self.xe) }
        } else {
            if x <= self.xs { 1.0 } else if x >= self.xe { 0.0 } else { 1.0 - (x - self.xs) / (self.xe - self.xs) }
        }
    }

    /// Where the ramp turns, for slicing the quad.
    pub(super) fn cuts(&self) -> [f32; 2] {
        if self.rtl { [self.xe, self.xs] } else { [self.xs, self.xe] }
    }
}

/// The lit gradient over one glyph. Letter mode follows the per-letter masks (index
/// space); otherwise the word box. `rtl`: the word reads right to left, so it's lit
/// from the right.
pub(super) fn lit_gradient(q: &Rect, letter: usize, letters: usize, word: Rect, look: &WordLook, by_letter: bool, rtl: bool) -> LitMask {
    let (s, e) = (look.start, look.end);
    if rtl && !by_letter {
        return LitMask { xs: word.right() - word.width() * s, xe: word.right() - word.width() * e - 1.0, rtl: true };
    }
    if by_letter {
        let n = letters.max(1) as f32;
        // In letter units across this glyph: X = letter + (x - left) / width.
        let (l, w) = (q.left(), q.width().max(1e-6));
        let i = letter as f32;
        let x_at = |v: f32| l + (v * n - i) * w; // where X/n == v
        LitMask { xs: x_at(s), xe: x_at(e) + 1.0, rtl: false }
    } else {
        LitMask { xs: word.left() + word.width() * s, xe: word.left() + word.width() * e + 1.0, rtl: false }
    }
}

pub(super) fn timed_words(words: &[Word]) -> impl Iterator<Item = &Word> + Clone {
    words.iter().filter(|w| !w.line_synced && !w.bg)
}

pub(super) fn timed_row(words: &[Word], t: f64) -> Option<f32> {
    timed_words(words).filter(|w| w.start <= t).max_by(|a, b| a.start.total_cmp(&b.start)).map(|w| w.pos.y)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_words(
    painter: &egui::Painter,
    cfg: &Cfg,
    words: &[Word],
    groups: &[Group],
    xf: &Xf,
    lit: &LitState,
    dim: f32,
    opacity: f32,
    atlas: [usize; 2],
    glow: &mut Vec<GlowJob>,
    // The words' glyph quads: one scratch for all of them (cleared here, kept across
    // lines and frames by the caller), where a Vec per word was the renderer's other
    // per-frame allocation.
    quads: &mut Vec<GlyphQuad>,
    key: (u64, usize, u32),
) {
    let no_cut: [f32; 0] = [];
    let mut base = Mesh::with_texture(TextureId::default());
    let mut per_word: Vec<(std::ops::Range<usize>, Option<(f32, f32, f32)>)> = Vec::with_capacity(words.len());
    quads.clear();
    for w in words {
        let gr = &groups[w.group];
        // Wobble: the group pops with its first word's timing (transform-origin: centre).
        let wob = if cfg.wobble && gr.wobbles && lit.live && lit.exit.is_none() {
            let first = &words[gr.first];
            let (tx, sx) = wobble(lit.t - first.start);
            let ws = &words[gr.words.clone()];
            let l = ws.iter().map(|w| w.pos.x).fold(f32::INFINITY, f32::min);
            let r = ws.iter().map(|w| w.pos.x + w.w).fold(f32::NEG_INFINITY, f32::max);
            ((sx - 1.0).abs() > 1e-4 || tx.abs() > 1e-4).then_some(((l + r) * 0.5, tx * first.font.size, sx))
        } else {
            None
        };
        let first = quads.len();
        word_glyphs(w, lit, cfg, wob, atlas, quads);
        let dim_c = if w.bg { dim * 0.78 } else { dim } * opacity;
        for q in &quads[first..] {
            push_quad(&mut base, xf.rect(q.rect), q.uv, theme::with_alpha(cfg.ink.unwrap_or(Color32::WHITE), dim_c), &|_| 1.0, &no_cut);
        }
        per_word.push((first..quads.len(), wob));
    }
    // The dim run, then the highlight run over it (`.blyrics-highlight-run`, z-index 1):
    // each word's drop-shadow, then its lit text.
    painter.add(Shape::mesh(base));
    // In a compact one-line window only the row being sung may light. Its words still
    // fill in turn through the normal sweep; the row it leaves fades out instead of
    // cutting.
    const ROW_FADE: f64 = 0.3;
    let active_row = if cfg.active_row && key.2 == 0 && lit.exit.is_none() && lit.fill == Fill::Sweep {
        timed_row(words, lit.t)
    } else {
        None
    };
    let previous_row = active_row.and_then(|row| {
        timed_words(words).filter(|w| w.pos.y < row - 0.5).map(|w| w.pos.y).max_by(f32::total_cmp)
    });
    let next_start = active_row.and_then(|row| {
        timed_words(words).filter(|w| (w.pos.y - row).abs() <= 0.5).map(|w| w.start).min_by(f64::total_cmp)
    });
    for (wi, (w, (range, wob))) in words.iter().zip(per_word).enumerate() {
        let look = word_look(w, lit, cfg);
        // The mini player's background vocals stay on the dim layer for the line's whole
        // life. Gating only the sung rows left them briefly lit while their line exited,
        // which showed up as a flash as the row scrolled up.
        let look = if cfg.active_row && w.bg {
            WordLook { opacity: 0.0, ..look }
        } else if cfg.active_row && key.2 == 0 && lit.exit.is_none() && lit.fill == Fill::Sweep && !w.line_synced {
            match active_row {
                Some(row) if (w.pos.y - row).abs() <= 0.5 => look,
                Some(_) if previous_row.is_some_and(|row| (w.pos.y - row).abs() <= 0.5) => {
                    // The row above was active until the next row's first word: fade it down.
                    let p = next_start.map_or(1.0, |start| ((lit.t - start) / ROW_FADE).clamp(0.0, 1.0)) as f32;
                    WordLook { opacity: look.opacity * (1.0 - p), ..look }
                }
                Some(_) => WordLook { opacity: 0.0, ..look },
                None => look,
            }
        } else {
            look
        };
        if look.opacity <= 0.0 || look.end <= 0.0 {
            continue;
        }
        let word_box = {
            let (cx, tx, sx) = wob.unwrap_or((0.0, 0.0, 1.0));
            let f = |x: f32| cx + (x - cx) * sx + tx;
            xf.rect(Rect::from_min_size(pos2(f(w.pos.x), w.pos.y), vec2(w.w * sx, w.h)))
        };
        let mut m = Mesh::with_texture(TextureId::default());
        let color = theme::with_alpha(cfg.active, look.opacity * opacity);
        let mut screen_quads = Vec::with_capacity(range.len());
        for q in &quads[range.clone()] {
            let r = xf.rect(q.rect);
            let mask = lit_gradient(&r, q.letter, q.letters, word_box, &look, w.letters, w.rtl);
            let cuts = mask.cuts();
            push_quad(&mut m, r, q.uv, color, &|x| mask.at(x), &cuts);
            screen_quads.push((r, q.uv, q.letter, q.letters, 1.0));
        }
        if look.glow > 0.05 && look.glow_alpha >= GLOW_INVISIBLE && !dev_off("glow") {
            glow.push(GlowJob {
                key: (key.0, key.1, key.2, wi as u32),
                quads: screen_quads,
                word: word_box,
                by_letter: w.letters,
                rtl: w.rtl,
                radius: look.glow * xf.scale,
                pills: Vec::new(),
                color: theme::with_alpha(cfg.glow, look.glow_alpha * look.opacity * opacity),
                look,
                layer: painter.add(Shape::Noop),
            });
        }
        if !m.is_empty() {
            painter.add(Shape::mesh(m));
        }
    }
}

// ------------------------------------------------------------------ glow

/// A word's drop-shadow to rasterize once this frame's glyphs are known.
pub struct GlowJob {
    pub(super) key: (u64, usize, u32, u32),
    pub(super) quads: Vec<(Rect, Rect, usize, usize, f32)>,
    pub(super) word: Rect,
    pub(super) look: WordLook,
    pub(super) by_letter: bool,
    pub(super) rtl: bool,
    /// Blur radius in points (CSS: std deviation = radius / 2).
    pub(super) radius: f32,
    /// Romanization pills under the text (box, corner radius, alpha): `rgba(255,255,255,.05)`
    /// with a 1px `rgba(255,255,255,.1)` border.
    pub(super) pills: Vec<(Rect, f32, f32)>,
    pub(super) color: Color32,
    /// Placeholder in the paint list, under the word's lit text.
    pub(super) layer: ShapeIdx,
}

/// A GL texture sized in 64 px steps. A new image that fits is written into it in place
/// (`glTexSubImage2D`); a new texture or a new size makes the driver allocate, and at 144
/// frames a second it kept over 100 MB of those allocations (a new texture per blur step of
/// every line was the bulk of it).
pub(super) struct Slot {
    pub(super) tex: TextureHandle,
    pub(super) size: [usize; 2],
    /// The part the current image covers.
    pub(super) used: [usize; 2],
    /// Of the current image: an unchanged one (a glow that has stopped moving) isn't sent again.
    pub(super) hash: u64,
}

pub(super) const SLOT_STEP: usize = 64;
/// Unused slots kept for the next glow or line to write into.
pub(super) const SPARE_SLOTS: usize = 8;

impl Slot {
    pub(super) fn uv(&self) -> Rect {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(self.used[0] as f32 / self.size[0] as f32, self.used[1] as f32 / self.size[1] as f32))
    }
}

/// A blurred line's radius in 1/4 px and scale in 1/1000.
pub(super) type LineStep = (i32, i32, u64);

#[derive(Default)]
pub(crate) struct Glow {
    /// A copy of the font atlas, refreshed when glyphs we need aren't in it yet.
    pub(super) atlas: Option<Arc<Coverage>>,
    /// Per glowing word: its texture, when it was last drawn, the content rect its image
    /// covers, and the phase that image was rasterized at (see `finish`).
    pub(super) textures: HashMap<(u64, usize, u32, u32), (Slot, f64, Rect, u64)>,
    /// Per line: its blurred image, the radius (in 1/4 px) and scale (in 1/1000) it was
    /// drawn at, where it goes.
    pub(super) lines: HashMap<(u64, usize), (Slot, LineStep, Rect, f64)>,
    pub(super) spare: Vec<Slot>,
    pub(super) scratch: Vec<f32>,
}

impl Glow {
    pub(super) fn atlas(&mut self, ctx: &egui::Context, size: [usize; 2], need: &[Rect]) -> Arc<Coverage> {
        let stale = match &self.atlas {
            None => true,
            Some(a) => a.size != size || need.iter().any(|uv| glyph_blank(a, *uv)),
        };
        if stale {
            // Only the coverage (alpha) is kept: a quarter of the RGBA image egui hands out.
            let img = ctx.fonts(|f| f.image());
            self.atlas = Some(Arc::new(Coverage { size: img.size, alpha: img.pixels.iter().map(|p| p.a()).collect() }));
        }
        self.atlas.clone().unwrap()
    }

    /// Puts `img` in a texture: `old` if it fits, else a spare one that does, else a new one.
    pub(super) fn upload(&mut self, ctx: &egui::Context, old: Option<Slot>, img: ColorImage, name: &str) -> Slot {
        let used = img.size;
        let image_hash = hash((used, &img.pixels));
        if let Some(s) = &old
            && s.used == used
            && s.hash == image_hash
        {
            return old.unwrap();
        }
        // The image plus a transparent column and row, so filtering at its edge reads what it
        // did on a texture of its own; whatever an earlier, bigger image left past them is
        // never sampled.
        let (w, h) = (used[0] + 1, used[1] + 1);
        let bucket = [w.next_multiple_of(SLOT_STEP), h.next_multiple_of(SLOT_STEP)];
        let fits = |s: &Slot| s.size[0] >= w && s.size[1] >= h && s.size[0] * s.size[1] <= 2 * bucket[0] * bucket[1];
        let slot = match old {
            Some(s) if fits(&s) => Some(s),
            Some(s) => {
                self.recycle(s);
                None
            }
            None => None,
        };
        let slot = slot.or_else(|| self.spare.iter().position(fits).map(|k| self.spare.swap_remove(k)));
        let size = slot.as_ref().map_or(bucket, |s| s.size);
        // A new texture gets its full size; an old one only the part being drawn.
        let (pw, ph) = if slot.is_some() { (w, h) } else { (size[0], size[1]) };
        let mut pixels = vec![Color32::TRANSPARENT; pw * ph];
        for (y, row) in img.pixels.chunks_exact(used[0]).enumerate() {
            pixels[y * pw..y * pw + used[0]].copy_from_slice(row);
        }
        let img = ColorImage { size: [pw, ph], source_size: vec2(pw as f32, ph as f32), pixels };
        match slot {
            Some(mut s) => {
                s.tex.set_partial([0, 0], img, TextureOptions::LINEAR);
                s.used = used;
                s.hash = image_hash;
                s
            }
            None => Slot { tex: ctx.load_texture(name, img, TextureOptions::LINEAR), size, used, hash: image_hash },
        }
    }

    pub(super) fn recycle(&mut self, s: Slot) {
        if self.spare.len() >= SPARE_SLOTS {
            self.spare.remove(0);
        }
        self.spare.push(s);
    }

    pub(super) fn finish(&mut self, ctx: &egui::Context, painter: &egui::Painter, jobs: Vec<GlowJob>, atlas_size: [usize; 2], ppp: f32) {
        let now = ctx.input(|i| i.time);
        if !jobs.is_empty() {
            let uvs: Vec<Rect> = jobs.iter().flat_map(|j| j.quads.iter().map(|q| q.1)).collect();
            let atlas = self.atlas(ctx, atlas_size, &uvs);
            for j in jobs {
                // What the image depends on, its moving parts quantized to a quarter point
                // (the sweep's position and the glow's radius): a word whose glow has
                // stopped growing — every word the sweep has passed — keeps its image, and
                // a rerasterize is pixels wide and deep.
                let phase = {
                    use std::hash::{Hash, Hasher};
                    fn rect(r: &Rect, h: &mut std::collections::hash_map::DefaultHasher) {
                        use std::hash::Hash;
                        r.min.x.to_bits().hash(h);
                        r.min.y.to_bits().hash(h);
                        r.max.x.to_bits().hash(h);
                        r.max.y.to_bits().hash(h);
                    }
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    ((j.look.start * 4.0) as i64).hash(&mut h);
                    ((j.look.end * 4.0) as i64).hash(&mut h);
                    ((j.radius * 4.0) as i64).hash(&mut h);
                    ppp.to_bits().hash(&mut h);
                    j.by_letter.hash(&mut h);
                    j.rtl.hash(&mut h);
                    for (r, uv, letter, letters, weight) in &j.quads {
                        rect(r, &mut h);
                        rect(uv, &mut h);
                        letter.hash(&mut h);
                        letters.hash(&mut h);
                        weight.to_bits().hash(&mut h);
                    }
                    for (r, radius, alpha) in &j.pills {
                        rect(r, &mut h);
                        radius.to_bits().hash(&mut h);
                        alpha.to_bits().hash(&mut h);
                    }
                    rect(&j.word, &mut h);
                    h.finish()
                };
                let entry = self.textures.remove(&j.key);
                let (slot, rect) = match entry {
                    Some((s, _, rect, seen)) if seen == phase => (s, rect),
                    old => {
                        let Some((img, rect)) = rasterize_glow(&atlas, &j, ppp, &mut self.scratch) else { continue };
                        let old = old.map(|(s, _, _, _)| s);
                        (self.upload(ctx, old, img, "lyric-glow"), rect)
                    }
                };
                let mut mesh = Mesh::with_texture(slot.tex.id());
                mesh.add_rect_with_uv(rect, slot.uv(), j.color);
                self.textures.insert(j.key, (slot, now, rect, phase));
                painter.set(j.layer, Shape::mesh(mesh));
            }
        }
        let gone: Vec<Slot> = (self.textures.extract_if(|_, (_, used, ..)| now - *used >= 1.0).map(|(_, (s, ..))| s))
            .chain(self.lines.extract_if(|_, (.., used)| now - *used >= 4.0).map(|(_, (s, ..))| s))
            .collect();
        for s in gone {
            self.recycle(s);
        }
    }

    /// The image `blurred_line` made for `key`, if it's still at this radius and scale.
    pub(super) fn cached_line(&mut self, ctx: &egui::Context, key: (u64, usize), radius: f32, scale: f32) -> Option<(TextureId, Rect, Rect)> {
        let (s, r, rect, used) = self.lines.get_mut(&key)?;
        if r.0 != (radius * 4.0) as i32 || r.1 != (scale * 1000.0).round() as i32 {
            return None;
        }
        *used = ctx.input(|i| i.time);
        Some((s.tex.id(), *rect, s.uv()))
    }

    /// A whole line blurred (`filter: blur()`): its words, its text decorations and
    /// pills, in content coordinates, rendered at the line's `scale` so the image isn't
    /// resampled on screen. Cached per line at its latest radius and scale. The weights
    /// are relative (a background word at 0.78, a text at 0.6): the line's own fade is
    /// the caller's, applied to the vertex colour when the picture is drawn, so a dim
    /// or sharpen transition never re-blurs the line.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn blurred_line(
        &mut self,
        ctx: &egui::Context,
        key: (u64, usize),
        radius: f32,
        words: &[(&Word, f32)],
        texts: &[(Arc<Galley>, Pos2, f32)],
        pills: &[(Rect, f32, f32)],
        scale: f32,
        atlas_size: [usize; 2],
        ppp: f32,
    ) -> Option<(TextureId, Rect, Rect)> {
        if dev_off("blur") {
            return None;
        }
        let now = ctx.input(|i| i.time);
        let weights: Vec<u8> = words.iter().map(|(_, a)| (a.clamp(0.0, 1.0) * 255.0).round() as u8)
            .chain(texts.iter().map(|(_, _, a)| (a.clamp(0.0, 1.0) * 255.0).round() as u8))
            .chain(pills.iter().map(|(_, _, a)| (a.clamp(0.0, 1.0) * 255.0).round() as u8))
            .collect();
        let step = ((radius * 4.0) as i32, (scale * 1000.0).round() as i32, hash(&weights));
        if let Some(hit) = self.cached_line(ctx, key, radius, scale) {
            return Some(hit);
        }
        let uv_of = |min: [u16; 2], max: [u16; 2]| {
            Rect::from_min_max(
                pos2(min[0] as f32 / atlas_size[0] as f32, min[1] as f32 / atlas_size[1] as f32),
                pos2(max[0] as f32 / atlas_size[0] as f32, max[1] as f32 / atlas_size[1] as f32),
            )
        };
        let mut quads = Vec::new();
        let push_galley = |g: &Galley, origin: Pos2, weight: f32, quads: &mut Vec<(Rect, Rect, usize, usize, f32)>| {
            for row in &g.rows {
                for gl in &row.row.glyphs {
                    let uv = gl.uv_rect;
                    if uv.is_nothing() {
                        continue;
                    }
                    let r = Rect::from_min_size(origin + row.pos.to_vec2() + gl.pos.to_vec2() + uv.offset, uv.size);
                    quads.push((r, uv_of(uv.min, uv.max), 0, 1, weight));
                }
            }
        };
        for (w, weight) in words {
            push_galley(&w.galley, w.pos, *weight, &mut quads);
        }
        for (g, at, weight) in texts {
            push_galley(g, *at, *weight, &mut quads);
        }
        if quads.is_empty() {
            return None;
        }
        let uvs: Vec<Rect> = quads.iter().map(|q| q.1).collect();
        let atlas = self.atlas(ctx, atlas_size, &uvs);
        let bounds = quads.iter().fold(Rect::NOTHING, |a, q| a.union(q.0));
        let job = GlowJob {
            key: (0, 0, 0, 0),
            quads,
            word: bounds,
            look: WordLook { opacity: 1.0, start: 2.0, end: 3.0, glow: 0.0, glow_alpha: 0.0 },
            by_letter: false,
            rtl: false,
            // CSS `blur(r)` is a Gaussian with σ = r.
            radius: radius * 2.0,
            pills: pills.to_vec(),
            color: Color32::WHITE,
            layer: ShapeIdx(0),
        };
        let (img, content_rect) = rasterize_glow(&atlas, &job, ppp * scale, &mut self.scratch)?;
        let old = self.lines.remove(&key).map(|(s, ..)| s);
        let slot = self.upload(ctx, old, img, "lyric-blur");
        let out = (slot.tex.id(), content_rect, slot.uv());
        self.lines.insert(key, (slot, step, content_rect, now));
        Some(out)
    }
}

/// Whether a glyph's texels are all empty in our atlas copy (it was added since).
/// The font atlas's coverage, one byte per texel.
pub(super) struct Coverage {
    pub(super) size: [usize; 2],
    pub(super) alpha: Vec<u8>,
}

pub(super) fn glyph_blank(a: &Coverage, uv: Rect) -> bool {
    let (w, h) = (a.size[0] as f32, a.size[1] as f32);
    let (x0, y0, x1, y1) = ((uv.left() * w) as usize, (uv.top() * h) as usize, (uv.right() * w) as usize, (uv.bottom() * h) as usize);
    if x1 <= x0 || y1 <= y0 || x1 > a.size[0] || y1 > a.size[1] {
        return true;
    }
    for y in y0..y1 {
        for x in x0..x1 {
            if a.alpha[y * a.size[0] + x] > 0 {
                return false;
            }
        }
    }
    true
}

/// The lit glyph pixels (coverage × gradient) blurred: CSS `drop-shadow(0 0 r color)`
/// is a Gaussian with σ = r / 2 of the element's alpha, drawn under it. `ppp`: bitmap
/// pixels per unit of the quads' coordinates.
pub(super) fn rasterize_glow(atlas: &Coverage, j: &GlowJob, ppp: f32, scratch: &mut Vec<f32>) -> Option<(ColorImage, Rect)> {
    let sigma = (j.radius * 0.5 * ppp).max(0.3);
    let pad = (sigma * 3.0).ceil() + 2.0;
    let bounds = j.quads.iter().map(|q| q.0).chain(j.pills.iter().map(|p| p.0)).fold(Rect::NOTHING, |a, r| a.union(r));
    if !bounds.is_positive() {
        return None;
    }
    let origin = bounds.min - Vec2::splat(pad / ppp);
    let w = (bounds.width() * ppp + pad * 2.0).ceil() as usize;
    let h = (bounds.height() * ppp + pad * 2.0).ceil() as usize;
    if w == 0 || h == 0 || w * h > 4_000_000 {
        return None;
    }
    scratch.clear();
    scratch.resize(w * h, 0.0);
    for &(r, radius, alpha) in &j.pills {
        paint_pill(scratch, w, h, (r.min - origin) * ppp, r.size() * ppp, radius * ppp, ppp, alpha);
    }
    let (aw, ah) = (atlas.size[0] as f32, atlas.size[1] as f32);
    for &(r, uv, letter, letters, weight) in &j.quads {
        let alpha = lit_gradient(&r, letter, letters, j.word, &j.look, j.by_letter, j.rtl);
        let tx0 = (uv.left() * aw).round() as isize;
        let ty0 = (uv.top() * ah).round() as isize;
        let tw = ((uv.right() - uv.left()) * aw).round() as isize;
        let th = ((uv.bottom() - uv.top()) * ah).round() as isize;
        if tw <= 0 || th <= 0 {
            continue;
        }
        // Destination box in bitmap pixels (glyphs may be scaled a little by the line).
        let dx0 = (r.left() - origin.x) * ppp;
        let dy0 = (r.top() - origin.y) * ppp;
        let dw = r.width() * ppp;
        let dh = r.height() * ppp;
        let (ix0, iy0) = (dx0.floor().max(0.0) as usize, dy0.floor().max(0.0) as usize);
        let (ix1, iy1) = (((dx0 + dw).ceil() as usize).min(w), ((dy0 + dh).ceil() as usize).min(h));
        // Bilinear, with nothing outside the glyph's own texels: at another scale than the
        // atlas's, nearest-texel picks drop or double rows and the edges go jagged.
        let texel = |x: isize, y: isize| -> f32 {
            if x < 0 || y < 0 || x >= tw || y >= th {
                return 0.0;
            }
            atlas.alpha.get((ty0 + y) as usize * atlas.size[0] + (tx0 + x) as usize).map_or(0.0, |&p| p as f32 / 255.0)
        };
        for y in iy0..iy1 {
            let fy = (y as f32 + 0.5 - dy0) / dh * th as f32 - 0.5;
            let (sy, ky) = (fy.floor() as isize, fy - fy.floor());
            for x in ix0..ix1 {
                let fx = (x as f32 + 0.5 - dx0) / dw * tw as f32 - 0.5;
                let (sx, kx) = (fx.floor() as isize, fx - fx.floor());
                let top = texel(sx, sy) * (1.0 - kx) + texel(sx + 1, sy) * kx;
                let bottom = texel(sx, sy + 1) * (1.0 - kx) + texel(sx + 1, sy + 1) * kx;
                let cov = top * (1.0 - ky) + bottom * ky;
                if cov <= 0.0 {
                    continue;
                }
                let screen_x = origin.x + (x as f32 + 0.5) / ppp;
                let a = cov * alpha.at(screen_x) * weight;
                let d = &mut scratch[y * w + x];
                *d = (*d + a - *d * a).min(1.0);
            }
        }
    }
    gaussian(scratch, w, h, sigma);
    let pixels = scratch
        .iter()
        .map(|v| {
            let a = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            Color32::from_rgba_premultiplied(a, a, a, a)
        })
        .collect();
    let img = ColorImage { size: [w, h], source_size: vec2(w as f32, h as f32), pixels };
    Some((img, Rect::from_min_size(origin, vec2(w as f32, h as f32) / ppp)))
}

/// Gaussian blur: a true kernel for small σ (Skia's cut-off is 2), else three box passes
/// per axis (what browsers use for large blurs). Boxes for a σ under 1 come out as one
/// 3-tap box, which looks blocky instead of soft.
pub(super) fn gaussian(buf: &mut [f32], w: usize, h: usize, sigma: f32) {
    if sigma < 2.0 {
        let r = (sigma * 3.0).ceil() as usize;
        let mut k: Vec<f32> = (0..=2 * r).map(|i| (-(i as f32 - r as f32).powi(2) / (2.0 * sigma * sigma)).exp()).collect();
        let sum: f32 = k.iter().sum();
        k.iter_mut().for_each(|v| *v /= sum);
        let mut tmp = vec![0.0f32; buf.len()];
        convolve(buf, &mut tmp, w, h, &k, true);
        convolve(&tmp, buf, w, h, &k, false);
        return;
    }
    // Box sizes for n = 3 (W3C filter effects / "boxes for gauss").
    let n = 3.0f32;
    let ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut wl = ideal.floor() as i32;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wu = wl + 2;
    let m_ideal = (12.0 * sigma * sigma - n * (wl * wl) as f32 - 4.0 * n * wl as f32 - 3.0 * n) / (-4.0 * wl as f32 - 4.0);
    let m = m_ideal.round() as i32;
    let mut tmp = vec![0.0f32; buf.len()];
    for i in 0..3 {
        let size = if i < m { wl } else { wu };
        let r = ((size - 1) / 2).max(0) as usize;
        if r == 0 {
            continue;
        }
        box_pass(buf, &mut tmp, w, h, r, true);
        box_pass(&tmp, buf, w, h, r, false);
    }
}

/// One axis of a separable kernel (odd length, centred), zero past the edges.
pub(super) fn convolve(src: &[f32], dst: &mut [f32], w: usize, h: usize, k: &[f32], horizontal: bool) {
    let r = (k.len() / 2) as isize;
    let (n, lines) = if horizontal { (w, h) } else { (h, w) };
    let at = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
    for line in 0..lines {
        for i in 0..n {
            let mut acc = 0.0;
            for (j, kv) in k.iter().enumerate() {
                let s = i as isize + j as isize - r;
                if s >= 0 && (s as usize) < n {
                    acc += src[at(line, s as usize)] * kv;
                }
            }
            dst[at(line, i)] = acc;
        }
    }
}

/// A romanization pill into an alpha bitmap, anti-aliased like egui's rect: the 5% fill
/// with its 1-point 10% border inside (`min`/`size`/`radius` in bitmap pixels).
pub(super) fn paint_pill(buf: &mut [f32], w: usize, h: usize, min: Vec2, size: Vec2, radius: f32, ppp: f32, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let radius = radius.min(size.x * 0.5).min(size.y * 0.5);
    let half = size * 0.5;
    let centre = min + half;
    let (x0, y0) = (min.x.floor().max(0.0) as usize, min.y.floor().max(0.0) as usize);
    let (x1, y1) = (((min.x + size.x).ceil() as usize).min(w), ((min.y + size.y).ceil() as usize).min(h));
    let over = |d: &mut f32, a: f32| *d = (*d + a - *d * a).min(1.0);
    for y in y0..y1 {
        for x in x0..x1 {
            // Signed distance to the rounded box, negative inside.
            let p = vec2(x as f32 + 0.5, y as f32 + 0.5) - centre;
            let q = vec2(p.x.abs(), p.y.abs()) - half + Vec2::splat(radius);
            let d = vec2(q.x.max(0.0), q.y.max(0.0)).length() + q.x.max(q.y).min(0.0) - radius;
            let inside = (0.5 - d).clamp(0.0, 1.0);
            let border = inside - (0.5 - (d + ppp)).clamp(0.0, 1.0);
            let px = &mut buf[y * w + x];
            over(px, 0.05 * alpha * inside);
            over(px, 0.1 * alpha * border);
        }
    }
}

pub(super) fn box_pass(src: &[f32], dst: &mut [f32], w: usize, h: usize, r: usize, horizontal: bool) {
    let (n, lines) = if horizontal { (w, h) } else { (h, w) };
    let idx = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
    let norm = 1.0 / (2 * r + 1) as f32;
    for line in 0..lines {
        let mut acc = 0.0;
        for i in 0..=r.min(n - 1) {
            acc += src[idx(line, i)];
        }
        for i in 0..n {
            dst[idx(line, i)] = acc * norm;
            if i + r + 1 < n {
                acc += src[idx(line, i + r + 1)];
            }
            if i >= r {
                acc -= src[idx(line, i - r)];
            }
        }
    }
}

// ------------------------------------------------------------------ instrumental

/// Bits of a break, its beads' alpha at rest, and its beats.
pub(super) const GAP_DOTS: usize = 3;
pub(super) const GAP_DOT_REST: f32 = 0.55;
pub(super) const GAP_REST_SCALE: f32 = 0.76;
pub(super) const GAP_BREATH: f32 = 0.20;
pub(super) const GAP_PUFF: f32 = 0.35;
/// The break's shape in seconds: the beads settle in, fill one per beat, and leave.
pub(super) const GAP_ENTER: f64 = 0.620;
pub(super) const GAP_EXIT: f64 = 0.350;
pub(super) const GAP_SPLIT: f32 = 0.35;
pub(super) const GAP_COLLAPSE: f64 = 0.500;

/// Where a break's gesture sits in its own span. The exit is cut out of the end of the
/// silence and runs backwards from the next line, and the beads spend everything ahead
/// of it: `(exit start, exit length, one bead's beat)`.
pub(super) fn gap_times(start: f64, dur: f64) -> (f64, f64, f64) {
    let until = start + dur.max(0.001);
    let exit_start = start + GAP_ENTER.max(until - start - GAP_COLLAPSE - GAP_EXIT);
    let exit_len = (until.min(exit_start + GAP_EXIT) - exit_start).max(0.001);
    let step = ((exit_start - start) / GAP_DOTS as f64).max(0.001);
    (exit_start, exit_len, step)
}

/// An intermission: three beads that light one after another as the silence runs out,
/// breathe once per bead, then puff out and vanish before the next line.
pub(super) fn paint_instrumental(painter: &egui::Painter, cfg: &Cfg, b: &Block, xf: &Xf, t: f64, content_w: f32) {
    let em = cfg.size;
    // The beads' proportions are the BitChord player's: 13 dp across with 5 dp between
    // them at a 34 sp lyric size.
    let dot = em * 13.0 / 34.0;
    let gap = em * 5.0 / 34.0;
    let total = dot * GAP_DOTS as f32 + gap * (GAP_DOTS - 1) as f32;
    let x0 = match b.align {
        Align::Left => 0.0,
        Align::Right => content_w - total,
        Align::Center => (content_w - total) * 0.5,
    };
    let cy = cfg.padding + em * 1.333 * 0.5;
    let mid = x0 + total * 0.5;
    let into = t - b.start;
    let (exit_start, exit_len, step) = gap_times(b.start, b.dur);
    // Opening: the row settles from just under its size rather than appearing.
    let swell = EASE.at(((into / GAP_ENTER) as f32).clamp(0.0, 1.0));
    // Closing: a push over the first [GAP_SPLIT], then a pull into the point the beads
    // grew from and out to nothing.
    let e = ((t - exit_start) / exit_len).clamp(0.0, 1.0) as f32;
    let pull = e > GAP_SPLIT;
    let half = if pull { (e - GAP_SPLIT) / (1.0 - GAP_SPLIT) } else { e / GAP_SPLIT };
    let bend = half * half * (3.0 - 2.0 * half);
    let grow = if e <= 0.0 {
        GAP_REST_SCALE + (1.0 - GAP_REST_SCALE) * swell
    } else if !pull {
        1.0 + GAP_PUFF * bend
    } else {
        (1.0 + GAP_PUFF) * (1.0 - bend)
    };
    let alpha = if e <= 0.0 { swell } else if !pull { 1.0 } else { 1.0 - bend };
    if alpha <= 0.001 || grow <= 0.001 {
        return;
    }
    // One breath to each bead it lights, all three on the same phase; once the third is
    // lit the row holds still and waits for the exit. Raised cosine, so every turn round
    // is the same movement as the last.
    let beat = if into < step * GAP_DOTS as f64 { ((into % step) / step) as f32 } else { 1.0 };
    let pulse = 1.0 - GAP_BREATH * 0.5 * (1.0 - (std::f32::consts::TAU * beat).cos());
    for i in 0..GAP_DOTS {
        // Beads and the space between them scale together about the middle of the row,
        // which is what makes the outer dots drift apart as they fill.
        let x = x0 + dot * 0.5 + i as f32 * (dot + gap);
        let cx = mid + (x - mid) * grow * pulse;
        let c = xf.point(pos2(cx, cy));
        let r = dot * 0.5 * grow * pulse * xf.scale;
        // Brightness alone is per bead: the count has to read as three arrivals, and
        // only one of them can be happening at a time.
        let k = ((t - b.start - i as f64 * step) / step).clamp(0.0, 1.0) as f32;
        let lit = k * k * (3.0 - 2.0 * k);
        painter.circle_filled(c, r, theme::with_alpha(Color32::WHITE, GAP_DOT_REST * alpha));
        if lit > 0.0 {
            painter.circle_filled(c, r, theme::with_alpha(cfg.active, lit * alpha));
        }
    }
}

/// Dev hook: YTM_LYR_OFF=glow,blur,view leaves those parts out (memory breakdowns).
pub fn dev_off(what: &str) -> bool {
    static OFF: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    OFF.get_or_init(|| std::env::var("YTM_LYR_OFF").unwrap_or_default()).split(',').any(|x| x == what)
}

