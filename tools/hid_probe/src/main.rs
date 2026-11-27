//! hid_probe — read-only Windows HID probe for the Rust Synapse project.
//!
//! Enumerates every present HID device interface via the SetupAPI, opens each
//! one, reports VID/PID, top-level collection usage, report sizes and product
//! string, and empirically tests open access levels (read+write / read-only /
//! query-only / none).
//!
//! For Razer (VID 0x1532) interfaces it additionally attempts READ-ONLY
//! feature report reads (`HidD_GetFeature`). The probe **never writes** to a
//! device: no `HidD_SetFeature`, no `HidD_SetOutputReport`, no `WriteFile`.
//!
//! Usage: `hid_probe.exe [output_markdown_path]`
//! (default: `docs/HID_PROBE_RESULTS.md`, relative to the current directory)

mod enumerate;
mod feature;
mod hid_info;
mod paths;
mod report;

use std::path::PathBuf;

use enumerate::enumerate_hid_interfaces;
use hid_info::probe_interface;
use report::{build_markdown, print_blocks, InterfaceProbe};

pub const PROBE_VERSION: &str = "0.2.1";

fn main() {
    println!(
        "hid_probe v{PROBE_VERSION} - READ-ONLY HID probe (no writes are sent to any device)\n"
    );

    let paths = match enumerate_hid_interfaces() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: HID interface enumeration failed: {e}");
            std::process::exit(1);
        }
    };

    println!(
        "Found {} HID device interface(s). Probing (read-only)...\n",
        paths.len()
    );

    let probes: Vec<InterfaceProbe> = paths.iter().map(|p| probe_interface(p)).collect();

    print_blocks(&probes);

    let out_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("docs/HID_PROBE_RESULTS.md"));

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }

    let md = build_markdown(&probes, PROBE_VERSION);
    match std::fs::write(&out_path, md) {
        Ok(()) => println!("\nSummary written to {}", out_path.display()),
        Err(e) => {
            eprintln!("error: failed to write {}: {e}", out_path.display());
            std::process::exit(2);
        }
    }
}
