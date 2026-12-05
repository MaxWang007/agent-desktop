use std::time::Duration;

use agent_desktop_core::{
    Action, ActionResult, AdapterError, ChainRung, Deadline, DeliveryOutcome, DeliverySemantics,
    ErrorCode, NativeHandle, StepMechanism,
};
use serde_json::json;

use super::action_call::{do_action, resolve_verb};
use super::context::Target;
use super::toggle_state::toggle_reporting;
use super::write::mutation::WriteReply;
use crate::actions::chain::run_semantic_chain;
use crate::system::within;
use crate::tree::capabilities::action_names::{click_verbs, toggle_verbs, verbs_for};
use crate::tree::capabilities::action_read::{NodeView, read_node_view};
use crate::tree::capabilities::capability_rules::carries_checked;
use crate::tree::vocabulary::role_numbers::{TABLE_CELL, TOGGLE_BUTTON};
use crate::tree::vocabulary::state_bits::{HAS_POPUP, SELECTABLE};
use crate::tree::{AtspiElement, atspi_element, element::ancestry, list_children};

pub(super) const POLL_STEP: Duration = Duration::from_millis(50);
pub(super) const POPUP_STEP: Duration = Duration::from_millis(50);
pub(super) const POPUP_SETTLE: Duration = Duration::from_millis(1500);
const CLICK_SETTLE: Duration = Duration::from_millis(300);
const INNER_TOGGLE_SCAN: usize = 4;
const CLICK_LABEL: &str = "Action.DoAction";
const SUGGESTION: &str =
    "Refresh the snapshot and inspect the element before deciding whether to retry.";

pub(super) fn refusal(
    code: ErrorCode,
    message: impl Into<String>,
    details: serde_json::Value,
) -> AdapterError {
    AdapterError::new(code, message)
        .with_suggestion(SUGGESTION)
        .with_details(details)
        .with_disposition(DeliverySemantics::not_delivered())
}

pub(super) fn no_semantic_verb(action: &Action) -> AdapterError {
    refusal(
        ErrorCode::ActionNotSupported,
        format!(
            "The element advertises no action that carries {}",
            action.name()
        ),
        json!({ "semantic_verb": "absent" }),
    )
}

pub(super) fn names_of(view: &NodeView) -> Result<&[String], AdapterError> {
    view.action_names().ok_or_else(|| {
        refusal(
            ErrorCode::ActionFailed,
            "The action list of the element could not be read",
            json!({ "action_names": "unread" }),
        )
    })
}

pub(super) fn invoke_verb(
    target: &Target<'_>,
    action: &Action,
    names: &[String],
    verbs: &[&str],
) -> Result<WriteReply, AdapterError> {
    if resolve_verb(names, verbs).is_none() {
        return Err(no_semantic_verb(action));
    }
    do_action(target, names, verbs)
}

pub(super) fn deliver(
    reply: Result<WriteReply, AdapterError>,
    observe: impl FnOnce() -> Option<bool>,
) -> Result<DeliveryOutcome, AdapterError> {
    match reply? {
        WriteReply::Absent => Ok(DeliveryOutcome::NotDelivered),
        WriteReply::Done => Ok(DeliveryOutcome::observed(observe())),
    }
}

pub(super) fn run_single_rung(
    action: &Action,
    deadline: Deadline,
    run: impl FnMut() -> Result<DeliveryOutcome, AdapterError>,
) -> Result<ActionResult, AdapterError> {
    let mut rungs = [ChainRung {
        label: CLICK_LABEL,
        effects: &[],
        mechanism: StepMechanism::SemanticApi,
        run: Box::new(run),
    }];
    run_semantic_chain(action, &mut rungs, deadline, SUGGESTION)
}

pub(super) struct Inner {
    handle: NativeHandle,
}

impl Inner {
    pub(super) fn target<'a>(&'a self, parent: &Target<'a>) -> Result<Target<'a>, AdapterError> {
        Ok(Target {
            bus: parent.bus,
            handle: &self.handle,
            element: atspi_element(&self.handle)?,
            deadline: parent.deadline,
        })
    }
}

fn is_inner_toggle(role: Option<u32>, has_verb: bool) -> bool {
    role == Some(TOGGLE_BUTTON) && has_verb
}

pub(super) fn popup_inner(
    target: &Target<'_>,
    verbs: &[&str],
) -> Result<Option<Inner>, AdapterError> {
    let connection = target.bus.get(target.deadline)?;
    let element = target.element;
    let children = within(target.deadline, async {
        list_children(connection.inner(), element).await
    })?;
    for (bus, path) in children.into_iter().take(INNER_TOGGLE_SCAN) {
        let mut child = AtspiElement::new(bus, path, element.pid());
        child.set_ancestry(ancestry::child(element, None));
        let handle = child.into_native_handle();
        let Ok(view) = read_node_view(target.bus, &handle, target.deadline) else {
            continue;
        };
        let has_verb = view
            .action_names()
            .is_some_and(|names| resolve_verb(names, verbs).is_some());
        if is_inner_toggle(view.role(), has_verb) {
            return Ok(Some(Inner { handle }));
        }
    }
    Ok(None)
}

pub(super) fn opens_popup(view: &NodeView) -> bool {
    view.state(HAS_POPUP) == Some(true)
}

fn toggles_in_place(role: Option<u32>, names: &[String]) -> bool {
    role.is_some_and(carries_checked) && resolve_verb(names, toggle_verbs(None)).is_some()
}

/// Whether a click on a node ends as a selection by its parent: the last
/// rung, offered only to a selectable table cell that names no action of its
/// own. A node with an action of its own keeps every rung it had, in its
/// order, and a node that is not a table cell keeps exactly the rungs it had.
fn click_selects_through_parent(
    role: Option<u32>,
    own_verb: bool,
    selectable: Option<bool>,
) -> bool {
    role == Some(TABLE_CELL) && selectable == Some(true) && !own_verb
}

/// Whether a node carries a click verb that means a click. `activate` on a
/// table cell is the row activation (the double click or Enter), never the
/// selecting click, so for a table cell it does not count.
fn carries_click_verb(role: Option<u32>, names: &[String]) -> bool {
    let verbs = click_verbs(role);
    if role == Some(TABLE_CELL) {
        let clicking: Vec<&str> = verbs
            .iter()
            .copied()
            .filter(|verb| *verb != "activate")
            .collect();
        return resolve_verb(names, &clicking).is_some();
    }
    resolve_verb(names, verbs).is_some()
}

/// Whether a click reaches a route `activate` accepts for this node: its own
/// click verb, its toggle-in-place write, or the selecting click its parent
/// takes for a table cell. A window click uses the same predicate so it never
/// skips a toggle or a selectable cell that `click <ref>` handles.
pub(crate) fn can_click_view(view: &NodeView) -> bool {
    let Some(names) = view.action_names() else {
        return false;
    };
    let role = view.role();
    resolve_verb(names, click_verbs(role)).is_some()
        || toggles_in_place(role, names)
        || click_selects_through_parent(
            role,
            carries_click_verb(role, names),
            view.state(SELECTABLE),
        )
}

fn activate(target: &Target<'_>, action: &Action) -> Result<ActionResult, AdapterError> {
    let view = target.view()?;
    if matches!(action, Action::Click)
        && let Some(result) = super::native_menu::try_click(target, &view)?
    {
        return Ok(result);
    }
    let names = names_of(&view)?;
    if matches!(action, Action::Click)
        && crate::tree::capabilities::action_names::unsupported_entry_activation(
            view.role(),
            names,
            || {
                crate::tree::live_read::live_offscreen::toolkit_of(
                    target.bus,
                    target.element,
                    target.deadline,
                )
            },
        )
    {
        return Err(no_semantic_verb(action));
    }
    let verbs = match action {
        Action::Click => click_verbs(view.role()),
        _ => verbs_for(action),
    };
    let (budget, step) = if opens_popup(&view) {
        (POPUP_SETTLE, POPUP_STEP)
    } else {
        (CLICK_SETTLE, POLL_STEP)
    };
    let before = matches!(action, Action::RightClick).then(|| view.observation());
    let own_verb = resolve_verb(names, verbs).is_some();
    if matches!(action, Action::Click) && !own_verb && toggles_in_place(view.role(), names) {
        return toggle_reporting(target, None, true);
    }
    let click_verb = matches!(action, Action::Click) && carries_click_verb(view.role(), names);
    if click_selects_through_parent(view.role(), click_verb, view.state(SELECTABLE))
        && matches!(action, Action::Click)
    {
        return match super::select::select_parent::select_by_parent(target, &view)? {
            Some(result) => Ok(result),
            None => Err(no_semantic_verb(action)),
        };
    }
    let inner = if own_verb || !opens_popup(&view) {
        None
    } else {
        popup_inner(target, verbs)?
    };
    let run = || {
        let reply = match &inner {
            Some(inner) => {
                let child = inner.target(target)?;
                let child_view = child.view()?;
                let child_names = names_of(&child_view)?;
                invoke_verb(&child, action, child_names, verbs)
            }
            None => invoke_verb(target, action, names, verbs),
        };
        deliver(reply, || {
            before.as_ref().and_then(|before| {
                target.deadline.poll_until(
                    budget,
                    step,
                    || {
                        target
                            .view()
                            .ok()
                            .and_then(|after| after.observation().changed_since(before))
                    },
                    |change| *change == Some(true),
                )
            })
        })
    };
    if matches!(action, Action::Click) {
        super::popup_verify::run(target, &view, None, || {
            run_single_rung(action, target.deadline, run)
        })
    } else {
        run_single_rung(action, target.deadline, run)
    }
}

pub(crate) fn click(target: &Target<'_>) -> Result<ActionResult, AdapterError> {
    activate(target, &Action::Click)
}

pub(crate) fn right_click(target: &Target<'_>) -> Result<ActionResult, AdapterError> {
    activate(target, &Action::RightClick)
}

#[cfg(test)]
#[path = "click_tests.rs"]
mod tests;
