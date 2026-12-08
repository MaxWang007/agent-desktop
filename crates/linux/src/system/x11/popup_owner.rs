use super::protocol::PopupWindow;
use crate::tree::Extents;

/// The window a popup is read for: the managed client that owns it, when the
/// owner frame has exactly one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PopupOwner {
    Client(u32),
    Unknown,
}

/// The one popup window that `owner` owns among `matching`, of the `all` that
/// its process has mapped. A popup is attributed only through an ownership
/// edge to the owner's client: `WM_TRANSIENT_FOR` where the toolkit sets it.
/// Where it sets none, or the owner is not known, the popup is attributed only
/// when it is the process's one popup. Matching geometry alone never attributes.
pub(crate) fn owned_popup(
    matching: &[PopupWindow],
    all: usize,
    owner: PopupOwner,
) -> Option<PopupWindow> {
    let [only] = matching else {
        return None;
    };
    match (owner, only.transient_for) {
        (PopupOwner::Client(client), Some(edge)) => (edge == client).then_some(*only),
        (PopupOwner::Client(_), None) | (PopupOwner::Unknown, _) => (all == 1).then_some(*only),
    }
}

pub(super) fn owned_among(
    popups: &[PopupWindow],
    owner: PopupOwner,
    wanted: impl Fn(&PopupWindow) -> bool,
) -> Option<PopupWindow> {
    let matching: Vec<PopupWindow> = popups
        .iter()
        .copied()
        .filter(|popup| wanted(popup))
        .collect();
    owned_popup(&matching, popups.len(), owner)
}

pub(super) fn matching_popup(
    popups: &[PopupWindow],
    (screen, window): (Extents, Extents),
    owner: PopupOwner,
) -> Option<PopupWindow> {
    owned_among(popups, owner, |popup| {
        crate::tree::placement::calibrate::origins_agree(
            screen,
            window,
            (popup.bounds.x, popup.bounds.y),
        ) && crate::tree::placement::extents::aimable(screen)
            && crate::tree::placement::extents::aimable(window)
            && (screen.width, screen.height) == (window.width, window.height)
            && window.x >= 0
            && window.y >= 0
            && i64::from(window.x) + i64::from(window.width) <= i64::from(popup.bounds.width)
            && i64::from(window.y) + i64::from(window.height) <= i64::from(popup.bounds.height)
    })
}

/// Whether the popup `owner` owns is drawn at a device scale other than the
/// toolkit's logical one: no popup of `size` exists, but the one popup the
/// owner owns fits `size` at another quarter step. Its place on the display
/// cannot be told from the logical size, so a pointer is not aimed at it.
pub(crate) fn scaled_popup(popups: &[PopupWindow], size: (i32, i32), owner: PopupOwner) -> bool {
    let logical = crate::tree::Extents {
        x: 0,
        y: 0,
        width: size.0,
        height: size.1,
    };
    let mut owned = popups
        .iter()
        .filter(|popup| owned_popup(std::slice::from_ref(popup), popups.len(), owner).is_some());
    let (Some(only), None) = (owned.next(), owned.next()) else {
        return false;
    };
    crate::tree::placement::transform::fitted_scale(only.bounds, logical)
        .is_some_and(|scale| scale != crate::tree::placement::transform::Quarter::UNIT)
}

#[cfg(test)]
#[path = "popup_owner_tests.rs"]
mod tests;
