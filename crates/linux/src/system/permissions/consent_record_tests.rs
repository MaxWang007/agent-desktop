use super::*;
use crate::system::test_support::scratch_dir::ScratchDir;

fn scratch(name: &str) -> ScratchDir {
    ScratchDir::new(&format!("ad-consent-{name}"))
}

fn facts(
    remote: ServiceFact,
    keyboard: ServiceFact,
    pointer: ServiceFact,
    grant: ServiceFact,
) -> Facts {
    Facts {
        remote_desktop: remote,
        virtual_keyboard: keyboard,
        virtual_pointer: pointer,
        portal_grant: grant,
        ..Facts::UNREAD
    }
}

#[test]
fn a_pending_record_counts_only_for_a_live_process_inside_its_bound() {
    let dir = scratch("pending");
    let now = now_ms();
    assert!(!pending_alive(&dir, now));
    write_pending(&dir, std::process::id(), now + 60_000).unwrap();
    assert!(pending_alive(&dir, now));
    assert!(!pending_alive(&dir, now + 61_000));
    clear_pending(&dir);
    assert!(!pending_alive(&dir, now));
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    let dead = gone.id();
    gone.wait().unwrap();
    write_pending(&dir, dead, now + 60_000).unwrap();
    assert!(!pending_alive(&dir, now));
}

#[test]
fn the_state_follows_the_grant_the_pending_request_and_the_last_result() {
    use ServiceFact::{Absent, Present, Unread};
    let state = |facts: &Facts, pending, last| automation_state(facts, pending, last);
    assert_eq!(
        state(&facts(Present, Absent, Absent, Absent), false, None),
        PermissionState::NotRequired
    );
    assert_eq!(
        state(&facts(Unread, Unread, Absent, Present), false, None),
        PermissionState::Unknown
    );
    assert_eq!(
        state(&facts(Absent, Absent, Absent, Present), false, None),
        PermissionState::Granted
    );
    let none = facts(Absent, Absent, Absent, Absent);
    let PermissionState::Denied { suggestion } = state(&none, true, None) else {
        panic!("a pending request is not a grant");
    };
    assert!(suggestion.contains("answer the desktop's dialog"));
    let PermissionState::Denied { suggestion } =
        state(&none, false, Some(ConsentResult::NotPersisted))
    else {
        panic!("no grant is a denial");
    };
    assert!(suggestion.contains("permissions --request") && suggestion.contains("remember"));
}

#[test]
fn a_result_is_kept_until_the_next_request_clears_it() {
    let dir = scratch("result");
    assert_eq!(read_result(&dir), None);
    write_result(&dir, ConsentResult::Refused).unwrap();
    assert_eq!(read_result(&dir), Some(ConsentResult::Refused));
    clear_result(&dir);
    assert_eq!(read_result(&dir), None);
}
