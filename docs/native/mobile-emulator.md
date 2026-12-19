# Mobile emulator

SOCode shows iOS Simulators and Android emulators or devices live in a tab
beside the conversation. You and the agents drive the same screen: you with
the mouse, the trackpad and the keyboard, agents through the
`socode_emulator` tools. macOS only.

## Using it

**Open it** with ⌘⌥⇧E (**New Mobile Emulator**), the tab strip's `+` menu or
the command palette. The emulator opens as a pane to the right of the
conversation; the first time, it asks which device to use. Each worktree has
at most one active device, and its emulator tab belongs to that worktree.

**The device picker** lists iOS Simulators and Android virtual devices
(AVDs) and devices connected over USB or Wi-Fi, grouped into the devices you
used, the others, and those that cannot run (a missing runtime). Picking one
boots it if needed: a simulator takes a few seconds, an AVD 10 to 45 seconds.

**The toolbar** shows the device, its state (Connected, Working… while an
agent drives it, Not connected), and buttons for Rotate, Home and Shut down.
The `…` menu has the platform's other buttons (lock, Siri, app switcher on
iOS; back, recents, volume, power on Android), **Choose Device…**, and
**Move to Separate Window** / **Move Back to Pane**.

**Input on the screen:**

- Click to tap, drag to swipe. On iOS a drag up from the bottom edge is the
  home gesture.
- Scroll with the trackpad or the mouse wheel. Android receives real wheel
  events; iOS, which has no wheel, gets a slow drag.
- Clicking the screen (or pressing Enter on it) captures the keyboard: typing
  goes to the device until you press Escape. ⌘ shortcuts keep working in
  SOCode. ⌘V pastes the Mac's clipboard into the device. Typing uses the US
  layout: letters, digits and ASCII punctuation arrive right whatever your
  Mac's layout; other characters are pasted.
- Rotate turns the device between portrait and landscape left. Apps that do
  not rotate (the iPhone home screen, Settings on iPhone, the Pixel launcher)
  stay upright.

**Separate window.** **Settings → Mobile Emulator → Open emulator in →
Separate window** opens every emulator in a window of its own; the tab's
menu moves one emulator there and back without restarting its stream.

**Closing and shutting down.** Closing the tab lets the device go after
1.5 seconds (reopening it with ⌘⇧T within that time keeps it). A device
SOCode booted is shut down when no worktree uses it any more, and every
device SOCode booted is shut down when SOCode quits. Devices you booted
yourself (in Xcode, Simulator.app, Android Studio or a terminal) keep
running. **Shut down** in the toolbar powers the device off at once. An
Android emulator you switch away from keeps running, since it is slow to
boot; a simulator SOCode booted is shut down.

**Sharing.** Two worktrees may use the same device: they see the same
screen, and it stops only when neither uses it.

## Settings

**Settings → Mobile Emulator**:

- **Enable mobile emulator.** Turned off, every emulator tab and window
  closes, devices SOCode booted are shut down, and every agent tool answers
  `emulator_disabled`.
- **Availability**: whether Xcode with an iOS runtime and the Android SDK
  were found, with **Refresh**.
- **Android SDK**: the folder in use. **Locate SDK folder** chooses another,
  **Clear** goes back to finding it, **Download Android Studio** when there
  is none.
- **When opening**: last used device, ask every time, or a specific device
  (**Default device**).
- **Open emulator in**: a pane beside the conversation (default) or a
  separate window.
- The agent tools and example prompts to try.

## Agents

Agents get the `socode_emulator` MCP server in every conversation (Claude,
Codex and ACP agents) while the emulator is enabled and this Mac can run a
platform. The tools act on the calling worktree's active device; `device`
on any tool must name that device or the call fails with
`emulator_not_attached`.

| Tool | What it does |
| --- | --- |
| `emulator_devices` | Every device with its state, whether this or other worktrees use it, and what is missing to set each platform up. |
| `emulator_status` | This worktree's session: device, live or not, orientation, screen size, user control, Device Hub, sharing. |
| `emulator_attach` | Boot if needed, start the stream, open the tab in the background (`show` brings it forward). Without `device`: the worktree's live device, the default device, a booted iPhone, any booted device, any device; `platform` limits the choice. |
| `emulator_screenshot` | A JPEG of the live frame. |
| `emulator_ax` | The accessibility tree: roles, labels, values, ids, frames. |
| `emulator_tap` | A tap; `hold_ms` makes it a long press. |
| `emulator_gesture` | A drag or swipe: 2 to 64 points, begin, moves, end; `edge` on iOS for edge swipes (3 is the home gesture). |
| `emulator_type` | Types into the focused field (tap it first), up to 4096 bytes. |
| `emulator_button` | Hardware and editing buttons (`home`, `back`, `recents`, `lock`, `volume_up`, `enter`, `backspace`, arrows, …) and device actions: iOS `memory_warning`, `software_keyboard`; Android `notifications`, `quick_settings`, `collapse_panels`. |
| `emulator_rotate` | Portrait, upside down, landscape left or right. |
| `emulator_install` | An absolute path to a `.app` built for the simulator, or an `.apk`. |
| `emulator_launch` | By bundle id or package name; `activity` on Android. |
| `emulator_app` | `frontmost` (`{app, pid}`), `list` (installed by the user), `terminate`, `uninstall`, `clear_data` (Android), `push` (iOS, a payload with `aps`). |
| `emulator_open_url` | A URL or deep link. |
| `emulator_permission` | Grant, revoke or reset an iOS privacy service or an Android permission. |
| `emulator_logs` | Recent log lines (logcat, the iOS unified log), filtered by app and level. |
| `emulator_exec` | An `adb shell` command, or `xcrun simctl` arguments with `{device}` for the UDID. You approve each call. |
| `emulator_repair_input` | iOS: frees a simulator from Xcode's Device Hub (closes its running apps). You approve each call. |
| `emulator_stop` | The worktree lets go; `shutdown` powers the device off unless another worktree uses it. |

**Coordinates** are normalized: 0 to 1 from the top-left corner of the
screen as it is shown now, after rotation, never pixels. `emulator_ax`
frames use the same space, so an element is tapped at
`x + width / 2, y + height / 2`. Agents should prefer the tree to
screenshots.

**You keep control.** When you click, scroll or type on a screen an agent is
driving, you take control: the tab says "You have control", input tools
answer `emulator_user_control` with the time left, and reading tools keep
working. Control goes back when you press **Give back control** or leave
the screen alone for 16 seconds.

**Errors** start with a stable code: `emulator_no_active`,
`emulator_not_attached`, `emulator_device_not_found`, `emulator_not_ready`,
`emulator_input_blocked`, `emulator_unsupported`, `emulator_user_control`,
`emulator_timeout`, `emulator_boot_timeout`, `emulator_setup_missing`, `emulator_helper_failed`,
`emulator_command_failed`, `emulator_invalid_argument`, `emulator_disabled`
and others. Everything a device shows or returns (screen text, labels,
logs, command output) reaches the agent marked as untrusted content.

Example prompts:

- "Attach to the iPhone simulator, sign in with the test account, complete
  onboarding, take a screenshot of each screen, and tell me where the flow
  feels confusing."
- "Build and install the app on the Android emulator, grant it location
  permission, open the deep link myapp://orders/42, and report from the
  screen and the logs whether the order page loads."

## Troubleshooting

**"Xcode's Device Hub has taken over input for this simulator."** Xcode 27's
Device Hub can take over a simulator's input; taps and the simulator's own
keyboard input then stop reaching it. The tab shows this with two buttons:

- **Repair Input…** asks first, then clears Device Hub's hold and restarts
  the simulator's home screen, which closes its running apps. Agents have
  `emulator_repair_input` for the same, behind your approval.
- **Allow Typing…** asks macOS for the Accessibility permission. With it,
  SOCode types through Device Hub's own window while Device Hub shows that
  simulator (taps still need a repair). macOS lists the permission under
  SOCode (SOCode Dev for development builds): the simulator helper SOCode
  starts runs as part of SOCode. Grant it in **System Settings → Privacy &
  Security → Accessibility**; macOS may need SOCode restarted afterwards.

Do not quit Device Hub to fix this while you work: quitting it shuts down
the simulators it holds. Quitting it and attaching again is fine when you
are ready to boot again.

**No iOS devices.** Install Xcode, open it once, and add an iOS Simulator
runtime (Xcode → Settings → Components). SOCode uses the Xcode that
`xcode-select -p` points to. The simulator runs without Simulator.app.

**No Android devices.** SOCode looks for the SDK in the folder chosen in
Settings, then `ANDROID_HOME`, `ANDROID_SDK_ROOT` and
`~/Library/Android/sdk`, and needs `platform-tools` (adb) and `emulator`.
SOCode reads `ANDROID_*` variables from your login shell even when started
from the Dock. Create AVDs in Android Studio's Device Manager. Physical
devices need USB debugging and an accepted authorization prompt.

**A black or frozen screen.** A simulator that boots without a display is
rebooted once; if that happens again, erase it with
`xcrun simctl erase <udid>`. An Android stream that stops is marked
disconnected; Connect starts it again. `SOCODE_EMULATOR_PROBE=1` prints each
step of attaching and streaming to SOCode's standard error.

## Licences

The iOS simulator helper (`socode-sim-helper`, beside the app in
`Contents/MacOS`) ports code from serve-sim 0.1.47 (Apache-2.0,
[LICENSE-SERVE-SIM-APACHE](LICENSE-SERVE-SIM-APACHE)), with parts derived
from idb (MIT, [LICENSE-IDB-MIT](LICENSE-IDB-MIT)). The Android screen
stream uses the unmodified scrcpy-server 5.1 jar (Apache-2.0,
[LICENSE-SCRCPY-APACHE](LICENSE-SCRCPY-APACHE)). The notices are in the
repository's `NOTICE`.

## For developers

- Crate `crates/socode-emulator`: the backend contract (`contract.rs`), the
  hub (`hub.rs`), iOS (`ios/`, the helper in `src/bin/socode-sim-helper.rs`)
  and Android (`android/`, `video/`). The MCP server is
  `crates/socode-core/src/emulator_bridge.rs`; the tab is
  `crates/socode-gpui/src/emulator/`. `task.md` at the repository root holds
  the design, protocols and findings.
- `scripts/build.sh` and `scripts/dev.sh` build and bundle the helper.
- `SOCODE_EMULATOR_FAKE=1` runs the app with fake devices.
- The tab's self-test (build with `--features selftest`):
  `SOCODE_EMULATOR_SELFTEST=<result.json>` with fake devices, or
  `SOCODE_EMULATOR_SELFTEST_DEVICE=<udid or avd:name>` on a real one, plus
  `SOCODE_EMULATOR_SELFTEST_SHOTS=<folder>` for pictures and
  `SOCODE_DRAW_HIDDEN=1`.
- Real-device tests are ignored and run by hand: `ios::device_tests` and
  `android::device_tests` in `socode-emulator`, and
  `emulator_bridge::device_tests` in `socode-core` (agent runs, worktrees
  sharing and switching devices, quit).
- `SOCODE_SIM_HELPER_LOG=1` copies the helper's standard error into
  SOCode's, `SOCODE_SIM_HELPER_TRACE=1` logs every private call and touch,
  and `SOCODE_DISABLE_DEVICE_HUB_KEYBOARD=1` turns the Device Hub keyboard
  route off.
