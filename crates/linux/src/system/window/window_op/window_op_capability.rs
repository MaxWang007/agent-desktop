use agent_desktop_core::{AdapterError, ErrorCode, WindowOp};

use super::refuse::refused;
use crate::system::x11::control::allowed_actions::AllowedActions;

/// A window the window manager lists as not maximizable or not resizable
/// cannot do it, so the request is refused before any write. A manager that
/// set no list gives no evidence, and the request goes on.
pub(super) fn ensure_window_capability(
    allowed: AllowedActions,
    op: &WindowOp,
) -> Result<(), AdapterError> {
    let (permitted, verb, action) = match op {
        WindowOp::Maximize => (allowed.maximize, "maximized", "_NET_WM_ACTION_MAXIMIZE"),
        WindowOp::Resize { .. } => (allowed.resize, "resized", "_NET_WM_ACTION_RESIZE"),
        WindowOp::Minimize | WindowOp::Move { .. } | WindowOp::Restore => return Ok(()),
    };
    if permitted != Some(false) {
        return Ok(());
    }
    Err(refused(
        ErrorCode::ActionNotSupported,
        "operation_not_allowed",
        &format!("This window cannot be {verb}: the window manager does not allow {action}"),
        "Run 'list-windows' and pick a window that offers this operation",
    ))
}

#[cfg(test)]
#[path = "window_op_capability_tests.rs"]
mod tests;
