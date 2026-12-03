use agent_desktop_core::{
    AdapterError, DeliveryObservation, DeliveryOutcome, DeliverySemantics, ErrorCode,
};

use super::role_activates_by_selection;

#[test]
fn a_spreadsheet_cell_is_a_selection_target_in_its_own_right() {
    for role in ["cell", "row", "treeitem", "option", "tab", "listitem"] {
        assert!(role_activates_by_selection(role));
    }
    for role in ["button", "textfield", "checkbox", "group", "table"] {
        assert!(!role_activates_by_selection(role));
    }
}

#[test]
fn a_selection_that_appears_after_the_write_is_verified_and_one_that_never_does_is_not() {
    let deadline = agent_desktop_core::Deadline::standard().unwrap();
    let mut reads = 0;
    assert!(super::settled(deadline, || {
        reads += 1;
        reads == 3
    }));
    assert!(!super::settled(deadline, || false));
}

#[test]
fn accepted_selection_with_failed_readback_never_authorizes_another_write() {
    let mut attempts = 0;
    let error = super::first_delivered([false, true], |verified| {
        attempts += 1;
        super::settle_selection(false, || Ok(true), || verified)
    })
    .unwrap_err();
    assert_eq!(attempts, 1);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(
        error.disposition.retry(),
        agent_desktop_core::RetryDisposition::Unsafe
    );
}

#[test]
fn uncertain_selection_failure_stops_while_not_delivered_keeps_trying() {
    let mut uncertain_attempts = 0;
    let uncertain = super::first_delivered([0, 1], |_| {
        uncertain_attempts += 1;
        Err(AdapterError::new(ErrorCode::ActionFailed, "uncertain")
            .with_disposition(DeliverySemantics::uncertain()))
    })
    .unwrap_err();
    assert_eq!(uncertain_attempts, 1);
    assert_eq!(uncertain.disposition, DeliverySemantics::uncertain());

    let mut safe_attempts = 0;
    let outcome = super::first_delivered([false, true], |succeeds| {
        safe_attempts += 1;
        if succeeds {
            Ok(DeliveryOutcome::Delivered(DeliveryObservation::Verified))
        } else {
            Err(AdapterError::new(ErrorCode::ActionFailed, "refused")
                .with_disposition(DeliverySemantics::not_delivered()))
        }
    })
    .unwrap();
    assert_eq!(
        outcome,
        DeliveryOutcome::Delivered(DeliveryObservation::Verified)
    );
    assert_eq!(safe_attempts, 2);
}

#[test]
fn a_selection_that_held_before_the_write_sends_nothing_and_is_satisfied() {
    let outcome = super::settle_selection(
        true,
        || panic!("an already selected target was written"),
        || panic!("an already selected target was read back"),
    )
    .unwrap();
    assert_eq!(outcome, DeliveryOutcome::Satisfied);
    let written = super::settle_selection(false, || Ok(true), || true).unwrap();
    assert_eq!(
        written,
        DeliveryOutcome::Delivered(DeliveryObservation::Verified)
    );
}

#[test]
fn unsupported_selection_skips_readback_and_verified_selection_succeeds() {
    assert!(!super::verify_selection(false, || panic!("not delivered")).unwrap());
    assert!(super::verify_selection(true, || true).unwrap());
}
