<div align="center">

<img src="assets/icon.png" alt="Rust Synapse logo" width="112" height="112" />

# Rust Synapse

**Lightweight, open-source Razer Synapse recreation in Rust for Windows**

<p>
  <a href="https://github.com/Clascheurduturfu/rust-synapse/releases/latest">
    <img src="https://img.shields.io/github/v/release/Clascheurduturfu/rust-synapse?label=stable&color=44D62C&style=flat-square" alt="Stable Release" />
  </a>
  <a href="https://github.com/Clascheurduturfu/rust-synapse/releases">
    <img src="https://img.shields.io/github/v/release/Clascheurduturfu/rust-synapse?include_prereleases&label=preview&color=FD8611&style=flat-square" alt="Preview Release" />
  </a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-1f1f1f?style=flat-square&logo=windows&logoColor=44D62C" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20egui-1f1f1f?style=flat-square&logo=rust&logoColor=44D62C" alt="Rust + egui" />
  <img src="https://img.shields.io/badge/status-early%20%26%20unstable-E05D44?style=flat-square" alt="Early & Unstable" />
  <img src="https://img.shields.io/badge/tested%20devices-4-44D62C?style=flat-square" alt="4 Tested Devices" />
</p>

<p>
  <a href="https://github.com/Clascheurduturfu/rust-synapse/releases">Download</a> ·
  <a href="#tested-hardware-4-devices">Tested Hardware</a> ·
  <a href="#share-feedback--submit-your-razer-peripheral">Add Your Device CLI</a> ·
  <a href="#in-app-updates-stable--preview">In-App Updater</a> ·
  <a href="#build-from-source">Build from Source</a>
</p>

</div>

---

> [!WARNING]
> **Early & Unstable Software (`v0.1.0`)**
> Rust Synapse is an unofficial, experimental, from-scratch recreation of Razer Synapse in Rust for Windows. It is **very unstable**, incomplete, and **not affiliated with or endorsed by Razer Inc.** Hardware vendor commands write directly to device registers/on-board memory — **use at your own risk**.

---

## Highlights

- **Unified Profiles (On-Board + PC)** — Manage hardware On-Board Memory (OBM) slots alongside local PC profiles (`%APPDATA%\RustSynapse\profiles`) in a single dropdown & inspector, including **live detection of physical hardware profile-switch button presses**.
- **Per-Device Host Remapping & Macros** — Low-level Windows keyboard/mouse hooks attributed by physical device handle (`rsyn-input`) plus persistent macro recording and playback.
- **Direct USB/HID Vendor Controls** — Read and write DPI stages, polling rate, Game Mode, Chroma lighting effects/brightness, and OBM button/key assignments (`rsyn-core`).
- **Native Dark Hardware UI** — Fast standalone `rust-synapse.exe` built with `egui` / `eframe` with embedded device visuals and zero telemetry bloat.
- **Verified In-App Updater** — Supports **Stable** (`main`) and rolling **Preview** (`preview`) channels from GitHub Releases with SHA-256 verification and automatic rollback on failure.

## Tested Hardware (4 Devices)

Only these **4 Razer peripherals** have been tested (on physical hardware and USB/IP emulation):

| Device | VID:PID | Kind | Coverage |
|---|---|---|---|
| **Razer Naga Trinity** | `1532:0067` | Mouse | OBM slots/names/activation, 12/7/2 side-button grid, DPI stages, polling rate, region lighting, live hardware profile-switch detection |
| **Razer Huntsman V2** | `1532:026C` | Keyboard | OBM slots/names/key remaps (`0x02/0x8F` & `0x02/0x0D`), Gaming Mode, polling rate, Chroma lighting, live hardware profile-switch detection |
| **Razer Viper Mini** | `1532:008A` | Mouse | Probe, DPI, polling rate, lighting + host-level remapping |
| **Razer Nari Ultimate** | `1532:051A` | Headset | 64-byte `0xFF/0xFD/0xFE` battery/standby status & lighting/haptics protocol |

Other Razer HID devices fall back to generic detection and Windows host-level remapping, and have **not** been tested yet.

## Share Feedback & Submit Your Razer Peripheral

Feedback, bug reports, and new peripheral reports are very welcome on [**GitHub Issues**](https://github.com/Clascheurduturfu/rust-synapse/issues)!

If your Razer device isn't fully supported yet (or shows weird behavior), you can capture a shareable, strictly read-only snapshot using **`rsyn-snapshot.exe`** (bundled in every release ZIP) and attach it via the [Device Support & Feedback issue form](.github/ISSUE_TEMPLATE/device-support.md):

```powershell
# Interactive device picker -> writes .\snapshots\<pid>.snapshot.json
.\rsyn-snapshot.exe

# Non-interactive capture by USB PID
.\rsyn-snapshot.exe --pid 026C

# Also split out <pid>.json + <pid>.razer.json
.\rsyn-snapshot.exe --pid 026C --split

# Unpack an existing snapshot archive into a folder
.\rsyn-snapshot.exe --unpack .\snapshots\026c.snapshot.json --out .\profiles
```

- **Zero-admin & read-only** — captures USB device/config/string/BOS descriptors, reconstructed HID report descriptors, and safe vendor `GET` replies. It never issues `SET` writes or touches firmware/EEPROM.
- **Serial redacted by default** — device serial numbers are automatically wiped from both USB descriptors and vendor replies unless `--keep-serial` is explicitly passed.

## Architecture

```mermaid
flowchart LR
    UI["rsyn-app (egui UI + Updater)"] --> Core["rsyn-core (HID + Vendor Protocol)"]
    UI --> Input["rsyn-input (LL Hooks + Raw Input + Macros)"]
    CLI["rsyn-snapshot CLI (Read-only Capture)"] --> Core
```

| Crate / Folder | Role |
|---|---|
| `crates/rsyn-app` | `eframe` / `egui` desktop UI + GitHub Releases updater |
| `crates/rsyn-core` | HID device enumeration, Razer USB/HID protocol builders, TOML store |
| `crates/rsyn-input` | Windows low-level hook engine, physical-device attribution, macro runner |
| `crates/rsyn-snapshot` | Zero-admin read-only USB/HID/vendor snapshot CLI |
| `tools/hid_probe` | Standalone HID diagnostic utility (excluded from workspace) |
| `docs/` | Architecture, Razer protocol notes, remap engine design |
| `scripts/` | Release ZIP packager + SHA-256 checksum generator |

## In-App Updates (Stable & Preview)

Open **About (`?`) -> Software Updates** inside `rust-synapse.exe`:
- **Stable** tracks final releases published from `main`.
- **Preview** tracks rolling `-beta.N` prereleases published from `preview` (plus newer Stable finals).
- Downloads verify byte length, SHA-256 digests (`digest` metadata / `SHA256SUMS.txt`), safe ZIP paths, and extracted binary version (`--version`) before swapping with an automatic rollback backup.
- Local profiles and macros under `%APPDATA%\RustSynapse` remain untouched across updates.

## Build from Source

Requires Windows 10/11, the Windows SDK (`rc.exe` for embedding the executable icon), and a current Rust toolchain:

```powershell
# Run workspace unit tests (excluding live physical hardware tests)
cargo test --lib --bins --workspace

# Build release GUI + snapshot CLI
cargo build --release --bin rust-synapse --bin rsyn-snapshot

# Package release ZIP + SHA256SUMS.txt into %TEMP%\rsyn-dist
.\scripts\package-release.ps1 -OutDir "$env:TEMP\rsyn-dist"
```

## Known Limitations

- Windows blocks user-mode read/write opens on top-level keyboard/mouse HID collections (`UsagePage 0x01 / Usage 0x02, 0x06`); on-device commands only work when the peripheral exposes an accessible vendor control interface.
- Low-level hooks cannot intercept input on UAC/secure desktop prompts or elevated windows from an unelevated process, and games reading Raw Input / DirectInput directly may still observe un-suppressed events.
- OBM slot `#1` is hardware's read-only factory Default on tested Razer devices.

## Contributing & Security

- Please open an issue before large refactors, and keep any attached captures free of personal paths or unredacted serial numbers.
- If you find a security issue (e.g. in the updater or ZIP handling), report it privately or avoid sharing exploit details publicly until patched.

## Third-Party Protocol Credits

- [OpenRazer](https://github.com/openrazer/openrazer) — Razer command table references
- [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) — matrix/lighting frame format cross-checks
- [felixZmn/razer-nari-driver](https://github.com/felixZmn/razer-nari-driver) — Nari Ultimate headset protocol details

## License

No open-source license has been selected yet; all rights remain reserved by the repository owner until a `LICENSE` file is added.
