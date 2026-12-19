//! SOCode's mobile emulator: iOS Simulators and Android emulators or devices
//! shown live in an emulator tab and driven by the user and by agents through
//! the `socode_emulator` MCP server.
//!
//! The plan, decisions and protocols live in `task.md` at the repository
//! root. This crate depends on no other SOCode crate, so the
//! `socode-sim-helper` binary stays small and the hub is testable alone.
//!
//! - [`contract`]: the backend trait every platform implements, the device and
//!   session types, and the frame and input channels the tab uses.
//! - [`error`]: stable error codes (`emulator_*`) and [`EmulatorError`].
//! - [`hub_api`]: what the UI and the agent job runner call on the hub, plus
//!   the fake backend behind the `fake` feature.
//! - [`tools`]: the `socode_emulator` tool names, arguments and answers.

pub mod contract;
pub mod error;
pub mod hub_api;
pub mod tools;

/// The platform-neutral hub: sessions per worktree, leases, cleanup (P2).
pub mod hub {}
/// The iOS backend and the helper's private-API code (P1 and P3).
pub mod ios {}
/// The Android backend: adb, AVD boot and the scrcpy client (P4).
pub mod android {
    // Parses `uiautomator dump` (P4); named so the manifest's dependency counts as used.
    use roxmltree as _;
}
/// VideoToolbox H.264 decoding into NV12 pixel buffers (P4).
pub mod video {
    #[cfg(target_os = "macos")]
    use objc2_video_toolbox as _;
}
/// The Mach rendezvous that carries IOSurfaces and frame signals from the
/// helper to the app (P1).
pub mod mach {
    #[cfg(target_os = "macos")]
    use mach2 as _;
}

pub use error::{EmulatorError, ErrorCode};
