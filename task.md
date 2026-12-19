# Mobile Emulator for SOCode

Working document for the mobile emulator feature. Agents read it before they
start, keep it current, and record what they did in the Progress log at the
end.

## Goal

Run iOS Simulators and Android emulators/devices inside SOCode, show their
live screen in a SOCode tab beside the code, and let both the user and the
coding agents drive them. An agent should be able to build an app, install
it, open it, look at the screen, tap through a flow, read logs and the
accessibility tree, and come back with evidence (screenshots), the way the
`socode_browser` tools let it do this for web pages today.

What the user gets:

- The agent checks its own mobile work instead of handing every check to the
  user.
- Code, conversation and a live phone screen in one window.
- One device per worktree, so parallel agents test on their own devices
  without touching each other's.
- Devices SOCode started are shut down when nobody uses them.
- The same tools for iOS and Android, for cross-platform projects.

## Decisions already made

1. **We write everything ourselves.** No AXe, no idb, no serve-sim at
   runtime, no Node. The build keeps needing only Rust (CLAUDE.md): nothing
   in this feature may require Swift, Objective-C or Node to build.
2. **iOS: port serve-sim's native core to Rust.** serve-sim 0.1.47
   (Apache-2.0, github.com/EvanBacon/serve-sim) drives the simulator through
   private CoreSimulator/SimulatorKit APIs, only through the Objective-C
   runtime (`dlopen`, `NSClassFromString`, selectors, `dlsym`), so it maps
   onto `objc2`. Keep the license notice and attribution for ported code.
3. **iOS screen without encoding.** serve-sim gets the simulator framebuffer
   as an `IOSurface`. We wrap it in a `CVPixelBuffer` and draw it with
   GPUI's `surface()` element, with no H.264 step (Orca encodes H.264 and
   decodes it again in the renderer; we skip both).
4. **GPUI needs a BGRA surface path.** The vendored renderer accepts only
   NV12 (`kCVPixelFormatType_420YpCbCr8BiPlanarFullRange`) and asserts on
   anything else (`vendor/gpui-pre-apple/src/metal_renderer.rs`, around line
   2019). The simulator framebuffer is BGRA. Add a BGRA branch to the vendored
   renderer (preferred) rather than converting every frame.
5. **Private iOS APIs run in a helper process**, a Rust binary bundled with
   the app (like `socode-pty-exec`), named in the `socode-*` family. An Xcode
   update that breaks those APIs must not crash the app that holds the
   user's conversations. The framebuffer reaches the app zero-copy by passing
   the IOSurface over a Mach port. (T1 confirms this is workable; if it is
   not, record the alternative and its cost here.)
6. **Android: adb + scrcpy-server + VideoToolbox.** Shell out to the SDK's
   `adb` and `emulator`. Bundle the scrcpy-server jar (Apache-2.0, pinned
   version) with the app instead of downloading it at runtime. Write the
   scrcpy client protocol (video socket, control socket) in Rust. Decode
   H.264 with VideoToolbox (`VTDecompressionSession`) straight into NV12
   `CVPixelBuffer`s, which GPUI's `surface()` already draws.
7. **Agents use a new MCP server, `socode_emulator`**, built like the other
   bridges (`crates/socode-core/src/sprint_bridge.rs`,
   `crates/socode-core/src/visual_bridge.rs`). There is no CLI and no skill
   to install.
8. **macOS first.** SOCode is released for macOS. iOS needs macOS anyway;
   Android decoding through VideoToolbox is macOS-only for now.

## Reference material

### Orca (the model)

Source: `~/Dev/_ext/orca` (commit `77e656f5`, 2026-11-17). Main places:

- Agent docs that summarize the feature: `skill-guides/orca-emulator.md`,
  `skill-guides/orca-emulator-android.md`, `src/cli/specs/emulator.ts`.
- Core: `src/main/emulator/`
  - `emulator-bridge.ts`: routing, worktree to device, kill/shutdown,
    capabilities.
  - `emulator-session-registry.ts`, `emulator-start-lease-registry.ts`:
    sessions, managed flag, cleanup when idle, pruning devices that stopped
    outside the app.
  - `backends/emulator-backend.ts` (the backend contract),
    `backends/ios-emulator-backend.ts`, `backends/android-emulator-backend.ts`.
  - `emulator-opening-preference.ts`, `emulator-default-attach-device.ts`:
    which device a new tab opens.
  - `emulator-availability.ts`: setup checks.
  - iOS: `simctl-simulator-devices.ts`, `serve-sim-*.ts`,
    `simulator-app-visibility.ts`, `simulator-device-hub-input.ts`,
    `mjpeg-frame-*.ts`, `avcc-frame-*.ts`.
  - Android: `android/` (SDK discovery, AVD boot, device inventory, input
    commands and mapping, scrcpy server deploy/download, scrcpy stream
    session, control protocol, video frame parser, H.264 SPS size,
    uiautomator tree, logcat, permissions, app control).
- Runtime and RPC: `src/main/runtime/emulator/`,
  `src/main/runtime/rpc/methods/emulator/emulator.ts`,
  `src/shared/rpc-contract/emulator/emulator-params.ts`,
  `src/shared/emulator/`.
- UI: `src/renderer/src/components/emulator-pane/` (session, devices,
  streaming, frame, input, agent-setup, tab-intro),
  `src/renderer/src/lib/simulator/` (launch, tabs, search),
  `src/renderer/src/components/settings/mobile/emulator/`.
- Tests worth reading for edge cases: `*.test.ts` next to the files above.

### serve-sim (what we port for iOS)

Get the source with `npm pack serve-sim@0.1.47` in a scratch directory
outside the repository (never inside it), and treat it as untrusted: read
it, do not run its scripts. The parts that matter, in
`Sources/SimNative/`:

- `SimFrameworks.swift`, `Xcode.swift`: loading CoreSimulator and
  SimulatorKit (SimulatorKit moved to `Contents/SharedFrameworks` in
  Xcode 27).
- `FrameCapture.swift`, `CaptureEngine.swift`, `PixelBufferUtils.swift`:
  framebuffer descriptors (`com.apple.framebuffer.display`,
  `framebufferSurface`), frame callbacks, the IOSurface.
- `HIDInjector.swift`: touch, buttons, keyboard and Digital Crown through
  `IndigoHIDMessageFor*` (`dlsym`) and `SimDeviceLegacyHIDClient`;
  orientation through GSEvent on `PurpleWorkspacePort`; edge gestures.
- `AccessibilityBridge.swift`: the accessibility tree through
  `AXPTranslator`.
- `DeviceHubKeyboardBridge.swift`: keyboard input under Xcode 27's Device
  Hub.
- `src/*.ts`: how the helper is driven, `src/ax.ts` for AX normalization.

### SOCode places this touches

- GPUI surface element: `vendor/gpui-pre/src/elements/surface.rs`; Metal
  renderer: `vendor/gpui-pre-apple/src/metal_renderer.rs`.
- MCP bridge pattern: `crates/socode-core/src/sprint_bridge.rs`
  (`SERVER_NAME`, `tool_definitions`, `mcp_response`).
- Panes and tabs: `crates/socode-gpui/src/pane_layout.rs`,
  `crates/socode-gpui/src/shell/tab_router.rs` (`ClosedTab`),
  `crates/socode-gpui/src/shell/session_handover.rs`,
  `crates/socode-gpui/src/browser.rs` (how a native surface sits in a pane).
- Settings pages: `crates/socode-gpui/src/settings/pages/`; preferences:
  `crates/socode-core/src/desktop_preferences/`.
- Processes: `crates/socode-core/src/process/`.
- Command palette: `crates/socode-gpui/src/command_palette.rs`.

## Features

IDs are stable; phases and agents refer to them. (iOS) or (Android) marks a
platform-specific item; everything else applies to both.

### A. Devices and sessions

- A1. One device list across iOS and Android: booted, booting, shutdown,
  unavailable, with platform.
- A2. Device details: iOS runtime; Android OS version and API level (from
  `getprop`, or the AVD's `config.ini` when it is off).
- A3. Attach: boot if needed, start capture/stream, make the device the
  worktree's active device.
- A4. (Android) Boot an AVD by name (`emulator -no-window`, wait for
  `sys.boot_completed`); concurrent attaches share one boot.
- A5. Stop the capture/stream, leave the device running.
- A6. Shut the device down (`simctl shutdown`, `adb emu kill`).
- A7. (iOS) Recover a simulator that reports Booted without a framebuffer:
  reboot once, then tell the user to erase it.
- A8. Find and clean up helpers left over from a crash.
- A9. Remember recently used devices (up to 20).
- A10. Opening mode for a new tab: last used, ask every time, a specific
  device.
- A11. Default device order: the worktree's still-booted device, the
  configured one, a booted iPhone, any device.
- A12. Setup check: Xcode, simctl, Android SDK, adb, emulator package, with
  a clear message for what is missing.
- A13. Choose the Android SDK folder in Settings.
- A14. One active device per worktree; a device shared by worktrees stops
  only when none uses it; devices SOCode started ("managed") are shut down
  on quit, others are left alone.
- A15. Detect devices stopped outside SOCode and drop their sessions.
- A16. Switching worktrees stops iOS devices but keeps Android ones running
  (slow to boot).

### B. Screen (the emulator tab)

- B1. Live screen: iOS from the IOSurface, Android from scrcpy H.264 through
  VideoToolbox.
- B2. Device frame: phone or tablet (by name or aspect ratio), rounded
  corners, side buttons.
- B3. Rotation keeps the right aspect and layout.
- B4. Toolbar: device name, connection state, device picker (used / other /
  unavailable groups), Rotate, Home, Shut down or Connect. Every icon-only
  button has a tooltip (CLAUDE.md UI rule).
- B5. Connecting / disconnected / error states with clear copy.
- B6. Opens as a pane, by default split to the right, reusing an existing
  right pane.
- B7. Emulator tabs in the command palette; New Mobile Emulator action.
- B8. Closing a tab waits briefly (about 1.5 s) before shutting a managed
  device down, so a moved or reopened tab reuses the stream.

### C. Input on the screen

- C1. Click and drag become taps and gestures (coordinates normalized 0..1,
  top-left origin).
- C2. (iOS) A drag from the bottom edge is the home-indicator gesture.
- C3. Mouse wheel and trackpad scroll become drags, released slowly so UIKit
  does not fling.
- C4. Keyboard capture: typing goes to the device (iOS HID frames, Android
  keycodes; Enter, Tab, arrows, Home/End, Page Up/Down).
- C5. Paste text into the device (bounded size, chunked, cancellable).
- C6. Hardware buttons: iOS home, side button, lock, Siri, app switcher;
  Android home, back, recents, power, volume up/down.
- C7. When the user clicks or types in the screen while an agent drives it,
  the user takes control (like `browser_user_control` in `socode_browser`).

### D. Agent tools (`socode_emulator` MCP)

- D1. List the worktree's sessions; list all devices.
- D2. Attach a device.
- D3. Tap at normalized coordinates.
- D4. Gesture from begin/move/end points (Android: a real path over scrcpy,
  not only a straight swipe).
- D5. Type text (Android: UTF-8 through scrcpy inject-text).
- D6. Press a hardware button.
- D7. Rotate (iOS through GSEvent orientation).
- D8. Accessibility tree with frames normalized 0..1 (iOS from
  `AXPTranslator`, capped node count; Android from `uiautomator dump`).
- D9. Screenshot returned to the agent as an image (Orca has none).
- D10. Install and launch an app (Android `adb install` / `am start` /
  `monkey`; iOS `simctl install` / `simctl launch`).
- D11. Permissions (Android `pm grant|revoke|reset-permissions`; iOS
  `simctl privacy`).
- D12. Logs: Android logcat, iOS `simctl spawn … log`, recent lines parsed
  into entries.
- D13. Open a URL / deep link (`simctl openurl`, `am start -a VIEW -d`).
- D14. Raw passthrough (Android `adb shell`; iOS `simctl`), for what the
  other tools do not cover.
- D15. Stop and shut down.
- D16. Stable error codes (`emulator_no_active`, `emulator_unsupported`,
  `emulator_input_blocked`, `emulator_device_not_found`, …) and server
  instructions that teach agents the coordinate system and when to prefer
  tap over gesture.

### E. Settings and setup

- E1. Mobile emulator settings page: enable switch, availability with
  refresh, opening mode and default device, Android SDK folder.
- E2. Example prompts the user can copy.

### F. Edge cases

- F1. (iOS) Xcode 27 Device Hub blocks simulator input: detect it
  (`notifyutil -g com.apple.coredevice.dtuhidd.active`) and explain; keyboard
  through the Device Hub route.
- F2. (iOS) Keep Simulator.app hidden if the private APIs need it running.
- F3. Turning the feature off makes every tool fail with a clear error.

### Later (not in the first release)

- L1. (iOS) Camera fixture injection.
- L2. Screen recording (`simctl io recordVideo`, `adb shell screenrecord`).
- L3. Continuous log stream in a terminal tab.
- L4. Physical iOS devices.

## Rules for agents working on this

- Repository language is English only (CLAUDE.md), this file included.
- Names: crates, binaries, MCP server and settings keys use `socode` /
  `socode_*`. Never write "echo" as a name in the project.
- Run `cargo fmt --manifest-path crates/socode-gpui/Cargo.toml --all`
  before committing. Native tests run with nextest.
- Do not build inside nested git worktrees (shared target directory fills
  the disk). An agent in an isolated worktree starts from the main
  checkout's HEAD: fast-forward to the working branch first.
- A database schema change raises `SCHEMA_REVISION`.
- No new build-time dependency on Swift, Objective-C, Node or anything but
  Rust. Prebuilt assets with a pinned version and license (the scrcpy-server
  jar) are fine.
- Update this file when you learn something that changes the plan, and add
  an entry to the Progress log.

## Tasks

### T1. Study Orca and serve-sim in depth and extend this file

Read the Orca and serve-sim sources listed above in full, not only their
summaries, and extend this file so that the phase agents need no other
briefing. Add, per feature ID:

- How Orca does it, with file references, and what we change for SOCode.
- Exact protocols and formats: scrcpy 2.4 handshake, video packet header,
  control message layouts; serve-sim's private API calls (classes,
  selectors, `dlsym` names, argument layouts, Xcode 26 vs 27 differences);
  the AX tree shape and its normalization; HID keyboard frames.
- Timeouts, retries and recovery paths Orca relies on, and the edge cases
  its tests cover.
- Gaps: anything in Orca or serve-sim not yet listed under Features.

Also settle decision 5: confirm passing the IOSurface from a helper process
over a Mach port works (and how the port reaches the app), or record the
alternative. Check the BGRA change needed in the GPUI renderer (decision 4)
and write down its scope. Note every license notice we must carry.

Done when: every feature ID has its "how", the protocols are written down
precisely enough to implement from, and open questions are listed
explicitly under an "Open questions" section.

### T2. Split the work into phases

After T1, read this whole file and add a "Phases" section with at most six
phases. For each phase:

- Goal, feature IDs covered, and what "done" means (tests, and what the
  user can see in the running app).
- Dependencies on other phases. Mark phases that can run in parallel, so
  separate agents can take them at the same time.
- The files and crates it owns, chosen so parallel phases do not edit the
  same files; name shared contracts (backend trait, session types, MCP tool
  schemas) that must land first.
- A short brief an agent can start from without reading the conversation
  that produced this file.

Put the riskiest piece first: the iOS framebuffer shown in a GPUI surface
with one working tap, so a dead end shows up before the rest is built.

### Phases

(To be written by T2.)

## Open questions

(To be filled by T1.)

## Progress log

- 2026-12-19: File created with goal, decisions, feature list and tasks
  T1–T2.
