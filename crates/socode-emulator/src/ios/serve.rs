//! `socode-sim-helper`'s commands: `serve` (one device session) and
//! `probe` (A12 step 3).
//!
//! The session part follows serve-sim 0.1.47's helper (`dist/serve-sim.js`
//! and `Sources/SimNative/sim-module.swift`, Apache-2.0,
//! github.com/EvanBacon/serve-sim); modified for SOCode: frames go over
//! Mach instead of an HTTP stream and commands come as length-prefixed JSON
//! on stdin.

use super::capture::{Capture, CaptureError, CaptureEvent};
use super::frameworks::{self, Loaded};
use super::helper_ipc::{
    codes, exit, fourcc, read_frame, write_json, CaptureInfo, Command, DeviceInfo, Event, Hello,
    Request, Response, WireError, XcodeInfo, PROTOCOL_VERSION,
};
use super::hid::{self, Hid, TouchPhase};
use crate::mach::{HelperLink, SendError};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use serde_json::{json, Value};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const USAGE: &str = "\
usage: socode-sim-helper <command>

commands:
  serve --udid <UDID> --rendezvous <name> [--protocol 1]
          capture the simulator and accept commands on stdin
  probe   print the Xcode version and any missing private APIs as JSON

SOCode starts this helper; `probe` is the only command meant for people.";

/// The helper's `main`.
pub fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run(&args)
}

/// Runs a helper command line (without the program name).
pub fn run(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("probe") => {
            let report = frameworks::probe();
            println!(
                "{}",
                serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into())
            );
            if report.missing.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(exit::PRIVATE_API_UNAVAILABLE)
            }
        }
        Some("serve") => match ServeArgs::parse(&args[1..]) {
            Ok(serve_args) => serve(serve_args),
            Err(error) => {
                eprintln!("socode-sim-helper: {error}\n\n{USAGE}");
                ExitCode::from(exit::BAD_ARGUMENTS)
            }
        },
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(exit::BAD_ARGUMENTS)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ServeArgs {
    pub udid: String,
    pub rendezvous: String,
}

impl ServeArgs {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut udid = None;
        let mut rendezvous = None;
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let mut value = || {
                it.next()
                    .cloned()
                    .ok_or_else(|| format!("{arg} needs a value"))
            };
            match arg.as_str() {
                "--udid" => udid = Some(value()?),
                "--rendezvous" => rendezvous = Some(value()?),
                "--protocol" => {
                    let version = value()?;
                    if version != PROTOCOL_VERSION.to_string() {
                        return Err(format!(
                            "protocol {version} is not supported (this helper speaks {PROTOCOL_VERSION})"
                        ));
                    }
                }
                other => return Err(format!("unknown argument {other}")),
            }
        }
        Ok(ServeArgs {
            udid: udid.ok_or("--udid is required")?,
            rendezvous: rendezvous.ok_or("--rendezvous is required")?,
        })
    }
}

type Out = Arc<Mutex<std::io::Stdout>>;

fn send_out(out: &Out, value: &impl serde::Serialize) {
    let mut stdout = out.lock().unwrap_or_else(|e| e.into_inner());
    if write_json(&mut *stdout, value).is_err() {
        // The app closed our stdout: it is gone.
        std::process::exit(exit::OK as i32);
    }
}

struct Session {
    loaded: &'static Loaded,
    device: Retained<AnyObject>,
    udid: String,
    link: Arc<HelperLink>,
    out: Out,
    capture: Option<Capture>,
    hid: Option<Hid>,
}

// SAFETY: the session lives on the command thread only.
unsafe impl Send for Session {}

fn serve(args: ServeArgs) -> ExitCode {
    let loaded = match frameworks::load() {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("socode-sim-helper: {error}");
            return ExitCode::from(exit::PRIVATE_API_UNAVAILABLE);
        }
    };
    let missing = frameworks::check(loaded);
    if !missing.is_empty() {
        for error in &missing {
            eprintln!("socode-sim-helper: private API unavailable: {error}");
        }
        return ExitCode::from(exit::PRIVATE_API_UNAVAILABLE);
    }
    let device = match autoreleasepool(|_| frameworks::find_device(loaded, &args.udid)) {
        Ok(Some(device)) => device,
        Ok(None) => {
            eprintln!("socode-sim-helper: no simulator with UDID {}", args.udid);
            return ExitCode::from(exit::DEVICE_NOT_FOUND);
        }
        Err(error) => {
            eprintln!("socode-sim-helper: {error}");
            return ExitCode::from(exit::PRIVATE_API_UNAVAILABLE);
        }
    };
    let link = match HelperLink::look_up(&args.rendezvous) {
        Ok(link) => Arc::new(link),
        Err(error) => {
            eprintln!("socode-sim-helper: {error}");
            return ExitCode::from(exit::BAD_ARGUMENTS);
        }
    };
    let session = Session {
        loaded,
        device,
        udid: args.udid,
        link,
        out: Arc::new(Mutex::new(std::io::stdout())),
        capture: None,
        hid: None,
    };
    // Commands run on their own thread; the main thread keeps a run loop
    // for anything CoreSimulator schedules on the main queue.
    std::thread::Builder::new()
        .name("socode-sim-helper-commands".into())
        .spawn(move || command_loop(session))
        .expect("spawning the command thread");
    extern "C" {
        fn CFRunLoopRun();
    }
    // SAFETY: runs the main thread's run loop until the process exits.
    unsafe { CFRunLoopRun() };
    ExitCode::SUCCESS
}

fn command_loop(mut session: Session) {
    let mut stdin = std::io::stdin().lock();
    loop {
        let frame = match read_frame(&mut stdin) {
            Ok(Some(frame)) => frame,
            // stdin closed: the app is gone or asked us to stop.
            Ok(None) => finish(&mut session),
            Err(error) => {
                eprintln!("socode-sim-helper: reading a command failed: {error}");
                finish(&mut session);
            }
        };
        let request: Request = match serde_json::from_slice(&frame) {
            Ok(request) => request,
            Err(error) => {
                let id = serde_json::from_slice::<Value>(&frame)
                    .ok()
                    .and_then(|v| v.get("id").and_then(Value::as_u64))
                    .unwrap_or(0);
                send_out(
                    &session.out,
                    &Response::err(id, WireError::new(codes::BAD_REQUEST, error.to_string())),
                );
                continue;
            }
        };
        let id = request.id;
        let shutdown = matches!(request.command, Command::ShutdownHelper);
        let answer = autoreleasepool(|_| handle(&mut session, request.command));
        let response = match answer {
            Ok(result) => Response::ok(id, result),
            Err(error) => Response::err(id, error),
        };
        send_out(&session.out, &response);
        if shutdown {
            finish(&mut session);
        }
    }
}

fn finish(session: &mut Session) -> ! {
    session.capture = None;
    session.hid = None;
    std::process::exit(exit::OK as i32);
}

fn failed(message: impl Into<String>) -> WireError {
    WireError::new(codes::FAILED, message)
}

fn handle(session: &mut Session, command: Command) -> Result<Value, WireError> {
    match command {
        Command::Hello => {
            let (version, build) = frameworks::xcode_version(&session.loaded.developer_dir);
            let hello = Hello {
                protocol: PROTOCOL_VERSION,
                helper_version: env!("CARGO_PKG_VERSION").into(),
                xcode: XcodeInfo {
                    version,
                    build,
                    developer_dir: session.loaded.developer_dir.display().to_string(),
                },
                device: DeviceInfo {
                    udid: session.udid.clone(),
                    name: frameworks::device_string(&session.device, c"name"),
                    runtime: frameworks::runtime_name(&session.device),
                    state: frameworks::device_string(&session.device, c"stateString"),
                },
            };
            serde_json::to_value(hello).map_err(|e| failed(e.to_string()))
        }
        Command::StartCapture => start_capture(session),
        Command::StopCapture => {
            session.capture = None;
            Ok(json!({}))
        }
        Command::Touch { phase, x, y, edge } => {
            let phase = match phase {
                super::helper_ipc::TouchPhase::Begin => TouchPhase::Begin,
                super::helper_ipc::TouchPhase::Move => TouchPhase::Move,
                super::helper_ipc::TouchPhase::End => TouchPhase::End,
            };
            hid(session)?
                .touch(phase, x, y, edge.unwrap_or(0) as u32)
                .map_err(failed)?;
            Ok(json!({}))
        }
        Command::Tap { x, y, hold_ms } => {
            let hid = hid(session)?;
            hid.touch(TouchPhase::Begin, x, y, 0).map_err(failed)?;
            std::thread::sleep(Duration::from_millis(hold_ms.min(10_000)));
            hid.touch(TouchPhase::End, x, y, 0).map_err(failed)?;
            Ok(json!({}))
        }
        Command::Button { name } => button(session, &name),
        Command::Rotate { orientation } => {
            let code = hid::orientation_code(&orientation).ok_or_else(|| {
                WireError::new(
                    codes::BAD_REQUEST,
                    format!("unknown orientation {orientation}"),
                )
            })?;
            hid::rotate(&session.device, code).map_err(failed)?;
            Ok(json!({"applied": true}))
        }
        Command::Ping => Ok(json!({"pong": true})),
        Command::ShutdownHelper => Ok(json!({})),
    }
}

fn hid(session: &mut Session) -> Result<&Hid, WireError> {
    if session.hid.is_none() {
        let hid = Hid::new(session.loaded, &session.device).map_err(|e| WireError {
            code: codes::PRIVATE_API_UNAVAILABLE.into(),
            message: e.to_string(),
            missing: vec![e.name],
        })?;
        session.hid = Some(hid);
    }
    Ok(session.hid.as_ref().expect("set above"))
}

fn button(session: &mut Session, name: &str) -> Result<Value, WireError> {
    let press = |hid: &Hid, source: i32, hold: Duration| -> Result<(), WireError> {
        hid.button(source, true).map_err(failed)?;
        std::thread::sleep(hold);
        hid.button(source, false).map_err(failed)
    };
    match name {
        // The Indigo home press is dropped since Xcode 26.
        "home" => {
            let status = std::process::Command::new("/usr/bin/xcrun")
                .args(["simctl", "launch", &session.udid, "com.apple.springboard"])
                .stdout(std::process::Stdio::null())
                .status()
                .map_err(|e| failed(e.to_string()))?;
            if !status.success() {
                return Err(failed(format!(
                    "simctl launch SpringBoard failed: {status}"
                )));
            }
        }
        "app_switcher" => {
            let hid = hid(session)?;
            press(hid, hid::BUTTON_HOME, Duration::from_millis(40))?;
            std::thread::sleep(Duration::from_millis(150));
            press(hid, hid::BUTTON_HOME, Duration::from_millis(40))?;
        }
        "lock" => press(hid(session)?, hid::BUTTON_LOCK, Duration::from_millis(40))?,
        "side_button" => press(hid(session)?, hid::BUTTON_SIDE, Duration::from_millis(40))?,
        "siri" => press(hid(session)?, hid::BUTTON_SIRI, Duration::from_millis(300))?,
        other => {
            return Err(WireError::new(
                codes::UNSUPPORTED,
                format!("button {other} is not supported yet"),
            ))
        }
    }
    Ok(json!({}))
}

fn send_config(out: &Out, (width, height, orientation): (u32, u32, u32)) {
    send_out(
        out,
        &Event::Config {
            width,
            height,
            orientation,
        },
    );
}

fn start_capture(session: &mut Session) -> Result<Value, WireError> {
    if session.capture.is_none() {
        let link = session.link.clone();
        let out = session.out.clone();
        let mut logged = false;
        let mut config = (0u32, 0u32, 0u32);
        let sink = Box::new(move |event: &CaptureEvent<'_>| {
            let result = match event {
                CaptureEvent::Surface {
                    surface,
                    generation,
                } => {
                    if !logged {
                        logged = true;
                        eprintln!(
                            "socode-sim-helper: first frame: {} ({} bytes per row)",
                            fourcc(surface.pixel_format()),
                            surface.bytes_per_row()
                        );
                    }
                    let result = link.send_surface(surface, *generation).map(|_| ());
                    config.0 = surface.width() as u32;
                    config.1 = surface.height() as u32;
                    send_config(&out, config);
                    result
                }
                CaptureEvent::Frame { generation } => {
                    link.send_frame_ready(*generation).map(|_| ())
                }
                CaptureEvent::Properties { orientation, .. } => {
                    if let Some(orientation) = orientation {
                        config.2 = *orientation;
                        send_config(&out, config);
                    }
                    Ok(())
                }
            };
            match result {
                Ok(()) => {}
                Err(SendError::AppGone) => std::process::exit(exit::OK as i32),
                Err(error) => {
                    eprintln!("socode-sim-helper: sending a frame failed: {error}");
                    send_out(
                        &out,
                        &Event::CaptureError {
                            code: codes::FAILED.into(),
                            message: error.to_string(),
                        },
                    );
                }
            }
        });
        let capture =
            Capture::start(session.loaded, &session.device, sink).map_err(|e| match e {
                CaptureError::Api(api) => WireError {
                    code: codes::PRIVATE_API_UNAVAILABLE.into(),
                    message: api.to_string(),
                    missing: vec![api.name],
                },
                CaptureError::NotBooted(state) => WireError::new(
                    codes::DEVICE_NOT_BOOTED,
                    format!("Simulator {} is not booted (state: {state}).", session.udid),
                ),
                CaptureError::FramebufferMissing(why) => {
                    WireError::new(codes::FRAMEBUFFER_MISSING, why)
                }
            })?;
        session.capture = Some(capture);
    }
    // Open the HID client now: the guest can drop the first message sent
    // right after the client connects, which would lose a first tap.
    if let Err(error) = hid(session) {
        eprintln!("socode-sim-helper: touch input is unavailable: {error}");
    }
    let capture = session.capture.as_ref().expect("set above");
    let Some(info) = capture.wait_first(Duration::from_secs(5)) else {
        session.capture = None;
        return Err(WireError::new(
            codes::FRAMEBUFFER_MISSING,
            "No framebuffer arrived within 5 s.",
        ));
    };
    let info = capture.current().unwrap_or(info);
    serde_json::to_value(CaptureInfo {
        width: info.width,
        height: info.height,
        scale: None,
        orientation: capture.orientation(),
        pixel_format: fourcc(info.pixel_format),
        bytes_per_row: info.bytes_per_row,
    })
    .map_err(|e| failed(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_serve_arguments() {
        assert_eq!(
            ServeArgs::parse(&strings(&[
                "--udid",
                "U",
                "--rendezvous",
                "N",
                "--protocol",
                "1"
            ])),
            Ok(ServeArgs {
                udid: "U".into(),
                rendezvous: "N".into()
            })
        );
        assert!(ServeArgs::parse(&strings(&["--udid", "U"])).is_err());
        assert!(ServeArgs::parse(&strings(&["--udid"])).is_err());
        assert!(ServeArgs::parse(&strings(&[
            "--udid",
            "U",
            "--rendezvous",
            "N",
            "--protocol",
            "2"
        ]))
        .is_err());
        assert!(ServeArgs::parse(&strings(&["--bogus"])).is_err());
    }
}
