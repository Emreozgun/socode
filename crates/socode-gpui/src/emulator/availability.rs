//! What the Mobile Emulator settings page shows about this Mac (A12, E1):
//! each platform's setup problem, the Android SDK it found and how many
//! devices exist. Checked on a background thread (simctl, adb) when the
//! page opens and on Refresh; the page reads the last answer.

use gpui::{App, Global};
use socode_emulator::contract::{Platform, SetupProblem};
use std::path::PathBuf;

/// One platform's answer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlatformCheck {
    pub platform: Platform,
    pub problem: Option<SetupProblem>,
    /// Android: the SDK folder in use.
    pub sdk_path: Option<PathBuf>,
    pub devices: Vec<(String, String)>,
}

/// The last check.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Availability {
    pub checking: bool,
    pub checked: bool,
    pub platforms: Vec<PlatformCheck>,
}

impl Global for Availability {}

impl Availability {
    pub(crate) fn platform(&self, platform: Platform) -> Option<&PlatformCheck> {
        self.platforms.iter().find(|p| p.platform == platform)
    }

    /// Every device as `(id, label)`, for the default device menu.
    pub(crate) fn devices(&self) -> Vec<(String, String)> {
        self.platforms
            .iter()
            .flat_map(|p| p.devices.iter().cloned())
            .collect()
    }
}

/// The page's badge and line (Orca's `MobileEmulatorSettingsPane`).
pub(crate) fn summary(availability: &Availability, enabled: bool) -> (&'static str, String) {
    if !enabled {
        return ("Disabled", "The mobile emulator is turned off.".into());
    }
    if availability.checking || !availability.checked {
        return (
            "Checking...",
            "Checking Android SDK and iOS Simulator support.".into(),
        );
    }
    let count: usize = availability.platforms.iter().map(|p| p.devices.len()).sum();
    if count > 0 {
        let line = if count == 1 {
            "1 emulator device detected.".to_string()
        } else {
            format!("{count} emulator devices detected.")
        };
        return ("Ready", line);
    }
    let first = availability
        .platforms
        .iter()
        .find_map(|p| p.problem.as_ref())
        .map(|p| p.message.clone())
        .unwrap_or_else(|| super::copy::NO_DEVICES.to_string());
    ("Needs setup", first)
}

/// The last check, or nothing yet.
pub(crate) fn current(cx: &App) -> Availability {
    cx.try_global::<Availability>().cloned().unwrap_or_default()
}

/// Checks every backend again on a background thread; windows redraw when
/// the answer arrives.
pub(crate) fn refresh(cx: &mut App) {
    let Some(hub) = crate::shell::Shell::emulator_hub(cx) else {
        let mut done = current(cx);
        done.checked = true;
        cx.set_global(done);
        return;
    };
    let mut state = current(cx);
    if state.checking {
        return;
    }
    state.checking = true;
    cx.set_global(state);
    let work = cx.background_executor().spawn(async move {
        hub.backends()
            .iter()
            .map(|backend| {
                let availability = backend.availability();
                PlatformCheck {
                    platform: backend.platform(),
                    problem: availability.problem,
                    sdk_path: availability.sdk_path,
                    devices: availability
                        .devices
                        .iter()
                        .map(|d| (d.id.0.clone(), d.name.clone()))
                        .collect(),
                }
            })
            .collect::<Vec<_>>()
    });
    cx.spawn(async move |cx| {
        let platforms = work.await;
        cx.update(|cx| {
            cx.set_global(Availability {
                checking: false,
                checked: true,
                platforms,
            });
            cx.refresh_windows();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use socode_emulator::contract::SetupProblemKind;

    fn check(platform: Platform, devices: usize, problem: Option<&str>) -> PlatformCheck {
        PlatformCheck {
            platform,
            problem: problem.map(|m| SetupProblem::new(SetupProblemKind::AndroidSdk, m)),
            sdk_path: None,
            devices: (0..devices)
                .map(|i| (format!("id{i}"), format!("Device {i}")))
                .collect(),
        }
    }

    #[test]
    fn the_badge_follows_the_check() {
        let mut availability = Availability::default();
        assert_eq!(summary(&availability, false).0, "Disabled");
        assert_eq!(summary(&availability, true).0, "Checking...");
        availability.checked = true;
        availability.platforms = vec![check(Platform::Ios, 1, None)];
        assert_eq!(
            summary(&availability, true),
            ("Ready", "1 emulator device detected.".to_string())
        );
        availability
            .platforms
            .push(check(Platform::Android, 2, None));
        assert_eq!(
            summary(&availability, true).1,
            "3 emulator devices detected."
        );
        availability.platforms = vec![
            check(Platform::Ios, 0, None),
            check(Platform::Android, 0, Some("Android SDK not found.")),
        ];
        assert_eq!(
            summary(&availability, true),
            ("Needs setup", "Android SDK not found.".to_string())
        );
    }
}
