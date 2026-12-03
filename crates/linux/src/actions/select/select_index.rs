use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};

use crate::actions::context::Target;
use crate::actions::write::mutation::{Fault, WriteKind, WriteReply, fault_of};
use crate::actions::write::write_call::{Call, invoke};
use crate::system::{ACCESSIBLE_INTERFACE, within};
use crate::tree::properties::toolkit_trust::{ToolkitKind, is_gecko, kind};
use crate::tree::vocabulary::role_numbers::TABLE_CELL;
use crate::tree::vocabulary::state_bits::TRANSIENT;
use crate::tree::{AtspiElement, list_children};

const TABLE_INTERFACE: &str = "org.a11y.atspi.Table";
pub(in crate::actions) const UNPROVEN_INDEX_KIND: &str = "selection_index_unproven";

fn supports_indices(toolkit: &crate::system::process::toolkit_id::ToolkitId) -> bool {
    match kind(toolkit) {
        ToolkitKind::Gtk4 => false,
        ToolkitKind::Other => is_gecko(toolkit),
        _ => true,
    }
}

pub(crate) trait IndexLookup {
    fn accessible_indices(&self) -> bool;

    /// Whether the container answers for exactly the children it presents,
    /// which is the count an open popup's list gives.
    fn counted_indices(&self) -> Result<bool, AdapterError>;
    fn index(&self, item: &AtspiElement) -> Result<i32, AdapterError>;
    fn child(&self, index: i32) -> Result<(String, String), AdapterError>;
    fn select(&self, index: i32) -> Result<WriteReply, AdapterError>;

    /// Whether the child found at the index of `item` is `item`. An object
    /// the toolkit marks transient may be created again at another address,
    /// so for it the child at its index is the item.
    fn names_item(&self, item: &AtspiElement, child: &(String, String)) -> bool {
        child.0 == item.bus_name() && child.1 == item.path()
    }
}

impl Target<'_> {
    /// Whether the container is a table: the children of a table are its
    /// cells, and its `Selection` indexes them as the `Table` interface does,
    /// so the index of a cell in its parent is the index `SelectChild` takes.
    fn indexes_cells(&self) -> bool {
        self.view()
            .ok()
            .and_then(|view| {
                view.interfaces()
                    .map(|names| names.iter().any(|name| name == TABLE_INTERFACE))
            })
            .unwrap_or(false)
    }

    fn native_child_exists(&self, index: i32) -> Result<bool, AdapterError> {
        let connection = self.bus.get(self.deadline)?;
        let element = self.element;
        within(self.deadline, async {
            let reply = connection
                .inner()
                .call_method(
                    Some(element.bus_name()),
                    element.path(),
                    Some(super::select_exclusive::SELECTION_INTERFACE),
                    "IsChildSelected",
                    &(index,),
                )
                .await;
            match reply {
                Ok(_) => Ok(true),
                Err(error) if fault_of(&error) == Fault::InvalidArgs => Ok(false),
                Err(error) => Err(crate::system::classify(&error)),
            }
        })
    }
}

impl IndexLookup for Target<'_> {
    fn select(&self, index: i32) -> Result<WriteReply, AdapterError> {
        invoke(
            self,
            Call {
                interface: super::select_exclusive::SELECTION_INTERFACE,
                method: "SelectChild",
                body: &(index,),
                kind: WriteKind::SelectChild,
            },
        )
    }

    fn names_item(&self, item: &AtspiElement, child: &(String, String)) -> bool {
        (child.0 == item.bus_name() && child.1 == item.path())
            || crate::tree::capabilities::action_read::read_node_view(
                self.bus,
                &crate::actions::select::handle_of(item),
                self.deadline,
            )
            .is_ok_and(|view| {
                view.role() == Some(TABLE_CELL) && view.state(TRANSIENT) == Some(true)
            })
    }

    fn accessible_indices(&self) -> bool {
        let toolkit = crate::tree::live_read::live_offscreen::toolkit_of(
            self.bus,
            self.element,
            self.deadline,
        );
        supports_indices(&toolkit) || self.indexes_cells()
    }

    fn counted_indices(&self) -> Result<bool, AdapterError> {
        let connection = self.bus.get(self.deadline)?;
        let element = self.element;
        let presented = within(self.deadline, async {
            list_children(connection.inner(), element).await
        })?
        .len();
        match i32::try_from(presented) {
            Ok(count) if count > 0 => {
                Ok(self.native_child_exists(count - 1)? && !self.native_child_exists(count)?)
            }
            _ => Ok(false),
        }
    }

    fn index(&self, item: &AtspiElement) -> Result<i32, AdapterError> {
        let connection = self.bus.get(self.deadline)?;
        within(self.deadline, async {
            let reply = connection
                .inner()
                .call_method(
                    Some(item.bus_name()),
                    item.path(),
                    Some(ACCESSIBLE_INTERFACE),
                    "GetIndexInParent",
                    &(),
                )
                .await
                .map_err(|error| crate::system::classify(&error))?;
            reply
                .body()
                .deserialize()
                .map_err(|error| AdapterError::internal(error.to_string()))
        })
    }

    fn child(&self, index: i32) -> Result<(String, String), AdapterError> {
        let connection = self.bus.get(self.deadline)?;
        within(self.deadline, async {
            let reply = connection
                .inner()
                .call_method(
                    Some(self.element.bus_name()),
                    self.element.path(),
                    Some(ACCESSIBLE_INTERFACE),
                    "GetChildAtIndex",
                    &(index,),
                )
                .await
                .map_err(|error| crate::system::classify(&error))?;
            let (bus, path): (String, zbus::zvariant::OwnedObjectPath) = reply
                .body()
                .deserialize()
                .map_err(|error| AdapterError::internal(error.to_string()))?;
            Ok((bus, path.to_string()))
        })
    }
}

pub(crate) fn write(
    lookup: &impl IndexLookup,
    item: &AtspiElement,
) -> Result<WriteReply, AdapterError> {
    lookup.select(resolve(lookup, item)?)
}

fn unproven() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        "The container's selection indices cannot be mapped to accessible rows safely",
    )
    .with_suggestion(format!(
        "A headless select cannot establish a safe index mapping, so refreshing or retrying it does not help. {} The result is checked against the row's selected state.",
        agent_desktop_core::headed_mode_suggestion("moves the pointer to click the row on X11")
    ))
    .with_details(serde_json::json!({ "kind": UNPROVEN_INDEX_KIND, "retryable": false }))
    .with_disposition(DeliverySemantics::not_delivered())
}

/// The index of `item` for a write that also clears the selection: only a
/// proof the toolkit itself gives is enough.
pub(crate) fn resolve(lookup: &impl IndexLookup, item: &AtspiElement) -> Result<i32, AdapterError> {
    if !lookup.accessible_indices() {
        return Err(unproven());
    }
    revalidated(lookup, item)
}

/// The index of `item` in the list of an open popup, whose commit is checked
/// against the value the control shows afterwards. On GTK 4 the accessible
/// children of a list view are the item widgets it presents, while
/// `SelectChild` indexes all of its item widgets, so the two index spaces are
/// the same exactly when no item widget goes unpresented. That holds when the
/// call about the last presented child is answered and the call about the
/// index past it is refused: the widget count is then the presented count.
/// The proof belongs to popup lists only. A general container can present a
/// header and hide a row, leaving both counts equal while every index past
/// the header names another item (probe L41-12), so a select on one needs the
/// toolkit's own index promise.
pub(crate) fn resolve_counted(
    lookup: &impl IndexLookup,
    item: &AtspiElement,
) -> Result<i32, AdapterError> {
    if !lookup.accessible_indices() && !lookup.counted_indices()? {
        return Err(unproven());
    }
    revalidated(lookup, item)
}

pub(crate) fn write_counted(
    lookup: &impl IndexLookup,
    item: &AtspiElement,
) -> Result<WriteReply, AdapterError> {
    lookup.select(resolve_counted(lookup, item)?)
}

fn revalidated(lookup: &impl IndexLookup, item: &AtspiElement) -> Result<i32, AdapterError> {
    let index = lookup.index(item)?;
    if index >= 0 {
        let child = lookup.child(index)?;
        if lookup.names_item(item, &child) {
            return Ok(index);
        }
    }
    Err(AdapterError::new(
        ErrorCode::StaleRef,
        "The selection index no longer names the intended row",
    )
    .with_disposition(DeliverySemantics::not_delivered()))
}

#[cfg(test)]
#[path = "select_index_tests.rs"]
mod tests;
