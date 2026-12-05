use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use agent_desktop_core::{Deadline, ErrorCode};

use crate::system::test_support::scratch_dir::ScratchDir;

use super::*;

const DISPLAY: u32 = 1;
const REGISTRY: u32 = 2;
const SYNC_OPCODE: u32 = 0;
const REGISTRY_BIND: u32 = 0;
const MANAGER_GET_XDG_OUTPUT: u32 = 1;

struct Request {
    object: u32,
    opcode: u32,
    body: Vec<u8>,
}

struct Binding {
    name: u32,
    id: u32,
}

fn deadline(millis: u64) -> Deadline {
    Deadline::after(millis).expect("a deadline builds")
}

#[test]
fn a_missing_wayland_socket_is_no_answer() {
    let scratch = ScratchDir::new("wayland-missing");
    let path = scratch.join("wayland-0");
    let connected =
        connect_bounded(&path, deadline(500)).expect("a missing socket is not an error");
    assert!(connected.is_none());
}

#[test]
fn a_path_that_names_no_socket_is_no_answer() {
    let scratch = ScratchDir::new("wayland-regular");
    let path = scratch.join("wayland-0");
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("a regular file");
    let connected =
        connect_bounded(&path, deadline(500)).expect("a refused connect is not an error");
    assert!(connected.is_none());
}

#[test]
fn a_listening_compositor_connects_within_the_deadline() {
    let scratch = ScratchDir::new("wayland-listening");
    let path = scratch.join("wayland-0");
    let listener = std::os::unix::net::UnixListener::bind(&path).expect("a listening socket");
    let mut client = connect_bounded(&path, deadline(500))
        .expect("a bound socket connects")
        .expect("a bound socket answers");
    let (mut server, _) = listener.accept().expect("the client connects");
    client.write_all(b"ping").expect("a writable stream");
    let mut got = [0u8; 4];
    server.read_exact(&mut got).expect("a readable stream");
    assert_eq!(&got, b"ping");
    drop(client);
    drop(listener);
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn read_request(stream: &mut UnixStream) -> Request {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header).expect("a request header");
    let size_and_opcode = word(&header, 4);
    let size = (size_and_opcode >> 16) as usize;
    let mut body = vec![0u8; size - 8];
    stream.read_exact(&mut body).expect("a request body");
    Request {
        object: word(&header, 0),
        opcode: size_and_opcode & 0xffff,
        body,
    }
}

fn is_sync(request: &Request) -> bool {
    request.object == DISPLAY && request.opcode == SYNC_OPCODE
}

fn read_until_sync(stream: &mut UnixStream) -> Vec<Request> {
    let mut requests = Vec::new();
    loop {
        let request = read_request(stream);
        let done = is_sync(&request);
        requests.push(request);
        if done {
            return requests;
        }
    }
}

fn sync_callback(requests: &[Request]) -> u32 {
    let sync = requests.last().expect("a sync request");
    word(&sync.body, 0)
}

fn string_arg(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let length = u32::try_from(text.len() + 1).expect("a short string");
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(text.as_bytes());
    bytes.push(0);
    while bytes.len() % 4 != 0 {
        bytes.push(0);
    }
    bytes
}

fn words(values: &[i64]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| (*value as i32).to_le_bytes())
        .collect()
}

fn event(object: u32, opcode: u32, args: &[u8]) -> Vec<u8> {
    let size = u32::try_from(8 + args.len()).expect("a short event");
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&object.to_le_bytes());
    bytes.extend_from_slice(&((size << 16) | opcode).to_le_bytes());
    bytes.extend_from_slice(args);
    bytes
}

fn global(name: u32, interface: &str, version: u32) -> Vec<u8> {
    let mut args = name.to_le_bytes().to_vec();
    args.extend(string_arg(interface));
    args.extend(version.to_le_bytes());
    event(REGISTRY, 0, &args)
}

fn callback_done(callback: u32) -> Vec<u8> {
    event(callback, 0, &words(&[0]))
}

fn bindings(requests: &[Request]) -> Vec<Binding> {
    requests
        .iter()
        .filter(|request| request.object == REGISTRY && request.opcode == REGISTRY_BIND)
        .map(|request| {
            let interface_length = word(&request.body, 4) as usize;
            let padded = interface_length.div_ceil(4) * 4;
            Binding {
                name: word(&request.body, 0),
                id: word(&request.body, 8 + padded + 4),
            }
        })
        .collect()
}

fn xdg_output_id(requests: &[Request], manager: u32) -> u32 {
    let request = requests
        .iter()
        .find(|request| request.object == manager && request.opcode == MANAGER_GET_XDG_OUTPUT)
        .expect("a get_xdg_output request");
    word(&request.body, 0)
}

fn spawn_compositor(
    mut stream: UnixStream,
    script: impl FnOnce(&mut UnixStream) + Send + 'static,
) -> JoinHandle<UnixStream> {
    thread::spawn(move || {
        script(&mut stream);
        stream
    })
}

fn send(stream: &mut UnixStream, bytes: &[u8]) {
    stream.write_all(bytes).expect("the client is listening");
}

fn first_round(stream: &mut UnixStream, globals: &[(u32, &str, u32)]) {
    let requests = read_until_sync(stream);
    let mut reply = Vec::new();
    for (name, interface, version) in globals {
        reply.extend(global(*name, interface, *version));
    }
    reply.extend(callback_done(sync_callback(&requests)));
    send(stream, &reply);
}

fn output_events(output: u32) -> Vec<u8> {
    let mut geometry = words(&[0, 0, 600, 340, 0]);
    geometry.extend(string_arg("Acme"));
    geometry.extend(string_arg("Panel"));
    geometry.extend(words(&[0]));
    let mut events = event(output, 0, &geometry);
    events.extend(event(output, 1, &words(&[0x1, 3840, 2160, 60000])));
    events.extend(event(output, 3, &words(&[2])));
    events.extend(event(output, 4, &string_arg("DP-9")));
    events.extend(event(output, 2, &[]));
    events
}

fn logical_events(xdg_output: u32) -> Vec<u8> {
    let mut events = event(xdg_output, 0, &words(&[100, 50]));
    events.extend(event(xdg_output, 1, &words(&[1920, 1080])));
    events.extend(event(xdg_output, 3, &string_arg("DP-9")));
    events
}

#[test]
fn a_silent_compositor_times_out_at_the_deadline() {
    let (client, _compositor) = UnixStream::pair().expect("a socket pair");
    let started = Instant::now();
    let error = read_from(client, deadline(200)).expect_err("a silent compositor times out");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert!(started.elapsed() >= Duration::from_millis(150));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_compositor_that_stalls_in_the_second_round_times_out() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let handle = spawn_compositor(compositor, |stream| {
        first_round(
            stream,
            &[(1, "wl_output", 4), (2, "zxdg_output_manager_v1", 3)],
        );
        read_until_sync(stream);
    });
    let started = Instant::now();
    let error = read_from(client, deadline(300)).expect_err("a stalled second round times out");
    let _compositor = handle.join().expect("the compositor thread ends");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_compositor_that_hangs_up_means_no_monitors() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    drop(compositor);
    let monitors = read_from(client, deadline(2_000)).expect("a broken connection is not an error");
    assert_eq!(monitors, None);
}

#[test]
fn a_compositor_without_xdg_output_means_no_monitors() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let handle = spawn_compositor(compositor, |stream| {
        first_round(stream, &[(1, "wl_output", 4)]);
    });
    let monitors = read_from(client, deadline(2_000)).expect("a missing manager is not an error");
    assert_eq!(monitors, None);
    handle.join().expect("the compositor thread ends");
}

#[test]
fn a_compositor_without_any_output_means_no_monitors() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let handle = spawn_compositor(compositor, |stream| {
        first_round(stream, &[(2, "zxdg_output_manager_v1", 3)]);
    });
    let monitors = read_from(client, deadline(2_000)).expect("no output is not an error");
    assert_eq!(monitors, None);
    handle.join().expect("the compositor thread ends");
}

#[test]
fn a_full_exchange_yields_the_logical_monitor() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let handle = spawn_compositor(compositor, |stream| {
        first_round(
            stream,
            &[(1, "wl_output", 4), (2, "zxdg_output_manager_v1", 3)],
        );
        let requests = read_until_sync(stream);
        let binds = bindings(&requests);
        let output = binds
            .iter()
            .find(|bind| bind.name == 1)
            .expect("output bind");
        let manager = binds
            .iter()
            .find(|bind| bind.name == 2)
            .expect("manager bind");
        let mut reply = output_events(output.id);
        reply.extend(logical_events(xdg_output_id(&requests, manager.id)));
        reply.extend(callback_done(sync_callback(&requests)));
        send(stream, &reply);
    });
    let monitors = read_from(client, deadline(5_000))
        .expect("the exchange completes")
        .expect("one monitor is reported");
    handle.join().expect("the compositor thread ends");
    let [monitor] = monitors.as_slice() else {
        panic!("one output was advertised: {monitors:?}")
    };
    assert_eq!((monitor.x, monitor.y), (100, 50));
    assert_eq!((monitor.width, monitor.height), (1920, 1080));
    assert!((monitor.scale - 2.0).abs() < 1e-9);
    assert!(monitor.primary);
    assert_eq!(monitor.connectors, vec!["DP-9".to_string()]);
}

fn output(position: Option<(i32, i32)>, size: Option<(i32, i32)>) -> Output {
    Output {
        global: 7,
        position,
        size,
        integer_scale: 1,
        ..Output::default()
    }
}

fn only(outputs: &[Output]) -> LogicalMonitor {
    assemble(outputs).remove(0)
}

#[test]
fn scale_comes_from_the_mode_over_the_logical_width() {
    let mut fractional = output(Some((0, 0)), Some((1280, 800)));
    fractional.mode = Some((1920, 1200));
    assert!((only(&[fractional.clone()]).scale - 1.5).abs() < 1e-9);
    fractional.rotated = true;
    fractional.size = Some((800, 1280));
    assert!((only(&[fractional]).scale - 1.5).abs() < 1e-9);
}

#[test]
fn scale_falls_back_to_the_integer_scale_then_one() {
    let mut bare = output(Some((0, 0)), Some((100, 100)));
    bare.integer_scale = 2;
    assert!((only(&[bare.clone()]).scale - 2.0).abs() < 1e-9);
    bare.integer_scale = 0;
    assert!((only(&[bare]).scale - 1.0).abs() < 1e-9);
}

#[test]
fn name_prefers_xdg_then_wl_output_then_the_global() {
    let mut named = output(Some((0, 0)), Some((100, 100)));
    named.names = [Some("xdg".into()), Some("wl".into())];
    assert_eq!(only(&[named.clone()]).connectors, ["xdg"]);
    named.names[0] = None;
    assert_eq!(only(&[named.clone()]).connectors, ["wl"]);
    named.names[1] = Some(String::new());
    assert_eq!(only(&[named]).connectors, ["wl-output-7"]);
}

#[test]
fn outputs_without_a_logical_size_are_dropped() {
    let outputs = [
        output(Some((0, 0)), None),
        output(None, Some((100, 100))),
        output(Some((0, 0)), Some((0, 100))),
    ];
    assert!(assemble(&outputs).is_empty());
}

#[test]
fn primary_is_the_origin_else_left_most_then_top_most() {
    let at = |x, y| output(Some((x, y)), Some((100, 100)));
    let flags =
        |outputs: &[Output]| -> Vec<bool> { assemble(outputs).iter().map(|m| m.primary).collect() };
    assert_eq!(flags(&[at(100, 0), at(0, 0)]), [false, true]);
    assert_eq!(flags(&[at(-100, 0), at(0, 0)]), [false, true]);
    assert_eq!(
        flags(&[at(300, 0), at(100, 50), at(100, 20)]),
        [false, false, true]
    );
}
