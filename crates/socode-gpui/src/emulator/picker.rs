//! The device picker (B4, B12): "Used devices", "Other devices on this
//! computer (N)" collapsed, "Unavailable runtimes (N)" collapsed and
//! disabled; searching opens them all. Rows read "<name>" over
//! "<description> · Running|Starting|Stopped", with the first 8 characters
//! of the id when two devices share a name (Orca's
//! `emulator-device-picker-groups.ts`).

use super::{EmulatorView, copy};
use crate::input::{Changed, Input};
use crate::popover::{Anchor, Side, popover};
use crate::theme::{self, content};
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, Subscription, Window, div, prelude::*, px,
};
use socode_emulator::contract::DeviceState;
use socode_emulator::hub_api::{DeviceEntry, DeviceList, EmulatorHubApi};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum GroupKind {
    Used,
    Other,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PickerRow {
    /// What the attach asks for: the device's id.
    pub id: String,
    pub name: String,
    pub detail: String,
    pub enabled: bool,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PickerGroup {
    pub kind: GroupKind,
    pub title: String,
    pub rows: Vec<PickerRow>,
    /// Shut until the user opens it (or a search runs).
    pub collapsed: bool,
}

fn matches(entry: &DeviceEntry, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let device = &entry.device;
    let haystack = format!(
        "{} {} {} {}",
        device.name,
        device.id,
        copy::description(device),
        device.platform.label()
    )
    .to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

/// The picker's groups for `devices`, `selected` being the device on screen.
/// `opened` lists the groups the user opened.
pub(super) fn picker_groups(
    devices: &[DeviceEntry],
    selected: Option<&str>,
    query: &str,
    opened: &[GroupKind],
) -> Vec<PickerGroup> {
    let query = query.trim();
    let mut names: HashMap<&str, usize> = HashMap::new();
    for entry in devices {
        *names.entry(entry.device.name.as_str()).or_default() += 1;
    }
    let mut used = Vec::new();
    let mut other = Vec::new();
    let mut unavailable = Vec::new();
    for entry in devices.iter().filter(|e| matches(e, query)) {
        let device = &entry.device;
        let is_selected = selected == Some(device.id.as_str()) || entry.attached_here;
        let mut detail = format!(
            "{} \u{b7} {}",
            copy::description(device),
            copy::state_word(device.state)
        );
        if names.get(device.name.as_str()).copied().unwrap_or(0) > 1 {
            let short: String = device.id.as_str().chars().take(8).collect();
            detail.push_str(&format!(" \u{b7} {short}"));
        }
        if let Some(reason) = device
            .unavailable_reason
            .as_ref()
            .filter(|_| device.state == DeviceState::Unavailable)
        {
            detail = format!("{} \u{b7} {reason}", copy::RUNTIME_UNAVAILABLE);
        }
        let row = PickerRow {
            id: device.id.0.clone(),
            name: device.name.clone(),
            detail,
            enabled: device.is_available(),
            selected: is_selected,
        };
        if !device.is_available() {
            unavailable.push(row);
        } else if is_selected
            || matches!(device.state, DeviceState::Booted | DeviceState::Booting)
            || device.last_used_at.is_some()
            || entry.attached_elsewhere > 0
        {
            used.push(row);
        } else {
            other.push(row);
        }
    }
    let searching = !query.is_empty();
    let mut groups = Vec::new();
    if !used.is_empty() {
        groups.push(PickerGroup {
            kind: GroupKind::Used,
            title: copy::USED_DEVICES.into(),
            rows: used,
            collapsed: false,
        });
    }
    if !other.is_empty() {
        groups.push(PickerGroup {
            kind: GroupKind::Other,
            title: format!("Other devices on this computer ({})", other.len()),
            collapsed: !searching && !opened.contains(&GroupKind::Other) && !groups.is_empty(),
            rows: other,
        });
    }
    if !unavailable.is_empty() {
        groups.push(PickerGroup {
            kind: GroupKind::Unavailable,
            title: format!("Unavailable runtimes ({})", unavailable.len()),
            collapsed: !searching && !opened.contains(&GroupKind::Unavailable),
            rows: unavailable,
        });
    }
    groups
}

/// The open picker's state.
pub(super) struct Picker {
    search: Entity<Input>,
    opened: Vec<GroupKind>,
    _changed: Subscription,
}

impl EmulatorView {
    pub(super) fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.take().is_some() {
            cx.notify();
            return;
        }
        self.open_picker_in(window, cx);
    }

    /// Opens the picker without a window at hand (after a selection request):
    /// the search field takes the keyboard when it is drawn.
    pub(super) fn open_picker(&mut self, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            return;
        }
        let search =
            cx.new(|cx| Input::field("Search devices", copy::SEARCH, theme::content(0.4), cx));
        let changed = cx.subscribe(&search, |_, _, _: &Changed, cx| cx.notify());
        self.picker = Some(Picker {
            search,
            opened: Vec::new(),
            _changed: changed,
        });
        self.load_devices(cx);
        cx.notify();
    }

    fn open_picker_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_picker(cx);
        if let Some(picker) = &self.picker {
            let focus = picker.search.focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    /// Lists the devices on a background thread (simctl, adb).
    pub(super) fn load_devices(&mut self, cx: &mut Context<Self>) {
        let hub = self.hub.clone();
        let worktree = self.worktree.clone();
        self.devices_loading = true;
        self.devices_task = Some(cx.spawn(async move |this, cx| {
            let listed = cx
                .background_executor()
                .spawn(async move { hub.list_devices(&worktree, None) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.devices_loading = false;
                match listed {
                    Ok(list) => this.devices = Some(list),
                    Err(_) => {
                        this.devices = Some(DeviceList {
                            devices: Vec::new(),
                            setup: Vec::new(),
                        });
                        this.error = Some(copy::LIST_FAILED.into());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn pick(&mut self, id: String, cx: &mut Context<Self>) {
        self.picker = None;
        let current = self.session.as_ref().map(|s| s.device.0.clone());
        if current.as_deref() == Some(id.as_str())
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.state != socode_emulator::hub_api::SessionState::Disconnected)
        {
            cx.notify();
            return;
        }
        self.attach(Some(id), cx);
    }

    pub(super) fn picker_popover(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let picker = self.picker.as_ref()?;
        let query = picker.search.read(cx).content.to_string();
        let selected = self.session.as_ref().map(|s| s.device.0.clone());
        let devices = self.devices.as_ref().map(|d| d.devices.as_slice());
        let groups = devices
            .map(|d| picker_groups(d, selected.as_deref(), &query, &picker.opened))
            .unwrap_or_default();
        let empty = devices.is_some_and(|d| d.is_empty());
        let mut list = div()
            .id("emulator-picker-list")
            .flex()
            .flex_col()
            .max_h(px(360.))
            .overflow_y_scroll();
        if self.devices_loading && self.devices.is_none() {
            list = list.child(
                div()
                    .px_3()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(content(0.5))
                    .child("Looking for devices\u{2026}"),
            );
        } else if empty {
            let problems: Vec<String> = (self.devices.iter())
                .flat_map(|d| d.setup.iter())
                .filter_map(|s| s.problem.as_ref().map(|p| p.message.clone()))
                .collect();
            let text = if problems.is_empty() {
                copy::NO_DEVICES.to_string()
            } else {
                problems.join(" ")
            };
            list = list.child(
                div()
                    .px_3()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(content(0.5))
                    .child(text),
            );
        } else if groups.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(content(0.5))
                    .child(copy::NO_MATCH),
            );
        }
        for group in groups {
            let kind = group.kind;
            let collapsible = kind != GroupKind::Used;
            list = list.child(
                div()
                    .id(("emulator-picker-group", kind as usize))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .pt_2()
                    .pb_1()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(0.45))
                    .when(collapsible, |d| {
                        d.cursor_pointer()
                            .child(theme::icon(
                                if group.collapsed {
                                    "chevron-right"
                                } else {
                                    "chevron-down-2"
                                },
                                10.,
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(picker) = &mut this.picker {
                                    if let Some(ix) = picker.opened.iter().position(|k| *k == kind)
                                    {
                                        picker.opened.remove(ix);
                                    } else {
                                        picker.opened.push(kind);
                                    }
                                }
                                cx.notify();
                            }))
                    })
                    .child(group.title.clone()),
            );
            if group.collapsed {
                continue;
            }
            for (ix, row) in group.rows.into_iter().enumerate() {
                let id = row.id.clone();
                let enabled = row.enabled;
                list = list.child(
                    div()
                        .id(gpui::ElementId::Name(
                            format!("emulator-picker-row-{}-{ix}", kind as usize).into(),
                        ))
                        .role(gpui::Role::Button)
                        .aria_label(row.name.clone())
                        .mx_1()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(row.selected, |d| d.bg(content(0.08)))
                        .when(enabled, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(content(0.1)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pick(id.clone(), cx);
                                }))
                        })
                        .when(!enabled, |d| d.opacity(0.5))
                        .child(theme::icon("smart-phone", 14.))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(13.))
                                        .text_color(content(0.9))
                                        .child(row.name),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(content(0.45))
                                        .child(row.detail),
                                ),
                        ),
                );
            }
        }
        let search = picker.search.clone();
        Some(
            popover(
                "emulator-device-picker",
                Anchor::Slot(self.picker_anchor.clone()),
            )
            .side(Side::Bottom)
            .width(300.)
            .padding(4.)
            .on_dismiss({
                let view = cx.entity().downgrade();
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.picker = None;
                        cx.notify();
                    });
                }
            })
            .child(
                div()
                    .mx_1()
                    .mt_1()
                    .mb_1()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(content(0.1))
                    .child(search),
            )
            .child(list)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use socode_emulator::contract::{Device, DeviceId, DeviceKind, Platform};

    fn entry(id: &str, name: &str, state: DeviceState, last_used: bool) -> DeviceEntry {
        DeviceEntry {
            device: Device {
                platform: Platform::Ios,
                id: DeviceId::new(id),
                name: name.into(),
                kind: DeviceKind::Simulator,
                state,
                unavailable_reason: (state == DeviceState::Unavailable)
                    .then(|| "runtime missing".into()),
                os_version: Some("iOS 27.2".into()),
                api_level: None,
                runtime_id: None,
                last_used_at: last_used.then(|| "2026-12-19T00:00:00Z".into()),
            },
            attached_here: false,
            attached_elsewhere: 0,
        }
    }

    fn list() -> Vec<DeviceEntry> {
        vec![
            entry("AAAAAAAA-1", "iPhone 18 Pro", DeviceState::Booted, false),
            entry("BBBBBBBB-2", "iPhone 18 Pro", DeviceState::Shutdown, false),
            entry("CCCCCCCC-3", "iPad Air", DeviceState::Shutdown, true),
            entry("DDDDDDDD-4", "iPhone SE", DeviceState::Shutdown, false),
            entry("EEEEEEEE-5", "iPhone 11", DeviceState::Unavailable, false),
        ]
    }

    #[test]
    fn devices_fall_into_used_other_and_unavailable() {
        let groups = picker_groups(&list(), None, "", &[]);
        let titles: Vec<_> = groups.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Used devices",
                "Other devices on this computer (2)",
                "Unavailable runtimes (1)"
            ]
        );
        let used: Vec<_> = groups[0].rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(used, ["AAAAAAAA-1", "CCCCCCCC-3"]);
        assert!(!groups[0].collapsed);
        assert!(groups[1].collapsed && groups[2].collapsed);
        assert!(!groups[2].rows[0].enabled);
        assert_eq!(
            groups[2].rows[0].detail,
            "Runtime unavailable \u{b7} runtime missing"
        );
    }

    #[test]
    fn rows_describe_the_device_and_tell_twins_apart() {
        let groups = picker_groups(&list(), None, "", &[]);
        assert_eq!(
            groups[0].rows[0].detail,
            "iOS 27.2 \u{b7} Running \u{b7} AAAAAAAA"
        );
        assert_eq!(groups[0].rows[1].detail, "iOS 27.2 \u{b7} Stopped");
    }

    #[test]
    fn search_filters_and_opens_every_group() {
        let groups = picker_groups(&list(), None, "iphone 18", &[]);
        assert!(groups.iter().all(|g| !g.collapsed));
        let ids: Vec<_> = groups
            .iter()
            .flat_map(|g| g.rows.iter().map(|r| r.id.as_str()))
            .collect();
        assert_eq!(ids, ["AAAAAAAA-1", "BBBBBBBB-2"]);
        assert!(picker_groups(&list(), None, "pixel", &[]).is_empty());
    }

    #[test]
    fn the_selected_device_is_used_and_marked() {
        let groups = picker_groups(&list(), Some("DDDDDDDD-4"), "", &[GroupKind::Other]);
        let used = &groups[0];
        assert!(used.rows.iter().any(|r| r.id == "DDDDDDDD-4" && r.selected));
        assert!(!groups[1].collapsed);
    }
}
