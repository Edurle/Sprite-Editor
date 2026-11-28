//! What is drawn over the tiles: the slices' outlines and numbers, the selection, and the lines between pixels.

use std::collections::HashMap;

use gpui::{
    App, BorderStyle, Bounds, ContentMask, Corners, Edges, Hsla, Pixels, ShapedLine, TextAlign,
    Window, fill, point, px, quad, size, transparent_black,
};
use sprite_core::{Rect, Viewport};

use super::Drawn;

/// How tall a slice's number is, in points.
pub const NUMBER_SIZE: Pixels = px(10.0);

/// From this scale up, one device pixel to a sheet pixel, the lines between the sheet's pixels are drawn.
const GRID_AT: f32 = 16.0;

/// How long a handle is, in device pixels.
pub const HANDLE: f32 = 7.0;

/// Where a slice's handles sit: its four corners and the middles of its sides, as shares of its width and height.
pub const ANCHORS: [(f32, f32); 8] = [
    (0.0, 0.0),
    (0.5, 0.0),
    (1.0, 0.0),
    (0.0, 0.5),
    (1.0, 0.5),
    (0.0, 1.0),
    (0.5, 1.0),
    (1.0, 1.0),
];

/// The colours the overlay draws in.
#[derive(Clone, Copy, Debug)]
pub struct Ink {
    /// A slice's outline.
    pub line: Hsla,
    /// The line drawn just outside an outline, so that it reads on a sheet of any colour.
    pub shade: Hsla,
    /// The outline of the slice under the pointer.
    pub hovered: Hsla,
    /// The outline of a selected slice, and of the slice being drawn.
    pub selected: Hsla,
    /// The inside of a handle.
    pub handle: Hsla,
    /// A region the slicer left out as too small to be a frame.
    pub ignored: Hsla,
    /// A slice's number, and the patch it stands on.
    pub number: Hsla,
    pub ground: Hsla,
    /// The lines between the sheet's pixels, dark and light side by side.
    pub grid_dark: Hsla,
    pub grid_light: Hsla,
}

/// A rectangle of the sheet as it stands on the canvas: its left, top, right and bottom in canvas device pixels.
pub type Place = (f32, f32, f32, f32);

/// Where `rect` stands on the canvas, its edges on device pixels.
pub fn place(rect: Rect, viewport: Viewport) -> Place {
    let across = |at: f32| (viewport.x + at * viewport.scale).round();
    let down = |at: f32| (viewport.y + at * viewport.scale).round();
    (
        across(rect.x as f32),
        down(rect.y as f32),
        across(rect.right() as f32),
        down(rect.bottom() as f32),
    )
}

/// The part of the sheet a canvas of `view` device pixels shows at `viewport`, a pixel beyond its edges.
pub fn seen(viewport: Viewport, view: (f32, f32)) -> Rect {
    let sheet = |at: f32, from: f32| ((at - from) / viewport.scale).floor() as i32;
    Rect::from_corners(
        sheet(0.0, viewport.x) - 1,
        sheet(0.0, viewport.y) - 1,
        sheet(view.0, viewport.x) + 1,
        sheet(view.1, viewport.y) + 1,
    )
}

/// Canvas device pixels as points in the window: the canvas's place and the device pixels a point holds.
struct Scale {
    bounds: Bounds<Pixels>,
    factor: f32,
}

impl Scale {
    /// One device pixel.
    fn thin(&self) -> Pixels {
        px(1.0 / self.factor)
    }

    fn bounds(&self, place: Place) -> Bounds<Pixels> {
        let (ox, oy) = (
            f32::from(self.bounds.origin.x),
            f32::from(self.bounds.origin.y),
        );
        Bounds::new(
            point(
                px(ox + place.0 / self.factor),
                px(oy + place.1 / self.factor),
            ),
            size(
                px((place.2 - place.0) / self.factor),
                px((place.3 - place.1) / self.factor),
            ),
        )
    }
}

/// A hollow rectangle, a line `width` thick.
fn stroke(window: &mut Window, scale: &Scale, place: Place, width: Pixels, colour: Hsla) {
    window.paint_quad(quad(
        scale.bounds(place),
        Corners::default(),
        transparent_black(),
        Edges::all(width),
        colour,
        BorderStyle::Solid,
    ));
}

/// A filled rectangle.
fn patch(window: &mut Window, scale: &Scale, place: Place, colour: Hsla) {
    window.paint_quad(fill(scale.bounds(place), colour));
}

/// Draws the slices over the sheet, inside the canvas's `bounds` in the window.
pub fn paint(
    window: &mut Window,
    cx: &mut App,
    drawn: &Drawn,
    bounds: Bounds<Pixels>,
    viewport: Viewport,
    scale_factor: f32,
    ink: &Ink,
    labels: &HashMap<usize, ShapedLine>,
) {
    let scale = Scale {
        bounds,
        factor: scale_factor,
    };
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for rect in &drawn.ignored {
            if !rect.intersects(drawn.seen) {
                continue;
            }
            let (x0, y0, x1, y1) = place(*rect, viewport);
            // However small the region, its mark can be seen.
            patch(
                window,
                &scale,
                (x0, y0, x1.max(x0 + 3.0), y1.max(y0 + 3.0)),
                ink.ignored.opacity(0.8),
            );
        }

        // The outlines. gpui draws no border wider than half its box, so a slice too small for a line gets none.
        let mut numbered = Vec::new();
        for (index, rect) in drawn.slices.iter().enumerate() {
            if !rect.intersects(drawn.seen) {
                continue;
            }
            let at = place(*rect, viewport);
            let (width, height) = (at.2 - at.0, at.3 - at.1);
            if width < 2.0 || height < 2.0 {
                continue;
            }
            let selected = drawn.selection.contains(&index);
            let roomy = width >= 4.0 && height >= 4.0;
            // Zoomed out, the slices crowd and a second line would run them together.
            if viewport.scale >= 1.0 && roomy {
                stroke(
                    window,
                    &scale,
                    (at.0 - 1.0, at.1 - 1.0, at.2 + 1.0, at.3 + 1.0),
                    scale.thin(),
                    ink.shade,
                );
            }
            let colour = match (selected, drawn.hovered == Some(index)) {
                (true, _) => ink.selected,
                (false, true) => ink.hovered,
                (false, false) => ink.line,
            };
            let thick = if selected && roomy {
                px(2.0 / scale_factor)
            } else {
                scale.thin()
            };
            stroke(window, &scale, at, thick, colour);
            numbered.push((index, at));
        }

        // Handles on the one selected slice: they resize it.
        if let [only] = drawn.selection.as_slice()
            && let Some(rect) = drawn.slices.get(*only)
            && rect.intersects(drawn.seen)
        {
            let at = place(*rect, viewport);
            let half = HANDLE / 2.0;
            for (across, down) in ANCHORS {
                let (x, y) = (at.0 + (at.2 - at.0) * across, at.1 + (at.3 - at.1) * down);
                window.paint_quad(quad(
                    scale.bounds((x - half, y - half, x + half, y + half)),
                    Corners::default(),
                    ink.handle,
                    Edges::all(scale.thin()),
                    ink.shade,
                    BorderStyle::Solid,
                ));
            }
        }

        if let Some(live) = drawn.live {
            stroke(
                window,
                &scale,
                place(live, viewport),
                scale.thin(),
                ink.selected,
            );
        }

        // Numbers, where a slice is large enough to hold one.
        let height = f32::from(NUMBER_SIZE) * 1.3;
        for (index, at) in numbered {
            let Some(number) = labels.get(&index) else {
                continue;
            };
            let (text, strip) = (
                f32::from(number.width()) * scale_factor,
                height * scale_factor + 2.0,
            );
            if at.2 - at.0 < text + 4.0 || at.3 - at.1 < strip {
                continue;
            }
            let ground = (
                at.0 + 1.0,
                at.1 + 1.0,
                at.0 + 5.0 + text,
                at.1 + 1.0 + strip,
            );
            patch(window, &scale, ground, ink.ground);
            let origin = scale
                .bounds((at.0 + 3.0, at.1 + 2.0, at.0 + 3.0, at.1 + 2.0))
                .origin;
            let _ = number.paint(origin, px(height), TextAlign::Left, None, window, cx);
        }

        if viewport.scale >= GRID_AT {
            grid(window, &scale, drawn.seen, viewport, ink);
        }
    });
}

/// The lines between the sheet's pixels over `seen`, dark and light side by side to read on any colour.
fn grid(window: &mut Window, scale: &Scale, seen: Rect, viewport: Viewport, ink: &Ink) {
    let step = viewport.scale;
    let across = |x: i32| (viewport.x + x as f32 * step).round();
    let down = |y: i32| (viewport.y + y as f32 * step).round();
    let (left, top) = (across(seen.x), down(seen.y));
    let (right, bottom) = (across(seen.right()), down(seen.bottom()));
    let thin = scale.thin();
    for x in seen.x..=seen.right() {
        let at = across(x);
        stroke(
            window,
            scale,
            (at, top, at + 1.0, bottom),
            thin,
            ink.grid_dark,
        );
        stroke(
            window,
            scale,
            (at + 1.0, top, at + 2.0, bottom),
            thin,
            ink.grid_light,
        );
    }
    for y in seen.y..=seen.bottom() {
        let at = down(y);
        stroke(
            window,
            scale,
            (left, at, right, at + 1.0),
            thin,
            ink.grid_dark,
        );
        stroke(
            window,
            scale,
            (left, at + 1.0, right, at + 2.0),
            thin,
            ink.grid_light,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{ANCHORS, place, seen};
    use sprite_core::{Rect, Viewport};

    #[test]
    fn the_seen_part_of_the_sheet_goes_a_pixel_past_the_canvas() {
        let viewport = Viewport::new(-40.0, 300.0, 2.0);
        assert_eq!(
            seen(viewport, (500.0, 200.0)),
            Rect::new(19, -151, 252, 102)
        );
    }

    #[test]
    fn a_slice_stands_where_the_viewport_puts_its_edges() {
        let viewport = Viewport::new(-40.0, 300.0, 2.0);
        assert_eq!(
            place(Rect::new(3, 5, 10, 8), viewport),
            (-34.0, 310.0, -14.0, 326.0)
        );
        // Edges that fall between device pixels land on the nearest one.
        assert_eq!(
            place(Rect::new(3, 5, 10, 8), Viewport::new(0.0, 0.0, 0.5)),
            (2.0, 3.0, 7.0, 7.0)
        );
    }

    #[test]
    fn the_anchors_are_the_corners_and_the_middles_of_the_sides() {
        assert_eq!(ANCHORS.len(), 8);
        for (across, down) in ANCHORS {
            assert!((0.0..=1.0).contains(&across) && (0.0..=1.0).contains(&down));
        }
    }
}
