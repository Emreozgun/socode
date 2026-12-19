//! The Mach rendezvous that carries IOSurfaces and frame signals from the
//! helper to the app (P1).

#[cfg(target_os = "macos")]
use mach2 as _;
