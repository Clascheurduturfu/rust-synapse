//! Strictly read-only Razer 90-byte and Nari 64-byte vendor GET probe.
//!
//! Enforces the same hardware safety contract as `razer_hw.py` & `capture_known.py`:
//! - 90-byte Razer protocol: ONLY `cmd & 0x80 != 0` (GET bit set) is ever permitted.
//! - 64-byte Nari protocol (rid 0xFF): ONLY `0xFD` GETs and the two EEPROM read-pointer
//!   setup commands (`FF 04 00 {00|F1} {02|0C}`) are permitted.
//! - Never sends `0x02/0x8C` single-button GET or any `SET` command.

use std::time::Duration;

use rsyn_core::frame::chroma_crc;

use crate::schema::{RazerCache, hex_encode, razer_cache_key};

/// Standard read-only GET table matching `capture_known.py` + safe class 0x05/0x06 reads.
const KNOWN_RAZER_GETS: &[(u8, u8, u8, &[u8])] = &[
    (0x00, 0x81, 0x02, b""),         // firmware version
    (0x00, 0x82, 0x16, b""),         // serial
    (0x00, 0x83, 0x02, b""),         // protocol version
    (0x00, 0x84, 0x02, b""),         // device mode
    (0x00, 0x85, 0x01, b""),         // polling rate (v1)
    (0x00, 0x86, 0x03, b""),         // edition / keyboard layout
    (0x00, 0x87, 0x04, b""),         // extended firmware version
    (0x00, 0xC0, 0x01, b""),         // high-speed polling rate (v2)
    (0x04, 0x85, 0x07, b"\x00"),     // active DPI (nostore)
    (0x04, 0x85, 0x07, b"\x01"),     // active DPI (varstore)
    (0x04, 0x86, 0x26, b"\x01"),     // DPI stages
    (0x03, 0x84, 0x03, b"\x01\x05"), // brightness backlight (legacy)
    (0x0F, 0x80, 0x50, b""),         // region id list
    (0x0F, 0x84, 0x03, b"\x01\x00"), // brightness zone 0
    (0x0F, 0x84, 0x03, b"\x01\x01"), // brightness scroll
    (0x0F, 0x84, 0x03, b"\x01\x04"), // brightness logo
    (0x0F, 0x84, 0x03, b"\x01\x05"), // brightness backlight
    (0x0F, 0x82, 0x0C, b"\x01\x00"), // effect zone 0
    (0x0F, 0x82, 0x0C, b"\x01\x04"), // effect logo
    (0x0F, 0x82, 0x0C, b"\x01\x05"), // effect backlight
    (0x05, 0x81, 0x06, b""),         // OBM profile id list
    (0x05, 0x84, 0x01, b""),         // OBM active profile id
    (0x06, 0x8E, 0x0E, b""),         // OBM macro storage info
];

pub fn build_razer_get(cls: u8, cmd: u8, size: u8, args: &[u8], tid: u8) -> Result<[u8; 90], String> {
    if cmd & 0x80 == 0 {
        return Err(format!("refusing non-GET command {cls:02X}:{cmd:02X}"));
    }
    let mut pkt = [0u8; 90];
    pkt[1] = tid;
    pkt[5] = size;
    pkt[6] = cls;
    pkt[7] = cmd;
    let copy_len = args.len().min(80);
    pkt[8..8 + copy_len].copy_from_slice(&args[..copy_len]);
    pkt[88] = chroma_crc(&pkt);
    Ok(pkt)
}

#[cfg(windows)]
mod win_probe {
    use super::*;

    fn find_feature_channel(
        api: &hidapi::HidApi,
        vid: u16,
        pid: u16,
        report_id: u8,
        payload_len: usize,
    ) -> Option<(i32, hidapi::HidDevice)> {
        let mut cands: Vec<_> = api
            .device_list()
            .filter(|d| d.vendor_id() == vid && d.product_id() == pid)
            .collect();
        cands.sort_by_key(|d| d.interface_number());

        for info in cands {
            let Ok(dev) = api.open_path(info.path()) else {
                continue;
            };
            let mut probe = vec![0u8; payload_len + 1];
            probe[0] = report_id;
            if dev.get_feature_report(&mut probe).is_ok() {
                return Some((info.interface_number(), dev));
            }
        }
        None
    }

    fn query_razer_ro(dev: &hidapi::HidDevice, pkt: &[u8; 90]) -> Result<[u8; 90], String> {
        if pkt[7] & 0x80 == 0 {
            return Err(format!("refusing non-GET command {:02x}:{:02x}", pkt[6], pkt[7]));
        }
        let mut out = [0u8; 91];
        out[0] = 0x00;
        out[1..].copy_from_slice(pkt);

        let mut last = [0u8; 90];
        for attempt in 0..6u64 {
            dev.send_feature_report(&out)
                .map_err(|e| format!("send_feature_report: {e}"))?;
            std::thread::sleep(Duration::from_millis(10 * (attempt + 1)));
            let mut resp = [0u8; 91];
            resp[0] = 0x00;
            let n = dev
                .get_feature_report(&mut resp)
                .map_err(|e| format!("get_feature_report: {e}"))?;
            if n == 91 {
                last.copy_from_slice(&resp[1..91]);
            } else if n >= 90 {
                last.copy_from_slice(&resp[..90]);
            }
            if last[0] != 0x01 {
                return Ok(last);
            }
        }
        Ok(last)
    }

    fn build_nari_pkt(cmd: &[u8]) -> [u8; 64] {
        let mut pkt = [0u8; 64];
        pkt[0] = 0xFF;
        pkt[1] = (cmd.len() + 1) as u8;
        pkt[2] = 0x00;
        let n = cmd.len().min(61);
        pkt[3..3 + n].copy_from_slice(&cmd[..n]);
        pkt
    }

    fn is_readonly_nari(pkt: &[u8; 64]) -> bool {
        if pkt[0] != 0xFF {
            return false;
        }
        let is_get = pkt[3] == 0xFD;
        let is_eeprom_ptr = pkt[3] == 0xFF
            && pkt[4] == 0x04
            && matches!(pkt[6], 0x00 | 0xF1)
            && matches!(pkt[7], 0x02 | 0x0C);
        is_get || is_eeprom_ptr
    }

    fn query_nari_ro(dev: &hidapi::HidDevice, pkt: &[u8; 64]) -> Result<[u8; 64], String> {
        if !is_readonly_nari(pkt) {
            return Err("refusing non-readonly Nari command".into());
        }
        dev.send_feature_report(pkt)
            .map_err(|e| format!("nari send_feature_report: {e}"))?;
        let mut last = [0u8; 64];
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(15));
            let mut resp = [0u8; 64];
            resp[0] = 0xFF;
            let n = dev
                .get_feature_report(&mut resp)
                .map_err(|e| format!("nari get_feature_report: {e}"))?;
            if n == 64 {
                last.copy_from_slice(&resp);
                if last[2] == 0x05 && last[3] == 0xFE {
                    return Ok(last);
                }
            }
        }
        Ok(last)
    }

    pub fn probe_vendor_readonly(vid: u16, pid: u16) -> Result<RazerCache, String> {
        let api = hidapi::HidApi::new().map_err(|e| format!("HidApi init failed: {e}"))?;
        let mut cache = RazerCache::default();

        if let Some((_mi, dev)) = find_feature_channel(&api, vid, pid, 0x00, 90) {
            for (idx, &(cls, cmd, size, args)) in KNOWN_RAZER_GETS.iter().enumerate() {
                let tid = ((idx as u8) % 31) + 1;
                let pkt = build_razer_get(cls, cmd, size, args, tid)?;
                if let Ok(resp) = query_razer_ro(&dev, &pkt) {
                    if resp[0] != 0x01 {
                        cache.razer.insert(razer_cache_key(&pkt), hex_encode(&resp));
                    }
                }
            }
        }

        if let Some((_mi, dev)) = find_feature_channel(&api, vid, pid, 0xFF, 63) {
            let nari_seqs: &[&[&[u8]]] = &[
                &[&[253, 4, 7, 0, 5, 2, 5, 0, 0]],
                &[&[253, 4, 0, 0, 5, 129, 170, 198, 1]],
                &[
                    &[255, 4, 0, 0, 12, 0, 46, 196, 0, 127, 0, 0, 96, 192, 16, 0],
                    &[255, 4, 0, 0, 2, 132],
                    &[253, 4, 0, 0, 5, 129, 96, 192, 16],
                ],
                &[
                    &[255, 4, 0, 0, 12, 0, 46, 196, 16, 127, 0, 0, 96, 192, 1, 0],
                    &[255, 4, 0, 0, 2, 132],
                    &[253, 4, 0, 0, 5, 129, 96, 192, 1],
                ],
            ];
            for seq in nari_seqs {
                let mut reply = [0u8; 64];
                let mut ok = true;
                for cmd in *seq {
                    match query_nari_ro(&dev, &build_nari_pkt(cmd)) {
                        Ok(r) => reply = r,
                        Err(_) => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok && reply[2] == 0x05 {
                    let key = hex_encode(seq[seq.len() - 1]);
                    cache.nari.insert(key, hex_encode(&reply));
                }
            }
        }

        Ok(cache)
    }
}

#[cfg(not(windows))]
mod win_probe {
    use super::*;

    pub fn probe_vendor_readonly(_vid: u16, _pid: u16) -> Result<RazerCache, String> {
        Ok(RazerCache::default())
    }
}

pub use win_probe::probe_vendor_readonly;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_razer_get_rejects_set_commands() {
        assert!(build_razer_get(0x02, 0x0C, 0x0A, b"", 1).is_err());
        assert!(build_razer_get(0x05, 0x08, 0x05, b"", 1).is_err());
        let ok = build_razer_get(0x00, 0x81, 0x02, b"", 0x1F).unwrap();
        assert_eq!(ok[5], 0x02);
        assert_eq!(ok[6], 0x00);
        assert_eq!(ok[7], 0x81);
        assert_eq!(ok[88], chroma_crc(&ok));
    }
}
