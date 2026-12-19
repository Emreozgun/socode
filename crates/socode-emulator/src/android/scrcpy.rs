//! The scrcpy client: the server jar and its start line, the video socket's
//! framing, the control messages, and a live session.

pub mod control;
pub mod demux;
pub mod server;
pub mod session;

pub use session::ScrcpySession;
