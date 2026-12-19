//! One scrcpy session on a device: deploy, the two sockets, and the threads
//! around them ("scrcpy deploy (v5.1)" and H4, H7 in task.md).
//!
//! Threads per session:
//! - video reader: reads the video socket into the demuxer and pushes
//!   packets onto the decode queue; it never waits on decode (H7), since the
//!   v5.1 server quits after a 10 s send timeout;
//! - decoder: VideoToolbox, publishing into the session's [`FrameSource`];
//! - control reader: clipboard messages and paste acknowledgements;
//! - server output: a tail of `adb shell`'s output for errors, and the
//!   "Ignore touch event" count (F8).

use super::control::{self, DeviceMessage, DeviceMessageParser};
use super::demux::{Codec, VideoDemuxer, VideoEvent};
use super::server;
use crate::android::adb::Adb;
use crate::android::avd::last_lines;
use crate::contract::{Callbacks, FrameSource, Subscription};
use crate::error::{EmulatorError, ErrorCode};
use crate::video::{PacketQueue, Push};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Video socket: 100 tries, 100 ms apart, 2 s each for the first byte.
const CONNECT_TRIES: u32 = 100;
const CONNECT_PAUSE: Duration = Duration::from_millis(100);
const FIRST_BYTE_WAIT: Duration = Duration::from_secs(2);
/// The device meta and the first decoded frame (B10).
pub const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a paste waits for `ACK_CLIPBOARD`.
pub const PASTE_ACK_TIMEOUT: Duration = Duration::from_secs(2);
/// Stop: close the sockets, wait this long for `adb shell`, then SIGTERM.
const STOP_WAIT: Duration = Duration::from_secs(1);
const SERVER_TAIL: usize = 64 << 10;
/// "Ignore touch event" lines before input counts as blocked (F8).
const IGNORED_TOUCH_LIMIT: u32 = 3;

fn failed(message: impl Into<String>) -> EmulatorError {
    EmulatorError::new(ErrorCode::HelperFailed, message)
}

#[derive(Default)]
struct VideoSize {
    size: Option<(u32, u32)>,
    /// Bumped on every session packet.
    sessions: u64,
}

#[derive(Default)]
struct Clipboard {
    next_sequence: u64,
    acked: u64,
}

/// What survives the session's threads.
struct Shared {
    closed: AtomicBool,
    failure: Mutex<Option<String>>,
    size: Mutex<VideoSize>,
    size_changed: Condvar,
    clipboard: Mutex<Clipboard>,
    clipboard_changed: Condvar,
    device_clipboard: Callbacks<dyn Fn(&str) + Send + Sync>,
    ignored_touches: AtomicU32,
    server_tail: Mutex<VecDeque<u8>>,
    frames: FrameSource,
    queue: PacketQueue,
    control: Mutex<Option<TcpStream>>,
}

impl Shared {
    fn fail(&self, why: String) {
        {
            let mut failure = self.failure.lock().unwrap_or_else(|e| e.into_inner());
            if failure.is_none() {
                *failure = Some(why);
            }
        }
        self.frames.set_disconnected(true);
        self.queue.close();
        self.size_changed.notify_all();
        self.clipboard_changed.notify_all();
    }

    fn server_tail(&self) -> String {
        let tail = self.server_tail.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&tail.iter().copied().collect::<Vec<_>>()).into_owned()
    }

    fn send(&self, bytes: &[u8]) -> Result<(), EmulatorError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(failed("The Android screen stream is closed."));
        }
        let mut control = self.control.lock().unwrap_or_else(|e| e.into_inner());
        let socket = control
            .as_mut()
            .ok_or_else(|| failed("The Android control socket is closed."))?;
        socket.write_all(bytes).map_err(|err| {
            failed(format!(
                "Sending input to the Android device failed: {err}."
            ))
        })
    }
}

/// A live scrcpy session.
pub struct ScrcpySession {
    pub serial: String,
    pub scid: u32,
    pub local_port: u16,
    pub socket_name: String,
    pub device_name: String,
    adb: Adb,
    shared: Arc<Shared>,
    video: TcpStream,
    server: Mutex<Option<Child>>,
    forward_removed: AtomicBool,
}

impl std::fmt::Debug for ScrcpySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrcpySession")
            .field("serial", &self.serial)
            .field("scid", &server::scid_hex(self.scid))
            .field("local_port", &self.local_port)
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

fn keep_tail(mut pipe: impl Read, shared: Arc<Shared>) {
    let mut chunk = [0u8; 4096];
    let mut line = Vec::new();
    loop {
        let n = match pipe.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        {
            let mut tail = shared.server_tail.lock().unwrap_or_else(|e| e.into_inner());
            tail.extend(&chunk[..n]);
            while tail.len() > SERVER_TAIL {
                tail.pop_front();
            }
        }
        for &byte in &chunk[..n] {
            if byte == b'\n' {
                if String::from_utf8_lossy(&line).contains("Ignore touch event") {
                    shared.ignored_touches.fetch_add(1, Ordering::AcqRel);
                }
                line.clear();
            } else if line.len() < 1024 {
                line.push(byte);
            }
        }
    }
}

/// Connects the video socket: adb accepts TCP before the server listens,
/// so a connection counts only once the dummy byte arrives.
fn connect_video(port: u16, server_alive: impl Fn() -> bool) -> Result<TcpStream, EmulatorError> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut last_error = String::new();
    for _ in 0..CONNECT_TRIES {
        if !server_alive() {
            return Err(failed(
                "scrcpy-server exited before its video socket opened",
            ));
        }
        match TcpStream::connect_timeout(&addr, FIRST_BYTE_WAIT) {
            Ok(mut socket) => {
                let _ = socket.set_read_timeout(Some(FIRST_BYTE_WAIT));
                let mut byte = [0u8; 1];
                match socket.read(&mut byte) {
                    Ok(1) if byte[0] == 0 => return Ok(socket),
                    Ok(1) => {
                        return Err(failed(format!(
                            "scrcpy-server sent {:#04x} where the dummy byte belongs",
                            byte[0]
                        )))
                    }
                    Ok(_) => last_error = "the connection closed".into(),
                    Err(err) => last_error = err.to_string(),
                }
            }
            Err(err) => last_error = err.to_string(),
        }
        std::thread::sleep(CONNECT_PAUSE);
    }
    Err(failed(format!(
        "The scrcpy video socket did not open ({last_error})"
    )))
}

impl ScrcpySession {
    /// Deploys the jar, starts the server and connects both sockets; waits
    /// for the device meta, the first session packet and the first decoded
    /// frame (10 s).
    pub fn start(
        adb: &Adb,
        serial: &str,
        jar_cache: &Path,
    ) -> Result<Arc<ScrcpySession>, EmulatorError> {
        let started = Instant::now();
        let step = |what: &str| {
            let elapsed = started.elapsed();
            crate::android::probe(|| {
                format!("{serial}: {what} after {:.2} s", elapsed.as_secs_f64())
            });
        };
        let jar = server::ensure_cached(jar_cache)?;
        let scid = server::new_scid();
        let device_jar = server::device_jar_path(scid);
        let socket_name = server::socket_name(scid);

        let push = adb.on(
            serial,
            &["push", &jar.to_string_lossy(), &device_jar],
            Duration::from_secs(60),
        )?;
        if !push.success() {
            return Err(push.failure("adb push scrcpy-server"));
        }
        step("pushed the jar");
        let forward = adb.on(
            serial,
            &["forward", "tcp:0", &format!("localabstract:{socket_name}")],
            Duration::from_secs(15),
        )?;
        let local_port: u16 = forward
            .stdout_text()
            .trim()
            .parse()
            .ok()
            .filter(|_| forward.success())
            .ok_or_else(|| forward.failure("adb forward"))?;

        let remove_forward = |adb: &Adb| {
            let _ = adb.on(
                serial,
                &["forward", "--remove", &format!("tcp:{local_port}")],
                Duration::from_secs(10),
            );
        };

        let mut cmd = Command::new(adb.path());
        cmd.args(["-s", serial, "shell", &server::server_command(scid)])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                remove_forward(adb);
                return Err(failed(format!("Could not start scrcpy-server: {err}.")));
            }
        };

        let shared = Arc::new(Shared {
            closed: AtomicBool::new(false),
            failure: Mutex::new(None),
            size: Mutex::new(VideoSize::default()),
            size_changed: Condvar::new(),
            clipboard: Mutex::new(Clipboard::default()),
            clipboard_changed: Condvar::new(),
            device_clipboard: Callbacks::default(),
            ignored_touches: AtomicU32::new(0),
            server_tail: Mutex::new(VecDeque::new()),
            frames: FrameSource::new(),
            queue: PacketQueue::new(),
            control: Mutex::new(None),
        });
        if let Some(pipe) = child.stdout.take() {
            let shared = shared.clone();
            std::thread::spawn(move || keep_tail(pipe, shared));
        }
        if let Some(pipe) = child.stderr.take() {
            let shared = shared.clone();
            std::thread::spawn(move || keep_tail(pipe, shared));
        }
        let child = Arc::new(Mutex::new(Some(child)));
        let alive = {
            let child = child.clone();
            move || {
                let mut guard = child.lock().unwrap_or_else(|e| e.into_inner());
                match guard.as_mut() {
                    Some(child) => matches!(child.try_wait(), Ok(None)),
                    None => false,
                }
            }
        };
        let fail_start = |why: String, shared: &Shared, child: &Mutex<Option<Child>>| {
            if let Some(mut child) = child.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            remove_forward(adb);
            // Give the output readers a moment to catch the server's last words.
            std::thread::sleep(Duration::from_millis(100));
            let tail = last_lines(&shared.server_tail(), 3);
            if tail.is_empty() {
                failed(format!("{why}."))
            } else {
                failed(format!("{why}: {tail}"))
            }
        };

        step("started the server");
        let video = match connect_video(local_port, &alive) {
            Ok(socket) => socket,
            Err(err) => return Err(fail_start(err.message, &shared, &child)),
        };
        let control_socket = match TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], local_port)),
            Duration::from_secs(2),
        ) {
            Ok(socket) => socket,
            Err(err) => {
                return Err(fail_start(
                    format!("The scrcpy control socket did not open ({err})"),
                    &shared,
                    &child,
                ))
            }
        };
        let _ = control_socket.set_nodelay(true);
        step("connected both sockets");
        // H4: the connections survive without the forward, and a crash leaks
        // no forward.
        remove_forward(adb);

        // The device meta follows once the control socket is accepted.
        let mut demuxer = VideoDemuxer::new(false);
        let mut events = Vec::new();
        let _ = video.set_read_timeout(Some(FIRST_FRAME_TIMEOUT));
        let meta = {
            let mut reader = &video;
            let mut buf = [0u8; 68];
            let deadline = Instant::now() + FIRST_FRAME_TIMEOUT;
            loop {
                if let Some(VideoEvent::Meta { device_name, codec }) = events
                    .iter()
                    .find(|e| matches!(e, VideoEvent::Meta { .. }))
                    .cloned()
                {
                    break Ok((device_name, codec));
                }
                if Instant::now() >= deadline {
                    break Err("scrcpy-server sent no device meta within 10 s".to_string());
                }
                match reader.read(&mut buf) {
                    Ok(0) => break Err("scrcpy-server closed the video socket".to_string()),
                    Ok(n) => {
                        if let Err(why) = demuxer.feed(&buf[..n], &mut events) {
                            break Err(format!("The video stream is out of step ({why})"));
                        }
                    }
                    Err(err) => break Err(format!("Reading the device meta failed ({err})")),
                }
            }
        };
        let (device_name, codec) = match meta {
            Ok(meta) => meta,
            Err(why) => return Err(fail_start(why, &shared, &child)),
        };
        match codec {
            Codec::H264 => {}
            Codec::ConfigError => {
                return Err(fail_start(
                    "The device's video encoder could not be configured".into(),
                    &shared,
                    &child,
                ))
            }
            Codec::Disabled => {
                return Err(fail_start(
                    "The device disabled the video stream".into(),
                    &shared,
                    &child,
                ))
            }
        }
        events.retain(|e| !matches!(e, VideoEvent::Meta { .. }));
        step("read the device meta");
        let _ = video.set_read_timeout(None);
        *shared.control.lock().unwrap_or_else(|e| e.into_inner()) = control_socket.try_clone().ok();

        let session = Arc::new(ScrcpySession {
            serial: serial.to_string(),
            scid,
            local_port,
            socket_name,
            device_name,
            adb: adb.clone(),
            shared: shared.clone(),
            video: video.try_clone().map_err(|err| failed(format!("{err}")))?,
            server: Mutex::new(child.lock().unwrap_or_else(|e| e.into_inner()).take()),
            forward_removed: AtomicBool::new(true),
        });

        Self::spawn_video_reader(&shared, video, demuxer, events)?;
        Self::spawn_control_reader(&shared, control_socket)?;
        Self::spawn_decoder(&shared)?;

        if let Err(err) = session.wait_first_frame(FIRST_FRAME_TIMEOUT) {
            step(&format!("failed: {}", err.message));
            session.close();
            return Err(err);
        }
        step("decoded the first frame");
        Ok(session)
    }

    fn spawn_video_reader(
        shared: &Arc<Shared>,
        mut video: TcpStream,
        mut demuxer: VideoDemuxer,
        pending: Vec<VideoEvent>,
    ) -> Result<(), EmulatorError> {
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("socode-scrcpy-video".into())
            .spawn(move || {
                let handle = |events: &mut Vec<VideoEvent>, shared: &Shared| {
                    for event in events.drain(..) {
                        match event {
                            VideoEvent::Session { width, height } => {
                                let mut size =
                                    shared.size.lock().unwrap_or_else(|e| e.into_inner());
                                size.size = Some((width, height));
                                size.sessions += 1;
                                shared.size_changed.notify_all();
                            }
                            VideoEvent::Packet(packet) => {
                                if shared.queue.push(packet) == Push::Overflow {
                                    let _ = shared.send(&control::reset_video());
                                }
                            }
                            VideoEvent::Meta { .. } => {}
                        }
                    }
                };
                let mut events = pending;
                handle(&mut events, &shared);
                let mut buf = vec![0u8; 256 << 10];
                loop {
                    match video.read(&mut buf) {
                        Ok(0) => {
                            if !shared.closed.load(Ordering::Acquire) {
                                shared.fail("scrcpy-server closed the video stream".into());
                            }
                            return;
                        }
                        Ok(n) => {
                            if let Err(why) = demuxer.feed(&buf[..n], &mut events) {
                                shared.fail(format!("The video stream is out of step ({why})"));
                                return;
                            }
                            handle(&mut events, &shared);
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(err) => {
                            if !shared.closed.load(Ordering::Acquire) {
                                shared.fail(format!("Reading the video stream failed ({err})"));
                            }
                            return;
                        }
                    }
                }
            })
            .map(|_| ())
            .map_err(|err| failed(format!("Thread spawn failed: {err}.")))
    }

    fn spawn_control_reader(
        shared: &Arc<Shared>,
        mut socket: TcpStream,
    ) -> Result<(), EmulatorError> {
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("socode-scrcpy-control".into())
            .spawn(move || {
                let mut parser = DeviceMessageParser::new();
                let mut buf = [0u8; 16 << 10];
                loop {
                    let n = match socket.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    let messages = match parser.feed(&buf[..n]) {
                        Ok(messages) => messages,
                        Err(why) => {
                            shared.fail(format!("The control stream is out of step ({why})"));
                            return;
                        }
                    };
                    for message in messages {
                        match message {
                            DeviceMessage::AckClipboard(sequence) => {
                                let mut clip =
                                    shared.clipboard.lock().unwrap_or_else(|e| e.into_inner());
                                clip.acked = clip.acked.max(sequence);
                                shared.clipboard_changed.notify_all();
                            }
                            DeviceMessage::Clipboard(text) => {
                                for callback in shared.device_clipboard.snapshot() {
                                    callback(&text);
                                }
                            }
                            DeviceMessage::UhidOutput { .. } => {}
                        }
                    }
                }
                // The server stops when control closes; so does the session.
                if !shared.closed.load(Ordering::Acquire) {
                    shared.fail("scrcpy-server closed the control socket".into());
                }
            })
            .map(|_| ())
            .map_err(|err| failed(format!("Thread spawn failed: {err}.")))
    }

    #[cfg(target_os = "macos")]
    fn spawn_decoder(shared: &Arc<Shared>) -> Result<(), EmulatorError> {
        use crate::video::{pipeline, DecodeLoop, VtDecoder};
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("socode-scrcpy-decode".into())
            .spawn(move || {
                let mut decode = DecodeLoop::new(VtDecoder::new());
                pipeline::run(
                    &shared.queue,
                    &mut decode,
                    |frame| shared.frames.publish(frame),
                    || {
                        let _ = shared.send(&control::reset_video());
                    },
                    |why| shared.fail(why),
                );
            })
            .map(|_| ())
            .map_err(|err| failed(format!("Thread spawn failed: {err}.")))
    }

    #[cfg(not(target_os = "macos"))]
    fn spawn_decoder(_shared: &Arc<Shared>) -> Result<(), EmulatorError> {
        Err(EmulatorError::new(
            ErrorCode::SetupMissing,
            "The Android screen needs macOS (VideoToolbox).",
        ))
    }

    fn wait_first_frame(&self, timeout: Duration) -> Result<(), EmulatorError> {
        let frames = &self.shared.frames;
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(why) = self.failure() {
                return Err(self.with_tail(why));
            }
            if frames.latest().is_some() {
                return Ok(());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(self.with_tail(
                    "No video frame was decoded within 10 s of starting the stream".into(),
                ));
            }
            frames.wait_newer(frames.generation(), left.min(Duration::from_millis(200)));
        }
    }

    fn with_tail(&self, why: String) -> EmulatorError {
        let tail = last_lines(&self.shared.server_tail(), 3);
        if tail.is_empty() {
            failed(format!("{why}."))
        } else {
            failed(format!("{why}: {tail}"))
        }
    }

    /// Why the session ended, once it did.
    pub fn failure(&self) -> Option<String> {
        self.shared
            .failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire) || self.failure().is_some()
    }

    pub fn frames(&self) -> FrameSource {
        self.shared.frames.clone()
    }

    /// The current video size (what touch positions must carry).
    pub fn video_size(&self) -> Option<(u32, u32)> {
        self.shared
            .size
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .size
    }

    /// How many session packets arrived (grows on rotation).
    pub fn video_sessions(&self) -> u64 {
        self.shared
            .size
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
    }

    /// Waits until a session packet newer than `after` arrives.
    pub fn wait_video_session(&self, after: u64, timeout: Duration) -> Option<(u32, u32)> {
        let deadline = Instant::now() + timeout;
        let mut size = self.shared.size.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if size.sessions > after {
                return size.size;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || self.shared.closed.load(Ordering::Acquire) {
                return None;
            }
            size = self
                .shared
                .size_changed
                .wait_timeout(size, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// The server repeatedly dropped touches sized for another video size.
    pub fn touches_ignored(&self) -> bool {
        self.shared.ignored_touches.load(Ordering::Acquire) >= IGNORED_TOUCH_LIMIT
    }

    /// Sends one control message.
    pub fn send(&self, bytes: &[u8]) -> Result<(), EmulatorError> {
        if let Some(why) = self.failure() {
            return Err(failed(format!("The Android screen stream ended: {why}.")));
        }
        self.shared.send(bytes)
    }

    /// `SET_CLIPBOARD` with paste, waiting up to 2 s for the device's
    /// acknowledgement; answers whether it came.
    pub fn paste(&self, text: &str) -> Result<bool, EmulatorError> {
        let sequence = {
            let mut clip = self
                .shared
                .clipboard
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            clip.next_sequence += 1;
            clip.next_sequence
        };
        self.send(&control::set_clipboard(sequence, true, text)?)?;
        let deadline = Instant::now() + PASTE_ACK_TIMEOUT;
        let mut clip = self
            .shared
            .clipboard
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        loop {
            if clip.acked >= sequence {
                return Ok(true);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || self.is_closed() {
                return Ok(false);
            }
            clip = self
                .shared
                .clipboard_changed
                .wait_timeout(clip, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Calls `callback` with the device's clipboard text whenever it sends
    /// it (after `GET_CLIPBOARD`, C14).
    pub fn on_device_clipboard(
        &self,
        callback: impl Fn(&str) + Send + Sync + 'static,
    ) -> Subscription {
        self.shared.device_clipboard.add(Arc::new(callback))
    }

    /// Closes the sockets, waits up to 1 s for `adb shell`, then SIGTERMs
    /// it. Idempotent; never touches forwards it does not own.
    pub fn close(&self) {
        if self.shared.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.video.shutdown(Shutdown::Both);
        if let Some(control) = self
            .shared
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = control.shutdown(Shutdown::Both);
        }
        self.shared.queue.close();
        self.shared.frames.set_disconnected(true);
        self.shared.size_changed.notify_all();
        self.shared.clipboard_changed.notify_all();
        if !self.forward_removed.swap(true, Ordering::AcqRel) {
            let _ = self.adb.on(
                &self.serial,
                &["forward", "--remove", &format!("tcp:{}", self.local_port)],
                Duration::from_secs(10),
            );
        }
        if let Some(mut child) = self.server.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let deadline = Instant::now() + STOP_WAIT;
            loop {
                match child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) if Instant::now() >= deadline => {
                        #[cfg(unix)]
                        // SAFETY: our own child, not yet reaped.
                        unsafe {
                            libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
                        }
                        #[cfg(not(unix))]
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        }
    }
}

impl Drop for ScrcpySession {
    fn drop(&mut self) {
        self.close();
    }
}
