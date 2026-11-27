//! Background worker threads — every device/protocol call lives here so no
//! egui frame ever blocks on HID/USB I/O.
//!
//! Messages come back over one mpsc channel ([`BgMsg`]); `app.rs` drains it
//! once per frame. Threads are fire-and-forget (`std::thread::spawn`); the
//! UI guards against duplicate work with in-flight flags.

use std::collections::BTreeMap;
use std::sync::mpsc::Sender;

use rsyn_core::{
    Device, DeviceAction, DeviceButton, DeviceId, MacroStorageInfo, ProtocolCaps, RegionEffect,
    Rgb, open_protocol,
};

use crate::app::sanitize_ascii;
use crate::updater::{
    ReleaseCandidate, SemVer, UpdateBgMsg, UpdateChannel, UpdaterConfig, WinHttpTransport,
    discover_updates_with_transport, download_candidate_bytes, verify_and_extract_zip,
};

/// Everything a background probe learned about one device.
#[derive(Clone, Debug, Default)]
pub struct ProbeData {
    /// Vendor control channel opened (`open_protocol` returned Some).
    pub opened: bool,
    pub caps: Option<ProtocolCaps>,
    pub firmware: Option<String>,
    pub serial: Option<String>,
    pub battery_pct: Option<u8>,
    /// Present when the battery query failed (e.g. Nari in standby — the
    /// device does not answer vendor queries until powered on).
    pub battery_error: Option<String>,
    pub brightness_pct: Option<u8>,
    pub dpi: Option<u16>,
    pub polling_hz: Option<u16>,
    pub game_mode: Option<bool>,
    /// When the channel could not be opened at all, the reason shown in the UI.
    #[allow(dead_code)]
    pub open_error: Option<String>,
}

impl ProbeData {
    pub fn no_channel() -> Self {
        Self {
            opened: false,
            open_error: Some("no writable control interface (OS-level remap only)".into()),
            ..Default::default()
        }
    }
}

#[derive(Debug)]
pub enum BgMsg {
    /// Result of a full `enumerate_devices()` scan.
    Enumerated(Vec<Device>),
    /// Result of a protocol probe (full or battery-only refresh).
    Probed { device: DeviceId, data: ProbeData },
    /// Lighting apply finished.
    Applied { device: DeviceId, ok: bool, detail: String },
    /// DPI / polling rate apply finished.
    PerformanceApplied {
        device: DeviceId,
        ok: bool,
        dpi: Option<u16>,
        polling_hz: Option<u16>,
        detail: String,
    },
    /// On-device (OBM) section result — profiles / regions / macro storage
    /// GETs, profile SETs, button writes, region effects.
    OnDevice { device: DeviceId, data: OnDeviceData },
    /// GitHub Releases updater status & download progress.
    Update(UpdateBgMsg),
    /// Free-form log line (per-step worker progress, etc.).
    Log(String),
}

/// Queried on-device profile info (class 0x05 GETs — verified safe).
#[derive(Clone, Debug, Default)]
pub struct ProfileSnapshot {
    pub ids: Vec<u8>,
    pub active: Option<u8>,
    pub names: BTreeMap<u8, String>,
    pub colors: BTreeMap<u8, Rgb>,
    /// True only if the device echoed at least one profile color via 0x05/0x8C.
    pub color_supported: bool,
    pub errors: Vec<String>,
}

/// Results of the on-device section workers, consumed by
/// `crate::ondevice::handle_result` on the UI thread.
#[derive(Debug)]
pub enum OnDeviceData {
    /// Safe profile GETs: id list + active id + per-id name/color.
    Profiles(Result<ProfileSnapshot, String>),
    /// Lightweight periodic check of the hardware's currently active profile slot (`0x05/0x84`).
    ActiveProfilePolled {
        epoch: u64,
        active: Result<u8, String>,
    },
    /// Safe region-id list GET (0x0F/0x80).
    Regions(Result<Vec<u8>, String>),
    /// Safe macro-storage GET (0x06/0x8E).
    MacroStorage(Result<MacroStorageInfo, String>),
    /// One device-profile SET (activate/create/delete/rename/color/reset).
    ProfileOp { op: String, id: u8, ok: bool, detail: String },
    /// The button-write batch (`(buttonId, layerCode, action, result)`).
    ButtonsApplied {
        ok: bool,
        detail: String,
        per_button: Vec<(u8, u8, DeviceAction, Result<(), String>)>,
    },
    /// Read-back of stored assignments for one layer (`0x02/0x8C`).
    ButtonsRead {
        layer_code: u8,
        results: Vec<(u8, Result<DeviceAction, String>)>,
    },
    /// Read-back of all mapped key entries for one keyboard profile & layer (`0x02/0x8F`).
    KeysRead {
        profile_id: u8,
        layer_code: u8,
        results: Result<Vec<(u8, DeviceAction)>, String>,
    },
    /// Single keyboard key assignment apply (`0x02/0x0D`).
    KeyApplied {
        profile_id: u8,
        fw_id: u8,
        layer_code: u8,
        action: DeviceAction,
        result: Result<(), String>,
    },
    /// Gaming Mode toggle (`0x00/0x00`).
    GameModeApplied {
        ok: bool,
        enabled: Option<bool>,
        detail: String,
    },
    /// One region effect (+ optional verified 3-zone static frame).
    RegionApplied { profile_id: u8, region_id: u8, effect: RegionEffect, ok: bool, detail: String },
}

/// Spawn a full enumeration scan.
pub fn spawn_enumerate(tx: Sender<BgMsg>) {
    std::thread::Builder::new()
        .name("enumerate".into())
        .spawn(move || {
            let devices = rsyn_core::enumerate_devices();
            let _ = tx.send(BgMsg::Enumerated(devices));
        })
        .expect("spawn enumerate thread");
}

/// What a probe should fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeKind {
    /// Open the protocol + firmware/serial/battery/brightness/dpi/polling.
    Full,
    /// Battery (and charging state) only — headset refresh button.
    Battery,
}

/// Spawn a protocol probe for one device (never on the UI thread: vendor
/// transactions retry with sleeps — hundreds of ms, up to seconds on a
/// standby Nari).
pub fn spawn_probe(tx: Sender<BgMsg>, dev: Device, kind: ProbeKind) {
    std::thread::Builder::new()
        .name(format!("probe-{:04X}", dev.pid))
        .spawn(move || {
            let data = run_probe(&dev, kind);
            let _ = tx.send(BgMsg::Probed { device: dev.id.clone(), data });
        })
        .expect("spawn probe thread");
}

fn run_probe(dev: &Device, kind: ProbeKind) -> ProbeData {
    let Some(mut proto) = open_protocol(dev) else {
        return ProbeData::no_channel();
    };
    let caps = *proto.caps();
    let mut data = ProbeData {
        opened: true,
        caps: Some(caps),
        ..Default::default()
    };
    if kind == ProbeKind::Battery {
        match proto.battery_pct() {
            Ok(b) => data.battery_pct = Some(b),
            Err(e) => data.battery_error = Some(e.to_string()),
        }
        return data;
    }

    data.firmware = proto.firmware().ok().map(|s| sanitize_ascii(&s)).filter(|s| !s.is_empty());
    data.serial = proto.serial().ok().map(|s| sanitize_ascii(&s)).filter(|s| !s.is_empty());
    if caps.battery {
        match proto.battery_pct() {
            Ok(b) => data.battery_pct = Some(b),
            Err(e) => data.battery_error = Some(e.to_string()),
        }
    }
    if caps.basic_led {
        data.brightness_pct = proto.get_brightness().ok();
    }
    if caps.dpi {
        data.dpi = proto.get_dpi_stage(1).ok();
    }
    if caps.polling {
        data.polling_hz = proto.get_polling_hz().ok();
    }
    if dev.kind == rsyn_core::DeviceKind::Keyboard {
        data.game_mode = proto.game_mode().ok();
    }
    data
}

/// Apply DPI and/or polling rate from explicit Performance tab clicks.
pub fn spawn_apply_performance(
    tx: Sender<BgMsg>,
    dev: Device,
    dpi: Option<u16>,
    polling_hz: Option<u16>,
) {
    std::thread::Builder::new()
        .name(format!("perf-{:04X}", dev.pid))
        .spawn(move || {
            let Some(mut proto) = open_protocol(&dev) else {
                let _ = tx.send(BgMsg::PerformanceApplied {
                    device: dev.id.clone(),
                    ok: false,
                    dpi: None,
                    polling_hz: None,
                    detail: "no writable control interface".into(),
                });
                return;
            };
            let mut detail = Vec::new();
            let mut ok = true;
            let mut applied_dpi = None;
            let mut applied_hz = None;

            if let Some(d) = dpi {
                match proto.set_dpi_stage(1, d) {
                    Ok(()) => {
                        applied_dpi = Some(d);
                        detail.push(format!("DPI {d} applied"));
                    }
                    Err(e) => {
                        ok = false;
                        detail.push(format!("DPI failed: {e}"));
                    }
                }
            }
            if let Some(hz) = polling_hz {
                match proto.set_polling_hz(hz) {
                    Ok(()) => {
                        applied_hz = Some(hz);
                        detail.push(format!("Polling {hz} Hz applied"));
                    }
                    Err(e) => {
                        ok = false;
                        detail.push(format!("Polling failed: {e}"));
                    }
                }
            }
            let _ = tx.send(BgMsg::PerformanceApplied {
                device: dev.id.clone(),
                ok,
                dpi: applied_dpi,
                polling_hz: applied_hz,
                detail: detail.join("; "),
            });
        })
        .expect("spawn perf thread");
}

/// Apply lighting (effect + brightness) to a device. Opens a fresh protocol
/// channel; device-mutating calls only ever happen on the user's explicit
/// Apply click (the UI spawns this thread then and only then).
pub fn spawn_apply_lighting(
    tx: Sender<BgMsg>,
    dev: Device,
    effect: rsyn_core::LightingEffect,
    color: rsyn_core::Rgb,
    brightness_pct: Option<u8>,
) {
    std::thread::Builder::new()
        .name(format!("apply-{:04X}", dev.pid))
        .spawn(move || {
            let Some(mut proto) = open_protocol(&dev) else {
                let _ = tx.send(BgMsg::Applied {
                    device: dev.id.clone(),
                    ok: false,
                    detail: "no writable control interface".into(),
                });
                return;
            };
            let mut detail = Vec::new();
            let mut ok = true;

            match proto.set_effect(effect, color) {
                Ok(()) => detail.push(format!("effect {effect:?} ok")),
                Err(e) if matches!(e, rsyn_core::ProtocolError::NotSupported) => {
                    match proto.set_static_color(rsyn_core::LedZone::All, color) {
                        Ok(()) => detail.push("static color ok".into()),
                        Err(e2) => {
                            ok = false;
                            detail.push(format!("effect failed: {e}; static failed: {e2}"));
                        }
                    }
                }
                Err(e) => {
                    ok = false;
                    detail.push(format!("effect failed: {e}"));
                }
            }

            if let Some(pct) = brightness_pct {
                match proto.set_brightness(pct) {
                    Ok(()) => detail.push(format!("brightness {pct}% ok")),
                    Err(e) => {
                        ok = false;
                        detail.push(format!("brightness failed: {e}"));
                    }
                }
            }

            let _ = tx.send(BgMsg::Applied {
                device: dev.id.clone(),
                ok,
                detail: detail.join("; "),
            });
        })
        .expect("spawn apply thread");
}

// ---------------------------------------------------------------------------
// On-device (OBM) section workers — profiles / button remap / regions /
// macro storage (REA findings §9).
// ---------------------------------------------------------------------------

/// Safe GET batch: profile id list + active id + per-id name/color.
pub fn spawn_ondevice_profiles(tx: Sender<BgMsg>, dev: Device) {
    std::thread::Builder::new()
        .name(format!("obm-profiles-{:04X}", dev.pid))
        .spawn(move || {
            let res = (|| -> Result<ProfileSnapshot, String> {
                let Some(mut proto) = open_protocol(&dev) else {
                    return Err("no writable control interface".into());
                };
                let ids = proto
                    .profile_ids()
                    .map_err(|e| format!("profile id list failed: {e}"))?;
                let mut snap = ProfileSnapshot { ids, ..Default::default() };
                match proto.active_profile() {
                    Ok(a) => snap.active = Some(a),
                    Err(e) => snap.errors.push(format!("active id read failed: {e}")),
                }
                for id in &snap.ids {
                    // Slot 1 is factory Default; firmware rejects 0x05/0x88 with status 3.
                    if *id > 1 {
                        match proto.profile_name(*id) {
                            Ok(n) => {
                                let clean: String = n
                                    .chars()
                                    .filter(|c| !c.is_control())
                                    .collect::<String>()
                                    .trim()
                                    .to_string();
                                snap.names.insert(*id, clean);
                            }
                            Err(rsyn_core::ProtocolError::DeviceStatus)
                            | Err(rsyn_core::ProtocolError::NotSupported) => {}
                            Err(e) => snap.errors.push(format!("profile {id} name: {e}")),
                        }
                    }
                    match proto.profile_color(*id) {
                        Ok(c) => {
                            snap.color_supported = true;
                            snap.colors.insert(*id, c);
                        }
                        Err(rsyn_core::ProtocolError::DeviceStatus)
                        | Err(rsyn_core::ProtocolError::NotSupported) => {}
                        Err(e) => snap.errors.push(format!("profile {id} color: {e}")),
                    }
                }
                Ok(snap)
            })();
            let _ = tx.send(BgMsg::OnDevice { device: dev.id.clone(), data: OnDeviceData::Profiles(res) });
        })
        .expect("spawn obm-profiles thread");
}

/// Safe single-packet GET (`0x05/0x84`) to detect physical hardware profile switches.
pub fn spawn_poll_active_profile(tx: Sender<BgMsg>, dev: Device, epoch: u64) {
    std::thread::Builder::new()
        .name(format!("prof-poll-{:04X}", dev.pid))
        .spawn(move || {
            let active = match open_protocol(&dev) {
                Some(mut proto) => proto.active_profile().map_err(|e| e.to_string()),
                None => Err("no writable control interface".into()),
            };
            let _ = tx.send(BgMsg::OnDevice {
                device: dev.id.clone(),
                data: OnDeviceData::ActiveProfilePolled { epoch, active },
            });
        })
        .expect("spawn prof-poll thread");
}

/// Check GitHub Releases for a newer version on `channel` (one-shot network call).
pub fn spawn_check_updates(
    tx: Sender<BgMsg>,
    installed: SemVer,
    channel: UpdateChannel,
    cfg: UpdaterConfig,
    epoch: u64,
) {
    std::thread::Builder::new()
        .name("updater-check".into())
        .spawn(move || {
            let transport = WinHttpTransport;
            let result = discover_updates_with_transport(&transport, &installed, channel, &cfg);
            let _ = tx.send(BgMsg::Update(UpdateBgMsg::Checked { epoch, result }));
        })
        .expect("spawn updater-check thread");
}

/// Download, verify SHA-256 + length, extract to `staging_dir`, and verify `--version`.
pub fn spawn_prepare_update(
    tx: Sender<BgMsg>,
    candidate: ReleaseCandidate,
    cfg: UpdaterConfig,
    staging_dir: std::path::PathBuf,
    epoch: u64,
) {
    std::thread::Builder::new()
        .name("updater-download".into())
        .spawn(move || {
            let transport = WinHttpTransport;
            let res = (|| {
                let mut last_sent: u64 = 0;
                let (bytes, sha) = download_candidate_bytes(&transport, &candidate, &cfg, |done, total| {
                    if done == 0 || done.saturating_sub(last_sent) >= 64 * 1024 || Some(done) == total {
                        last_sent = done;
                        let _ = tx.send(BgMsg::Update(UpdateBgMsg::DownloadProgress {
                            epoch,
                            downloaded: done,
                            total,
                        }));
                    }
                })?;
                verify_and_extract_zip(&bytes, &sha, &candidate.version, &staging_dir, true)
            })();
            let _ = tx.send(BgMsg::Update(UpdateBgMsg::Prepared {
                epoch,
                candidate,
                result: res,
            }));
        })
        .expect("spawn updater-download thread");
}

/// Safe GET: lighting region id list.
pub fn spawn_ondevice_regions(tx: Sender<BgMsg>, dev: Device) {
    std::thread::Builder::new()
        .name(format!("obm-regions-{:04X}", dev.pid))
        .spawn(move || {
            let res = (|| -> Result<Vec<u8>, String> {
                let Some(mut proto) = open_protocol(&dev) else {
                    return Err("no writable control interface".into());
                };
                proto.region_ids().map_err(|e| format!("region id list failed: {e}"))
            })();
            let _ = tx.send(BgMsg::OnDevice { device: dev.id.clone(), data: OnDeviceData::Regions(res) });
        })
        .expect("spawn obm-regions thread");
}

/// Safe GET: on-device macro storage info.
pub fn spawn_ondevice_macro_storage(tx: Sender<BgMsg>, dev: Device) {
    std::thread::Builder::new()
        .name(format!("obm-macros-{:04X}", dev.pid))
        .spawn(move || {
            let res = (|| -> Result<MacroStorageInfo, String> {
                let Some(mut proto) = open_protocol(&dev) else {
                    return Err("no writable control interface".into());
                };
                proto.macro_storage().map_err(|e| format!("macro storage query failed: {e}"))
            })();
            let _ = tx.send(BgMsg::OnDevice {
                device: dev.id.clone(),
                data: OnDeviceData::MacroStorage(res),
            });
        })
        .expect("spawn obm-macros thread");
}

/// One device-profile SET. Spawned ONLY from an explicit user click.
#[derive(Clone, Debug)]
pub enum DeviceProfileOp {
    Activate(u8),
    Create(u8),
    Delete(u8),
    Rename(u8, String),
    Color(u8, Rgb),
    Reset(u8),
}

impl DeviceProfileOp {
    fn label(&self) -> &'static str {
        match self {
            Self::Activate(_) => "activate",
            Self::Create(_) => "create",
            Self::Delete(_) => "delete",
            Self::Rename(..) => "rename",
            Self::Color(..) => "color",
            Self::Reset(_) => "reset",
        }
    }
    fn id(&self) -> u8 {
        match self {
            Self::Activate(i) | Self::Create(i) | Self::Delete(i) | Self::Rename(i, _)
            | Self::Color(i, _) | Self::Reset(i) => *i,
        }
    }
}

pub fn spawn_ondevice_profile_op(tx: Sender<BgMsg>, dev: Device, op: DeviceProfileOp) {
    std::thread::Builder::new()
        .name(format!("obm-profileop-{:04X}", dev.pid))
        .spawn(move || {
            let data = match open_protocol(&dev) {
                None => OnDeviceData::ProfileOp {
                    op: op.label().into(),
                    id: op.id(),
                    ok: false,
                    detail: "no writable control interface".into(),
                },
                Some(mut proto) => {
                    let (ok, detail) = match &op {
                        DeviceProfileOp::Reset(slot_id) => {
                            reset_slot_like_synapse(&mut *proto, &dev, *slot_id)
                        }
                        _ => {
                            let r = match &op {
                                DeviceProfileOp::Activate(id) => proto.activate_profile(*id),
                                DeviceProfileOp::Create(id) => proto.create_profile(*id),
                                DeviceProfileOp::Delete(id) => proto.delete_profile(*id),
                                DeviceProfileOp::Rename(id, name) => proto.set_profile_name(*id, name),
                                DeviceProfileOp::Color(id, c) => proto.set_profile_color(*id, *c),
                                DeviceProfileOp::Reset(_) => unreachable!(),
                            };
                            (
                                r.is_ok(),
                                r.err().map(|e| e.to_string()).unwrap_or_else(|| "ok".into()),
                            )
                        }
                    };
                    OnDeviceData::ProfileOp {
                        op: op.label().into(),
                        id: op.id(),
                        ok,
                        detail,
                    }
                }
            };
            let _ = tx.send(BgMsg::OnDevice { device: dev.id.clone(), data });
        })
        .expect("spawn obm-profileop thread");
}

/// Synapse 4's `obmEngine` resets profiles by restoring every non-default
/// binding (Normal + Hypershift) via single-key/button SETs rather than calling `0x05/0x0B`.
fn reset_slot_like_synapse(
    proto: &mut dyn rsyn_core::DeviceProtocol,
    dev: &Device,
    slot_id: u8,
) -> (bool, String) {
    use rsyn_core::{ButtonLayer, DeviceAction, DeviceKind, keys};
    let mut writes = 0usize;
    match dev.kind {
        DeviceKind::Keyboard => {
            for layer in [ButtonLayer::Normal, ButtonLayer::Hypershift] {
                let entries = match proto.key_assignments(slot_id, layer) {
                    Ok(e) => e,
                    Err(e) => return (false, format!("key read failed: {e}")),
                };
                for (fw_id, cur) in entries {
                    if keys::razer_fw_id_to_key(fw_id).is_none() {
                        continue;
                    }
                    if crate::ondevice::is_default_keyboard_action(fw_id, layer.code(), &cur) {
                        continue;
                    }
                    let def = if layer == ButtonLayer::Hypershift {
                        DeviceAction::Off
                    } else {
                        keys::default_key_action(fw_id).unwrap_or(DeviceAction::Off)
                    };
                    if let Err(e) = proto.set_key_action(slot_id, fw_id, layer, &def) {
                        return (false, format!("key fw#{fw_id} reset failed: {e}"));
                    }
                    writes += 1;
                }
            }
        }
        DeviceKind::Mouse => {
            let mut ids: Vec<u8> = crate::ondevice::trinity_side_buttons()
                .iter()
                .map(|(_, b)| *b)
                .collect();
            ids.extend(crate::ondevice::standard_buttons().iter().map(|(_, b)| *b));
            for layer in [ButtonLayer::Normal, ButtonLayer::Hypershift] {
                for &btn_id in &ids {
                    let Ok(cur) = proto.button_action_for_profile(slot_id, DeviceButton(btn_id), layer) else {
                        continue;
                    };
                    if crate::ui::mouse_page::is_default_mouse_action(btn_id, layer.code(), &cur) {
                        continue;
                    }
                    let def = crate::ondevice::default_mouse_action(btn_id, layer);
                    if let Err(e) = proto.set_button_action_for_profile(slot_id, DeviceButton(btn_id), layer, &def) {
                        return (false, format!("button {btn_id} reset failed: {e}"));
                    }
                    writes += 1;
                }
            }
        }
        _ => {
            return match proto.reset_profile(slot_id) {
                Ok(()) => (true, "ok".into()),
                Err(e) => (false, e.to_string()),
            };
        }
    }
    if writes == 0 {
        (true, "already at factory defaults".into())
    } else {
        (true, format!("reset {writes} binding(s) to factory defaults"))
    }
}

/// Apply pending on-device button assignments. Spawned ONLY from user action.
pub fn spawn_ondevice_apply_buttons(
    tx: Sender<BgMsg>,
    dev: Device,
    profile_id: Option<u8>,
    writes: Vec<(u8, u8, DeviceAction)>,
) {
    std::thread::Builder::new()
        .name(format!("obm-buttons-{:04X}", dev.pid))
        .spawn(move || {
            let Some(mut proto) = open_protocol(&dev) else {
                let per_button = writes
                    .into_iter()
                    .map(|(b, l, a)| (b, l, a, Err("no writable control interface".to_string())))
                    .collect();
                let _ = tx.send(BgMsg::OnDevice {
                    device: dev.id.clone(),
                    data: OnDeviceData::ButtonsApplied {
                        ok: false,
                        detail: "no writable control interface".into(),
                        per_button,
                    },
                });
                return;
            };

            let mut per_button: Vec<(u8, u8, DeviceAction, Result<(), String>)> = Vec::new();
            for (b, l, a) in &writes {
                let layer = crate::ondevice::layer_from_code(*l);
                let res = match profile_id {
                    Some(pid) => proto.set_button_action_for_profile(pid, DeviceButton(*b), layer, a),
                    None => proto.set_button_action(DeviceButton(*b), layer, a),
                };
                per_button.push((*b, *l, a.clone(), res.map_err(|e| e.to_string())));
            }
            let ok = per_button.iter().all(|(_, _, _, r)| r.is_ok());
            let failed = per_button.iter().filter(|(_, _, _, r)| r.is_err()).count();
            let detail = if failed == 0 {
                format!("wrote {} assignment(s) to on-board memory", per_button.len())
            } else {
                format!(
                    "wrote {} assignment(s), {failed} failed",
                    per_button.len() - failed
                )
            };
            let _ = tx.send(BgMsg::Log(format!("OBM ({}): {detail}", dev.name)));
            let _ = tx.send(BgMsg::OnDevice {
                device: dev.id.clone(),
                data: OnDeviceData::ButtonsApplied { ok, detail, per_button },
            });
        })
        .expect("spawn obm-buttons thread");
}

/// Read back the stored assignments of one layer (`0x02/0x8C`).
pub fn spawn_ondevice_read_buttons(
    tx: Sender<BgMsg>,
    dev: Device,
    profile_id: Option<u8>,
    layer_code: u8,
    button_ids: Vec<u8>,
) {
    std::thread::Builder::new()
        .name(format!("obm-read-{:04X}", dev.pid))
        .spawn(move || {
            let layer = crate::ondevice::layer_from_code(layer_code);
            let results: Vec<(u8, Result<DeviceAction, String>)> = match open_protocol(&dev) {
                None => button_ids
                    .into_iter()
                    .map(|b| (b, Err("no writable control interface".into())))
                    .collect(),
                Some(mut proto) => button_ids
                    .into_iter()
                    .map(|b| {
                        let res = match profile_id {
                            Some(pid) => proto.button_action_for_profile(pid, DeviceButton(b), layer),
                            None => proto.button_action(DeviceButton(b), layer),
                        };
                        (b, res.map_err(|e| e.to_string()))
                    })
                    .collect(),
            };
            let _ = tx.send(BgMsg::OnDevice {
                device: dev.id.clone(),
                data: OnDeviceData::ButtonsRead { layer_code, results },
            });
        })
        .expect("spawn obm-read thread");
}

/// Read back all mapped key entries for one keyboard profile & layer (`0x02/0x8F`).
pub fn spawn_ondevice_read_keys(
    tx: Sender<BgMsg>,
    dev: Device,
    profile_id: u8,
    layer_code: u8,
) {
    std::thread::Builder::new()
        .name(format!("obm-keys-read-{:04X}", dev.pid))
        .spawn(move || {
            let layer = crate::ondevice::layer_from_code(layer_code);
            let results = match open_protocol(&dev) {
                None => Err("no writable control interface".into()),
                Some(mut proto) => proto
                    .key_assignments(profile_id, layer)
                    .map_err(|e| e.to_string()),
            };
            let _ = tx.send(BgMsg::OnDevice {
                device: dev.id.clone(),
                data: OnDeviceData::KeysRead { profile_id, layer_code, results },
            });
        })
        .expect("spawn obm-keys-read thread");
}

/// Apply one key assignment on a keyboard profile (`0x02/0x0D`).
pub fn spawn_ondevice_apply_key(
    tx: Sender<BgMsg>,
    dev: Device,
    profile_id: u8,
    fw_id: u8,
    layer_code: u8,
    action: DeviceAction,
) {
    std::thread::Builder::new()
        .name(format!("obm-key-set-{:04X}", dev.pid))
        .spawn(move || {
            let layer = crate::ondevice::layer_from_code(layer_code);
            let result = match open_protocol(&dev) {
                None => Err("no writable control interface".into()),
                Some(mut proto) => proto
                    .set_key_action(profile_id, fw_id, layer, &action)
                    .map_err(|e| e.to_string()),
            };
            let _ = tx.send(BgMsg::OnDevice {
                device: dev.id.clone(),
                data: OnDeviceData::KeyApplied {
                    profile_id,
                    fw_id,
                    layer_code,
                    action,
                    result,
                },
            });
        })
        .expect("spawn obm-key-set thread");
}

/// Toggle Gaming Mode (Win-key lock) on a keyboard (`0x00/0x00`).
pub fn spawn_set_game_mode(tx: Sender<BgMsg>, dev: Device, on: bool) {
    std::thread::Builder::new()
        .name(format!("gamemode-{:04X}", dev.pid))
        .spawn(move || {
            let Some(mut proto) = open_protocol(&dev) else {
                let _ = tx.send(BgMsg::OnDevice {
                    device: dev.id.clone(),
                    data: OnDeviceData::GameModeApplied {
                        ok: false,
                        enabled: None,
                        detail: "no writable control interface".into(),
                    },
                });
                return;
            };
            let data = match proto.set_game_mode(on) {
                Ok(()) => OnDeviceData::GameModeApplied {
                    ok: true,
                    enabled: Some(on),
                    detail: format!("Gaming Mode {}", if on { "ON" } else { "OFF" }),
                },
                Err(e) => OnDeviceData::GameModeApplied {
                    ok: false,
                    enabled: None,
                    detail: format!("Gaming Mode failed: {e}"),
                },
            };
            let _ = tx.send(BgMsg::OnDevice { device: dev.id.clone(), data });
        })
        .expect("spawn gamemode thread");
}

/// Apply one region effect. Spawned ONLY from Apply click.
pub fn spawn_ondevice_region_apply(
    tx: Sender<BgMsg>,
    dev: Device,
    profile_id: u8,
    region_id: u8,
    effect: RegionEffect,
    static_frame_rgb: Option<[u8; 9]>,
) {
    std::thread::Builder::new()
        .name(format!("obm-region-{:04X}", dev.pid))
        .spawn(move || {
            let Some(mut proto) = open_protocol(&dev) else {
                let _ = tx.send(BgMsg::OnDevice {
                    device: dev.id.clone(),
                    data: OnDeviceData::RegionApplied {
                        profile_id,
                        region_id,
                        effect,
                        ok: false,
                        detail: "no writable control interface".into(),
                    },
                });
                return;
            };
            let mut detail = Vec::new();
            let mut ok = true;
            match proto.set_region_effect(profile_id, region_id, effect) {
                Ok(()) => detail.push(format!(
                    "effect {} ok",
                    crate::ondevice::region_effect_name(&effect)
                )),
                Err(e) => {
                    ok = false;
                    detail.push(format!("effect failed: {e}"));
                }
            }
            if let Some(rgb) = static_frame_rgb {
                match proto.set_region_frame(0, 0, 0, 0, 2, &rgb) {
                    Ok(()) => detail.push("3-zone static frame ok (scroll/logo/side)".into()),
                    Err(e) => {
                        ok = false;
                        detail.push(format!("static frame failed: {e}"));
                    }
                }
            }
            let _ = tx.send(BgMsg::OnDevice {
                device: dev.id.clone(),
                data: OnDeviceData::RegionApplied {
                    profile_id,
                    region_id,
                    effect,
                    ok,
                    detail: detail.join("; "),
                },
            });
        })
        .expect("spawn obm-region thread");
}
