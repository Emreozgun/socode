//! Touch (and, for P1's questions, a few buttons and rotation) into the
//! simulator, in the helper (C1).
//!
//! Ported from serve-sim 0.1.47 `Sources/SimNative/HIDInjector.swift`
//! (Apache-2.0, github.com/EvanBacon/serve-sim), whose button and
//! orientation constants come from idb (MIT,
//! github.com/facebook/idb); modified for SOCode: the `NSEventType`
//! argument is a `NSUInteger`, the `initWithDevice:error:` and
//! `sendWithMessage:...` signatures are checked before use, a null message
//! is skipped, and the looked-up `PurpleWorkspacePort` right is released.

use super::frameworks::Loaded;
use super::objc::{self, send, ApiError};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use std::ffi::c_void;

/// The digitizer of the main display.
pub const TARGET_DIGITIZER: u32 = 0x32;
/// Hardware buttons.
pub const TARGET_BUTTONS: i32 = 0x33;

pub const BUTTON_HOME: i32 = 0x0;
pub const BUTTON_LOCK: i32 = 0x1;
pub const BUTTON_SIDE: i32 = 0xbb8;
pub const BUTTON_SIRI: i32 = 0x0040_0002;

const DOWN: i32 = 1;
const UP: i32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGPoint {
    x: f64,
    y: f64,
}

type IndigoMouse =
    unsafe extern "C" fn(*const CGPoint, *const CGPoint, u32, u64, f64, f64, u32) -> *mut c_void;
type IndigoButton = unsafe extern "C" fn(i32, i32, i32) -> *mut c_void;

/// A touch phase as Indigo knows it: begin and move are "down" (1), end is
/// "up" (2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchPhase {
    Begin,
    Move,
    End,
}

impl TouchPhase {
    fn event_type(self) -> u64 {
        match self {
            TouchPhase::Begin | TouchPhase::Move => 1,
            TouchPhase::End => 2,
        }
    }
}

/// `SimDeviceLegacyHIDClient` for one device.
pub struct Hid {
    client: Retained<AnyObject>,
    mouse: IndigoMouse,
    button: Option<IndigoButton>,
}

// SAFETY: the client is used from one thread at a time (the helper's
// command thread); SimulatorKit's HID client is thread-safe for sends.
unsafe impl Send for Hid {}

impl Hid {
    pub fn new(loaded: &Loaded, device: &AnyObject) -> Result<Self, ApiError> {
        let mouse = loaded.symbol(c"IndigoHIDMessageForMouseNSEvent")?;
        let button = loaded.symbol(c"IndigoHIDMessageForButton").ok();
        let class = objc::class(c"_TtC12SimulatorKit24SimDeviceLegacyHIDClient")?;
        let allocated: *mut AnyObject = send!(class, c"alloc", "@@:", fn() -> *mut AnyObject, ())?;
        let mut error: *mut AnyObject = std::ptr::null_mut();
        let client: *mut AnyObject = send!(
            allocated,
            c"initWithDevice:error:",
            "@@:@^@",
            fn(*mut AnyObject, *mut *mut AnyObject) -> *mut AnyObject,
            (objc::ptr(device), &mut error)
        )?;
        // SAFETY: init answers a +1 object or nil (and consumed `allocated`).
        let client = unsafe { Retained::from_raw(client) }.ok_or_else(|| ApiError {
            name: "-[SimDeviceLegacyHIDClient initWithDevice:error:]".into(),
            detail: objc::error_text(error),
        })?;
        // Check the send signature now, so a changed one fails here.
        // SAFETY: a valid object.
        unsafe {
            objc::verify(
                objc::ptr(&client),
                objc2::runtime::Sel::register(
                    c"sendWithMessage:freeWhenDone:completionQueue:completion:",
                ),
                "v@:^vB@@?",
            )?;
        }
        Ok(Hid {
            client,
            // SAFETY: the exported C function with this signature (task.md,
            // "HID"); only its presence can be checked.
            mouse: unsafe { std::mem::transmute::<*mut c_void, IndigoMouse>(mouse) },
            // SAFETY: as above.
            button: button.map(|b| unsafe { std::mem::transmute::<*mut c_void, IndigoButton>(b) }),
        })
    }

    /// Hands a factory-made message to the guest; the client frees it.
    fn send(&self, message: *mut c_void) -> Result<(), String> {
        if message.is_null() {
            return Err("SimulatorKit made no HID message".into());
        }
        let sent = send!(
            objc::ptr(&self.client),
            c"sendWithMessage:freeWhenDone:completionQueue:completion:",
            "v@:^vB@@?",
            fn(*mut c_void, Bool, *mut AnyObject, *const c_void) -> (),
            (message, Bool::YES, std::ptr::null_mut(), std::ptr::null())
        );
        sent.map_err(|e| {
            // SAFETY: not handed over, so still ours.
            unsafe { libc::free(message) };
            e.to_string()
        })
    }

    /// One touch at normalized coordinates (0..1 from the top-left), on the
    /// main display's digitizer. `edge` 0 none, 1 left, 2 top, 3 bottom,
    /// 4 right.
    pub fn touch(&self, phase: TouchPhase, x: f64, y: f64, edge: u32) -> Result<(), String> {
        if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            return Err(format!("touch at ({x}, {y}) is outside 0..1"));
        }
        let point = CGPoint { x, y };
        // SAFETY: the factory reads the point and answers a malloc'd
        // message or null.
        let message = unsafe {
            (self.mouse)(
                &point,
                std::ptr::null(),
                TARGET_DIGITIZER,
                phase.event_type(),
                1.0,
                1.0,
                edge,
            )
        };
        self.send(message)
    }

    /// A hardware button press (down or up) by its idb event source.
    pub fn button(&self, source: i32, down: bool) -> Result<(), String> {
        let factory = self
            .button
            .ok_or_else(|| "IndigoHIDMessageForButton is missing".to_string())?;
        // SAFETY: plain integer arguments; answers a malloc'd message or null.
        let message = unsafe { factory(source, if down { DOWN } else { UP }, TARGET_BUTTONS) };
        self.send(message)
    }
}

/// UIDeviceOrientation values GSEvent understands.
pub fn orientation_code(name: &str) -> Option<u32> {
    Some(match name {
        "portrait" => 1,
        "portrait_upside_down" => 2,
        "landscape_right" => 3,
        "landscape_left" => 4,
        _ => return None,
    })
}

/// Rotates the device with a GSEvent on `PurpleWorkspacePort` (idb's
/// constants through serve-sim, `HIDInjector.swift:631-705`).
pub fn rotate(device: &AnyObject, orientation: u32) -> Result<(), String> {
    let name = objc::ns_string("PurpleWorkspacePort").ok_or("no NSString")?;
    let mut error: *mut AnyObject = std::ptr::null_mut();
    let port: u32 = send!(
        objc::ptr(device),
        c"lookup:error:",
        "I@:@^@",
        fn(*mut AnyObject, *mut *mut AnyObject) -> u32,
        (objc::ptr(&name), &mut error)
    )
    .map_err(|e| e.to_string())?;
    if port == 0 {
        return Err(format!(
            "PurpleWorkspacePort is not available ({})",
            objc::error_text(error)
        ));
    }
    let mut message = [0u8; 112];
    let put = |buf: &mut [u8; 112], at: usize, value: u32| {
        buf[at..at + 4].copy_from_slice(&value.to_ne_bytes())
    };
    put(&mut message, 0x00, mach2::message::MACH_MSG_TYPE_COPY_SEND);
    put(&mut message, 0x04, 108);
    put(&mut message, 0x08, port);
    put(&mut message, 0x14, 0x7B);
    put(&mut message, 0x18, 50 | 0x20000);
    put(&mut message, 0x48, 4);
    put(&mut message, 0x4C, orientation);
    // SAFETY: a 112-byte buffer holding a header-led message of 108 bytes.
    let kr = unsafe {
        mach2::message::mach_msg(
            message.as_mut_ptr().cast(),
            mach2::message::MACH_SEND_MSG,
            108,
            0,
            0,
            mach2::message::MACH_MSG_TIMEOUT_NONE,
            0,
        )
    };
    // SAFETY: the right lookup:error: gave us.
    unsafe { mach2::mach_port::mach_port_deallocate(mach2::traps::mach_task_self(), port) };
    if kr != mach2::message::MACH_MSG_SUCCESS {
        return Err(format!("the orientation message failed with {kr:#x}"));
    }
    Ok(())
}
