pub(crate) const SELECTED: &str = "AXSelected";

/// `AXOutline` and `AXTable` make `AXSelectedRows` writable; `AXList` and
/// `AXBrowser` columns make `AXSelectedChildren` writable; a spreadsheet
/// grid owns its cell selection through `AXSelectedCells` and refuses the
/// other two. Most elements publish several of these names and accept
/// writes to only one, so each write is verified by readback.
pub(crate) const SELECTION_ATTRIBUTES: [&str; 3] =
    ["AXSelectedRows", "AXSelectedChildren", "AXSelectedCells"];

/// Kept narrow so the settability probe never runs on generic containers.
pub(crate) fn role_activates_by_selection(role: &str) -> bool {
    matches!(
        role,
        "row" | "treeitem" | "cell" | "listitem" | "option" | "tab"
    )
}

/// A selection write is applied asynchronously: the application answers at
/// once and updates the attribute a moment later (Xcode's Settings sidebar
/// reads the old row for the first read after the pane switch). The wait is
/// bounded by the settle budget and the caller's deadline.
pub(crate) fn settled(
    deadline: agent_desktop_core::Deadline,
    mut holds: impl FnMut() -> bool,
) -> bool {
    let settle = deadline.capped(std::time::Duration::from_millis(imp::SELECTION_SETTLE_MS));
    loop {
        if holds() {
            return true;
        }
        if settle.is_expired() {
            return false;
        }
        std::thread::sleep(
            settle
                .remaining()
                .min(std::time::Duration::from_millis(imp::SELECTION_POLL_MS)),
        );
    }
}

#[cfg(any(target_os = "macos", test))]
fn verify_selection(
    delivered: bool,
    verify: impl FnOnce() -> bool,
) -> Result<bool, agent_desktop_core::AdapterError> {
    if !delivered {
        return Ok(false);
    }
    if verify() {
        return Ok(true);
    }
    Err(agent_desktop_core::AdapterError::new(
        agent_desktop_core::ErrorCode::ActionFailed,
        "Selection was delivered but its effect could not be verified",
    )
    .with_disposition(agent_desktop_core::DeliverySemantics::delivered_unverified())
    .with_suggestion("Inspect the selection before deciding whether to act again."))
}

/// Runs selection attempts until one delivers or raises an error that may have
/// mutated the app; only `not_delivered` failures may continue to later writes.
#[cfg(any(target_os = "macos", test))]
fn first_delivered<T>(
    attempts: impl IntoIterator<Item = T>,
    mut write: impl FnMut(
        T,
    ) -> Result<
        agent_desktop_core::DeliveryOutcome,
        agent_desktop_core::AdapterError,
    >,
) -> Result<agent_desktop_core::DeliveryOutcome, agent_desktop_core::AdapterError> {
    let mut first_failure = None;
    for attempt in attempts {
        match write(attempt) {
            Ok(agent_desktop_core::DeliveryOutcome::NotDelivered) => {}
            Ok(outcome) => return Ok(outcome),
            Err(error)
                if error.disposition == agent_desktop_core::DeliverySemantics::not_delivered() =>
            {
                first_failure.get_or_insert(error);
            }
            Err(error) => return Err(error),
        }
    }
    match first_failure {
        Some(error) => Err(error),
        None => Ok(agent_desktop_core::DeliveryOutcome::NotDelivered),
    }
}

/// A target already selected before the write proves nothing by being
/// selected after it, so a selection that held beforehand sends nothing and
/// reports the state as already satisfied.
#[cfg(any(target_os = "macos", test))]
fn settle_selection(
    held_before: bool,
    write: impl FnOnce() -> Result<bool, agent_desktop_core::AdapterError>,
    verify: impl FnOnce() -> bool,
) -> Result<agent_desktop_core::DeliveryOutcome, agent_desktop_core::AdapterError> {
    use agent_desktop_core::{DeliveryObservation, DeliveryOutcome};
    if held_before {
        return Ok(DeliveryOutcome::Satisfied);
    }
    if verify_selection(write()?, verify)? {
        Ok(DeliveryOutcome::Delivered(DeliveryObservation::Verified))
    } else {
        Ok(DeliveryOutcome::NotDelivered)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use agent_desktop_core::{AdapterError, Deadline, DeliveryOutcome};
    use core_foundation::{array::CFArray, base::TCFType};

    use crate::tree::AXElement;

    use super::{SELECTED, SELECTION_ATTRIBUTES};

    const MAX_ANCESTOR_WALK: usize = 6;
    const MAX_SELECTION_READBACK: usize = 64;
    pub(crate) const SELECTION_SETTLE_MS: u64 = 300;
    pub(crate) const SELECTION_POLL_MS: u64 = 25;

    /// Reading the subrole would add nothing: no subrole moves an element into
    /// or out of this set, because the ones that redefine a native role keep a
    /// row a row and a cell a cell.
    pub(crate) fn element_activates_by_selection(element: &AXElement, deadline: Deadline) -> bool {
        crate::tree::properties::attributes::copy_string_attr_result(element, "AXRole", deadline)
            .ok()
            .flatten()
            .is_some_and(|role| {
                super::role_activates_by_selection(crate::tree::roles::ax_role_and_subrole_to_str(
                    &role, None,
                ))
            })
    }

    /// Every write is verified by readback. Which element to select depends on
    /// what the target is: a label is a stand-in for the row around it, while a
    /// row or a cell is the selectable thing itself.
    pub(crate) fn select_within_container(
        element: &AXElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let direct = select_member_directly(element, deadline)?;
        if direct != DeliveryOutcome::NotDelivered {
            return Ok(direct);
        }
        if element_activates_by_selection(element, deadline)
            || advertises_own_selection(element, deadline)
        {
            return select_in_ancestor_containers(element, deadline);
        }
        climb_to_selectable_ancestor(element, deadline)
    }

    /// An element that reports `AXSelected` is a member of a collection, even
    /// when only the collection can write the selection, so it is the thing to
    /// select and never a stand-in for a larger element around it.
    fn advertises_own_selection(element: &AXElement, deadline: Deadline) -> bool {
        crate::tree::properties::attributes::copy_bool_attr_result(element, SELECTED, deadline)
            .is_ok_and(|selected| selected.is_some())
    }

    /// The target is selectable, so the search is for the container that owns
    /// its selection, never for a larger element to select instead. A
    /// spreadsheet keeps cell selection on the table two levels above the cell;
    /// selecting the row in between would answer a question nobody asked.
    fn select_in_ancestor_containers(
        element: &AXElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let mut container = element.clone();
        for _ in 0..MAX_ANCESTOR_WALK {
            let Some(parent) = parent_of(&container, deadline) else {
                return Ok(DeliveryOutcome::NotDelivered);
            };
            let outcome = select_member_in_container(&parent, element, deadline)?;
            if outcome != DeliveryOutcome::NotDelivered {
                return Ok(outcome);
            }
            container = parent;
        }
        Ok(DeliveryOutcome::NotDelivered)
    }

    /// Climbs from the target because the clickable label is usually a
    /// descendant of the selectable row.
    fn climb_to_selectable_ancestor(
        element: &AXElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let mut member = element.clone();
        for _ in 0..MAX_ANCESTOR_WALK {
            let Some(parent) = parent_of(&member, deadline) else {
                return Ok(DeliveryOutcome::NotDelivered);
            };
            let outcome = select_member_in_container(&parent, &member, deadline)?;
            if outcome != DeliveryOutcome::NotDelivered {
                return Ok(outcome);
            }
            member = parent;
            let direct = select_member_directly(&member, deadline)?;
            if direct != DeliveryOutcome::NotDelivered {
                return Ok(direct);
            }
        }
        Ok(DeliveryOutcome::NotDelivered)
    }

    fn select_member_directly(
        member: &AXElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        if !crate::actions::ax_helpers::is_attr_settable(member, SELECTED, deadline)? {
            return Ok(DeliveryOutcome::NotDelivered);
        }
        let selected = || {
            crate::tree::properties::attributes::copy_bool_attr(member, SELECTED, deadline)
                == Some(true)
        };
        super::settle_selection(
            selected(),
            || crate::actions::ax_helpers::set_ax_bool_or_err(member, SELECTED, true, deadline),
            || super::settled(deadline, selected),
        )
    }

    /// A collection may take its selection on an ancestor of the member, an
    /// icon inside the item that the collection lists. Only `not_delivered`
    /// failures continue to later candidates or attributes; any uncertain or
    /// delivered-but-unverified failure stops immediately.
    fn select_member_in_container(
        container: &AXElement,
        member: &AXElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let mut first_failure = None;
        for attribute in SELECTION_ATTRIBUTES {
            if !crate::actions::ax_helpers::is_attr_settable(container, attribute, deadline)? {
                continue;
            }
            let targets = selection_targets(container, member, deadline);
            if selection_contains(container, &targets, attribute, deadline) {
                return Ok(DeliveryOutcome::Satisfied);
            }
            match super::first_delivered(
                selection_candidates(container, member, deadline),
                |candidate| write_selection(container, &candidate, attribute, deadline),
            ) {
                Ok(DeliveryOutcome::NotDelivered) => {}
                Ok(outcome) => return Ok(outcome),
                Err(error)
                    if error.disposition
                        == agent_desktop_core::DeliverySemantics::not_delivered() =>
                {
                    first_failure.get_or_insert(error);
                }
                Err(error) => return Err(error),
            }
        }
        match first_failure {
            Some(error) => Err(error),
            None => Ok(DeliveryOutcome::NotDelivered),
        }
    }

    fn selection_candidates(
        container: &AXElement,
        member: &AXElement,
        deadline: Deadline,
    ) -> Vec<AXElement> {
        let mut candidates = vec![member.clone()];
        for _ in 0..MAX_ANCESTOR_WALK {
            match candidates.last().and_then(|last| parent_of(last, deadline)) {
                Some(parent)
                    if !crate::tree::properties::capabilities::same_element(&parent, container) =>
                {
                    candidates.push(parent)
                }
                _ => break,
            }
        }
        candidates
    }

    fn write_selection(
        container: &AXElement,
        member: &AXElement,
        attribute: &str,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let members = selection_array(member);
        let cf_attr = core_foundation::string::CFString::new(attribute);
        let error = crate::tree::properties::ax_ipc::set_attribute_value(
            container,
            cf_attr.as_concrete_TypeRef(),
            members.as_CFTypeRef(),
            deadline,
        )?;
        let delivered = crate::actions::ax_mutation::classify_result(
            container,
            attribute,
            "AXUIElementSetAttributeValue",
            error,
        )?;
        super::settle_selection(
            false,
            || Ok(delivered),
            || holds_selection(container, member, attribute, deadline),
        )
    }

    /// `AXElement` does not implement `TCFType`, so the array is built through
    /// the CoreFoundation C API.
    fn selection_array(member: &AXElement) -> CFArray {
        let values = [member.0 as *const std::ffi::c_void];
        unsafe {
            let raw = core_foundation_sys::array::CFArrayCreate(
                std::ptr::null(),
                values.as_ptr(),
                1,
                &core_foundation_sys::array::kCFTypeArrayCallBacks,
            );
            CFArray::wrap_under_create_rule(raw)
        }
    }

    fn parent_of(element: &AXElement, deadline: Deadline) -> Option<AXElement> {
        crate::tree::properties::attributes::copy_element_attr_result(element, "AXParent", deadline)
            .ok()
            .flatten()
    }

    fn holds_selection(
        container: &AXElement,
        member: &AXElement,
        attribute: &str,
        deadline: Deadline,
    ) -> bool {
        let targets = selection_targets(container, member, deadline);
        super::settled(deadline, || {
            selection_contains(container, &targets, attribute, deadline)
        })
    }

    /// A container that selects rows reports the row around the cell that was
    /// written, so the member and the ancestors between it and the container
    /// all count as holding the selection.
    fn selection_targets(
        container: &AXElement,
        member: &AXElement,
        deadline: Deadline,
    ) -> Vec<AXElement> {
        let mut targets = vec![member.clone()];
        for _ in 0..crate::tree::properties::selection_owner::MAX_SELECTION_OWNER_DEPTH {
            match targets.last().and_then(|last| parent_of(last, deadline)) {
                Some(parent)
                    if !crate::tree::properties::capabilities::same_element(&parent, container) =>
                {
                    targets.push(parent)
                }
                _ => break,
            }
        }
        targets
    }

    fn selection_contains(
        container: &AXElement,
        targets: &[AXElement],
        attribute: &str,
        deadline: Deadline,
    ) -> bool {
        crate::tree::properties::attributes::copy_ax_array_prefix_result(
            container,
            attribute,
            MAX_SELECTION_READBACK,
            deadline,
        )
        .ok()
        .flatten()
        .is_some_and(|selected| {
            selected.iter().any(|entry| {
                targets.iter().any(|target| {
                    crate::tree::properties::capabilities::same_element(entry, target)
                })
            })
        })
    }
}

pub(crate) use imp::{element_activates_by_selection, select_within_container};

#[cfg(test)]
#[path = "container_select_tests.rs"]
mod tests;
