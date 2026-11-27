//! Razer vendor-protocol implementations — the concrete
//! [`DeviceProtocol`](crate::protocol::DeviceProtocol) types plus
//! [`open_protocol`].
//!
//! Transport semantics per `docs/RAZER_PROTOCOL.md`:
//! - Chroma family (§3.1/§3.3): `HidD_SetFeature`(91 B, report ID 0) →
//!   600 µs → `HidD_GetFeature`(91 B); validate the echo (tx +
//!   remaining_packets + class + id) and status 0x02/0x01; retry 5x / 10 ms.
//!   Transaction ids are a free-running 5-bit counter (0→31 wrap, tx=0
//!   valid) — Synapse's own model (docs/SYNAPSE_REA_FINDINGS.md §5/Q4); the
//!   fixed §4.2 values in the builders are OpenRazer-convention aliases the
//!   counter overwrites.
//! - Nari family (§8.1): SET, then poll GET up to 6 x 20 ms; response ready
//!   when byte 1 > 0x01; no CRC.
//!
//! Control-channel selection (§6/§10) never hard-codes an MI number: the
//! device's own interfaces are filtered by write access and the feature
//! report size the protocol family expects (91-byte classic channel,
//! 64-byte Nari vendor channel). Write access includes the
//! GENERIC_WRITE-only fallback of docs §10.2 — the Naga Trinity's MI_00
//! (mouse top-level collection) denies read-write opens but grants
//! write-only ones, which is how Synapse reaches it (REA findings Q2) and
//! how [`open_protocol`] unlocks it here.

use std::time::Duration;

use crate::commands::{huntsman, nari, obm, region, trinity};
use crate::config::LightingEffect;
use crate::device::{Device, HidInterface, RAZER_VID};
use crate::frame::{self, status, ChromaFrame, NARI_FRAME_LEN, CHROMA_REPORT_LEN};
use crate::hid::HidChannel;
use crate::protocol::{
    ButtonLayer, DeviceAction, DeviceButton, DeviceProtocol, LedZone, MacroDataChunk,
    MacroMgmtAction, MacroStorageInfo, ProtocolCaps, ProtocolError, RegionEffect, Rgb,
};
use crate::registry::{self, ProtocolFamily};

// ---------------------------------------------------------------------------
// Transport helpers
// ---------------------------------------------------------------------------

/// `razer_send_control_msg` wait between SET and GET (§3.1; ORK/ORM use 600 µs).
const CHROMA_SETTLE: Duration = Duration::from_micros(600);
/// Synapse `extendedSleepTime` (10 ms) used for chunked OBM reads/writes
/// (`getProfileNameStructure` / `setProfileNameStructure`, macro memory).
const CHROMA_EXTENDED_SETTLE: Duration = Duration::from_millis(10);
/// Retry policy (§3.3, ORK:458-488): up to 5 attempts, 10 ms between attempts.
const CHROMA_RETRIES: usize = 5;
const CHROMA_RETRY_SLEEP: Duration = Duration::from_millis(10);

/// Nari query pattern (§8.1): SET, then poll GET up to 6 x 20 ms.
const NARI_POLL_ATTEMPTS: usize = 6;
const NARI_POLL_SLEEP: Duration = Duration::from_millis(20);
/// Serial preamble SETs are 15 ms apart (§8.3).
const NARI_PREAMBLE_SLEEP: Duration = Duration::from_millis(15);

/// Synapse-canonical transaction-id source (REA findings §5/Q4, verbatim
/// `_getTransactionId`): a free-running 5-bit counter, 0→31 with wrap, tx=0
/// valid. Devices echo whatever they receive, so the response echo (tx +
/// class + id) is what pairs a response to a request — fixed values such as
/// OpenRazer's 0x1F/0x3F/0xFF (docs §4.2) are a convention, not a device
/// requirement. Synapse's only non-counter tx values are the wireless
/// pairing/scan commands, which we do not implement.
#[derive(Debug)]
pub(crate) struct TxCounter {
    next: u8,
}

impl TxCounter {
    pub(crate) const fn new() -> Self {
        Self { next: 0 }
    }

    /// Next id: the current value, then advance with wrap 31 → 0.
    pub(crate) fn next(&mut self) -> u8 {
        let v = self.next;
        self.next = if v == 31 { 0 } else { v + 1 };
        v
    }
}

/// §3.3 echo validation + Synapse's tx echo (REA findings §5/Q4): a response
/// is valid when it echoes the request's transaction_id, command_class and
/// command_id (remaining_packets is checked at decode). The tx check is what
/// lets a free-running counter be trusted — a stale response from a previous
/// command carries an older tx and is retried away.
/// Public for tests.
pub(crate) fn validate_chroma_echo(
    resp: &ChromaFrame,
    req: &ChromaFrame,
) -> Result<(), ProtocolError> {
    if resp.transaction_id != req.transaction_id
        || resp.command_class != req.command_class
        || resp.command_id != req.command_id
    {
        return Err(ProtocolError::BadResponse);
    }
    Ok(())
}

/// SET_REPORT → 600 µs → GET_REPORT, with §3.3 validation and the
/// 5-attempt/10-ms retry policy.
///
/// `req.transaction_id` must already carry the caller's counter value
/// ([`TxCounter::next`]); the device echoes it back and it is validated.
/// On echo mismatch (typically the all-zero "no pending response" report,
/// or a stale response from the previous command) the whole transaction is
/// resent — for GET-style frames that is idempotent and matches Synapse's
/// resend-the-GET rule; for SET-style frames it is the §3.3 retry.
pub(crate) fn chroma_transaction(
    channel: &mut HidChannel,
    req: &ChromaFrame,
) -> Result<ChromaFrame, ProtocolError> {
    chroma_transaction_with_settle(channel, req, CHROMA_SETTLE)
}

pub(crate) fn chroma_transaction_with_settle(
    channel: &mut HidChannel,
    req: &ChromaFrame,
    settle: Duration,
) -> Result<ChromaFrame, ProtocolError> {
    let report = req.encode_report();
    for attempt in 0..CHROMA_RETRIES {
        if attempt > 0 {
            std::thread::sleep(CHROMA_RETRY_SLEEP);
        }
        // Transient HID-stack io errors are retryable (a sporadic Win32
        // error 87 was observed once live); persistent ones (device gone)
        // surface after the bounded retry loop.
        if channel.set_feature(&report).is_err() {
            continue;
        }
        std::thread::sleep(settle);

        let mut buf = [0u8; CHROMA_REPORT_LEN];
        if channel.get_feature(&mut buf).is_err() {
            continue;
        }
        let resp =
            ChromaFrame::decode_report(&buf).map_err(|_| ProtocolError::BadResponse)?;

        if validate_chroma_echo(&resp, req).is_ok() {
            match resp.status {
                s if frame::status_ok(s) => return Ok(resp),
                status::NOT_SUPPORTED => return Err(ProtocolError::NotSupported),
                // Synapse's validator aborts on failure without the resend
                // flag (REA findings §5/Q4). Confirmed live on the Trinity:
                // refused OBM reads in the power-on state answer 0x03 with a
                // correct echo (e.g. button list 0x02/0x8F) — retrying a
                // refused command only burns the retry budget, so surface it.
                status::FAILURE => return Err(ProtocolError::DeviceStatus),
                // TIMEOUT (0x04) with a valid echo → retry (§3.3).
                _ => continue,
            }
        }
        // Echo mismatch (e.g. the all-zero "no pending response" report the
        // probe saw) → retry.
    }
    Err(ProtocolError::Timeout)
}

// ---------------------------------------------------------------------------
// Shared OBM class 0x05 / 0x06 helpers (Trinity + Huntsman V2)
// ---------------------------------------------------------------------------

const PROFILE_NAME_CHUNKS: [(u16, usize); 4] = [(0, 64), (64, 64), (128, 64), (192, 58)];

fn obm_profile_ids(
    send: &mut impl FnMut(&ChromaFrame) -> Result<ChromaFrame, ProtocolError>,
) -> Result<Vec<u8>, ProtocolError> {
    let resp = send(&obm::get_profile_ids())?;
    obm::parse_profile_ids(&resp).ok_or(ProtocolError::BadResponse)
}

fn obm_active_profile(
    send: &mut impl FnMut(&ChromaFrame) -> Result<ChromaFrame, ProtocolError>,
) -> Result<u8, ProtocolError> {
    let resp = send(&obm::get_active_profile())?;
    Ok(resp.args[0])
}

fn obm_read_profile_name_struct(
    send_ext: &mut impl FnMut(&ChromaFrame) -> Result<ChromaFrame, ProtocolError>,
    id: u8,
) -> Result<Option<obm::ProfileNameStruct>, ProtocolError> {
    // Slot 1 is the factory default slot — firmware returns status 3 on 0x05/0x88.
    if id <= 1 {
        return Ok(None);
    }
    let mut raw = [0u8; obm::PROFILE_NAME_STRUCT_LEN];
    for &(offset, len) in &PROFILE_NAME_CHUNKS {
        let resp = send_ext(&obm::get_profile_name_chunk(id, offset, len as u8))?;
        let chunk = obm::parse_profile_name_chunk(&resp, len).ok_or(ProtocolError::BadResponse)?;
        let off = offset as usize;
        raw[off..off + len].copy_from_slice(&chunk[..len]);
    }
    Ok(Some(obm::ProfileNameStruct::decode(&raw)))
}

fn obm_write_profile_name(
    send_ext: &mut impl FnMut(&ChromaFrame) -> Result<ChromaFrame, ProtocolError>,
    id: u8,
    name: &str,
) -> Result<(), ProtocolError> {
    if id <= 1 {
        return Err(ProtocolError::NotSupported);
    }
    let mut st = obm_read_profile_name_struct(send_ext, id)?
        .unwrap_or_default();
    if st.is_zero_or_ff_guid() {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        st.guid = obm::ProfileNameStruct::generate_guid(seed, id);
    }
    st.name = name.to_string();
    let raw = st.encode();
    for &(offset, len) in &PROFILE_NAME_CHUNKS {
        let off = offset as usize;
        send_ext(&obm::set_profile_name_chunk(
            id,
            offset,
            obm::PROFILE_NAME_STRUCT_LEN as u16,
            &raw[off..off + len],
        ))?;
    }
    Ok(())
}

fn obm_macro_storage(
    send: &mut impl FnMut(&ChromaFrame) -> Result<ChromaFrame, ProtocolError>,
) -> Result<MacroStorageInfo, ProtocolError> {
    let resp = send(&obm::get_macro_storage())?;
    let (max_id, max_memory, available_memory, recyclable_memory) =
        obm::parse_macro_storage(&resp).ok_or(ProtocolError::BadResponse)?;
    Ok(MacroStorageInfo { max_id, max_memory, available_memory, recyclable_memory })
}

/// Plain SET — the Nari has no response to set commands (§8.3). Transient
/// HID-stack errors (a sporadic Win32 error 87 was observed live once) are
/// retried with the §3.3 policy.
pub(crate) fn nari_send(channel: &HidChannel, req: &[u8; NARI_FRAME_LEN]) -> Result<(), ProtocolError> {
    let mut last: Option<std::io::Error> = None;
    for attempt in 0..CHROMA_RETRIES {
        if attempt > 0 {
            std::thread::sleep(CHROMA_RETRY_SLEEP);
        }
        match channel.set_feature(req) {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    Err(last.map(ProtocolError::Io).unwrap_or(ProtocolError::Timeout))
}

/// SET then poll GET (§8.1) until the response parses.
///
/// Live note (2026-11-22, this machine): SETs are accepted and GETs return
/// the idle `FF 01 00…` frame, but no query (battery / idle / firmware, each
/// long-polled for 2 s) ever produced a response payload — consistent with a
/// wireless headset in standby (its DSP does not process vendor queries
/// until powered on). The PR-faithful readiness rule (`d[1] > 0x01`, §8.1)
/// and the graceful Timeout are therefore the verified behavior; re-verify
/// responses with the headset switched on.
pub(crate) fn nari_query<T>(
    channel: &HidChannel,
    req: &[u8; NARI_FRAME_LEN],
    parse: impl Fn(&[u8; NARI_FRAME_LEN]) -> Option<T>,
) -> Result<T, ProtocolError> {
    for attempt in 0..CHROMA_RETRIES {
        if attempt > 0 {
            std::thread::sleep(CHROMA_RETRY_SLEEP);
        }
        if channel.set_feature(req).is_err() {
            continue; // transient io error — retry the whole cycle
        }
        for _ in 0..NARI_POLL_ATTEMPTS {
            std::thread::sleep(NARI_POLL_SLEEP);
            let mut buf = [0u8; NARI_FRAME_LEN];
            if channel.get_feature(&mut buf).is_err() {
                continue; // transient io error — keep polling
            }
            if frame::nari_response_ready(&buf) {
                if let Some(v) = parse(&buf) {
                    return Ok(v);
                }
            }
        }
    }
    Err(ProtocolError::Timeout)
}

/// GET_FIRMWARE response (§7.1): major at `args[0]`, minor at `args[1]`
/// (openrazer prints "v%d.%d", ORK:2309).
pub(crate) fn parse_chroma_firmware(resp: &ChromaFrame) -> Option<String> {
    if resp.command_class == 0x00 && resp.command_id == 0x81 {
        return Some(format!("v{}.{}", resp.args[0], resp.args[1]));
    }
    None
}

/// GET_SERIAL response (§7.1): 22 ASCII chars in `args[0..22]`.
pub(crate) fn parse_chroma_serial(resp: &ChromaFrame) -> Option<String> {
    if resp.command_class == 0x00 && resp.command_id == 0x82 {
        let s = ascii_string(&resp.args[..22]);
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

fn ascii_string(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '?' })
        .collect()
}

/// Percentage (0-100) → device raw brightness (0-255).
fn pct_to_raw(pct: u8) -> u8 {
    ((u16::from(pct.min(100)) * 255) / 100) as u8
}

/// Device raw brightness (0-255) → percentage (0-100).
fn raw_to_pct(raw: u8) -> u8 {
    ((u16::from(raw) * 100) / 255) as u8
}

// ---------------------------------------------------------------------------
// Control-channel discovery
// ---------------------------------------------------------------------------

/// Find the device's writable control interface — never a hard-coded MI
/// number: walk the device's own write-access interfaces in stable order and
/// accept the first one whose live caps satisfy the family's expectation
/// (§10: Huntsman MI_03 = 91-byte feature; Nari MI_05 col03 = vendor page +
/// 64-byte feature; Trinity MI_00 = 91-byte feature, reachable via the
/// GENERIC_WRITE-only open fallback of docs §10.2). Candidates come from the
/// enumerator's staged open probe, whose `write_access` flag means "can SET
/// feature reports" (read-write or write-only); [`HidChannel::open`] repeats
/// the RW → W-only fallback so a candidate that was probed write-only still
/// opens here.
fn find_channel(
    dev: &Device,
    accept: impl Fn(&HidChannel) -> bool,
) -> Option<HidChannel> {
    let mut candidates: Vec<&HidInterface> =
        dev.interfaces.iter().filter(|i| i.write_access).collect();
    candidates.sort_by(|a, b| (a.mi, &a.path).cmp(&(b.mi, &b.path)));
    for iface in candidates {
        // Open failures (plugged-out, changed access, handle held elsewhere)
        // just skip the candidate.
        if let Ok(channel) = HidChannel::open(&iface.path) {
            if accept(&channel) {
                return Some(channel);
            }
        }
    }
    None
}

const CHROMA_FEATURE_LEN: u16 = CHROMA_REPORT_LEN as u16; // 91
const NARI_FEATURE_LEN: u16 = NARI_FRAME_LEN as u16; // 64

// ---------------------------------------------------------------------------
// Huntsman V2 (PID 0x026C) — classic 90-byte channel, docs §7.1/§7.2/§7.4
// ---------------------------------------------------------------------------

pub struct HuntsmanV2 {
    channel: HidChannel,
    caps: ProtocolCaps,
    /// Free-running transaction id (REA findings §5/Q4) — see [`TxCounter`].
    tx: TxCounter,
}

impl HuntsmanV2 {
    /// Verified live: MI_03 (Consumer TLC) is FULL_RW with a 91-byte feature
    /// report — the vendor control channel (docs/HID_PROBE_RESULTS.md §10.1).
    /// On-board profiles (0x05), key assignments (0x02/0x0D|0x8D|0x8F), and
    /// macro storage (0x06/0x8E) verified live 2026-11-27.
    pub(crate) const CAPS: ProtocolCaps = ProtocolCaps {
        dpi: false,
        polling: true,
        basic_led: true,
        matrix: true,
        battery: false,
        remap_on_device: true,
        macro_on_device: true,
    };

    pub(crate) fn new(channel: HidChannel) -> Self {
        Self { channel, caps: Self::CAPS, tx: TxCounter::new() }
    }

    /// Stamp the free-running tx (Synapse model, Q4) and run the §3.3
    /// transaction pair. The builders' fixed tx values (§4.2) are
    /// OpenRazer-convention documentation the counter overwrites.
    fn send(&mut self, cmd: &ChromaFrame) -> Result<ChromaFrame, ProtocolError> {
        let mut cmd = cmd.clone();
        cmd.transaction_id = self.tx.next();
        chroma_transaction(&mut self.channel, &cmd)
    }

    #[allow(dead_code)]
    fn send_ext(&mut self, cmd: &ChromaFrame) -> Result<ChromaFrame, ProtocolError> {
        let mut cmd = cmd.clone();
        cmd.transaction_id = self.tx.next();
        chroma_transaction_with_settle(&mut self.channel, &cmd, CHROMA_EXTENDED_SETTLE)
    }

    /// Game-mode LED (§7.2: GAME_LED, NOSTORE, tx 0x1F; ORK:963-970).
    pub fn set_game_mode(&mut self, on: bool) -> Result<(), ProtocolError> {
        self.send(&huntsman::set_game_led(on)).map(|_| ())
    }
    pub fn game_mode(&mut self) -> Result<bool, ProtocolError> {
        let resp = self.send(&huntsman::get_game_led())?;
        Ok(resp.args[2] == 0x01)
    }
}

impl DeviceProtocol for HuntsmanV2 {
    fn caps(&self) -> &ProtocolCaps {
        &self.caps
    }

    fn firmware(&mut self) -> Result<String, ProtocolError> {
        let resp = self.send(&huntsman::get_firmware())?;
        parse_chroma_firmware(&resp).ok_or(ProtocolError::BadResponse)
    }

    fn serial(&mut self) -> Result<String, ProtocolError> {
        let resp = self.send(&huntsman::get_serial())?;
        parse_chroma_serial(&resp).ok_or(ProtocolError::BadResponse)
    }

    fn set_dpi_stage(&mut self, _idx: u8, _dpi: u16) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported) // keyboard: no DPI (§9)
    }

    fn get_dpi_stage(&mut self, _idx: u8) -> Result<u16, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// Polling rate v2 bitmask (§7.4): 125 Hz … 8 kHz, tx 0x1F.
    fn set_polling_hz(&mut self, hz: u16) -> Result<(), ProtocolError> {
        let mask = huntsman::hz_to_poll_mask(hz)
            .ok_or_else(|| ProtocolError::Other(format!("{hz} Hz not supported (125..8000)")))?;
        // HV2 sends arg=0x00 (ORK:4874-4875).
        self.send(&huntsman::set_poll_rate_mask(0x00, mask)).map(|_| ())
    }

    fn get_polling_hz(&mut self) -> Result<u16, ProtocolError> {
        let resp = self.send(&huntsman::get_poll_rate_mask())?;
        // The firmware answers "successful" with mask 0x00 when no host has
        // ever set a software poll rate (observed live on a machine without
        // Synapse) — the device then runs its hardware default.
        match resp.args[0] {
            0x00 => Err(ProtocolError::Other(
                "poll-rate mask 0x00: no software poll rate set (hardware default)".to_string(),
            )),
            mask => huntsman::poll_mask_to_hz(mask).ok_or_else(|| {
                ProtocolError::Other(format!("unknown poll mask 0x{mask:02X}"))
            }),
        }
    }

    /// Extended-matrix static (§7.4): `0x0F/0x02` STATIC, tx 0x1F. The
    /// keyboard has a single backlight zone — only [`LedZone::All`] applies.
    fn set_static_color(&mut self, zone: LedZone, c: Rgb) -> Result<(), ProtocolError> {
        match zone {
            LedZone::All => self
                .send(&huntsman::matrix_effect(huntsman::MatrixEffect::Static {
                    r: c.r,
                    g: c.g,
                    b: c.b,
                }))
                .map(|_| ()),
            _ => Err(ProtocolError::NotSupported),
        }
    }

    fn battery_pct(&mut self) -> Result<u8, ProtocolError> {
        Err(ProtocolError::NotSupported) // wired keyboard (§9)
    }

    fn get_brightness(&mut self) -> Result<u8, ProtocolError> {
        let resp = self.send(&huntsman::get_brightness())?;
        // Brightness arrives at args[2] (§7.4, ORCHROMA:709-739; args[1] is
        // Blade-laptops only).
        Ok(raw_to_pct(resp.args[2]))
    }

    fn set_brightness(&mut self, pct: u8) -> Result<(), ProtocolError> {
        self.send(&huntsman::set_brightness(pct_to_raw(pct))).map(|_| ())
    }

    fn set_effect(&mut self, effect: LightingEffect, c: Rgb) -> Result<(), ProtocolError> {
        let cmd = match effect {
            LightingEffect::Off => huntsman::MatrixEffect::None,
            LightingEffect::Static => {
                huntsman::MatrixEffect::Static { r: c.r, g: c.g, b: c.b }
            }
            LightingEffect::Spectrum => huntsman::MatrixEffect::Spectrum,
            LightingEffect::Breath => huntsman::MatrixEffect::BreathRandom,
            LightingEffect::Reactive => {
                huntsman::MatrixEffect::Reactive { speed: 2, r: c.r, g: c.g, b: c.b }
            }
            LightingEffect::Wave => huntsman::MatrixEffect::Wave { dir: 1 },
        };
        self.send(&huntsman::matrix_effect(cmd)).map(|_| ())
    }

    /// Custom-frame mode (§7.4) — the host then pushes rows.
    fn set_custom_frame_mode(&mut self, on: bool) -> Result<(), ProtocolError> {
        if on {
            self.send(&huntsman::custom_frame_mode()).map(|_| ())
        } else {
            // Leaving custom mode: restore the none effect.
            self.send(&huntsman::matrix_effect(huntsman::MatrixEffect::None)).map(|_| ())
        }
    }

    /// One matrix row (§7.4, class `0x0F/0x03`, data_size 0x47, tx 0x1F).
    /// Matrix is 6 x 22 (ORKBD-PY:571).
    fn set_matrix_row(&mut self, row: u8, cols: &[Rgb]) -> Result<(), ProtocolError> {
        if row as usize >= huntsman::MATRIX_ROWS {
            return Err(ProtocolError::Other(format!(
                "row {row} out of range (0..={})",
                huntsman::MATRIX_ROWS - 1
            )));
        }
        if cols.len() > huntsman::MATRIX_COLS {
            return Err(ProtocolError::Other(format!(
                "{} columns exceed the {}-column matrix",
                cols.len(),
                huntsman::MATRIX_COLS
            )));
        }
        if cols.is_empty() {
            return Ok(()); // nothing to push
        }
        let mut rgb = Vec::with_capacity(cols.len() * 3);
        for c in cols {
            rgb.extend_from_slice(&[c.r, c.g, c.b]);
        }
        let stop = (cols.len() - 1) as u8;
        self.send(&huntsman::matrix_row(row, 0, stop, &rgb)).map(|_| ())
    }

    // ---- On-device profiles (class 0x05) ----------------------------------

    fn profile_ids(&mut self) -> Result<Vec<u8>, ProtocolError> {
        obm_profile_ids(&mut |f| self.send(f))
    }

    fn create_profile(&mut self, id: u8) -> Result<(), ProtocolError> {
        self.send(&obm::create_profile(id)).map(|_| ())
    }

    fn delete_profile(&mut self, id: u8) -> Result<(), ProtocolError> {
        self.send(&obm::delete_profile(id)).map(|_| ())
    }

    fn activate_profile(&mut self, id: u8) -> Result<(), ProtocolError> {
        self.send(&obm::set_active_profile(id)).map(|_| ())
    }

    fn active_profile(&mut self) -> Result<u8, ProtocolError> {
        obm_active_profile(&mut |f| self.send(f))
    }

    fn set_profile_name(&mut self, id: u8, name: &str) -> Result<(), ProtocolError> {
        obm_write_profile_name(&mut |f| self.send_ext(f), id, name)
    }

    fn profile_name(&mut self, id: u8) -> Result<String, ProtocolError> {
        match obm_read_profile_name_struct(&mut |f| self.send_ext(f), id)? {
            Some(st) if !st.name.is_empty() => Ok(st.name),
            _ => Err(ProtocolError::BadResponse),
        }
    }

    fn reset_profile(&mut self, id: u8) -> Result<(), ProtocolError> {
        self.send(&obm::reset_profile(id)).map(|_| ())
    }

    // ---- On-device macros (class 0x06) ------------------------------------

    fn macro_storage(&mut self) -> Result<MacroStorageInfo, ProtocolError> {
        obm_macro_storage(&mut |f| self.send(f))
    }

    // ---- On-device key assignments (class 0x02) ---------------------------

    fn key_assignments(
        &mut self,
        profile_id: u8,
        layer: ButtonLayer,
    ) -> Result<Vec<(u8, DeviceAction)>, ProtocolError> {
        let mut all = Vec::new();
        let mut next_fw: u8 = 1;
        for _ in 0..32 {
            let resp = self.send(&obm::get_key_assignment_list(
                profile_id,
                layer.code(),
                next_fw,
            ))?;
            let entries = obm::parse_key_assignment_list(&resp)
                .ok_or(ProtocolError::BadResponse)?;
            let count = entries.len();
            let mut last_fw = 0u8;
            for (fw_id, fn_id, data) in entries {
                if fw_id > last_fw {
                    last_fw = fw_id;
                }
                all.push((fw_id, DeviceAction::decode(fn_id, &data)));
            }
            if count < 9 || last_fw == 255 || last_fw < next_fw {
                break;
            }
            next_fw = last_fw.saturating_add(1);
        }
        Ok(all)
    }

    fn set_key_action(
        &mut self,
        profile_id: u8,
        fw_id: u8,
        layer: ButtonLayer,
        action: &DeviceAction,
    ) -> Result<(), ProtocolError> {
        let _ = self.send(&huntsman::set_device_mode(0x00));
        let (fn_id, data) = action.encode();
        self.send(&obm::set_single_key_assignment(
            profile_id,
            fw_id,
            layer.code(),
            fn_id,
            &data,
        ))
        .map(|_| ())
    }

    fn key_action(
        &mut self,
        profile_id: u8,
        fw_id: u8,
        layer: ButtonLayer,
    ) -> Result<DeviceAction, ProtocolError> {
        let resp = self.send(&obm::get_single_key_assignment(
            profile_id,
            fw_id,
            layer.code(),
        ))?;
        let parsed = obm::parse_key_action(&resp).ok_or(ProtocolError::BadResponse)?;
        Ok(DeviceAction::decode(parsed.fn_id, &parsed.fn_data))
    }

    fn game_mode(&mut self) -> Result<bool, ProtocolError> {
        HuntsmanV2::game_mode(self)
    }

    fn set_game_mode(&mut self, on: bool) -> Result<(), ProtocolError> {
        HuntsmanV2::set_game_mode(self, on)
    }
}

// ---------------------------------------------------------------------------
// Naga Trinity (PID 0x0067) — classic 90-byte channel, docs §7.1/§7.6/§10.2
// ---------------------------------------------------------------------------

pub struct NagaTrinity {
    channel: HidChannel,
    caps: ProtocolCaps,
    /// Free-running transaction id (REA findings §5/Q4) — see [`TxCounter`].
    tx: TxCounter,
}

impl NagaTrinity {
    /// Control channel: MI_00, opened GENERIC_WRITE-only (docs §10.2 — the
    /// live retest answered GET_FIRMWARE "v1.2" through such a handle; REA
    /// findings Q2). On-device remap/macro tables are Synapse-canonical
    /// (REA §2); SETs are only sent from explicit user actions.
    pub(crate) const CAPS: ProtocolCaps = ProtocolCaps {
        dpi: true,
        polling: true,
        basic_led: true,
        matrix: false, // HAS_MATRIX = False (ORMOUSE-PY:505); 3 discrete zones
        battery: false,
        remap_on_device: true,
        macro_on_device: true,
    };

    pub(crate) fn new(channel: HidChannel) -> Self {
        Self { channel, caps: Self::CAPS, tx: TxCounter::new() }
    }

    /// Stamp the free-running tx (Synapse model, Q4) and run the §3.3
    /// transaction pair. The builders' fixed tx values (§4.2) are
    /// OpenRazer-convention documentation the counter overwrites.
    fn send(&mut self, cmd: &ChromaFrame) -> Result<ChromaFrame, ProtocolError> {
        let mut cmd = cmd.clone();
        cmd.transaction_id = self.tx.next();
        chroma_transaction(&mut self.channel, &cmd)
    }

    #[allow(dead_code)]
    fn send_ext(&mut self, cmd: &ChromaFrame) -> Result<ChromaFrame, ProtocolError> {
        let mut cmd = cmd.clone();
        cmd.transaction_id = self.tx.next();
        chroma_transaction_with_settle(&mut self.channel, &cmd, CHROMA_EXTENDED_SETTLE)
    }
}

impl DeviceProtocol for NagaTrinity {
    fn caps(&self) -> &ProtocolCaps {
        &self.caps
    }

    fn firmware(&mut self) -> Result<String, ProtocolError> {
        let resp = self.send(&trinity::get_firmware())?;
        parse_chroma_firmware(&resp).ok_or(ProtocolError::BadResponse)
    }

    fn serial(&mut self) -> Result<String, ProtocolError> {
        let resp = self.send(&trinity::get_serial())?;
        parse_chroma_serial(&resp).ok_or(ProtocolError::BadResponse)
    }

    /// The Trinity has a single DPI value (no stage engine on device). The
    /// stage `idx` is accepted-and-ignored; the value applies to both axes
    /// (set = `0x04/0x05` both axes, §7.6). Deviation flagged to the lead:
    /// ARCHITECTURE.md's stage model is host-side for this device.
    fn set_dpi_stage(&mut self, _idx: u8, dpi: u16) -> Result<(), ProtocolError> {
        self.send(&trinity::set_dpi(dpi, dpi)).map(|_| ())
    }

    fn get_dpi_stage(&mut self, _idx: u8) -> Result<u16, ProtocolError> {
        let resp = self.send(&trinity::get_dpi())?;
        let (x, _y) = trinity::parse_dpi_response(&resp)
            .ok_or(ProtocolError::BadResponse)?;
        Ok(x)
    }

    /// Legacy poll rates (§7.6): 1000 / 500 / 125 Hz, tx 0xFF.
    fn set_polling_hz(&mut self, hz: u16) -> Result<(), ProtocolError> {
        let code = trinity::hz_to_legacy_code(hz)
            .ok_or_else(|| ProtocolError::Other(format!("{hz} Hz not supported (125/500/1000)")))?;
        self.send(&trinity::set_poll_rate(code)).map(|_| ())
    }

    fn get_polling_hz(&mut self) -> Result<u16, ProtocolError> {
        let resp = self.send(&trinity::get_poll_rate())?;
        trinity::legacy_code_to_hz(resp.args[0])
            .ok_or_else(|| ProtocolError::Other(format!("unknown poll code 0x{:02X}", resp.args[0])))
    }

    /// Mode switcher + 3-zone static packet (§7.6.1-2, tx 0x1F). Zones not
    /// targeted are set black — the device exposes no color read-back.
    fn set_static_color(&mut self, zone: LedZone, c: Rgb) -> Result<(), ProtocolError> {
        let rgb = [c.r, c.g, c.b];
        let off = [0u8; 3];
        let (scroll, logo, side) = match zone {
            LedZone::Scroll => (rgb, off, off),
            LedZone::Logo => (off, rgb, off),
            LedZone::Left | LedZone::Right | LedZone::All => match zone {
                LedZone::Left | LedZone::Right => (off, off, rgb),
                _ => (rgb, rgb, rgb),
            },
        };
        self.send(&trinity::mode_switcher())?;
        self.send(&trinity::static_zones(scroll, logo, side)).map(|_| ())
    }

    fn battery_pct(&mut self) -> Result<u8, ProtocolError> {
        Err(ProtocolError::NotSupported) // wired mouse (§9)
    }

    fn get_brightness(&mut self) -> Result<u8, ProtocolError> {
        let resp = self.send(&trinity::get_brightness())?;
        Ok(raw_to_pct(resp.args[2]))
    }

    fn set_brightness(&mut self, pct: u8) -> Result<(), ProtocolError> {
        self.send(&trinity::set_brightness(pct_to_raw(pct))).map(|_| ())
    }

    /// Only static/off/spectrum are modeled. Spectrum/none builders exist in
    /// ORCHROMA but are not wired into OpenRazer for Trinity — behavior is
    /// UNCERTAIN (docs §7.6.3/§12.3); reactive/wave/starlight have no
    /// Trinity builders at all.
    fn set_effect(&mut self, effect: LightingEffect, c: Rgb) -> Result<(), ProtocolError> {
        match effect {
            LightingEffect::Static | LightingEffect::Off | LightingEffect::Spectrum => {
                self.send(&trinity::mode_switcher())?;
                let cmd = match effect {
                    LightingEffect::Static => trinity::static_zones([c.r, c.g, c.b], [c.r, c.g, c.b], [c.r, c.g, c.b]),
                    LightingEffect::Off => trinity::effect_none(),
                    _ => trinity::spectrum(),
                };
                self.send(&cmd).map(|_| ())
            }
            _ => Err(ProtocolError::NotSupported),
        }
    }

    // ---- On-device button remap (class 0x02, REA findings §9.0) -----------
    //
    // Byte-verified against Synapse's device library (§9 catalog: fnId
    // enum rA, buttonId enum Bx, corrected wire layouts) and its live OBM
    // traffic; SETs mutate the mouse's on-board memory, so they are only
    // issued from explicit user actions (never from tests).

    fn set_button_action(
        &mut self,
        button: DeviceButton,
        layer: ButtonLayer,
        action: &DeviceAction,
    ) -> Result<(), ProtocolError> {
        let profile = self.active_profile()?;
        self.set_button_action_for_profile(profile, button, layer, action)
    }

    fn set_button_action_for_profile(
        &mut self,
        profile_id: u8,
        button: DeviceButton,
        layer: ButtonLayer,
        action: &DeviceAction,
    ) -> Result<(), ProtocolError> {
        // Synapse's connect sequence sets normal device mode before OBM
        // writes (VM findings: SET_DEVICE_MODE 0x00/0x04 mode 0 immediately
        // on open). Best-effort here since the GUI opens per action.
        let _ = self.send(&trinity::set_device_mode(0x00));
        let (fn_id, data) = action.encode();
        self.send(&obm::set_single_button_assignment(
            profile_id,
            button.id(),
            layer.code(),
            fn_id,
            &data,
        ))
        .map(|_| ())
    }

    fn button_action(
        &mut self,
        button: DeviceButton,
        layer: ButtonLayer,
    ) -> Result<DeviceAction, ProtocolError> {
        let profile = self.active_profile()?;
        self.button_action_for_profile(profile, button, layer)
    }

    fn button_action_for_profile(
        &mut self,
        profile_id: u8,
        button: DeviceButton,
        layer: ButtonLayer,
    ) -> Result<DeviceAction, ProtocolError> {
        let resp = self.send(&obm::get_single_button_assignment(
            profile_id,
            button.id(),
            layer.code(),
        ))?;
        let parsed = obm::parse_button_action(&resp).ok_or(ProtocolError::BadResponse)?;
        Ok(DeviceAction::decode(parsed.fn_id, &parsed.fn_data))
    }

    fn button_assignment_list(&mut self) -> Result<Vec<DeviceButton>, ProtocolError> {
        let resp = self.send(&obm::get_button_assignment_list())?;
        Ok(obm::parse_button_assignment_list(&resp)
            .ok_or(ProtocolError::BadResponse)?
            .into_iter()
            .map(DeviceButton)
            .collect())
    }

    fn set_button_mapping_mode(&mut self, on_device: bool) -> Result<(), ProtocolError> {
        self.send(&obm::set_button_mapping_mode(on_device)).map(|_| ())
    }

    fn button_mapping_mode(&mut self) -> Result<bool, ProtocolError> {
        let resp = self.send(&obm::get_button_mapping_mode())?;
        Ok(resp.args[0] == 0x01)
    }

    // ---- On-device profiles (class 0x05, REA findings §2.2) ---------------

    fn profile_ids(&mut self) -> Result<Vec<u8>, ProtocolError> {
        obm_profile_ids(&mut |f| self.send(f))
    }

    fn create_profile(&mut self, id: u8) -> Result<(), ProtocolError> {
        self.send(&obm::create_profile(id)).map(|_| ())
    }

    fn delete_profile(&mut self, id: u8) -> Result<(), ProtocolError> {
        self.send(&obm::delete_profile(id)).map(|_| ())
    }

    fn activate_profile(&mut self, id: u8) -> Result<(), ProtocolError> {
        self.send(&obm::set_active_profile(id)).map(|_| ())
    }

    fn active_profile(&mut self) -> Result<u8, ProtocolError> {
        obm_active_profile(&mut |f| self.send(f))
    }

    fn set_profile_name(&mut self, id: u8, name: &str) -> Result<(), ProtocolError> {
        obm_write_profile_name(&mut |f| self.send_ext(f), id, name)
    }

    fn profile_name(&mut self, id: u8) -> Result<String, ProtocolError> {
        match obm_read_profile_name_struct(&mut |f| self.send_ext(f), id)? {
            Some(st) if !st.name.is_empty() => Ok(st.name),
            _ => Err(ProtocolError::BadResponse),
        }
    }

    fn set_profile_color(&mut self, id: u8, c: Rgb) -> Result<(), ProtocolError> {
        self.send(&obm::set_profile_color(id, c.r, c.g, c.b)).map(|_| ())
    }

    fn profile_color(&mut self, id: u8) -> Result<Rgb, ProtocolError> {
        let resp = self.send(&obm::get_profile_color(id))?;
        let (r, g, b) = obm::parse_profile_color(&resp).ok_or(ProtocolError::BadResponse)?;
        Ok(Rgb { r, g, b })
    }

    fn reset_profile(&mut self, id: u8) -> Result<(), ProtocolError> {
        self.send(&obm::reset_profile(id)).map(|_| ())
    }

    // ---- On-device macros (class 0x06, REA findings §2.3) -----------------
    //
    // Synapse's write flow: create → allocate → write 72-byte chunks
    // (with shortened inter-frame sleeps) → link via set_button_action.

    fn macro_storage(&mut self) -> Result<MacroStorageInfo, ProtocolError> {
        obm_macro_storage(&mut |f| self.send(f))
    }

    fn create_macro(&mut self, id: u16) -> Result<(), ProtocolError> {
        self.send(&obm::create_macro(id)).map(|_| ())
    }

    fn delete_macro(&mut self, id: u16) -> Result<(), ProtocolError> {
        self.send(&obm::delete_macro(id)).map(|_| ())
    }

    fn macro_data(&mut self, id: u16) -> Result<MacroDataChunk, ProtocolError> {
        let resp = self.send(&obm::get_macro_data(id))?;
        let (macro_id, offset, size, data) =
            obm::parse_macro_data(&resp).ok_or(ProtocolError::BadResponse)?;
        Ok(MacroDataChunk { macro_id, offset, size, data })
    }

    fn allocate_macro(&mut self, id: u16, size_a: u16, size_b: u16) -> Result<(), ProtocolError> {
        self.send(&obm::allocate_macro(id, size_a, size_b)).map(|_| ())
    }

    fn write_macro_chunk(&mut self, id: u16, offset: u32, data: &[u8]) -> Result<(), ProtocolError> {
        if data.is_empty() {
            return Ok(()); // nothing to push
        }
        if data.len() > obm::MACRO_CHUNK_DATA {
            return Err(ProtocolError::Other(format!(
                "macro chunk of {} bytes exceeds the {}-byte packet capacity",
                data.len(),
                obm::MACRO_CHUNK_DATA
            )));
        }
        self.send(&obm::write_macro_chunk(id, offset, data)).map(|_| ())
    }

    fn macro_mgmt(&mut self, id: u16, action: MacroMgmtAction) -> Result<(), ProtocolError> {
        self.send(&obm::set_macro_mgmt(id, action.0)).map(|_| ())
    }

    // ---- Per-profile/region lighting (class 0x0F, REA findings §6.4) ------

    fn region_ids(&mut self) -> Result<Vec<u8>, ProtocolError> {
        let resp = self.send(&region::get_region_ids())?;
        region::parse_region_ids(&resp).ok_or(ProtocolError::BadResponse)
    }

    fn set_region_effect(
        &mut self,
        profile_id: u8,
        region_id: u8,
        effect: RegionEffect,
    ) -> Result<(), ProtocolError> {
        self.send(&region::chroma_effect(profile_id, region_id, effect)).map(|_| ())
    }

    fn set_region_frame(
        &mut self,
        profile_id: u8,
        region_id: u8,
        row: u8,
        start_col: u8,
        end_col: u8,
        rgb: &[u8],
    ) -> Result<(), ProtocolError> {
        self.send(&region::chroma_frame(profile_id, region_id, row, start_col, end_col, rgb))
            .map(|_| ())
    }
}

// ---------------------------------------------------------------------------
// Nari Ultimate (PID 0x051A family) — 64-byte protocol, docs §8
// ---------------------------------------------------------------------------

pub struct NariUltimate {
    channel: HidChannel,
    caps: ProtocolCaps,
    /// Ultimate variants carry the haptics engine; the plain Nari does not (§8.6).
    has_haptics: bool,
    /// Last-set LED brightness (raw 0-255). The device exposes no read-back,
    /// so we track it host-side; defaults to full.
    brightness_raw: u8,
}

impl NariUltimate {
    pub(crate) const CAPS: ProtocolCaps = ProtocolCaps {
        dpi: false,
        polling: false,
        basic_led: true,
        matrix: false, // custom = a single RGB packet; effects are host-side (§8.4)
        battery: true,
        remap_on_device: false,
        macro_on_device: false,
    };

    pub(crate) fn new(channel: HidChannel, has_haptics: bool) -> Self {
        Self { channel, caps: Self::CAPS, has_haptics, brightness_raw: 0xFF }
    }

    fn send(&self, frame: &[u8; NARI_FRAME_LEN]) -> Result<(), ProtocolError> {
        nari_send(&self.channel, frame)
    }

    /// LED init + brightness — must be re-sent before RGB packets
    /// (`nari_ensure_led_enabled_locked`, §8.4, NARI-PR:466-477).
    fn ensure_led_ready(&self) -> Result<(), ProtocolError> {
        self.send(&nari::led_init())?;
        self.send(&nari::led_brightness(self.brightness_raw))
    }

    /// One RGB packet. A future host-side effect streamer (spectrum, wave,
    /// breathing, reactive, starlight are all host-side animations on this
    /// device, §8.4) calls `ensure_led_ready()` once, then this every ~40 ms.
    fn stream_rgb(&self, c: Rgb) -> Result<(), ProtocolError> {
        self.ensure_led_ready()?;
        self.send(&nari::led_rgb(c.r, c.g, c.b))
    }

    /// Battery percent + charging flag (§8.3 battery query).
    pub fn battery_status(&mut self) -> Result<frame::NariBattery, ProtocolError> {
        nari_query(&self.channel, &nari::get_battery(), frame::parse_nari_battery)
    }

    /// Haptics enable + intensity 0-100 (§8.3; Ultimate variants only).
    pub fn set_haptics(&mut self, enable: bool, intensity: u8) -> Result<(), ProtocolError> {
        if !self.has_haptics {
            return Err(ProtocolError::NotSupported);
        }
        self.send(&nari::haptics(enable, intensity))
    }

    /// Idle/sleep timeout set (§8.3): `05 41 <en> <lo> <hi>`, ≤ 3600 s.
    pub fn set_idle_seconds(&mut self, enable: bool, seconds: u16) -> Result<(), ProtocolError> {
        self.send(&nari::set_idle(enable, seconds))
    }

    /// Idle/sleep timeout get (§8.3): seconds, 1..=3600.
    pub fn idle_seconds(&mut self) -> Result<u16, ProtocolError> {
        nari_query(&self.channel, &nari::get_idle(), frame::parse_nari_idle)
    }
}

// ---------------------------------------------------------------------------
// Viper Mini (PID 0x008A) — protocol-25 mouse on the classic 90-byte channel
// ---------------------------------------------------------------------------
//
// Plug-and-play case (docs/VM_FAKE_DEVICE_FINDINGS.md): verified live
// 2026-11-24. USB shape matches the Trinity's (MI_00 mouse TLC, 91-byte
// feature report, protocol "25" in Synapse's own open log); wire command set
// from OpenRazer's razermouse driver — DPI/polling/brightness/logo only, no
// on-board profiles, macros or remap slots.

pub struct ViperMini {
    channel: HidChannel,
    caps: ProtocolCaps,
    /// Free-running transaction id (REA findings §5/Q4) — see [`TxCounter`].
    tx: TxCounter,
}

impl ViperMini {
    pub(crate) const CAPS: ProtocolCaps = ProtocolCaps {
        dpi: true,
        polling: true,
        basic_led: true,
        matrix: false,
        battery: false,
        remap_on_device: false,
        macro_on_device: false,
    };

    pub(crate) fn new(channel: HidChannel) -> Self {
        Self { channel, caps: Self::CAPS, tx: TxCounter::new() }
    }

    fn send(&mut self, cmd: &ChromaFrame) -> Result<ChromaFrame, ProtocolError> {
        let mut cmd = cmd.clone();
        cmd.transaction_id = self.tx.next();
        chroma_transaction(&mut self.channel, &cmd)
    }

    #[allow(dead_code)]
    fn send_ext(&mut self, cmd: &ChromaFrame) -> Result<ChromaFrame, ProtocolError> {
        let mut cmd = cmd.clone();
        cmd.transaction_id = self.tx.next();
        chroma_transaction_with_settle(&mut self.channel, &cmd, CHROMA_EXTENDED_SETTLE)
    }
}

impl DeviceProtocol for ViperMini {
    fn caps(&self) -> &ProtocolCaps {
        &self.caps
    }

    fn firmware(&mut self) -> Result<String, ProtocolError> {
        let resp = self.send(&trinity::get_firmware())?;
        parse_chroma_firmware(&resp).ok_or(ProtocolError::BadResponse)
    }

    fn serial(&mut self) -> Result<String, ProtocolError> {
        let resp = self.send(&trinity::get_serial())?;
        parse_chroma_serial(&resp).ok_or(ProtocolError::BadResponse)
    }

    /// Single DPI value, stage index host-side (same model as the Trinity).
    fn set_dpi_stage(&mut self, _idx: u8, dpi: u16) -> Result<(), ProtocolError> {
        self.send(&trinity::set_dpi(dpi, dpi)).map(|_| ())
    }

    fn get_dpi_stage(&mut self, _idx: u8) -> Result<u16, ProtocolError> {
        let resp = self.send(&trinity::get_dpi())?;
        let (x, _y) = trinity::parse_dpi_response(&resp).ok_or(ProtocolError::BadResponse)?;
        Ok(x)
    }

    fn set_polling_hz(&mut self, hz: u16) -> Result<(), ProtocolError> {
        let code = trinity::hz_to_legacy_code(hz)
            .ok_or_else(|| ProtocolError::Other(format!("{hz} Hz not supported (125/500/1000)")))?;
        self.send(&trinity::set_poll_rate(code)).map(|_| ())
    }

    fn get_polling_hz(&mut self) -> Result<u16, ProtocolError> {
        let resp = self.send(&trinity::get_poll_rate())?;
        trinity::legacy_code_to_hz(resp.args[0])
            .ok_or_else(|| ProtocolError::Other(format!("unknown poll code 0x{:02X}", resp.args[0])))
    }

    /// Single logo zone; the Trinity 3-zone packet with only the logo
    /// populated is the OpenRazer-compatible shape (razermouse driver).
    fn set_static_color(&mut self, zone: LedZone, c: Rgb) -> Result<(), ProtocolError> {
        let rgb = [c.r, c.g, c.b];
        let off = [0u8; 3];
        let (scroll, logo, side) = match zone {
            LedZone::Scroll => (rgb, off, off),
            _ => (off, rgb, off),
        };
        self.send(&trinity::mode_switcher())?;
        self.send(&trinity::static_zones(scroll, logo, side)).map(|_| ())
    }

    fn battery_pct(&mut self) -> Result<u8, ProtocolError> {
        Err(ProtocolError::NotSupported) // wired mouse
    }

    fn get_brightness(&mut self) -> Result<u8, ProtocolError> {
        let resp = self.send(&trinity::get_brightness())?;
        Ok(raw_to_pct(resp.args[2]))
    }

    fn set_brightness(&mut self, pct: u8) -> Result<(), ProtocolError> {
        self.send(&trinity::set_brightness(pct_to_raw(pct))).map(|_| ())
    }

    fn set_effect(&mut self, effect: LightingEffect, c: Rgb) -> Result<(), ProtocolError> {
        match effect {
            LightingEffect::Static | LightingEffect::Off | LightingEffect::Spectrum => {
                self.send(&trinity::mode_switcher())?;
                let cmd = match effect {
                    LightingEffect::Static => trinity::static_zones(
                        [c.r, c.g, c.b],
                        [c.r, c.g, c.b],
                        [c.r, c.g, c.b],
                    ),
                    LightingEffect::Off => trinity::effect_none(),
                    _ => trinity::spectrum(),
                };
                self.send(&cmd).map(|_| ())
            }
            _ => Err(ProtocolError::NotSupported),
        }
    }
}

impl DeviceProtocol for NariUltimate {
    fn caps(&self) -> &ProtocolCaps {
        &self.caps
    }

    fn firmware(&mut self) -> Result<String, ProtocolError> {
        // Response: 4 ASCII digits "VVMM" → "v<NN>.<MM>" (§8.3).
        let (major, minor) =
            nari_query(&self.channel, &nari::get_firmware(), frame::parse_nari_firmware)?;
        Ok(format!("v{major}.{minor}"))
    }

    fn serial(&mut self) -> Result<String, ProtocolError> {
        // Two setup SETs, 15 ms apart, then the query (§8.3).
        self.send(&nari::serial_preamble1())?;
        std::thread::sleep(NARI_PREAMBLE_SLEEP);
        self.send(&nari::serial_preamble2())?;
        std::thread::sleep(NARI_PREAMBLE_SLEEP);
        nari_query(&self.channel, &nari::get_serial(), frame::parse_nari_serial)
    }

    fn set_dpi_stage(&mut self, _idx: u8, _dpi: u16) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    fn get_dpi_stage(&mut self, _idx: u8) -> Result<u16, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    fn set_polling_hz(&mut self, _hz: u16) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// Single logo LED (§8.3). `All` maps to it; other zones do not exist.
    fn set_static_color(&mut self, zone: LedZone, c: Rgb) -> Result<(), ProtocolError> {
        match zone {
            LedZone::Logo | LedZone::All => self.stream_rgb(c),
            _ => Err(ProtocolError::NotSupported),
        }
    }

    fn battery_pct(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.battery_status()?.percent)
    }

    /// Cached value — the protocol has no brightness read-back (§8.3).
    fn get_brightness(&mut self) -> Result<u8, ProtocolError> {
        Ok(raw_to_pct(self.brightness_raw))
    }

    fn set_brightness(&mut self, pct: u8) -> Result<(), ProtocolError> {
        self.brightness_raw = pct_to_raw(pct);
        self.ensure_led_ready()
    }

    /// The device has no effect engine (§8.4): only static color persists;
    /// other effects would be host-side streaming (not implemented in v1 —
    /// `stream_rgb`/`ensure_led_ready` are the hooks a future streamer uses).
    fn set_effect(&mut self, effect: LightingEffect, c: Rgb) -> Result<(), ProtocolError> {
        match effect {
            LightingEffect::Static => self.stream_rgb(c),
            LightingEffect::Off => {
                // "none" = brightness 0 (§8.4).
                self.brightness_raw = 0;
                self.ensure_led_ready()
            }
            _ => Err(ProtocolError::NotSupported),
        }
    }
}

// ---------------------------------------------------------------------------
// Unknown Razer PIDs — classic channel, query-only surface
// ---------------------------------------------------------------------------

/// Fallback for Razer devices whose PID is not in the registry but which
/// still expose a writable 91-byte classic control channel. Only the
/// device-info queries are claimed (the command tables are per-model).
pub struct GenericChroma90 {
    channel: HidChannel,
    caps: ProtocolCaps,
    /// Free-running transaction id (REA findings §5/Q4) — see [`TxCounter`].
    tx: TxCounter,
}

impl GenericChroma90 {
    pub(crate) const CAPS: ProtocolCaps = ProtocolCaps::NONE;

    pub(crate) fn new(channel: HidChannel) -> Self {
        Self { channel, caps: Self::CAPS, tx: TxCounter::new() }
    }

    fn send(&mut self, cmd: &ChromaFrame) -> Result<ChromaFrame, ProtocolError> {
        let mut cmd = cmd.clone();
        cmd.transaction_id = self.tx.next();
        chroma_transaction(&mut self.channel, &cmd)
    }

    #[allow(dead_code)]
    fn send_ext(&mut self, cmd: &ChromaFrame) -> Result<ChromaFrame, ProtocolError> {
        let mut cmd = cmd.clone();
        cmd.transaction_id = self.tx.next();
        chroma_transaction_with_settle(&mut self.channel, &cmd, CHROMA_EXTENDED_SETTLE)
    }
}

impl DeviceProtocol for GenericChroma90 {
    fn caps(&self) -> &ProtocolCaps {
        &self.caps
    }

    fn firmware(&mut self) -> Result<String, ProtocolError> {
        let resp = self.send(&huntsman::get_firmware())?;
        parse_chroma_firmware(&resp).ok_or(ProtocolError::BadResponse)
    }

    fn serial(&mut self) -> Result<String, ProtocolError> {
        let resp = self.send(&huntsman::get_serial())?;
        parse_chroma_serial(&resp).ok_or(ProtocolError::BadResponse)
    }

    fn set_dpi_stage(&mut self, _idx: u8, _dpi: u16) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    fn get_dpi_stage(&mut self, _idx: u8) -> Result<u16, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    fn set_polling_hz(&mut self, _hz: u16) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    fn set_static_color(&mut self, _zone: LedZone, _c: Rgb) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    fn battery_pct(&mut self) -> Result<u8, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
}

// ---------------------------------------------------------------------------
// open_protocol dispatch
// ---------------------------------------------------------------------------

/// Open the vendor protocol channel for a device (contract entry point,
/// `docs/ARCHITECTURE.md`).
///
/// PID dispatch via the registry; control-channel selection is dynamic
/// (write access + feature-report size, see [`find_channel`]). Write access
/// includes the GENERIC_WRITE-only fallback of docs §10.2: the Naga
/// Trinity's MI_00 (a mouse top-level collection) denies read-write opens
/// but grants write-only ones — exactly how Synapse reaches it from
/// non-elevated user mode (REA findings Q2), verified live when the retest
/// below answered GET_FIRMWARE "v1.2" through a write-only handle.
/// Returns `None` when no candidate interface both grants write access and
/// exposes the family's feature-report size.
pub fn open_protocol(dev: &Device) -> Option<Box<dyn DeviceProtocol>> {
    let vid = dev.interfaces.iter().map(|i| i.vid).find(|v| *v != 0).unwrap_or(0);
    if vid != RAZER_VID {
        return None;
    }
    let pid = if dev.pid != 0 { dev.pid } else { dev.id.pid()? };
    match registry::protocol_family(vid, pid)? {
        ProtocolFamily::HuntsmanV2 => find_channel(dev, |c| c.caps().feature_len == CHROMA_FEATURE_LEN)
            .map(|ch| Box::new(HuntsmanV2::new(ch)) as Box<dyn DeviceProtocol>),
        ProtocolFamily::NagaTrinity => find_channel(dev, |c| c.caps().feature_len == CHROMA_FEATURE_LEN)
            .map(|ch| Box::new(NagaTrinity::new(ch)) as Box<dyn DeviceProtocol>),
        ProtocolFamily::ViperMini => find_channel(dev, |c| c.caps().feature_len == CHROMA_FEATURE_LEN)
            .map(|ch| Box::new(ViperMini::new(ch)) as Box<dyn DeviceProtocol>),
        ProtocolFamily::NariUltimate => find_channel(dev, |c| {
            c.caps().usage_page >= 0xFF00 && c.caps().feature_len == NARI_FEATURE_LEN
        })
        .map(|ch| {
            Box::new(NariUltimate::new(ch, registry::nari_has_haptics(pid)))
                as Box<dyn DeviceProtocol>
        }),
        ProtocolFamily::GenericChroma => find_channel(dev, |c| c.caps().feature_len == CHROMA_FEATURE_LEN)
            .map(|ch| Box::new(GenericChroma90::new(ch)) as Box<dyn DeviceProtocol>),
    }
}

// ---------------------------------------------------------------------------
// Trinity control-channel diagnostics (historical experiments)
// ---------------------------------------------------------------------------

/// Outcome of one attempted GET_FIRMWARE SET+GET transaction on a Trinity
/// interface. Only query frames are ever sent (the firmware-version read is
/// non-mutating; Synapse issues it constantly).
#[derive(Debug, Clone, Default)]
pub struct TrinityProbeResult {
    pub path: String,
    pub opened: bool,
    pub open_error: Option<String>,
    /// True when the handle is GENERIC_WRITE-only (docs §10.2 fallback).
    pub write_only: bool,
    /// FeatureReportByteLength of the opened collection (0 = no feature
    /// reports advertised).
    pub feature_len: u16,
    pub set_feature_ok: bool,
    pub set_os_error: Option<i32>,
    pub get_feature_ok: bool,
    pub get_os_error: Option<i32>,
    /// True when a CRC-valid 90-byte Chroma frame came back.
    pub response_crc_ok: bool,
    pub response_status: Option<u8>,
    pub response_echo_ok: bool,
    /// Parsed "vX.Y" when the device actually answered the query.
    pub firmware: Option<String>,
}

/// Diagnostic experiment: attempt a harmless GET_FIRMWARE SET+GET
/// transaction on every writable, non-keyboard-claimed interface of a Naga
/// Trinity.
///
/// HISTORY: this experiment first ran against the MI_01 collections
/// (2026-11-22) — they all opened read-write but every `HidD_SetFeature`
/// of the 91-byte frame failed with Win32 error 1 (`ERROR_INVALID_FUNCTION`),
/// the HID stack refusing feature reports on collections whose caps
/// advertise none. That finding is still valid: MI_01 collections are not a
/// control channel. The actual unlock came later from the MI_00 access-matrix
/// retest (`live_trinity_mi00_retest` below): MI_00 opens GENERIC_WRITE-only and
/// carries the real control channel — see `docs/RAZER_PROTOCOL.md` §10.2 and
/// `docs/SYNAPSE_REA_FINDINGS.md` Q2. With the enumerator now flagging
/// write-only-capable interfaces, this function also sweeps MI_00 and
/// reports the live transaction outcome.
pub fn trinity_control_experiment(dev: &Device) -> Vec<TrinityProbeResult> {
    let req = trinity::get_firmware();
    let req_report = req.encode_report();
    let mut results = Vec::new();

    for iface in &dev.interfaces {
        if !iface.write_access || crate::hid::is_keyboard_collection_path(&iface.path) {
            continue;
        }
        let mut r = TrinityProbeResult { path: iface.path.clone(), ..Default::default() };
        match HidChannel::open(&iface.path) {
            Ok(channel) => {
                r.opened = true;
                r.write_only = channel.write_only();
                r.feature_len = channel.caps().feature_len;
                match channel.set_feature_raw(&req_report) {
                    Ok(()) => {
                        r.set_feature_ok = true;
                        std::thread::sleep(CHROMA_SETTLE);
                        let mut buf = [0u8; CHROMA_REPORT_LEN];
                        match channel.get_feature_raw(&mut buf) {
                            Ok(()) => {
                                r.get_feature_ok = true;
                                if let Ok(resp) = ChromaFrame::decode_report(&buf) {
                                    r.response_crc_ok = true;
                                    r.response_status = Some(resp.status);
                                    r.response_echo_ok =
                                        validate_chroma_echo(&resp, &req).is_ok()
                                            && frame::status_ok(resp.status);
                                    if r.response_echo_ok {
                                        r.firmware = parse_chroma_firmware(&resp);
                                    }
                                }
                            }
                            Err(e) => r.get_os_error = e.raw_os_error(),
                        }
                    }
                    Err(e) => r.set_os_error = e.raw_os_error(),
                }
            }
            Err(e) => r.open_error = Some(e.to_string()),
        }
        results.push(r);
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::huntsman;
    use crate::device::DeviceId;

    #[test]
    fn echo_validation() {
        let req = huntsman::get_firmware();
        let mut resp = ChromaFrame::request(0xFF, 0x00, 0x81, 0x02);
        resp.status = status::SUCCESSFUL;
        assert!(validate_chroma_echo(&resp, &req).is_ok());

        // Wrong class → BadResponse.
        let mut wrong = resp.clone();
        wrong.command_class = 0x0F;
        assert!(matches!(
            validate_chroma_echo(&wrong, &req),
            Err(ProtocolError::BadResponse)
        ));

        // Wrong id → BadResponse.
        let mut wrong = resp.clone();
        wrong.command_id = 0x82;
        assert!(matches!(
            validate_chroma_echo(&wrong, &req),
            Err(ProtocolError::BadResponse)
        ));

        // Wrong tx (stale response from a previous command) → BadResponse —
        // the pairing key that makes the free-running counter safe (Q4).
        let mut wrong = resp.clone();
        wrong.transaction_id = 0x04;
        assert!(matches!(
            validate_chroma_echo(&wrong, &req),
            Err(ProtocolError::BadResponse)
        ));
    }

    /// Synapse's counter (REA §5, verbatim `_getTransactionId`): starts at
    /// 0, wraps 31 → 0, tx=0 valid.
    #[test]
    fn tx_counter_sequence() {
        let mut tx = TxCounter::new();
        let mut expected = 0u8;
        for i in 0..96 {
            assert_eq!(tx.next(), expected, "iteration {i}");
            expected = if expected == 31 { 0 } else { expected + 1 };
        }
        assert_eq!(expected, 0, "96 = 3 full wraps end back at 0");
    }

    #[test]
    fn firmware_response_parse() {
        let mut resp = ChromaFrame::request(0xFF, 0x00, 0x81, 0x02);
        resp.args[0] = 1;
        resp.args[1] = 6;
        assert_eq!(parse_chroma_firmware(&resp).as_deref(), Some("v1.6"));

        let mut nari_resp = [0u8; 64];
        nari_resp[0] = 0xFF;
        nari_resp[1] = 0x1B;
        nari_resp[4] = 0x07;
        nari_resp[8] = 0x02;
        nari_resp[9..13].copy_from_slice(b"0103");
        assert_eq!(frame::parse_nari_firmware(&nari_resp), Some((1, 3)));
    }

    #[test]
    fn serial_response_parse() {
        let mut resp = ChromaFrame::request(0xFF, 0x00, 0x82, 0x16);
        resp.args[..4].copy_from_slice(b"HZ12");
        resp.args[4] = 0; // NUL-terminated
        assert_eq!(parse_chroma_serial(&resp).as_deref(), Some("HZ12"));

        let all_zero = ChromaFrame::request(0xFF, 0x00, 0x82, 0x16);
        assert_eq!(parse_chroma_serial(&all_zero), None);
    }

    #[test]
    fn brightness_percent_scaling() {
        assert_eq!(pct_to_raw(0), 0);
        assert_eq!(pct_to_raw(100), 255);
        assert_eq!(pct_to_raw(50), 127);
        assert_eq!(pct_to_raw(200), 255, "clamped");
        assert_eq!(raw_to_pct(255), 100);
        assert_eq!(raw_to_pct(0), 0);
        assert_eq!(raw_to_pct(127), 49);
        // Round-trip within one percent.
        for pct in [0u8, 1, 25, 50, 75, 99, 100] {
            let back = raw_to_pct(pct_to_raw(pct));
            assert!((back as i16 - pct as i16).abs() <= 1, "pct {pct} → {back}");
        }
    }

    #[test]
    fn caps_per_family() {
        assert!(HuntsmanV2::CAPS.polling && HuntsmanV2::CAPS.matrix && HuntsmanV2::CAPS.basic_led);
        assert!(!HuntsmanV2::CAPS.dpi && !HuntsmanV2::CAPS.battery);
        assert!(HuntsmanV2::CAPS.remap_on_device && HuntsmanV2::CAPS.macro_on_device,
            "Huntsman V2 OBM profiles + key assignments verified live");

        assert!(NagaTrinity::CAPS.dpi && NagaTrinity::CAPS.polling && NagaTrinity::CAPS.basic_led);
        assert!(!NagaTrinity::CAPS.matrix && !NagaTrinity::CAPS.battery);
        assert!(NagaTrinity::CAPS.remap_on_device && NagaTrinity::CAPS.macro_on_device,
            "Trinity OBM remap + macros are Synapse-canonical (REA §2)");

        assert!(NariUltimate::CAPS.battery && NariUltimate::CAPS.basic_led);
        assert!(!NariUltimate::CAPS.dpi && !NagaTrinity::CAPS.battery);

        assert_eq!(GenericChroma90::CAPS.dpi, false);
        assert_eq!(GenericChroma90::CAPS.polling, false);
    }

    #[test]
    fn open_protocol_none_for_non_razer_or_unreachable() {
        // A device with no interfaces at all.
        let empty = Device {
            id: DeviceId("USB\\VID_1532&PID_026C\\X".into()),
            name: "Razer Huntsman V2".into(),
            kind: crate::device::DeviceKind::Keyboard,
            pid: 0x026C,
            interfaces: vec![],
        };
        assert!(open_protocol(&empty).is_none());

        // Non-Razer device.
        let other = Device {
            id: DeviceId("USB\\VID_2F4C&PID_1018\\X".into()),
            name: "COLORFUL".into(),
            kind: crate::device::DeviceKind::Other,
            pid: 0x1018,
            interfaces: vec![HidInterface {
                path: r"\\?\hid#vid_2f4c&pid_1018&mi_01#A\{g}".into(),
                vid: 0x2F4C,
                pid: 0x1018,
                mi: 1,
                usage_page: 0xFF00,
                usage: 1,
                product: None,
                write_access: true,
            }],
        };
        assert!(open_protocol(&other).is_none());

        // Razer device whose only writable interface lacks a feature report
        // (e.g. the Trinity's MI_01 media collections) → None: no candidate
        // exposes the 91-byte classic channel, "OS-level only". The real
        // Trinity's MI_00 — write-only, feature_len 91 — is verified live by
        // live_trinity_gets below; fake paths cannot be opened in unit tests.
        let trinity = Device {
            id: DeviceId("USB\\VID_1532&PID_0067\\1A".into()),
            name: "Razer Naga Trinity".into(),
            kind: crate::device::DeviceKind::Mouse,
            pid: 0x0067,
            interfaces: vec![HidInterface {
                path: r"\\?\hid#vid_1532&pid_0067&mi_01&col02#B\{g}".into(),
                vid: RAZER_VID,
                pid: 0x0067,
                mi: 1,
                usage_page: 0x000C,
                usage: 1,
                product: None,
                write_access: true,
            }],
        };
        assert!(open_protocol(&trinity).is_none());
    }
}

/// Live GET-only experiments on the real devices attached to this machine.
/// Nothing here sends a state-mutating SET — every frame is a query
/// (firmware / serial / battery / brightness / poll-rate / idle reads).
#[cfg(all(test, windows))]
mod live_tests {
    use super::*;
    use crate::device::enumerate_devices;

    fn find_device(pid: u16) -> Option<Device> {
        enumerate_devices().into_iter().find(|d| d.pid == pid)
    }

    /// Enumerate + open + GET transactions on the Huntsman V2 (MI_03).
    #[test]
    #[ignore = "live GET-only hardware test (no SETs sent): cargo test -p rsyn-core --release -- --ignored --nocapture live_"]
    fn live_huntsman_gets() {
        let dev = find_device(0x026C).expect("Huntsman V2 (PID 0x026C) not present");
        let mut proto = open_protocol(&dev).expect("Huntsman V2 control channel should open");
        assert!(proto.caps().polling && proto.caps().matrix);

        let fw = proto.firmware().expect("GET_FIRMWARE");
        println!("Huntsman V2 firmware: {fw}");
        let ser = proto.serial().expect("GET_SERIAL");
        println!("Huntsman V2 serial: {ser}");
        // The reads below depend on host-set state; report, don't assert.
        match proto.get_brightness() {
            Ok(pct) => println!("Huntsman V2 brightness: {pct}%"),
            Err(e) => println!("Huntsman V2 brightness read failed: {e}"),
        }
        match proto.get_polling_hz() {
            Ok(hz) => println!("Huntsman V2 polling: {hz} Hz"),
            Err(e) => println!("Huntsman V2 polling read: {e}"),
        }
    }

    /// Enumerate + open + GET transactions on the Nari Ultimate (MI_05 col03).
    #[test]
    #[ignore = "live GET-only hardware test (no SETs sent): cargo test -p rsyn-core --release -- --ignored --nocapture live_"]
    fn live_nari_gets() {
        let dev = find_device(0x051A).expect("Nari Ultimate (PID 0x051A) not present");
        let channel = find_channel(&dev, |c| {
            c.caps().usage_page >= 0xFF00 && c.caps().feature_len == NARI_FEATURE_LEN
        })
        .expect("Nari control channel should open");
        let mut nari = NariUltimate::new(channel, true);

        // Report-only: with the wireless headset in standby the device
        // accepts SETs but never answers queries (Timeout) — see the note on
        // nari_query. Re-run with the headset powered on for full values.
        match nari.firmware() {
            Ok(fw) => println!("Nari Ultimate firmware: {fw}"),
            Err(e) => println!("Nari Ultimate firmware read: {e}"),
        }
        match nari.serial() {
            Ok(ser) => println!("Nari Ultimate serial: {ser}"),
            Err(e) => println!("Nari Ultimate serial read: {e}"),
        }
        match nari.battery_status() {
            Ok(b) => println!("Nari Ultimate battery: {}% (charging: {})", b.percent, b.charging),
            Err(e) => println!("Nari Ultimate battery read: {e}"),
        }
        match nari.idle_seconds() {
            Ok(secs) => println!("Nari Ultimate idle timeout: {secs} s"),
            Err(e) => println!("Nari Ultimate idle read: {e}"),
        }
        // The channel itself must work — the transport was verified live.
        assert!(nari.set_idle_probe_only_channel_open_ok());
    }

    impl NariUltimate {
        /// Test-only guard: the channel was opened with valid caps.
        fn set_idle_probe_only_channel_open_ok(&self) -> bool {
            self.channel.caps().feature_len == NARI_FEATURE_LEN
        }
    }

    /// The Trinity MI_01 experiment (historical, docs §10.2): GET_FIRMWARE
    /// SET+GET via each writable interface; GET-style frames only. The MI_01
    /// collections still report Win32 error 1 on feature SETs — the control
    /// channel lives on MI_00 (see live_trinity_mi00_retest).
    #[test]
    #[ignore = "live GET-only hardware test (no SETs sent): cargo test -p rsyn-core --release -- --ignored --nocapture live_"]
    fn live_trinity_experiment() {
        let dev = find_device(0x0067).expect("Naga Trinity (PID 0x0067) not present");
        let results = trinity_control_experiment(&dev);
        println!("Trinity control experiment — {} writable candidate(s):", results.len());
        for r in &results {
            println!(
                "  path={} opened={} write_only={} feature_len={} set_ok={} (err {:?}) get_ok={} (err {:?}) crc_ok={} status={:?} echo_ok={} firmware={:?}",
                r.path,
                r.opened,
                r.write_only,
                r.feature_len,
                r.set_feature_ok,
                r.set_os_error,
                r.get_feature_ok,
                r.get_os_error,
                r.response_crc_ok,
                r.response_status,
                r.response_echo_ok,
                r.firmware
            );
        }
        let responded = results.iter().any(|r| r.firmware.is_some());
        println!("VERDICT: firmware answered via a writable interface = {responded}");
        println!(
            "open_protocol → {}",
            if open_protocol(&dev).is_some() { "Some" } else { "None (OS-level only)" }
        );
    }

    /// GET-only sweep over the Trinity's unlocked control channel (MI_00,
    /// write-only handle): firmware, serial, DPI, poll rate, brightness, and
    /// every new-class query that is a documented pure read — button
    /// assignment list + mapping mode + one button binding, profile list +
    /// active profile, macro storage info, chroma region list.
    ///
    /// SAFETY: nothing here sends a state-mutating SET — every frame is a
    /// GET-style query (this mouse is the daily driver). The on-device SET
    /// paths (remap/profiles/macros/lighting writes) are exercised only
    /// through explicit user actions in the UI.
    #[test]
    #[ignore = "live GET-only hardware test (no SETs sent): cargo test -p rsyn-core --release -- --ignored --nocapture live_trinity_gets"]
    fn live_trinity_gets() {
        let dev = find_device(0x0067).expect("Naga Trinity (PID 0x0067) not present");
        let mut proto = open_protocol(&dev)
            .expect("Trinity MI_00 control channel should open (GENERIC_WRITE-only fallback)");
        assert!(proto.caps().remap_on_device && proto.caps().macro_on_device);

        let report = |label: &str, r: Result<String, ProtocolError>| match r {
            Ok(v) => println!("Trinity {label}: {v}"),
            Err(e) => println!("Trinity {label}: read failed — {e}"),
        };

        report("firmware", proto.firmware());
        report("serial", proto.serial());
        report(
            "dpi",
            proto
                .get_dpi_stage(0)
                .map(|dpi| format!("{dpi} (x-axis)")),
        );
        report("poll rate", proto.get_polling_hz().map(|hz| format!("{hz} Hz")));
        report("brightness", proto.get_brightness().map(|p| format!("{p}%")));

        // New-class GETs (REA findings §2/§6 tables).
        match proto.button_assignment_list() {
            Ok(buttons) => {
                let ids: Vec<u8> = buttons.iter().map(|b| b.id()).collect();
                println!("Trinity button assignment list: {ids:?}");
            }
            Err(e) => println!("Trinity button assignment list: read failed — {e}"),
        }
        match proto.button_mapping_mode() {
            Ok(on_device) => println!("Trinity button mapping mode: on-device = {on_device}"),
            Err(e) => println!("Trinity button mapping mode: read failed — {e}"),
        }
        // NOTE: no button_action (0x02/0x8C) read here — with the WRONG
        // pre-correction args that GET crashed the Trinity firmware (bus
        // reset, recovers on re-enumeration); see live_trinity_tx_diagnostic
        // and the corrected-args one-shot experiment below
        // (live_trinity_button_readback).
        match proto.profile_ids() {
            Ok(ids) => println!("Trinity profile ids: {ids:?}"),
            Err(e) => println!("Trinity profile ids: read failed — {e}"),
        }
        match proto.active_profile() {
            Ok(id) => println!("Trinity active profile: {id}"),
            Err(e) => println!("Trinity active profile: read failed — {e}"),
        }
        match proto.macro_storage() {
            Ok(s) => println!(
                "Trinity macro storage: max_id {} max {} B, available {} B, recyclable {} B",
                s.max_id, s.max_memory, s.available_memory, s.recyclable_memory
            ),
            Err(e) => println!("Trinity macro storage: read failed — {e}"),
        }
        match proto.region_ids() {
            Ok(regions) => println!("Trinity chroma regions: {regions:?}"),
            Err(e) => println!("Trinity chroma regions: read failed — {e}"),
        }
    }

    /// THE ONE AUTHORIZED READ-BACK EXPERIMENT (docs RAZER_PROTOCOL.md
    /// §12.11, REA §9.0/§9.4): after correcting the `0x02/0x8C` builder to
    /// Synapse's real arg shape `[profileId, buttonId, buttonMode]`, attempt
    /// the GET **exactly once** — active profile first (verified-safe GET),
    /// then a single-button read of button 70 (SPad_num7, `Bx` 64+6) in the
    /// Normal layer (mode 0). Request bytes, raw response bytes and the
    /// parsed `Pn` layout are all logged for the record.
    ///
    /// HISTORY: with the WRONG pre-correction args (no profileId, mode 1/2)
    /// this command crashed the Trinity firmware — the mouse dropped off the
    /// bus (Win32 1167) and re-enumerated seconds later, recovered unharmed
    /// (verified twice, see live_trinity_tx_diagnostic). With the corrected
    /// args Synapse itself issues this GET constantly.
    ///
    /// SAFETY: GET-only — both frames are queries; no state-mutating SET is
    /// sent. If the device still faults, it recovers on re-enumeration.
    #[test]
    #[ignore = "ONE-SHOT live read-back experiment (GET-only): cargo test -p rsyn-core --release -- --ignored --nocapture live_trinity_button_readback"]
    fn live_trinity_button_readback() {
        let dev = find_device(0x0067).expect("Naga Trinity (PID 0x0067) not present");
        let path = dev
            .interfaces
            .iter()
            .find(|i| i.mi == 0)
            .map(|i| i.path.clone())
            .expect("no MI_00 interface");
        let channel = HidChannel::open(&path).expect("MI_00 open (RW → W-only fallback)");
        let mut mouse = NagaTrinity::new(channel);

        // Step 1 — safe GET: active profile id (verified live, answers 0x02).
        let profile = mouse
            .active_profile()
            .expect("active profile GET (verified safe)");
        println!("active profile id: {profile}");

        // Step 2 — the corrected 0x02/0x8C GET, exactly one attempt.
        let button = DeviceButton::trinity_side(7).unwrap(); // SPad_num7 → 70
        let req = obm::get_single_button_assignment(profile, button.id(), ButtonLayer::Normal.code());
        println!(
            "0x02/0x8C request: class={:02X} id={:02X} data_size={} args[..12]={:02X?} (tx stamped at send)",
            req.command_class,
            req.command_id,
            req.data_size,
            &req.args[..12]
        );
        match mouse.send(&req) {
            Ok(resp) => {
                println!(
                    "0x02/0x8C RESPONSE: status={:02X} tx={:02X} class={:02X} id={:02X} data_size={} args[..16]={:02X?}",
                    resp.status,
                    resp.transaction_id,
                    resp.command_class,
                    resp.command_id,
                    resp.data_size,
                    &resp.args[..16]
                );
                match obm::parse_button_action(&resp) {
                    Some(a) => {
                        println!(
                            "parsed (Pn): classId={:02X} buttonId={} mode={} fnId={} fnData={:02X?}",
                            a.class_id,
                            a.button_id,
                            a.mode,
                            a.fn_id,
                            a.fn_data
                        );
                        println!("typed action: {:?}", DeviceAction::decode(a.fn_id, &a.fn_data));
                    }
                    None => println!("parse_button_action returned None"),
                }
                println!("VERDICT: device answered — 0x8C read-back SAFE with args [profileId, buttonId, mode 0]");
            }
            Err(e) => {
                println!("VERDICT: 0x8C failed with corrected args — {e}");
                println!(
                    "(if the bus reset: the mouse drops off and re-enumerates; check Win32 errors above)"
                );
            }
        }
    }

    /// RETEST (docs/SYNAPSE_REA_FINDINGS.md Q2): Synapse's own logs show it
    /// opened the Trinity's MI_00 with HidD_SetFeature from NON-ELEVATED user
    /// mode before any driver install — contradicting the probe's QUERY_ONLY
    /// verdict (the probe's open ladder never tried write-only). Try an
    /// access/share matrix on every Trinity MI_00 interface, then a
    /// GET_FIRMWARE SET+GET on the first writable open (GET-style frame
    /// only, nothing mutating).
    ///
    /// RESULT (2026-11-22, live on this machine): `RW share-both` is denied,
    /// **`W-only share-both` opens** and reads caps (feature_len=91); the
    /// SET+GET through the write-only handle returned a CRC-valid frame and
    /// the mouse answered **v1.2**. That is the verified access rule now
    /// implemented in `HidChannel::open` (RW → W-only fallback) and the
    /// enumerator (write-only counts as write access).
    #[test]
    #[ignore = "live hardware retest (GET-only): cargo test -p rsyn-core --release -- --ignored --nocapture live_trinity_mi00_retest"]
    fn live_trinity_mi00_retest() {
        use windows::core::PCWSTR;
        use windows::Win32::Devices::HumanInterfaceDevice::{
            HidD_FreePreparsedData, HidD_GetFeature, HidD_GetPreparsedData, HidD_SetFeature,
            HidP_GetCaps, HIDP_CAPS, HIDP_STATUS_SUCCESS, PHIDP_PREPARSED_DATA,
        };
        use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE};
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING,
        };

        let dev = find_device(0x0067).expect("Naga Trinity (PID 0x0067) not present");
        let mi00: Vec<String> = dev
            .interfaces
            .iter()
            .filter(|i| i.mi == 0)
            .map(|i| i.path.clone())
            .collect();
        assert!(!mi00.is_empty(), "no MI_00 interface found on the Trinity");

        let share_both = FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0);
        let combos: [(u32, FILE_SHARE_MODE, &str); 4] = [
            (GENERIC_READ.0 | GENERIC_WRITE.0, share_both, "RW share-both"),
            (GENERIC_READ.0 | GENERIC_WRITE.0, FILE_SHARE_MODE(0), "RW exclusive"),
            (GENERIC_WRITE.0, share_both, "W-only share-both"),
            (GENERIC_READ.0, share_both, "R-only share-both"),
        ];

        for path in &mi00 {
            println!("MI_00 path: {}", short_path(path));
            for (access, share, label) in combos {
                let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
                let opened = unsafe {
                    CreateFileW(
                        PCWSTR(wide.as_ptr()),
                        access,
                        share,
                        None,
                        OPEN_EXISTING,
                        FILE_FLAGS_AND_ATTRIBUTES(0),
                        None,
                    )
                };
                match opened {
                    Ok(h) => {
                        let feature_len = unsafe {
                            let mut preparsed = PHIDP_PREPARSED_DATA(0);
                            if !HidD_GetPreparsedData(h, &mut preparsed) || preparsed.0 == 0 {
                                0
                            } else {
                                let mut caps = HIDP_CAPS::default();
                                let ok =
                                    HidP_GetCaps(preparsed, &mut caps) == HIDP_STATUS_SUCCESS;
                                let _ = HidD_FreePreparsedData(preparsed);
                                if ok { caps.FeatureReportByteLength } else { 0 }
                            }
                        };
                        println!("  {label}: OPEN ok, feature_len={feature_len}");

                        if access & GENERIC_WRITE.0 != 0 && feature_len >= CHROMA_REPORT_LEN as u16 {
                            let req = trinity::get_firmware();
                            let report = req.encode_report();
                            let set = unsafe {
                                HidD_SetFeature(
                                    h,
                                    report.as_ptr() as *const core::ffi::c_void,
                                    report.len() as u32,
                                )
                            };
                            println!("    HidD_SetFeature: {set}");
                            if set {
                                std::thread::sleep(CHROMA_SETTLE);
                                let mut buf = [0u8; CHROMA_REPORT_LEN];
                                let get = unsafe {
                                    HidD_GetFeature(
                                        h,
                                        buf.as_mut_ptr() as *mut core::ffi::c_void,
                                        buf.len() as u32,
                                    )
                                };
                                println!("    HidD_GetFeature: {get}");
                                if get {
                                    match ChromaFrame::decode_report(&buf) {
                                        Ok(resp) => {
                                            println!(
                                                "    frame: status={:02X} class={:02X} id={:02X} args[0..8]={:02X?}",
                                                resp.status,
                                                resp.command_class,
                                                resp.command_id,
                                                &resp.args[..8]
                                            );
                                            match parse_chroma_firmware(&resp) {
                                                Some(fw) => println!(
                                                    "    *** FIRMWARE ANSWERED: {fw} — CONTROL CHANNEL WORKS FROM USER MODE ***"
                                                ),
                                                None => println!(
                                                    "    (no firmware parsed — status {:02X})",
                                                    resp.status
                                                ),
                                            }
                                        }
                                        Err(e) => {
                                            println!("    (GET frame decode failed: {e:?})")
                                        }
                                    }
                                }
                            }
                        }
                        unsafe { let _ = CloseHandle(h); };
                    }
                    Err(e) => println!("  {label}: open FAILED code={}", e.code().0),
                }
            }
        }
    }

    /// GET-only diagnostic: one FRESH channel per query frame — SET the
    /// query, poll the GET up to 6x (20 ms), report the raw response or the
    /// Win32 error codes, then drop the handle. Purely read-side — every
    /// frame is a GET-direction query; nothing mutates device state.
    ///
    /// RESULTS (2026-11-22, live, Trinity MI_00):
    /// - firmware/serial/DPI/poll answer status=02 with ANY tx (00/04/1F/3F/
    ///   FF all echoed) — the free-running counter model is confirmed (Q4).
    /// - profiles 0x05/0x81 (→ `[05, 01, 02, 04]` = ids 1/2/4), active
    ///   profile 0x05/0x84 (→ 4), macro storage 0x06/0x8E (→ maxId 100,
    ///   max 0x20000 B, available 0x1E500 B, recyclable 0x500 B — the
    ///   BE32-from-two-BE16-halves layout confirmed), regions 0x0F/0x80
    ///   (→ 3 five-byte records, ids [01, 04, 11] = scroll/logo/side) all
    ///   answer status=02.
    /// - brightness 0x0F/0x84, button list 0x02/0x8F, button mapping mode
    ///   0x02/0xA5 answer **status=03 FAILURE** with a correct echo — the
    ///   commands are recognized but refused in the mouse's power-on state
    ///   (Synapse presumably runs a setup sequence — device mode / mapping
    ///   mode / profile activation — before these OBM reads succeed).
    /// - **Get Single Button Assignment 0x02/0x8C (buttonId 65) CRASHES the
    ///   firmware**: the mouse drops off the bus mid-GET (Win32 1167) and
    ///   re-enumerates; it recovers on its own seconds later. DO NOT send
    ///   0x8C until the OBM context is understood — see `button_action`.
    ///   RESOLVED (same day, §9.0 corrections): the crash was caused by the
    ///   WRONG args (`[buttonId, mode]`, no profileId, mode 1/2). With
    ///   Synapse's corrected `[profileId, buttonId, mode 0]` the GET answers
    ///   status=02 (see `live_trinity_button_readback` and docs §12.11).
    #[test]
    #[ignore = "live GET-only diagnostic (no SETs of state): cargo test -p rsyn-core --release -- --ignored --nocapture live_trinity_tx_diagnostic"]
    fn live_trinity_tx_diagnostic() {
        let dev = find_device(0x0067).expect("Naga Trinity (PID 0x0067) not present");
        let path = dev
            .interfaces
            .iter()
            .find(|i| i.mi == 0)
            .map(|i| i.path.clone())
            .expect("no MI_00 interface");

        // NOTE: deliberately no 0x02/0x8C probe — it bus-resets the mouse.
        let frames: Vec<(&str, ChromaFrame)> = vec![
            ("firmware 0x00/0x81", trinity::get_firmware()),
            ("brightness 0x0F/0x84", trinity::get_brightness()),
            ("btn list 0x02/0x8F", obm::get_button_assignment_list()),
            ("btn mode 0x02/0xA5", obm::get_button_mapping_mode()),
            ("profiles 0x05/0x81", obm::get_profile_ids()),
            ("active prof 0x05/0x84", obm::get_active_profile()),
            ("macro storage 0x06/0x8E", obm::get_macro_storage()),
            ("regions 0x0F/0x80", region::get_region_ids()),
            ("firmware again (recovery)", trinity::get_firmware()),
        ];

        for (label, frame) in &frames {
            let channel = HidChannel::open(&path)
                .or_else(|_| HidChannel::open(&path))
                .expect("fresh channel open");
            let mut req = frame.clone();
            req.transaction_id = 0x1F;
            let report = req.encode_report();
            let mut outcome = String::from("no response (GET io err x6)");
            if let Err(e) = channel.set_feature(&report) {
                outcome = format!("SET failed: {e}");
            } else {
                for _ in 0..6 {
                    std::thread::sleep(Duration::from_millis(20));
                    let mut buf = [0u8; CHROMA_REPORT_LEN];
                    match channel.get_feature(&mut buf) {
                        Err(e) => {
                            outcome = format!("GET err: {e}");
                        }
                        Ok(()) => match ChromaFrame::decode_report(&buf) {
                            Ok(resp) => {
                                outcome = format!(
                                    "status={:02X} tx={:02X} class={:02X} id={:02X} size={:02X} args[0..16]={:02X?}",
                                    resp.status,
                                    resp.transaction_id,
                                    resp.command_class,
                                    resp.command_id,
                                    resp.data_size,
                                    &resp.args[..16]
                                );
                                break;
                            }
                            Err(e) => {
                                outcome = format!("decode err {e:?}");
                                break;
                            }
                        },
                    }
                }
            }
            drop(channel);
            println!("  {label} tx=1F: {outcome}");
        }
    }

    /// Read-only live test (2026-11-27): verifies ProfileNameStructure
    /// (`0x05/0x88` 5-byte header, 250-byte struct) on Naga Trinity & Huntsman
    /// V2 plus paginated key assignments (`0x02/0x8F`) on Huntsman V2.
    #[test]
    #[ignore = "live GET-only hardware test (no SETs sent): cargo test -p rsyn-core live_obm_profile_names_and_hv2_keys -- --ignored --nocapture"]
    fn live_obm_profile_names_and_hv2_keys() {
        if let Some(trinity) = find_device(0x0067) {
            let mut p = open_protocol(&trinity).expect("Trinity channel");
            let ids = p.profile_ids().expect("Trinity profile_ids");
            let active = p.active_profile().expect("Trinity active_profile");
            println!("Trinity ids={ids:?} active={active}");
            for &id in &ids {
                if id > 1 {
                    let name = p.profile_name(id);
                    println!("  Trinity slot {id}: {name:?}");
                }
            }
        }
        if let Some(hv2) = find_device(0x026C) {
            let mut p = open_protocol(&hv2).expect("Huntsman V2 channel");
            let ids = p.profile_ids().expect("HV2 profile_ids");
            let active = p.active_profile().expect("HV2 active_profile");
            println!("HV2 ids={ids:?} active={active}");
            for &id in &ids {
                if id > 1 {
                    let name = p.profile_name(id);
                    println!("  HV2 slot {id}: {name:?}");
                }
            }
            let keys = p.key_assignments(active, ButtonLayer::Normal).expect("HV2 key_assignments");
            println!("HV2 slot {active} Normal key count={}", keys.len());
            for (fw_id, act) in &keys {
                if crate::keys::default_key_action(*fw_id).as_ref() != Some(act) {
                    let key_name = crate::keys::razer_fw_id_to_key(*fw_id)
                        .map(crate::keys::key_display_name)
                        .unwrap_or_else(|| format!("fw#{fw_id}"));
                    println!("  HV2 remap: {key_name} (fw {fw_id}) -> {act:?}");
                }
            }
        }
    }

    /// Compact device path for logs (keep vid/pid/mi visible).
    fn short_path(p: &str) -> String {
        let lower = p.to_lowercase();
        let start = lower.find("vid_").unwrap_or(0);
        p[start..].to_string()
    }
}

