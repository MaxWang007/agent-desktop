//! The Wayland `wl_output` and `xdg_output` protocols as a display source for
//! compositors that answer no `DisplayConfig` interface. Property: only the
//! deadline running out is an error. A missing socket, a broken connection, a
//! compositor without `xdg_output` or without outputs, and outputs with no
//! logical size are all "no answer".
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, DisplayInfo};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::sockopt;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with};
use wayland_client::backend::WaylandError;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::{Connection, EventQueue};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;

use super::LogicalMonitor;
use crate::system::display::display_server::{DisplayServer, wayland_socket};
use crate::system::display::{decide, display_env::DisplayEnv};

#[path = "wayland_output_state.rs"]
mod state;
use state::{Output, State};

const OUTPUT_INTERFACE: &str = "wl_output";
const MANAGER_INTERFACE: &str = "zxdg_output_manager_v1";
const OUTPUT_VERSION: u32 = 4;
const MANAGER_VERSION: u32 = 2;

/// The logical monitors the session's `wl_output` and `xdg_output` pair
/// reports, or `None` when no compositor answers them.
pub(super) fn displays(deadline: Deadline) -> Result<Option<Vec<DisplayInfo>>, AdapterError> {
    let env = DisplayEnv::from_process();
    let Some(path) = env
        .wayland
        .as_deref()
        .and_then(|name| wayland_socket(&env, name))
    else {
        return Ok(None);
    };
    let Some(stream) = connect_bounded(&path, deadline)? else {
        return Ok(None);
    };
    match read_from(stream, deadline)? {
        Some(monitors) => decide(DisplayServer::Wayland, None, Some(monitors)).map(Some),
        None => Ok(None),
    }
}

/// Connects to `path` without blocking past `deadline`. `Ok(None)` is a path
/// that names no socket, a socket nobody listens on, or a connection the
/// kernel refused; the deadline running out is its own error.
fn connect_bounded(path: &Path, deadline: Deadline) -> Result<Option<UnixStream>, AdapterError> {
    let Ok(address) = SocketAddrUnix::new(path) else {
        return Ok(None);
    };
    let socket = match socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    ) {
        Ok(socket) => socket,
        Err(_) => return Ok(None),
    };
    match connect(&socket, &address) {
        Ok(()) => {}
        Err(Errno::INPROGRESS | Errno::AGAIN) => {
            if !wait_for(socket.as_fd(), PollFlags::OUT, deadline)? {
                return Ok(None);
            }
            if !matches!(sockopt::socket_error(&socket), Ok(Ok(()))) {
                return Ok(None);
            }
        }
        Err(_) => return Ok(None),
    }
    Ok(Some(UnixStream::from(socket)))
}

fn wait_for(
    fd: BorrowedFd<'_>,
    flags: PollFlags,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    loop {
        deadline.ensure_remaining()?;
        let remaining = deadline.remaining() + Duration::from_millis(1);
        let timeout = Timespec {
            tv_sec: i64::try_from(remaining.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(remaining.subsec_nanos()),
        };
        match poll(&mut [PollFd::new(&fd, flags)], Some(&timeout)) {
            Ok(0) => return Err(deadline.timeout_error()),
            Ok(_) => return Ok(true),
            Err(Errno::INTR) => {}
            Err(_) => return Ok(false),
        }
    }
}

fn wait_readable(fd: BorrowedFd<'_>, deadline: Deadline) -> Result<bool, AdapterError> {
    wait_for(fd, PollFlags::IN, deadline)
}

fn would_block(error: &WaylandError) -> bool {
    matches!(error, WaylandError::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock)
}

/// One sync round trip. `Ok(false)` is a connection that broke.
fn roundtrip(
    connection: &Connection,
    queue: &mut EventQueue<State>,
    state: &mut State,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    state.synced = false;
    let _callback = connection.display().sync(&queue.handle(), ());
    loop {
        if queue.dispatch_pending(state).is_err() {
            return Ok(false);
        }
        if state.synced {
            return Ok(true);
        }
        if connection.flush().is_err_and(|error| !would_block(&error)) {
            return Ok(false);
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        if !wait_readable(guard.connection_fd(), deadline)? {
            return Ok(false);
        }
        if guard.read().is_err_and(|error| !would_block(&error)) {
            return Ok(false);
        }
    }
}

fn advertised(state: &State, interface: &str) -> Vec<(u32, u32)> {
    state
        .globals
        .iter()
        .filter(|(_, name, _)| name == interface)
        .map(|(global, _, version)| (*global, *version))
        .collect()
}

/// The registry round trip and the `xdg_output` round trip over a connected
/// compositor stream.
fn read_from(
    stream: UnixStream,
    deadline: Deadline,
) -> Result<Option<Vec<LogicalMonitor>>, AdapterError> {
    if stream.set_nonblocking(true).is_err() {
        return Ok(None);
    }
    let Ok(connection) = Connection::from_socket(stream) else {
        return Ok(None);
    };
    let mut queue = connection.new_event_queue::<State>();
    let qh = queue.handle();
    let mut state = State::default();
    let registry = connection.display().get_registry(&qh, ());
    if !roundtrip(&connection, &mut queue, &mut state, deadline)? {
        return Ok(None);
    }
    let outputs = advertised(&state, OUTPUT_INTERFACE);
    let Some(&(manager_global, manager_version)) = advertised(&state, MANAGER_INTERFACE).first()
    else {
        return Ok(None);
    };
    if outputs.is_empty() {
        return Ok(None);
    }
    let manager: ZxdgOutputManagerV1 = registry.bind(
        manager_global,
        manager_version.min(MANAGER_VERSION),
        &qh,
        (),
    );
    for (global, version) in outputs {
        let index = state.outputs.len();
        state.outputs.push(Output {
            global,
            integer_scale: 1,
            ..Output::default()
        });
        let output: WlOutput = registry.bind(global, version.min(OUTPUT_VERSION), &qh, index);
        manager.get_xdg_output(&output, &qh, index);
    }
    if !roundtrip(&connection, &mut queue, &mut state, deadline)? {
        return Ok(None);
    }
    let monitors = assemble(&state.outputs);
    Ok((!monitors.is_empty()).then_some(monitors))
}

/// The scale is the current mode's pixels over the logical width, taken along
/// the axis a quarter turn swaps, so a fractional scale survives; without a
/// mode it is the integer `wl_output` scale, and without that one.
fn scale_of(output: &Output, logical_width: i32) -> f64 {
    let pixels = output
        .mode
        .map(|(width, height)| if output.rotated { height } else { width });
    match pixels {
        Some(pixels) if pixels > 0 => f64::from(pixels) / f64::from(logical_width),
        _ if output.integer_scale > 0 => f64::from(output.integer_scale),
        _ => 1.0,
    }
}

fn monitor(output: &Output) -> Option<LogicalMonitor> {
    let (x, y) = output.position?;
    let (width, height) = output
        .size
        .filter(|(width, height)| *width > 0 && *height > 0)?;
    let name = output
        .names
        .iter()
        .flatten()
        .find(|name| !name.is_empty())
        .cloned()
        .unwrap_or_else(|| format!("wl-output-{}", output.global));
    Some(LogicalMonitor {
        x,
        y,
        width,
        height,
        scale: scale_of(output, width),
        primary: false,
        connectors: vec![name],
    })
}

/// Wayland has no primary output: the one at the origin stands in, else the
/// left-most and then top-most.
fn assemble(outputs: &[Output]) -> Vec<LogicalMonitor> {
    let mut monitors: Vec<LogicalMonitor> = outputs.iter().filter_map(monitor).collect();
    let origin = monitors.iter().position(|m| (m.x, m.y) == (0, 0));
    let primary = origin.or_else(|| {
        (0..monitors.len()).min_by_key(|index| (monitors[*index].x, monitors[*index].y))
    });
    if let Some(index) = primary {
        monitors[index].primary = true;
    }
    monitors
}

#[cfg(test)]
#[path = "wayland_output_tests.rs"]
mod tests;
