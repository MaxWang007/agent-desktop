use super::*;
use crate::system::x11::FrameExtents;
use crate::system::x11::client::ClientTitles;

fn client(id: u32, pid: u32, title: &str, y: i32, top: u32) -> X11Client {
    X11Client {
        shadow: (0, 0, 0, 0),
        id,
        hidden: false,
        pid: Some(pid),
        title: title.into(),
        extents: Some(FrameExtents {
            left: 0,
            right: 0,
            top,
            bottom: 0,
        }),
        bounds: Some(Extents {
            x: 100,
            y,
            width: 320,
            height: 200,
        }),
    }
}

fn frame(pid: u32, title: &str, extents: Option<Extents>, global: bool) -> FrameFacts {
    FrameFacts {
        size_identity: false,
        pid,
        title: title.to_owned(),
        extents,
        global_position: global,
    }
}

#[test]
fn extents_select_one_of_two_same_titled_windows_of_one_process() {
    let clients = [client(1, 10, "Doc", 157, 37), client(2, 10, "Doc", 400, 37)];
    let at = Some(Extents {
        x: 100,
        y: 120,
        width: 320,
        height: 237,
    });
    assert_eq!(
        match_client(&frame(10, "Doc", at, true), &clients),
        ClientMatch::One(1)
    );
}

#[test]
fn extents_without_the_client_side_shadow_select_the_shadowed_client() {
    let mut first = client(1, 10, "Doc", 157, 0);
    first.shadow = (26, 23, 26, 29);
    let second = client(2, 10, "Doc", 400, 0);
    let visible = Some(Extents {
        x: 126,
        y: 180,
        width: 268,
        height: 148,
    });
    assert_eq!(
        match_client(&frame(10, "Doc", visible, true), &[first, second]),
        ClientMatch::One(1)
    );
}

#[test]
fn the_same_tie_for_window_relative_extents_stays_ambiguous() {
    let clients = [client(1, 10, "Doc", 157, 37), client(2, 10, "Doc", 400, 37)];
    let relative = Some(Extents {
        x: 0,
        y: 0,
        width: 320,
        height: 237,
    });
    assert_eq!(
        match_client(&frame(10, "Doc", relative, false), &clients),
        ClientMatch::Several(vec![1, 2])
    );
}

#[test]
fn a_tie_with_global_extents_that_match_neither_stays_ambiguous() {
    let clients = [client(1, 10, "Doc", 157, 37), client(2, 10, "Doc", 400, 37)];
    let nowhere = Some(Extents {
        x: 5,
        y: 5,
        width: 5,
        height: 5,
    });
    assert!(matches!(
        match_client(&frame(10, "Doc", nowhere, true), &clients),
        ClientMatch::Several(_)
    ));
}

fn ready(active: Option<u32>, clients: Vec<X11Client>) -> X11State {
    X11State::Ready { active, clients }
}

#[test]
fn the_active_client_names_the_listed_window_it_belongs_to() {
    let clients = vec![client(1, 10, "A", 50, 0), client(2, 11, "B", 50, 0)];
    let frames = [frame(10, "A", None, false), frame(11, "B", None, false)];
    assert_eq!(
        evidence(&ready(Some(2), clients), &frames),
        X11Evidence::Frame(1)
    );
}

#[test]
fn an_active_client_that_could_be_two_windows_is_ambiguous() {
    let clients = vec![client(1, 10, "Doc", 157, 37), client(2, 10, "Doc", 400, 37)];
    let relative = Some(Extents {
        x: 0,
        y: 0,
        width: 320,
        height: 237,
    });
    let frames = [
        frame(10, "Doc", relative, false),
        frame(10, "Doc", relative, false),
    ];
    assert_eq!(
        evidence(&ready(Some(1), clients), &frames),
        X11Evidence::Ambiguous
    );
}

#[test]
fn an_active_client_of_no_listed_window_is_unmapped() {
    let clients = vec![client(1, 10, "A", 50, 0)];
    assert_eq!(
        evidence(&ready(Some(1), clients), &[]),
        X11Evidence::Unmapped
    );
}

#[test]
fn no_active_window_and_no_window_manager_are_distinct_answers() {
    assert_eq!(evidence(&ready(None, vec![]), &[]), X11Evidence::NoActive);
    assert_eq!(
        evidence(&X11State::NoWindowManager, &[]),
        X11Evidence::Unavailable
    );
    assert_eq!(
        evidence(&X11State::Unavailable, &[]),
        X11Evidence::Unavailable
    );
}

#[test]
fn an_unnamed_local_frame_needs_one_exact_same_process_size_match() {
    let size = Some(Extents {
        x: 0,
        y: 0,
        width: 320,
        height: 200,
    });
    let unnamed = |size| {
        let mut panel = frame(10, "", size, false);
        panel.size_identity = true;
        panel
    };
    let panel = unnamed(size);
    let mut main = client(1, 10, "Calculator", 157, 0);
    main.bounds.as_mut().unwrap().width = 360;
    let shortcuts = client(2, 10, "gnome-calculator", 400, 0);
    let foreign = client(3, 11, "gnome-calculator", 400, 0);
    let clients = [main, shortcuts.clone(), foreign];
    assert_eq!(match_client(&panel, &clients), ClientMatch::One(2));
    assert_eq!(
        match_client(&panel, &[shortcuts, client(4, 10, "Another", 500, 0)]),
        ClientMatch::Several(vec![2, 4])
    );
    assert_eq!(
        match_client(&unnamed(None), &clients),
        ClientMatch::NoClient
    );
    assert_eq!(
        match_client(&frame(10, "", size, false), &clients),
        ClientMatch::NoClient
    );
    assert_eq!(
        match_client(&frame(10, "", size, false), &[client(7, 10, "", 500, 0)]),
        ClientMatch::NoClient
    );
    assert_eq!(
        match_client(&frame(10, "Unrelated", size, false), &clients),
        ClientMatch::NoClient
    );
    assert_eq!(
        match_client(
            &unnamed(Some(Extents {
                width: 0,
                ..Extents {
                    x: 0,
                    y: 0,
                    width: 320,
                    height: 200
                }
            })),
            &clients
        ),
        ClientMatch::NoClient
    );
}

#[test]
fn a_frame_titled_like_the_legacy_wm_name_finds_its_client() {
    let mut legacy = client(1, 10, "", 157, 37);
    legacy.title = ClientTitles::new("Untitled \u{2014} Kate".to_owned(), "Untitled".to_owned());
    let frame = frame(10, "Untitled", None, false);

    assert_eq!(match_client(&frame, &[legacy]), ClientMatch::One(1));
}

#[test]
fn a_frame_titled_like_the_net_wm_name_still_finds_its_client() {
    let mut both = client(1, 10, "", 157, 37);
    both.title = ClientTitles::new("Untitled \u{2014} Kate".to_owned(), "Untitled".to_owned());
    let frame = frame(10, "Untitled \u{2014} Kate", None, false);

    assert_eq!(match_client(&frame, &[both]), ClientMatch::One(1));
}

#[test]
fn a_title_matching_neither_name_or_another_process_finds_no_client() {
    let mut both = client(1, 10, "", 157, 37);
    both.title = ClientTitles::new("Untitled \u{2014} Kate".to_owned(), "Untitled".to_owned());

    assert_eq!(
        match_client(&frame(10, "Other", None, false), &[both.clone()]),
        ClientMatch::NoClient
    );
    assert_eq!(
        match_client(&frame(11, "Untitled", None, false), &[both]),
        ClientMatch::NoClient
    );
}

mod process_fallback {
    use super::*;

    const SELF_PID: u32 = 10;

    fn at() -> Option<Extents> {
        Some(Extents {
            x: 100,
            y: 120,
            width: 320,
            height: 237,
        })
    }

    fn other_place() -> Option<Extents> {
        Some(Extents {
            x: 5,
            y: 5,
            width: 5,
            height: 5,
        })
    }

    #[derive(Clone, Copy)]
    enum Title {
        Equal,
        Different,
        Empty,
    }

    fn expected(
        same_pid: &[bool],
        title: Title,
        placed: &[bool],
        window_place: bool,
    ) -> ClientMatch {
        let exact: Vec<u32> = same_pid
            .iter()
            .enumerate()
            .filter(|(_, same)| **same)
            .map(|(index, _)| index as u32 + 1)
            .collect();
        if matches!(title, Title::Equal) && exact.len() < 2 {
            return exact
                .first()
                .map_or(ClientMatch::NoClient, |only| ClientMatch::One(*only));
        }
        let at_place: Vec<u32> = exact
            .iter()
            .copied()
            .filter(|id| window_place && placed[*id as usize - 1])
            .collect();
        if let [only] = at_place.as_slice() {
            return ClientMatch::One(*only);
        }
        if matches!(title, Title::Different) {
            return ClientMatch::NoClient;
        }
        if matches!(title, Title::Equal) {
            return ClientMatch::Several(exact);
        }
        match exact.as_slice() {
            [] => ClientMatch::NoClient,
            [only] => ClientMatch::One(*only),
            _ => ClientMatch::Several(exact),
        }
    }

    #[test]
    fn a_window_whose_title_no_client_carries_is_found_by_process_and_place_or_refused() {
        let mut cases = 0;
        for count in 0..=3usize {
            for pid_bits in 0..(1u32 << count) {
                for place_bits in 0..(1u32 << count) {
                    for title in [Title::Equal, Title::Different, Title::Empty] {
                        for window_place in [true, false] {
                            let same_pid: Vec<bool> =
                                (0..count).map(|i| pid_bits & (1 << i) != 0).collect();
                            let placed: Vec<bool> =
                                (0..count).map(|i| place_bits & (1 << i) != 0).collect();
                            let clients: Vec<X11Client> = (0..count)
                                .map(|i| {
                                    let pid = if same_pid[i] { SELF_PID } else { 99 };
                                    let name = match title {
                                        Title::Equal => "Win",
                                        _ => "Other",
                                    };
                                    let y = if placed[i] { 157 } else { 400 + i as i32 };
                                    client(i as u32 + 1, pid, name, y, 37)
                                })
                                .collect();
                            let wanted = match title {
                                Title::Empty => "",
                                _ => "Win",
                            };
                            let extents = if window_place { at() } else { other_place() };
                            let found =
                                match_client(&frame(SELF_PID, wanted, extents, true), &clients);
                            let model = expected(&same_pid, title, &placed, window_place);
                            assert_eq!(
                                found, model,
                                "count {count} pid {pid_bits} place {place_bits} at {window_place}"
                            );
                            cases += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(cases, 2 * 3 * (1 + 4 + 16 + 64));
    }

    #[test]
    fn a_help_window_with_no_accessible_title_finds_its_only_client() {
        let clients = [client(1, SELF_PID, "Help", 157, 37)];
        assert_eq!(
            match_client(&frame(SELF_PID, "", None, true), &clients),
            ClientMatch::One(1)
        );
    }

    #[test]
    fn two_same_process_clients_with_no_place_match_are_ambiguous() {
        let clients = [
            client(1, SELF_PID, "Help", 157, 37),
            client(2, SELF_PID, "Index", 400, 37),
        ];
        assert_eq!(
            match_client(&frame(SELF_PID, "", other_place(), true), &clients),
            ClientMatch::Several(vec![1, 2])
        );
    }
}
