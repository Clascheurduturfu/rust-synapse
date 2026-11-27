//! Command builders for the three supported devices
//! (`docs/RAZER_PROTOCOL.md` §7-§8; byte layouts are cited per function).
//!
//! Pure construction — nothing here touches hardware. Transaction IDs follow
//! the per-device tables in §6/§7 (also §4.2): Huntsman V2 uses `0x1F` for
//! lighting/polling and `0xFF` for fw/serial/device-mode; Trinity uses `0xFF`
//! for fw/serial/DPI/poll, `0x1F` for lighting and `0x3F` for brightness.
//! These are OpenRazer conventions (§4.2 aliases); the transport stamps a
//! free-running 5-bit counter over the frame's tx at send time (Synapse's
//! model, REA findings §5/Q4).
//!
//! Beyond the per-device modules, `obm` holds the Synapse-canonical
//! on-board-memory families (button remap 0x02 / profiles 0x05 / macros
//! 0x06, `docs/SYNAPSE_REA_FINDINGS.md` §2) and `region` the generic
//! per-profile/region lighting model (0x0F) + class 0x03 LED parameters
//! (findings §6).

use crate::frame::{ChromaFrame, VARSTORE};

pub mod huntsman {
    //! Huntsman V2 (PID 0x026C) command set — §7.1, §7.2, §7.4.
    use super::*;
    use crate::frame::NOSTORE;

    /// fw/serial/device-mode/macro LED (§4.2, ORK).
    pub const TX_LEGACY: u8 = 0xFF;
    /// extended-matrix lighting, brightness, polling, game LED (§4.2, ORK).
    pub const TX_KBD: u8 = 0x1F;

    // LED ids (razercommon.h:36-57, §7).
    pub const LED_BACKLIGHT: u8 = 0x05;
    pub const LED_MACRO: u8 = 0x07;
    pub const LED_GAME: u8 = 0x08;

    /// Full-size matrix (ORKBD-PY:571): 6 rows x 22 columns.
    pub const MATRIX_ROWS: usize = 6;
    pub const MATRIX_COLS: usize = 22;

    pub fn get_firmware() -> ChromaFrame {
        ChromaFrame::request(TX_LEGACY, 0x00, 0x81, 0x02)
    }
    pub fn get_serial() -> ChromaFrame {
        ChromaFrame::request(TX_LEGACY, 0x00, 0x82, 0x16)
    }
    pub fn get_device_mode() -> ChromaFrame {
        ChromaFrame::request(TX_LEGACY, 0x00, 0x84, 0x02)
    }
    /// mode: 0x00 normal, 0x03 driver (§7.1).
    pub fn set_device_mode(mode: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_LEGACY, 0x00, 0x04, 0x02);
        f.args[0] = mode;
        f.args[1] = 0x00;
        f
    }

    /// Polling-rate v2 bitmask (§7.4, ORCHROMA:1126-1186): set = `0x00/0x40`,
    /// args `[arg, mask]` (HV2 sends `arg=0x00`, ORK:4874).
    pub fn set_poll_rate_mask(arg: u8, mask: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_KBD, 0x00, 0x40, 0x02);
        f.args[0] = arg;
        f.args[1] = mask;
        f
    }
    pub fn get_poll_rate_mask() -> ChromaFrame {
        ChromaFrame::request(TX_KBD, 0x00, 0xC0, 0x01)
    }

    /// Supported rates (ORKBD-PY:570): 125..8000 Hz → one-hot mask (§7.4).
    pub fn hz_to_poll_mask(hz: u16) -> Option<u8> {
        match hz {
            8000 => Some(0x01),
            4000 => Some(0x02),
            2000 => Some(0x04),
            1000 => Some(0x08),
            500 => Some(0x10),
            250 => Some(0x20),
            125 => Some(0x40),
            _ => None,
        }
    }

    /// Mask → Hz (lowest set bit). Returns `None` for multi-bit/zero masks.
    pub fn poll_mask_to_hz(mask: u8) -> Option<u16> {
        match mask {
            0x01 => Some(8000),
            0x02 => Some(4000),
            0x04 => Some(2000),
            0x08 => Some(1000),
            0x10 => Some(500),
            0x20 => Some(250),
            0x40 => Some(125),
            _ => None,
        }
    }

    /// Extended-matrix effects — class `0x0F/0x02`, args
    /// `[varstore=0x01, led=0x05 (backlight), effect, …]`, tx `0x1F` (§7.4).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum MatrixEffect {
        None,
        Static { r: u8, g: u8, b: u8 },
        Spectrum,
        /// dir 0x01/0x02, speed constant 0x28 (lower = faster).
        Wave { dir: u8 },
        /// speed 1..=4.
        Reactive { speed: u8, r: u8, g: u8, b: u8 },
        BreathRandom,
        BreathSingle { r: u8, g: u8, b: u8 },
        BreathDual { r1: u8, g1: u8, b1: u8, r2: u8, g2: u8, b2: u8 },
        /// speed 1..=3.
        StarlightRandom { speed: u8 },
        StarlightSingle { speed: u8, r: u8, g: u8, b: u8 },
        StarlightDual { speed: u8, r1: u8, g1: u8, b1: u8, r2: u8, g2: u8, b2: u8 },
    }

    impl MatrixEffect {
        /// (effect_id, data_size) per the §7.4 table.
        fn header(self) -> (u8, u8) {
            match self {
                MatrixEffect::None => (0x00, 0x06),
                MatrixEffect::Static { .. } => (0x01, 0x09),
                MatrixEffect::Spectrum => (0x03, 0x06),
                MatrixEffect::Wave { .. } => (0x04, 0x06),
                MatrixEffect::Reactive { .. } => (0x05, 0x09),
                MatrixEffect::BreathRandom => (0x02, 0x06),
                MatrixEffect::BreathSingle { .. } => (0x02, 0x09),
                MatrixEffect::BreathDual { .. } => (0x02, 0x0C),
                MatrixEffect::StarlightRandom { .. } => (0x07, 0x06),
                MatrixEffect::StarlightSingle { .. } => (0x07, 0x09),
                MatrixEffect::StarlightDual { .. } => (0x07, 0x0C),
            }
        }
    }

    pub fn matrix_effect(effect: MatrixEffect) -> ChromaFrame {
        let (effect_id, size) = effect.header();
        let mut f = ChromaFrame::request(TX_KBD, 0x0F, 0x02, size);
        f.args[0] = VARSTORE;
        f.args[1] = LED_BACKLIGHT;
        f.args[2] = effect_id;
        match effect {
            MatrixEffect::None => {}
            MatrixEffect::Static { r, g, b } => {
                f.args[5] = 0x01;
                f.args[6..9].copy_from_slice(&[r, g, b]);
            }
            MatrixEffect::Spectrum => {}
            MatrixEffect::Wave { dir } => {
                f.args[3] = dir.min(2);
                f.args[4] = 0x28;
            }
            MatrixEffect::Reactive { speed, r, g, b } => {
                f.args[4] = speed.clamp(1, 4);
                f.args[5] = 0x01;
                f.args[6..9].copy_from_slice(&[r, g, b]);
            }
            MatrixEffect::BreathRandom => {}
            MatrixEffect::BreathSingle { r, g, b } => {
                f.args[3] = 0x01;
                f.args[5] = 0x01;
                f.args[6..9].copy_from_slice(&[r, g, b]);
            }
            MatrixEffect::BreathDual { r1, g1, b1, r2, g2, b2 } => {
                f.args[3] = 0x02;
                f.args[5] = 0x02;
                f.args[6..12].copy_from_slice(&[r1, g1, b1, r2, g2, b2]);
            }
            MatrixEffect::StarlightRandom { speed } => {
                f.args[4] = speed.clamp(1, 3);
            }
            MatrixEffect::StarlightSingle { speed, r, g, b } => {
                f.args[4] = speed.clamp(1, 3);
                f.args[5] = 0x01;
                f.args[6..9].copy_from_slice(&[r, g, b]);
            }
            MatrixEffect::StarlightDual { speed, r1, g1, b1, r2, g2, b2 } => {
                f.args[4] = speed.clamp(1, 3);
                f.args[5] = 0x02;
                f.args[6..12].copy_from_slice(&[r1, g1, b1, r2, g2, b2]);
            }
        }
        f
    }

    /// Custom-frame mode (§7.4 last row): note varstore/led are `0x00` here,
    /// data_size `0x0C`, args `00 00 08 00 …`.
    pub fn custom_frame_mode() -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_KBD, 0x0F, 0x02, 0x0C);
        f.args[2] = 0x08;
        f
    }

    /// One matrix row — class `0x0F/0x03`, data_size `0x47`, args
    /// `[00 00, row, start_col, stop_col, rgb…]`, start/stop inclusive
    /// (§7.4, ORCHROMA:746-776).
    pub fn matrix_row(row: u8, start: u8, stop: u8, rgb: &[u8]) -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_KBD, 0x0F, 0x03, 0x47);
        f.args[2] = row;
        f.args[3] = start;
        f.args[4] = stop;
        let n = rgb.len().min(f.args.len() - 5);
        f.args[5..5 + n].copy_from_slice(&rgb[..n]);
        f
    }

    /// Brightness set/get (§7.4, ORCHROMA:709-739): `0x0F/0x04` | `0x0F/0x84`,
    /// size 3, `[varstore, led, brightness]`; get response → brightness at
    /// `args[2]`.
    pub fn set_brightness(brightness: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_KBD, 0x0F, 0x04, 0x03);
        f.args[0] = VARSTORE;
        f.args[1] = LED_BACKLIGHT;
        f.args[2] = brightness;
        f
    }
    pub fn get_brightness() -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_KBD, 0x0F, 0x84, 0x03);
        f.args[0] = VARSTORE;
        f.args[1] = LED_BACKLIGHT;
        f
    }

    /// Classic LED state (§7.2, ORCHROMA:76-202): `0x03/0x00` size 3
    /// `[varstore, led_id, state]`. Game LED uses NOSTORE + tx 0x1F (ORK),
    /// macro LED uses VARSTORE + tx 0xFF.
    pub fn set_led_state(varstore: u8, led: u8, on: bool, tx: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(tx, 0x03, 0x00, 0x03);
        f.args[0] = varstore;
        f.args[1] = led;
        f.args[2] = on as u8;
        f
    }
    pub fn get_led_state(varstore: u8, led: u8, tx: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(tx, 0x03, 0x80, 0x03);
        f.args[0] = varstore;
        f.args[1] = led;
        f
    }
    /// Blinking via SET_LED_EFFECT (`0x03/0x02`, effect 0x01) — ORK:1887.
    pub fn set_led_effect(varstore: u8, led: u8, effect: u8, tx: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(tx, 0x03, 0x02, 0x03);
        f.args[0] = varstore;
        f.args[1] = led;
        f.args[2] = effect;
        f
    }

    pub fn set_game_led(on: bool) -> ChromaFrame {
        set_led_state(NOSTORE, LED_GAME, on, TX_KBD)
    }
    pub fn get_game_led() -> ChromaFrame {
        get_led_state(NOSTORE, LED_GAME, TX_KBD)
    }
    pub fn set_macro_led(on: bool) -> ChromaFrame {
        set_led_state(VARSTORE, LED_MACRO, on, TX_LEGACY)
    }
}

pub mod trinity {
    //! Naga Trinity (PID 0x0067) command set — §7.1, §7.6.
    use super::*;
    use crate::frame::NOSTORE;

    /// fw/serial/device-mode/DPI/poll (§4.2, ORM).
    pub const TX_LEGACY: u8 = 0xFF;
    /// brightness (§7.6, ORM:2401-2424).
    pub const TX_ALT: u8 = 0x3F;
    /// lighting (§7.6).
    pub const TX_LIGHTING: u8 = 0x1F;

    /// Builder clamps 100-50000 (ORCHROMA:1211) but the Trinity hardware max
    /// is 16000 (ORMOUSE-PY:511) — we clamp to the hardware range.
    pub const DPI_MIN: u16 = 100;
    pub const DPI_MAX: u16 = 16000;

    pub fn get_firmware() -> ChromaFrame {
        ChromaFrame::request(TX_LEGACY, 0x00, 0x81, 0x02)
    }
    pub fn get_serial() -> ChromaFrame {
        ChromaFrame::request(TX_LEGACY, 0x00, 0x82, 0x16)
    }
    pub fn get_device_mode() -> ChromaFrame {
        ChromaFrame::request(TX_LEGACY, 0x00, 0x84, 0x02)
    }
    pub fn set_device_mode(mode: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_LEGACY, 0x00, 0x04, 0x02);
        f.args[0] = mode;
        f.args[1] = 0x00;
        f
    }

    /// DPI set (§7.6, ORCHROMA:1211-1241): `0x04/0x05` size 7
    /// `[VARSTORE, x_hi, x_lo, y_hi, y_lo, 0, 0]`, tx 0xFF.
    pub fn set_dpi(dpi_x: u16, dpi_y: u16) -> ChromaFrame {
        let x = dpi_x.clamp(DPI_MIN, DPI_MAX);
        let y = dpi_y.clamp(DPI_MIN, DPI_MAX);
        let mut f = ChromaFrame::request(TX_LEGACY, 0x04, 0x05, 0x07);
        f.args[0] = VARSTORE;
        f.args[1] = (x >> 8) as u8;
        f.args[2] = x as u8;
        f.args[3] = (y >> 8) as u8;
        f.args[4] = y as u8;
        f
    }
    /// DPI get: `0x04/0x85` size 7 `[NOSTORE]`, tx 0xFF; response X at
    /// `args[1..3]`, Y at `args[3..5]` (ORM:2930-2933).
    pub fn get_dpi() -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_LEGACY, 0x04, 0x85, 0x07);
        f.args[0] = NOSTORE;
        f
    }
    pub fn parse_dpi_response(resp: &ChromaFrame) -> Option<(u16, u16)> {
        if resp.command_class != 0x04 || resp.command_id != 0x85 {
            return None;
        }
        Some((
            (u16::from(resp.args[1]) << 8) | u16::from(resp.args[2]),
            (u16::from(resp.args[3]) << 8) | u16::from(resp.args[4]),
        ))
    }

    /// Poll rate v1 codes (§7.6, ORCHROMA:1084-1124).
    pub fn hz_to_legacy_code(hz: u16) -> Option<u8> {
        match hz {
            1000 => Some(0x01),
            500 => Some(0x02),
            125 => Some(0x08),
            _ => None,
        }
    }
    pub fn legacy_code_to_hz(code: u8) -> Option<u16> {
        match code {
            0x01 => Some(1000),
            0x02 => Some(500),
            0x08 => Some(125),
            _ => None,
        }
    }
    pub fn set_poll_rate(code: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_LEGACY, 0x00, 0x05, 0x01);
        f.args[0] = code;
        f
    }
    pub fn get_poll_rate() -> ChromaFrame {
        ChromaFrame::request(TX_LEGACY, 0x00, 0x85, 0x01)
    }

    /// Mode switcher — must precede the static-3-zone packet (§7.6.1,
    /// ORM:1167-1175): `0x0F/0x02` size 6, args `00 00 08 00 00 00`, tx 0x1F.
    pub fn mode_switcher() -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_LIGHTING, 0x0F, 0x02, 0x06);
        // args[0..6] = 00 00 08 00 00 00 (only args[2] is non-zero)
        f.args[2] = 0x08;
        f
    }

    /// Static 3-zone lighting (§7.6.2, ORCHROMA:1444-1464): `0x0F/0x03` size
    /// 0x0E, args `[00 00 00 00 02, scroll rgb, logo rgb, side rgb]`, tx 0x1F.
    pub fn static_zones(scroll: [u8; 3], logo: [u8; 3], side: [u8; 3]) -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_LIGHTING, 0x0F, 0x03, 0x0E);
        f.args[4] = 0x02;
        f.args[5..8].copy_from_slice(&scroll);
        f.args[8..11].copy_from_slice(&logo);
        f.args[11..14].copy_from_slice(&side);
        f
    }

    /// Spectrum builder (§7.6.3) — exists in ORCHROMA but is **not wired**
    /// into OpenRazer for Trinity; behavior UNCERTAIN (doc §12.3).
    pub fn spectrum() -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_LIGHTING, 0x0F, 0x02, 0x06);
        f.args[2] = 0x03;
        f
    }
    /// "None" builder (§7.6.5) — not wired, UNCERTAIN.
    pub fn effect_none() -> ChromaFrame {
        ChromaFrame::request(TX_LIGHTING, 0x0F, 0x02, 0x06)
    }

    /// Brightness set/get (§7.6): `0x0F/0x04` | `0x0F/0x84` size 3
    /// `[0x01, 0x00, brightness]`, tx 0x3F; get → brightness at `args[2]`.
    pub fn set_brightness(brightness: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_ALT, 0x0F, 0x04, 0x03);
        f.args[0] = 0x01;
        f.args[1] = 0x00;
        f.args[2] = brightness;
        f
    }
    pub fn get_brightness() -> ChromaFrame {
        let mut f = ChromaFrame::request(TX_ALT, 0x0F, 0x84, 0x03);
        f.args[0] = 0x01;
        f.args[1] = 0x00;
        f
    }
}

pub mod obm {
    //! On-board-memory (OBM) command families read out of the original
    //! Synapse 4 device library — Synapse-canonical bytes, tables in
    //! `docs/SYNAPSE_REA_FINDINGS.md` §2: button remap (class 0x02), device
    //! profiles (class 0x05), device macros (class 0x06).
    //!
    //! Transport notes from the same source:
    //! - Transaction ids are assigned by the transport (free-running 5-bit
    //!   counter, findings §5) — builders leave the frame's tx at the `0`
    //!   placeholder and `chroma_transaction` stamps it per send.
    //! - The GET-direction bit (id | 0x80) is **not universal**: Get Macro
    //!   Data is issued with plain id `0x04` while Get Macro Storage Info
    //!   uses `0x8E` (findings §2.3). Responses are validated by tx+class+id
    //!   echo, never by asserting the direction bit.
    //!
    //! All of these are state-mutating SETs on real hardware (except where a
    //! function is explicitly a GET) — they are only sent from explicit user
    //! actions in the app layer, never from tests.

    use super::*;

    // -- class 0x02: button assignments (REA §2.1 + §9.0 corrections) -------

    /// Button-mode codes (`args[2]` buttonMode — Synapse's `zN` enum, REA
    /// §9.0: wire values 0/1, **not** the 1/2 first read from §2.1).
    pub const MODE_NORMAL: u8 = 0x00;
    pub const MODE_HYPERSHIFT: u8 = 0x01;

    /// Set Single Button Assignment — class `0x02/0x0C`, **data_size 0x0A**
    /// (Synapse's `setSingleButtonAssignment` passes 10 as the sendCommand
    /// data_size override; REA §9.0). Corrected arg layout:
    ///
    /// - `args[0]` profileId (1-based)
    /// - `args[1]` buttonId — `Bx` enum (§9.2; Trinity side = 64..=75)
    /// - `args[2]` buttonMode — 0 Normal / 1 Hypershift
    /// - `args[3]` fnId — `rA` enum (§9.1)
    /// - `args[4]` fnDataByteSize (0..=5)
    /// - `args[5..9]` fnData (zero-padded)
    ///
    /// fnData longer than 5 bytes is truncated (the catalog's largest
    /// payload is 5). The actuation-threshold area of the earlier §2.1
    /// reading does not exist in this command — the analog-key thresholds
    /// belong to a separate response variant (`Hn` parser, §9.0).
    pub fn set_single_button_assignment(
        profile_id: u8,
        button_id: u8,
        layer: u8,
        fn_id: u8,
        fn_data: &[u8],
    ) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x02, 0x0C, 0x0A);
        f.args[0] = profile_id;
        f.args[1] = button_id;
        f.args[2] = layer;
        f.args[3] = fn_id;
        let n = fn_data.len().min(5);
        f.args[4] = n as u8;
        f.args[5..5 + n].copy_from_slice(&fn_data[..n]);
        f
    }

    /// Get Single Button Assignment — `0x02/0x8C`, data_size 80; request
    /// `[profileId, buttonId, buttonMode]` (REA §9.0). Response (Synapse
    /// parser `Pn`): `[classId, buttonId, mode, fnId, dataSize, fnData[5]]`
    /// — see [`parse_button_action`].
    pub fn get_single_button_assignment(profile_id: u8, button_id: u8, layer: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x02, 0x8C, 80);
        f.args[0] = profile_id;
        f.args[1] = button_id;
        f.args[2] = layer;
        f
    }

    /// Parsed `0x02/0x8C` read-back (Synapse parser `Pn`, REA §9.0).
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ButtonAssignment {
        /// `data[0]` — Pn labels it "classId"; live-observed as the echo of
        /// the request's profileId (2026-11-22: sent profile 4, got 0x04 —
        /// classId would be 0x02).
        pub class_id: u8,
        /// `data[1]` — the queried buttonId (`Bx`).
        pub button_id: u8,
        /// `data[2]` — layer byte. Live note: requesting mode 0 returned
        /// 0x01 — semantics TBD (found-binding layer vs a fixed flag);
        /// request with the layer you intend and treat this byte as
        /// advisory.
        pub mode: u8,
        /// `data[3]` — fnId (`rA`).
        pub fn_id: u8,
        /// `data[4]` — Pn's "dataSize". Live note: observed 0x01 while the
        /// fnData occupied 2 bytes; Pn slices fnData as the full five bytes
        /// regardless, so this is recorded but not used for slicing.
        pub fn_data_size: u8,
        /// `data[5..10]` — fnData payload, five bytes zero-padded (Pn reads
        /// the full `data[5..9]`).
        pub fn_data: Vec<u8>,
    }

    /// Parse a button-assignment read-back (`Pn`: `data[0]=classId,
    /// data[1]=buttonId, data[2]=mode, data[3]=functionId, data[4]=dataSize,
    /// data[5..9]=fnData`).
    pub fn parse_button_action(resp: &ChromaFrame) -> Option<ButtonAssignment> {
        if resp.command_class != 0x02 || resp.command_id != 0x8C {
            return None;
        }
        Some(ButtonAssignment {
            class_id: resp.args[0],
            button_id: resp.args[1],
            mode: resp.args[2],
            fn_id: resp.args[3],
            fn_data_size: resp.args[4],
            fn_data: resp.args[5..10].to_vec(),
        })
    }

    /// Set Single Key Assignment — class `0x02/0x0D`, `data_size 0x0A`
    /// (Synapse keyboard variant of `0x02/0x0C`):
    /// args `[profileId, fwId, buttonMode, fnId, fnDataByteSize, fnData[5]]`.
    pub fn set_single_key_assignment(
        profile_id: u8,
        fw_id: u8,
        layer: u8,
        fn_id: u8,
        fn_data: &[u8],
    ) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x02, 0x0D, 0x0A);
        f.args[0] = profile_id;
        f.args[1] = fw_id;
        f.args[2] = layer;
        f.args[3] = fn_id;
        let n = fn_data.len().min(5);
        f.args[4] = n as u8;
        f.args[5..5 + n].copy_from_slice(&fn_data[..n]);
        f
    }

    /// Get Single Key Assignment — `0x02/0x8D`, `data_size 0x0A`; request
    /// `[profileId, fwId, buttonMode]`. Response uses the same `Ln` / `Pn`
    /// layout as `0x02/0x8C`: `[profileId, fwId, mode, fnId, dataSize, fnData[5]]`.
    pub fn get_single_key_assignment(profile_id: u8, fw_id: u8, layer: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x02, 0x8D, 0x0A);
        f.args[0] = profile_id;
        f.args[1] = fw_id;
        f.args[2] = layer;
        f
    }

    /// Parse a single-key assignment read-back (`0x02/0x8D`, Synapse `Ln`).
    pub fn parse_key_action(resp: &ChromaFrame) -> Option<ButtonAssignment> {
        if resp.command_class != 0x02 || resp.command_id != 0x8D {
            return None;
        }
        Some(ButtonAssignment {
            class_id: resp.args[0],
            button_id: resp.args[1],
            mode: resp.args[2],
            fn_id: resp.args[3],
            fn_data_size: resp.args[4],
            fn_data: resp.args[5..10].to_vec(),
        })
    }

    /// Get Key Assignment List — `0x02/0x8F` (keyboard paginated form),
    /// request `data_size 80`, args `[profileId, buttonMode, startFwId]`.
    pub fn get_key_assignment_list(profile_id: u8, layer: u8, start_fw_id: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x02, 0x8F, 80);
        f.args[0] = profile_id;
        f.args[1] = layer;
        f.args[2] = start_fw_id;
        f
    }

    /// Parse a paginated `0x02/0x8F` keyboard response:
    /// `data_size = 2 + 8*N` (up to 9 entries per packet),
    /// `args[0] = profileId`, `args[1] = mode`, then `N` × 8-byte entries
    /// `[fw_id, fn_id, fn_data_size, fn_data[0..5]]`.
    pub fn parse_key_assignment_list(resp: &ChromaFrame) -> Option<Vec<(u8, u8, Vec<u8>)>> {
        if resp.command_class != 0x02 || resp.command_id != 0x8F {
            return None;
        }
        let dsz = (resp.data_size as usize).min(resp.args.len());
        if dsz < 2 {
            return Some(Vec::new());
        }
        let count = (dsz - 2) / 8;
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let base = 2 + i * 8;
            if base + 8 > resp.args.len() {
                break;
            }
            let fw_id = resp.args[base];
            let fn_id = resp.args[base + 1];
            let data = resp.args[base + 3..base + 8].to_vec();
            out.push((fw_id, fn_id, data));
        }
        Some(out)
    }

    /// Get Button Assignment List — `0x02/0x8F`, data_size 80; response
    /// `data[0]` = total count, `data[1..]` = button ids (findings §2.1).
    pub fn get_button_assignment_list() -> ChromaFrame {
        ChromaFrame::request(0, 0x02, 0x8F, 80)
    }
    /// List-GET count: `data[0]` bounded by the frame's meaningful size —
    /// list responses are `[count, ids…]`, and live responses can under-
    /// report `data_size` relative to the declared count (Trinity profile
    /// list: `data[0]=05` with `data_size=4` — 3 ids follow; clamping keeps
    /// the parse inside the actual payload either way).
    pub(crate) fn list_count(resp: &ChromaFrame) -> usize {        (resp.args[0] as usize)
            .min(resp.meaningful_args().len().saturating_sub(1))
            .min(79)
    }

    pub fn parse_button_assignment_list(resp: &ChromaFrame) -> Option<Vec<u8>> {
        if resp.command_class != 0x02 || resp.command_id != 0x8F {
            return None;
        }
        let total = list_count(resp);
        Some(resp.args[1..1 + total].to_vec())
    }

    /// Set Button Mapping Mode — `0x02/0x25`, size 2 (OBM vs host mode).
    pub fn set_button_mapping_mode(on_device: bool) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x02, 0x25, 2);
        f.args[0] = on_device as u8;
        f
    }
    /// Get Button Mapping Mode — `0x02/0xA5`, size 2.
    pub fn get_button_mapping_mode() -> ChromaFrame {
        ChromaFrame::request(0, 0x02, 0xA5, 2)
    }

    // -- class 0x05: device profiles (REA §2.2) ------------------------------

    /// Get Profiles ID List — `0x05/0x81`, size 80; response `data[0]` =
    /// count, then ids.
    pub fn get_profile_ids() -> ChromaFrame {
        ChromaFrame::request(0, 0x05, 0x81, 80)
    }
    pub fn parse_profile_ids(resp: &ChromaFrame) -> Option<Vec<u8>> {
        if resp.command_class != 0x05 || resp.command_id != 0x81 {
            return None;
        }
        let total = list_count(resp);
        Some(resp.args[1..1 + total].to_vec())
    }

    /// Create New Profile — `0x05/0x02`, size 1, `args[0]` = profileId.
    pub fn create_profile(id: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x05, 0x02, 1);
        f.args[0] = id;
        f
    }
    /// Delete Profile — `0x05/0x03`, size 1.
    pub fn delete_profile(id: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x05, 0x03, 1);
        f.args[0] = id;
        f
    }
    /// Set Active Profile ID — `0x05/0x04`, size 1.
    pub fn set_active_profile(id: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x05, 0x04, 1);
        f.args[0] = id;
        f
    }
    /// Get Active Profile ID — `0x05/0x84`, size 1; id at `args[0]`.
    pub fn get_active_profile() -> ChromaFrame {
        ChromaFrame::request(0, 0x05, 0x84, 1)
    }

    /// Synapse 4's 250-byte `ProfileNameStructure` (`getProfileNameStructure` /
    /// `setProfileNameStructure` in device-library `7846.js`):
    /// - `bytes[0..16]`: 16-byte Windows mixed-endian GUID
    /// - `bytes[16..116]`: 100-byte NUL-terminated UTF-8 profile name
    /// - `bytes[116..244]`: 128-byte NUL-padded ASCII owner hash
    /// - `bytes[244..250]`: 6-byte `keyMappingHash`
    pub const PROFILE_NAME_STRUCT_LEN: usize = 250;
    pub const PROFILE_NAME_CHUNK_LEN: usize = 64;
    pub const PROFILE_NAME_HEADER_LEN: usize = 5;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ProfileNameStruct {
        pub guid: [u8; 16],
        pub name: String,
        pub owner: [u8; 128],
        pub key_mapping_hash: [u8; 6],
    }

    impl Default for ProfileNameStruct {
        fn default() -> Self {
            Self {
                guid: [0u8; 16],
                name: String::new(),
                owner: [0u8; 128],
                key_mapping_hash: [0u8; 6],
            }
        }
    }

    impl ProfileNameStruct {
        pub fn decode(raw: &[u8; PROFILE_NAME_STRUCT_LEN]) -> Self {
            let mut guid = [0u8; 16];
            guid.copy_from_slice(&raw[0..16]);

            let name_area = &raw[16..116];
            let nul_pos = name_area.iter().position(|&b| b == 0).unwrap_or(name_area.len());
            let name = String::from_utf8_lossy(&name_area[..nul_pos])
                .trim()
                .to_string();

            let mut owner = [0u8; 128];
            owner.copy_from_slice(&raw[116..244]);

            let mut key_mapping_hash = [0u8; 6];
            key_mapping_hash.copy_from_slice(&raw[244..250]);

            Self { guid, name, owner, key_mapping_hash }
        }

        pub fn encode(&self) -> [u8; PROFILE_NAME_STRUCT_LEN] {
            let mut out = [0u8; PROFILE_NAME_STRUCT_LEN];
            out[0..16].copy_from_slice(&self.guid);

            let bytes = self.name.as_bytes();
            let mut limit = bytes.len().min(99);
            while limit > 0 && !self.name.is_char_boundary(limit) {
                limit -= 1;
            }
            out[16..16 + limit].copy_from_slice(&bytes[..limit]);
            out[116..244].copy_from_slice(&self.owner);
            out[244..250].copy_from_slice(&self.key_mapping_hash);
            out
        }

        /// Format the 16-byte Windows mixed-endian GUID matching Synapse's
        /// `getGuidFromDevice`.
        pub fn guid_string(&self) -> String {
            let b = &self.guid;
            format!(
                "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                b[3], b[2], b[1], b[0],
                b[5], b[4],
                b[7], b[6],
                b[8], b[9],
                b[10], b[11], b[12], b[13], b[14], b[15],
            )
        }

        pub fn is_zero_or_ff_guid(&self) -> bool {
            self.guid.iter().all(|&b| b == 0x00) || self.guid.iter().all(|&b| b == 0xFF)
        }

        /// Generate a valid non-zero v4-style 16-byte GUID so Synapse 4
        /// accepts profiles created or renamed by Rust Synapse.
        pub fn generate_guid(seed: u64, slot_id: u8) -> [u8; 16] {
            let mut x = seed ^ ((slot_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut next_u64 = || {
                x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = x;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^ (z >> 31)
            };
            let lo = next_u64();
            let hi = next_u64();
            let mut guid = [0u8; 16];
            guid[..8].copy_from_slice(&lo.to_le_bytes());
            guid[8..].copy_from_slice(&hi.to_le_bytes());
            // Set UUID v4 version & RFC 4122 variant bits in mixed-endian positions.
            guid[7] = (guid[7] & 0x0F) | 0x40;
            guid[8] = (guid[8] & 0x3F) | 0x80;
            if guid.iter().all(|&b| b == 0) {
                guid[0] = slot_id.max(1);
            }
            guid
        }
    }

    /// Get Profile Name With Offset — `0x05/0x88`,
    /// `data_size = chunk_len + 5`, `args = [profileId, offset BE16, 0, 0]`.
    pub fn get_profile_name_chunk(profile_id: u8, offset: u16, chunk_len: u8) -> ChromaFrame {
        let len = (chunk_len as usize).min(75);
        let mut f = ChromaFrame::request(0, 0x05, 0x88, (len + PROFILE_NAME_HEADER_LEN) as u8);
        f.args[0] = profile_id;
        f.args[1..3].copy_from_slice(&offset.to_be_bytes());
        f.args[3] = 0;
        f.args[4] = 0;
        f
    }

    /// Set Profile Name With Offset — `0x05/0x08`,
    /// `data_size = chunk.len() + 5`, `args = [profileId, offset BE16, total_len BE16, ...chunk]`.
    pub fn set_profile_name_chunk(
        profile_id: u8,
        offset: u16,
        total_len: u16,
        data: &[u8],
    ) -> ChromaFrame {
        let n = data.len().min(PROFILE_NAME_CHUNK_LEN);
        let mut f = ChromaFrame::request(0, 0x05, 0x08, (n + PROFILE_NAME_HEADER_LEN) as u8);
        f.args[0] = profile_id;
        f.args[1..3].copy_from_slice(&offset.to_be_bytes());
        f.args[3..5].copy_from_slice(&total_len.to_be_bytes());
        f.args[5..5 + n].copy_from_slice(&data[..n]);
        f
    }

    /// Extract chunk bytes from a `0x05/0x88` response (`args[5..5+expected_len]`).
    pub fn parse_profile_name_chunk(resp: &ChromaFrame, expected_len: usize) -> Option<&[u8]> {
        if resp.command_class != 0x05 || resp.command_id != 0x88 {
            return None;
        }
        let end = 5 + expected_len.min(resp.args.len().saturating_sub(5));
        Some(&resp.args[5..end])
    }

    /// Set Profile Reset — `0x05/0x0B`, size 1 (get `0x05/0x8B`).
    pub fn reset_profile(id: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x05, 0x0B, 1);
        f.args[0] = id;
        f
    }

    /// Set Profile Color — `0x05/0x0C`, size 4, `[profileId, r, g, b]`.
    pub fn set_profile_color(id: u8, r: u8, g: u8, b: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x05, 0x0C, 4);
        f.args[0] = id;
        f.args[1] = r;
        f.args[2] = g;
        f.args[3] = b;
        f
    }
    /// Get Profile Color — `0x05/0x8C`, size 4; response `[profileId, r, g,
    /// b]` (shape per findings §2.2; live-verify).
    pub fn get_profile_color(id: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x05, 0x8C, 4);
        f.args[0] = id;
        f
    }
    pub fn parse_profile_color(resp: &ChromaFrame) -> Option<(u8, u8, u8)> {
        if resp.command_class != 0x05 || resp.command_id != 0x8C {
            return None;
        }
        Some((resp.args[1], resp.args[2], resp.args[3]))
    }

    // -- class 0x06: device macros (REA §2.3) --------------------------------

    /// Macro-data payload bytes per `0x06/0x09` packet (findings §2.3).
    pub const MACRO_CHUNK_DATA: usize = 72;

    fn be16(b: &[u8]) -> u16 {
        u16::from_be_bytes([b[0], b[1]])
    }

    /// BE32 assembled from two BE16 halves (high half first) — the encoding
    /// the storage-info response uses for its memory counters.
    fn be32_from_halves(b: &[u8]) -> u32 {
        (u32::from(be16(b)) << 16) | u32::from(be16(&b[2..4]))
    }

    /// Get Macro Storage Info — `0x06/0x8E`, size 14. Response: maxId (BE16)
    /// then maxMemory / availableMemory / recyclableMemory, each a BE32
    /// assembled from two BE16 halves (findings §2.3).
    pub fn get_macro_storage() -> ChromaFrame {
        ChromaFrame::request(0, 0x06, 0x8E, 14)
    }
    pub fn parse_macro_storage(resp: &ChromaFrame) -> Option<(u16, u32, u32, u32)> {
        if resp.command_class != 0x06 || resp.command_id != 0x8E || resp.args.len() < 14 {
            return None;
        }
        Some((
            be16(&resp.args[0..2]),
            be32_from_halves(&resp.args[2..6]),
            be32_from_halves(&resp.args[6..10]),
            be32_from_halves(&resp.args[10..14]),
        ))
    }

    /// Create New Macro — `0x06/0x02`, size 2, macroId BE16.
    pub fn create_macro(id: u16) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x06, 0x02, 2);
        f.args[0..2].copy_from_slice(&id.to_be_bytes());
        f
    }
    /// Delete Macro — `0x06/0x03`, size 2, macroId BE16.
    pub fn delete_macro(id: u16) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x06, 0x03, 2);
        f.args[0..2].copy_from_slice(&id.to_be_bytes());
        f
    }

    /// Get Macro Data — `0x06/0x04`, size 80, request `[macroId BE16]`.
    /// **Plain id, no 0x80 bit** — the documented counter-example to the
    /// GET-direction rule (findings §2.3).
    pub fn get_macro_data(id: u16) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x06, 0x04, 80);
        f.args[0..2].copy_from_slice(&id.to_be_bytes());
        f
    }
    /// Parse a macro-data response `[macroId, offset, size, bytes…]`
    /// (widths inferred BE16 — live-verify).
    pub fn parse_macro_data(resp: &ChromaFrame) -> Option<(u16, u16, u16, Vec<u8>)> {
        if resp.command_class != 0x06 || resp.command_id != 0x04 || resp.args.len() < 6 {
            return None;
        }
        let id = be16(&resp.args[0..2]);
        let offset = be16(&resp.args[2..4]);
        let size = be16(&resp.args[4..6]);
        let n = (size as usize).min(resp.args.len() - 6);
        Some((id, offset, size, resp.args[6..6 + n].to_vec()))
    }

    /// Get Macro Data Size — `0x06/0x86`, size 12, request `[macroId BE16]`.
    pub fn get_macro_data_size(id: u16) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x06, 0x86, 12);
        f.args[0..2].copy_from_slice(&id.to_be_bytes());
        f
    }

    /// Allocate Macro Data Size — `0x06/0x07`, args `[macroId BE16, sizeA
    /// BE16, sizeB BE16]` (6 bytes of args). Findings §2.3 lists the
    /// descriptor size as 1 — inconsistent with its own 6-byte arg list; we
    /// emit data_size = 6 so the args are actually transmitted (Synapse's
    /// `_createDataSend` copies args bounded by data_size). Live-verify.
    pub fn allocate_macro(id: u16, size_a: u16, size_b: u16) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x06, 0x07, 6);
        f.args[0..2].copy_from_slice(&id.to_be_bytes());
        f.args[2..4].copy_from_slice(&size_a.to_be_bytes());
        f.args[4..6].copy_from_slice(&size_b.to_be_bytes());
        f
    }

    /// Get Macro Memory Data — `0x06/0x89`, size 80, request `[macroId BE16]`.
    pub fn get_macro_memory(id: u16) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x06, 0x89, 80);
        f.args[0..2].copy_from_slice(&id.to_be_bytes());
        f
    }

    /// Set Macro Memory Data — `0x06/0x09`, size 80: `[macroId BE16, offset
    /// BE32 (two BE16 halves), chunkSize, data…]` — max 72 bytes of macro
    /// data per packet (findings §2.3). Payloads are truncated to 72 bytes;
    /// longer writes walk `offset` forward.
    pub fn write_macro_chunk(id: u16, offset: u32, data: &[u8]) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x06, 0x09, 80);
        f.args[0..2].copy_from_slice(&id.to_be_bytes());
        f.args[2..4].copy_from_slice(&((offset >> 16) as u16).to_be_bytes());
        f.args[4..6].copy_from_slice(&((offset & 0xFFFF) as u16).to_be_bytes());
        let n = data.len().min(MACRO_CHUNK_DATA);
        f.args[6] = n as u8;
        f.args[7..7 + n].copy_from_slice(&data[..n]);
        f
    }

    /// Get/Set Macro Memory Management — get `0x06/0x8A`, set `0x06/0x0A`,
    /// size 6, args `[macroId BE16, 0, action]` (action codes pending RE).
    pub fn set_macro_mgmt(id: u16, action: u8) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x06, 0x0A, 6);
        f.args[0..2].copy_from_slice(&id.to_be_bytes());
        f.args[2] = 0;
        f.args[3] = action;
        f
    }
    pub fn get_macro_mgmt(id: u16) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x06, 0x8A, 6);
        f.args[0..2].copy_from_slice(&id.to_be_bytes());
        f
    }

    /// Get Macro ID List With Offset — `0x06/0x8B`, size 80 (offset emitted
    /// as BE16 at `args[0..2]`; arg shape not captured — live-verify).
    pub fn get_macro_id_list(offset: u16) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x06, 0x8B, 80);
        f.args[0..2].copy_from_slice(&offset.to_be_bytes());
        f
    }
}

pub mod region {
    //! Generic per-profile/region Chroma model (class 0x0F) + the class 0x03
    //! LED parameter commands — Synapse-canonical bytes (REA findings §6.3,
    //! §6.4). This is the *native* lighting model Synapse drives; the
    //! OpenRazer forms in `huntsman`/`trinity` (varstore/led args, the
    //! Trinity mode-switcher packet) are aliases: `0x0F/0x03
    //! [00 00 row start stop rgb…]` — the docs §7.4 custom-frame row — is
    //! exactly Set Chroma Frame with profileId=0/regionId=0, which is the
    //! Trinity's 3-zone static packet.
    //!
    //! The payload semantics of the class 0x03 parameter commands (pulsating
    //! envelope, transition times, …) were not captured beyond their sizes;
    //! builders expose raw parameter bytes for live exploration.

    use super::*;
    use crate::protocol::RegionEffect;

    /// Set Chroma Effect — `0x0F/0x02`, args `[profileId, regionId,
    /// effectId, param1, param2, numOfColor, rgb…]` (findings §6.4). Live
    /// Synapse startup frame for the Trinity: data_size 6, args
    /// `[1, 0, 3, 0, 0]` (spectrum on region 0 of profile 1).
    pub fn chroma_effect(profile_id: u8, region_id: u8, effect: RegionEffect) -> ChromaFrame {
        let (effect_id, size) = effect.header();
        let mut f = ChromaFrame::request(0, 0x0F, 0x02, size);
        f.args[0] = profile_id;
        f.args[1] = region_id;
        f.args[2] = effect_id;
        match effect {
            RegionEffect::None | RegionEffect::BreathRandom | RegionEffect::Spectrum => {}
            RegionEffect::Static { r, g, b } => {
                f.args[5] = 0x01;
                f.args[6..9].copy_from_slice(&[r, g, b]);
            }
            RegionEffect::BreathSingle { r, g, b } => {
                f.args[3] = 0x01;
                f.args[5] = 0x01;
                f.args[6..9].copy_from_slice(&[r, g, b]);
            }
            RegionEffect::BreathDual { r1, g1, b1, r2, g2, b2 } => {
                f.args[3] = 0x02;
                f.args[5] = 0x02;
                f.args[6..12].copy_from_slice(&[r1, g1, b1, r2, g2, b2]);
            }
            RegionEffect::Wave { dir } => {
                f.args[3] = dir.min(2);
                f.args[4] = 0x28;
            }
            RegionEffect::Reactive { speed, r, g, b } => {
                f.args[4] = speed.clamp(1, 4);
                f.args[5] = 0x01;
                f.args[6..9].copy_from_slice(&[r, g, b]);
            }
        }
        f
    }

    /// Set Chroma Frame (custom rows) — `0x0F/0x03`, args `[profileId,
    /// regionId, row, startCol, endCol, rgb…]`, start/end inclusive
    /// (findings §6.4). data_size = 5 + rgb.len().
    pub fn chroma_frame(
        profile_id: u8,
        region_id: u8,
        row: u8,
        start_col: u8,
        end_col: u8,
        rgb: &[u8],
    ) -> ChromaFrame {
        const RGB_MAX: usize = 75; // 80 args - 5 header args
        let n = rgb.len().min(RGB_MAX);
        let mut f = ChromaFrame::request(0, 0x0F, 0x03, (5 + n) as u8);
        f.args[0] = profile_id;
        f.args[1] = region_id;
        f.args[2] = row;
        f.args[3] = start_col;
        f.args[4] = end_col;
        f.args[5..5 + n].copy_from_slice(&rgb[..n]);
        f
    }

    /// Get Chroma Region ID List — `0x0F/0x80`, size 80 (findings §6.4).
    pub fn get_region_ids() -> ChromaFrame {
        ChromaFrame::request(0, 0x0F, 0x80, 80)
    }

    /// Record size of the region-id-list response, live-inferred from the
    /// Trinity's answer (`data_size 0x0F` = 3 records x 5 bytes; the Trinity
    /// has exactly 3 lighting zones).
    pub const REGION_RECORD_SIZE: usize = 5;

    /// Parse a region-id-list response into region ids. LIVE-SHAPED
    /// (2026-11-22, Trinity): the answer is a list of 5-byte records whose
    /// first byte is the region id — `01 19 03 01 01 | 04 19 03 00 00 |
    /// 11 19 03 02 02` → ids `[0x01, 0x04, 0x11]`, matching the classic LED
    /// ids (scroll wheel / logo / side panel, docs §7). Record width is
    /// inferred from the Trinity's 3 zones — live-verify per device family.
    pub fn parse_region_ids(resp: &ChromaFrame) -> Option<Vec<u8>> {
        if resp.command_class != 0x0F || resp.command_id != 0x80 {
            return None;
        }
        let n = resp.meaningful_args().len() / REGION_RECORD_SIZE;
        Some((0..n).map(|i| resp.args[i * REGION_RECORD_SIZE]).collect())
    }

    // -- class 0x03 LED parameter commands (REA §6.3) ------------------------

    /// Set LED Matrix RGB Effect (classic `0x0A`) — size 80 (Synapse pads
    /// the variable-size classic effects to the full 80 args).
    pub fn matrix_rgb_effect(effect_id: u8, params: &[u8]) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x03, 0x0A, 80);
        f.args[0] = effect_id;
        let n = params.len().min(f.args.len() - 1);
        f.args[1..1 + n].copy_from_slice(&params[..n]);
        f
    }

    /// Set LED Matrix RGB Define Pattern (custom rows) — `0x03/0x0B`, size
    /// 70 (`0x46`, matching docs §7.3).
    pub fn matrix_define_pattern(row_data: &[u8]) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x03, 0x0B, 70);
        let n = row_data.len().min(f.args.len());
        f.args[..n].copy_from_slice(&row_data[..n]);
        f
    }

    /// Get LED ID List — `0x03/0x89`, size 80.
    pub fn get_led_ids() -> ChromaFrame {
        ChromaFrame::request(0, 0x03, 0x89, 80)
    }

    /// Set LED Pulsating — `0x03/0x05`, size 20 (get `0x03/0x83`).
    pub fn set_led_pulsating(params: &[u8]) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x03, 0x05, 20);
        let n = params.len().min(f.args.len());
        f.args[..n].copy_from_slice(&params[..n]);
        f
    }
    pub fn get_led_pulsating() -> ChromaFrame {
        ChromaFrame::request(0, 0x03, 0x83, 20)
    }

    /// Set LED SW Controlled Parameter — `0x03/0x06`, size 6 (get `0x86`).
    pub fn set_led_sw_param(params: &[u8]) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x03, 0x06, 6);
        let n = params.len().min(f.args.len());
        f.args[..n].copy_from_slice(&params[..n]);
        f
    }
    pub fn get_led_sw_param() -> ChromaFrame {
        ChromaFrame::request(0, 0x03, 0x86, 6)
    }

    /// Set LED Transition Time — `0x03/0x07`, size 6 (get `0x87`).
    pub fn set_led_transition_time(params: &[u8]) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x03, 0x07, 6);
        let n = params.len().min(f.args.len());
        f.args[..n].copy_from_slice(&params[..n]);
        f
    }
    pub fn get_led_transition_time() -> ChromaFrame {
        ChromaFrame::request(0, 0x03, 0x87, 6)
    }

    /// Set LED RGB Max Value — `0x03/0x08`, size 6 (get `0x88`).
    pub fn set_led_rgb_max(params: &[u8]) -> ChromaFrame {
        let mut f = ChromaFrame::request(0, 0x03, 0x08, 6);
        let n = params.len().min(f.args.len());
        f.args[..n].copy_from_slice(&params[..n]);
        f
    }
    pub fn get_led_rgb_max() -> ChromaFrame {
        ChromaFrame::request(0, 0x03, 0x88, 6)
    }
}

pub mod nari {
    //! Nari family (PID 0x051A-0x051D) 64-byte command set — §8.3.
    use crate::frame::{nari_request, NARI_FRAME_LEN};

    /// Protocol marker for every command class except serial (§8.2).
    pub const MARKER: u8 = 0xF1;
    /// Serial class (0x00) frames carry 0x00 at byte 6 (§8.3 preamble).
    pub const MARKER_SERIAL: u8 = 0x00;

    /// LED init — must precede brightness/RGB (§8.3): params `06 70 08`.
    pub fn led_init() -> [u8; NARI_FRAME_LEN] {
        nari_request(true, 0x12, &[0x06, 0x70, 0x08], MARKER)
    }
    /// LED brightness 0-255: params `03 71 <brightness>`.
    pub fn led_brightness(brightness: u8) -> [u8; NARI_FRAME_LEN] {
        nari_request(true, 0x12, &[0x03, 0x71, brightness], MARKER)
    }
    /// Static colour packet: params `05 72 <r> <g> <b>`. Static persists until
    /// power-off; effects are host-side streams of this packet every ~40 ms
    /// (§8.4).
    pub fn led_rgb(r: u8, g: u8, b: u8) -> [u8; NARI_FRAME_LEN] {
        nari_request(true, 0x12, &[0x05, 0x72, r, g, b], MARKER)
    }
    /// Haptics (Ultimate only): params `06 20 <enable> <intensity 0-100>`.
    pub fn haptics(enable: bool, intensity: u8) -> [u8; NARI_FRAME_LEN] {
        nari_request(true, 0x02, &[0x06, 0x20, enable as u8, intensity.min(100)], MARKER)
    }
    /// Battery query (GET): params `02 05`.
    pub fn get_battery() -> [u8; NARI_FRAME_LEN] {
        nari_request(false, 0x12, &[0x02, 0x05], MARKER)
    }
    /// Idle time get (GET): params `02 41`.
    pub fn get_idle() -> [u8; NARI_FRAME_LEN] {
        nari_request(false, 0x12, &[0x02, 0x41], MARKER)
    }
    /// Idle time set: params `05 41 <en> <secs_lo> <secs_hi>`, ≤ 3600 s.
    pub fn set_idle(enable: bool, seconds: u16) -> [u8; NARI_FRAME_LEN] {
        let secs = seconds.min(3600);
        nari_request(
            true,
            0x12,
            &[0x05, 0x41, enable as u8, secs as u8, (secs >> 8) as u8],
            MARKER,
        )
    }
    /// Firmware get (GET): params `05 02 05`.
    pub fn get_firmware() -> [u8; NARI_FRAME_LEN] {
        nari_request(false, 0x07, &[0x05, 0x02, 0x05], MARKER)
    }
    /// Serial setup preamble #1 (verbatim §8.3, NARI-PR razernari_driver.c:694-733).
    pub fn serial_preamble1() -> [u8; NARI_FRAME_LEN] {
        nari_request(
            true,
            0x00,
            &[0x0C, 0x00, 0x2E, 0xC4, 0x00, 0x7F, 0x00, 0x00, 0x60, 0xC0, 0x10],
            MARKER_SERIAL,
        )
    }
    /// Serial setup preamble #2.
    pub fn serial_preamble2() -> [u8; NARI_FRAME_LEN] {
        nari_request(true, 0x00, &[0x02, 0x84], MARKER_SERIAL)
    }
    /// Serial query (GET): params `05 81 60 C0 10`.
    pub fn get_serial() -> [u8; NARI_FRAME_LEN] {
        nari_request(false, 0x00, &[0x05, 0x81, 0x60, 0xC0, 0x10], MARKER_SERIAL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::chroma_crc;
    use crate::protocol::{DeviceAction, RegionEffect};

    #[test]
    fn huntsman_poll_mask_mapping() {
        assert_eq!(huntsman::hz_to_poll_mask(8000), Some(0x01));
        assert_eq!(huntsman::hz_to_poll_mask(1000), Some(0x08));
        assert_eq!(huntsman::hz_to_poll_mask(125), Some(0x40));
        assert_eq!(huntsman::hz_to_poll_mask(2000), Some(0x04));
        assert_eq!(huntsman::hz_to_poll_mask(6000), None);

        for hz in [125u16, 250, 500, 1000, 2000, 4000, 8000] {
            let mask = huntsman::hz_to_poll_mask(hz).unwrap();
            assert_eq!(huntsman::poll_mask_to_hz(mask), Some(hz));
        }
        assert_eq!(huntsman::poll_mask_to_hz(0x00), None);
        assert_eq!(huntsman::poll_mask_to_hz(0x09), None, "multi-bit mask invalid");
    }

    #[test]
    fn huntsman_set_poll_frame() {
        // §7.4: class 0x00/0x40, size 2, args [0x00, mask], tx 0x1F.
        let f = huntsman::set_poll_rate_mask(0x00, 0x08);
        assert_eq!(&f.encode()[..8], &[0x00, 0x1F, 0x00, 0x00, 0x00, 0x02, 0x00, 0x40]);
        assert_eq!(&f.args[..2], &[0x00, 0x08]);
    }

    #[test]
    fn huntsman_matrix_effect_sizes() {
        let f = huntsman::matrix_effect(huntsman::MatrixEffect::None);
        assert_eq!(f.data_size, 0x06);
        assert_eq!(&f.args[..6], &[0x01, 0x05, 0x00, 0x00, 0x00, 0x00]);

        let f = huntsman::matrix_effect(huntsman::MatrixEffect::Static { r: 1, g: 2, b: 3 });
        assert_eq!(f.data_size, 0x09);
        assert_eq!(&f.args[..9], &[0x01, 0x05, 0x01, 0x00, 0x00, 0x01, 1, 2, 3]);

        let f = huntsman::matrix_effect(huntsman::MatrixEffect::BreathDual {
            r1: 1, g1: 2, b1: 3, r2: 4, g2: 5, b2: 6,
        });
        assert_eq!(f.data_size, 0x0C);
        assert_eq!(&f.args[..12], &[0x01, 0x05, 0x02, 0x02, 0x00, 0x02, 1, 2, 3, 4, 5, 6]);

        let f = huntsman::matrix_effect(huntsman::MatrixEffect::Reactive {
            speed: 9,
            r: 10,
            g: 20,
            b: 30,
        });
        assert_eq!(&f.args[..9], &[0x01, 0x05, 0x05, 0x00, 0x04, 0x01, 10, 20, 30],
            "speed clamped to 1..=4");

        let f = huntsman::matrix_effect(huntsman::MatrixEffect::Wave { dir: 5 });
        assert_eq!(&f.args[..6], &[0x01, 0x05, 0x04, 0x02, 0x28, 0x00], "dir clamped 0..=2");
    }

    #[test]
    fn huntsman_custom_frame_mode_bytes() {
        // §7.4 reference: `00 3f 0000 00 0c 0f 02 000008000000000000000000`
        let mut f = huntsman::custom_frame_mode();
        f.transaction_id = 0x3F;
        let frame = f.encode();
        assert_eq!(
            &frame[..20],
            &[
                0x00, 0x3F, 0x00, 0x00, 0x00, 0x0C, 0x0F, 0x02, 0x00, 0x00, 0x08, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ]
        );
    }

    #[test]
    fn huntsman_matrix_row_layout() {
        let rgb = [1u8; 66]; // full 22-col row
        let f = huntsman::matrix_row(2, 0, 21, &rgb);
        assert_eq!(f.data_size, 0x47, "5 header args + 66 rgb bytes = 0x47");
        assert_eq!(&f.args[..5], &[0x00, 0x00, 0x02, 0x00, 0x15]); // stop = 21 cols - 1
        assert_eq!(f.args[5], 1);
        assert_eq!(f.args[70], 1);
        assert_eq!(f.args[71], 0, "args beyond the row stay zero");
    }

    #[test]
    fn huntsman_led_state_frames() {
        // Game LED: NOSTORE + GAME_LED + tx 0x1F (§7.2, ORK:963).
        let f = huntsman::set_game_led(true);
        assert_eq!(&f.encode()[..8], &[0x00, 0x1F, 0x00, 0x00, 0x00, 0x03, 0x03, 0x00]);
        assert_eq!(&f.args[..3], &[0x00, 0x08, 0x01]);
        // Macro LED: VARSTORE + MACRO_LED + tx 0xFF (§7.2, ORK:1249).
        let f = huntsman::set_macro_led(true);
        assert_eq!(&f.encode()[..8], &[0x00, 0xFF, 0x00, 0x00, 0x00, 0x03, 0x03, 0x00]);
        assert_eq!(&f.args[..3], &[0x01, 0x07, 0x01]);
    }

    #[test]
    fn trinity_dpi_clamp_and_layout() {
        let f = trinity::set_dpi(800, 800);
        assert_eq!(f.transaction_id, 0xFF);
        assert_eq!(&f.encode()[..8], &[0x00, 0xFF, 0x00, 0x00, 0x00, 0x07, 0x04, 0x05]);
        assert_eq!(&f.args[..7], &[0x01, 0x03, 0x20, 0x03, 0x20, 0x00, 0x00]);
        assert_eq!(chroma_crc(&f.encode()), 0x07, "doc §5.4 golden");

        // Hardware max 16000, min 100.
        let f = trinity::set_dpi(0, 50_000);
        assert_eq!(&f.args[..5], &[0x01, 0x00, 0x64, 0x3E, 0x80]);
    }

    #[test]
    fn trinity_dpi_response_parse() {
        let mut resp = ChromaFrame::request(0xFF, 0x04, 0x85, 0x07);
        resp.args[1..5].copy_from_slice(&[0x03, 0x20, 0x03, 0x20]); // 800/800
        assert_eq!(trinity::parse_dpi_response(&resp), Some((800, 800)));

        let mut wrong = ChromaFrame::request(0xFF, 0x00, 0x85, 0x01);
        assert_eq!(trinity::parse_dpi_response(&wrong), None);
        wrong.command_id = 0x85;
        assert_eq!(trinity::parse_dpi_response(&wrong), None);
    }

    #[test]
    fn trinity_poll_and_brightness() {
        assert_eq!(trinity::hz_to_legacy_code(1000), Some(0x01));
        assert_eq!(trinity::hz_to_legacy_code(500), Some(0x02));
        assert_eq!(trinity::hz_to_legacy_code(125), Some(0x08));
        assert_eq!(trinity::hz_to_legacy_code(250), None);

        let f = trinity::set_poll_rate(0x01);
        assert_eq!(&f.encode()[..8], &[0x00, 0xFF, 0x00, 0x00, 0x00, 0x01, 0x00, 0x05]);
        assert_eq!(f.args[0], 0x01);

        let f = trinity::get_brightness();
        assert_eq!(f.transaction_id, 0x3F);
        assert_eq!(&f.encode()[..8], &[0x00, 0x3F, 0x00, 0x00, 0x00, 0x03, 0x0F, 0x84]);
        assert_eq!(&f.args[..2], &[0x01, 0x00]);
    }

    #[test]
    fn trinity_static_layout() {
        let f = trinity::static_zones([1, 2, 3], [4, 5, 6], [7, 8, 9]);
        assert_eq!(f.transaction_id, 0x1F);
        assert_eq!(f.data_size, 0x0E);
        assert_eq!(
            &f.args[..14],
            &[0x00, 0x00, 0x00, 0x00, 0x02, 1, 2, 3, 4, 5, 6, 7, 8, 9]
        );
        // Mode switcher precedes static (§7.6.1) — same bytes as custom-frame-mode.
        let m = trinity::mode_switcher();
        assert_eq!(&m.args[..6], &[0x00, 0x00, 0x08, 0x00, 0x00, 0x00]);
        assert_eq!(m.transaction_id, 0x1F);
    }

    // ---- obm / region golden tests (REA findings §2/§6 tables) ------------

    /// Set Single Button Assignment — corrected layout (REA §9.0):
    /// `[profileId, buttonId, buttonMode, fnId, size, fnData[5]]` with
    /// data_size 0x0A. Golden 1 mirrors Synapse's live log line
    /// `setSingleButtonMapping buttonId: 71 buttonMode 1 fnId 0 Off …`
    /// (SPad_num8, Hypershift layer, Off) plus its Normal-layer twin.
    #[test]
    fn obm_button_assignment_off_golden() {
        let f = obm::set_single_button_assignment(1, 71, obm::MODE_HYPERSHIFT, 0, &[]);
        assert_eq!(f.command_class, 0x02);
        assert_eq!(f.command_id, 0x0C);
        assert_eq!(f.data_size, 0x0A, "data_size override 10 (REA §9.0)");
        assert_eq!(&f.args[..10], &[1, 71, 1, 0, 0, 0, 0, 0, 0, 0]);
        assert!(f.args[10..].iter().all(|&b| b == 0), "zero-padded");

        let f = obm::set_single_button_assignment(1, 71, obm::MODE_NORMAL, 0, &[]);
        assert_eq!(&f.args[..10], &[1, 71, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    /// fnData payload handling: a macro link (fnId 3 = MacroTypeI,
    /// `[macroId BE16, count]`) and a full 5-byte DPI-clutch payload; oversize
    /// payloads clamp to 5.
    #[test]
    fn obm_button_assignment_payloads() {
        let f = obm::set_single_button_assignment(2, 65, obm::MODE_HYPERSHIFT, 3, &[0x00, 0x07, 0x01]);
        assert_eq!(&f.args[..10], &[2, 65, 1, 3, 3, 0x00, 0x07, 0x01, 0, 0]);

        let f = obm::set_single_button_assignment(1, 11, obm::MODE_NORMAL, 6, &[5, 0x0B, 0xB8, 0x0B, 0xB8]);
        assert_eq!(f.data_size, 0x0A);
        assert_eq!(&f.args[..10], &[1, 11, 0, 6, 5, 5, 0x0B, 0xB8, 0x0B, 0xB8]);

        let f = obm::set_single_button_assignment(1, 9, obm::MODE_NORMAL, 2, &[0; 8]);
        assert_eq!(f.args[4], 5, "payload clamps to the 5 fnData bytes");
    }

    #[test]
    fn obm_button_assignment_parse() {
        // Pn response layout: [classId, buttonId, mode, fnId, size, fnData[5]].
        let mut resp = ChromaFrame::request(0, 0x02, 0x8C, 80);
        resp.args[0] = 0x02;
        resp.args[1] = 71;
        resp.args[2] = 1;
        resp.args[3] = 3;
        resp.args[4] = 2;
        resp.args[5..10].copy_from_slice(&[0x00, 0x07, 0x01, 0, 0]);
        assert_eq!(
            obm::parse_button_action(&resp),
            Some(obm::ButtonAssignment {
                class_id: 0x02,
                button_id: 71,
                mode: 1,
                fn_id: 3,
                fn_data_size: 2,
                fn_data: vec![0x00, 0x07, 0x01, 0, 0],
            })
        );

        // Off binding → fnId 0, zeroed fnData (mapped to DeviceAction::Off).
        let mut off = ChromaFrame::request(0, 0x02, 0x8C, 80);
        off.args[3] = 0;
        assert!(matches!(
            obm::parse_button_action(&off),
            Some(a) if a.fn_id == 0 && a.fn_data.iter().all(|&b| b == 0)
        ));

        // Wrong echo → None.
        let mut wrong = resp.clone();
        wrong.command_id = 0x0C;
        assert_eq!(obm::parse_button_action(&wrong), None);
    }

    /// LIVE golden (2026-11-22, one authorized 0x02/0x8C attempt): the
    /// Trinity answered `[04, 46, 01, 02, 01, 00, 24, …]` for
    /// `[profileId=4, buttonId=0x46 (SPad_num7), mode 0]` — fnId 2 (KeyCode)
    /// with fnData `[00, 0x24]` = keyboard "7", Synapse's default number-row
    /// binding for side button 7. Full log in RAZER_PROTOCOL.md §12.11.
    #[test]
    fn obm_button_assignment_live_readback() {
        use crate::keys;

        let mut resp = ChromaFrame::request(0, 0x02, 0x8C, 10);
        resp.args[..10].copy_from_slice(&[0x04, 0x46, 0x01, 0x02, 0x01, 0x00, 0x24, 0x00, 0x00, 0x00]);
        let parsed = obm::parse_button_action(&resp).expect("live shape parses");
        assert_eq!(parsed.class_id, 0x04, "profileId echo (active profile was 4)");
        assert_eq!(parsed.button_id, 0x46);
        assert_eq!(parsed.mode, 0x01, "mode byte observed 1 for a mode-0 request (TBD)");
        assert_eq!(parsed.fn_id, 0x02);
        assert_eq!(parsed.fn_data_size, 0x01);
        // KeyCode "7", no modifiers — the device's stored default binding.
        assert_eq!(
            DeviceAction::decode(parsed.fn_id, &parsed.fn_data),
            DeviceAction::KeyCode { modifiers: 0, key: keys::KEY_7 }
        );
    }

    #[test]
    fn obm_button_list_and_mapping_mode() {
        let f = obm::get_button_assignment_list();
        assert_eq!(&f.encode()[..8], &[0x00, 0x00, 0x00, 0x00, 0x00, 80, 0x02, 0x8F]);

        let mut resp = ChromaFrame::request(0, 0x02, 0x8F, 80);
        resp.args[0] = 3;
        resp.args[1..4].copy_from_slice(&[65, 71, 76]);
        assert_eq!(obm::parse_button_assignment_list(&resp), Some(vec![65, 71, 76]));
        resp.args[0] = 200; // clamped to the args area
        assert_eq!(obm::parse_button_assignment_list(&resp).unwrap().len(), 79);

        let f = obm::set_button_mapping_mode(true);
        assert_eq!(&f.encode()[..8], &[0x00, 0x00, 0x00, 0x00, 0x00, 2, 0x02, 0x25]);
        assert_eq!(f.args[0], 1);
        let g = obm::get_button_mapping_mode();
        assert_eq!(g.command_id, 0xA5);
        assert_eq!(g.data_size, 2);
    }

    #[test]
    fn obm_profiles_golden() {
        let f = obm::get_profile_ids();
        assert_eq!(&f.encode()[..8], &[0x00, 0x00, 0x00, 0x00, 0x00, 80, 0x05, 0x81]);

        let f = obm::create_profile(2);
        assert_eq!(f.data_size, 1);
        assert_eq!(&f.encode()[..9], &[0x00, 0x00, 0x00, 0x00, 0x00, 1, 0x05, 0x02, 2]);

        let f = obm::delete_profile(2);
        assert_eq!(&f.encode()[..9], &[0x00, 0x00, 0x00, 0x00, 0x00, 1, 0x05, 0x03, 2]);

        let f = obm::set_active_profile(3);
        assert_eq!(&f.encode()[..9], &[0x00, 0x00, 0x00, 0x00, 0x00, 1, 0x05, 0x04, 3]);

        let g = obm::get_active_profile();
        assert_eq!(&g.encode()[..8], &[0x00, 0x00, 0x00, 0x00, 0x00, 1, 0x05, 0x84]);

        let f = obm::reset_profile(1);
        assert_eq!(&f.encode()[..9], &[0x00, 0x00, 0x00, 0x00, 0x00, 1, 0x05, 0x0B, 1]);

        // Profile color: [profileId, r, g, b], size 4.
        let f = obm::set_profile_color(1, 0x10, 0x20, 0x30);
        assert_eq!(&f.encode()[..12], &[0x00, 0x00, 0x00, 0x00, 0x00, 4, 0x05, 0x0C, 1, 0x10, 0x20, 0x30]);
        let g = obm::get_profile_color(1);
        assert_eq!(g.command_id, 0x8C);
        let mut resp = ChromaFrame::request(0, 0x05, 0x8C, 4);
        resp.args[1..4].copy_from_slice(&[0x10, 0x20, 0x30]);
        assert_eq!(obm::parse_profile_color(&resp), Some((0x10, 0x20, 0x30)));
    }

    #[test]
    fn obm_profile_name_layout() {
        // GET chunk: data_size = chunk_len + 5, args = [profileId, offset BE16, 0, 0]
        let g0 = obm::get_profile_name_chunk(2, 0, 64);
        assert_eq!(g0.command_class, 0x05);
        assert_eq!(g0.command_id, 0x88);
        assert_eq!(g0.data_size, 69);
        assert_eq!(&g0.args[..5], &[2, 0, 0, 0, 0]);

        let g3 = obm::get_profile_name_chunk(2, 192, 58);
        assert_eq!(g3.data_size, 63);
        assert_eq!(&g3.args[..5], &[2, 0, 192, 0, 0]);

        // SET chunk: data_size = chunk.len() + 5, args = [profileId, offset BE16, total BE16, bytes…]
        let f = obm::set_profile_name_chunk(2, 64, 250, b"Fortnite");
        assert_eq!(f.command_id, 0x08);
        assert_eq!(f.data_size, 13);
        assert_eq!(&f.args[..5], &[2, 0, 64, 0, 250]);
        assert_eq!(&f.args[5..13], b"Fortnite");

        // Chunk response parse
        let mut resp = ChromaFrame::request(0, 0x05, 0x88, 69);
        resp.args[5..9].copy_from_slice(b"Main");
        assert_eq!(&obm::parse_profile_name_chunk(&resp, 64).unwrap()[..4], b"Main");

        // Full 250-byte ProfileNameStruct round-trip + live GUID formatting
        // Live capture from Huntsman V2 Slot 2: 7e8b196674cfc34db7fb3c79e5572183 -> 66198b7e-cf74-4dc3-b7fb-3c79e5572183
        let mut s = obm::ProfileNameStruct::default();
        s.guid = [
            0x7e, 0x8b, 0x19, 0x66, 0x74, 0xcf, 0xc3, 0x4d, 0xb7, 0xfb, 0x3c, 0x79, 0xe5, 0x57,
            0x21, 0x83,
        ];
        s.name = "DA_COMPUTER-Default".into();
        s.owner[..4].copy_from_slice(b"0e89");
        s.key_mapping_hash = [1, 2, 3, 4, 5, 6];
        assert_eq!(s.guid_string(), "66198b7e-cf74-4dc3-b7fb-3c79e5572183");
        assert!(!s.is_zero_or_ff_guid());

        let raw = s.encode();
        let back = obm::ProfileNameStruct::decode(&raw);
        assert_eq!(back, s);

        let gen_g = obm::ProfileNameStruct::generate_guid(12345, 2);
        let gen_s = obm::ProfileNameStruct { guid: gen_g, ..Default::default() };
        assert!(!gen_s.is_zero_or_ff_guid());
    }

    #[test]
    fn obm_key_assignments_golden() {
        let f = obm::set_single_key_assignment(2, 17, obm::MODE_NORMAL, 2, &[0, 0x04]);
        assert_eq!(f.command_class, 0x02);
        assert_eq!(f.command_id, 0x0D);
        assert_eq!(f.data_size, 0x0A);
        assert_eq!(&f.args[..10], &[2, 17, 0, 2, 2, 0, 0x04, 0, 0, 0]);

        let g = obm::get_single_key_assignment(2, 17, obm::MODE_NORMAL);
        assert_eq!(g.command_class, 0x02);
        assert_eq!(g.command_id, 0x8D);
        assert_eq!(g.data_size, 0x0A);
        assert_eq!(&g.args[..3], &[2, 17, 0]);

        let list_req = obm::get_key_assignment_list(2, obm::MODE_NORMAL, 17);
        assert_eq!(list_req.command_class, 0x02);
        assert_eq!(list_req.command_id, 0x8F);
        assert_eq!(list_req.data_size, 80);
        assert_eq!(&list_req.args[..3], &[2, 0, 17]);

        // Live 0x02/0x8F response: Q(17) -> A(0x04), W(18) -> Z(0x1D)
        let mut resp = ChromaFrame::request(0, 0x02, 0x8F, 18);
        resp.args[0] = 2;
        resp.args[1] = 0;
        resp.args[2..10].copy_from_slice(&[17, 2, 2, 0, 4, 0, 0, 0]);
        resp.args[10..18].copy_from_slice(&[18, 2, 2, 0, 29, 0, 0, 0]);
        assert_eq!(
            obm::parse_key_assignment_list(&resp),
            Some(vec![
                (17, 2, vec![0, 4, 0, 0, 0]),
                (18, 2, vec![0, 29, 0, 0, 0]),
            ])
        );
    }

    /// Get Macro Storage Info — `0x06/0x8E` size 14, and the BE32-from-two-
    /// BE16-halves counter parse (REA §2.3).
    #[test]
    fn obm_macro_storage() {
        let f = obm::get_macro_storage();
        assert_eq!(&f.encode()[..8], &[0x00, 0x00, 0x00, 0x00, 0x00, 14, 0x06, 0x8E]);

        let mut resp = ChromaFrame::request(0, 0x06, 0x8E, 14);
        resp.args[0..2].copy_from_slice(&10u16.to_be_bytes()); // maxId
        resp.args[2..4].copy_from_slice(&0x0010u16.to_be_bytes()); // maxMemory hi
        resp.args[4..6].copy_from_slice(&0x0000u16.to_be_bytes()); // maxMemory lo
        resp.args[6..8].copy_from_slice(&0x0008u16.to_be_bytes()); // available hi
        resp.args[8..10].copy_from_slice(&0x0000u16.to_be_bytes()); // available lo
        assert_eq!(
            obm::parse_macro_storage(&resp),
            Some((10, 0x0010_0000, 0x0008_0000, 0))
        );

        // LIVE response (2026-11-22, Trinity MI_00): maxId=100,
        // maxMemory=0x0002_0000 (128 KiB) — the two-BE16-halves layout
        // confirmed against real traffic.
        let mut live = ChromaFrame::request(0, 0x06, 0x8E, 14);
        live.args[..6].copy_from_slice(&[0x00, 0x64, 0x00, 0x02, 0x00, 0x00]);
        let (max_id, max_mem, _, _) = obm::parse_macro_storage(&live).unwrap();
        assert_eq!(max_id, 100);
        assert_eq!(max_mem, 0x0002_0000);

        live.command_id = 0x04;
        assert_eq!(obm::parse_macro_storage(&live), None);
    }

    /// Live profiles-id-list answer (status 02, data_size 4): declared count
    /// 5 but only ids [01, 02, 04] inside the payload — the parser clamps to
    /// the meaningful size, yielding the three stored profiles.
    #[test]
    fn obm_profile_ids_live_shape() {
        let mut resp = ChromaFrame::request(0, 0x05, 0x81, 4);
        resp.args[..4].copy_from_slice(&[0x05, 0x01, 0x02, 0x04]);
        assert_eq!(obm::parse_profile_ids(&resp), Some(vec![1, 2, 4]));
    }

    /// The full macro CRUD byte set (REA §2.3). Note Get Macro Data uses the
    /// **plain** id 0x04 — the protocol doc's bit-7 rule is not universal.
    #[test]
    fn obm_macros_golden() {
        let f = obm::create_macro(0x0102);
        assert_eq!(&f.encode()[..10], &[0x00, 0x00, 0x00, 0x00, 0x00, 2, 0x06, 0x02, 0x01, 0x02]);
        let f = obm::delete_macro(0x0102);
        assert_eq!(&f.encode()[..10], &[0x00, 0x00, 0x00, 0x00, 0x00, 2, 0x06, 0x03, 0x01, 0x02]);

        // Get Macro Data: plain id 0x04, macroId BE16 at args[0..2].
        let f = obm::get_macro_data(7);
        assert_eq!(&f.encode()[..10], &[0x00, 0x00, 0x00, 0x00, 0x00, 80, 0x06, 0x04, 0x00, 7]);
        assert_eq!(f.command_id, 0x04, "no 0x80 direction bit (REA §2.3)");

        let f = obm::get_macro_data_size(7);
        assert_eq!(&f.encode()[..8], &[0x00, 0x00, 0x00, 0x00, 0x00, 12, 0x06, 0x86]);
        let f = obm::get_macro_memory(7);
        assert_eq!(f.command_id, 0x89);

        // Allocate: [macroId BE16, sizeA BE16, sizeB BE16], 6 bytes.
        let f = obm::allocate_macro(7, 256, 128);
        assert_eq!(f.data_size, 6);
        assert_eq!(&f.args[..6], &[0, 7, 1, 0, 0, 128]);

        // Write chunk: macroId BE16, offset BE32 as two BE16 halves,
        // chunkSize, data.
        let payload = [0xAAu8; 72];
        let f = obm::write_macro_chunk(7, 0x0001_0203, &payload);
        assert_eq!(f.data_size, 80);
        assert_eq!(f.args[0], 0);
        assert_eq!(f.args[1], 7);
        assert_eq!(&f.args[2..6], &[0x00, 0x01, 0x02, 0x03], "offset halves");
        assert_eq!(f.args[6], 72);
        assert_eq!(f.args[7], 0xAA);
        assert_eq!(f.args[78], 0xAA);
        assert_eq!(f.args[79], 0, "79 = 7 header + 72 data bytes");

        // Oversize payload truncates to the 72-byte packet capacity.
        let f = obm::write_macro_chunk(7, 0, &[0x55; 80]);
        assert_eq!(f.args[6], 72);

        // Mgmt: [macroId BE16, 0, action], size 6.
        let f = obm::set_macro_mgmt(7, 2);
        assert_eq!(&f.args[..4], &[0, 7, 0, 2]);
        assert_eq!(f.data_size, 6);
        let g = obm::get_macro_mgmt(7);
        assert_eq!(g.command_id, 0x8A);

        let f = obm::get_macro_id_list(0);
        assert_eq!(f.command_id, 0x8B);
    }

    #[test]
    fn obm_macro_data_parse() {
        let mut resp = ChromaFrame::request(0, 0x06, 0x04, 80);
        resp.args[0..2].copy_from_slice(&7u16.to_be_bytes());
        resp.args[2..4].copy_from_slice(&32u16.to_be_bytes());
        resp.args[4..6].copy_from_slice(&3u16.to_be_bytes());
        resp.args[6..9].copy_from_slice(&[1, 2, 3]);
        assert_eq!(
            obm::parse_macro_data(&resp),
            Some((7, 32, 3, vec![1, 2, 3]))
        );

        // Plain-id GET is the only accepted echo.
        resp.command_id = 0x84;
        assert_eq!(obm::parse_macro_data(&resp), None);
    }

    /// Set Chroma Effect — spectrum golden matches Synapse's live Trinity
    /// startup frame `… 00 06 0F 02 01 00 03 00 …` (REA §5/Q4, §6.4).
    #[test]
    fn region_chroma_effect_golden() {
        let f = region::chroma_effect(1, 0, RegionEffect::Spectrum);
        assert_eq!(&f.encode()[..14], &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x0F, 0x02, // header
            0x01, 0x00, 0x03, 0x00, 0x00, 0x00,             // args[0..6]
        ]);

        let f = region::chroma_effect(1, 0, RegionEffect::Static { r: 0xFF, g: 0x40, b: 0x20 });
        assert_eq!(f.data_size, 9);
        assert_eq!(&f.args[..9], &[1, 0, 0x01, 0, 0, 1, 0xFF, 0x40, 0x20]);

        let f = region::chroma_effect(
            1,
            2,
            RegionEffect::BreathDual { r1: 1, g1: 2, b1: 3, r2: 4, g2: 5, b2: 6 },
        );
        assert_eq!(f.data_size, 0x0C);
        assert_eq!(&f.args[..12], &[1, 2, 0x02, 0x02, 0, 2, 1, 2, 3, 4, 5, 6]);

        let f = region::chroma_effect(1, 0, RegionEffect::Wave { dir: 5 });
        assert_eq!(&f.args[..6], &[1, 0, 0x04, 2, 0x28, 0], "dir clamped 0..=2");

        let f = region::chroma_effect(1, 0, RegionEffect::Reactive { speed: 9, r: 1, g: 2, b: 3 });
        assert_eq!(&f.args[..9], &[1, 0, 0x05, 0, 4, 1, 1, 2, 3], "speed clamped 1..=4");
    }

    /// The Trinity's OpenRazer 3-zone static packet is exactly a Set Chroma
    /// Frame row with profileId=0/regionId=0 (REA §6.4 note).
    #[test]
    fn region_chroma_frame_equals_trinity_static() {
        let rgb: Vec<u8> = [1u8, 2, 3, 4, 5, 6, 7, 8, 9].to_vec();
        let frame = region::chroma_frame(0, 0, 0, 0, 2, &rgb);
        let static_zones = trinity::static_zones([1, 2, 3], [4, 5, 6], [7, 8, 9]);
        assert_eq!(frame.data_size, static_zones.data_size);
        assert_eq!(frame.command_class, static_zones.command_class);
        assert_eq!(frame.command_id, static_zones.command_id);
        assert_eq!(&frame.args[..14], &static_zones.args[..14]);
    }

    #[test]
    fn region_ids_and_led_params() {
        let f = region::get_region_ids();
        assert_eq!(&f.encode()[..8], &[0x00, 0x00, 0x00, 0x00, 0x00, 80, 0x0F, 0x80]);
        // LIVE response (2026-11-22, Trinity): 3 records x 5 bytes, region
        // id at byte 0 of each record — scroll wheel / logo / side panel.
        let mut resp = ChromaFrame::request(0, 0x0F, 0x80, 0x0F);
        resp.args[..15].copy_from_slice(&[
            0x01, 0x19, 0x03, 0x01, 0x01, 0x04, 0x19, 0x03, 0x00, 0x00, 0x11, 0x19, 0x03, 0x02,
            0x02,
        ]);
        assert_eq!(region::parse_region_ids(&resp), Some(vec![0x01, 0x04, 0x11]));

        let f = region::matrix_rgb_effect(0x06, &[0xFF, 0x00, 0x00]);
        assert_eq!(&f.encode()[..8], &[0x00, 0x00, 0x00, 0x00, 0x00, 80, 0x03, 0x0A]);
        assert_eq!(&f.args[..4], &[0x06, 0xFF, 0x00, 0x00]);

        let f = region::matrix_define_pattern(&[0x99; 70]);
        assert_eq!(f.data_size, 70);
        assert_eq!(f.command_id, 0x0B);

        let f = region::get_led_ids();
        assert_eq!(f.command_id, 0x89);
        assert_eq!(f.command_class, 0x03);

        let f = region::set_led_pulsating(&[1, 2, 3]);
        assert_eq!(&f.encode()[..8], &[0x00, 0x00, 0x00, 0x00, 0x00, 20, 0x03, 0x05]);
        assert_eq!(region::get_led_pulsating().command_id, 0x83);

        let f = region::set_led_sw_param(&[1]);
        assert_eq!(f.data_size, 6);
        assert_eq!(region::get_led_sw_param().command_id, 0x86);

        let f = region::set_led_transition_time(&[1]);
        assert_eq!(f.data_size, 6);
        assert_eq!(region::get_led_transition_time().command_id, 0x87);

        let f = region::set_led_rgb_max(&[1]);
        assert_eq!(f.data_size, 6);
        assert_eq!(region::get_led_rgb_max().command_id, 0x88);
    }

    #[test]
    fn nari_frame_layouts() {
        let f = nari::led_rgb(0x12, 0x34, 0x56);
        assert_eq!(
            &f[..12],
            &[0xFF, 0x0A, 0x00, 0xFF, 0x04, 0x12, 0xF1, 0x05, 0x72, 0x12, 0x34, 0x56]
        );

        let f = nari::haptics(true, 200);
        assert_eq!(&f[..11], &[0xFF, 0x0A, 0x00, 0xFF, 0x04, 0x02, 0xF1, 0x06, 0x20, 0x01, 0x64],
            "intensity clamped to 100");

        let f = nari::set_idle(true, 7200);
        assert_eq!(&f[..12], &[0xFF, 0x0A, 0x00, 0xFF, 0x04, 0x12, 0xF1, 0x05, 0x41, 0x01, 0x10, 0x0E],
            "7200 clamps to the 3600 s maximum (0x0E10 LE)");

        let f = nari::get_firmware();
        assert_eq!(&f[..10], &[0xFF, 0x0A, 0x00, 0xFD, 0x04, 0x07, 0xF1, 0x05, 0x02, 0x05]);

        let f = nari::get_idle();
        assert_eq!(&f[..9], &[0xFF, 0x0A, 0x00, 0xFD, 0x04, 0x12, 0xF1, 0x02, 0x41]);
    }
}
