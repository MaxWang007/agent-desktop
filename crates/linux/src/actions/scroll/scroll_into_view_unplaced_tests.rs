use super::*;

fn unplaced_row(waiter: &Clockwork) -> Fake {
    let mut port = Fake::new(waiter.clone());
    port.view.offscreen = None;
    port.view.bounds_provable = false;
    port.geometry.target = Some(rect(i32::MIN, i32::MIN, 174, 22));
    port.geometry.container = Some(rect(0, 0, 200, 46));
    port.geometry.neighbour = Some((2, rect(0, 24, 174, 22)));
    port.range = Some(BarRange {
        min: 0.0,
        max: 50.0,
        current: 0.0,
    });
    port
}

#[test]
fn a_row_the_toolkit_does_not_place_is_scrolled_to_by_its_placed_sibling() {
    let mut waiter = clock(10_000);
    let mut port = unplaced_row(&waiter);
    let delivered = drive(&mut port, &mut waiter).expect("the bar brings the row into view");
    assert!(delivered);
    assert_eq!(port.writes, vec![50.0]);
}

#[test]
fn an_unplaced_row_that_never_arrives_is_delivered_unverified_after_bounded_writes() {
    let mut waiter = clock(10_000);
    let mut port = unplaced_row(&waiter);
    port.moves_on_write = false;
    let error = drive(&mut port, &mut waiter).expect_err("the row never reads on screen");
    assert_eq!(cause(&error), "target_not_realised");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(port.writes.len(), MAX_WRITES);
}

#[test]
fn an_unplaced_row_without_a_placed_sibling_or_viewport_stays_refused() {
    let mut waiter = clock(5_000);
    let mut lone = unplaced_row(&waiter);
    lone.geometry.neighbour = None;
    let mut open = unplaced_row(&waiter);
    open.geometry.container = None;
    for port in [&mut lone, &mut open] {
        let error = drive(port, &mut waiter).expect_err("refused");
        assert_eq!(cause(&error), "bounds_not_provable");
        assert!(port.writes.is_empty());
    }
}
