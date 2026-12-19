use super::*;

/// The outline of a Messages balloon whose body fills `rect`, clockwise on
/// screen, flattened to points: Apple's corners, and with `tail` its curl out
/// of the bottom corner on that side, reaching [`balloon::TIP`] past it. All
/// lengths are Apple's times `scale`, shrunk together for a balloon too small
/// for them, so the outline never crosses itself.
pub fn messages_balloon(rect: Rect, tail: Option<Side>, scale: f32) -> Vec<egui::Pos2> {
use balloon::Step;
let multiline = rect.height() > balloon::SINGLE_LINE_MAX * scale;
// A single line is at least the image's own height; anything smaller,
// or narrower than two corners, takes all of Apple's lengths down
// together.
let fit = if multiline {
    2.0 * balloon::CORNER
} else {
    balloon::PILL_SIZE[1]
};
let scale = scale
    .min(rect.height() / fit)
    .min(rect.width() / fit)
    .max(0.0);
let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
let mut points = Vec::new();
// A corner from the point `reach` along `first` from `corner` to the
// point as far along `second`.
let corner = |points: &mut Vec<egui::Pos2>, at: egui::Pos2, first: Vec2, second: Vec2| {
    let place = |[a, b]: [f32; 2]| at + first * (a * scale) + second * (b * scale);
    if multiline {
        let start = place([balloon::CORNER, 0.0]);
        trace(points, start, &balloon::CONTINUOUS, place);
    } else {
        let r = balloon::PILL_RADIUS;
        let h = r * balloon::ARC_HANDLE;
        let start = place([r, 0.0]);
        trace(
            points,
            start,
            &[Step::Cubic([h, 0.0], [0.0, h], [0.0, r])],
            place,
        );
    }
};
// Drawn with the tail on the right, then mirrored for the left.
let side = tail.unwrap_or(Side::Right);
// Top left, from the left side to the top edge, then top right.
corner(&mut points, pos2(left, top), vec2(0.0, 1.0), vec2(1.0, 0.0));
corner(
    &mut points,
    pos2(right, top),
    vec2(-1.0, 0.0),
    vec2(0.0, 1.0),
);
if tail.is_some() {
    // Down the side into the tail, and under it back to the bottom
    // edge. Apple's y runs up from the bottom edge.
    let place = |[x, y]: [f32; 2]| pos2(right + x * scale, bottom - y * scale);
    let start = place([0.0, balloon::TAIL_RISE]);
    points.push(start);
    trace(&mut points, start, &balloon::TAIL, place);
    let notch: &[Step] = if multiline {
        &balloon::MULTILINE_NOTCH
    } else {
        &balloon::PILL_NOTCH
    };
    trace(&mut points, place([2.2, 0.0]), notch, place);
} else {
    corner(
        &mut points,
        pos2(right, bottom),
        vec2(0.0, -1.0),
        vec2(-1.0, 0.0),
    );
}
corner(
    &mut points,
    pos2(left, bottom),
    vec2(1.0, 0.0),
    vec2(0.0, -1.0),
);
// Straight edges join the corners; drop the points that repeat where
// one curve ends and the next begins, the last one included.
points.dedup_by(|b, a| a.distance(*b) < 1e-4);
if points
    .last()
    .is_some_and(|last| last.distance(points[0]) < 1e-4)
{
    points.pop();
}
if side == Side::Left {
    for point in &mut points {
        point.x = left + right - point.x;
    }
    // Clockwise either way.
    points.reverse();
}
points
}

/// Top cap of [`messages_balloon`] from `rect.top()` down to `split_y`: exact
/// Apple top-left and top-right corners joined by a flat horizontal edge at
/// `split_y` so a sender header and the rounded top corners of a photo below it
/// fill cleanly without bleeding into the lower photo/tail color.
pub(super) fn messages_balloon_top(rect: Rect, split_y: f32, scale: f32) -> Vec<egui::Pos2> {
use balloon::Step;
let multiline = rect.height() > balloon::SINGLE_LINE_MAX * scale;
let fit = if multiline {
    2.0 * balloon::CORNER
} else {
    balloon::PILL_SIZE[1]
};
let scale = scale
    .min(rect.height() / fit)
    .min(rect.width() / fit)
    .max(0.0);
let corner_reach = if multiline {
    balloon::CORNER * scale
} else {
    balloon::PILL_RADIUS * scale
};
let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
let cap_y = split_y
    .max(top + corner_reach + 1.0)
    .min((bottom - corner_reach - 1.0).max(top + corner_reach + 1.0))
    .min(bottom);
let mut points = Vec::new();
let corner = |points: &mut Vec<egui::Pos2>, at: egui::Pos2, first: Vec2, second: Vec2| {
    let place = |[a, b]: [f32; 2]| at + first * (a * scale) + second * (b * scale);
    if multiline {
        let start = place([balloon::CORNER, 0.0]);
        trace(points, start, &balloon::CONTINUOUS, place);
    } else {
        let r = balloon::PILL_RADIUS;
        let h = r * balloon::ARC_HANDLE;
        let start = place([r, 0.0]);
        trace(
            points,
            start,
            &[Step::Cubic([h, 0.0], [0.0, h], [0.0, r])],
            place,
        );
    }
};
corner(&mut points, pos2(left, top), vec2(0.0, 1.0), vec2(1.0, 0.0));
corner(
    &mut points,
    pos2(right, top),
    vec2(-1.0, 0.0),
    vec2(0.0, 1.0),
);
points.push(pos2(right, cap_y));
points.push(pos2(left, cap_y));
points.dedup_by(|b, a| a.distance(*b) < 1e-4);
if points
    .last()
    .is_some_and(|last| last.distance(points[0]) < 1e-4)
{
    points.pop();
}
points
}

/// Appends `steps` from `start`, placed by `place`, as points: each curve
/// cut into chords about two points long.
pub(super) fn trace(
points: &mut Vec<egui::Pos2>,
start: egui::Pos2,
steps: &[balloon::Step],
place: impl Fn([f32; 2]) -> egui::Pos2,
) {
let mut from = start;
if points.last().is_none_or(|last| last.distance(start) > 1e-4) {
    points.push(start);
}
for step in steps {
    match *step {
        balloon::Step::Line(to) => {
            from = place(to);
            points.push(from);
        }
        balloon::Step::Cubic(b, c, d) => {
            let (b, c, d) = (place(b), place(c), place(d));
            let length = from.distance(b) + b.distance(c) + c.distance(d);
            let count = ((length / 2.0).ceil() as usize).clamp(1, 16);
            points.extend((1..=count).map(|i| {
                let t = i as f32 / count as f32;
                let u = 1.0 - t;
                (from.to_vec2() * (u * u * u)
                    + b.to_vec2() * (3.0 * u * u * t)
                    + c.to_vec2() * (3.0 * u * t * t)
                    + d.to_vec2() * (t * t * t))
                    .to_pos2()
            }));
            from = d;
        }
    }
}
}

/// Fills a simple polygon, convex or not, in the colour `color` gives each
/// point: triangulated by ear clipping, with a strip `feather` points wide
/// around it that fades to clear, as egui anti-aliases its own shapes. The
/// fill and its edge are one mesh, so no seam can open between them at any
/// scale. A colour that changes linearly over the polygon, such as a
/// vertical gradient, comes out exact, whatever the triangles.
pub(super) fn fill_outline(
points: &[egui::Pos2],
color: impl Fn(egui::Pos2) -> Color32,
feather: f32,
) -> egui::Mesh {
let count = points.len();
let mut mesh = egui::Mesh::default();
if count < 3 {
    return mesh;
}
let area: f32 = (0..count)
    .map(|i| {
        let (a, b) = (points[i], points[(i + 1) % count]);
        a.x * b.y - b.x * a.y
    })
    .sum();
// Positive on screen, where y grows down, for a clockwise outline.
let winding = area.signum();
for i in 0..count {
    let (previous, point, next) = (
        points[(i + count - 1) % count],
        points[i],
        points[(i + 1) % count],
    );
    let outward = |from: egui::Pos2, to: egui::Pos2| {
        let along = (to - from).normalized();
        vec2(along.y, -along.x) * winding
    };
    let (before, after) = (outward(previous, point), outward(point, next));
    let normal = (before + after).normalized();
    // Keep the strip's width along both edges at a corner.
    let scale = 1.0 / normal.dot(before).max(0.5);
    let offset = normal * (feather / 2.0) * scale;
    mesh.colored_vertex(point - offset, color(point));
    mesh.colored_vertex(point + offset, Color32::TRANSPARENT);
}
// The edge strip: inner vertices are even, their faded partners odd.
for i in 0..count as u32 {
    let next = (i + 1) % count as u32;
    mesh.add_triangle(2 * i, 2 * next, 2 * next + 1);
    mesh.add_triangle(2 * i, 2 * next + 1, 2 * i + 1);
}
for [a, b, c] in ear_clip(points, winding) {
    mesh.add_triangle(2 * a, 2 * b, 2 * c);
}
mesh
}

/// Triangles covering a simple polygon whose vertices wind as `winding`
/// says, by clipping its ears one at a time.
pub(super) fn ear_clip(points: &[egui::Pos2], winding: f32) -> Vec<[u32; 3]> {
let cross =
    |a: egui::Pos2, b: egui::Pos2, c: egui::Pos2| (b - a).x * (c - b).y - (b - a).y * (c - b).x;
let inside = |p: egui::Pos2, a: egui::Pos2, b: egui::Pos2, c: egui::Pos2| {
    let (d1, d2, d3) = (cross(a, b, p), cross(b, c, p), cross(c, a, p));
    d1 * winding > 0.0 && d2 * winding > 0.0 && d3 * winding > 0.0
};
let mut left: Vec<usize> = (0..points.len()).collect();
let mut triangles = Vec::with_capacity(points.len().saturating_sub(2));
while left.len() > 3 {
    let n = left.len();
    let ear = (0..n).find(|&i| {
        let (a, b, c) = (left[(i + n - 1) % n], left[i], left[(i + 1) % n]);
        cross(points[a], points[b], points[c]) * winding >= 0.0
            && !left
                .iter()
                .filter(|&&j| j != a && j != b && j != c)
                .any(|&j| inside(points[j], points[a], points[b], points[c]))
    });
    // A polygon always has an ear; rounding could hide it, and a fan
    // then covers what is left rather than looping.
    let Some(i) = ear else {
        triangles.extend((1..n - 1).map(|k| [left[0], left[k], left[k + 1]].map(|v| v as u32)));
        return triangles;
    };
    let (a, b, c) = (left[(i + n - 1) % n], left[i], left[(i + 1) % n]);
    triangles.push([a, b, c].map(|v| v as u32));
    left.remove(i);
}
triangles.push([left[0], left[1], left[2]].map(|v| v as u32));
triangles
}

/// Frosted-glass pill label used for date separators (`Today`, `Tuesday`) and
/// pinned markers across all themes.
pub fn chip(ui: &mut Ui, palette: &Palette, label: &str) -> egui::Response {
let text_col = if palette.dark {
    palette.text.gamma_multiply(0.88)
} else {
    palette.secondary
};
let galley = ui
    .painter()
    .layout_no_wrap(label.to_owned(), theme::semibold(12.0), text_col);
let size = galley.size() + vec2(22.0, 10.0);
let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
if ui.is_rect_visible(rect) {
    let radius = rect.height() / 2.0;
    ui.painter().add(crate::ui::glass::surface(
        palette,
        rect,
        radius,
        palette.glass_control(),
    ));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, text_col);
}
response
}

/// Selectable pill with an optional count, used for the chat-list filters.
pub fn filter_chip(
ui: &mut Ui,
palette: &Palette,
label: &str,
count: usize,
selected: bool,
) -> egui::Response {
dotted_chip(ui, palette, None, label, count, selected)
}

/// A filter chip led by a coloured dot, for filters the user named and
/// coloured, such as labels.
pub fn dotted_chip(
ui: &mut Ui,
palette: &Palette,
dot: Option<Color32>,
label: &str,
count: usize,
selected: bool,
) -> egui::Response {
let color = if selected {
    palette.wa_chip_text()
} else {
    palette.secondary
};
let painter = ui.painter();
let text = painter.layout_no_wrap(label.to_owned(), theme::medium(14.0), color);
let number =
    (count > 0).then(|| painter.layout_no_wrap(count.to_string(), theme::regular(13.0), color));
let gap = 5.0;
let dot_width = if dot.is_some() { 8.0 + gap } else { 0.0 };
let width =
    dot_width + text.size().x + number.as_ref().map_or(0.0, |number| gap + number.size().x);
let (rect, response) = ui.allocate_exact_size(vec2(width + 26.0, 34.0), Sense::click());
theme::reveal_focus(&response);
theme::focus_outline(ui, response.id, rect, rect.height() / 2.0);
if ui.is_rect_visible(rect) {
    let radius = rect.height() / 2.0;
    let hover_t = crate::motion::hover(ui.ctx(), response.id.with("hover"), response.hovered());
    if selected {
        ui.painter()
            .rect_filled(rect, radius, palette.wa_chip_fill());
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.15, palette.accent.gamma_multiply(0.45)),
            egui::StrokeKind::Inside,
        );
    } else {
        let (hover_col, edge) = if palette.vibrant() {
            (
                palette.tint(theme::TINT_HOVER),
                palette.tint(theme::TINT_SELECTED + theme::TINT_HOVER),
            )
        } else {
            (palette.surface_hover, palette.glass_border().color)
        };
        if hover_t > 0.001 {
            ui.painter()
                .rect_filled(rect, radius, hover_col.gamma_multiply(hover_t));
        }
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, edge),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(dot) = dot {
        ui.painter()
            .circle_filled(pos2(rect.left() + 14.0, rect.center().y), 4.0, dot);
    }
    let mut pos = pos2(
        rect.left() + 13.0 + dot_width,
        rect.center().y - text.size().y / 2.0,
    );
    let advance = text.size().x + gap;
    ui.painter().galley(pos, text, color);
    if let Some(number) = number {
        pos.x += advance;
        pos.y = rect.center().y - number.size().y / 2.0;
        ui.painter().galley(pos, number, color);
    }
}
response.widget_info(|| {
    let label = if count > 0 {
        format!("{label}, {count} unread")
    } else {
        label.to_owned()
    };
    egui::WidgetInfo::selected(
        egui::WidgetType::SelectableLabel,
        ui.is_enabled(),
        selected,
        label,
    )
});
response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
