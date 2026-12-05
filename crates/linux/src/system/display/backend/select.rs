//! Chooses the compositor source that lists a session's displays.
//!
//! Property: the sources a session reaches are a pure function of its kind.
//! Wayland tries Mutter and then `wl_output`: a source that answers `Some`
//! wins, no later source runs, and an error stops the walk. X11 reads RandR
//! and takes only Mutter's scales beside it, and an unavailable session
//! reaches no source at all. No module outside `backend` names a source.
use agent_desktop_core::{AdapterError, Deadline, DisplayInfo};

use super::{mutter, wayland_output, x11};
use crate::system::display::display_server::DisplayServer;

/// The first source that answers, in order; an error stops the walk.
pub(super) fn first_answer<T>(
    sources: &[&dyn Fn() -> Result<Option<T>, AdapterError>],
) -> Result<Option<T>, AdapterError> {
    for source in sources {
        if let Some(found) = source()? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// The sources `session` reaches, as one direct dispatch over closures so the
/// session's order is provable without a live compositor.
fn dispatch<T>(
    session: &DisplayServer,
    wayland: &[&dyn Fn() -> Result<Option<T>, AdapterError>],
    x11: &dyn Fn(&str) -> Result<Option<T>, AdapterError>,
) -> Result<Option<T>, AdapterError> {
    match session {
        DisplayServer::Wayland => first_answer(wayland),
        DisplayServer::X11(display) => x11(display),
        DisplayServer::Unavailable(_) => Ok(None),
    }
}

/// The displays the session's first answering source reports, or `None` where
/// no source answers.
pub(crate) fn displays(
    session: &DisplayServer,
    deadline: Deadline,
) -> Result<Option<Vec<DisplayInfo>>, AdapterError> {
    let mutter = || mutter::displays(deadline);
    let wl_output = || wayland_output::displays(deadline);
    dispatch(session, &[&mutter, &wl_output], &|display| {
        x11::displays(display, deadline)
    })
}

#[cfg(test)]
#[path = "select_tests.rs"]
mod tests;
