use super::visibility::is_sentinel;
use crate::system::process::toolkit_id::ToolkitId;
use crate::tree::Extents;
use crate::tree::properties::toolkit_trust::reports_global_position;

const ORIGIN_TOLERANCE: i64 = 1;
const MAX_SCALE: i32 = 4;
const SCALE_TOLERANCE_PERCENT: i64 = 4;
const SCALE_TOLERANCE_PIXELS: i64 = 2;

/// The integer factor between a frame's window coordinates and X11 pixels, as
/// this one window shows it: the visible width and height of its X11 client,
/// the client rectangle less its shadow, divided by the size the frame reports.
/// A toolkit that draws at a device scale reports logical sizes while the X
/// server holds physical pixels. Any ratio that is not a whole factor from 2 to
/// 4 on both axes, within a small tolerance, is not evidence of a scale and
/// answers 1, which leaves every coordinate as read.
pub(crate) fn frame_scale(frame: Extents, client: Extents, shadow: (i32, i32, i32, i32)) -> i32 {
    let visible =
        |size: i32, near: i32, far: i32| i64::from(size) - i64::from(near) - i64::from(far);
    let width = visible(client.width, shadow.0, shadow.2);
    let height = visible(client.height, shadow.1, shadow.3);
    let fits = |scale: i32| {
        let near = |observed: i64, logical: i32| {
            let expected = i64::from(logical) * i64::from(scale);
            (observed - expected).abs()
                <= SCALE_TOLERANCE_PIXELS + observed * SCALE_TOLERANCE_PERCENT / 100
        };
        frame.width > 0
            && frame.height > 0
            && near(width, frame.width)
            && near(height, frame.height)
    };
    (2..=MAX_SCALE).find(|scale| fits(*scale)).unwrap_or(1)
}

/// A window-coordinate rectangle in X11 pixels.
pub(crate) fn scaled(rect: Extents, scale: i32) -> Option<Extents> {
    Some(Extents {
        x: rect.x.checked_mul(scale)?,
        y: rect.y.checked_mul(scale)?,
        width: rect.width.checked_mul(scale)?,
        height: rect.height.checked_mul(scale)?,
    })
}

/// A point in X11 pixels as window coordinates.
pub(crate) fn unscaled_point(point: (i32, i32), scale: i32) -> (i32, i32) {
    (point.0.div_euclid(scale), point.1.div_euclid(scale))
}

fn moved(rect: Extents, by: (i32, i32)) -> Option<Extents> {
    Some(Extents {
        x: rect.x.checked_add(by.0)?,
        y: rect.y.checked_add(by.1)?,
        width: rect.width,
        height: rect.height,
    })
}

/// The rectangle a pointer can be aimed at, in screen coordinates: the
/// toolkit's own for global-position toolkits, the window rectangle moved to
/// the client origin otherwise, and `None` when neither can be proved. The
/// screen extents of a toolkit that does not report them globally are never a
/// position: GTK 4 reads `[0, 0, w, h]` for nearly every node.
pub(crate) fn pointer_bounds(
    toolkit: &ToolkitId,
    screen: Extents,
    window: Extents,
    client_origin: Option<(i32, i32)>,
) -> Option<Extents> {
    if reports_global_position(toolkit) {
        return Some(screen);
    }
    if is_sentinel(window) {
        return None;
    }
    moved(window, client_origin?)
}

/// Whether the screen rectangle and the window rectangle describe the same
/// place once the window rectangle is moved to the client origin, to within
/// one pixel on each axis.
pub(crate) fn origins_agree(screen: Extents, window: Extents, client_origin: (i32, i32)) -> bool {
    let near = |screen: i32, window: i32, origin: i32| {
        (i64::from(screen) - i64::from(window) - i64::from(origin)).abs() <= ORIGIN_TOLERANCE
    };
    near(screen.x, window.x, client_origin.0) && near(screen.y, window.y, client_origin.1)
}

/// A target's rectangle in the pointer frame, and where the window sits in
/// that frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Calibrated {
    pub(crate) rect: Extents,
    pub(crate) window_origin: (i32, i32),
    /// The origins disagree and only the toolkit's screen rectangle places the
    /// target, so delivery needs the point query to land on the target.
    pub(crate) screen_only: bool,
}

/// The geometry a hit test may rely on, or `None` when it cannot be proved.
/// A global-position toolkit is accepted only when its screen extents agree
/// with its window extents and the window's X11 client origin; any other
/// toolkit is accepted only as its window extents moved to the client origin.
pub(crate) fn calibrate(
    toolkit: &ToolkitId,
    screen: Extents,
    window: Extents,
    client_origin: Option<(i32, i32)>,
) -> Option<Calibrated> {
    let origin = client_origin?;
    if reports_global_position(toolkit) && !origins_agree(screen, window, origin) {
        return None;
    }
    let rect = pointer_bounds(toolkit, screen, window, Some(origin))?;
    let window_origin = if reports_global_position(toolkit) {
        (
            screen.x.checked_sub(window.x)?,
            screen.y.checked_sub(window.y)?,
        )
    } else {
        origin
    };
    Some(Calibrated {
        rect,
        window_origin,
        screen_only: false,
    })
}

fn within(inner: Extents, outer: Extents) -> bool {
    let end = |origin: i32, size: i32| i64::from(origin) + i64::from(size);
    inner.width > 0
        && inner.height > 0
        && inner.x >= outer.x
        && inner.y >= outer.y
        && end(inner.x, inner.width) <= end(outer.x, outer.width)
        && end(inner.y, inner.height) <= end(outer.y, outer.height)
}

/// The calibration of a global-position toolkit whose window origin drifts
/// from the X client origin: its screen rectangle stands only while it lies
/// inside the X client rectangle, and the result is marked `screen_only`.
/// Any other case is `None`.
pub(crate) fn calibrate_by_screen(
    toolkit: &ToolkitId,
    screen: Extents,
    window: Extents,
    client: Extents,
) -> Option<Calibrated> {
    if !reports_global_position(toolkit) || is_sentinel(window) || !within(screen, client) {
        return None;
    }
    Some(Calibrated {
        rect: screen,
        window_origin: (
            screen.x.checked_sub(window.x)?,
            screen.y.checked_sub(window.y)?,
        ),
        screen_only: true,
    })
}

/// The point in window coordinates for a point in the pointer frame.
pub(crate) fn window_point(window_origin: (i32, i32), point: (i32, i32)) -> Option<(i32, i32)> {
    Some((
        point.0.checked_sub(window_origin.0)?,
        point.1.checked_sub(window_origin.1)?,
    ))
}

/// The popup's window-coordinate origin can be nonzero. Translate its local
/// root to its own X11 origin before placing an item in screen coordinates.
pub(crate) fn popup_origin(origin: (i32, i32), root: Extents) -> Option<(i32, i32)> {
    window_point((root.x, root.y), origin)
}

/// A rectangle in window coordinates moved into the pointer frame.
pub(crate) fn to_pointer_frame(window_origin: (i32, i32), rect: Extents) -> Option<Extents> {
    moved(rect, window_origin)
}

#[cfg(test)]
#[path = "frame_geometry_tests.rs"]
mod tests;
