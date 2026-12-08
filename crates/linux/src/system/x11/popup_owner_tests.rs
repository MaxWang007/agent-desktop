//! Safety property S4, stated before the fix: a popup is attributed to a
//! window only through an ownership edge to that window's client, or, where
//! the toolkit sets none, when it is the process's one popup.
//!
//! Pre-fix counterexample: the popup of window B had the size of a popup that
//! window A's accessible frame described, and `unique_popup` handed it to A.

use super::{PopupOwner, owned_popup, scaled_popup};
use crate::system::x11::protocol::PopupWindow;
use crate::tree::Extents;

const A: u32 = 1;
const B: u32 = 2;

fn popup(id: u32, wide: bool, transient_for: Option<u32>) -> PopupWindow {
    PopupWindow {
        id,
        bounds: Extents {
            x: 0,
            y: 0,
            width: if wide { 120 } else { 80 },
            height: 40,
        },
        transient_for,
    }
}

fn unique_popup(matching: &[PopupWindow]) -> Option<PopupWindow> {
    (matching.len() == 1).then(|| matching[0])
}

#[test]
fn every_owner_popup_set_edge_and_size_attributes_only_through_an_edge_to_the_owner() {
    let edges = [Some(A), Some(B), None];
    let mut checked = 0;
    for owner in [
        PopupOwner::Client(A),
        PopupOwner::Client(B),
        PopupOwner::Unknown,
    ] {
        for count in 0..=2usize {
            for first in edges {
                for second in edges {
                    for same_size in [true, false] {
                        let all: Vec<PopupWindow> = [(100, true, first), (101, same_size, second)]
                            .into_iter()
                            .take(count)
                            .map(|(id, wide, edge)| popup(id, wide, edge))
                            .collect();
                        let wanted = (120, 40);
                        let matching: Vec<PopupWindow> = all
                            .iter()
                            .copied()
                            .filter(|p| (p.bounds.width, p.bounds.height) == wanted)
                            .collect();
                        let got = owned_popup(&matching, all.len(), owner);
                        checked += 1;
                        let Some(found) = got else { continue };
                        assert_eq!(matching, vec![found]);
                        match (owner, found.transient_for) {
                            (PopupOwner::Client(client), Some(edge)) => {
                                assert_eq!(edge, client, "{owner:?} {all:?}");
                            }
                            (_, _) => assert_eq!(all.len(), 1, "{owner:?} {all:?}"),
                        }
                    }
                }
            }
        }
    }
    assert!(checked > 100);
}

#[test]
fn the_popup_of_window_b_is_not_attributed_to_window_a_by_size() {
    let b_popup = popup(100, true, Some(B));
    assert_eq!(unique_popup(&[b_popup]), Some(b_popup));
    assert_eq!(owned_popup(&[b_popup], 1, PopupOwner::Client(A)), None);
    assert_eq!(
        owned_popup(&[b_popup], 1, PopupOwner::Client(B)),
        Some(b_popup)
    );
}

#[test]
fn a_toolkit_without_an_edge_attributes_only_its_one_popup() {
    let only = popup(100, true, None);
    let other = popup(101, false, None);
    assert_eq!(owned_popup(&[only], 1, PopupOwner::Client(A)), Some(only));
    assert_eq!(owned_popup(&[only], 2, PopupOwner::Client(A)), None);
    assert_eq!(owned_popup(&[only, other], 2, PopupOwner::Unknown), None);
}

#[test]
fn a_popup_drawn_at_twice_the_logical_size_is_scaled_and_one_at_the_logical_size_is_not() {
    let logical = (120, 40);
    let doubled = PopupWindow {
        bounds: Extents {
            x: 0,
            y: 0,
            width: 240,
            height: 80,
        },
        ..popup(100, true, Some(A))
    };
    let same = popup(101, true, Some(A));
    assert!(scaled_popup(&[doubled], logical, PopupOwner::Client(A)));
    assert!(!scaled_popup(&[same], logical, PopupOwner::Client(A)));
    assert!(!scaled_popup(&[doubled], logical, PopupOwner::Client(B)));
    assert!(!scaled_popup(
        &[doubled, same],
        logical,
        PopupOwner::Client(A)
    ));
}
