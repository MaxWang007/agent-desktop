//! Where a text node's insertion point sits, in the coordinates the toolkit
//! reports a character in. The character at the caret offset marks it; at the
//! end of the text, where toolkits report no character, the right edge of the
//! character before it does.
use agent_desktop_core::{AdapterError, Deadline};

use super::text_selection::BusText;
use crate::tree::placement::visibility::is_sentinel;
use crate::tree::{AtspiElement, Extents};

const CARET_WIDTH: i32 = 2;
const MIN_CARET_HEIGHT: i32 = 10;

/// The AT-SPI coordinate type a caret is read in: the screen, as an X11
/// toolkit places characters.
pub(crate) const ATSPI_COORD_TYPE_SCREEN: u32 = 0;

fn usable(rect: Option<Extents>) -> Option<Extents> {
    rect.filter(|rect| rect.height > 0 && !is_sentinel(*rect))
}

/// The caret drawn from the character at the offset, or else from the
/// character before it.
pub(crate) fn caret_from(at: Option<Extents>, before: Option<Extents>) -> Option<Extents> {
    let (x, y, height) = match (usable(at), usable(before)) {
        (Some(at), _) => (at.x, at.y, at.height),
        (None, Some(before)) => (before.x.checked_add(before.width)?, before.y, before.height),
        (None, None) => return None,
    };
    Some(Extents {
        x,
        y,
        width: CARET_WIDTH,
        height: height.max(MIN_CARET_HEIGHT),
    })
}

/// The insertion point of a text node on the screen. `None` when the node
/// places none there; a node without the `Text` interface answers `None` too.
pub(crate) fn read_caret(
    connection: &zbus::Connection,
    element: &AtspiElement,
    deadline: Deadline,
) -> Result<Option<Extents>, AdapterError> {
    let text = BusText {
        connection,
        element,
        deadline,
    };
    let Some(offset) = text.integer("CaretOffset")?.filter(|offset| *offset >= 0) else {
        return Ok(None);
    };
    let character = |at: i32| -> Result<Option<Extents>, AdapterError> {
        Ok(text
            .call_text::<(i32, i32, i32, i32)>(
                "GetCharacterExtents",
                (at, ATSPI_COORD_TYPE_SCREEN),
            )?
            .map(|(x, y, width, height)| Extents {
                x,
                y,
                width,
                height,
            }))
    };
    let at = character(offset)?;
    let before = match (usable(at), offset) {
        (None, 1..) => character(offset - 1)?,
        _ => None,
    };
    Ok(caret_from(at, before))
}

#[cfg(test)]
#[path = "text_caret_tests.rs"]
mod tests;
