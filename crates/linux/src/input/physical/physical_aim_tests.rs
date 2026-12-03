use agent_desktop_core::Point;

use super::validate;
use crate::system::x11::window::window_x11_state::WindowX11State;
use crate::tree::Extents;
use crate::tree::placement::Placement;

fn rect(x: i32, y: i32, width: i32, height: i32) -> Extents {
    Extents {
        x,
        y,
        width,
        height,
    }
}

fn placed(scale: i32) -> Placement {
    Placement {
        node: Some(rect(30, 10, 50, 20)),
        frame: Some(rect(0, 0, 400, 300)),
        x11: Some(WindowX11State {
            client_id: 7,
            hidden: false,
            client_origin: (100, 100),
            shadow: (0, 0, 0, 0),
            scale,
        }),
        ..Placement::default()
    }
}

#[test]
fn a_point_is_judged_in_window_coordinates_at_every_scale() {
    let point = Point { x: 180.0, y: 140.0 };
    assert!(validate(&point, &placed(2), false).is_ok());
    assert!(validate(&point, &placed(1), false).is_err());
    let at_one = Point { x: 140.0, y: 115.0 };
    assert!(validate(&at_one, &placed(1), false).is_ok());
    assert!(validate(&at_one, &placed(2), false).is_err());
}

#[test]
fn a_point_just_outside_the_scaled_node_is_refused() {
    for point in [
        Point { x: 159.0, y: 140.0 },
        Point { x: 261.0, y: 140.0 },
        Point { x: 180.0, y: 119.0 },
        Point { x: 180.0, y: 161.0 },
    ] {
        assert!(validate(&point, &placed(2), false).is_err(), "{point:?}");
    }
    assert!(validate(&Point { x: 160.0, y: 120.0 }, &placed(2), false).is_ok());
}
