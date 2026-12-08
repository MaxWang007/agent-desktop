//! Consent surfaces: the dialogs of a desktop portal backend, which ask the
//! person at the desktop, not the agent, to allow a screenshot, a screen cast
//! or another request. An agent that answered one would grant itself what the
//! person was asked. A backend is known by the name it owns on the session
//! bus, so the check reads bus ownership and pids, never an app or window name.
//! Where the owner of a target cannot be read, the check refuses while any
//! backend name is owned, because the target cannot be proven not to be a
//! consent dialog.

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode, Point};
use serde_json::json;

use crate::system::bus::session_bus::SessionBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::x11::control::{keyboard_recipient_proven, pointer_ungrabbed};
use crate::system::x11::stacking::read_client_stack;
use crate::system::x11::stacking::types::StackingSource;
use crate::system::x11::{ClientList, DisplayReader, X11Client, X11Read};
use crate::system::{NAME_HAS_NO_OWNER, owner_process_id, within};

const PORTAL_BACKEND_PREFIX: &str = "org.freedesktop.impl.portal.desktop.";
const PORTAL_FRONTEND: &str = "org.freedesktop.portal.Desktop";
const PORTAL_REQUEST_PATH: &str = "/org/freedesktop/portal/desktop/request";
const INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";
const UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
const BUS_DAEMON: &str = "org.freedesktop.DBus";

async fn owned_names(connection: &zbus::Connection) -> Result<Vec<String>, zbus::Error> {
    connection
        .call_method(
            Some(BUS_DAEMON),
            "/org/freedesktop/DBus",
            Some(BUS_DAEMON),
            "ListNames",
            &(),
        )
        .await?
        .body()
        .deserialize()
}

async fn backend_names(connection: &zbus::Connection) -> Result<Vec<String>, zbus::Error> {
    Ok(owned_names(connection)
        .await?
        .into_iter()
        .filter(|name| name.starts_with(PORTAL_BACKEND_PREFIX))
        .collect())
}

async fn backend_name_of(
    connection: &zbus::Connection,
    pid: u32,
) -> Result<Option<String>, zbus::Error> {
    for name in backend_names(connection).await? {
        match owner_process_id(connection, &name).await {
            Ok(owner) if owner == pid => return Ok(Some(name)),
            Ok(_) => {}
            Err(zbus::Error::MethodError(error, _, _)) if error.as_str() == NAME_HAS_NO_OWNER => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

/// The first portal backend name the bus lists. `ListNames` returns only
/// names that have an owner, so any name it returns is owned.
async fn any_backend_name(connection: &zbus::Connection) -> Result<Option<String>, zbus::Error> {
    Ok(backend_names(connection).await?.into_iter().next())
}

/// Whether D-Bus introspection XML at a parent path lists any child `<node>`.
fn introspection_has_children(xml: &str) -> bool {
    let Some(root_start) = xml.find("<node") else {
        return false;
    };
    let rest = &xml[root_start + 5..];
    let Some(tag_end) = rest.find('>') else {
        return false;
    };
    if rest[..tag_end].trim_end().ends_with('/') {
        return false;
    }
    let body = &rest[tag_end + 1..];
    body.contains("<node ")
        || body.contains("<node	")
        || body.contains(
            "<node
",
        )
}

/// Whether `service` currently exports any active request object under
/// `/org/freedesktop/portal/desktop/request`.
async fn has_pending_request(
    connection: &zbus::Connection,
    service: &str,
) -> Result<bool, zbus::Error> {
    match connection
        .call_method(
            Some(service),
            PORTAL_REQUEST_PATH,
            Some(INTROSPECTABLE),
            "Introspect",
            &(),
        )
        .await
    {
        Ok(reply) => {
            let xml: String = reply.body().deserialize()?;
            Ok(introspection_has_children(&xml))
        }
        Err(zbus::Error::MethodError(error, _, _))
            if error.as_str() == NAME_HAS_NO_OWNER || error.as_str() == UNKNOWN_OBJECT =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

async fn active_portal_request(
    connection: &zbus::Connection,
) -> Result<Option<String>, zbus::Error> {
    for name in owned_names(connection)
        .await?
        .into_iter()
        .filter(|name| name == PORTAL_FRONTEND || name.starts_with(PORTAL_BACKEND_PREFIX))
    {
        if has_pending_request(connection, &name).await? {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

fn unread(error: impl std::fmt::Display) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The session bus did not say whether the target window is a consent dialog, so nothing was sent",
    )
    .with_platform_detail(error.to_string())
    .with_suggestion("Retry once the session bus answers")
    .with_details(json!({ "physical_delivery_started": false }))
    .with_disposition(DeliverySemantics::not_delivered())
}

fn refusal(pid: u32, backend: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::PolicyDenied,
        "The target window is a consent dialog of a desktop portal. The person at the desktop answers it, so no input was sent to it",
    )
    .with_suggestion(
        "Ask the user to answer the dialog; no flag lets agent-desktop answer it. Reading the dialog stays allowed",
    )
    .with_details(json!({
        "kind": "consent_surface",
        "pid": pid,
        "bus_name": backend,
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

fn unproven_refusal(backend: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::PolicyDenied,
        "The target window cannot be proven not to be a consent dialog, and a desktop portal backend is running. The person at the desktop answers consent dialogs, so no input was sent",
    )
    .with_suggestion(
        "Ask the user to answer any open portal dialog, then retry. No flag lets agent-desktop answer it. Reading the dialog stays allowed",
    )
    .with_details(json!({
        "kind": "consent_surface",
        "bus_name": backend,
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

/// Refuses input to a window of `pid` when that process owns a portal
/// backend name on the session bus. A bus that cannot be read refuses too:
/// it cannot prove the window is not a consent dialog.
pub(crate) fn refuse_consent_surface(pid: u32, deadline: Deadline) -> Result<(), AdapterError> {
    let connection = SessionBus::get(deadline).map_err(unread)?;
    let backend = within(deadline, async {
        backend_name_of(&connection, pid).await.map_err(unread)
    })?;
    match backend {
        Some(name) => Err(refusal(pid, &name)),
        None => Ok(()),
    }
}

/// Refuses input while any portal dialog backend name is owned on the
/// session bus (used when an X11 grab or unowned window leaves the recipient
/// unproven).
fn refuse_if_portal_active(deadline: Deadline) -> Result<(), AdapterError> {
    let connection = SessionBus::get(deadline).map_err(unread)?;
    let backend = within(deadline, async {
        any_backend_name(&connection).await.map_err(unread)
    })?;
    match backend {
        Some(name) => Err(unproven_refusal(&name)),
        None => Ok(()),
    }
}

/// Refuses Wayland input when the portal frontend or any portal dialog backend
/// has an active request object under `/org/freedesktop/portal/desktop/request`
/// (or when the bus/service fails to answer). Resident idle backends and
/// `PermissionStore` do not block delivery.
fn refuse_if_portal_request_active(deadline: Deadline) -> Result<(), AdapterError> {
    if crate::system::permissions::grant_token::token_dir()
        .as_deref()
        .is_some_and(|dir| {
            crate::system::permissions::consent_record::pending_alive(
                dir,
                crate::system::permissions::consent_record::now_ms(),
            )
        })
    {
        return Err(unproven_refusal(PORTAL_FRONTEND));
    }
    let connection = SessionBus::get(deadline).map_err(unread)?;
    let active = within(deadline, async {
        active_portal_request(&connection).await.map_err(unread)
    })?;
    match active {
        Some(name) => Err(unproven_refusal(&name)),
        None => Ok(()),
    }
}

fn client_list(caps: &SessionCapabilities, deadline: Deadline) -> Option<ClientList> {
    if caps.wayland_desktop()
        || crate::system::x11::control::xwayland_probe(caps, deadline) != Some(false)
    {
        return None;
    }
    match DisplayReader::new(caps).clients_within(deadline) {
        X11Read::Ready(list) => Some(list),
        _ => None,
    }
}

fn frame_holds(client: &X11Client, point: &Point) -> bool {
    let Some(bounds) = client.bounds else {
        return false;
    };
    let frame = client.extents.unwrap_or_default();
    let left = f64::from(bounds.x) - f64::from(frame.left);
    let top = f64::from(bounds.y) - f64::from(frame.top);
    let right = f64::from(bounds.x + bounds.width) + f64::from(frame.right);
    let bottom = f64::from(bounds.y + bounds.height) + f64::from(frame.bottom);
    (left..right).contains(&point.x) && (top..bottom).contains(&point.y)
}

/// The topmost shown client whose frame holds `point`, top first in `stack`.
fn topmost_at<'a>(list: &'a ClientList, stack: &[u32], point: &Point) -> Option<&'a X11Client> {
    stack
        .iter()
        .rev()
        .filter_map(|id| list.clients.iter().find(|client| client.id == *id))
        .find(|client| !client.hidden && frame_holds(client, point))
}

/// Who owns the focused window, as far as the desktop can say.
enum Focus {
    Owner(u32),
    Unproven,
}

fn focus_of(caps: &SessionCapabilities, deadline: Deadline) -> Focus {
    let Some(list) = client_list(caps, deadline) else {
        return Focus::Unproven;
    };
    let Some(active) = list.active else {
        return Focus::Unproven;
    };
    match list
        .clients
        .iter()
        .find(|client| client.id == active)
        .and_then(|client| client.pid)
    {
        Some(pid) if keyboard_recipient_proven(caps, active, deadline) => Focus::Owner(pid),
        _ => Focus::Unproven,
    }
}

/// Who a point lands on: a client with a known owner, a client whose owner
/// is unknown, or no client at all.
enum Placement {
    Owner(u32),
    Unowned,
    Empty,
}

fn placement_at(list: &ClientList, stack: &[u32], point: &Point) -> Placement {
    match topmost_at(list, stack, point) {
        Some(client) => client.pid.map_or(Placement::Unowned, Placement::Owner),
        None => Placement::Empty,
    }
}

/// Refuses keys for the focused window. Its owner is read on X11 from
/// `_NET_ACTIVE_WINDOW` and `_NET_WM_PID`. When the owner cannot be proven
/// (Wayland, an unreadable client list, a window with no pid, no active
/// window, another client's keyboard grab, or input focus outside the
/// window), keys are refused while a portal backend name is owned.
pub(crate) fn refuse_focused_consent_surface(
    caps: &SessionCapabilities,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    if caps.wayland_desktop() {
        return refuse_if_portal_request_active(deadline);
    }
    match focus_of(caps, deadline) {
        Focus::Owner(pid) => refuse_consent_surface(pid, deadline),
        Focus::Unproven => refuse_if_portal_active(deadline),
    }
}

/// Refuses pointer input at any of `points`. On X11 each point is checked
/// against the window under it, read from the client list and the stacking
/// order: a window of a portal backend refuses, a window with no known pid
/// refuses while a backend name is owned, and a point on no window passes.
/// When the client list cannot be read (Wayland, or an unreadable X11 list),
/// or another client holds the pointer, input is refused while a backend name
/// is owned.
pub(crate) fn refuse_consent_surface_at(
    caps: &SessionCapabilities,
    points: &[&Point],
    deadline: Deadline,
) -> Result<(), AdapterError> {
    if caps.wayland_desktop() {
        return refuse_if_portal_request_active(deadline);
    }
    let Some(list) = client_list(caps, deadline) else {
        return refuse_if_portal_active(deadline);
    };
    if !pointer_ungrabbed(caps, deadline) {
        return refuse_if_portal_active(deadline);
    }
    let Some(stack) = read_client_stack(caps, deadline) else {
        return refuse_if_portal_active(deadline);
    };
    deadline.ensure_remaining()?;
    if stack.len() != list.clients.len()
        || list
            .clients
            .iter()
            .any(|client| !stack.contains(&client.id))
    {
        return refuse_if_portal_active(deadline);
    }
    points
        .iter()
        .try_for_each(|point| match placement_at(&list, &stack, point) {
            Placement::Owner(pid) => refuse_consent_surface(pid, deadline),
            Placement::Unowned => refuse_if_portal_active(deadline),
            Placement::Empty => Ok(()),
        })
}

#[cfg(test)]
#[path = "consent_surface_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "consent_surface_x11_tests.rs"]
mod x11_tests;

#[cfg(test)]
#[path = "consent_surface_wiring_tests.rs"]
mod wiring_tests;
