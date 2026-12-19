//! Integration tests on a real iOS Simulator, run by hand (P3's "Done").
//!
//! They need `SOCODE_TEST_SIM_UDID` naming a simulator the tester booted
//! (or left shut down: the boot test boots it) and `socode-sim-helper`
//! built beside the test binary:
//!
//! ```text
//! cargo build --manifest-path crates/socode-gpui/Cargo.toml -p socode-emulator --bin socode-sim-helper
//! SOCODE_TEST_SIM_UDID=<udid> cargo nextest run --manifest-path crates/socode-gpui/Cargo.toml \
//!     -p socode-emulator --run-ignored only --test-threads 1 ios::device_tests
//! ```
//!
//! They drive Settings (`com.apple.Preferences`), so run them on a
//! simulator nobody else is using, and shut it down afterwards.

use super::backend::IosBackend;
use crate::contract::{
    AxNode, Button, DeviceId, EmulatorBackend, InputEvent, LogQuery, Orientation, PermissionOp,
    Phase, StopScope, TouchPoint,
};
use crate::error::ErrorCode;
use std::time::{Duration, Instant};

fn udid() -> DeviceId {
    DeviceId::new(std::env::var("SOCODE_TEST_SIM_UDID").expect("set SOCODE_TEST_SIM_UDID"))
}

fn attached() -> (IosBackend, DeviceId) {
    let backend = IosBackend::default();
    let device = udid();
    backend.ensure_booted(device.as_str()).unwrap();
    backend.start_session(&device).unwrap();
    (backend, device)
}

fn flatten<'a>(nodes: &'a [AxNode], out: &mut Vec<&'a AxNode>) {
    for node in nodes {
        out.push(node);
        flatten(&node.children, out);
    }
}

/// Polls the AX tree until a node labelled `label` shows up.
fn wait_for_label(
    backend: &IosBackend,
    device: &DeviceId,
    label: &str,
    limit: Duration,
) -> Option<AxNode> {
    let deadline = Instant::now() + limit;
    loop {
        if let Ok(nodes) = backend.accessibility(device, 500) {
            let mut all = Vec::new();
            flatten(&nodes, &mut all);
            if let Some(node) = all.into_iter().find(|n| n.label == label) {
                return Some(node.clone());
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Polls the AX tree until some node's value contains `text`.
fn wait_for_value(backend: &IosBackend, device: &DeviceId, text: &str, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if let Ok(nodes) = backend.accessibility(device, 500) {
            let mut all = Vec::new();
            flatten(&nodes, &mut all);
            if all.iter().any(|n| n.value.contains(text)) {
                return true;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn center(node: &AxNode) -> (f64, f64) {
    (
        node.frame.x + node.frame.width / 2.0,
        node.frame.y + node.frame.height / 2.0,
    )
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn boot_attach_and_frames() {
    let backend = IosBackend::default();
    let device = udid();
    let availability = backend.availability();
    assert!(availability.available, "{:?}", availability.problem);
    assert!(backend.owns(device.as_str()));
    let boot = backend.ensure_booted(device.as_str()).unwrap();
    eprintln!("booted_by_socode: {}", boot.booted_by_socode);
    let info = backend.start_session(&device).unwrap();
    assert!(backend.session_alive(&info));
    assert!(backend.running_device_ids().unwrap().contains(&device));
    let frames = backend.frame_source(&device).unwrap();
    frames.wait_newer(0, Duration::from_secs(5));
    let frame = frames.latest().expect("a first frame");
    assert_eq!(
        frame.buffer.pixel_format(),
        crate::contract::PIXEL_FORMAT_BGRA
    );
    // A second start reuses the live session.
    let again = backend.start_session(&device).unwrap();
    assert_eq!(again, info);
    backend.stop_session(&device, StopScope::default());
    assert!(!backend.session_alive(&info));
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn settings_through_ax_tap_gesture_type_and_buttons() {
    let (backend, device) = attached();
    assert_eq!(
        backend.input_blocked(&device),
        None,
        "Device Hub must not hold input"
    );
    backend
        .launch(&device, "com.apple.Preferences", None, &[])
        .unwrap();
    let general = wait_for_label(&backend, &device, "General", Duration::from_secs(20))
        .expect("Settings shows General");
    eprintln!("General at {:?}", general.frame);
    let front = backend.frontmost_app(&device).unwrap();
    assert_eq!(front.bundle_id.as_deref(), Some("com.apple.Preferences"));
    let (x, y) = center(&general);
    backend.tap(&device, x, y).unwrap();
    let about = wait_for_label(&backend, &device, "About", Duration::from_secs(10))
        .expect("General opens and shows About");
    eprintln!("About at {:?}", about.frame);
    // Back with an edge swipe from the left.
    let points: Vec<TouchPoint> = (0..=10)
        .map(|i| {
            let phase = match i {
                0 => Phase::Begin,
                10 => Phase::End,
                _ => Phase::Move,
            };
            TouchPoint {
                phase,
                x: 0.01 + 0.06 * f64::from(i),
                y: 0.5,
                edge: Some(TouchPoint::EDGE_LEFT),
            }
        })
        .collect();
    backend.gesture(&device, &points).unwrap();
    assert!(wait_for_label(&backend, &device, "General", Duration::from_secs(10)).is_some());
    // Typing into Settings' search field.
    let mut all = Vec::new();
    let nodes = backend.accessibility(&device, 500).unwrap();
    flatten(&nodes, &mut all);
    let search = all
        .iter()
        .find(|n| n.role.contains("SearchField") || n.role.contains("TextField"))
        .map(|n| center(n));
    if let Some((x, y)) = search {
        backend.tap(&device, x, y).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        backend.type_text(&device, "Wi").unwrap();
        assert!(
            wait_for_value(&backend, &device, "Wi", Duration::from_secs(5)),
            "the typed text shows up"
        );
        // Non-US text goes through the pasteboard (open question 9).
        backend.type_text(&device, "ş").unwrap();
        // Smart paste may put a space before it ("Wi ş").
        let pasted = wait_for_value(&backend, &device, "ş", Duration::from_secs(5));
        eprintln!("paste of non-US text reached the field: {pasted}");
        assert!(pasted);
        backend.button(&device, Button::Backspace).unwrap();
    } else {
        eprintln!("no search field found; skipped typing");
    }
    // The tab's input channel.
    let sink = backend.input_sink(&device).unwrap();
    sink.send(InputEvent::ReleaseAll).unwrap();
    backend.button(&device, Button::SwipeHome).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    backend.button(&device, Button::Home).unwrap();
    backend.button(&device, Button::VolumeUp).unwrap();
    backend.button(&device, Button::VolumeDown).unwrap();
    assert_eq!(
        backend.button(&device, Button::Back).unwrap_err().code,
        ErrorCode::Unsupported
    );
    backend.toggle_software_keyboard(&device).unwrap();
    backend.toggle_software_keyboard(&device).unwrap();
    backend.memory_warning(&device).unwrap();
    backend.stop_session(&device, StopScope::default());
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn rotate_and_back() {
    let (backend, device) = attached();
    // Settings stays portrait on iPhones; Safari turns.
    backend.open_url(&device, "https://example.com").unwrap();
    std::thread::sleep(Duration::from_secs(3));
    backend.rotate(&device, Orientation::LandscapeLeft).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let turned = backend.ui_orientation(&device);
    eprintln!("ui orientation after landscape_left: {turned:?}");
    // The swipe home follows the turned screen (home indicator on the
    // framebuffer's right edge).
    assert_eq!(
        backend.frontmost_app(&device).unwrap().bundle_id.as_deref(),
        Some("com.apple.mobilesafari")
    );
    backend.button(&device, Button::SwipeHome).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let front = backend.frontmost_app(&device).map(|f| f.bundle_id);
    eprintln!("frontmost after a landscape swipe home: {front:?}");
    assert_ne!(
        front.ok().flatten().as_deref(),
        Some("com.apple.mobilesafari")
    );
    backend.rotate(&device, Orientation::Portrait).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    eprintln!(
        "ui orientation after portrait: {:?}",
        backend.ui_orientation(&device)
    );
    assert_eq!(turned, Some(3));
    assert_eq!(backend.ui_orientation(&device), Some(1));
    backend.stop_session(&device, StopScope::default());
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn apps_urls_logs_privacy_exec_and_screenshots() {
    let (backend, device) = attached();
    backend
        .launch(&device, "com.apple.Preferences", None, &[])
        .unwrap();
    backend.open_url(&device, "https://example.com").unwrap();
    backend
        .permission(
            &device,
            PermissionOp::Grant,
            Some("com.apple.mobilesafari"),
            Some("location"),
        )
        .unwrap();
    backend
        .permission(
            &device,
            PermissionOp::Reset,
            Some("com.apple.mobilesafari"),
            Some("location"),
        )
        .unwrap();
    assert_eq!(
        backend
            .permission(
                &device,
                PermissionOp::Grant,
                Some("com.apple.mobilesafari"),
                Some("camera")
            )
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
    let started = Instant::now();
    let entries = backend
        .logs(
            &device,
            &LogQuery {
                lines: 50,
                app: Some("com.apple.Preferences".into()),
                min_level: None,
                since: Some(Duration::from_secs(60)),
            },
        )
        .unwrap();
    eprintln!("{} log entries in {:?}", entries.len(), started.elapsed());
    assert!(!entries.is_empty());
    assert!(entries.len() <= 50);
    let apps = backend.exec(&device, "listapps {device}").unwrap();
    assert!(apps.contains("com.apple.Preferences"));
    assert_eq!(
        backend.exec(&device, "shutdown {device}").unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    let shot = backend.screenshot(&device).unwrap();
    assert_eq!(shot.mime, "image/png");
    assert!(shot.width > 0 && shot.height > shot.width);
    // An .app outside any project: Settings' own bundle cannot be
    // installed, so only the validation runs here.
    assert_eq!(
        backend
            .install(&device, std::path::Path::new("/nonexistent/My.app"), false)
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );
    if let Ok(app) = std::env::var("SOCODE_TEST_SIM_APP") {
        backend
            .install(&device, std::path::Path::new(&app), true)
            .unwrap();
    }
    backend
        .push_notification(
            &device,
            "com.apple.Preferences",
            &serde_json::json!({"aps": {"alert": "SOCode test"}}),
        )
        .unwrap();
    backend.stop_session(&device, StopScope::default());
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn device_hub_detection_agrees_with_notifyutil() {
    let (backend, device) = attached();
    let from_helper = backend.device_hub_active(&device);
    let output = super::simctl::Simctl::default()
        .run(
            &[
                "spawn",
                device.as_str(),
                "notifyutil",
                "-g",
                super::simctl::DEVICE_HUB_KEY,
            ],
            Duration::from_secs(5),
        )
        .unwrap();
    assert_eq!(from_helper, super::simctl::device_hub_active(&output));
    assert_eq!(
        backend.repair_input(&device, false).unwrap_err().code,
        ErrorCode::InvalidArgument,
        "repair needs confirmation"
    );
    backend.stop_session(&device, StopScope::default());
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn a_killed_helper_restarts_once() {
    let (backend, device) = attached();
    let before = backend.session_debug(&device).unwrap()["helper_pid"]
        .as_u64()
        .unwrap();
    // SAFETY: our own helper process.
    unsafe { libc::kill(before as i32, libc::SIGKILL) };
    std::thread::sleep(Duration::from_millis(500));
    backend.tap(&device, 0.5, 0.02).unwrap();
    let after = backend.session_debug(&device).unwrap();
    assert_ne!(after["helper_pid"].as_u64().unwrap(), before);
    assert_eq!(after["restarts"], 1);
    let frames = backend.frame_source(&device).unwrap();
    let seen = frames.generation();
    frames.wait_newer(seen, Duration::from_secs(5));
    assert!(
        !frames.is_disconnected(),
        "the restarted helper feeds the same source"
    );
    let pid = after["helper_pid"].as_u64().unwrap();
    // SAFETY: as above.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    std::thread::sleep(Duration::from_millis(500));
    let error = backend.tap(&device, 0.5, 0.02).unwrap_err();
    assert_eq!(error.code, ErrorCode::HelperFailed);
    backend.stop_session(&device, StopScope::default());
}

/// Shuts the simulator down at the end.
#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID); shuts it down"]
fn device_gone_then_shutdown() {
    let (backend, device) = attached();
    let info = backend.start_session(&device).unwrap();
    let started = Instant::now();
    super::simctl::Simctl::default()
        .check(
            "simctl shutdown",
            &["shutdown", device.as_str()],
            Duration::from_secs(30),
        )
        .unwrap();
    while backend.session_alive(&info) && started.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!("session gone after {:?}", started.elapsed());
    assert!(!backend.session_alive(&info));
    assert!(backend.frame_source(&device).unwrap().is_disconnected());
    backend.stop_session(
        &device,
        StopScope {
            helper_pid: None,
            include_orphaned: true,
        },
    );
    backend.shutdown(&device).unwrap();
}

/// Prints the AX tree and saves a screenshot to `SOCODE_TEST_SIM_SHOT`
/// (when set), for looking at what the other tests see.
#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn print_ax_tree() {
    let (backend, device) = attached();
    if let Ok(url) = std::env::var("SOCODE_TEST_SIM_URL") {
        backend.open_url(&device, &url).unwrap();
        std::thread::sleep(Duration::from_secs(3));
    }
    let nodes = backend.accessibility(&device, 500).unwrap();
    println!("{}", serde_json::to_string_pretty(&nodes).unwrap());
    if let Ok(path) = std::env::var("SOCODE_TEST_SIM_SHOT") {
        std::fs::write(path, backend.screenshot(&device).unwrap().bytes).unwrap();
    }
    backend.stop_session(&device, StopScope::default());
}
