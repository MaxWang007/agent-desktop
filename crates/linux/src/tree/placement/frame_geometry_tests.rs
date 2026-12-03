use super::*;

fn rect(x: i32, y: i32, width: i32, height: i32) -> Extents {
    Extents {
        x,
        y,
        width,
        height,
    }
}

fn toolkit(name: &str, version: &str) -> ToolkitId {
    ToolkitId {
        name: Some(name.to_owned()),
        version: Some(version.to_owned()),
    }
}

#[test]
fn global_and_gtk4_bounds_use_their_distinct_coordinate_sources() {
    let screen = rect(100, 137, 420, 34);
    assert_eq!(
        pointer_bounds(&toolkit("gtk", "3.24"), screen, rect(0, 0, 420, 34), None),
        Some(screen)
    );
    assert_eq!(
        pointer_bounds(
            &toolkit("gtk", "4.14"),
            rect(0, 0, 558, 54),
            rect(329, 285, 558, 54),
            Some((302, 260))
        ),
        Some(rect(631, 545, 558, 54))
    );
    assert_eq!(
        pointer_bounds(
            &toolkit("gtk", "4.14"),
            rect(0, 0, 558, 54),
            rect(329, 285, 558, 54),
            None
        ),
        None
    );
    let unknown = ToolkitId::default();
    assert_eq!(
        pointer_bounds(&unknown, rect(0, 0, 9, 9), rect(5, 6, 9, 9), Some((10, 20))),
        Some(rect(15, 26, 9, 9))
    );
    assert_eq!(
        pointer_bounds(
            &toolkit("gtk", "4.14"),
            rect(0, 0, 9, 9),
            rect(i32::MIN, i32::MIN, 9, 9),
            Some((1, 1))
        ),
        None
    );
}

#[test]
fn calibration_requires_agreeing_global_origins_and_uses_client_origin_for_gtk4() {
    let gtk3 = toolkit("gtk", "3.24");
    let screen = rect(100, 137, 420, 34);
    let window = rect(0, 0, 420, 34);
    for (origin, expected) in [
        ((100, 137), true),
        ((101, 136), true),
        ((102, 137), false),
        ((100, 139), false),
    ] {
        assert_eq!(
            origins_agree(screen, window, origin),
            expected,
            "{origin:?}"
        );
    }
    assert!(origins_agree(
        rect(117, 142, 420, 34),
        rect(17, 5, 420, 34),
        (100, 137)
    ));
    assert!(!origins_agree(rect(117, 142, 420, 34), window, (100, 137)));
    assert!(calibrate(&gtk3, screen, window, Some((100, 137))).is_some());
    assert_eq!(calibrate(&gtk3, screen, window, Some((300, 137))), None);
    assert_eq!(calibrate(&gtk3, screen, window, None), None);

    let gtk4 = toolkit("gtk", "4.14");
    let calibrated = calibrate(
        &gtk4,
        rect(0, 0, 558, 54),
        rect(329, 285, 558, 54),
        Some((302, 260)),
    )
    .expect("client origin calibrates a non-global toolkit");
    assert_eq!(calibrated.rect, rect(631, 545, 558, 54));
    assert_eq!(calibrated.window_origin, (302, 260));
    assert_eq!(
        window_point(calibrated.window_origin, (700, 560)),
        Some((398, 300))
    );
}

#[test]
fn popup_translation_uses_popup_root_and_checked_arithmetic_rejects_overflow() {
    let origin = popup_origin((541, 189), rect(196, 6, 274, 418));
    assert_eq!(origin, Some((345, 183)));
    assert_eq!(
        pointer_bounds(
            &toolkit("gtk", "4.14"),
            rect(0, 0, 214, 32),
            rect(208, 50, 214, 32),
            origin
        ),
        Some(rect(553, 233, 214, 32))
    );
    assert_eq!(popup_origin((i32::MIN, 0), rect(1, 0, 1, 1)), None);
    assert_eq!(window_point((i32::MIN, 0), (i32::MAX, 0)), None);
    assert_eq!(to_pointer_frame((i32::MAX, 0), rect(1, 0, 1, 1)), None);
}

#[test]
fn a_nonzero_window_offset_keeps_the_global_client_origin() {
    let gtk3 = toolkit("gtk", "3.24");
    let calibrated = calibrate(
        &gtk3,
        rect(117, 142, 420, 34),
        rect(17, 5, 420, 34),
        Some((100, 137)),
    )
    .expect("the window offset participates in calibration");
    assert_eq!(calibrated.window_origin, (100, 137));
    assert_eq!(
        window_point(calibrated.window_origin, (310, 154)),
        Some((210, 17))
    );
}

#[test]
fn drifted_window_origin_reaches_only_inside_the_client_with_a_self_hit() {
    use crate::tree::hit_test::hit_verdict::{Landing, Verdict, require_self_hit};
    let qt = toolkit("qt", "6.4");
    let client = rect(66, 69, 640, 480);
    let origin = (66, 69);
    let screens = [rect(154, 123, 74, 32), rect(754, 123, 74, 32)];
    for (inside, screen) in [true, false].into_iter().zip(screens) {
        for agree in [false, true] {
            let window = rect(
                screen.x - 66,
                screen.y - if agree { 69 } else { 104 },
                74,
                32,
            );
            let calibrated = calibrate(&qt, screen, window, Some(origin))
                .or_else(|| calibrate_by_screen(&qt, screen, window, client));
            for (self_hit, landing) in [(true, Landing::OnTarget), (false, Landing::Ancestor)] {
                let verdict = calibrated.map_or(Verdict::Unknown, |c| {
                    require_self_hit(c.screen_only, landing, Verdict::Reaches)
                });
                let expected = agree || inside && self_hit;
                assert_eq!(
                    verdict == Verdict::Reaches,
                    expected,
                    "inside {inside} agree {agree} self_hit {self_hit}"
                );
            }
        }
    }
    let recorded = calibrate_by_screen(&qt, screens[0], rect(88, 19, 74, 32), client)
        .expect("the recorded kate geometry calibrates by screen");
    assert_eq!(recorded.window_origin, (66, 104));
    assert!(recorded.screen_only);
}

fn size(width: i32, height: i32) -> Extents {
    Extents {
        x: 0,
        y: 0,
        width,
        height,
    }
}

#[test]
fn a_window_drawn_at_a_whole_factor_has_that_scale_for_every_size_and_shadow() {
    for scale in 1..=4 {
        for logical in [(80, 60), (411, 490), (1000, 700)] {
            for edge in [0, 12, 40] {
                let shadow = (edge, edge, edge, edge);
                let client = size(logical.0 * scale + 2 * edge, logical.1 * scale + 2 * edge);
                assert_eq!(
                    frame_scale(size(logical.0, logical.1), client, shadow),
                    scale,
                    "{logical:?} at {scale} with a shadow of {edge}"
                );
            }
        }
    }
}

#[test]
fn a_ratio_that_is_not_a_whole_factor_is_no_evidence_of_a_scale() {
    let frame = size(400, 300);
    for (width, height) in [
        (600, 450),
        (1000, 750),
        (800, 450),
        (400, 600),
        (1700, 1275),
    ] {
        assert_eq!(
            frame_scale(frame, size(width, height), (0, 0, 0, 0)),
            1,
            "{width}x{height}"
        );
    }
}

#[test]
fn an_unsized_frame_or_client_is_no_evidence_of_a_scale() {
    assert_eq!(frame_scale(size(0, 0), size(800, 600), (0, 0, 0, 0)), 1);
    assert_eq!(frame_scale(size(400, 300), size(0, 0), (0, 0, 0, 0)), 1);
    assert_eq!(frame_scale(size(-4, 300), size(800, 600), (0, 0, 0, 0)), 1);
}

#[test]
fn scaling_by_one_changes_nothing_and_scaling_round_trips_a_point() {
    let rect = Extents {
        x: -5,
        y: 7,
        width: 30,
        height: 20,
    };
    assert_eq!(scaled(rect, 1), Some(rect));
    for scale in 1..=4 {
        for point in [(0, 0), (1, 1), (-3, 9), (151, 95)] {
            let physical = (point.0 * scale, point.1 * scale);
            assert_eq!(unscaled_point(physical, scale), point);
        }
    }
    let huge = Extents {
        x: i32::MAX,
        ..rect
    };
    assert_eq!(scaled(huge, 2), None);
}
