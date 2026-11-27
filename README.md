# Rust Synapse

> [!WARNING]
> **Early & Unstable Software (`v0.1.0`)**
> Rust Synapse is an unofficial, experimental, from-scratch recreation of Razer Synapse in Rust for Windows. It is **very unstable**, incomplete, and **not affiliated with or endorsed by Razer Inc.** Hardware vendor commands write directly to device registers/on-board memory — **use at your own risk**.

## Overview

Rust Synapse aims to provide a fast, lightweight, standalone Windows desktop app (`rust-synapse.exe`) for Razer peripherals without background telemetry or heavy runtimes:

- **Unified Profiles** — manage hardware On-Board Memory (OBM) slots alongside local PC profiles (`%APPDATA%\RustSynapse\profiles`) in one dropdown and inspector, including live detection of physical hardware profile-switch button presses.
- **Per-Device Host Remapping & Macros** — low-level Windows keyboard/mouse hooks attributed by physical device handle (`rsyn-input`) plus persistent macro recording/playback.
- **Direct USB/HID Vendor Controls** — read/write DPI stages, polling rate, Game Mode, lighting effects/brightness, and OBM button/key assignments (`rsyn-core`).
- **Synapse-Inspired UI** — dark hardware-centric interface built with `egui` / `eframe`.
- **In-App Updater** — checks GitHub Releases on **Stable** (`main`) or **Preview** (`preview`) channels with SHA-256 verification and automatic rollback on install failure.

## Tested Hardware (4 Devices)

Only the following **4 Razer peripherals** have been tested (on physical hardware and USB/IP emulation):

| Device | VID:PID | Type | What is tested |
|---|---|---|---|
| **Razer Naga Trinity** | `1532:0067` | Mouse | OBM slots/names/activation, 12/7/2 side-button grid, DPI stages, polling rate, region lighting, live hardware profile-switch detection |
| **Razer Huntsman V2** | `1532:026C` | Keyboard | OBM slots/names/key remaps (`0x02/0x8F` & `0x02/0x0D`), Gaming Mode, polling rate, Chroma lighting, live hardware profile-switch detection |
| **Razer Viper Mini** | `1532:008A` | Mouse | Probe/DPI/polling/lighting + host-level remapping |
| **Razer Nari Ultimate** | `1532:051A` | Headset | 64-byte `0xFF/0xFD/0xFE` battery/standby status & lighting/haptics protocol |

Other Razer HID devices fall back to generic detection and Windows host-level remapping, and have **not** been tested yet.

## Share Feedback & Help Add Your Razer Peripheral (`rsyn-snapshot`)

Bug reports, UI/UX feedback, and device compatibility reports are welcome on [GitHub Issues](https://github.com/Clascheurduturfu/rust-synapse/issues)!

If your Razer device isn't supported yet (or behaves unexpectedly), you can capture a shareable, read-only device snapshot using **`rsyn-snapshot.exe`** (included in every release ZIP) and attach it to the [Device Support & Feedback issue template](.github/ISSUE_TEMPLATE/device-support.md):

```powershell
# Interactive picker — saves .\snapshots\<pid>.snapshot.json
.\rsyn-snapshot.exe

# Non-interactive capture by USB PID
.\rsyn-snapshot.exe --pid 026C

# Also split out <pid>.json + <pid>.razer.json
.\rsyn-snapshot.exe --pid 026C --split

# Unpack an existing snapshot archive into a folder
.\rsyn-snapshot.exe --unpack .\snapshots\026c.snapshot.json --out .\profiles
```

What `rsyn-snapshot` does:
- **Zero-admin & strictly read-only** — captures USB device/config/string/BOS descriptors, reconstructed HID report descriptors, and safe read-only vendor `GET` replies. It never sends `SET` writes or touches firmware/EEPROM.
- **Privacy by default** — device serial numbers are automatically redacted from both the USB string descriptor and vendor cache unless `--keep-serial` is explicitly passed.

## In-App Updates (Stable & Preview)

Open **About (`?`) -> Software Updates** inside `rust-synapse.exe`:
- **Stable** tracks final releases published from `main`.
- **Preview** tracks rolling `-beta.N` prereleases published from `preview` (plus newer Stable finals).
- Updates verify byte length and release SHA-256 digests (`digest` metadata / `SHA256SUMS.txt`), validate ZIP contents before extraction, verify the extracted binary version (`--version`), and keep a rollback copy until the restarted process reports healthy.
- User profiles and macros under `%APPDATA%\RustSynapse` are untouched across updates.

## Build from Source

Requires Windows 10/11 and a current Rust toolchain (`cargo` / `rustc`):

```powershell
# Run workspace unit tests (excluding live physical hardware tests)
cargo test --lib --bins --workspace

# Build release GUI + snapshot CLI
cargo build --release
```

Outputs:
- `target\release\rust-synapse.exe`
- `target\release\rsyn-snapshot.exe`

To build a release ZIP package + `SHA256SUMS.txt` into a staging folder:

```powershell
.\scripts\package-release.ps1 -OutDir "$env:TEMP\rsyn-dist"
```

## Workspace Layout

- `crates/rsyn-core` — HID device enumeration, Razer USB/HID protocol builders, and TOML config/profile store
- `crates/rsyn-input` — Windows low-level input hook engine, physical-device attribution, and macro executor
- `crates/rsyn-app` — `eframe` / `egui` desktop application and GitHub Release updater
- `crates/rsyn-snapshot` — zero-admin read-only USB/HID/vendor snapshot CLI
- `tools/hid_probe` — standalone HID diagnostic probe utility (excluded from workspace)
- `docs/` — architecture, protocol, and input-engine design notes
- `scripts/` — release packaging script

## Known Limitations

- Windows blocks user-mode read/write opens on top-level keyboard/mouse HID collections (`UsagePage 0x01 / Usage 0x02, 0x06`); on-device commands only work when the peripheral exposes an accessible vendor control interface.
- Low-level Windows hooks cannot intercept input on UAC/secure desktop prompts or elevated windows from an unelevated process, and games reading Raw Input / DirectInput directly may still see raw events.
- OBM slot `#1` is factory read-only Default on tested Razer hardware.

## Contributing & Security

- Please open an issue before large refactors, and keep any submitted captures free of personal paths or unredacted serial numbers.
- If you discover a security issue (e.g., in the updater or ZIP handling), report it privately or avoid posting exploit details in public issues until a fix is released.

## Third-Party Protocol Credits

- [OpenRazer](https://github.com/openrazer/openrazer) — Razer command table references
- [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) — matrix/lighting frame format cross-checks
- [felixZmn/razer-nari-driver](https://github.com/felixZmn/razer-nari-driver) — Nari Ultimate headset protocol details

## License

No open-source license has been selected yet; all rights remain reserved by the repository owner until a `LICENSE` file is added.
