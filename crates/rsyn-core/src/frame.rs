//! Byte-level framing for the Razer vendor protocols
//! (`docs/RAZER_PROTOCOL.md` §3-§8 — every constant is cited there).
//!
//! Two frame families:
//!
//! | Family | Report ID | Buffer size | CRC |
//! |---|---|---|---|
//! | Chroma (keyboards/mice, §4-§7) | none → Windows ID `0x00` | 91 B (90 + ID byte) | XOR of payload bytes 2..=87 (§5) |
//! | Nari (headsets, §8) | `0xFF` (included in the 64 B) | 64 B | none |
//!
//! Everything here is pure byte construction — no hardware access — so SET
//! builders can be unit-tested freely. Live SETs are only issued through
//! explicit user actions in the app layer, never during enumeration/open.

pub const CHROMA_FRAME_LEN: usize = 90;
/// 90-byte frame + Windows report-ID byte (`0x00`): the buffer size for
/// `HidD_SetFeature` / `HidD_GetFeature` on the classic control channel (§3.1).
pub const CHROMA_REPORT_LEN: usize = 91;
/// Nari frames are 64 bytes *including* the `0xFF` report ID (§8.1-§8.2).
pub const NARI_FRAME_LEN: usize = 64;
pub const NARI_REPORT_ID: u8 = 0xFF;

/// VARSTORE / NOSTORE argument values (razercommon.h:32-34, §7 conventions).
pub const VARSTORE: u8 = 0x01;
pub const NOSTORE: u8 = 0x00;

/// Response status codes (§3.3, razercommon.h:78-83). Requests carry `0x00`.
pub mod status {
    pub const NEW_COMMAND: u8 = 0x00;
    pub const BUSY: u8 = 0x01;
    pub const SUCCESSFUL: u8 = 0x02;
    pub const FAILURE: u8 = 0x03;
    pub const TIMEOUT: u8 = 0x04;
    pub const NOT_SUPPORTED: u8 = 0x05;
}

/// Response is valid when it echoes the request fields and status is 0x02 or
/// 0x01 (§3.3 — openrazer treats busy as success).
pub fn status_ok(status: u8) -> bool {
    matches!(status, status::SUCCESSFUL | status::BUSY)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// Report-ID byte (buffer byte 0) did not match the frame family.
    BadReportId,
    /// CRC mismatch (§5).
    BadCrc,
    /// `remaining_packets` did not echo the request's `0x0000` (§3.3).
    BadRemaining,
}

/// XOR of payload bytes 2..=87 — exact port of `razer_calculate_crc`
/// (razercommon.c:104-124, doc §5.1; the loop bound `i < 88` is authoritative).
pub fn chroma_crc(frame: &[u8; CHROMA_FRAME_LEN]) -> u8 {
    frame[2..88].iter().fold(0u8, |acc, &b| acc ^ b)
}

/// One 90-byte Chroma frame (§4.1 layout: 8-byte header + 80 arg bytes + CRC
/// + reserved).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChromaFrame {
    pub status: u8,
    pub transaction_id: u8,
    pub data_size: u8,
    pub command_class: u8,
    /// bit 7 = direction (1 = get / response) + 7-bit id (§4.1).
    pub command_id: u8,
    pub args: [u8; 80],
}

impl ChromaFrame {
    /// A new request frame (`status = 0x00`, zeroed args).
    pub fn request(transaction_id: u8, command_class: u8, command_id: u8, data_size: u8) -> Self {
        Self {
            status: status::NEW_COMMAND,
            transaction_id,
            data_size,
            command_class,
            command_id,
            args: [0u8; 80],
        }
    }

    /// Serialize with CRC. `remaining_packets` is big-endian `0x0000` (single
    /// frame; responses must echo it, §4.1) and `protocol_type` is `0x00`.
    pub fn encode(&self) -> [u8; CHROMA_FRAME_LEN] {
        let mut f = [0u8; CHROMA_FRAME_LEN];
        f[0] = self.status;
        f[1] = self.transaction_id;
        // f[2..4] = remaining_packets 0x0000 (BE), f[4] = protocol_type 0x00
        f[5] = self.data_size;
        f[6] = self.command_class;
        f[7] = self.command_id;
        f[8..88].copy_from_slice(&self.args);
        f[88] = chroma_crc(&f);
        f[89] = 0x00; // reserved
        f
    }

    /// 91-byte buffer for `HidD_SetFeature` / `HidD_GetFeature`: Windows
    /// derives the report ID (0x00 here) from buffer byte 0 (§3.1).
    pub fn encode_report(&self) -> [u8; CHROMA_REPORT_LEN] {
        let mut buf = [0u8; CHROMA_REPORT_LEN];
        buf[1..].copy_from_slice(&self.encode());
        buf
    }

    /// Decode + CRC-check a 91-byte feature report.
    pub fn decode_report(report: &[u8; CHROMA_REPORT_LEN]) -> Result<Self, FrameError> {
        if report[0] != 0x00 {
            return Err(FrameError::BadReportId);
        }
        let mut payload = [0u8; CHROMA_FRAME_LEN];
        payload.copy_from_slice(&report[1..]);
        Self::decode_payload(&payload)
    }

    /// Decode + CRC-check the raw 90-byte payload.
    ///
    /// Note: a silent device returns an all-zero report which passes the CRC
    /// (0 == 0); callers must still validate the §3.3 echo rules — use
    /// [`crate::razer::validate_chroma_echo`].
    pub fn decode_payload(payload: &[u8; CHROMA_FRAME_LEN]) -> Result<Self, FrameError> {
        if chroma_crc(payload) != payload[88] {
            return Err(FrameError::BadCrc);
        }
        if payload[2] != 0x00 || payload[3] != 0x00 {
            return Err(FrameError::BadRemaining);
        }
        let mut args = [0u8; 80];
        args.copy_from_slice(&payload[8..88]);
        Ok(Self {
            status: payload[0],
            transaction_id: payload[1],
            data_size: payload[5],
            command_class: payload[6],
            command_id: payload[7],
            args,
        })
    }

    /// The meaningful argument bytes (`data_size` clamp, max 80).
    pub fn meaningful_args(&self) -> &[u8] {
        let n = (self.data_size as usize).min(80);
        &self.args[..n]
    }
}

/// Build a 64-byte Nari request frame (§8.2 layout).
///
/// - `set = true` → byte 3 = `0xFF` (host→device); `false` → `0xFD` (query).
/// - `marker` = `0xF1` for most command classes; the serial class (0x00) uses
///   `0x00` there per the §8.3 preamble/query frames.
pub fn nari_request(set: bool, class: u8, params: &[u8], marker: u8) -> [u8; NARI_FRAME_LEN] {
    let mut d = [0u8; NARI_FRAME_LEN];
    d[0] = NARI_REPORT_ID;
    d[1] = 0x0A; // requests carry 0x0A; responses carry a length indicator
    d[2] = 0x00;
    d[3] = if set { 0xFF } else { 0xFD };
    d[4] = 0x04;
    d[5] = class;
    d[6] = marker;
    let n = params.len().min(NARI_FRAME_LEN - 7);
    d[7..7 + n].copy_from_slice(&params[..n]);
    d
}

/// A Nari response is ready when byte 1 > 0x01 (§8.1); a bare GET with no
/// pending command returns `FF 01 00…` — exactly what the local probe saw
/// (docs/HID_PROBE_RESULTS.md).
pub fn nari_response_ready(frame: &[u8; NARI_FRAME_LEN]) -> bool {
    frame[0] == NARI_REPORT_ID && frame[1] > 0x01
}

/// Battery query response (§8.3, NARI-PR razernari_driver.c:627-636).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NariBattery {
    pub percent: u8,
    pub charging: bool,
}

/// Parse a battery response: valid when `d[1]==0x0F && d[4]==0x12 &&
/// d[8]==0x05`; percent at `d[14]` (0-100), charging = `d[11]==1 || d[9]==1`.
pub fn parse_nari_battery(frame: &[u8; NARI_FRAME_LEN]) -> Option<NariBattery> {
    if frame[0] == NARI_REPORT_ID && frame[1] == 0x0F && frame[4] == 0x12 && frame[8] == 0x05 {
        let percent = frame[14];
        if percent <= 100 {
            return Some(NariBattery {
                percent,
                charging: frame[11] == 0x01 || frame[9] == 0x01,
            });
        }
    }
    None
}

/// Firmware response: `d[1]==0x1B && d[4]==0x07 && d[8]==0x02`, then four
/// ASCII digits "VVMM" at `d[9..13]` → (major, minor) (§8.3).
pub fn parse_nari_firmware(frame: &[u8; NARI_FRAME_LEN]) -> Option<(u8, u8)> {
    if frame[0] == NARI_REPORT_ID && frame[1] == 0x1B && frame[4] == 0x07 && frame[8] == 0x02 {
        let digits = |i: usize| -> Option<u8> {
            let hi = (frame[i] as char).to_digit(10)?;
            let lo = (frame[i + 1] as char).to_digit(10)?;
            Some((hi * 10 + lo) as u8)
        };
        return Some((digits(9)?, digits(11)?));
    }
    None
}

/// Serial response: `d[1]==0x1B && d[8]==0x81 && d[9]==0x60 && d[10]==0xC0`;
/// 15 ASCII chars at `d[11..26]` (§8.3).
pub fn parse_nari_serial(frame: &[u8; NARI_FRAME_LEN]) -> Option<String> {
    if frame[0] == NARI_REPORT_ID
        && frame[1] == 0x1B
        && frame[8] == 0x81
        && frame[9] == 0x60
        && frame[10] == 0xC0
    {
        let s: String = frame[11..26]
            .iter()
            .map(|&b| b as char)
            .take_while(|c| *c != '\0')
            .collect();
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

/// Idle-timeout response: `d[1]==0x0C && d[8]==0x41`; seconds little-endian at
/// `d[10] | d[11]<<8`, valid 1-3600 (§8.3).
pub fn parse_nari_idle(frame: &[u8; NARI_FRAME_LEN]) -> Option<u16> {
    if frame[0] == NARI_REPORT_ID && frame[1] == 0x0C && frame[8] == 0x41 {
        let secs = u16::from(frame[10]) | (u16::from(frame[11]) << 8);
        if (1..=3600).contains(&secs) {
            return Some(secs);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // §5.3 worked example: GET_FIRMWARE_VERSION, Huntsman V2, tx 0xFF.
    #[test]
    fn crc_golden_get_firmware() {
        let f = ChromaFrame::request(0xFF, 0x00, 0x81, 0x02);
        let frame = f.encode();
        assert_eq!(frame[0], 0x00); // status: new command
        assert_eq!(frame[1], 0xFF); // transaction
        assert_eq!(&frame[2..8], &[0x00, 0x00, 0x00, 0x02, 0x00, 0x81]);
        assert!(frame[8..88].iter().all(|&b| b == 0), "args must be zero-filled");
        assert_eq!(frame[88], 0x83, "doc §5.3: CRC = 0x83");
        assert_eq!(frame[89], 0x00);
    }

    // §5.4 worked example: SET_DPI (Trinity, 800/800, tx 0xFF) → CRC 0x07.
    #[test]
    fn crc_golden_trinity_set_dpi() {
        let mut f = ChromaFrame::request(0xFF, 0x04, 0x05, 0x07);
        f.args[0..7].copy_from_slice(&[0x01, 0x03, 0x20, 0x03, 0x20, 0x00, 0x00]);
        let frame = f.encode();
        assert_eq!(frame[88], 0x07, "doc §5.4: CRC = 0x07");
        assert_eq!(&frame[..9], &[0x00, 0xFF, 0x00, 0x00, 0x00, 0x07, 0x04, 0x05, 0x01]);
    }

    #[test]
    fn crc_skips_status_and_transaction() {
        // Only bytes 2..=87 feed the CRC; flipping status/tx must not change it.
        let mut a = ChromaFrame::request(0x1F, 0x0F, 0x02, 0x06).encode();
        a[88] = 0; // strip CRC, recompute
        let crc_a = chroma_crc(&a);
        a[0] = 0x55;
        a[1] = 0xAA;
        assert_eq!(chroma_crc(&a), crc_a);
    }

    #[test]
    fn decode_roundtrip_and_errors() {
        let mut f = ChromaFrame::request(0x3F, 0x00, 0x82, 0x16);
        f.args[0..4].copy_from_slice(b"AB12");
        let report = f.encode_report();
        let back = ChromaFrame::decode_report(&report).unwrap();
        assert_eq!(back, f);

        let mut bad = report;
        bad[10] ^= 0xFF;
        assert_eq!(ChromaFrame::decode_report(&bad), Err(FrameError::BadCrc));

        let mut wrong_id = report;
        wrong_id[0] = 0x01;
        assert_eq!(ChromaFrame::decode_report(&wrong_id), Err(FrameError::BadReportId));

        // Non-zero remaining_packets (never used by our single-frame commands).
        let mut payload = f.encode();
        payload[2] = 0x01;
        payload[88] = chroma_crc(&payload);
        assert_eq!(ChromaFrame::decode_payload(&payload), Err(FrameError::BadRemaining));
    }

    // ORCHROMA reference frame (§7.4): static red, tx 0x3f.
    #[test]
    fn golden_orchroma_static_red() {
        let mut f = crate::commands::huntsman::matrix_effect(
            crate::commands::huntsman::MatrixEffect::Static { r: 0xFF, g: 0x00, b: 0x00 },
        );
        f.transaction_id = 0x3F; // ORCHROMA comment frame uses tx 3f
        let frame = f.encode();
        assert_eq!(
            &frame[..17],
            &[
                0x00, 0x3F, 0x00, 0x00, 0x00, 0x09, 0x0F, 0x02, // header
                0x01, 0x05, 0x01, 0x00, 0x00, 0x01, 0xFF, 0x00, 0x00, // args
            ]
        );
    }

    // §5.5 worked example: Nari battery query (64 bytes, no CRC).
    #[test]
    fn nari_battery_request_golden() {
        let frame = crate::commands::nari::get_battery();
        assert_eq!(
            &frame[..9],
            &[0xFF, 0x0A, 0x00, 0xFD, 0x04, 0x12, 0xF1, 0x02, 0x05]
        );
        assert!(frame[9..].iter().all(|&b| b == 0));
    }

    // §8.3 verbatim serial preamble + query frames (class 0x00 uses marker 0x00).
    #[test]
    fn nari_serial_preamble_golden() {
        let p1 = crate::commands::nari::serial_preamble1();
        assert_eq!(
            &p1[..18],
            &[
                0xFF, 0x0A, 0x00, 0xFF, 0x04, 0x00, 0x00, 0x0C, 0x00, 0x2E, 0xC4, 0x00, 0x7F,
                0x00, 0x00, 0x60, 0xC0, 0x10,
            ]
        );
        let p2 = crate::commands::nari::serial_preamble2();
        assert_eq!(&p2[..9], &[0xFF, 0x0A, 0x00, 0xFF, 0x04, 0x00, 0x00, 0x02, 0x84]);
        let q = crate::commands::nari::get_serial();
        assert_eq!(
            &q[..12],
            &[0xFF, 0x0A, 0x00, 0xFD, 0x04, 0x00, 0x00, 0x05, 0x81, 0x60, 0xC0, 0x10]
        );
    }

    #[test]
    fn nari_battery_parse() {
        // Synthetic valid response: percent 87, charging via d[11].
        let mut d = [0u8; 64];
        d[0] = 0xFF;
        d[1] = 0x0F;
        d[4] = 0x12;
        d[8] = 0x05;
        d[9] = 0x00;
        d[11] = 0x01;
        d[14] = 87;
        assert_eq!(parse_nari_battery(&d), Some(NariBattery { percent: 87, charging: true }));

        // Charging via d[9] instead; percent 100.
        let mut d2 = d;
        d2[11] = 0;
        d2[9] = 1;
        d2[14] = 100;
        assert_eq!(parse_nari_battery(&d2), Some(NariBattery { percent: 100, charging: true }));

        // Bare GET frame (probe capture `FF 01 00…`) is not a battery response.
        let mut bare = [0u8; 64];
        bare[0] = 0xFF;
        bare[1] = 0x01;
        assert_eq!(parse_nari_battery(&bare), None);
        assert!(!nari_response_ready(&bare));
        assert!(nari_response_ready(&d));
    }

    #[test]
    fn nari_firmware_parse() {
        let mut d = [0u8; 64];
        d[0] = 0xFF;
        d[1] = 0x1B;
        d[4] = 0x07;
        d[8] = 0x02;
        d[9..13].copy_from_slice(b"0106");
        assert_eq!(parse_nari_firmware(&d), Some((1, 6)));

        // Garbage digits → None.
        let mut bad = d;
        bad[10] = b'x';
        assert_eq!(parse_nari_firmware(&bad), None);
    }

    #[test]
    fn nari_serial_and_idle_parse() {
        let mut d = [0u8; 64];
        d[0] = 0xFF;
        d[1] = 0x1B;
        d[8] = 0x81;
        d[9] = 0x60;
        d[10] = 0xC0;
        d[11..26].copy_from_slice(b"HZ1234ABCDEF000");
        assert_eq!(parse_nari_serial(&d).as_deref(), Some("HZ1234ABCDEF000"));

        let mut idle = [0u8; 64];
        idle[0] = 0xFF;
        idle[1] = 0x0C;
        idle[8] = 0x41;
        idle[10] = 0x2C; // 300 s LE
        idle[11] = 0x01;
        assert_eq!(parse_nari_idle(&idle), Some(300));
        idle[10] = 0;
        idle[11] = 0;
        assert_eq!(parse_nari_idle(&idle), None, "0 s is invalid (1..=3600)");
    }

    #[test]
    fn meaningful_args_clamps_to_data_size() {
        let mut f = ChromaFrame::request(0xFF, 0x00, 0x82, 0x16);
        f.args[0] = 0xAA;
        f.args[30] = 0xBB;
        let args = f.meaningful_args();
        assert_eq!(args.len(), 0x16);
        assert_eq!(args[0], 0xAA);
    }
}
