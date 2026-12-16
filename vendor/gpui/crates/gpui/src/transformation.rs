use crate::{
    Bounds, Pixels, Point, Radians, ScaledPixels, Size, ease_in_out, ease_out_quint, heartbeat,
    linear, point, px, quadratic, radians, size,
};
use gpui_util::canonical_float_bits;
use std::{f32::consts::TAU, time::Duration};

/// A transformation that can be applied to an element: a 3×3 matrix acting on points
/// `(x, y, 1)`, in device pixels.
///
/// It's affine unless its bottom row, `perspective` and `w`, differs from `[0, 0, 1]`. Then it
/// projects, like a CSS 3D transformation flattened onto the screen: a point `p` lands at
/// `(rotation_scale · p + translation) / w(p)`, with `w(p) = perspective · p + w`. Points
/// where `w(p) <= 0` are behind the viewer and aren't drawn.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct TransformationMatrix {
    /// 2x2 matrix containing rotation and scale,
    /// stored row-major
    pub rotation_scale: [[f32; 2]; 2],
    /// translation vector
    pub translation: [f32; 2],
    /// How a point's `x` and `y` change its `w`; zero unless it projects.
    pub perspective: [f32; 2],
    /// A point's `w` at the origin; one unless it projects.
    pub w: f32,
    /// Keeps the size a multiple of 8 bytes, as shaders lay it out.
    pub pad: f32,
}

impl PartialEq for TransformationMatrix {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            rotation_scale,
            translation,
            perspective,
            w,
            pad: _,
        } = self;
        rotation_scale.map(|row| row.map(canonical_float_bits))
            == other
                .rotation_scale
                .map(|row| row.map(canonical_float_bits))
            && translation.map(canonical_float_bits) == other.translation.map(canonical_float_bits)
            && perspective.map(canonical_float_bits) == other.perspective.map(canonical_float_bits)
            && canonical_float_bits(*w) == canonical_float_bits(other.w)
    }
}

impl Eq for TransformationMatrix {}

/// Points closer to the viewer's plane than this `w` are treated as behind it.
const MIN_W: f32 = 1e-6;

impl TransformationMatrix {
    /// The unit matrix, has no effect.
    pub fn unit() -> Self {
        Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [0.0, 0.0],
            perspective: [0.0, 0.0],
            w: 1.0,
            pad: 0.0,
        }
    }

    /// Whether it maps lines to lines without projecting: its bottom row is `[0, 0, 1]`.
    #[inline]
    pub fn is_affine(&self) -> bool {
        self.perspective == [0.0, 0.0] && self.w == 1.0
    }

    /// Move the origin by a given point
    pub fn translate(self, point: Point<ScaledPixels>) -> Self {
        self.compose(Self {
            translation: [point.x.0, point.y.0],
            ..Self::unit()
        })
    }

    /// Clockwise rotation in radians around the origin
    pub fn rotate(self, angle: Radians) -> Self {
        self.compose(Self {
            rotation_scale: [
                [angle.0.cos(), -angle.0.sin()],
                [angle.0.sin(), angle.0.cos()],
            ],
            ..Self::unit()
        })
    }

    /// Scale around the origin
    pub fn scale(self, size: Size<f32>) -> Self {
        self.compose(Self {
            rotation_scale: [[size.width, 0.0], [0.0, size.height]],
            ..Self::unit()
        })
    }

    /// Perform matrix multiplication with another transformation
    /// to produce a new transformation that is the result of
    /// applying both transformations: first, `other`, then `self`.
    #[inline]
    pub fn compose(self, other: TransformationMatrix) -> TransformationMatrix {
        if other == Self::unit() {
            return self;
        }
        if !self.is_affine() || !other.is_affine() {
            return Self::from_rows(multiply(self.rows(), other.rows()));
        }
        // Perform matrix multiplication
        TransformationMatrix {
            rotation_scale: [
                [
                    self.rotation_scale[0][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][0],
                    self.rotation_scale[0][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][1],
                ],
                [
                    self.rotation_scale[1][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][0],
                    self.rotation_scale[1][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][1],
                ],
            ],
            translation: [
                self.translation[0]
                    + self.rotation_scale[0][0] * other.translation[0]
                    + self.rotation_scale[0][1] * other.translation[1],
                self.translation[1]
                    + self.rotation_scale[1][0] * other.translation[0]
                    + self.rotation_scale[1][1] * other.translation[1],
            ],
            ..Self::unit()
        }
    }

    fn rows(&self) -> [[f32; 3]; 3] {
        let [[xx, xy], [yx, yy]] = self.rotation_scale;
        let [tx, ty] = self.translation;
        let [px, py] = self.perspective;
        [[xx, xy, tx], [yx, yy, ty], [px, py, self.w]]
    }

    /// A matrix from its rows. One whose bottom row has become `[0, 0, w]` is divided by `w`,
    /// so that it's affine again.
    fn from_rows(rows: [[f32; 3]; 3]) -> Self {
        let [[xx, xy, tx], [yx, yy, ty], [px, py, w]] = rows;
        let divisor = if px == 0.0 && py == 0.0 && w > 0.0 {
            w
        } else {
            1.0
        };
        Self {
            rotation_scale: [[xx / divisor, xy / divisor], [yx / divisor, yy / divisor]],
            translation: [tx / divisor, ty / divisor],
            perspective: [px, py],
            w: w / divisor,
            pad: 0.0,
        }
    }

    /// Where `point` lands, and its `w` there, which isn't positive behind the viewer.
    fn project_point(&self, x: f32, y: f32) -> (f32, f32, f32) {
        let [[xx, xy], [yx, yy]] = self.rotation_scale;
        let [tx, ty] = self.translation;
        let w = self.perspective[0] * x + self.perspective[1] * y + self.w;
        ((xx * x + xy * y + tx) / w, (yx * x + yy * y + ty) / w, w)
    }

    /// The smallest bounds that contain `bounds` once it is transformed. If part of it is
    /// behind the viewer, it reaches to infinity, and these bounds are as large as can be.
    pub fn transform_bounds(&self, bounds: Bounds<ScaledPixels>) -> Bounds<ScaledPixels> {
        if *self == Self::unit() {
            return bounds;
        }
        let corners = [
            bounds.origin,
            bounds.top_right(),
            bounds.bottom_left(),
            bounds.bottom_right(),
        ];
        let corners = if self.is_affine() {
            let [[xx, xy], [yx, yy]] = self.rotation_scale;
            let [translate_x, translate_y] = self.translation;
            corners.map(|corner| {
                Point::new(
                    ScaledPixels(xx * corner.x.0 + xy * corner.y.0 + translate_x),
                    ScaledPixels(yx * corner.x.0 + yy * corner.y.0 + translate_y),
                )
            })
        } else {
            let mut behind = false;
            let corners = corners.map(|corner| {
                let (x, y, w) = self.project_point(corner.x.0, corner.y.0);
                behind |= !(w > MIN_W);
                Point::new(ScaledPixels(x), ScaledPixels(y))
            });
            if behind {
                const FAR: f32 = 1e9;
                return Bounds::from_corners(
                    Point::new(ScaledPixels(-FAR), ScaledPixels(-FAR)),
                    Point::new(ScaledPixels(FAR), ScaledPixels(FAR)),
                );
            }
            corners
        };
        let [first, rest @ ..] = corners;
        let top_left = rest.iter().fold(first, |min, corner| min.min(corner));
        let bottom_right = rest.iter().fold(first, |max, corner| max.max(corner));
        Bounds::from_corners(top_left, bottom_right)
    }

    /// How many device pixels a pixel along each local axis covers at `point`: the lengths of
    /// the images of the axes there. Constant unless it projects; `[1, 1]` behind the viewer.
    pub fn axis_scales_at(&self, point: Point<ScaledPixels>) -> [f32; 2] {
        let [[xx, xy], [yx, yy]] = self.rotation_scale;
        if self.is_affine() {
            return [xx.hypot(yx), xy.hypot(yy)];
        }
        let (x, y, w) = self.project_point(point.x.0, point.y.0);
        if !(w > MIN_W) {
            return [1.0, 1.0];
        }
        // The derivative of (A p + t) / w(p): (A - projected ⊗ perspective) / w.
        let [px, py] = self.perspective;
        [
            (xx - x * px).hypot(yx - y * px) / w,
            (xy - x * py).hypot(yy - y * py) / w,
        ]
    }

    /// How much it scales areas at `point`. Constant unless it projects; one behind the viewer.
    pub fn area_scale_at(&self, point: Point<ScaledPixels>) -> f32 {
        let [[xx, xy], [yx, yy]] = self.rotation_scale;
        if self.is_affine() {
            return (xx * yy - xy * yx).abs();
        }
        let (x, y, w) = self.project_point(point.x.0, point.y.0);
        if !(w > MIN_W) {
            return 1.0;
        }
        let [px, py] = self.perspective;
        ((xx - x * px) * (yy - y * py) - (xy - x * py) * (yx - y * px)).abs() / (w * w)
    }

    /// Whether `point` is in front of the viewer (always, unless it projects).
    pub fn is_in_front(&self, point: Point<f32>) -> bool {
        self.perspective[0] * point.x + self.perspective[1] * point.y + self.w > MIN_W
    }

    /// Apply transformation to a point, mainly useful for debugging. A point behind the
    /// viewer (see [`Self::is_in_front`]) lands nowhere meaningful.
    pub fn apply(&self, point: Point<Pixels>) -> Point<Pixels> {
        if !self.is_affine() {
            let (x, y, _) = self.project_point(point.x.0, point.y.0);
            return Point::new(x.into(), y.into());
        }
        let input = [point.x.0, point.y.0];
        let mut output = self.translation;
        for (i, output_cell) in output.iter_mut().enumerate() {
            for (k, input_cell) in input.iter().enumerate() {
                *output_cell += self.rotation_scale[i][k] * *input_cell;
            }
        }
        Point::new(output[0].into(), output[1].into())
    }
}

fn multiply<const N: usize>(a: [[f32; N]; N], b: [[f32; N]; N]) -> [[f32; N]; N] {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| (0..N).map(|k| a[row][k] * b[k][column]).sum())
    })
}

/// A CSS 3D transformation: a 4×4 matrix acting on points `(x, y, z, 1)`, in device pixels,
/// with `z` toward the viewer.
///
/// Elements compose these to place themselves in 3D, then [`Self::project`] drops `z` to draw
/// on the screen. [`Self::flatten`] does what CSS does to an element that doesn't preserve 3D
/// (`transform-style: flat`): its children are drawn on its plane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransformationMatrix3d {
    /// Row-major.
    rows: [[f32; 4]; 4],
}

impl Default for TransformationMatrix3d {
    fn default() -> Self {
        Self::unit()
    }
}

impl From<TransformationMatrix> for TransformationMatrix3d {
    /// The 2D transformation of the plane `z = 0`, leaving `z` as it is.
    fn from(matrix: TransformationMatrix) -> Self {
        let [[xx, xy], [yx, yy]] = matrix.rotation_scale;
        let [tx, ty] = matrix.translation;
        let [px, py] = matrix.perspective;
        Self {
            rows: [
                [xx, xy, 0.0, tx],
                [yx, yy, 0.0, ty],
                [0.0, 0.0, 1.0, 0.0],
                [px, py, 0.0, matrix.w],
            ],
        }
    }
}

impl TransformationMatrix3d {
    /// The unit matrix, has no effect.
    pub fn unit() -> Self {
        Self::from(TransformationMatrix::unit())
    }

    /// Applies `other` first, then `self`.
    pub fn compose(self, other: Self) -> Self {
        Self {
            rows: multiply(self.rows, other.rows),
        }
    }

    /// Move the origin by `(x, y, z)`.
    pub fn translate(self, x: f32, y: f32, z: f32) -> Self {
        let mut other = Self::unit();
        other.rows[0][3] = x;
        other.rows[1][3] = y;
        other.rows[2][3] = z;
        self.compose(other)
    }

    /// Scale around the origin.
    pub fn scale(self, x: f32, y: f32, z: f32) -> Self {
        let mut other = Self::unit();
        other.rows[0][0] = x;
        other.rows[1][1] = y;
        other.rows[2][2] = z;
        self.compose(other)
    }

    /// Rotate around the x axis, like CSS `rotateX()`: a positive angle tips the top away.
    pub fn rotate_x(self, angle: Radians) -> Self {
        let (sin, cos) = angle.0.sin_cos();
        let mut other = Self::unit();
        other.rows[1][1] = cos;
        other.rows[1][2] = -sin;
        other.rows[2][1] = sin;
        other.rows[2][2] = cos;
        self.compose(other)
    }

    /// Rotate around the y axis, like CSS `rotateY()`: a positive angle turns the right side
    /// away.
    pub fn rotate_y(self, angle: Radians) -> Self {
        let (sin, cos) = angle.0.sin_cos();
        let mut other = Self::unit();
        other.rows[0][0] = cos;
        other.rows[0][2] = sin;
        other.rows[2][0] = -sin;
        other.rows[2][2] = cos;
        self.compose(other)
    }

    /// Clockwise rotation around the z axis, like [`TransformationMatrix::rotate`].
    pub fn rotate_z(self, angle: Radians) -> Self {
        self.compose(TransformationMatrix::unit().rotate(angle).into())
    }

    /// A viewer `distance` away from the plane `z = 0`, in front of the origin, like CSS
    /// `perspective()`: what's nearer is shown larger.
    pub fn perspective(self, distance: f32) -> Self {
        let mut other = Self::unit();
        other.rows[3][2] = -1.0 / distance;
        self.compose(other)
    }

    /// Drops what it does to and with `z`, as CSS does to an element that doesn't preserve 3D:
    /// what's drawn after it is drawn on its plane.
    pub fn flatten(mut self) -> Self {
        for i in 0..4 {
            self.rows[2][i] = 0.0;
            self.rows[i][2] = 0.0;
        }
        self.rows[2][2] = 1.0;
        self
    }

    /// The transformation of the plane `z = 0` onto the screen.
    pub fn project(&self) -> TransformationMatrix {
        let [[xx, xy, _, tx], [yx, yy, _, ty], _, [px, py, _, w]] = self.rows;
        TransformationMatrix::from_rows([[xx, xy, tx], [yx, yy, ty], [px, py, w]])
    }

    /// Whether the back of the plane `z = 0` faces the viewer, like CSS
    /// `backface-visibility` decides: its normal, transformed, points away.
    pub fn faces_away(&self) -> bool {
        let rows = self.rows.map(|row| row.map(f64::from));
        // The determinant of `rows` without row `skip_row` and column `skip_column`.
        let minor = |skip_row: usize, skip_column: usize| {
            let pick = |skip: usize| {
                let mut kept = [0; 3];
                for (slot, index) in (0..4).filter(|&i| i != skip).enumerate() {
                    kept[slot] = index;
                }
                kept
            };
            let (r, c) = (pick(skip_row), pick(skip_column));
            let m = |row: usize, column: usize| rows[r[row]][c[column]];
            m(0, 0) * (m(1, 1) * m(2, 2) - m(1, 2) * m(2, 1))
                - m(0, 1) * (m(1, 0) * m(2, 2) - m(1, 2) * m(2, 0))
                + m(0, 2) * (m(1, 0) * m(2, 1) - m(1, 1) * m(2, 0))
        };
        let determinant: f64 = (0..4)
            .map(|column| {
                let sign = if column % 2 == 0 { 1.0 } else { -1.0 };
                sign * rows[0][column] * minor(0, column)
            })
            .sum();
        // The normal (0, 0, 1) transformed has the sign of the inverse's (2, 2) entry: its
        // cofactor over the determinant.
        minor(2, 2) * determinant < 0.0
    }
}

impl Default for TransformationMatrix {
    fn default() -> Self {
        Self::unit()
    }
}

/// A transformation to apply to an SVG element.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transformation {
    scale: Size<f32>,
    translate: Point<Pixels>,
    rotate: Radians,
    alpha: f32,
}

impl Default for Transformation {
    fn default() -> Self {
        Self {
            scale: size(1.0, 1.0),
            translate: point(px(0.0), px(0.0)),
            rotate: radians(0.0),
            alpha: 1.0,
        }
    }
}

impl Transformation {
    /// Create a new Transformation with the specified scale along each axis.
    pub fn scale(scale: Size<f32>) -> Self {
        Self {
            scale,
            ..Self::default()
        }
    }

    /// Create a new Transformation with the specified translation.
    pub fn translate(translate: Point<Pixels>) -> Self {
        Self {
            translate,
            ..Self::default()
        }
    }

    /// Create a new Transformation with the specified rotation in radians.
    pub fn rotate(rotate: impl Into<Radians>) -> Self {
        let rotate = rotate.into();
        Self {
            rotate,
            ..Self::default()
        }
    }

    /// Create a new Transformation that multiplies the SVG's alpha by `alpha`.
    pub fn alpha(alpha: f32) -> Self {
        Self {
            alpha,
            ..Self::default()
        }
    }

    /// Update the alpha factor of this transformation. Unlike an element's
    /// opacity, this only applies to the SVG itself.
    pub fn with_alpha(mut self, alpha: f32) -> Self {
        self.alpha = alpha;
        self
    }

    pub(crate) fn alpha_factor(&self) -> f32 {
        self.alpha
    }

    /// Update the scaling factor of this transformation.
    pub fn with_scaling(mut self, scale: Size<f32>) -> Self {
        self.scale = scale;
        self
    }

    /// Update the translation value of this transformation.
    pub fn with_translation(mut self, translate: Point<Pixels>) -> Self {
        self.translate = translate;
        self
    }

    /// Update the rotation angle of this transformation.
    pub fn with_rotation(mut self, rotate: impl Into<Radians>) -> Self {
        self.rotate = rotate.into();
        self
    }

    pub(crate) fn into_matrix(
        self,
        center: Point<Pixels>,
        scale_factor: f32,
    ) -> TransformationMatrix {
        //Note: if you read this as a sequence of matrix multiplications, start from the bottom
        TransformationMatrix::unit()
            .translate(center.scale(scale_factor) + self.translate.scale(scale_factor))
            .rotate(self.rotate)
            .scale(self.scale)
            .translate(center.scale(-scale_factor))
    }
}

/// How a value's rate of change varies over one pass of a [`TimedTransformation`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Easing {
    /// A constant rate.
    #[default]
    Linear,
    /// Starts slowly and accelerates.
    Quadratic,
    /// Starts and ends slowly, and speeds up in the middle.
    EaseInOut,
    /// Starts quickly and decelerates to a stop.
    EaseOutQuint,
    /// Two quick beats, a strong one then a weaker one, followed by a rest.
    /// Unlike the other easings it ends where it started, so the value
    /// reaches `to` at the first beat and is back at `from` by the end.
    Heartbeat,
}

impl Easing {
    fn apply(self, delta: f32) -> f32 {
        match self {
            Easing::Linear => linear(delta),
            Easing::Quadratic => quadratic(delta),
            Easing::EaseInOut => ease_in_out(delta),
            Easing::EaseOutQuint => ease_out_quint()(delta),
            Easing::Heartbeat => heartbeat(delta),
        }
    }
}

/// A [`Transformation`] that repeatedly moves from one pose to another over a
/// period, for [`crate::Svg::with_timed_transformation`].
///
/// Each value of the transformation has its own [`Easing`], so for example an
/// SVG can grow quickly at first while fading at a constant rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimedTransformation {
    period: Duration,
    from: Transformation,
    to: Transformation,
    scale_easing: Easing,
    translation_easing: Easing,
    rotation_easing: Easing,
    alpha_easing: Easing,
    alternate: bool,
    min_frame_interval: Option<Duration>,
}

impl TimedTransformation {
    /// Create a timed transformation that repeats every `period`. It animates
    /// nothing until [`Self::from`] and [`Self::to`] differ.
    pub fn new(period: Duration) -> Self {
        Self {
            period,
            from: Transformation::default(),
            to: Transformation::default(),
            scale_easing: Easing::Linear,
            translation_easing: Easing::Linear,
            rotation_easing: Easing::Linear,
            alpha_easing: Easing::Linear,
            alternate: false,
            min_frame_interval: None,
        }
    }

    /// Create a timed transformation that turns `from` clockwise, one full
    /// turn per `period`.
    pub fn rotation(period: Duration, from: Transformation) -> Self {
        Self::new(period)
            .from(from)
            .to(from.with_rotation(radians(from.rotate.0 + TAU)))
    }

    pub(crate) fn initial(&self) -> Transformation {
        self.from
    }

    pub(crate) fn is_animated(&self) -> bool {
        !self.period.is_zero() && self.from != self.to
    }

    /// Set the transformation at the start of each period.
    pub fn from(mut self, transformation: Transformation) -> Self {
        self.from = transformation;
        self
    }

    /// Set the transformation reached at the end of each period.
    pub fn to(mut self, transformation: Transformation) -> Self {
        self.to = transformation;
        self
    }

    /// Set the easing of every value.
    pub fn with_easing(mut self, easing: Easing) -> Self {
        self.scale_easing = easing;
        self.translation_easing = easing;
        self.rotation_easing = easing;
        self.alpha_easing = easing;
        self
    }

    /// Set the easing of the scale.
    pub fn with_scale_easing(mut self, easing: Easing) -> Self {
        self.scale_easing = easing;
        self
    }

    /// Set the easing of the translation.
    pub fn with_translation_easing(mut self, easing: Easing) -> Self {
        self.translation_easing = easing;
        self
    }

    /// Set the easing of the rotation.
    pub fn with_rotation_easing(mut self, easing: Easing) -> Self {
        self.rotation_easing = easing;
        self
    }

    /// Set the easing of the alpha.
    pub fn with_alpha_easing(mut self, easing: Easing) -> Self {
        self.alpha_easing = easing;
        self
    }

    /// Move from the start to the end and back again within each period,
    /// instead of jumping back to the start.
    pub fn alternate(mut self) -> Self {
        self.alternate = true;
        self
    }

    /// Present at most `max_fps` frames per second while nothing but timed
    /// transformations needs a frame. The least restrictive limit in a window
    /// wins. Values that are not finite and positive are ignored.
    pub fn with_max_fps(mut self, max_fps: f32) -> Self {
        if max_fps.is_finite() && max_fps > 0.0 {
            self.min_frame_interval = Some(Duration::from_secs_f64(1.0 / max_fps as f64));
        }
        self
    }

    pub(crate) fn min_frame_interval(&self) -> Option<Duration> {
        self.min_frame_interval
    }

    /// The transformation `elapsed` time after the animation clock started.
    pub(crate) fn at(&self, elapsed: Duration) -> Transformation {
        let period_nanos = self.period.as_nanos();
        if period_nanos == 0 {
            return self.from;
        }
        let mut delta = Duration::from_nanos((elapsed.as_nanos() % period_nanos) as u64)
            .as_secs_f32()
            / self.period.as_secs_f32();
        if self.alternate {
            delta = 1.0 - (2.0 * delta - 1.0).abs();
        }

        let interpolate =
            |from: f32, to: f32, easing: Easing| from + (to - from) * easing.apply(delta);
        let (from, to) = (self.from, self.to);
        Transformation {
            scale: size(
                interpolate(from.scale.width, to.scale.width, self.scale_easing),
                interpolate(from.scale.height, to.scale.height, self.scale_easing),
            ),
            translate: point(
                px(interpolate(
                    from.translate.x.0,
                    to.translate.x.0,
                    self.translation_easing,
                )),
                px(interpolate(
                    from.translate.y.0,
                    to.translate.y.0,
                    self.translation_easing,
                )),
            ),
            rotate: radians(interpolate(
                from.rotate.0,
                to.rotate.0,
                self.rotation_easing,
            )),
            alpha: interpolate(from.alpha, to.alpha, self.alpha_easing),
        }
    }
}

impl From<Transformation> for TimedTransformation {
    /// A timed transformation that stays at `transformation`.
    fn from(transformation: Transformation) -> Self {
        Self::new(Duration::ZERO)
            .from(transformation)
            .to(transformation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Point<Pixels>, b: (f32, f32)) -> bool {
        (a.x.0 - b.0).abs() < 1e-3 && (a.y.0 - b.1).abs() < 1e-3
    }

    #[test]
    fn perspective_foreshortens_what_turns_away() {
        // A viewer 100 px in front of the origin; the plane turned 60° about the y axis.
        let matrix = TransformationMatrix3d::unit()
            .perspective(100.)
            .rotate_y(Radians(60f32.to_radians()))
            .project();
        assert!(!matrix.is_affine());
        // x = 10 turns to (5, z = -8.66): w = 1.0866, so it lands at 5 / 1.0866.
        assert!(near(matrix.apply(point(px(10.), px(4.))), (4.6015, 3.6812)));
        // The near side (x < 0) is larger than the far side.
        let far = matrix.apply(point(px(10.), px(10.)));
        let near_side = matrix.apply(point(px(-10.), px(10.)));
        assert!(near_side.y.0 > far.y.0);
    }

    #[test]
    fn composing_with_flat_transformations_stays_affine() {
        let flat = TransformationMatrix3d::unit()
            .perspective(500.)
            .translate(3., 4., 0.)
            .rotate_z(Radians(0.5))
            .project();
        assert!(flat.is_affine());
        assert_eq!(
            flat,
            TransformationMatrix::unit()
                .translate(point(ScaledPixels(3.), ScaledPixels(4.)))
                .rotate(Radians(0.5))
        );
    }

    #[test]
    fn only_a_turned_back_faces_away() {
        let turned = |degrees: f32| {
            TransformationMatrix3d::unit()
                .perspective(800.)
                .rotate_y(Radians(degrees.to_radians()))
        };
        assert!(!turned(30.).faces_away());
        assert!(turned(120.).faces_away());
        assert!(turned(180.).faces_away());
        assert!(!turned(360.).faces_away());
        // A mirror isn't a back: CSS shows scale(-1) content.
        assert!(
            !TransformationMatrix3d::unit()
                .scale(-1., 1., 1.)
                .faces_away()
        );
        // A flattened mirror above doesn't turn the back of what's turned under it.
        let mirrored = TransformationMatrix3d::unit().scale(-1., 1., 1.).flatten();
        assert!(mirrored.compose(turned(150.)).faces_away());
    }

    #[test]
    fn bounds_reaching_behind_the_viewer_are_unbounded() {
        // Tipped toward a viewer 100 px away, the top of a 300 px tall box passes behind it.
        let matrix = TransformationMatrix3d::unit()
            .perspective(100.)
            .rotate_x(Radians(-70f32.to_radians()))
            .project();
        let bounds = Bounds::new(
            point(ScaledPixels(-50.), ScaledPixels(-300.)),
            size(ScaledPixels(100.), ScaledPixels(300.)),
        );
        let transformed = matrix.transform_bounds(bounds);
        assert!(transformed.size.width.0 >= 1e9 && transformed.size.height.0 >= 1e9);
        // Its bottom part alone, in front of the viewer, is bounded.
        let bottom = Bounds::new(
            point(ScaledPixels(-50.), ScaledPixels(-50.)),
            size(ScaledPixels(100.), ScaledPixels(50.)),
        );
        assert!(matrix.transform_bounds(bottom).size.width.0 < 1e4);
    }
}
