/// One step of an outline: a straight line or a cubic Bézier curve to a
/// point, its control points before it.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    Line([f32; 2]),
    Cubic([f32; 2], [f32; 2], [f32; 2]),
}

/// A single line's corner radius (`mac-bubble.pdf`: `0 13.5 m` to
/// `13.5 27`).
pub const PILL_RADIUS: f32 = 13.5;
/// How far a multi-line balloon's continuous corner reaches along each
/// edge (`mac-bubble-multiline.pdf`: `14 0` to `0 14`).
pub const CORNER: f32 = 14.0;
/// Where a circular corner's control points sit, as a share of its
/// radius from the corner: Apple's own `6.044156` of `13.5`.
pub const ARC_HANDLE: f32 = 6.044_156 / 13.5;
/// A continuous corner from the point [`CORNER`] along one edge to the
/// point as far along the other, `[along the first, along the second]`
/// from the corner itself. Three cubics, symmetric about the diagonal.
pub const CONTINUOUS: [Step; 3] = [
    Step::Cubic(
        [11.29805, 0.0],
        [8.841_847, 0.654_906_2],
        [6.767_773, 1.828_331],
    ),
    Step::Cubic(
        [4.693_699, 3.001_756],
        [3.001_756, 4.693_699],
        [1.828_331, 6.767_773],
    ),
    Step::Cubic([0.654_906_2, 8.841_847], [0.0, 11.29805], [0.0, 14.0]),
];
/// How high above the bottom edge the side leaves its straight line and
/// curls into the tail.
pub const TAIL_RISE: f32 = 10.5;
/// The tail, from [`TAIL_RISE`] up the side to its tip and back along
/// its underside to the bottom edge, 2.2 points out: pronounced enough to
/// read clearly on both text and full-bleed media bubbles.
pub const TAIL: [Step; 5] = [
    Step::Cubic([0.0, 8.2], [0.45, 5.8], [1.45, 4.15]),
    Step::Line([1.75, 3.7]),
    Step::Cubic([3.1, 2.05], [4.95, 1.2], [6.2, 0.92]),
    Step::Cubic([6.75, 0.80], [7.20, 0.72], [TIP[0], TIP[1]]),
    Step::Cubic([6.55, 0.24], [4.2, 0.0], [2.2, 0.0]),
];
/// The tail's tip: how far past the body's side it reaches, and how
/// high above the bottom edge.
pub const TIP: [f32; 2] = [7.6, 0.44];
/// Under a single line's tail, the notch back up into the body and its
/// rounded corner down to the bottom edge, [`PILL_RADIUS`] in.
pub const PILL_NOTCH: [Step; 2] = [
    Step::Cubic(
        [-0.76855, 0.0],
        [-3.27432, 1.125_069],
        [-5.08506, 2.942_948],
    ),
    Step::Cubic([-7.39191, 1.101_345], [-10.31734, 0.0], [-PILL_RADIUS, 0.0]),
];
/// The same notch under several lines, which joins the continuous
/// corner's last two curves, [`CORNER`] in.
pub const MULTILINE_NOTCH: [Step; 3] = [
    Step::Cubic(
        [-0.77363, 0.0],
        [-3.28353, 1.129_208],
        [-5.09503, 2.952_977],
    ),
    Step::Cubic(
        [-5.61882, 2.537_802],
        [-6.17784, 2.162_092],
        [-6.76777, 1.828_331],
    ),
    Step::Cubic([-8.84185, 0.654_906_2], [-11.29805, 0.0], [-CORNER, 0.0]),
];
/// The body of the single-line image: 38 by 27 points.
pub const PILL_SIZE: [f32; 2] = [38.0, 27.0];
/// The tallest balloon still drawn as a single line. Messages picks the
/// image by its line count: one line of its 13 pt text is 29.3 points
/// high with the 7 point insets above and below it
/// (`CKUIBehaviorMac.textBalloonPillContentInsets`), two are 44.6; WhatsappBro
/// splits the difference.
pub const SINGLE_LINE_MAX: f32 = 37.0;
