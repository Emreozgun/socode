//! VideoToolbox H.264 decoding into NV12 pixel buffers (P4).

#[cfg(target_os = "macos")]
use objc2_video_toolbox as _;
