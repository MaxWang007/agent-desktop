//! The typing caret of a text node on screen. An X11 toolkit that reports
//! global positions places it in screen coordinates; any other session has none.
use agent_desktop_core::{AdapterError, Deadline, NativeHandle, Rect};

use super::live_offscreen::global_position;
use crate::system::SharedBus;
use crate::system::display::display_server::{DisplayServer, session_server};
use crate::tree::atspi_element;
use crate::tree::capabilities::text_caret::read_caret;

/// The screen rectangle of the insertion point of the text node `handle`
/// names. `None` when the node places no caret or nothing places its window.
pub(crate) fn get_insertion_caret(
    bus: &SharedBus,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<Option<Rect>, AdapterError> {
    let connection = bus.get(deadline)?.inner().clone();
    let element = atspi_element(handle)?;
    let caret = match session_server() {
        DisplayServer::Wayland => None,
        DisplayServer::X11(_) if global_position(bus, element, deadline) => {
            read_caret(&connection, element, deadline)?
        }
        DisplayServer::X11(_) | DisplayServer::Unavailable(_) => None,
    };
    Ok(caret.map(Rect::from))
}
