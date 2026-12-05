use agent_desktop_core::{AdapterError, Deadline, DisplayInfo};

use super::mutter::{OPTIONAL_SLICE, logical_monitors_within};
use crate::system::display::display_server::DisplayServer;
use crate::system::display::{decide_x11, fault_error};
use crate::system::x11::{self, MonitorReader, MonitorSource};

/// The X server of an X11 session: RandR monitors, with Mutter's scales where
/// it answers.
pub(super) fn displays(
    display: &str,
    deadline: Deadline,
) -> Result<Option<Vec<DisplayInfo>>, AdapterError> {
    let pending = x11::start(|| MonitorReader.read());
    let mutter = logical_monitors_within(deadline, OPTIONAL_SLICE);
    let monitors = match pending.finish(deadline) {
        Some(Ok(list)) => Ok(list),
        Some(Err(fault)) => Err(fault_error(display, Some(fault))),
        None => Err(fault_error(display, None)),
    };
    decide_x11(DisplayServer::X11(display.to_owned()), monitors, mutter).map(Some)
}
