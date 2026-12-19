//! The Android backend (P4): the SDK's `adb` and `emulator`, the embedded
//! scrcpy-server v5.1 for the screen and input, and VideoToolbox for
//! decoding ("Android: adb, scrcpy, VideoToolbox" in task.md).
//!
//! - [`sdk`]: finding the SDK, adb and the emulator (A12, A13).
//! - [`adb`], [`command`]: running adb, parsing its listings.
//! - [`avd`]: AVD files, listing and headless boot (A1, A2, A4, A8).
//! - [`scrcpy`]: the server jar, the video framing, control messages and the
//!   session with its threads.
//! - [`input`]: taps, gestures, text, paste, buttons, scroll, the tab's sink.
//! - [`uiautomator`], [`logcat`], [`apps`]: reading the device.
//! - [`backend`]: [`AndroidBackend`], the [`EmulatorBackend`](crate::contract::EmulatorBackend).

pub mod adb;
pub mod apps;
pub mod avd;
pub mod backend;
pub mod command;
pub mod input;
pub mod logcat;
pub mod scrcpy;
pub mod sdk;
pub mod sha256;
pub mod uiautomator;

#[cfg(test)]
mod device_tests;

pub use backend::{AndroidBackend, AndroidConfig, Panel};
pub use sdk::{AndroidEnv, ANDROID_VARS};
