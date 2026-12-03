use super::reads_x11;
use crate::system::display::display_cause::Cause;
use crate::system::display::display_server::DisplayServer;
use crate::system::display::display_unavailable::Unavailable;

#[test]
fn an_unreachable_display_is_reported_as_the_display_when_listing_windows() {
    let error = reads_x11(
        DisplayServer::Unavailable(Unavailable {
            cause: Cause::Missing,
            detail: "DISPLAY=:999 names a server that is not running".to_owned(),
        }),
        || unreachable!("an unreachable display is not probed"),
    )
    .expect_err("an unreachable display is not read");
    assert_eq!(
        error.code,
        agent_desktop_core::ErrorCode::PlatformNotSupported
    );
}

#[test]
fn only_an_x11_display_that_is_not_an_xwayland_is_read_for_native_windows() {
    let x11 = || DisplayServer::X11(":1".into());
    assert!(!reads_x11(DisplayServer::Wayland, || unreachable!("not probed")).unwrap());
    assert!(reads_x11(x11(), || false).unwrap());
    assert!(!reads_x11(x11(), || true).unwrap());
}
