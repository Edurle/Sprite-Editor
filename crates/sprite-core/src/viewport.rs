//! Where the sheet sits on screen and how large its pixels are.
//!
//! Pure arithmetic in canvas device pixels: `scale` is how many device pixels
//! one sheet pixel takes.

/// Device pixels per sheet pixel at each zoom step, smallest first.
pub const STEPS: [f32; 15] = [
    0.125, 0.25, 0.5, 1.0, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0,
];

/// How close a scale must be to a step to count as that step.
const NEAR: f32 = 1e-3;

/// Where the sheet's top-left corner sits on the canvas, and how much each of its pixels is enlarged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    /// Canvas device pixels from the canvas's left edge to the sheet's left edge.
    pub x: f32,
    /// Canvas device pixels from the canvas's top edge to the sheet's top edge.
    pub y: f32,
    /// Device pixels per sheet pixel.
    pub scale: f32,
}

impl Viewport {
    /// A viewport with its sheet's corner at (`x`, `y`).
    pub const fn new(x: f32, y: f32, scale: f32) -> Self {
        Self { x, y, scale }
    }

    /// The view that fits a `sheet_w x sheet_h` sheet inside a `view_w x view_h` canvas with `margin` spare on every side, centred and never enlarging past `max_scale`.
    pub fn fitted(
        view_w: f32,
        view_h: f32,
        sheet_w: f32,
        sheet_h: f32,
        margin: f32,
        max_scale: f32,
    ) -> Self {
        let scale = Self::fit_scale(view_w, view_h, sheet_w, sheet_h, margin).min(max_scale);
        let (w, h) = (sheet_w * scale, sheet_h * scale);
        Self::new(
            ((view_w - w) / 2.0).round(),
            ((view_h - h) / 2.0).round(),
            scale,
        )
    }

    /// The largest scale that fits a `sheet_w x sheet_h` sheet in a `view_w x view_h` canvas, with `margin` spare on every side.
    pub fn fit_scale(
        view_w: f32,
        view_h: f32,
        sheet_w: f32,
        sheet_h: f32,
        margin: f32,
    ) -> f32 {
        let room_w = (view_w - 2.0 * margin).max(1.0);
        let room_h = (view_h - 2.0 * margin).max(1.0);
        (room_w / sheet_w.max(1.0)).min(room_h / sheet_h.max(1.0))
    }

    /// The view that shows a `sheet_w x sheet_h` sheet at `scale` in the middle of a `view_w x view_h` canvas.
    pub fn centred(
        view_w: f32,
        view_h: f32,
        sheet_w: f32,
        sheet_h: f32,
        scale: f32,
    ) -> Self {
        Self::new(
            ((view_w - sheet_w * scale) / 2.0).round(),
            ((view_h - sheet_h * scale) / 2.0).round(),
            scale,
        )
    }

    /// The view scaled by `factor` about the canvas point `anchor`, which stays over the same sheet pixel.
    pub fn zoomed(&self, factor: f32, anchor: (f32, f32)) -> Self {
        let (ax, ay) = anchor;
        Self::new(
            ax - (ax - self.x) * factor,
            ay - (ay - self.y) * factor,
            self.scale * factor,
        )
    }

    /// The view moved by (`dx`, `dy`) canvas pixels.
    pub fn panned(&self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.scale)
    }

    /// The same view with its corner on a whole device pixel, so sheet pixels land on pixel edges.
    pub fn snapped(self) -> Self {
        Self::new(self.x.round(), self.y.round(), self.scale)
    }

    /// The sheet point under the canvas point (`cx`, `cy`).
    pub fn to_sheet(&self, cx: f32, cy: f32) -> (f32, f32) {
        (
            (cx - self.x) / self.scale,
            (cy - self.y) / self.scale,
        )
    }

    /// The canvas point under the sheet point (`sx`, `sy`).
    pub fn to_canvas(&self, sx: f32, sy: f32) -> (f32, f32) {
        (self.x + sx * self.scale, self.y + sy * self.scale)
    }
}

/// The zoom step next to `scale`: the first one above it when `up`, the last one below it otherwise. `None` at an end of the ladder.
pub fn step_from(scale: f32, up: bool) -> Option<f32> {
    if up {
        STEPS.iter().copied().find(|step| *step > scale * (1.0 + NEAR))
    } else {
        STEPS
            .iter()
            .rev()
            .copied()
            .find(|step| *step < scale * (1.0 - NEAR))
    }
}

#[cfg(test)]
mod tests {
    use super::{STEPS, Viewport, step_from};

    #[test]
    fn zooming_keeps_the_anchor_on_its_sheet_pixel() {
        let view = Viewport::new(-40.0, 300.0, 2.0);
        let anchor = (250.0, 90.0);
        let (sx, sy) = view.to_sheet(anchor.0, anchor.1);
        let zoomed = view.zoomed(3.0, anchor);
        let (ax, ay) = zoomed.to_canvas(sx, sy);
        assert!((ax - anchor.0).abs() < 1e-3 && (ay - anchor.1).abs() < 1e-3, "{ax} {ay}");
        assert_eq!(zoomed.scale, 6.0);
    }

    #[test]
    fn to_sheet_and_to_canvas_undo_each_other() {
        let view = Viewport::new(17.0, -5.0, 4.0);
        let (cx, cy) = view.to_canvas(3.5, 2.25);
        assert_eq!((cx, cy), (31.0, 4.0));
        let (sx, sy) = view.to_sheet(cx, cy);
        assert_eq!((sx, sy), (3.5, 2.25));
    }

    #[test]
    fn fit_centres_the_sheet_and_stops_at_the_limit() {
        let view = Viewport::fitted(1000.0, 800.0, 1920.0, 3775.0, 24.0, 64.0);
        assert_eq!(view.scale, (800.0 - 48.0) / 3775.0);
        let (cx, cy) = view.to_canvas(960.0, 3775.0 / 2.0);
        assert!((cx - 500.0).abs() < 1.0 && (cy - 400.0).abs() < 1.0, "{cx} {cy}");

        let small = Viewport::fitted(1000.0, 800.0, 64.0, 32.0, 24.0, 2.0);
        assert_eq!(small.scale, 2.0, "a small sheet enlarges up to the limit");
        let one_to_one = Viewport::fitted(1000.0, 800.0, 64.0, 32.0, 24.0, 1.0);
        assert_eq!(one_to_one.scale, 1.0);
    }

    #[test]
    fn centring_puts_the_sheet_in_the_middle_at_any_scale() {
        let view = Viewport::centred(1000.0, 800.0, 300.0, 120.0, 2.0);
        assert_eq!(view, Viewport::new(200.0, 280.0, 2.0));
        // A sheet larger than the canvas hangs over both sides alike.
        let over = Viewport::centred(1000.0, 800.0, 3000.0, 1200.0, 2.0);
        assert_eq!(over, Viewport::new(-2500.0, -800.0, 2.0));
    }

    #[test]
    fn steps_walk_the_ladder_and_stop_at_its_ends() {
        assert_eq!(step_from(2.0, true), Some(3.0));
        assert_eq!(step_from(2.0, false), Some(1.0));
        assert_eq!(step_from(STEPS[14], true), None);
        assert_eq!(step_from(STEPS[0], false), None);
        assert_eq!(step_from(0.5, true), Some(1.0));
    }

    #[test]
    fn a_fractional_scale_steps_to_its_neighbours() {
        assert_eq!(step_from(0.2, true), Some(0.25));
        assert_eq!(step_from(0.2, false), Some(0.125));
        assert_eq!(step_from(2.999, true), Some(4.0), "close enough counts as 3");
    }

    #[test]
    fn snapping_puts_the_corner_on_a_device_pixel() {
        assert_eq!(Viewport::new(10.4, -7.6, 3.0).snapped(), Viewport::new(10.0, -8.0, 3.0));
    }
}
