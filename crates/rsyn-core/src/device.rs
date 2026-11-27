//! Physical device model + enumeration.
//!
//! `enumerate_devices()` scans all present HID interfaces via the SetupAPI
//! (lifted from the validated `tools/hid_probe` code), probes each one with a
//! staged open-access test, resolves the parent USB device instance through
//! the ConfigManager, and groups interfaces into [`Device`]s. Model names and
//! kinds for known Razer PIDs come from [`crate::registry`]; everything else
//! is classified by top-level-collection usage.
//!
//! The function never panics: per-interface failures are contained, and a
//! device that cannot be identified at all is skipped.

use serde::{Deserialize, Serialize};

use crate::registry;

pub const RAZER_VID: u16 = 0x1532;

/// Parent USB instance id, e.g. `USB\VID_1532&PID_0067\00000000001A`.
///
/// Raw input interface paths (`\\?\hid#vid_1532&pid_0067&mi_02#...`) are mapped
/// to this id by trimming to the parent device instance part.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct DeviceId(pub String);

impl DeviceId {
    /// Extracts the PID from an instance id like `USB\VID_1532&PID_0067\...`.
    pub fn pid(&self) -> Option<u16> {
        let s = self.0.to_uppercase();
        let idx = s.find("PID_")?;
        let hex = s.get(idx + 4..idx + 8)?;
        u16::from_str_radix(hex, 16).ok()
    }
}

/// One HID interface (top-level collection) of a device.
#[derive(Clone, Debug)]
pub struct HidInterface {
    /// Windows device interface path — the same string raw input reports.
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    /// USB interface number (MI_xx).
    pub mi: u8,
    pub usage_page: u16,
    pub usage: u16,
    pub product: Option<String>,
    /// An open with write access succeeded during enumeration
    /// (`GENERIC_READ|GENERIC_WRITE`, or `GENERIC_WRITE` alone) — i.e.
    /// `HidD_SetFeature` is possible from user mode. On mouse/keyboard
    /// top-level collections Windows denies the *read* half of a read-write
    /// open; write-only handles are the documented workaround
    /// (docs/RAZER_PROTOCOL.md §10.2), so this flag means "can SET feature
    /// reports", not necessarily "can open for reading".
    pub write_access: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Mouse,
    Keyboard,
    Headset,
    Other,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub id: DeviceId,
    /// Human name, e.g. "Razer Naga Trinity".
    pub name: String,
    pub kind: DeviceKind,
    pub pid: u16,
    pub interfaces: Vec<HidInterface>,
}

/// Probed metadata for one HID interface during enumeration.
///
/// Superset of [`HidInterface`]: the extra fields (`col`, `parent_id`) feed
/// grouping and control-channel selection but are not part
/// of the public contract, so `HidInterface` keeps its documented shape.
#[derive(Clone, Debug)]
pub(crate) struct ProbedInterface {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub mi: u8,
    /// Multi-collection suffix number (`col01` → 1), `None` when the
    /// interface has a single top-level collection.
    pub col: Option<u8>,
    pub usage_page: u16,
    pub usage: u16,
    pub product: Option<String>,
    pub write_access: bool,
    /// Parent (physical device) instance id from the ConfigManager, e.g.
    /// `USB\VID_1532&PID_026C\00000000001A`.
    pub parent_id: Option<String>,
}

/// Scan all HID devices and group them into [`Device`]s.
///
/// Windows: real SetupAPI + HID + ConfigManager scan. Non-Windows: empty.
pub fn enumerate_devices() -> Vec<Device> {
    #[cfg(windows)]
    {
        group_interfaces(crate::hid::probe_all_interfaces())
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Group probed interfaces into devices by parent instance id.
///
/// Grouping key: the ConfigManager parent instance id. When CM resolution
/// fails for an interface (unusual buses), it falls back to a VID:PID key —
/// a degraded mode that merges two identical models plugged into the same
/// machine (documented limitation, flagged in ARCHITECTURE follow-ups).
pub(crate) fn group_interfaces(probed: Vec<ProbedInterface>) -> Vec<Device> {
    // Bucket interfaces by parent key, keeping insertion order.
    let mut buckets: Vec<(String, Vec<ProbedInterface>)> = Vec::new();
    for p in probed {
        // An interface we can neither identify nor attribute is skipped.
        if p.vid == 0 && p.pid == 0 && p.parent_id.is_none() {
            continue;
        }
        let key = p
            .parent_id
            .clone()
            .unwrap_or_else(|| format!("VID_{:04X}&PID_{:04X}", p.vid, p.pid));
        match buckets.iter_mut().find(|(k, _)| *k == key) {
            Some((_, group)) => group.push(p),
            None => buckets.push((key, vec![p])),
        }
    }

    let mut devices = Vec::with_capacity(buckets.len());
    for (key, mut ifs) in buckets {
        // Stable interface order: MI number, then collection number, then path.
        ifs.sort_by(|a, b| {
            (a.mi, a.col.unwrap_or(0), &a.path).cmp(&(b.mi, b.col.unwrap_or(0), &b.path))
        });

        let vid = ifs.iter().map(|i| i.vid).find(|v| *v != 0).unwrap_or(0);
        let pid = ifs.iter().map(|i| i.pid).find(|p| *p != 0).unwrap_or(0);
        let (name, kind) = classify_device(&ifs, vid, pid);

        let interfaces = ifs
            .iter()
            .map(|p| HidInterface {
                path: p.path.clone(),
                vid: p.vid,
                pid: p.pid,
                mi: p.mi,
                usage_page: p.usage_page,
                usage: p.usage,
                product: p.product.clone(),
                write_access: p.write_access,
            })
            .collect();

        devices.push(Device { id: DeviceId(key), name, kind, pid, interfaces });
    }

    // Deterministic output for the UI and tests.
    devices.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.0.cmp(&b.id.0)));
    devices
}

/// Name + kind for a grouped device (registry first, usage heuristic second).
fn classify_device(ifs: &[ProbedInterface], vid: u16, pid: u16) -> (String, DeviceKind) {
    if vid == RAZER_VID {
        if let Some(m) = registry::lookup_model(vid, pid) {
            return (m.name.to_string(), m.kind);
        }
    }

    let ordered: Vec<(u8, u16, u16)> =
        ifs.iter().map(|p| (p.mi, p.usage_page, p.usage)).collect();
    let kind = registry::dominant_kind(&ordered);

    // First meaningful product string (skip empty + Windows' generic
    // "Hid Interface", which several Razer composite interfaces report).
    let product = ifs
        .iter()
        .filter_map(|p| p.product.as_deref())
        .find(|s| !s.is_empty() && !s.eq_ignore_ascii_case("Hid Interface"));

    let name = product.map_or_else(
        || {
            if vid == RAZER_VID {
                format!("Razer Device (PID {pid:04X})")
            } else {
                format!("HID Device ({vid:04X}:{pid:04X})")
            }
        },
        str::to_string,
    );

    (name, kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn iface(path: &str, vid: u16, pid: u16, mi: u8, col: Option<u8>, page: u16, usage: u16, write: bool, parent: &str) -> ProbedInterface {
        ProbedInterface {
            path: path.to_string(),
            vid,
            pid,
            mi,
            col,
            usage_page: page,
            usage,
            product: None,
            write_access: write,
            parent_id: Some(parent.to_string()),
        }
    }

    fn huntsman_like(parent: &str) -> Vec<ProbedInterface> {
        // Layout from docs/HID_PROBE_RESULTS.md (abridged).
        vec![
            iface(r"\\?\hid#vid_1532&pid_026c&mi_00#A\{g}\kbd", RAZER_VID, 0x026C, 0, None, 0x0001, 0x0006, false, parent),
            iface(r"\\?\hid#vid_1532&pid_026c&mi_01&col01#B\{g}\kbd", RAZER_VID, 0x026C, 1, Some(1), 0x0001, 0x0006, false, parent),
            iface(r"\\?\hid#vid_1532&pid_026c&mi_01&col02#B\{g}", RAZER_VID, 0x026C, 1, Some(2), 0x000C, 0x0001, true, parent),
            iface(r"\\?\hid#vid_1532&pid_026c&mi_01&col03#B\{g}", RAZER_VID, 0x026C, 1, Some(3), 0x0001, 0x0080, true, parent),
            iface(r"\\?\hid#vid_1532&pid_026c&mi_02#C\{g}", RAZER_VID, 0x026C, 2, None, 0x0001, 0x0002, false, parent),
            iface(r"\\?\hid#vid_1532&pid_026c&mi_03#D\{g}", RAZER_VID, 0x026C, 3, None, 0x000C, 0x0001, true, parent),
            iface(r"\\?\hid#vid_1532&pid_026c&mi_04&col01#E\{g}", RAZER_VID, 0x026C, 4, Some(1), 0x0059, 0x0001, true, parent),
        ]
    }

    const HV2_PARENT: &str = "USB\\VID_1532&PID_026C\\00000000001A";

    #[test]
    fn groups_huntsman_into_one_keyboard() {
        let devices = group_interfaces(huntsman_like(HV2_PARENT));
        assert_eq!(devices.len(), 1);
        let d = &devices[0];
        assert_eq!(d.id, DeviceId(HV2_PARENT.to_string()));
        assert_eq!(d.name, "Razer Huntsman V2");
        assert_eq!(d.kind, DeviceKind::Keyboard);
        assert_eq!(d.pid, 0x026C);
        assert_eq!(d.interfaces.len(), 7);
        // Interfaces sorted by (mi, col).
        assert_eq!(d.interfaces[0].mi, 0);
        assert!(d.interfaces.iter().any(|i| i.write_access && i.path.contains("mi_03")));
    }

    #[test]
    fn groups_trinity_as_mouse() {
        let parent = "USB\\VID_1532&PID_0067\\00000000001A";
        let trinity = vec![
            iface(r"\\?\hid#vid_1532&pid_0067&mi_00#A\{g}", RAZER_VID, 0x0067, 0, None, 0x0001, 0x0002, false, parent),
            iface(r"\\?\hid#vid_1532&pid_0067&mi_01&col01#B\{g}\kbd", RAZER_VID, 0x0067, 1, Some(1), 0x0001, 0x0006, false, parent),
            iface(r"\\?\hid#vid_1532&pid_0067&mi_01&col02#B\{g}", RAZER_VID, 0x0067, 1, Some(2), 0x000C, 0x0001, true, parent),
            iface(r"\\?\hid#vid_1532&pid_0067&mi_02#C\{g}\kbd", RAZER_VID, 0x0067, 2, None, 0x0001, 0x0006, false, parent),
        ];
        let devices = group_interfaces(trinity);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "Razer Naga Trinity");
        assert_eq!(devices[0].kind, DeviceKind::Mouse);
    }

    #[test]
    fn groups_nari_as_headset_despite_generic_product() {
        let parent = "USB\\VID_1532&PID_051A\\00000000001A";
        let mut nari = vec![
            iface(r"\\?\hid#vid_1532&pid_051a&mi_05&col01#A\{g}", RAZER_VID, 0x051A, 5, Some(1), 0x000C, 0x0001, true, parent),
            iface(r"\\?\hid#vid_1532&pid_051a&mi_05&col02#A\{g}", RAZER_VID, 0x051A, 5, Some(2), 0xFFC0, 0x0001, true, parent),
            iface(r"\\?\hid#vid_1532&pid_051a&mi_05&col03#A\{g}", RAZER_VID, 0x051A, 5, Some(3), 0xFF00, 0x0001, true, parent),
        ];
        // All interfaces carry Windows' generic "Hid Interface" product string.
        for i in &mut nari {
            i.product = Some("Hid Interface".to_string());
        }
        let devices = group_interfaces(nari);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "Razer Nari Ultimate", "registry name wins over junk product");
        assert_eq!(devices[0].kind, DeviceKind::Headset);
    }

    #[test]
    fn two_physical_devices_with_same_pid_stay_separate() {
        let a = huntsman_like("USB\\VID_1532&PID_026C\\SERIAL1");
        let mut b = huntsman_like("USB\\VID_1532&PID_026C\\SERIAL2");
        let mut all = a;
        all.append(&mut b);
        let devices = group_interfaces(all);
        assert_eq!(devices.len(), 2);
        assert!(devices.iter().all(|d| d.interfaces.len() == 7));
    }

    #[test]
    fn fallback_grouping_by_vidpid_when_cm_fails() {
        let mut ifs = huntsman_like(HV2_PARENT);
        for i in &mut ifs {
            i.parent_id = None;
        }
        let devices = group_interfaces(ifs);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, DeviceId("VID_1532&PID_026C".to_string()));
    }

    #[test]
    fn non_razer_named_from_product_string() {
        let parent = "USB\\VID_2F4C&PID_1018\\X";
        let colorful = vec![
            iface(r"\\?\hid#vid_2f4c&pid_1018&mi_00#A\{g}", 0x2F4C, 0x1018, 0, None, 0x0001, 0x0006, false, parent),
            iface(r"\\?\hid#vid_2f4c&pid_1018&mi_01#B\{g}", 0x2F4C, 0x1018, 1, None, 0xFF00, 0x0001, true, parent),
            iface(r"\\?\hid#vid_2f4c&pid_1018&mi_02#C\{g}", 0x2F4C, 0x1018, 2, None, 0xFF01, 0x0001, true, parent),
        ];
        let devices = group_interfaces(colorful);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].kind, DeviceKind::Keyboard, "MI_00 keyboard collection wins");
        assert_eq!(devices[0].id, DeviceId(parent.to_string()));
    }

    #[test]
    fn non_razer_vendor_only_is_other_with_fallback_name() {
        let parent = "USB\\VID_2B89&PID_5854\\Y";
        let ugreen = vec![iface(r"\\?\hid#vid_2b89&pid_5854&mi_04#A\{g}", 0x2B89, 0x5854, 4, None, 0xFF00, 0x0001, true, parent)];
        let devices = group_interfaces(ugreen);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].kind, DeviceKind::Other);
        assert_eq!(devices[0].name, "HID Device (2B89:5854)");
    }

    #[test]
    fn unknown_razer_pid_uses_product_or_generic_name() {
        let parent = "USB\\VID_1532&PID_0237\\Z";
        let mut ifs = vec![iface(r"\\?\hid#vid_1532&pid_0237&mi_01#A\{g}", RAZER_VID, 0x0237, 1, None, 0xFF00, 0x0001, true, parent)];
        let devices = group_interfaces(ifs.clone());
        assert_eq!(devices[0].name, "Razer Device (PID 0237)");

        for i in &mut ifs {
            i.product = Some("Razer BlackWidow".to_string());
        }
        let devices = group_interfaces(ifs);
        assert_eq!(devices[0].name, "Razer BlackWidow");
    }

    #[test]
    fn unidentifiable_interface_is_skipped_never_panics() {
        let garbage = vec![ProbedInterface {
            path: "".to_string(),
            vid: 0,
            pid: 0,
            mi: 0,
            col: None,
            usage_page: 0,
            usage: 0,
            product: None,
            write_access: false,
            parent_id: None,
        }];
        assert!(group_interfaces(garbage).is_empty());

        // Empty input, empty output.
        assert!(group_interfaces(Vec::new()).is_empty());
    }

    #[test]
    fn devices_sorted_deterministically() {
        let mut all = huntsman_like(HV2_PARENT);
        let trinity = iface(r"\\?\hid#vid_1532&pid_0067&mi_00#A\{g}", RAZER_VID, 0x0067, 0, None, 0x0001, 0x0002, false, "USB\\VID_1532&PID_0067\\B");
        all.push(trinity);
        let devices = group_interfaces(all);
        let names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }

    #[test]
    fn device_id_pid_parse() {
        let id = DeviceId("USB\\VID_1532&PID_0067\\00000000001A".into());
        assert_eq!(id.pid(), Some(0x0067));
        let hid = DeviceId(r"\\?\hid#vid_1532&pid_026c&mi_02#8&1a047f58&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}".into());
        assert_eq!(hid.pid(), Some(0x026C));
        assert_eq!(DeviceId("USB\\VID_1532".into()).pid(), None);
    }
}

/// Live enumeration of the real devices plugged into this machine.
#[cfg(test)]
#[cfg(windows)]
mod live_tests {
    use super::*;

    /// GET-only / metadata-only: opens interfaces, reads caps, never writes.
    /// Run: `cargo test -p rsyn-core -- --ignored --nocapture live_enumerate`
    #[test]
    #[ignore = "live hardware test (metadata-only): cargo test -p rsyn-core -- --ignored --nocapture live_"]
    fn live_enumerate_print() {
        let devices = enumerate_devices();
        println!("enumerate_devices() found {} device(s):", devices.len());
        for d in &devices {
            println!("\n  {}  [{:?}]  pid 0x{:04X}", d.name, d.kind, d.pid);
            println!("    id: {}", d.id.0);
            for i in &d.interfaces {
                println!(
                    "      MI_{:02X}{} page 0x{:04X} usage 0x{:04X} write={} product={:?}",
                    i.mi,
                    i.path.rfind("&col").map(|_| " (col)").unwrap_or(""),
                    i.usage_page,
                    i.usage,
                    i.write_access,
                    i.product
                );
            }
        }
        assert!(!devices.is_empty(), "this machine always has HID devices");
    }
}
