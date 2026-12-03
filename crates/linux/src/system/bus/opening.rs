use std::time::Duration;

use agent_desktop_core::{AdapterError, DEFAULT_OPERATION_TIMEOUT_MS, Deadline};
use zbus::Connection as AsyncConnection;
use zbus::blocking::Connection;
use zbus::connection::Builder;

use crate::system::bus::bus_deadline::within;
use crate::system::bus::bus_stage::Stage;
use crate::system::bus::client_lifecycle::{ClientEvent, ClientState};
use crate::system::bus::{SharedBus, announce_if, classify, classify_at};

pub(super) const BUS_SERVICE: &str = "org.a11y.Bus";
pub(super) const BUS_PATH: &str = "/org/a11y/bus";

fn discover_address(deadline: Deadline, reconnect: bool) -> Result<String, AdapterError> {
    within(deadline, async {
        let session = Builder::session()
            .map_err(|error| classify_at(Stage::SessionBus, &error))?
            .build()
            .await
            .map_err(|error| classify_at(Stage::SessionBus, &error))?;
        let proxy = zbus::Proxy::new(&session, BUS_SERVICE, BUS_PATH, BUS_SERVICE)
            .await
            .map_err(|error| classify_at(Stage::SessionBus, &error))?;
        let flags = if reconnect {
            zbus::proxy::MethodFlags::NoAutoStart.into()
        } else {
            Default::default()
        };
        proxy
            .call_with_flags("GetAddress", flags, &())
            .await
            .map_err(|error| classify_at(Stage::SessionBus, &error))?
            .ok_or_else(|| AdapterError::internal("The accessibility bus returned no address"))
    })
}

pub(super) fn connect(
    bus: &SharedBus,
    deadline: Deadline,
    reconnect: bool,
) -> Result<Connection, AdapterError> {
    let connection = open(deadline, reconnect)?;
    announce_if(
        bus,
        ClientState::Closed,
        ClientEvent::Read,
        &connection,
        deadline,
    )?;
    Ok(connection.into())
}

/// A connection that never announces this process as an event listener, for
/// callers that only need to know the registry answers. Chromium-family
/// applications deliver accessibility events to announced listeners and can
/// crash when one leaves mid-event, so a probe must not look like one. A probe
/// of a connection this process already lost must not activate a replacement
/// bus, so it asks for the address the same way a reconnect does.
pub(super) fn connect_probe(
    bus: &SharedBus,
    deadline: Deadline,
    reconnect: bool,
) -> Result<Connection, AdapterError> {
    let connection = open(deadline, reconnect)?;
    announce_if(
        bus,
        ClientState::Closed,
        ClientEvent::Probe,
        &connection,
        deadline,
    )?;
    Ok(connection.into())
}

fn open(deadline: Deadline, reconnect: bool) -> Result<AsyncConnection, AdapterError> {
    deadline.ensure_remaining()?;
    let address = discover_address(deadline, reconnect)?;
    deadline.ensure_remaining()?;
    within(deadline, async {
        Builder::address(address.as_str())
            .map_err(|error| classify(&error))?
            .method_timeout(Duration::from_millis(DEFAULT_OPERATION_TIMEOUT_MS))
            .build()
            .await
            .map_err(|error| classify(&error))
    })
}
