//! Snapshot and `razer-usbip-emu` profile JSON schemas + pure helpers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const RAZER_VID: u16 = 0x1532;
pub const SNAPSHOT_FORMAT: &str = "rsyn-snapshot/v1";

/// Exact `profiles/<pid>.json` schema consumed by `razer-usbip-emu/usbip_emu.py`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbProfile {
    pub vid: u16,
    pub pid: u16,
    pub instance_id: String,
    pub speed: Option<u8>,
    pub device: String,
    pub config: String,
    pub strings: BTreeMap<String, Option<String>>,
    pub bos: Option<String>,
    pub hid_report_descriptors: BTreeMap<String, String>,
    pub note: String,
}

/// Exact `profiles/<pid>.razer.json` schema consumed by `razer-usbip-emu/usbip_emu.py`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RazerCache {
    #[serde(default)]
    pub razer: BTreeMap<String, String>,
    #[serde(default)]
    pub feature: BTreeMap<String, String>,
    #[serde(default)]
    pub nari: BTreeMap<String, String>,
}

/// Self-contained downloadable snapshot file (`<pid>.snapshot.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSnapshot {
    pub format: String,
    pub captured_at_unix: u64,
    pub product_name: Option<String>,
    pub usb: UsbProfile,
    pub vendor: RazerCache,
}

/// Lowercase hex encoding matching Python's `bytes.hex()`.
pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

pub fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    let clean = s.trim();
    if clean.len() % 2 != 0 {
        return Err(format!("odd hex length ({})", clean.len()));
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    for i in (0..clean.len()).step_by(2) {
        let byte = u8::from_str_radix(&clean[i..i + 2], 16)
            .map_err(|_| format!("invalid hex byte at offset {i}"))?;
        out.push(byte);
    }
    Ok(out)
}

/// Exact `capture_known.py` / `usbip_emu.py` cache key:
/// `"{cls:02x}:{cmd:02x}:{size:02x}:{trimmed_args_hex}"`.
pub fn razer_cache_key(pkt: &[u8; 90]) -> String {
    let mut end = 88;
    while end > 8 && pkt[end - 1] == 0 {
        end -= 1;
    }
    format!(
        "{:02x}:{:02x}:{:02x}:{}",
        pkt[6],
        pkt[7],
        pkt[5],
        hex_encode(&pkt[8..end])
    )
}

/// Parse `&colNN` hex index from a Windows HID interface path (0 if absent).
pub fn parse_col_index(path: &str) -> u32 {
    let lower = path.to_ascii_lowercase();
    if let Some(pos) = lower.find("&col") {
        let rest = &lower[pos + 4..];
        let hex_part: String = rest.chars().take(2).collect();
        if hex_part.len() == 2 {
            if let Ok(v) = u32::from_str_radix(&hex_part, 16) {
                return v;
            }
        }
    }
    0
}

/// Decode a raw USB string descriptor (`[bLength, 0x03, UTF-16LE...]`).
pub fn decode_usb_string_descriptor(hex_str: &str) -> Option<String> {
    let raw = hex_decode(hex_str).ok()?;
    if raw.len() < 2 || raw[1] != 0x03 {
        return None;
    }
    let body_len = (raw[0] as usize).min(raw.len());
    if body_len < 2 {
        return Some(String::new());
    }
    let u16s: Vec<u16> = raw[2..body_len]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16(&u16s).ok()
}

/// Encode a UTF-8 string into a USB string descriptor hex string.
pub fn encode_usb_string_descriptor(s: &str) -> String {
    let utf16: Vec<u16> = s.encode_utf16().collect();
    let total_len = (2 + utf16.len() * 2).min(254) as u8;
    let mut raw = Vec::with_capacity(total_len as usize);
    raw.push(total_len);
    raw.push(0x03);
    for code_unit in utf16.into_iter().take(126) {
        raw.extend_from_slice(&code_unit.to_le_bytes());
    }
    hex_encode(&raw)
}

/// Blank device serial numbers in both the USB string descriptor (`iSerialNumber`)
/// and any cached `00:82` / Nari dock-serial vendor replies before sharing.
pub fn redact_serial(usb: &mut UsbProfile, vendor: &mut RazerCache) {
    if let Ok(dev_bytes) = hex_decode(&usb.device) {
        if dev_bytes.len() >= 17 && dev_bytes[16] != 0 {
            let key = dev_bytes[16].to_string();
            if usb.strings.contains_key(&key) {
                usb.strings
                    .insert(key, Some(encode_usb_string_descriptor("REDACTED")));
            }
        }
    }
    if let Some(pos) = usb.instance_id.rfind('\\') {
        let prefix = &usb.instance_id[..=pos];
        usb.instance_id = format!("{prefix}REDACTED");
    }

    // Blank 00:82 GET_SERIAL response args (bytes 8..30) and recompute CRC.
    for (k, v) in vendor.razer.iter_mut() {
        if k.starts_with("00:82:") {
            if let Ok(mut pkt) = hex_decode(v) {
                if pkt.len() == 90 {
                    for b in &mut pkt[8..30] {
                        *b = 0;
                    }
                    pkt[8..16].copy_from_slice(b"REDACTED");
                    pkt[88] = xor_crc(&pkt);
                    *v = hex_encode(&pkt);
                }
            }
        }
    }
    vendor.nari.remove("fd040000058160c010");
}

fn xor_crc(pkt: &[u8]) -> u8 {
    pkt[2..88].iter().fold(0u8, |acc, &b| acc ^ b)
}

/// Extract `<pid>.json` and `<pid>.razer.json` matching `razer-usbip-emu/profiles/`.
pub fn unpack_snapshot(
    snapshot: &DeviceSnapshot,
    out_dir: &Path,
) -> Result<(PathBuf, PathBuf), String> {
    std::fs::create_dir_all(out_dir)
        .map_err(|e| format!("create directory {}: {e}", out_dir.display()))?;
    let stem = format!("{:04x}", snapshot.usb.pid);
    let usb_path = out_dir.join(format!("{stem}.json"));
    let razer_path = out_dir.join(format!("{stem}.razer.json"));

    let usb_json = serde_json::to_string_pretty(&snapshot.usb)
        .map_err(|e| format!("serialize usb profile: {e}"))?;
    let razer_json = serde_json::to_string_pretty(&snapshot.vendor)
        .map_err(|e| format!("serialize razer cache: {e}"))?;

    std::fs::write(&usb_path, usb_json)
        .map_err(|e| format!("write {}: {e}", usb_path.display()))?;
    std::fs::write(&razer_path, razer_json)
        .map_err(|e| format!("write {}: {e}", razer_path.display()))?;
    Ok((usb_path, razer_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn razer_cache_key_matches_capture_known() {
        let mut pkt = [0u8; 90];
        pkt[5] = 0x02;
        pkt[6] = 0x00;
        pkt[7] = 0x81;
        assert_eq!(razer_cache_key(&pkt), "00:81:02:");

        pkt[5] = 0x03;
        pkt[6] = 0x0F;
        pkt[7] = 0x84;
        pkt[8] = 0x01;
        pkt[9] = 0x05;
        assert_eq!(razer_cache_key(&pkt), "0f:84:03:0105");

        // Zero args get trimmed cleanly
        pkt[5] = 0x0C;
        pkt[6] = 0x0F;
        pkt[7] = 0x82;
        pkt[8] = 0x01;
        pkt[9] = 0x00;
        assert_eq!(razer_cache_key(&pkt), "0f:82:0c:01");
    }

    #[test]
    fn col_index_parses_case_insensitively() {
        assert_eq!(
            parse_col_index(r"\\?\hid#vid_1532&pid_026c&mi_01&col03#7&1234#"),
            3
        );
        assert_eq!(
            parse_col_index(r"\\?\hid#vid_1532&pid_026c&mi_01&Col0A#7&1234#"),
            10
        );
        assert_eq!(
            parse_col_index(r"\\?\hid#vid_1532&pid_0067&mi_00#7&1234#"),
            0
        );
    }

    #[test]
    fn serial_redaction_clears_usb_and_razer_serials() {
        let mut dev = vec![0u8; 18];
        dev[16] = 3;
        let mut strings = BTreeMap::new();
        strings.insert("3".into(), Some(encode_usb_string_descriptor("PM2038H077")));

        let mut usb = UsbProfile {
            vid: 0x1532,
            pid: 0x0067,
            instance_id: r"USB\VID_1532&PID_0067\00000000001A".into(),
            speed: Some(1),
            device: hex_encode(&dev),
            config: String::new(),
            strings,
            bos: None,
            hid_report_descriptors: BTreeMap::new(),
            note: "test".into(),
        };
        let mut razer = BTreeMap::new();
        let mut serial_reply = vec![0u8; 90];
        serial_reply[0] = 2;
        serial_reply[5] = 0x16;
        serial_reply[7] = 0x82;
        serial_reply[8..18].copy_from_slice(b"PM2038H077");
        serial_reply[88] = xor_crc(&serial_reply);
        razer.insert("00:82:16:".into(), hex_encode(&serial_reply));

        let mut vendor = RazerCache { razer, feature: BTreeMap::new(), nari: BTreeMap::new() };
        redact_serial(&mut usb, &mut vendor);

        assert_eq!(
            decode_usb_string_descriptor(usb.strings.get("3").unwrap().as_ref().unwrap()).as_deref(),
            Some("REDACTED")
        );
        assert!(usb.instance_id.ends_with("\\REDACTED"));
        let redacted_reply = hex_decode(vendor.razer.get("00:82:16:").unwrap()).unwrap();
        assert_eq!(&redacted_reply[8..16], b"REDACTED");
        assert_eq!(redacted_reply[88], xor_crc(&redacted_reply));
    }

    #[test]
    fn snapshot_roundtrip_and_unpack_in_tmp() {
        let dir = std::env::temp_dir().join(format!(
            "rsyn_snap_unit_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let snap = DeviceSnapshot {
            format: SNAPSHOT_FORMAT.into(),
            captured_at_unix: 12345,
            product_name: Some("Razer Naga Trinity".into()),
            usb: UsbProfile {
                vid: 0x1532,
                pid: 0x0067,
                instance_id: r"USB\VID_1532&PID_0067\00000000001A".into(),
                speed: Some(1),
                device: "1201".into(),
                config: "0902".into(),
                strings: BTreeMap::new(),
                bos: None,
                hid_report_descriptors: BTreeMap::new(),
                note: "test".into(),
            },
            vendor: RazerCache::default(),
        };

        let json = serde_json::to_string_pretty(&snap).unwrap();
        let parsed: DeviceSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, snap);

        let (usb_p, razer_p) = unpack_snapshot(&parsed, &dir).unwrap();
        assert!(usb_p.exists());
        assert!(razer_p.exists());
        let usb_back: UsbProfile = serde_json::from_str(&std::fs::read_to_string(&usb_p).unwrap()).unwrap();
        assert_eq!(usb_back, snap.usb);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
