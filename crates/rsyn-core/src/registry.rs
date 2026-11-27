//! Razer PID registry + HID usage-based device classification.
//!
//! The PID map comes from `docs/RAZER_PROTOCOL.md` §2 (OpenRazer headers) and
//! was verified live against the plugged-in hardware in
//! `docs/HID_PROBE_RESULTS.md`. Nari family sibling PIDs (0x051B-0x051D) come
//! from NARI-PR razernari_driver.h:12-15 and share the same 64-byte protocol.

use crate::device::{DeviceKind, RAZER_VID};

/// Known-model info (name + kind) for the PID registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    pub name: &'static str,
    pub kind: DeviceKind,
}

/// Razer Huntsman V2 (OpenRazer `USB_DEVICE_ID_RAZER_HUNTSMAN_V2`).
pub const PID_HUNTSMAN_V2: u16 = 0x026C;
/// Razer Naga Trinity (OpenRazer `USB_DEVICE_ID_RAZER_NAGA_TRINITY`).
pub const PID_NAGA_TRINITY: u16 = 0x0067;
/// Razer Nari Ultimate Wireless (NARI-PR; haptics).
pub const PID_NARI_ULTIMATE: u16 = 0x051A;
/// Razer Nari Ultimate Wired (NARI-PR; haptics).
pub const PID_NARI_ULTIMATE_WIRED: u16 = 0x051B;
/// Razer Nari Wireless (NARI-PR; no haptics).
pub const PID_NARI: u16 = 0x051C;
/// Razer Nari Wired (NARI-PR; no haptics).
pub const PID_NARI_WIRED: u16 = 0x051D;
/// Razer Viper Mini (OpenRazer `USB_DEVICE_ID_RAZER_VIPER_MINI`); verified
/// live 2026-11-24 — protocol-25 mouse on the classic 91-byte channel
/// (docs/VM_FAKE_DEVICE_FINDINGS.md).
pub const PID_VIPER_MINI: u16 = 0x008A;

/// PIDs this project's devices have been verified against live.
const MODELS: &[(u16, ModelInfo)] = &[
    (
        PID_HUNTSMAN_V2,
        ModelInfo { name: "Razer Huntsman V2", kind: DeviceKind::Keyboard },
    ),
    (
        PID_NAGA_TRINITY,
        ModelInfo { name: "Razer Naga Trinity", kind: DeviceKind::Mouse },
    ),
    (
        PID_NARI_ULTIMATE,
        ModelInfo { name: "Razer Nari Ultimate", kind: DeviceKind::Headset },
    ),
    (
        PID_NARI_ULTIMATE_WIRED,
        ModelInfo { name: "Razer Nari Ultimate (Wired)", kind: DeviceKind::Headset },
    ),
    (PID_NARI, ModelInfo { name: "Razer Nari", kind: DeviceKind::Headset }),
    (PID_NARI_WIRED, ModelInfo { name: "Razer Nari (Wired)", kind: DeviceKind::Headset }),
    (
        PID_VIPER_MINI,
        ModelInfo { name: "Razer Viper Mini", kind: DeviceKind::Mouse },
    ),
];

/// Registry lookup for known Razer models.
pub fn lookup_model(vid: u16, pid: u16) -> Option<ModelInfo> {
    if vid != RAZER_VID {
        return None;
    }
    MODELS.iter().find(|(p, _)| *p == pid).map(|(_, m)| *m)
}

/// Which vendor-protocol family drives a given device.
///
/// `GenericChroma` covers unknown Razer PIDs whose classic 91-byte control
/// channel is writable from user mode — only firmware/serial queries are
/// claimed for those (see [`crate::razer::GenericChroma90`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolFamily {
    /// Classic 90-byte Chroma protocol on a keyboard (Huntsman V2 command set).
    HuntsmanV2,
    /// Classic 90-byte Chroma protocol on a mouse (Trinity command set).
    NagaTrinity,
    /// Classic 90-byte Chroma protocol mouse without on-board profiles
    /// (Viper Mini: DPI/polling/brightness only).
    ViperMini,
    /// 64-byte report-ID-0xFF CRC-less protocol (Nari family).
    NariUltimate,
    /// Unknown Razer PID — try the classic 90-byte channel, query-only surface.
    GenericChroma,
}

pub fn protocol_family(vid: u16, pid: u16) -> Option<ProtocolFamily> {
    if vid != RAZER_VID {
        return None;
    }
    Some(match pid {
        PID_HUNTSMAN_V2 => ProtocolFamily::HuntsmanV2,
        PID_NAGA_TRINITY => ProtocolFamily::NagaTrinity,
        PID_VIPER_MINI => ProtocolFamily::ViperMini,
        PID_NARI_ULTIMATE | PID_NARI_ULTIMATE_WIRED | PID_NARI | PID_NARI_WIRED => {
            ProtocolFamily::NariUltimate
        }
        _ => ProtocolFamily::GenericChroma,
    })
}

/// Nari Ultimate family members with the haptics engine (§8.6).
pub fn nari_has_haptics(pid: u16) -> bool {
    matches!(pid, PID_NARI_ULTIMATE | PID_NARI_ULTIMATE_WIRED)
}

/// Device kind implied by a single top-level collection usage.
///
/// Windows hard-blocks user-mode opens of keyboard (usage 0x06) and mouse
/// (usage 0x02) collections, but their *metadata* is still readable, so this
/// classification works for every interface (docs/HID_PROBE_RESULTS.md).
pub fn kind_for_usage(usage_page: u16, usage: u16) -> Option<DeviceKind> {
    match (usage_page, usage) {
        (0x01, 0x02) => Some(DeviceKind::Mouse),
        (0x01, 0x06) => Some(DeviceKind::Keyboard),
        _ => None,
    }
}

/// Dominant [`DeviceKind`] across a device's interfaces.
///
/// `ordered` must be the device's interfaces in stable interface order
/// (MI, then collection) as `(mi, usage_page, usage)` tuples. The *first*
/// keyboard/mouse collection on the lowest USB interface wins: interface 0 is
/// the primary function of a composite device (mouse for the Trinity,
/// keyboard for the Huntsman V2 — both verified by HID_PROBE_RESULTS.md).
///
/// Registry-known PIDs bypass this heuristic entirely.
pub fn dominant_kind(ordered: &[(u8, u16, u16)]) -> DeviceKind {
    for &(_, page, usage) in ordered {
        if let Some(kind) = kind_for_usage(page, usage) {
            return kind;
        }
    }
    DeviceKind::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_lookups() {
        let m = lookup_model(RAZER_VID, PID_HUNTSMAN_V2).unwrap();
        assert_eq!(m.name, "Razer Huntsman V2");
        assert_eq!(m.kind, DeviceKind::Keyboard);

        let m = lookup_model(RAZER_VID, PID_NAGA_TRINITY).unwrap();
        assert_eq!(m.name, "Razer Naga Trinity");
        assert_eq!(m.kind, DeviceKind::Mouse);

        let m = lookup_model(RAZER_VID, PID_NARI_ULTIMATE).unwrap();
        assert_eq!(m.name, "Razer Nari Ultimate");
        assert_eq!(m.kind, DeviceKind::Headset);

        // Sibling Nari PIDs from NARI-PR.
        assert!(lookup_model(RAZER_VID, 0x051C).is_some());

        assert!(lookup_model(RAZER_VID, 0x1234).is_none());
        assert!(lookup_model(0x2F4C, PID_HUNTSMAN_V2).is_none());
    }

    #[test]
    fn protocol_families() {
        assert_eq!(
            protocol_family(RAZER_VID, PID_HUNTSMAN_V2),
            Some(ProtocolFamily::HuntsmanV2)
        );
        assert_eq!(
            protocol_family(RAZER_VID, PID_NAGA_TRINITY),
            Some(ProtocolFamily::NagaTrinity)
        );
        assert_eq!(
            protocol_family(RAZER_VID, PID_NARI_ULTIMATE),
            Some(ProtocolFamily::NariUltimate)
        );
        assert_eq!(
            protocol_family(RAZER_VID, 0x0237),
            Some(ProtocolFamily::GenericChroma)
        );
        assert_eq!(protocol_family(0x2F4C, 0x1018), None);
    }

    #[test]
    fn haptics_pids() {
        assert!(nari_has_haptics(PID_NARI_ULTIMATE));
        assert!(nari_has_haptics(PID_NARI_ULTIMATE_WIRED));
        assert!(!nari_has_haptics(PID_NARI));
        assert!(!nari_has_haptics(PID_HUNTSMAN_V2));
    }

    #[test]
    fn dominant_kind_first_lowest_interface_wins() {
        // Huntsman V2 layout (probe): MI_00 keyboard TLC, MI_02 mouse TLC.
        let huntsman = [(0u8, 0x0001, 0x0006), (2, 0x0001, 0x0002)];
        assert_eq!(dominant_kind(&huntsman), DeviceKind::Keyboard);

        // Trinity layout (probe): MI_00 mouse TLC, MI_02 keyboard TLC.
        let trinity = [(0u8, 0x0001, 0x0002), (2, 0x0001, 0x0006)];
        assert_eq!(dominant_kind(&trinity), DeviceKind::Mouse);

        // Vendor-only device (UGREEN hub): no keyboard/mouse collection.
        let vendor_only = [(4u8, 0xFF00, 0x0001)];
        assert_eq!(dominant_kind(&vendor_only), DeviceKind::Other);
    }
}
