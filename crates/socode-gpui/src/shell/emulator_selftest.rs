//! The emulator tab checked from the inside, with fake devices, in a build
//! nobody is using (task.md P5 "Done"). With `SOCODE_EMULATOR_SELFTEST` set
//! to a file and `SOCODE_EMULATOR_FAKE=1`, a build with the `selftest`
//! feature opens the emulator with ⌘⌥⇧E, picks the fake iPhone, sends a
//! click, a scroll, typing and a paste through the window's own event path,
//! rotates, lets an agent drive and the user take over, moves the view to
//! its own window and back, closes and reopens the tab within the close
//! delay, and opens the settings page. It writes what it found to that file
//! step by step and quits. `SOCODE_EMULATOR_SELFTEST_SHOTS` names a folder
//! for pictures of the window (drawn again off screen: no screen recording
//! permission needed). Run it against a throwaway data directory
//! (`SOCODE_NATIVE_DATA_DIR`).
use super::*;
use crate::emulator::EmulatorView;
use gpui::{
    AnyWindowHandle, AsyncWindowContext, Keystroke, Modifiers, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PlatformInput, ScrollDelta, ScrollWheelEvent, TouchPhase, WeakEntity, point,
};
use serde_json::{Value, json};
use socode_emulator::contract::{DeviceId, InputEvent, Phase};
use socode_emulator::hub_api::EmulatorHubApi;
use socode_emulator::hub_api::fake::FAKE_IPHONE_UDID;
use std::path::PathBuf;
use std::time::Duration;

type Cx = AsyncWindowContext;

struct Driver {
    shell: WeakEntity<Shell>,
    out: PathBuf,
    shots: Option<PathBuf>,
    steps: Vec<Value>,
}

impl Shell {
    pub(super) fn start_emulator_selftest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(out) = std::env::var_os("SOCODE_EMULATOR_SELFTEST") else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let mut driver = Driver {
                shell: this,
                out: PathBuf::from(out),
                shots: std::env::var_os("SOCODE_EMULATOR_SELFTEST_SHOTS").map(PathBuf::from),
                steps: Vec::new(),
            };
            driver.write(false);
            driver.run(cx).await;
            driver.write(true);
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}

impl Driver {
    fn record(&mut self, name: &str, pass: bool, detail: Value) {
        self.steps
            .push(json!({ "name": name, "pass": pass, "detail": detail }));
        self.write(false);
    }

    fn write(&self, finished: bool) {
        let report = json!({ "finished": finished, "steps": self.steps });
        let _ = std::fs::write(
            &self.out,
            serde_json::to_string_pretty(&report).unwrap_or_default(),
        );
    }

    async fn pause(&self, cx: &mut Cx, millis: u64) {
        cx.background_executor()
            .timer(Duration::from_millis(millis))
            .await;
    }

    fn shell<R>(
        &self,
        cx: &mut Cx,
        f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) -> R,
    ) -> Option<R> {
        self.shell.update_in(cx, f).ok()
    }

    /// A picture of `window` (this one when `None`).
    async fn shot(&mut self, cx: &mut Cx, name: &str, window: Option<AnyWindowHandle>) {
        let Some(folder) = self.shots.clone() else {
            return;
        };
        self.pause(cx, 400).await;
        let _ = std::fs::create_dir_all(&folder);
        let path = folder.join(format!("{name}.png"));
        let image = match window {
            None => cx.update(|window, _| window.render_to_image()).ok(),
            Some(handle) => cx
                .update(|_, cx| handle.update(cx, |_, window, _| window.render_to_image()))
                .ok()
                .and_then(Result::ok),
        };
        let saved = match image {
            Some(Ok(image)) => image.save(&path).map_err(|e| e.to_string()),
            Some(Err(error)) => Err(error.to_string()),
            None => Err("no window".into()),
        };
        self.record(
            &format!("picture {name}"),
            saved.is_ok(),
            json!({ "file": path, "error": saved.err() }),
        );
    }

    fn event(&self, cx: &mut Cx, event: PlatformInput) {
        let _ = cx.update(|window, cx| window.dispatch_event(event, cx));
    }

    async fn keys(&self, cx: &mut Cx, keys: &str) {
        for key in keys.split(' ') {
            if let Ok(keystroke) = Keystroke::parse(key) {
                let _ = cx.update(|window, cx| window.dispatch_keystroke(keystroke, cx));
            }
            self.pause(cx, 80).await;
        }
    }

    async fn click(&self, cx: &mut Cx, at: Point<Pixels>, drag_to: Option<Point<Pixels>>) {
        let modifiers = Modifiers::default();
        self.event(
            cx,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                modifiers,
                pressed_button: None,
            }),
        );
        self.pause(cx, 50).await;
        self.event(
            cx,
            PlatformInput::MouseDown(MouseDownEvent {
                position: at,
                modifiers,
                button: MouseButton::Left,
                click_count: 1,
                first_mouse: false,
            }),
        );
        self.pause(cx, 40).await;
        let mut end = at;
        if let Some(to) = drag_to {
            for step in 1..=6 {
                let t = step as f32 / 6.;
                end = point(at.x + (to.x - at.x) * t, at.y + (to.y - at.y) * t);
                self.event(
                    cx,
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: end,
                        modifiers,
                        pressed_button: Some(MouseButton::Left),
                    }),
                );
                self.pause(cx, 20).await;
            }
        }
        self.event(
            cx,
            PlatformInput::MouseUp(MouseUpEvent {
                position: end,
                modifiers,
                button: MouseButton::Left,
                click_count: 1,
            }),
        );
        self.pause(cx, 100).await;
    }

    /// The emulator pane of this window and its view.
    fn pane(&self, cx: &mut Cx) -> Option<(i64, Entity<EmulatorView>)> {
        self.shell(cx, |shell, _, cx| {
            let pane = *shell.workspace.emulator_panes.keys().next()?;
            Some((pane, shell.emulator_view(pane, cx)?))
        })
        .flatten()
    }

    fn probe(&self, cx: &mut Cx) -> Value {
        match self.pane(cx) {
            Some((_, view)) => cx
                .update(|_, cx| view.read(cx).probe())
                .unwrap_or(Value::Null),
            None => Value::Null,
        }
    }

    async fn until(&self, cx: &mut Cx, millis: u64, done: impl Fn(&Value) -> bool) -> Value {
        let mut probe = self.probe(cx);
        for _ in 0..millis / 100 {
            if done(&probe) {
                break;
            }
            self.pause(cx, 100).await;
            probe = self.probe(cx);
        }
        probe
    }

    fn inputs(&self) -> Vec<InputEvent> {
        super::emulator_agent::FAKES
            .get()
            .map(|fakes| fakes[0].input_events(&DeviceId::new(FAKE_IPHONE_UDID)))
            .unwrap_or_default()
    }

    fn screen_center(probe: &Value) -> Option<Point<Pixels>> {
        let s = probe["screen"].as_array()?;
        let f = |i: usize| s[i].as_f64().unwrap_or(0.) as f32;
        Some(point(px(f(0) + f(2) / 2.), px(f(1) + f(3) / 2.)))
    }

    fn worktree(&self, cx: &mut Cx) -> Option<PathBuf> {
        let (_, view) = self.pane(cx)?;
        cx.update(|_, cx| view.read(cx).worktree().to_path_buf())
            .ok()
    }

    async fn run(&mut self, cx: &mut Cx) {
        self.pause(cx, 1500).await;
        let _ = cx.update(|window, cx| {
            cx.activate(true);
            window.activate_window();
        });
        self.shell(cx, |shell, _, cx| {
            if shell.onboarding.take().is_some() {
                shell.workspace.preferences.onboarded = true;
            }
            if shell.terminal_owner().is_none() && shell.project_session_for_terminal().is_none() {
                shell.new_chat(cx);
            }
            cx.notify();
        });
        self.pause(cx, 1500).await;

        // B6, B14: ⌘⌥⇧E opens the emulator as a pane right of the chat.
        self.keys(cx, "cmd-alt-shift-e").await;
        self.pause(cx, 600).await;
        let placed = self.shell(cx, |shell, _, _| {
            let pane = *shell.workspace.emulator_panes.keys().next()?;
            let tab = shell.workspace.tab_of(pane)?;
            let leaves = shell.workspace.layout(tab).leaf_ids();
            Some(json!({ "pane": pane, "leaves": leaves, "active": shell.workspace.active }))
        });
        let placed = placed.flatten().unwrap_or(Value::Null);
        let right = placed["leaves"]
            .as_array()
            .is_some_and(|l| l.len() >= 2 && l.last() == Some(&placed["pane"]));
        self.record(
            "cmd-alt-shift-e opens an emulator pane right of the chat",
            right,
            placed,
        );

        // A10, A24: nothing remembered, so the picker asks.
        let probe = self
            .until(cx, 8000, |p| {
                p["picker"] == true && p["devices"].as_u64() > Some(0)
            })
            .await;
        self.record(
            "first use asks for a device and lists the devices",
            probe["selection"] == "first_use" && probe["devices"].as_u64() == Some(3),
            probe,
        );
        self.shot(cx, "01-picker", None).await;

        // A3: pick the iPhone; it boots and shows live frames.
        if let Some((_, view)) = self.pane(cx) {
            let _ = cx
                .update(|_, cx| view.update(cx, |view, cx| view.pick_device(FAKE_IPHONE_UDID, cx)));
        }
        let probe = self
            .until(cx, 15000, |p| {
                p["session"]["state"] == "live" && p["frame"].is_array() && p["screen"].is_array()
            })
            .await;
        self.record(
            "picking the iPhone connects and shows frames in its frame",
            probe["session"]["state"] == "live" && probe["title"] == "iPhone 17 Pro",
            probe.clone(),
        );
        self.shot(cx, "02-live", None).await;
        let tab_title = self.shell(cx, |shell, _, cx| {
            let pane = *shell.workspace.emulator_panes.keys().next()?;
            shell.tab_face(pane, cx).map(|f| f.title)
        });
        self.record(
            "the tab is named after the device",
            tab_title.clone().flatten().as_deref() == Some("iPhone 17 Pro"),
            json!(tab_title),
        );

        // C1: a click is one touch, begin then end.
        let before = self.inputs().len();
        if let Some(center) = Self::screen_center(&probe) {
            self.click(cx, center, None).await;
        }
        let touches: Vec<_> = self.inputs()[before..]
            .iter()
            .filter_map(|e| match e {
                InputEvent::Touch { fingers } => {
                    Some((fingers[0].phase, fingers[0].x, fingers[0].y))
                }
                _ => None,
            })
            .collect();
        let tapped = touches.first().is_some_and(|t| {
            t.0 == Phase::Begin && (t.1 - 0.5).abs() < 0.02 && (t.2 - 0.5).abs() < 0.02
        }) && touches.last().is_some_and(|t| t.0 == Phase::End);
        self.record(
            "a click in the middle is a touch at (0.5, 0.5)",
            tapped,
            json!(format!("{touches:?}")),
        );

        // C1, C2: a drag up from the bottom edge is tagged as the home edge.
        let before = self.inputs().len();
        if let Some(s) = probe["screen"].as_array() {
            let f = |i: usize| s[i].as_f64().unwrap_or(0.) as f32;
            let from = point(px(f(0) + f(2) / 2.), px(f(1) + f(3) * 0.97));
            let to = point(px(f(0) + f(2) / 2.), px(f(1) + f(3) * 0.5));
            self.click(cx, from, Some(to)).await;
        }
        let drag: Vec<_> = self.inputs()[before..]
            .iter()
            .filter_map(|e| match e {
                InputEvent::Touch { fingers } => Some((fingers[0].phase, fingers[0].edge)),
                _ => None,
            })
            .collect();
        let edged = drag.len() >= 3
            && drag.iter().all(|(_, edge)| *edge == Some(3))
            && drag.iter().any(|(phase, _)| *phase == Phase::Move);
        self.record(
            "a drag from the bottom edge moves with the home edge",
            edged,
            json!(format!("{drag:?}")),
        );

        // C3: a scroll is a slow drag that ends by itself.
        let before = self.inputs().len();
        if let Some(center) = Self::screen_center(&probe) {
            for phase in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Moved] {
                self.event(
                    cx,
                    PlatformInput::ScrollWheel(ScrollWheelEvent {
                        position: center,
                        delta: ScrollDelta::Pixels(point(px(0.), px(-60.))),
                        modifiers: Modifiers::default(),
                        touch_phase: phase,
                    }),
                );
                self.pause(cx, 16).await;
            }
            self.event(
                cx,
                PlatformInput::ScrollWheel(ScrollWheelEvent {
                    position: center,
                    delta: ScrollDelta::Pixels(point(px(0.), px(0.))),
                    modifiers: Modifiers::default(),
                    touch_phase: TouchPhase::Ended,
                }),
            );
            // Momentum after the lift is ignored (open question 25).
            self.event(
                cx,
                PlatformInput::ScrollWheel(ScrollWheelEvent {
                    position: center,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-40.))),
                    modifiers: Modifiers::default(),
                    touch_phase: TouchPhase::Moved,
                }),
            );
        }
        self.pause(cx, 1500).await;
        let scroll: Vec<_> = self.inputs()[before..]
            .iter()
            .filter_map(|e| match e {
                InputEvent::Touch { fingers } => Some((fingers[0].phase, fingers[0].y)),
                _ => None,
            })
            .collect();
        let begins = scroll.iter().filter(|(p, _)| *p == Phase::Begin).count();
        let scrolled = begins == 1
            && scroll.last().is_some_and(|(p, _)| *p == Phase::End)
            && scroll
                .first()
                .zip(scroll.last())
                .is_some_and(|(a, b)| b.1 < a.1);
        self.record(
            "a scroll up is one slow upward drag, ended, momentum ignored",
            scrolled,
            json!(format!("{scroll:?}")),
        );

        // C4, C13: Enter starts the capture, letters go as HID frames, Escape
        // releases and is not sent.
        // The clicks above captured the keyboard already: release it first.
        self.keys(cx, "escape").await;
        let before = self.inputs().len();
        self.keys(cx, "enter").await;
        let capturing = self.probe(cx)["capturing"] == true;
        self.keys(cx, "h shift-i tab").await;
        self.keys(cx, "escape").await;
        let after = self.probe(cx);
        let keys: Vec<_> = self.inputs()[before..]
            .iter()
            .filter_map(|e| match e {
                InputEvent::Key { frame } => Some((frame.usage, frame.down)),
                _ => None,
            })
            .collect();
        let typed = keys
            == vec![
                (11, true),
                (11, false),
                (225, true),
                (12, true),
                (12, false),
                (225, false),
                (43, true),
                (43, false),
            ];
        self.record(
            "Enter captures, h, I and Tab are sent as HID frames, Escape releases",
            capturing && typed && after["capturing"] == false,
            json!({ "keys": format!("{keys:?}"), "capturing": capturing }),
        );

        // C5: ⌘V types the clipboard.
        let before = self.inputs().len();
        let _ = cx.update(|_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("ok".into()));
        });
        self.keys(cx, "enter cmd-v").await;
        self.pause(cx, 300).await;
        self.keys(cx, "escape").await;
        let pasted: Vec<_> = self.inputs()[before..]
            .iter()
            .filter_map(|e| match e {
                InputEvent::Key { frame } if frame.down => Some(frame.usage),
                _ => None,
            })
            .collect();
        self.record(
            "Cmd-V pastes the clipboard as key frames",
            pasted == vec![18, 14],
            json!(pasted),
        );

        // B3: Rotate turns the frame to landscape.
        if let Some((_, view)) = self.pane(cx) {
            let _ = cx.update(|_, cx| view.update(cx, |view, cx| view.press_rotate(cx)));
        }
        let probe = self
            .until(cx, 5000, |p| {
                p["session"]["orientation"] == "landscape_left"
            })
            .await;
        self.record(
            "Rotate turns the device and the frame to landscape",
            probe["turn"] == "R90",
            probe,
        );
        self.shot(cx, "03-landscape", None).await;
        if let Some((_, view)) = self.pane(cx) {
            let _ = cx.update(|_, cx| view.update(cx, |view, cx| view.press_rotate(cx)));
        }
        self.until(cx, 5000, |p| p["session"]["orientation"] == "portrait")
            .await;

        // C7: an agent drives; a click takes control; the agent is refused.
        let worktree = self.worktree(cx);
        let hub = cx.update(|_, cx| Shell::emulator_hub(cx)).ok().flatten();
        if let (Some(hub), Some(worktree)) = (hub.clone(), worktree.clone()) {
            let agent = hub.target(&worktree, None, true).is_ok();
            self.pause(cx, 300).await;
            let probe = self.probe(cx);
            if let Some(center) = Self::screen_center(&probe) {
                self.click(cx, center, None).await;
            }
            let refused = hub.target(&worktree, None, true).err();
            self.pause(cx, 300).await;
            let probe = self.probe(cx);
            self.record(
                "clicking while an agent drives takes control; the agent gets emulator_user_control",
                agent
                    && refused
                        .as_ref()
                        .is_some_and(|e| e.code.as_str() == "emulator_user_control")
                    && probe["session"]["user_control"].is_number(),
                json!({ "refused": refused.map(|e| e.to_string()), "probe": probe }),
            );
            self.shot(cx, "04-user-control", None).await;
            if let Some(device) = probe["session"]["device"].as_str() {
                hub.give_back_control(&DeviceId::new(device));
            }
        }

        // B15: the same view moves to a window of its own and back.
        let pane = self.pane(cx);
        if let Some((pane, view)) = pane.clone() {
            self.shell(cx, |shell, window, cx| {
                shell.move_emulator_to_window(pane, true, window, cx)
            });
            self.pause(cx, 1200).await;
            let moved = self.shell(cx, |shell, _, cx| {
                let same = shell
                    .emulator_views
                    .get(&pane)
                    .is_some_and(|slot| slot.view == view);
                json!({
                    "in_tab": shell.workspace.tab_of(pane).is_some(),
                    "window": shell.emulator_windows.contains_key(&pane),
                    "same_view": same,
                    "probe": view.read(cx).probe(),
                })
            });
            let moved = moved.unwrap_or(Value::Null);
            self.record(
                "Move to Separate Window keeps the live view in a window",
                moved["in_tab"] == false
                    && moved["window"] == true
                    && moved["same_view"] == true
                    && moved["probe"]["session"]["state"] == "live",
                moved,
            );
            let handle = self
                .shell(cx, |shell, _, _| shell.emulator_windows.get(&pane).copied())
                .flatten();
            if let Some(handle) = handle {
                self.shot(cx, "05-window", Some(handle.into())).await;
            }
            self.shell(cx, |shell, window, cx| {
                shell.move_emulator_to_pane(pane, window, cx)
            });
            self.pause(cx, 800).await;
            let back = self.shell(cx, |shell, _, cx| {
                json!({
                    "in_tab": shell.workspace.tab_of(pane).is_some(),
                    "window": shell.emulator_windows.contains_key(&pane),
                    "probe": view.read(cx).probe(),
                })
            });
            let back = back.unwrap_or(Value::Null);
            self.record(
                "Move Back to Pane puts the same live view back in its tab",
                back["in_tab"] == true
                    && back["window"] == false
                    && back["probe"]["session"]["state"] == "live",
                back,
            );
        }

        // B8: closing the tab and reopening it within 1.5 s keeps the device.
        if let (Some((pane, _)), Some(hub), Some(worktree)) = (pane, hub, worktree) {
            self.shell(cx, |shell, window, cx| {
                shell.open_emulator_pane(pane, window, cx);
                shell.finish_close_pane(pane, window, cx);
            });
            self.pause(cx, 500).await;
            self.keys(cx, "cmd-shift-t").await;
            self.pause(cx, 2500).await;
            let kept = hub.session_for(&worktree).is_some();
            let reopened = self
                .shell(cx, |shell, _, _| shell.workspace.emulator_panes.len())
                .unwrap_or(0);
            self.record(
                "a tab reopened within the close delay keeps its device",
                kept && reopened == 1,
                json!({ "kept": kept, "panes": reopened }),
            );
            let pane = self
                .shell(cx, |shell, _, _| {
                    shell.workspace.emulator_panes.keys().next().copied()
                })
                .flatten();
            if let Some(pane) = pane {
                self.shell(cx, |shell, window, cx| {
                    shell.open_emulator_pane(pane, window, cx);
                    shell.finish_close_pane(pane, window, cx);
                });
            }
            self.pause(cx, 2500).await;
            let gone = hub.session_for(&worktree).is_none();
            let booted = hub.booted_by_socode(&DeviceId::new(FAKE_IPHONE_UDID));
            self.record(
                "closing the tab lets the device go after the delay and shuts down what SOCode booted",
                gone && !booted,
                json!({ "session_gone": gone, "still_booted_by_socode": booted }),
            );
        }

        // E1: the settings page.
        self.shell(cx, |shell, window, cx| {
            shell.open_settings(crate::settings::Section::MobileEmulator, window, cx)
        });
        self.pause(cx, 2500).await;
        self.shot(cx, "06-settings", None).await;
    }
}
