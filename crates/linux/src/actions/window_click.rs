//! A click at a window-relative point delivered only through the
//! accessibility bus. The window's live frame bounds the point,
//! `GetAccessibleAtPoint` in window coordinates, followed level by level from
//! the window as toolkits that answer one level at a time need, names the
//! element under it, and that element, or the nearest ancestor (at most four
//! up) that takes the same click `click <ref>` performs, receives it.
//! No pointer moves, no key or button event is synthesized and no window is
//! raised.

use agent_desktop_core::{
    Action, ActionRequest, ActionResult, AdapterError, Deadline, DeclaredEffect, Effect, ErrorCode,
    InteractionLease, InteractionPolicy, MouseEvent, OperationReport, OperationTarget, Point, Rect,
    WindowInfo, covered, find_actionable, local_in_frame, nothing_actionable, require_plain_click,
    soft,
};

use futures_util::future::join;
use zbus::Connection;

use crate::actions::click::{can_click_view, click};
use crate::actions::context::Target;
use crate::actions::foreground::foreground_effect;
use crate::system::window::window_id;
use crate::system::window::window_ops::{require_complete_frames, windows_of_process};
use crate::system::{REGISTRY_ROOT_PATH, SharedBus, owner_process_id, within};
use crate::tree::capabilities::action_read::read_node_view;
use crate::tree::element::ancestry;
use crate::tree::hit_test::hit_descent::{BusNodes, NodeSource, descend, same};
use crate::tree::placement::frame_geometry::{frame_scale, unscaled_point};
use crate::tree::properties::toolkit_trust::{ToolkitKind, kind, read_toolkit};
use crate::tree::surfaces::window_extents::read_window_extents_async;
use crate::tree::{AtspiElement, Extents, ReadPurpose, atspi_element, read_node_for};

const FOREGROUND_ANCESTOR_LIMIT: usize = 16;
const OPENS_DIALOG: &str = "opens_dialog";

fn unsent(code: ErrorCode, message: &str) -> AdapterError {
    AdapterError::new(code, message).unsent()
}

fn same_bus(hit: &str, window: &str) -> bool {
    !hit.is_empty() && hit == window
}

fn locate_window(
    bus: &SharedBus,
    connection: &Connection,
    window_id: &str,
    deadline: Deadline,
) -> Result<(WindowInfo, AtspiElement), AdapterError> {
    let (bus_name, path) = window_id::decode(window_id).map_err(AdapterError::unsent)?;
    let gone = || unsent(ErrorCode::WindowNotFound, "The window is no longer open");
    let pid = within(deadline, async {
        Ok(owner_process_id(connection, &bus_name).await)
    })?
    .map_err(|_| gone())?;
    let (windows, read) = windows_of_process(bus, pid, deadline)?;
    let Some(info) = windows.into_iter().find(|window| window.id == window_id) else {
        require_complete_frames(read)?;
        return Err(gone());
    };
    let mut window = AtspiElement::new(bus_name, path, pid);
    window.set_ancestry(ancestry::of_root(&window));
    Ok((info, window))
}

/// The offset Qt needs to turn a window-relative point into the screen
/// coordinate its `GetAccessibleAtPoint` expects. Qt reports every node's
/// screen position, while GTK and the others answer window coordinates, so
/// the offset is the window's screen origin less its window extents.
fn screen_origin(
    connection: &Connection,
    window: &AtspiElement,
    window_extents: &Extents,
    deadline: Deadline,
) -> Result<Option<(i32, i32)>, AdapterError> {
    let root = AtspiElement::new(window.bus_name(), REGISTRY_ROOT_PATH, window.pid());
    let (screen, toolkit) = within(deadline, async {
        Ok(join(
            read_node_for(connection, window, ReadPurpose::Bounds),
            read_toolkit(connection, &root),
        )
        .await)
    })?;
    if kind(&toolkit?) != ToolkitKind::Qt {
        return Ok(None);
    }
    let Ok((node, _)) = screen else {
        return Ok(None);
    };
    let Some(screen) = node.extents.present().copied() else {
        return Ok(None);
    };
    Ok(screen
        .x
        .checked_sub(window_extents.x)
        .zip(screen.y.checked_sub(window_extents.y)))
}

fn is_pressable(
    bus: &SharedBus,
    element: &AtspiElement,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let handle = element.clone().into_native_handle();
    let Some(view) = soft(read_node_view(bus, &handle, deadline))? else {
        return Ok(false);
    };
    Ok(can_click_view(&view))
}

fn press(
    bus: &SharedBus,
    element: &AtspiElement,
    deadline: Deadline,
) -> Result<ActionResult, AdapterError> {
    let handle = element.clone().into_native_handle();
    let target = Target {
        bus,
        handle: &handle,
        element: atspi_element(&handle)?,
        deadline,
    };
    click(&target)
}

/// Refuses unsent when the press would show the user a menu or a dialog and
/// `policy` does not allow taking the foreground.
fn require_no_foreground(
    policy: InteractionPolicy,
    declared: Option<DeclaredEffect>,
) -> Result<(), AdapterError> {
    let Some(declared) = declared else {
        return Ok(());
    };
    policy
        .require(declared.effect, "mouse-click")
        .map_err(|error| {
            error
                .with_details(serde_json::json!({
                    "foreground_effect": true,
                    "kind": declared.kind,
                }))
                .unsent()
        })
}

fn declared_unreadable() -> DeclaredEffect {
    DeclaredEffect {
        effect: Effect::FocusSteal,
        kind: OPENS_DIALOG,
    }
}

/// Refuses unsent when any read declares a foreground effect. A read that failed
/// counts as one that may open a dialog, unless `policy` allows taking the
/// foreground, because unread evidence never proves a click safe.
fn require_clear(
    policy: InteractionPolicy,
    reads: impl IntoIterator<Item = Result<Option<DeclaredEffect>, AdapterError>>,
) -> Result<(), AdapterError> {
    for read in reads {
        let declared = match read {
            Ok(declared) => declared,
            Err(_) if policy.allow_focus_steal => None,
            Err(_) => Some(declared_unreadable()),
        };
        require_no_foreground(policy, declared)?;
    }
    Ok(())
}

fn push_unique(targets: &mut Vec<AtspiElement>, node: AtspiElement) {
    if !targets.iter().any(|seen| same(seen, &node)) {
        targets.push(node);
    }
}

/// Converts a window-relative point in the listed bounds' units into logical
/// AT-SPI window coordinates. On scaled X11 windows, `listed` is in physical
/// pixels while AT-SPI `frame` is in logical pixels, so the point is checked
/// against `listed` and scaled down by the proven integer factor.
fn logical_point(
    frame: Extents,
    listed: Option<Rect>,
    point: &Point,
) -> Result<(i32, i32), AdapterError> {
    let listed = listed.filter(|bounds| bounds.width > 0.0 && bounds.height > 0.0);
    let size = listed.map_or((f64::from(frame.width), f64::from(frame.height)), |b| {
        (b.width, b.height)
    });
    let checked = local_in_frame(size, point)?;
    let scale = listed.map_or(1, |bounds| {
        frame_scale(
            frame,
            Extents {
                x: bounds.x.round() as i32,
                y: bounds.y.round() as i32,
                width: bounds.width.round() as i32,
                height: bounds.height.round() as i32,
            },
            (0, 0, 0, 0),
        )
    });
    Ok(unscaled_point((checked.x as i32, checked.y as i32), scale))
}

/// The nodes a click could show a foreground effect from: the landing node at
/// the point, the pressed node, and every live ancestor climbing `parent` until
/// `window` is reached, so a single-hop hit query cannot skip a combo box, menu
/// button or dialog owner above a deep descendant. Returns `Err` when `parent`
/// fails, returns `None` before reaching `window`, leaves `window`'s bus, cycles
/// or exceeds the cap, so headless callers fail closed on any unverified path.
fn foreground_targets(
    window: &AtspiElement,
    chain: &[AtspiElement],
    element: &AtspiElement,
    mut parent: impl FnMut(&AtspiElement) -> Result<Option<AtspiElement>, AdapterError>,
) -> Result<Vec<AtspiElement>, AdapterError> {
    let mut targets: Vec<AtspiElement> = Vec::new();
    let start = chain.last().unwrap_or(element);
    push_unique(&mut targets, start.clone());
    push_unique(&mut targets, element.clone());
    let mut current = start.clone();
    let mut reached_window = false;
    for _ in 0..FOREGROUND_ANCESTOR_LIMIT {
        let Some(next) = parent(&current)? else {
            return Err(unsent(
                ErrorCode::ActionFailed,
                "Could not verify ancestors up to the window",
            ));
        };
        if same(&next, window) {
            reached_window = true;
            break;
        }
        if !same_bus(next.bus_name(), window.bus_name())
            || (targets.iter().any(|seen| same(seen, &next)) && !same(&next, element))
        {
            return Err(unsent(
                ErrorCode::ActionFailed,
                "Could not verify ancestors up to the window",
            ));
        }
        push_unique(&mut targets, next.clone());
        current = next;
    }
    if !reached_window {
        return Err(unsent(
            ErrorCode::ActionFailed,
            "Ancestor chain exceeded foreground inspection depth",
        ));
    }
    for ancestor in chain.iter().rev() {
        push_unique(&mut targets, ancestor.clone());
    }
    Ok(targets)
}

pub(crate) fn click_window(
    bus: &SharedBus,
    window_id: &str,
    event: &MouseEvent,
    policy: InteractionPolicy,
    lease: &InteractionLease,
) -> Result<OperationReport, AdapterError> {
    require_plain_click(event)?;
    let deadline = lease.deadline();
    let session = bus.get(deadline)?;
    let connection = session.inner();
    let (info, window) = locate_window(bus, connection, window_id, deadline)?;
    let frame = within(deadline, async {
        read_window_extents_async(connection, &window).await
    })?
    .ok_or_else(|| {
        unsent(
            ErrorCode::ActionFailed,
            "The window's frame could not be read",
        )
    })?;
    let point = logical_point(frame, info.bounds, &event.point)?;
    let mut nodes = BusNodes {
        connection,
        deadline,
        screen_origin: screen_origin(connection, &window, &frame, deadline)?,
    };
    let chain = descend(&mut nodes, &window, point, deadline)?
        .map(|chain| {
            chain
                .into_iter()
                .filter(|element| *element != window)
                .map(|mut element| {
                    element.set_ancestry(ancestry::child(&window, None));
                    element
                })
                .collect::<Vec<_>>()
        })
        .filter(|chain| !chain.is_empty())
        .ok_or_else(nothing_actionable)?;
    if !chain
        .iter()
        .all(|element| same_bus(element.bus_name(), window.bus_name()))
    {
        return Err(covered(
            "The element at that point belongs to another application",
        ));
    }
    let deepest = chain[chain.len() - 1].clone();
    let element = find_actionable(
        deepest,
        |element| is_pressable(bus, element, deadline),
        |element| {
            Ok(nodes
                .verified_parent(element)?
                .filter(|parent| {
                    *parent != window && same_bus(parent.bus_name(), window.bus_name())
                })
                .map(|mut parent| {
                    parent.set_ancestry(ancestry::child(&window, None));
                    parent
                }))
        },
    )?
    .ok_or_else(nothing_actionable)?;
    if !policy.allow_focus_steal {
        let mut request = ActionRequest::headless(Action::Click);
        request.policy = policy;
        let targets = match foreground_targets(&window, &chain, &element, |node| {
            Ok(nodes.verified_parent(node)?.map(|mut parent| {
                parent.set_ancestry(ancestry::child(&window, None));
                parent
            }))
        }) {
            Ok(targets) => targets,
            Err(_) => {
                require_no_foreground(policy, Some(declared_unreadable()))?;
                Vec::new()
            }
        };
        require_clear(
            policy,
            targets.iter().map(|target| {
                let handle = target.clone().into_native_handle();
                foreground_effect(bus, &handle, &request, deadline)
            }),
        )?;
    }
    let result = press(bus, &element, deadline)?;
    Ok(OperationReport::new(
        result,
        OperationTarget::for_window(&info)?,
    ))
}

#[cfg(test)]
#[path = "window_click_tests.rs"]
mod tests;
