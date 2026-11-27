//! `rsyn-snapshot` — zero-admin device snapshot CLI for Razer peripherals.
//!
//! Captures full USB device/config/string/BOS descriptors + reconstructed multi-collection
//! HID report descriptors + safe read-only vendor GET replies into a single shareable
//! `<pid>.snapshot.json` file (and optionally unpacks directly to `razer-usbip-emu`'s
//! `<pid>.json` + `<pid>.razer.json` files).

mod razer_probe;
mod schema;
mod usb_capture;

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use schema::{
    DeviceSnapshot, RAZER_VID, RazerCache, SNAPSHOT_FORMAT, redact_serial, unpack_snapshot,
};
use usb_capture::DiscoveredUsbDevice;

struct CliArgs {
    list: bool,
    pid: Option<u16>,
    all: bool,
    all_usb: bool,
    out_dir: PathBuf,
    split: bool,
    no_probe: bool,
    redact_serial: bool,
    unpack: Option<PathBuf>,
    help: bool,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut cfg = CliArgs {
        list: false,
        pid: None,
        all: false,
        all_usb: false,
        out_dir: PathBuf::from("snapshots"),
        split: false,
        no_probe: false,
        redact_serial: false,
        unpack: None,
        help: false,
    };

    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => cfg.help = true,
            "--list" => cfg.list = true,
            "--all" => cfg.all = true,
            "--all-usb" => cfg.all_usb = true,
            "--split" => cfg.split = true,
            "--no-probe" => cfg.no_probe = true,
            "--redact-serial" => cfg.redact_serial = true,
            "--pid" => {
                let raw = it.next().ok_or("--pid requires a hex value (e.g. 026C)")?;
                let hex = raw.trim().trim_start_matches("0x").trim_start_matches("0X");
                cfg.pid = Some(
                    u16::from_str_radix(hex, 16)
                        .map_err(|_| format!("invalid hex PID '{raw}'"))?,
                );
            }
            "--out" => {
                let dir = it.next().ok_or("--out requires a directory path")?;
                cfg.out_dir = PathBuf::from(dir);
            }
            "--unpack" => {
                let file = it.next().ok_or("--unpack requires a snapshot JSON path")?;
                cfg.unpack = Some(PathBuf::from(file));
            }
            other => return Err(format!("unknown flag '{other}' (pass --help for usage)")),
        }
    }
    Ok(cfg)
}

fn print_help() {
    println!(
        "\
rsyn-snapshot v{} — Read-only Razer USB descriptor & vendor GET snapshot CLI

USAGE:
  rsyn-snapshot [OPTIONS]

SELECTION (omit all to pick interactively):
  --list               List detected USB devices and exit
  --pid <HEX>          Capture only the device with USB PID <HEX> (e.g. 026C)
  --all                Capture every detected Razer (VID 1532) device
  --all-usb            Include non-Razer USB devices in list/selection

OUTPUT:
  --out <DIR>          Output directory (default: .\\snapshots)
  --split              Also write razer-usbip-emu files (<pid>.json + <pid>.razer.json)
  --unpack <FILE>      Unpack a <pid>.snapshot.json into <pid>.json + <pid>.razer.json
  --no-probe           Skip read-only vendor HID GET queries (USB descriptors only)
  --redact-serial      Blank out USB & vendor serial numbers before saving
  -h, --help           Show this message",
        env!("CARGO_PKG_VERSION")
    );
}

fn print_devices(devices: &[DiscoveredUsbDevice]) {
    for (i, d) in devices.iter().enumerate() {
        let name = d.product_name.as_deref().unwrap_or("USB Device");
        println!(
            "  [{}] {:04X}:{:04X}  {}  (port {}, {} HID collections)",
            i + 1,
            d.vid,
            d.pid,
            name,
            d.port,
            d.hid_collections
        );
    }
}

fn prompt_selection(devices: &[DiscoveredUsbDevice]) -> Result<Vec<usize>, String> {
    println!("Detected devices:");
    print_devices(devices);
    print!("\nSelect device [1..{}] or 'a' for all: ", devices.len());
    io::stdout().flush().map_err(|e| e.to_string())?;

    let mut line = String::new();
    io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    let trimmed = line.trim();
    if trimmed.eq_ignore_ascii_case("a") || trimmed.eq_ignore_ascii_case("all") {
        return Ok((0..devices.len()).collect());
    }
    let idx: usize = trimmed
        .parse()
        .map_err(|_| format!("invalid selection '{trimmed}'"))?;
    if idx == 0 || idx > devices.len() {
        return Err(format!("selection {idx} out of range 1..={}", devices.len()));
    }
    Ok(vec![idx - 1])
}

fn run_unpack(snapshot_path: &Path, out_dir: &Path) -> Result<(), String> {
    let raw = std::fs::read_to_string(snapshot_path)
        .map_err(|e| format!("read {}: {e}", snapshot_path.display()))?;
    let snap: DeviceSnapshot = serde_json::from_str(&raw)
        .map_err(|e| format!("parse {}: {e}", snapshot_path.display()))?;
    let (usb_path, razer_path) = unpack_snapshot(&snap, out_dir)?;
    println!("Unpacked {} ->", snapshot_path.display());
    println!("  USB profile:   {}", usb_path.display());
    println!("  Vendor cache:  {}", razer_path.display());
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cfg = parse_args()?;
    if cfg.help {
        print_help();
        return Ok(());
    }
    if let Some(path) = &cfg.unpack {
        return run_unpack(path, &cfg.out_dir);
    }

    let vid_filter = (!cfg.all_usb && cfg.pid.is_none()).then_some(RAZER_VID);
    let devices = usb_capture::enumerate_usb_devices(vid_filter)?;
    if devices.is_empty() {
        return Err("no matching USB devices found".into());
    }

    if cfg.list {
        print_devices(&devices);
        return Ok(());
    }

    let selected: Vec<usize> = if let Some(target_pid) = cfg.pid {
        let mut hits = Vec::new();
        for (i, d) in devices.iter().enumerate() {
            if d.pid == target_pid && (cfg.all_usb || d.vid == RAZER_VID) {
                hits.push(i);
            }
        }
        if hits.is_empty() {
            return Err(format!("no connected device with PID {:04X}", target_pid));
        }
        hits
    } else if cfg.all {
        (0..devices.len()).collect()
    } else {
        prompt_selection(&devices)?
    };

    std::fs::create_dir_all(&cfg.out_dir)
        .map_err(|e| format!("create output dir {}: {e}", cfg.out_dir.display()))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    for idx in selected {
        let dev = &devices[idx];
        println!(
            "Capturing {:04X}:{:04X} ({})...",
            dev.vid,
            dev.pid,
            dev.product_name.as_deref().unwrap_or(&dev.instance_id)
        );
        let (mut usb, product_name) = usb_capture::capture_usb_profile(dev)?;
        let mut vendor = if !cfg.no_probe && dev.vid == RAZER_VID {
            razer_probe::probe_vendor_readonly(dev.vid, dev.pid)?
        } else {
            RazerCache::default()
        };
        if cfg.redact_serial {
            redact_serial(&mut usb, &mut vendor);
        }

        let snapshot = DeviceSnapshot {
            format: SNAPSHOT_FORMAT.into(),
            captured_at_unix: now,
            product_name,
            usb,
            vendor,
        };
        let snap_path = cfg.out_dir.join(format!("{:04x}.snapshot.json", dev.pid));
        let json = serde_json::to_string_pretty(&snapshot)
            .map_err(|e| format!("serialize snapshot: {e}"))?;
        std::fs::write(&snap_path, json)
            .map_err(|e| format!("write {}: {e}", snap_path.display()))?;

        println!(
            "  Saved snapshot: {} ({} HID interface(s), {} Razer / {} Nari GET replies)",
            snap_path.display(),
            snapshot.usb.hid_report_descriptors.len(),
            snapshot.vendor.razer.len(),
            snapshot.vendor.nari.len()
        );

        if cfg.split {
            let (usb_p, razer_p) = unpack_snapshot(&snapshot, &cfg.out_dir)?;
            println!("  Split files:    {}, {}", usb_p.display(), razer_p.display());
        }
    }

    Ok(())
}
