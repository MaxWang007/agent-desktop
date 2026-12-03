use super::*;
use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};
use std::sync::Mutex;

struct Desktop {
    apps: Vec<AppInfo>,
    unscoped: Vec<WindowInfo>,
    scoped: Vec<WindowInfo>,
    stopped: bool,
    seen_filters: Mutex<Vec<(bool, Option<String>)>>,
    inventory_queries: Mutex<usize>,
}

impl Desktop {
    fn new(apps: Vec<AppInfo>, unscoped: Vec<WindowInfo>, scoped: Vec<WindowInfo>) -> Self {
        Self {
            apps,
            unscoped,
            scoped,
            stopped: false,
            seen_filters: Mutex::new(Vec::new()),
            inventory_queries: Mutex::new(0),
        }
    }

    fn filters(&self) -> Vec<(bool, Option<String>)> {
        self.seen_filters.lock().expect("filters lock").clone()
    }
}

impl ObservationOps for Desktop {
    fn query_app_inventory(
        &self,
        query: crate::AppInventoryQuery<'_>,
        _deadline: Deadline,
    ) -> Result<crate::AppInventory, AdapterError> {
        *self.inventory_queries.lock().expect("queries lock") += 1;
        Ok(query.answer(self.apps.clone()))
    }

    fn list_windows(
        &self,
        filter: &WindowFilter,
        _deadline: Deadline,
    ) -> Result<Vec<WindowInfo>, AdapterError> {
        self.seen_filters
            .lock()
            .expect("filters lock")
            .push((filter.focused_only, filter.app.clone()));
        if filter.focused_only {
            return Ok(self
                .unscoped
                .iter()
                .filter(|window| window.state.is_focused)
                .cloned()
                .collect());
        }
        Ok(if filter.app.is_some() {
            self.scoped.clone()
        } else {
            self.unscoped.clone()
        })
    }
}

impl ActionOps for Desktop {}
impl InputOps for Desktop {}

impl SystemOps for Desktop {
    fn process_state(
        &self,
        _process: crate::ProcessIdentity,
        _deadline: Deadline,
    ) -> Result<ProcessState, AdapterError> {
        Ok(if self.stopped {
            ProcessState::Unresponsive
        } else {
            ProcessState::Running
        })
    }
}

fn app_info(pid: u32) -> AppInfo {
    AppInfo {
        aliases: Vec::new(),
        name: "Example".into(),
        pid: crate::ProcessId::new(pid),
        bundle_id: None,
        process_instance: Some(format!("instance-{pid}")),
        presentation: None,
    }
}

fn window(id: &str, pid: u32) -> WindowInfo {
    WindowInfo {
        id: id.into(),
        title: format!("Window {id}"),
        app: "Example".into(),
        pid: crate::ProcessId::new(pid),
        process_instance: Some(format!("instance-{pid}")),
        bounds: None,
        state: crate::WindowState {
            visible: Some(true),
            accessible: true,
            ..Default::default()
        },
    }
}

fn phantom(id: &str, pid: u32) -> WindowInfo {
    let mut phantom = window(id, pid);
    phantom.state.visible = Some(false);
    phantom.state.accessible = false;
    phantom
}

fn resolve(
    desktop: &Desktop,
    window_id: Option<&str>,
    app: Option<&str>,
) -> Result<WindowInfo, AppError> {
    resolve_scoped_window(window_id, app, desktop, Deadline::standard().unwrap())
}

#[test]
fn an_app_with_only_phantom_windows_has_no_window_whatever_the_unscoped_list_holds() {
    let desktop = Desktop::new(
        vec![app_info(700)],
        vec![phantom("w-1", 700), phantom("w-2", 700)],
        Vec::new(),
    );

    let error = resolve(&desktop, None, Some("Example")).unwrap_err();

    assert_eq!(error.code(), "WINDOW_NOT_FOUND");
    assert_eq!(
        desktop.filters(),
        vec![(false, Some("Example".to_string()))]
    );
}

#[test]
fn a_window_id_owned_by_another_instance_is_not_found() {
    for (pid, instance) in [(702, "instance-702"), (700, "replaced-instance")] {
        let mut stray = window("w-1", pid);
        stray.process_instance = Some(instance.into());
        let desktop = Desktop::new(vec![app_info(700)], Vec::new(), vec![stray]);

        let error = resolve(&desktop, Some("w-1"), Some("Example")).unwrap_err();

        assert_eq!(error.code(), "WINDOW_NOT_FOUND");
    }
}

#[test]
fn a_window_id_outranks_an_ambiguous_app_name() {
    let desktop = Desktop::new(
        vec![app_info(700), app_info(701)],
        Vec::new(),
        vec![window("w-1", 700)],
    );

    assert!(resolve(&desktop, Some("w-1"), Some("Example")).is_ok());
    assert_eq!(
        resolve(&desktop, None, Some("Example")).unwrap_err().code(),
        "AMBIGUOUS_TARGET"
    );
}

#[test]
fn an_unknown_app_beside_a_window_id_is_app_not_found() {
    let desktop = Desktop::new(Vec::new(), vec![window("w-1", 700)], Vec::new());

    let error = resolve(&desktop, Some("w-1"), Some("Example")).unwrap_err();

    assert_eq!(error.code(), "APP_NOT_FOUND");
}

#[test]
fn a_missing_window_of_a_stopped_app_reports_the_app_as_unresponsive() {
    let mut desktop = Desktop::new(vec![app_info(700)], Vec::new(), Vec::new());
    desktop.stopped = true;

    let error = resolve(&desktop, Some("w-1"), Some("Example")).unwrap_err();

    assert_eq!(error.code(), "APP_UNRESPONSIVE");
}

#[test]
fn two_windows_with_one_id_are_ambiguous() {
    let desktop = Desktop::new(
        Vec::new(),
        vec![window("w-1", 700), window("w-1", 700)],
        Vec::new(),
    );

    let error = resolve(&desktop, Some("w-1"), None).unwrap_err();

    assert_eq!(error.code(), "AMBIGUOUS_TARGET");
}

struct ProbeBudget {
    budget: Mutex<Option<std::time::Duration>>,
}

impl ObservationOps for ProbeBudget {}
impl ActionOps for ProbeBudget {}
impl InputOps for ProbeBudget {}

impl SystemOps for ProbeBudget {
    fn process_state(
        &self,
        _process: crate::ProcessIdentity,
        deadline: Deadline,
    ) -> Result<ProcessState, AdapterError> {
        *self.budget.lock().unwrap() = Some(deadline.remaining());
        Ok(ProcessState::Running)
    }
}

#[test]
fn stopped_app_probe_never_outlives_the_command_deadline() {
    let adapter = ProbeBudget {
        budget: Mutex::new(None),
    };
    let owners = [app_info(42)];
    let deadline = Deadline::detached_after(200).unwrap();

    let _ = missing_window_error("w-1", Some(&owners), &adapter, deadline);

    let budget = adapter.budget.lock().unwrap().expect("probe ran");
    assert!(
        budget <= std::time::Duration::from_millis(200),
        "{budget:?}"
    );
}

#[test]
fn every_selector_combination_reads_the_same_windows_as_list_windows() {
    let real = window("w-9", 700);
    let hidden = phantom("w-1", 700);
    let focused = {
        let mut focused = real.clone();
        focused.state.is_focused = true;
        focused
    };
    for id in [None, Some("w-9"), Some("w-1"), Some("w-404")] {
        for app in [None, Some("Example")] {
            let desktop = Desktop::new(
                vec![app_info(700)],
                vec![focused.clone(), hidden.clone()],
                vec![real.clone()],
            );

            let result = resolve(&desktop, id, app);

            let scoped_ids = if app.is_some() {
                vec!["w-9"]
            } else {
                vec!["w-9", "w-1"]
            };
            let expected = match (id, app) {
                (Some(id), _) => scoped_ids.contains(&id).then_some(id),
                (None, _) => Some("w-9"),
            };
            match expected {
                Some(expected) => assert_eq!(result.unwrap().id, expected, "{id:?} {app:?}"),
                None => assert_eq!(
                    result.unwrap_err().code(),
                    "WINDOW_NOT_FOUND",
                    "{id:?} {app:?}"
                ),
            }
            let filters = desktop.filters();
            let reads_scoped_list = filters.iter().any(|(_, scope)| scope.is_some());
            assert_eq!(
                reads_scoped_list,
                app.is_some() || id.is_none(),
                "{id:?} {app:?}"
            );
        }
    }
}
