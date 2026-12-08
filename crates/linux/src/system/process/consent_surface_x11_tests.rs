use agent_desktop_core::{
    Action, ActionRequest, DragParams, InteractionLease, KeyCombo, MouseButton, MouseEvent,
    MouseEventKind, NativeHandle, Point,
};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, EventMask, GrabMode, InputFocus, PropMode};
use x11rb::wrapper::ConnectionExt;

use super::tests::{own_backend_name, refused};
use super::{refuse_consent_surface_at, refuse_focused_consent_surface};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::x11::seam::Seam;
use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive};

const TEST: &str = "system::process::consent_surface::x11_tests::";

/// An X11 display whose one window, at 0,0 and 200x150, is listed, stacked
/// and active, and is owned by this process, which also owns a portal backend
/// name on the session bus of the child that runs the check.
pub(super) fn consent_window(
    seam: &AtspiSeam,
) -> ((zbus::Connection, Seam), Vec<(String, String)>) {
    let (owner, _) = own_backend_name(seam);
    let display = Seam::start();
    display.declare_manager();
    let window = display.window(std::process::id());
    for name in [
        "_NET_CLIENT_LIST",
        "_NET_CLIENT_LIST_STACKING",
        "_NET_ACTIVE_WINDOW",
    ] {
        display
            .connection
            .change_property32(
                PropMode::REPLACE,
                display.root,
                display.atom(name),
                AtomEnum::WINDOW,
                &[window],
            )
            .expect("published");
    }
    display
        .connection
        .set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)
        .expect("focused");
    display.connection.flush().expect("flushed");
    let variable = ("DISPLAY".to_owned(), display.server.display.clone());
    ((owner, display), vec![variable])
}

pub(super) fn x11(scene: &Scene) -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::X11Native(scene.variable("DISPLAY")), None)
}

pub(super) fn lease(scene: &Scene) -> InteractionLease {
    InteractionLease::guarded(scene.deadline(), ()).expect("a lease")
}

const ON_DIALOG: Point = Point { x: 50.0, y: 50.0 };
const BESIDE: Point = Point { x: 400.0, y: 300.0 };

#[test]
fn a_targetless_press_into_a_focused_consent_dialog_is_refused() {
    drive(
        &format!("{TEST}a_targetless_press_into_a_focused_consent_dialog_is_refused"),
        &[],
        consent_window,
        |scene: &Scene| {
            let press = Action::PressKey(KeyCombo {
                key: "return".to_owned(),
                modifiers: Vec::new(),
            });
            refused(
                crate::actions::execute_action(
                    &scene.bus,
                    crate::actions::call::test_caps(),
                    &NativeHandle::null(),
                    ActionRequest::headless(press),
                    &lease(scene),
                )
                .expect_err("keys for a focused consent dialog are refused"),
            );
        },
    );
}

#[test]
fn a_coordinate_click_or_wheel_on_a_consent_dialog_is_refused_and_beside_it_is_not() {
    drive(
        &format!(
            "{TEST}a_coordinate_click_or_wheel_on_a_consent_dialog_is_refused_and_beside_it_is_not"
        ),
        &[],
        consent_window,
        |scene: &Scene| {
            let caps = x11(scene);
            for kind in [
                MouseEventKind::Click { count: 1 },
                MouseEventKind::Wheel {
                    delta_x: 0.0,
                    delta_y: 3.0,
                },
            ] {
                let event = MouseEvent {
                    kind,
                    point: ON_DIALOG,
                    button: MouseButton::Left,
                    modifiers: Vec::new(),
                };
                refused(
                    crate::input::deliver::mouse_event(&caps, &event, &lease(scene))
                        .expect_err("pointer input on a consent dialog is refused"),
                );
            }
            refuse_consent_surface_at(&caps, &[&BESIDE], scene.deadline())
                .expect("a point beside the dialog is not on it");
        },
    );
}

#[test]
fn a_drag_that_ends_on_a_consent_dialog_is_refused() {
    drive(
        &format!("{TEST}a_drag_that_ends_on_a_consent_dialog_is_refused"),
        &[],
        consent_window,
        |scene: &Scene| {
            let drag = DragParams {
                from: BESIDE,
                to: ON_DIALOG,
                duration_ms: None,
                drop_delay_ms: None,
            };
            refused(
                crate::input::deliver::drag(&x11(scene), &drag, &lease(scene))
                    .expect_err("a drop on a consent dialog is refused"),
            );
        },
    );
}

fn focused_ordinary_window(seam: &AtspiSeam) -> ((zbus::Connection, Seam), Vec<(String, String)>) {
    let (owner, _) = own_backend_name(seam);
    let display = Seam::start();
    display.declare_manager();
    let window = display.window(1);
    for name in [
        "_NET_CLIENT_LIST",
        "_NET_CLIENT_LIST_STACKING",
        "_NET_ACTIVE_WINDOW",
    ] {
        display
            .connection
            .change_property32(
                PropMode::REPLACE,
                display.root,
                display.atom(name),
                AtomEnum::WINDOW,
                &[window],
            )
            .expect("published");
    }
    display
        .connection
        .set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)
        .expect("focused");
    display.connection.flush().expect("flushed");
    let variable = ("DISPLAY".to_owned(), display.server.display.clone());
    ((owner, display), vec![variable])
}

#[test]
fn a_held_keyboard_or_pointer_grab_leaves_focused_input_unprovable() {
    drive(
        &format!("{TEST}a_held_keyboard_or_pointer_grab_leaves_focused_input_unprovable"),
        &[],
        focused_ordinary_window,
        |scene: &Scene| {
            let caps = x11(scene);
            refuse_focused_consent_surface(&caps, scene.deadline())
                .expect("an ordinary focused window that owns no backend allows keys");
            refuse_consent_surface_at(&caps, &[&ON_DIALOG], scene.deadline())
                .expect("an ordinary window under the point allows pointers");
            let (grab, screen) = crate::system::x11::connect(&scene.variable("DISPLAY"))
                .expect("a second connection");
            let root = grab.setup().roots[screen].root;
            grab.grab_keyboard(
                false,
                root,
                x11rb::CURRENT_TIME,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )
            .expect("grab sent")
            .reply()
            .expect("grab answered");
            grab.grab_pointer(
                false,
                root,
                EventMask::NO_EVENT,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                x11rb::NONE,
                x11rb::NONE,
                x11rb::CURRENT_TIME,
            )
            .expect("grab sent")
            .reply()
            .expect("grab answered");
            grab.flush().expect("flushed");
            refused(
                refuse_focused_consent_surface(&caps, scene.deadline())
                    .expect_err("a held keyboard grab makes the focus unprovable"),
            );
            refused(
                refuse_consent_surface_at(&caps, &[&ON_DIALOG], scene.deadline())
                    .expect_err("a held pointer grab makes the target unprovable"),
            );
            let _ = grab.ungrab_keyboard(x11rb::CURRENT_TIME);
            let _ = grab.ungrab_pointer(x11rb::CURRENT_TIME);
            grab.flush().expect("flushed");
            refuse_focused_consent_surface(&caps, scene.deadline())
                .expect("released grabs allow keys again");
            refuse_consent_surface_at(&caps, &[&ON_DIALOG], scene.deadline())
                .expect("released grabs allow pointers again");
        },
    );
}
