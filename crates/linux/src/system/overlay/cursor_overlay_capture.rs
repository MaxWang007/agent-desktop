use agent_desktop_core::{AdapterError, Deadline};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt, MapState, Window};
use x11rb::rust_connection::RustConnection;

use super::{checked, connect, error, is_overlay, replied};
use x11rb::errors::ReplyError;
use x11rb::protocol::ErrorKind;

struct Hidden {
    connection: RustConnection,
    windows: Vec<Window>,
}

impl Hidden {
    fn hide(display: String) -> Result<Self, AdapterError> {
        let (connection, index) = connect(&display)?;
        let root = connection.setup().roots[index].root;
        let mut hidden = Self {
            connection,
            windows: Vec::new(),
        };
        let connection = &hidden.connection;
        for window in replied(connection.query_tree(root))?.children {
            let attributes = replied(connection.get_window_attributes(window))?;
            if !attributes.override_redirect || attributes.map_state != MapState::VIEWABLE {
                continue;
            }
            let geometry = replied(connection.get_geometry(window))?;
            if is_overlay(connection, window, &attributes, &geometry)? {
                hidden.windows.push(window);
                checked(connection.unmap_window(window))?;
            }
        }
        Ok(hidden)
    }

    fn restore(&mut self) -> Result<(), AdapterError> {
        for window in &self.windows {
            match self.connection.map_window(*window).map_err(error)?.check() {
                Err(ReplyError::X11Error(refusal)) if refusal.error_kind == ErrorKind::Window => {}
                outcome => outcome.map_err(error)?,
            }
        }
        self.windows.clear();
        Ok(())
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        for window in &self.windows {
            let _ = self.connection.map_window(*window);
        }
        let _ = self.connection.flush();
    }
}

pub(crate) fn with_hidden<T>(
    display: &str,
    deadline: Deadline,
    capture: impl FnOnce() -> Result<T, AdapterError>,
) -> Result<T, AdapterError> {
    let _lock = super::exclusive(deadline, "cursor overlay capture")?;
    let display = display.to_owned();
    let (ready, readiness) = std::sync::mpsc::channel();
    let (resume, resumed) = std::sync::mpsc::channel::<()>();
    let worker = crate::system::x11::start(move || {
        let mut hidden = match Hidden::hide(display) {
            Ok(hidden) => hidden,
            Err(error) => {
                let _ = ready.send(Err(error));
                return Ok(());
            }
        };
        let _ = ready.send(Ok(()));
        let _ = resumed.recv();
        hidden.restore()
    });
    match readiness.recv_timeout(deadline.remaining()) {
        Ok(Ok(())) => {}
        refused => {
            drop(resume);
            let _ = worker.finish(deadline);
            return Err(match refused {
                Ok(Err(error)) => error,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    AdapterError::internal("The X11 cursor capture worker is unavailable")
                }
                _ => deadline.timeout_error(),
            });
        }
    }
    let result = capture();
    drop(resume);
    let cleanup = Deadline::detached_after(1_500)?;
    worker.finish(cleanup).ok_or_else(|| {
        AdapterError::timeout("The cursor overlay could not be restored after capture")
    })??;
    result
}
