use agent_desktop_core::{Deadline, WindowInfo};

use super::window_ops::windows_of;
use crate::system::SharedBus;
use crate::system::registry::read_registry;
use crate::system::x11::FrameFacts;

/// The frame facts the window listing reads for `win`: the same facts the
/// screenshot path maps to an X11 client. `None` when the registry or the
/// window cannot be read.
pub(crate) fn listed_frame(
    bus: &SharedBus,
    win: &WindowInfo,
    deadline: Deadline,
) -> Option<FrameFacts> {
    let registry = read_registry(bus, deadline).ok()?;
    windows_of(
        bus,
        &registry,
        |app| app.root.pid() == win.pid.get(),
        deadline,
    )
    .ok()?
    .into_iter()
    .find(|listed| listed.info.id == win.id)
    .map(|listed| listed.frame)
}
