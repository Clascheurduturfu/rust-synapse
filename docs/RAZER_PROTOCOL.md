# Razer USB HID Vendor Protocol — Reference

_Doc version: 1.1 — 2026-11-22. Written for **Rust Synapse**; target devices: Razer Huntsman V2 (PID 0x026C), Razer Naga Trinity (PID 0x0067), Razer Nari Ultimate (PID 0x051A), all VID 0x1532._

_**v1.1 corrections** (Synapse RE wave, `SYNAPSE_REA_FINDINGS.md`): §10.2 rewritten — the Trinity MI_00 control channel IS reachable from user mode (GENERIC_WRITE-only open); transaction-ID model corrected to Synapse's free-running 5-bit counter (§4.3); on-device remap/profile/macro/region-lighting commands referenced (§7.6); capability matrix §9 updated; §12 questions 1/2/9 resolved._

This document is the protocol foundation for the Synapse re-implementation. Every claim cites a source file (keys defined in §2). Anything not verifiable from source is marked **UNCERTAIN** rather than guessed.

---

## Table of contents

1. [Executive summary](#1-executive-summary)
2. [Sources and citation keys](#2-sources-and-citation-keys)
3. [Transport fundamentals](#3-transport-fundamentals)
4. [The 90-byte Chroma frame](#4-the-90-byte-chroma-frame)
5. [CRC algorithm](#5-crc-algorithm)
6. [Per-device control channel + transaction IDs](#6-per-device-control-channel--transaction-ids)
7. [Command reference (90-byte family)](#7-command-reference-90-byte-family)
8. [The Nari 64-byte protocol](#8-the-nari-64-byte-protocol)
9. [Capability matrix](#9-capability-matrix)
10. [Windows access reality](#10-windows-access-reality)
11. [Rust sketches](#11-rust-sketches)
12. [Open questions / UNCERTAIN list](#12-open-questions--uncertain-list)

---

## 1. Executive summary

- Razer keyboards/mice use a **90-byte HID feature report** ("Chroma frame", no report ID, i.e. Windows report ID `0x00`) exchanged as a **SET_REPORT → GET_REPORT pair** on one specific USB interface per device. The device stores the response of the last SET; the host reads it back with GET_REPORT. [ORCOMMON]
- Frame = 8-byte header + 80 argument bytes + CRC + reserved. Checksum is a **plain XOR of bytes 2..87** (skips status and transaction_id, covers everything else up to args end). [ORCOMMON]
- **Interface selection is per-device**: Huntsman V2 control channel = USB **interface 3** [ORK], Naga Trinity = **interface 0** (the mouse interface itself) [ORM], Nari Ultimate = **interface 5** with a completely different **64-byte, report-ID-0xFF, CRC-less frame** [NARI-PR][GIST][ISSUE974].
- On Windows, the keyboard/mouse *input* collections hard-block read-write opens (see §10) — but **GENERIC_WRITE alone is granted on them**, which is all the vendor protocol needs: Huntsman V2 (MI_03) and Nari (MI_05 col03) are fully usable from user mode, and the Naga Trinity's control interface MI_00 works through a **write-only** open [REA; verified live — §10.2].
- OpenRazer master has **no** on-device key/button remap and **no** macro key engine — only M-key/G-key LED toggles. Synapse **does** write button remaps, profiles and full macro data into the device (Trinity verified; keyboards likely) — command tables in `SYNAPSE_REA_FINDINGS.md` §2, implemented in rsyn-core. [ORK][ORM][REA]

---

## 2. Sources and citation keys

| Key | Source |
|---|---|
| **ORCOMMON** | OpenRazer `driver/razercommon.c` + `driver/razercommon.h` (master, tree commit `ab24528`, driver version string 3.12.1) — github.com/openrazer/openrazer |
| **ORCHROMA** | OpenRazer `driver/razerchromacommon.c` + `.h` — all shared command builders with example frames in comments |
| **ORK** | OpenRazer `driver/razerkbd_driver.c` + `.h` — keyboard driver (Huntsman V2 = `USB_DEVICE_ID_RAZER_HUNTSMAN_V2 0x026C` in razerkbd_driver.h:85) |
| **ORM** | OpenRazer `driver/razermouse_driver.c` + `.h` — mouse driver (Naga Trinity = `USB_DEVICE_ID_RAZER_NAGA_TRINITY 0x0067` in razermouse_driver.h:50) |
| **ORKBD-PY** | OpenRazer daemon `daemon/openrazer_daemon/hardware/keyboards.py` — `RazerHuntsmanV2` class (keyboards.py:565) |
| **ORMOUSE-PY** | OpenRazer daemon `daemon/openrazer_daemon/hardware/mouse.py` — `RazerNagaTrinity` class (mouse.py:499) |
| **KRKN** | OpenRazer `driver/razerkraken_driver.c` — Kraken headsets (different sub-protocol; context for headset family) |
| **NARI-PR** | OpenRazer **PR #2957** "Add support for Razer Nari and Nari Ultimate headsets" (OPEN, **not merged** as of 2026-11-22); fork `notpixxl/openrazer` branch `feat/razer-nari-support`: `driver/razernari_driver.c/.h`, `daemon/.../headsets.py`, fake-driver cfg. PID map: 0x051A Nari Ultimate Wireless, 0x051B Nari Ultimate Wired, 0x051C Nari, 0x051D Nari Wired (razernari_driver.h:12-15) |
| **GIST** | pieromarini gist `4ec31252b4de76f2181a0467eccfa513` — Nari RGB control via PyUSB (independently confirms report ID/wValue/wIndex and the LED frame header) |
| **ISSUE974** | OpenRazer issue #974 (Nari support thread) — interface enumeration, EP layout, protocol-shape observations |
| **NARI-FELIX** | github.com/felixZmn/razer-nari-driver — prototype Nari mic mute/volume driver (lookup-table loudness, interrupt-EP events) |
| **ORGB** | OpenRGB master `Controllers/RazerController/RazerController.cpp` + `RazerDevices.cpp` — independent implementation; CRC identical, transaction-ID divergence noted |
| **REA** | `docs/SYNAPSE_REA_FINDINGS.md` (doc v1.0) — static analysis of original Synapse 4 (RazerAppEngine 4.0.896, Trinity product module + VM logs + driver packages): Synapse-canonical command tables for on-device remap (class 0x02), profiles (0x05), macros (0x06), region lighting (0x0F), transaction-ID counter model, Trinity MI_00 access evidence |
| **PROBE** | Local live probe: `docs/HID_PROBE_RESULTS.md` (tools/hid_probe v0.2.1, Windows 11, 2026-11-22) — per-interface access map for our 3 physical devices. NOTE: its QUERY_ONLY verdict for Trinity MI_00 was a probe artifact (the open ladder never tried write-only, §10.2) |

Line numbers refer to the files as fetched on 2026-11-22; they may drift with upstream commits but function names are stable.

---

## 3. Transport fundamentals

### 3.1 USB HID class requests

All control traffic is HID **class-specific control transfers** to endpoint 0:

- **Write**: `SET_REPORT` — `bmRequestType=0x21`, `bRequest=0x09`, `wValue = 0x03 << 8 | reportID` (0x0300 = feature report, ID 0), `wIndex = <interface number>`, data = the 90-byte frame. [ORCOMMON `razer_send_control_msg`]
- **Read**: `GET_REPORT` — `bmRequestType=0xA1`, `bRequest=0x01`, same `wValue=0x0300`, `wIndex = <interface number>`, expected length = 90 bytes; the device returns the **response to the most recent SET_REPORT** on that interface. [ORCOMMON `razer_get_usb_response`]

The driver always sends the SET, then immediately issues the GET — a *transaction pair*. `razer_send_control_msg` sleeps `wait` microseconds (600 µs for both our keyboard and mouse) between the two. [ORK razerkbd_driver.h:169, ORM razermouse_driver.h:138]

On Windows (user mode) the same pair is `HidD_SetFeature()` + `HidD_GetFeature()` on the file handle of the specific interface — Windows derives `wValue`'s report ID from buffer byte 0 and `wIndex` from the handle's interface. Via **hidapi**: `hid_send_feature_report()` / `hid_get_feature_report()` — buffer byte 0 = report ID (`0x00` for the 90-byte family, `0xFF` for Nari), so buffers are 91 / 65 bytes total. [ORGB — uses exactly this approach with a 91-byte struct including a report_id field]

### 3.2 Frame families (heads-up)

| Family | Devices | Report size | Report ID | CRC | Where |
|---|---|---|---|---|---|
| **Chroma frame** | most keyboards & mice incl. Huntsman V2, Naga Trinity | 90 B | none (`0x00`) | XOR bytes 2..87 | §4-§7 |
| **Nari frame** | Nari/Nari Ultimate family | 64 B | `0xFF` | **none** | §8 |
| Kraken memory-write | Kraken analog headsets | 16-ish B, `wValue=0x0204`, report ID 0x04, addr/len/args | 0x04 | none | out of scope (see KRKN) — shown only to prove headsets are not one uniform protocol |

### 3.3 Response semantics [ORCOMMON + ORK `razer_send_payload`]

- Response `status` byte codes (razercommon.h:78-83): `0x01` busy, `0x02` successful, `0x03` failure, `0x04` timeout/no-response, `0x05` not supported. Requests carry `status=0x00`.
- A response is valid when it **echoes `remaining_packets`, `command_class`, `command_id`** of the request and status is `0x02` (or `0x01` busy, which openrazer also treats as success because "some commands respond with 'busy' but succeed"). [ORK:466-479]
- Retry policy in openrazer: up to **5 attempts**, 10 ms sleep between attempts. [ORK:458-488]
- `transaction_id == 0x00` is invalid; the kernel replaces it with `0xFF` (WARN) [ORCOMMON:68-70] — **OpenRazer kernel-driver behavior only**. Synapse's own user-mode path free-runs a 5-bit counter starting at 0 and the devices accept tx=0 (§4.3, REA Q4); the Windows `HidD_*` path never rewrites the byte. Every real command sets an explicit transaction ID (§6).

---

## 4. The 90-byte Chroma frame

### 4.1 Layout [ORCOMMON razercommon.h:124-136]

```c
struct razer_report {
    u8 status;                                /* offset 0x00 */
    union transaction_id_union transaction_id;/* offset 0x01 */
    __be16 remaining_packets;                 /* offset 0x02 — BIG ENDIAN */
    u8 protocol_type;                         /* offset 0x04 — always 0x00 */
    u8 data_size;                             /* offset 0x05 */
    u8 command_class;                         /* offset 0x06 */
    union command_id_union command_id;        /* offset 0x07 */
    u8 arguments[80];                         /* offsets 0x08-0x57 */
    u8 crc;                                   /* offset 0x58 (88) */
    u8 reserved;                              /* offset 0x59 (89) — 0x00 */
};                                            /* static_assert(sizeof == 90) */
```

Field semantics (header comment block razercommon.h:107-122 + builders):

| Off | Field | Meaning |
|---|---|---|
| 0x00 | status | Request: `0x00` (new command). Response: §3.3 codes. |
| 0x01 | transaction_id | Bitfield: bits 0-2 = `device`, bits 3-7 = `id` (razercommon.h:91-97). Groups a request/response pair. OpenRazer commands use `id=0b11111 (31)` — hence the familiar values `0x1F`, `0x3F`, `0x9F`, `0xFF` (§4.2). **Synapse's own app instead free-runs a 5-bit counter 0-31, tx=0 included** (§4.3, REA Q4) — devices accept both and echo whatever they receive. |
| 0x02-0x03 | remaining_packets | **Big-endian** u16, "number of remaining packets in the sequence" (multi-packet transfers). Single-frame requests/responses use `0x0000`; responses echo the request value (validated). |
| 0x04 | protocol_type | Always `0x00`. |
| 0x05 | data_size | Number of meaningful bytes in `arguments` ("cannot be greater than 80"). Get-commands usually declare the *expected response* size; set-commands the parameter size. Some builders declare a fixed max (custom frame row = `0x47`). |
| 0x06 | command_class | Command family (0x00 device info, 0x03 LED/matrix, 0x0F extended matrix, 0x04 DPI, 0x07 power/battery, 0x02 misc, 0x0E Blade-only…). |
| 0x07 | command_id | Bitfield: bit 7 = direction (0 = host→device "set", 1 = device→host "get") + 7-bit id (razercommon.h:99-105). E.g. firmware = set `0x01` / get `0x81`. |
| 0x08.. | arguments | Command parameters / response payload. Unused bytes must be zero-filled. |
| 0x58 | crc | XOR checksum, §5. |
| 0x59 | reserved | `0x00`. |

> **Trap for older write-ups:** several third-party documents describe the frame as `status, transaction, data_size, class, id` in the first 5 bytes. That layout does **not** match the OpenRazer struct (nor observed device traffic): `remaining_packets` is a 2-byte BE field at offset 2 and `protocol_type` sits at offset 4, pushing `data_size`/`class`/`id` to 5/6/7. All OpenRazer/OpenRGB builders and the worked examples below follow the 8-byte-header layout.

### 4.2 Transaction-ID values seen in OpenRazer

| Value | Used for | Example |
|---|---|---|
| `0x1F` | Huntsman V2: all extended-matrix lighting, brightness, poll rate, game mode, keyswitch optimization [ORK]; Trinity: lighting + mode-switcher [ORM]; many wireless mice battery/idle | ORK:2373, ORK:4874 |
| `0x3F` | Trinity: matrix brightness get/set [ORM:2411-2424]; Ornata/Cynosa/BlackWidow-Lite device mode; ORGB uses 0x3F for *everything* on Huntsman V2 + Trinity [ORGB RazerDevices.cpp:3109, 7326] | |
| `0x9F` | wireless variants of keyboards (custom frame, device mode) | ORK:587 |
| `0xFF` | Huntsman V2: firmware, serial, device mode [ORK:2299-2307, 653]; Trinity: firmware, serial, device mode, DPI, poll rate [ORM:935, 1500, 4035-4166, 4874] | |

Since the low 5 bits of all these are the same (`id=31`), devices in practice accept multiple device-nibble variants — which is why OpenRGB's `0x3F` and OpenRazer's `0x1F`/`0xFF` both work for the same devices. (Formal device-side behaviour is **UNCERTAIN**; both implementations are battle-tested.)

### 4.3 Transaction-ID model (corrected — Synapse-canonical) [REA §5/Q4]

The fixed-value table in §4.2 is OpenRazer's convention, **not** a device requirement. The original Synapse 4 device library uses a free-running 5-bit counter (verbatim `_getTransactionId`):

```js
_getTransactionId(){ return 31===this.transactionId && (this.transactionId=0), this.transactionId++ }
```

- The counter starts at 0 and wraps 31 → 0 — **tx=0 is used** (OpenRazer's "0 is invalid, replace with 0xFF" driver warning does not match Razer's own app; §3.3 note).
- Devices echo whatever they receive: a response is valid when it echoes **tx + `command_class` + `command_id`** (§3.3's remaining/class/id echo *plus* tx). Live Trinity startup frames used tx 0x04/0x05, a later reconnect 13/14 — values are arbitrary per session.
- Response handling in Synapse's validator: status `0x00` = busy-resend, `0x01` = busy, `0x02` = success, `0x03` = fail, `0x04` = timeout, `0x05` = not supported (same codes as §3.3). Mismatched tx/class/id → resend the GET (up to `maxRetryIn`); **status fail without a resend flag → abort** (do not burn the retry budget on a refused command).
- Two wireless-pairing commands force tx variants (`Device Scan` → tx &= 0x1F, `Set Device Pairing Mode` → tx |= 0x80) — the only non-counter values in the whole library.

**Live verification (2026-11-22, Trinity MI_00 + Huntsman MI_03, rsyn-core `live_trinity_tx_diagnostic` / `live_huntsman_gets`):** firmware/serial/DPI/poll/brightness reads answered status=02 with tx ∈ {0x00, 0x04, 0x1F, 0x3F, 0xFF} all echoed — the counter model holds on both devices. rsyn-core implements exactly this: a per-channel `TxCounter` (0→31 wrap) + tx/class/id echo validation with the §3.3 retry policy; the §4.2 fixed values remain valid aliases (OpenRazer's special case of the counter).

---

## 5. CRC algorithm

### 5.1 C source (verbatim) [ORCOMMON razercommon.c:104-124]

```c
/**
 * Calculate the checksum for the usb message
 *
 * Checksum byte is stored in the 2nd last byte in the messages payload.
 * The checksum is generated by XORing all the bytes in the report starting
 * at byte number 2 (0 based) and ending at byte 88.
 */
unsigned char razer_calculate_crc(struct razer_report *report)
{
    /*second to last byte of report is a simple checksum*/
    /*just xor all bytes up with overflow and you are done*/
    unsigned char crc = 0;
    unsigned char *_report = (unsigned char*)report;

    unsigned int i;
    for(i = 2; i < 88; i++) {
        crc ^= _report[i];
    }

    return crc;
}
```

**Exactly**: XOR of bytes at offsets **2..87 inclusive** (i.e. from `remaining_packets` through the last `arguments` byte). The `status`, `transaction_id`, `crc` and `reserved` bytes are excluded. (The doc comment says "ending at byte 88" but the loop bound `i < 88` ends at 87 — the loop is authoritative.)

OpenRGB's variant [ORGB RazerController.cpp:602-618] XORs bytes 3..88 of a 91-byte struct that has a report-ID byte inserted at offset 0 — the identical byte range after the shift, confirming the algorithm.

### 5.2 Rust port

```rust
/// XOR checksum over bytes 2..=87 of the 90-byte frame (see §5.1).
pub fn crc(frame: &[u8; 90]) -> u8 {
    frame[2..88].iter().fold(0u8, |acc, &b| acc ^ b)
}
```

### 5.3 Worked example 1 — GET_FIRMWARE_VERSION (Huntsman V2, tx 0xFF)

Request built by `get_razer_report(0x00, 0x81, 0x02)` + `transaction_id = 0xFF` [ORK:2299-2307, ORCHROMA:67-70]:

```
offset: 00 01 02 03 04 05 06 07 08 ... 57 58 59
bytes:  00 FF 00 00 00 02 00 81 00 00 ... 00 83 00
        │  │  │──────┘ │  │  │  │  └─ args all zero (data_size says 2, gets ignored)
        │  │  │ ││││ │  │  └─ command_class 0x00 (device info)
        │  │  │ ││││ └─ command_id 0x81 (get, id 1 = firmware)
        │  │  │ │││└─ data_size 0x02
        │  │  │ ││└─ protocol_type 0x00
        │  │  │ └┴┴─ remaining_packets 0x0000 (BE)
        │  │  └─ transaction_id 0xFF
        └─ status 0x00 (request)
```

CRC = XOR of bytes 2..87 = `00 ^ 00 ^ 00 ^ 02 ^ 00 ^ 81 ^ (0x00 × 80)` = **0x83**.

Full 90-byte frame hex (first 16 bytes, rest zeros, CRC at the end):

```
00 FF 00 00 00 02 00 81 00 00 00 00 00 00 00 00 ... 00 83 00
```

Expected response frame (device): `status=0x02`, transaction echoed `FF`, remaining `00 00`, proto `00`, data_size `02`, class `00`, id `81`, `args[0]=<FW major>`, `args[1]=<FW minor>` — openrazer prints `"v%d.%d"` from those two bytes [ORK:2309].

### 5.4 Worked example 2 — SET_DPI (Naga Trinity, 800/800, tx 0xFF)

`razer_chroma_misc_set_dpi_xy(1, 800, 800)` [ORCHROMA:1211-1229] + tx 0xFF [ORM:2721-2723]:

```
00 FF 00 00 00 07 04 05 | 01 03 20 03 20 00 00 | 00 ... (75 zero bytes) | 07 00
                         │  │───┘│───┘ │─┘└─ args[5..6] reserved 0
                         │  │ │  │ │  └─ args[4] = 800 & 0xFF (0x20)
                         │  │ │  │ └─ args[3] = 800 >> 8 (0x03)
                         │  │ │  └─ args[2] = dpi_y low (0x20)
                         │  │ └─ args[1] = dpi_x high (0x03)
                         │  └─ args[0] = VARSTORE (0x01)
                         └─ class 0x04, id 0x05 (set DPI), data_size 0x07
```

CRC = `00^00^00^07^04^05^01^03^20^03^20^00^00` = **0x07** → frame ends `... 07 00`.

### 5.5 Worked example 3 — Nari battery query (no CRC, 64 bytes)

`get_nari_base_report(0xFD, 0x12)` + `[7]=02 [8]=05` [NARI-PR razernari_driver.c:618-626]:

```
FF 0A 00 FD 04 12 F1 02 05 00 00 ... 00        (64 bytes total)
│  │  │  │  │  │  │  └──┴── params
│  │  │  │  │  │  └─ param[0] = 0x02 ("get battery")
│  │  │  │  │  └─ constant 0xF1 (protocol marker)
│  │  │  │  └─ command_class 0x12
│  │  │  └─ dir flag: 0xFD = get / 0xFF = set
│  │  └─ always 0x00
│  └─ 0x0A on requests; on responses = payload length indicator
└─ HID report ID 0xFF (wValue 0x03FF, interface 5)
```

Valid response must satisfy `data[1]==0x0F && data[4]==0x12 && data[8]==0x05`; battery % = `data[14]` (0-100), charging = `data[11]==1 || data[9]==1` [NARI-PR razernari_driver.c:627-636].

---

## 6. Per-device control channel + transaction IDs

### 6.1 How OpenRazer picks the interface

- Keyboard/mouse drivers bind to the interface whose `bInterfaceProtocol == USB_INTERFACE_PROTOCOL_MOUSE` ("control (mouse) interface") for sysfs attributes [ORK:5560-5562, ORM:6651], but the **wIndex used for SET/GET_REPORT is a per-PID table** `razer_get_report_params()` [ORK:334-415] / `razer_get_report()` [ORM:25-125].
- Huntsman V2 (0x026C): `report_index = response_index = 0x03`, wait 600 µs [ORK:349-360, 372].
- Naga Trinity (0x0067): default arm → `index = 0`, wait 600 µs [ORM:119-124 (default arm), 138].
- Nari Ultimate (0x051A): hard-coded `RAZER_NARI_INTERFACE_INDEX = 5`, report ID `0xFF`, `wValue 0x03FF`, 64 bytes, no CRC; the driver binds the interface with `bInterfaceProtocol == 0` [NARI-PR razernari_driver.h:19-22, razernari_driver.c:1222].
- Kraken headsets use interface 3 with `wValue=0x0204` and a report-ID-0x04 memory-write protocol [KRKN:53-58] — evidence that "Razer headset control" is not one protocol.

### 6.2 Our three devices — control channel summary

| Device | PID | Interface (Linux wIndex) | Live Windows evidence [PROBE] | Verdict |
|---|---|---|---|---|
| Huntsman V2 | 0x026C | **3** [ORK] | MI_03 (Consumer TLC) FULL_RW, 91-byte feature report | User-mode protocol: **works** |
| Naga Trinity | 0x0067 | **0** (mouse interface) [ORM] | MI_00 91-byte feature — **W-only open granted** (read-write denied; write-only works, REA Q2 + §10.2); MI_01 col02-05 FULL_RW but 0-byte feature | User-mode protocol: **works (write-only MI_00)** |
| Nari Ultimate | 0x051A | **5** [NARI-PR][GIST][ISSUE974] | MI_05 col03 (usage page 0xFF00) FULL_RW, 64-byte in/out/feature; GET report 0xFF returned `FF 01 00…` | User-mode protocol: **works** |

Daemon event-file regex hints (input interfaces, *not* control): Huntsman V2 `-if01` [ORKBD-PY:568], Trinity `-if01|-if02` [ORMOUSE-PY:504], Nari Ultimate `-if05` [ISSUE974].

---

## 7. Command reference (90-byte family)

Conventions: `set` = command_id without 0x80 bit, `get` = command_id | 0x80. `VARSTORE=0x01`, `NOSTORE=0x00` [ORCOMMON razercommon.h:32-34]. All arguments beyond the ones listed are zero. LED IDs [ORCOMMON razercommon.h:36-57]: `0x00` zero/backlight-proxy, `0x01` scroll wheel, `0x03` battery, `0x04` logo, `0x05` backlight, `0x07` macro, `0x08` game, `0x0C/0D/0E` profile R/G/B, `0x10/0x11` right/left side, `0x1A-0x1F` ARGB ch1-6, `0x20/0x21/0x22` charging/fast-charging/full LEDs.

### 7.1 Device info (class 0x00)

| Command | Class/ID | Size | Args | Transaction | Devices | Response |
|---|---|---|---|---|---|---|
| GET_FIRMWARE_VERSION | 0x00/0x81 | 0x02 | — | 0xFF (HV2 [ORK:2299], Trinity [ORM:935]) | both | `args[0]`=major, `args[1]`=minor → "v1.6" style [ORK:2310, ORM:962] |
| GET_SERIAL | 0x00/0x82 | 0x16 (22) | — | 0xFF (HV2 [ORK:2269], Trinity [ORM:1585]) | both | 22 ASCII chars in `args[0..21]` [ORK:2280-2282, ORM:1612-1614] |
| SET_DEVICE_MODE | 0x00/0x04 | 0x02 | `[mode, 0x00]`; mode: 0x00 normal, 0x03 driver (0x02 = factory test, blocked by driver) | 0xFF (HV2 [ORK:653], Trinity [ORM:4166]) | both | echo; read mode back with 0x00/0x84 [ORCHROMA:25-54] |
| GET_DEVICE_MODE | 0x00/0x84 | 0x02 | — | 0xFF (HV2 [ORK:4562-4587], Trinity [ORM:4325]) | both | `args[0]`=mode, `args[1]`=param |
| GET_KBD_LAYOUT | 0x00/0x86 | 0x02 | — | 0xFF [ORK:516-531] | HV2 (attr exists for all kbd) | `args[0]` = layout id (printed hex) |

### 7.2 Classic LED commands (class 0x03, per-LED) [ORCHROMA:76-202]

Used on older devices and for the game/macro/profile LEDs on the Huntsman V2. Trinity does not use them.

| Command | Class/ID | Size | Args |
|---|---|---|---|
| SET_LED_STATE | 0x03/0x00 | 0x03 | `[varstore, led_id, state 0/1]` |
| GET_LED_STATE | 0x03/0x80 | 0x03 | `[varstore, led_id]` |
| SET_LED_RGB | 0x03/0x01 | 0x05 | `[varstore, led_id, r, g, b]` |
| GET_LED_RGB | 0x03/0x81 | 0x05 | `[varstore, led_id]` |
| SET_LED_EFFECT | 0x03/0x02 | 0x03 | `[varstore, led_id, effect 0x00-0x05]` (0 static, 1 blinking, 2 breathing, 4 spectrum — razercommon.h:60-65) |
| SET_LED_BLINKING | 0x03/0x04 | 0x04 | `[varstore, led_id, 0x05, 0x05]` |
| SET_LED_BRIGHTNESS | 0x03/0x03 | 0x03 | `[varstore, led_id, brightness]` |
| GET_LED_BRIGHTNESS | 0x03/0x83 | 0x03 | `[varstore, led_id]` → brightness at `args[2]` |

Huntsman V2 usage: game mode LED (GAME_LED 0x08, NOSTORE) set/get `0x03/0x00|0x80` tx 0x1F [ORK:963-970, 1066-1073]; macro LED (MACRO_LED 0x07, VARSTORE) set state `0x03/0x00` tx **0xFF** [ORK:1249-1251], blink effect `0x03/0x02` tx 0xFF [ORK:1887-1890].

### 7.3 Standard matrix effects (class 0x03, id 0x0A — BlackWidow Chroma generation)

Included for completeness; **Huntsman V2 does not use these** (it uses §7.4). [ORCHROMA:204-472]

| Effect | Args |
|---|---|
| none | sz 0x01 `[0x00]` |
| wave | sz 0x02 `[0x01, dir 1-2]` |
| spectrum | sz 0x01 `[0x04]` |
| reactive | sz 0x05 `[0x02, speed 1-4, r, g, b]` |
| breathing | sz 0x08 `[0x03, type 1/2/3, rgb…]` |
| static | sz 0x04 `[0x06, r, g, b]` |
| starlight | sz 0x01 `[0x19]` + args `[type 1/2/3, speed, rgb…]` |
| custom frame mode | sz 0x02 `[0x05, varstore/frame-id]` |
| **custom frame row** | class 0x03 / **id 0x0B**, data_size 0x46, args `[0xFF frame, row, start_col, stop_col, rgb…]` (start/stop inclusive) |
| one-row custom frame (mousemats) | class 0x03 / id 0x0C, size 0x32, `[start, stop, rgb…]` |

### 7.4 Extended matrix effects (class 0x0F) — **the Huntsman V2 lighting set** [ORCHROMA:474-776, ORK]

All use `command 0x0F/0x02` ("set matrix effect") with args `[varstore, led_id, effect_id, …]`, `varstore=0x01`, `led_id=0x05 (BACKLIGHT_LED)`, **tx 0x1F** for Huntsman V2 [ORK:2372-2373, 2556-2557, 2738-2739, 2919-2920, 3195-3196, 3360, 3684, 3996-3997, 4225-4226, 4672-4673].

| Effect (effect_id) | data_size | args (`args[0..]`, full list) |
|---|---|---|
| NONE (0x00) | 0x06 | `01 05 00 00 00 00` |
| STATIC (0x01) | 0x09 | `01 05 01 00 00 01 r g b` |
| BREATHING (0x02) random | 0x06 | `01 05 02 00 00 00` |
| BREATHING (0x02) single | 0x09 | `01 05 02 01 00 01 r g b` |
| BREATHING (0x02) dual | 0x0C | `01 05 02 02 00 02 r1 g1 b1 r2 g2 b2` |
| SPECTRUM (0x03) | 0x06 | `01 05 03 00 00 00` |
| WAVE (0x04) | 0x06 | `01 05 04 dir 28` (dir: 0x01/0x02 on most keyboards per daemon WAVE_DIRS; some devices 0x00/0x01 — builder clamps 0-2; speed constant 0x28, lower = faster) |
| REACTIVE (0x05) | 0x09 | `01 05 05 00 speed 01 r g b` (speed 1-4) |
| STARLIGHT (0x07) random | 0x06 | `01 05 07 00 speed 00` (speed 1-3) |
| STARLIGHT (0x07) single | 0x09 | `01 05 07 00 speed 01 r g b` |
| STARLIGHT (0x07) dual | 0x0C | `01 05 07 00 speed 02 r1 g1 b1 r2 g2 b2` |
| WHEEL (0x0A) | 0x06 | `01 05 0a dir 28` (dir 0x01/0x02) |
| **CUSTOM FRAME mode** (0x08) | 0x0C | `00 00 08 00 00 00 00 00 00 00 00 00` — activates custom-frame mode (note: varstore/led are 0 here, per builder) |

Reference frames from ORCHROMA comments (tx column omitted): static `00 3f 0000 00 09 0f 02 010501000001ff0000` (red static), breathing single `…0f 02 01050201000100ff00`, breathing dual `…0f 02 01050202000200ff00ff0000`, spectrum `…0f 02 010503000000`, wave `…0f 02 010504002800`, reactive `…0f 02 010505000101ffff00`, starlight `…0f 02 010507000301ff0000`, none `…0f 02 010500000000`, custom-frame-mode `…0f 02 000008000000000000000000`.

Reference frames from ORCHROMA comments (tx column omitted): static `00 3f 0000 00 09 0f 02 01 05 01 00 00 01 ff 00 00` … spectrum `…0f 02 010503000000`, wave `…0f 02 010504002800`, reactive `…0f 02 010505000101ffff00`, custom-frame-mode `…0f 02 000008000000000000000000`.

**Custom frame rows** — class 0x0F / id **0x03**, `data_size=0x47`, args `[00 00, row, start_col, stop_col, rgb…]` (row/start/stop at args[2..4], RGB from args[5], start/stop inclusive) [ORCHROMA:746-776]. Huntsman V2: tx 0x1F [ORK:4672-4673]. Send one report per row; for the Huntsman V2 full-size matrix (6 rows × 22 cols [ORKBD-PY:571]) a full row is 22×3=66 RGB bytes + 5 header args = 71 bytes = `0x47`. Row/column map for the BlackWidow Chroma generation (row 0 = ESC..logo, 22 columns) is documented in ORCHROMA:408-449 and applies to 6×22 boards.

**Brightness** — set: 0x0F/0x04 size 0x03 `[varstore, led_id, brightness]`; get: 0x0F/0x84 size 0x03 `[varstore, led_id]`; response brightness at `args[2]` (args[1] on Blade laptops only) [ORCHROMA:709-739, ORK:4516-4524]. Huntsman V2: tx 0x1F [ORK:4225-4226, 4404-4405].

**Polling rate (v2 bitmask)** — set: class 0x00 / id 0x40, size 0x02, `[arg, mask]` with mask `0x01`=8000 Hz, `0x02`=4000, `0x04`=2000, `0x08`=1000, `0x10`=500, `0x20`=250, `0x40`=125; get: 0x00/0xC0 size 0x01 → mask at `args[0]` [ORCHROMA:1126-1186]. Huntsman V2: set uses `arg=0x00`, tx 0x1F [ORK:4874-4875]; get tx 0x1F [ORK:4803-4804]. Supported rates per daemon: 125/250/500/1000/2000/4000/8000 [ORKBD-PY:570].

**Keyswitch optimization** (Huntsman V2 — actuation/typing-vs-gaming profile): two set commands + one get, tx 0x1F [ORK:1172-1185, 1206-1213; ORCHROMA:918-985]:
1. `0x02/0x02` size 0x04 — typing: args `00 14 00 28 00` (note: 5 bytes written although size says 4 — quirk), gaming: no args.
2. `0x02/0x15` size 0x05 — typing: args `01 00 14 00 28 00` (6 bytes written — quirk), gaming: args `01`.
3. get `0x02/0x82` size 0x04 → identifiers at `args[1]` and `args[3]`.

**Game mode / macro LED / software keys** — see §7.2 for the LED bytes. `key_super`, `key_alt_tab`, `key_alt_f4` are **driver-internal block lists, not USB commands** [ORK:4899-4990]. There are **no** macro-key-engine or key-remap USB commands for this device in OpenRazer master (grep for `macro_add_key|macro_record|key_remap` in razerkbd_driver.c: no matches).

### 7.5 Mouse extended matrix (class 0x03, id 0x0D) [ORCHROMA:778-898]

Used by mice with logo/scroll/side LEDs (DeathAdder Elite generation, Trinity *not* included — Trinity has its own builders, §7.6):

| Effect | data_size | args `[varstore, led_id, …]` |
|---|---|---|
| none (0x00) | 0x03 | `00` |
| static (0x06) | 0x06 | `06 r g b` |
| spectrum (0x04) | 0x03 | `04` |
| reactive (0x02) | 0x07 | `02 speed r g b` (speed 1-4) |
| breathing (0x03) | 0x0A | `03 type rgb…` (type 1 single / 2 dual / 3 random) |

### 7.6 Naga Trinity lighting [ORCHROMA:1419-1549, ORM:1145-1185, ORGB RazerDevices.cpp:7323-7326]

Trinity has **three lighting zones** (scroll wheel, logo, side panel — OpenRGB models them as a 1×3 matrix [ORGB]; openrazer daemon has `HAS_MATRIX = False` with a commented-out `MATRIX_DIMS = [1, 3]` [ORMOUSE-PY:505-506]). Lighting commands use **tx 0x1F**:

1. **Mode switcher (must precede static)**: `0x0F/0x02` size 0x06 args `00 00 08 00 00 00` (same bytes as the extended custom-frame-mode command) [ORM:1167-1175].
2. **Static**: `0x0F/0x03` size 0x0E args `[00 00 00 00 02, r g b, r g b, r g b]` — three RGB triples, one per zone [ORCHROMA:1444-1464, ORM:1177-1179].
3. **Spectrum**: `0x0F/0x02` size 0x06 args `00 00 03` [ORCHROMA:1526-1535]. **Not wired** into the driver/daemon for Trinity (only static is exposed [ORM:7451-7455]); builder exists — likely functional, **UNCERTAIN**.
4. **Breathing** single/dual/random: `0x0F/0x02` size 0x09/0x0C/0x06, args `00 00 02 [type rgb…]` [ORCHROMA:1469-1521]. Same "not wired" status, **UNCERTAIN**.
5. **None**: `0x0F/0x02` size 0x06 args `00 00 00` [ORCHROMA:1540-1549]. Not wired, **UNCERTAIN**.

**Trinity DPI** [ORM:2512-2755, ORCHROMA:1211-1241]:
- set: `0x04/0x05` size 0x07 `[0x01, x_hi, x_lo, y_hi, y_lo, 0, 0]`, **tx 0xFF**; builder clamps 100-50000; Trinity hardware max = 16000 [ORMOUSE-PY:511].
- get: `0x04/0x85` size 0x07 `[0x00 (NOSTORE)]`, tx 0xFF; response: X = `args[1]<<8 | args[2]`, Y = `args[3]<<8 | args[4]` [ORM:2930-2933].

**Trinity poll rate** [ORM:2299-2303, ORCHROMA:1084-1124]: set `0x00/0x05` size 0x01 (`0x01`=1000, `0x02`=500, `0x08`=125 Hz), tx 0xFF; get `0x00/0x85` size 0x01 → `args[0]`, tx 0xFF.

**Trinity brightness** [ORM:2401-2424]: set `0x0F/0x04` size 0x03 `[0x01, 0x00, brightness]`, **tx 0x3F**; get `0x0F/0x84` size 0x03 `[0x01, 0x00]` tx 0x3F → `args[2]`.

**Trinity device mode / fw / serial**: same as §7.1 with tx 0xFF [ORM:935, 1585, 4166, 4325].

**On-device remap / profiles / macros / region lighting (Synapse RE wave — v1.1).** OpenRazer has none of these; the original Synapse writes them into the mouse's on-board memory and the byte tables were extracted from its device library — the authoritative tables live in `docs/SYNAPSE_REA_FINDINGS.md` §2/§6:

- button remap: class **0x02** — Set/Get Single Button Assignment `0x02/0x0C|0x8C` (80-byte args: buttonId, layer 1=Normal/2=Hypershift, fnId, fnData…, thresholds), assignment list `0x02/0x8F`, mapping mode `0x02/0x25|0xA5`, keymap family `0x02/0x33-0x37`;
- device profiles: class **0x05** — id list `0x05/0x81`, create `0x02`, delete `0x03`, active `0x04|0x84`, name `0x08|0x88` (chunked), reset `0x0B`, color `0x0C|0x8C`;
- device macros: class **0x06** — storage info `0x8E` (maxId BE16 + three BE32-as-two-BE16-halves counters), create `0x02`, delete `0x03`, **data read `0x04` (plain id — the bit-7 GET rule is NOT universal)**, allocate `0x07`, memory write `0x09` (72-byte chunks), mgmt `0x0A|0x8A`;
- per-profile/region lighting: class **0x0F** — Set Chroma Effect `0x0F/0x02` `[profileId, regionId, effectId, …]` (Synapse's startup applies `[1, 0, 3]` = spectrum on the Trinity) and Set Chroma Frame `0x0F/0x03` `[profileId, regionId, row, startCol, endCol, rgb…]` — the mode-switcher/3-zone packet above is exactly Chroma Frame with profileId=0/regionId=0; class **0x03** carries the extra effect-parameter commands (pulsating `0x05`, SW param `0x06`, transition `0x07`, RGB max `0x08`, LED id list `0x89`, classic matrix effect `0x0A` padded to 80).

rsyn-core implements all of these in `rsyn_core::commands::{obm, region}` behind additive `DeviceProtocol` methods. **Live state note (2026-11-22):** the class 0x05/0x06/0x0F GETs answer on the Trinity in its power-on state (profile list, active profile, macro storage, region list verified); the class 0x02 GETs answer `FAILURE` (gated — Synapse presumably enables mapping mode / an OBM profile context first) and Get Single Button Assignment `0x02/0x8C` **crashes the firmware** (bus reset, auto-recovers) — do not send it until the gating sequence is captured (§12.11).

### 7.7 Misc / power (class 0x02, 0x07) [ORCHROMA:900-1379]

| Command | Class/ID | Size | Args / response | Applies to |
|---|---|---|---|---|
| FN-key toggle | 0x02/0x06 | 0x02 | `[0x00, state 0/1]` | keyboards (attr not created for HV2) |
| Battery level get | 0x07/0x80 | 0x02 | → percent at `args[1]` (0-255) | wireless mice/headsets only (tx 0x1F/0x3F/0xFF by device); **not** HV2/Trinity |
| Charging status get | 0x07/0x84 | 0x02 | → 0/1 at `args[1]` | same |
| Idle time set | 0x07/0x03 | 0x02 | `[secs_hi, secs_lo]` BE, clamp 60-900 s | wireless mice |
| Idle time get | 0x07/0x83 | 0x02 | → seconds | wireless mice |
| Low battery threshold | 0x07/0x01 / 0x07/0x81 | 0x01 | `0x0C`=5%, `0x26`=15%, `0x3F`=25% | wireless mice |
| Dock brightness / charge type | 0x07/0x02, 0x07/0x82, 0x03/0x10 | | charging-pads/docks | not our devices |
| Scroll mode/accel/smart-reel | 0x02/0x14|0x94, 0x16|0x96, 0x17|0x97 | 0x02 | `[varstore, value]` | Basilisk V3 family; not Trinity |
| Polling v1 | 0x00/0x05 + 0x00/0x85 | 0x01 | 0x01=1000, 0x02=500, 0x08=125 | Trinity (§7.6) |
| Polling v2 | 0x00/0x40 + 0x00/0xC0 | 0x02/0x01 | bitmask §7.4 | Huntsman V2 |
| DPI stages | 0x04/0x06 (set, sz 0x26) / 0x04/0x86 (get) | 0x26 | `[varstore, active_stage, count, (stage#, x_hi, x_lo, y_hi, y_lo, 0, 0)×n]` | wireless/newer mice; **not** Trinity/HV2 |
| HyperPolling dongle pairing/LED | 0x00/0x46, 0x00/0x41, 0x00/0x42, 0x07/0x90, 0x07/0x10, 0x07/0x95, 0x07/0x15 | | dongle-only | not our devices |

---

## 8. The Nari 64-byte protocol (Nari Ultimate 0x051A)

> Source: **NARI-PR** (open, unmerged PR — treat as high-quality RE, cross-confirmed by GIST and ISSUE974), plus PROBE for the Windows-side access. No CRC anywhere in this family.

### 8.1 Transport

- **Interface 5** (`RAZER_NARI_INTERFACE_INDEX`), HID feature reports, **report ID 0xFF** → `wValue=0x03FF`, 64-byte payloads [NARI-PR razernari_driver.h:19-22; GIST uses `ctrl_transfer(0x21, 9, 0x03ff, 5, …)`; ISSUE974 confirms if05 + EP 0x83 IN, report descriptor 426 bytes].
- SET = `bmRequestType 0x21, bRequest 0x09, wValue 0x03FF, wIndex 5`; GET = `0xA1/0x01/0x03FF/5`, 64 bytes [NARI-PR razernari_driver.c:49-109].
- Query pattern: send SET, then poll GET up to **6 × 20 ms**; a response is "ready" when `data[1] > 0x01` [NARI-PR razernari_driver.c:115-137]. A bare GET (no pending command) returns `FF 01 00 00 …` — exactly what the local probe captured [PROBE].

### 8.2 Frame layout

```
byte 0      = 0xFF  (HID report ID)
byte 1      = 0x0A on requests; on responses = payload-length indicator (0x0F battery, 0x1B fw/serial, 0x0C idle)
byte 2      = 0x00
byte 3      = direction: 0xFF = set / 0xFD = get
byte 4      = 0x04
byte 5      = command class (0x00 serial, 0x02 haptics, 0x07 firmware, 0x12 LED/battery/idle)
byte 6      = 0xF1 constant
bytes 7..   = parameters
```

### 8.3 Command table [NARI-PR razernari_driver.c:139-199, 618-868]

| Command | dir | class | params (from byte 7) | Response (from byte 7 unless noted) |
|---|---|---|---|---|
| LED init (must precede brightness/RGB) | FF | 0x12 | `06 70 08` | — |
| LED brightness (0-255) | FF | 0x12 | `03 71 <brightness>` | — |
| LED RGB (static colour) | FF | 0x12 | `05 72 <r> <g> <b>` | — |
| Haptics (Ultimate only) | FF | 0x02 | `06 20 <enable 0/1> <intensity 0-100>` | — |
| Battery query | FD | 0x12 | `02 05` | resp: `data[1]=0x0F, data[4]=0x12, data[8]=05`; `data[14]` = percent 0-100; charging = `data[11]==1 \|\| data[9]==1` |
| Idle time get | FD | 0x12 | `02 41` | resp `data[1]=0x0C, data[8]=41`; seconds = `data[10] | data[11]<<8` (LE), valid 1-3600 |
| Idle time set | FF | 0x12 | `05 41 <en 0/1> <secs_lo> <secs_hi>` (≤3600) | — |
| Firmware version get | FD | 0x07 | `05 02 05` | resp `data[1]=0x1B, data[4]=07, data[8]=02`; `data[9..12]` = 4 ASCII digits "VVMM" → `v<NN>.<MM>` |
| Serial get | FD | 0x00 | `05 81 60 C0 10` | resp `data[1]=0x1B, data[8]=81, data[9]=0x60, data[10]=0xC0`; serial = 15 chars at `data[11..25]` |

Serial requires a **setup preamble** (two SETs, 15 ms apart) before the query [NARI-PR razernari_driver.c:694-733]:

```
setup1: FF 0A 00 FF 04 00 00 0C 00 2E C4 00 7F 00 00 60 C0 10
setup2: FF 0A 00 FF 04 00 00 02 84
query : FF 0A 00 FD 04 00 00 05 81 60 C0 10
```

### 8.4 Effects are host-side animations

The device has **no effect engine** — "there are no more 'modes'; the device just receives a stream of packets indicating the color" [ISSUE974, pieromarini]. The PR driver renders spectrum (24 s cycle, violet→red→yellow→green→cyan→blue), wave (3.8 s), breathing (7 s envelope: 31% fade-in, 6% hold, 31% fade-out, dark), reactive, starlight in the kernel by streaming RGB packets every **40 ms**; static color = one RGB packet, persists until power-off; "none" = brightness 0 [NARI-PR razernari_driver.c:27-46, 199-464; razernari_driver.h:27-41]. Brightness/init must be re-sent before streaming (`nari_ensure_led_enabled_locked`) [NARI-PR:466-477].

Daemon capability class (PR): `RazerNariUltimate` — battery/charging/idle/logo brightness+static/spectrum/wave/reactive/breath/custom, `MATRIX_DIMS=[1,2]` [NARI-PR headsets.py:241-266; fake cfg `razernariultimatewireless.cfg`].

### 8.5 Input reports / events

- Interface 5 has an interrupt IN endpoint (EP 0x83, 32-byte max packet per ISSUE974's lsusb; PROBE reports 64-byte input caps). felixZmn observed 4-byte little-endian event words: mic enabled `0x065`, mic disabled `0x465`, wireless connected `0x164`, disconnected `0x364` [NARI-FELIX driver.c:17-20, 91-116 — enums read as `int*`]. Byte-level layout of the full 32/64-byte input report is **UNCERTAIN**.
- Mic mute set: 1 byte `{0=muted? 1=unmuted?}` via an odd control transfer `bRequest=1, bmRequestType=0x21, wValue=0x0100, wIndex=0x0300` [NARI-FELIX nari.c:25-33]. The parameter order looks wrong against the HID spec (bRequest 1 = GET_REPORT, DIR_OUT) yet the author reports it works; the wIndex byte order (0x0300 vs 0x0003) is inconsistent with Kraken's usage. **UNCERTAIN** — re-verify on hardware before relying on it.
- Mic volume: 2-byte value from a 101-entry lookup table (`0xC9A0`…`0x0600`) via `wValue=0x0200, wIndex=0x0300` [NARI-FELIX nari.c:9-18, 35-45]. **UNCERTAIN**.

### 8.6 Nari family PID map [NARI-PR razernari_driver.h:12-15]

`0x051A` Nari Ultimate Wireless (haptics), `0x051B` Nari Ultimate Wired (haptics), `0x051C` Nari Wireless (no haptics; matrix effects incl. starlight), `0x051D` Nari Wired. Same 64-byte protocol for all four; haptics + logo effect set differ by PID [NARI-PR:640-644, 1235-1259].

---

## 9. Capability matrix

Legend: YES/NO = implemented against the device by OpenRazer sources (with citation); HOST = effect rendered host-side streaming static/RGB packets; **UNCERTAIN** = bytes known but unverified for this device.

| Feature | Huntsman V2 (0x026C) | Naga Trinity (0x0067) | Nari Ultimate (0x051A) |
|---|---|---|---|
| Firmware query | YES — 0x00/0x81 tx FF [ORK:2299] | YES — 0x00/0x81 tx FF [ORM:935] | YES — 0xFD/0x07 (4 ASCII digits) [NARI-PR:742-774] |
| Serial query | YES — 0x00/0x82 tx FF [ORK:2269] | YES — 0x00/0x82 tx FF [ORM:1585] | YES — preamble + 0xFD/0x00, 15 chars [NARI-PR:690-737] |
| DPI get/set | NO (keyboard) | YES — 0x04/0x05 + 0x04/0x85 tx FF [ORM:2721, 2922-2933] | NO |
| DPI stages | NO | NO (attr not created) [ORM:7451-7455] | NO |
| Polling rate get/set | YES — 0x00/0x40 + 0x00/0xC0 bitmask, 125 Hz-8 kHz tx 1F [ORK:4803, 4874; ORKBD-PY:570] | YES — 0x00/0x05 + 0x00/0x85, 125-1000 Hz tx FF [ORM:2299-2303] | NO |
| Static lighting | YES — extended 0x0F/0x02 static tx 1F [ORK:3195] | YES — mode-switcher + 0x0F/0x03 3-zone packet tx 1F [ORM:1167-1179] | YES — single RGB packet 0x12/05/72 [NARI-PR:176-187] |
| Spectrum | YES [ORK:2738] | builders exist, not wired — UNCERTAIN [ORCHROMA:1526] | YES (HOST animation) [NARI-PR:323-327] |
| Breathing | YES single/dual/random [ORK:3674-3684] | builders exist, not wired — UNCERTAIN [ORCHROMA:1469-1521] | YES (HOST, single/dual/triple/random) [NARI-PR:341-382] |
| Reactive | YES [ORK:2919] | NO (no builder for Trinity) | YES (HOST, trigger-based) [NARI-PR:384-405] |
| Wave | YES [ORK:2556] | NO | YES (HOST) [NARI-PR:329-339] |
| Starlight | YES [ORK:3350-3360] | NO | YES (HOST) [NARI-PR:407-448] |
| Custom matrix frame | YES — 0x0F/0x03 rows, matrix 6×22 [ORK:4672; ORKBD-PY:571] | NO in openrazer (`HAS_MATRIX=False`) [ORMOUSE-PY:505]; OpenRGB models 3 zones — UNCERTAIN [ORGB] | NO true matrix (custom = single RGB) [NARI-PR:998-1034] |
| LED brightness | YES — 0x0F/0x04 + 0x0F/0x84 tx 1F [ORK:4225, 4404] | YES — tx 3F [ORM:2401-2424] | YES — 0x12/03/71 [NARI-PR:165-174] |
| Battery / charging | NO (wired) | NO (wired) | YES — 0xFD/0x12/02/05 + charging flag [NARI-PR:618-638] |
| Idle/sleep timeout | NO | NO (wired) | YES — set/get 0x12/05/41 + 02/41 [NARI-PR:817-868] |
| Haptics | NO | NO | YES — 0x02/06/20 enable + intensity 0-100 [NARI-PR:189-199] |
| On-device key/button remap | NO (only software key-blocking attrs) [ORK:4899-4990] | **YES** — class 0x02, Synapse-verified bytes [REA §2.1]; reads gated in power-on state, GET 0x8C crashes fw (§7.6 note) | NO |
| Macro engine | NO (M-key LED only: 0x03/0x00 + 0x03/0x02 on MACRO_LED) [ORK:1249, 1887] | **YES** — class 0x06 storage/alloc/72-B writes, Synapse-verified bytes [REA §2.3]; storage info verified live | NO |
| Game-mode LED | YES — 0x03/0x00|0x80 GAME_LED tx 1F [ORK:963, 1066] | NO | NO |
| Keyswitch optimization | YES — 0x02/0x02 + 0x02/0x15 + 0x02/0x82 tx 1F [ORK:1172-1213] | NO | NO |
| Device mode (driver mode) | YES — 0x00/0x04|0x84 tx FF [ORK:653] | YES — tx FF [ORM:4166] | NO |
| Ripple | YES via daemon (host-side custom-frame animation) [ORKBD-PY:578-579] | NO | NO |

---

## 10. Windows access reality

Live data: `docs/HID_PROBE_RESULTS.md` (read-only probe; SET/feature writes were never issued by it). Windows hard-blocks user-mode **read-write** opens of top-level collections whose usage is Keyboard (GD 0x06) or Mouse (GD 0x02) — those show as QUERY_ONLY in the probe [PROBE appendix]. **Correction (v1.1):** the block hits the *read* half — `GENERIC_WRITE` alone is granted on those collections, and a write-only handle supports everything the vendor protocol needs (`HidD_SetFeature`, `HidD_GetFeature`, preparsed-data caps reads; REA Q2). The probe's staged ladder (RW → R → zero-access) never tried write-only, which is how the Trinity MI_00 was mislabeled QUERY_ONLY.

### 10.1 Huntsman V2 (0x026C) — fully controllable from user mode

| Interface | Contents [PROBE] | Access | Role |
|---|---|---|---|
| MI_00, MI_01 col01 | keyboard TLCs | QUERY_ONLY | key input (blocked by Windows) |
| MI_01 col02-05 | consumer/system TLCs, 22-B in, no feature | FULL_RW | media keys; not the vendor channel |
| MI_02 | mouse TLC (9-B in) | QUERY_ONLY | pointer input (blocked) |
| **MI_03** | Consumer page TLC, **feature report 91 bytes** | **FULL_RW** | **the vendor control channel** — matches OpenRazer wIndex=3 |
| MI_04 col01 | **usage page 0x0059 "Lighting And Illumination"**, 64-B feature, report IDs 0x01-0x07 all readable with non-zero state data | FULL_RW | auxiliary lighting/status channel; purpose UNCERTAIN (readable state blocks, e.g. `01 6F 00 B4 E0 06 00 EA 68 02 … FF FF FF 01 29`) |

Verdict per command family: **everything in §4-§7.4 runs from user mode** — open the MI_03 interface path, `HidD_SetFeature(91 B, report ID 0)` then `HidD_GetFeature(91 B)`; validate per §3.3. The probe's GET on MI_03 returning zeros is expected: the device only produces a response after a SET (§3.1). The MI_04 col01 channel (page 0x59) is a separate, writable lighting interface worth exploring separately (**UNCERTAIN** — likely Synapse's per-key/secondary lighting path, not needed for the commands above).

### 10.2 Naga Trinity (0x0067) — control channel reachable from user mode via a GENERIC_WRITE-only open

> **Rewritten in v1.1.** The v1.0 text claimed MI_00 was QUERY_ONLY and the classic protocol "not reachable from user mode". That was a probe artifact. Retest + Synapse RE (see `SYNAPSE_REA_FINDINGS.md` Q2 and `live_trinity_mi00_retest` / `live_trinity_tx_diagnostic` in `crates/rsyn-core/src/razer.rs`) proved the opposite.

| Interface | Contents [PROBE] | Access (corrected) | Role |
|---|---|---|---|
| **MI_00** | mouse TLC, **feature report 91 bytes** | **W-only**: `GENERIC_READ\|GENERIC_WRITE` denied (error 5), **`GENERIC_WRITE` alone granted** (share read+write) | **the control channel per OpenRazer (wIndex=0)** — 91-byte feature SET+GET work through it |
| MI_01 col01 | keyboard TLC | QUERY_ONLY | side-button input |
| MI_01 col02-05 | consumer/system TLCs, 16-B in, **no feature reports** | FULL_RW | media/side inputs; SETs of a 91-byte frame are refused by the HID stack with Win32 error 1 (verified live, historical experiment) |
| MI_02 | keyboard TLC (9-B in, 2-B out) | QUERY_ONLY | hotkey input |

The access rule, verified live on this machine (2026-11-22):

- Windows denies `GENERIC_READ|GENERIC_WRITE` opens on mouse/keyboard top-level collections (the read half is what user mode may not have — input eavesdropping protection). **`GENERIC_WRITE` alone is granted.**
- On a write-only handle: `HidD_SetFeature` works, and so do the read paths we need — `HidD_GetPreparsedData`/`HidP_GetCaps` returned `feature_len=91`, and `HidD_GetFeature` carried the GET_FIRMWARE answer (**"v1.2"**) back through the same handle.
- Synapse itself does exactly this: `hid.openDevice` on `\\?\hid#vid_1532&pid_0067&mi_00#…` from a **non-elevated** process (`launcherHasAdmini: false`), then 91-byte `HidD_SetFeature`/`HidD_GetFeature` buffers with report ID 0 (REA §3 evidence chain; node-rz-hid fork semantics).

Verdict per command family (all §7.6 commands target interface 0 [ORM:119-124]):

- **Firmware/serial/DPI/poll/lighting: reachable from user mode** via the write-only MI_00 open. rsyn-core implements it: `HidChannel::open` falls back RW → W-only on `ERROR_ACCESS_DENIED`, and the enumerator's `write_access` flag means "can SET feature reports" (read-write *or* write-only).
- **On-device remap/profiles/macros** (REA §2 tables, class 0x02/0x05/0x06) run over the same channel. GET-state findings: class 0x05/0x06/0x0F queries answer in the power-on state; class 0x02 queries answer `FAILURE` until the OBM context is set up, and `0x02/0x8C` **bus-resets the mouse** (§7.6 note, §12.11). All SETs stay behind explicit user actions in the UI.
- The old v1.0 fallback options (MI_01 experiments, libusb filter driver, kernel route) are **dropped** — unnecessary.

### 10.3 Nari Ultimate (0x051A) — fully controllable from user mode

| Interface | Contents [PROBE] | Access | Role |
|---|---|---|---|
| MI_00 / MI_03 | chat / game audio (USB audio, not HID) | — | audio |
| MI_05 col01 | consumer TLC | FULL_RW | media buttons |
| MI_05 col02 | vendor page **0xFFC0**, 2-B in | FULL_RW | unknown small channel (**UNCERTAIN**) |
| **MI_05 col03** | vendor page **0xFF00**, **64-B in/out/feature** | **FULL_RW** | **control channel** — GET with report ID 0xFF returned a genuine frame `FF 01 00…` |

Verdict: the entire §8 protocol (LED, brightness, haptics, battery, idle, fw, serial) runs from user mode — `HidD_SetFeature`/`HidD_GetFeature` with 65-byte buffers (`0xFF` report ID) on the MI_05 col03 handle. Note the device *also* accepts 64-byte **output** reports and streams **input** reports on the same interface [PROBE caps] — the mic/hotkey event channel (§8.5) can be read from the same handle.

### 10.4 Cross-device summary

| Command family | Huntsman V2 | Trinity | Nari Ultimate |
|---|---|---|---|
| Firmware/serial/device info | OK (MI_03) | **OK (MI_00, write-only open)** | OK (MI_05 col03) |
| Lighting incl. custom frames | OK (MI_03) | **OK (MI_00)** — region model `0x0F/0x02|0x03` + OpenRazer forms | OK (MI_05 col03) |
| DPI / polling | OK n/a / OK | **OK (MI_00)** | n/a |
| On-device remap / profiles / macros | NO (bytes not captured) | **YES (MI_00)** — reads gated in power-on state (§7.6 note) | n/a |
| Battery / haptics / idle | n/a | n/a | OK |
| Event/input streams | keyboard input via HID (blocked to non-trusted processes) | mouse/side-button input | OK (MI_05 col03 input reports) |

---

## 11. Rust sketches

Compilable-quality building blocks (`no_std`-friendly core, `hidapi`-based transport). Mirrors §4-§8 byte-for-byte.

```rust
//! razer_protocol.rs — 90-byte Chroma frame + Nari 64-byte frame
#![allow(dead_code)]

pub const VID_RAZER: u16 = 0x1532;
pub const PID_HUNTSMAN_V2: u16 = 0x026C;
pub const PID_NAGA_TRINITY: u16 = 0x0067;
pub const PID_NARI_ULTIMATE: u16 = 0x051A;

pub const VARSTORE: u8 = 0x01;
pub const NOSTORE: u8 = 0x00;

pub const LED_SCROLL: u8 = 0x01;
pub const LED_LOGO: u8 = 0x04;
pub const LED_BACKLIGHT: u8 = 0x05;
pub const LED_MACRO: u8 = 0x07;
pub const LED_GAME: u8 = 0x08;

/// Response status codes [razercommon.h:78-83]
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NewCommand = 0x00,
    Busy = 0x01,
    Successful = 0x02,
    Failure = 0x03,
    Timeout = 0x04,
    NotSupported = 0x05,
}

/// Transaction IDs observed in OpenRazer for our devices (§4.2).
#[repr(u8)]
#[derive(Debug, Clone, Copy)]
pub enum TransactionId {
    /// Huntsman V2 lighting/polling/game-mode; Trinity lighting.
    KeyboardMouse = 0x1F,
    /// Trinity brightness; common on 2016-2018 devices.
    Alt = 0x3F,
    /// Wireless keyboard variants (custom frame, device mode).
    Wireless = 0x9F,
    /// Huntsman V2 + Trinity: fw/serial/device-mode/DPI/poll.
    Legacy = 0xFF,
}

/// 90-byte Chroma frame, repr(C) to match razercommon.h:124-136.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct RazerReport {
    pub status: u8,
    pub transaction_id: u8,
    pub remaining_packets_be: [u8; 2], // big endian
    pub protocol_type: u8,             // 0x00
    pub data_size: u8,
    pub command_class: u8,
    pub command_id: u8,                // bit7 = direction (get)
    pub arguments: [u8; 80],
    pub crc: u8,
    pub reserved: u8,                  // 0x00
}
const _: () = assert!(core::mem::size_of::<RazerReport>() == 90);

/// XOR of bytes 2..=87 — exact port of razer_calculate_crc [razercommon.c:111-124].
pub fn razer_crc(frame: &[u8; 90]) -> u8 {
    let mut crc = 0u8;
    for &b in &frame[2..88] {
        crc ^= b;
    }
    crc
}

/// Command surface used by our three devices (§7).
#[derive(Debug, Clone, Copy)]
pub enum Rgb {
    /// (r, g, b)
    Static(u8, u8, u8),
    Spectrum,
    /// dir: 0x00 or 0x01
    Wave(u8),
    /// speed 1..=4, then (r, g, b)
    Reactive(u8, u8, u8, u8),
    /// single/dual/random
    BreathRandom,
    BreathSingle(u8, u8, u8),
    BreathDual(u8, u8, u8, u8, u8, u8),
    /// speed 1..=3 (+ optional colors) — Huntsman V2
    StarlightRandom(u8),
    StarlightSingle(u8, u8, u8, u8),
    /// speed, then two RGB triples
    StarlightDual(u8, u8, u8, u8, u8, u8, u8),
    CustomFrameMode,
}

#[derive(Debug, Clone, Copy)]
pub enum Command {
    GetFirmwareVersion,
    GetSerial,
    SetDeviceMode { mode: u8 }, // 0x00 normal, 0x03 driver
    GetDeviceMode,
    /// Extended matrix effect (Huntsman V2 family, class 0x0F/0x02)
    MatrixEffect(Rgb),
    /// One matrix row: (row, start_col, stop_col, rgb) — class 0x0F/0x03
    MatrixRow { row: u8, start: u8, stop: u8, rgb: [u8; 66] },
    /// class 0x0F/0x04 | 0x0F/0x84
    SetBrightness(u8),
    GetBrightness,
    /// poll rate bitmask (§7.4): 0x01=8k .. 0x40=125
    SetPollRateMask { varstore_arg: u8, mask: u8 },
    GetPollRateMask,
    /// Trinity: class 0x04/0x05, 0x04/0x85
    SetDpi { dpi_x: u16, dpi_y: u16 },
    GetDpi,
    /// Trinity: class 0x00/0x05, 0x00/0x85
    SetPollRateLegacy(u8), // 0x01=1000, 0x02=500, 0x08=125
    GetPollRateLegacy,
    /// Game / macro LED via classic 0x03/0x00
    SetLedState { varstore: u8, led: u8, on: bool },
    /// Trinity 3-zone static: mode-switcher + 0x0F/0x03 packet (§7.6)
    TrinityStatic { scroll: [u8; 3], logo: [u8; 3], side: [u8; 3] },
}

impl Command {
    /// (command_class, command_id, data_size)
    fn header(&self) -> (u8, u8, u8) {
        match *self {
            Command::GetFirmwareVersion => (0x00, 0x81, 0x02),
            Command::GetSerial => (0x00, 0x82, 0x16),
            Command::SetDeviceMode { .. } => (0x00, 0x04, 0x02),
            Command::GetDeviceMode => (0x00, 0x84, 0x02),
            Command::MatrixEffect(effect) => match effect {
                Rgb::Static(..)
                | Rgb::BreathSingle(..)
                | Rgb::Reactive(..)
                | Rgb::StarlightSingle(..) => (0x0F, 0x02, 0x09),
                Rgb::BreathDual(..)
                | Rgb::StarlightDual(..)
                | Rgb::CustomFrameMode => (0x0F, 0x02, 0x0C),
                _ => (0x0F, 0x02, 0x06),
            },
            Command::MatrixRow { .. } => (0x0F, 0x03, 0x47),
            Command::SetBrightness(_) => (0x0F, 0x04, 0x03),
            Command::GetBrightness => (0x0F, 0x84, 0x03),
            Command::SetPollRateMask { .. } => (0x00, 0x40, 0x02),
            Command::GetPollRateMask => (0x00, 0xC0, 0x01),
            Command::SetDpi { .. } => (0x04, 0x05, 0x07),
            Command::GetDpi => (0x04, 0x85, 0x07),
            Command::SetPollRateLegacy(_) => (0x00, 0x05, 0x01),
            Command::GetPollRateLegacy => (0x00, 0x85, 0x01),
            Command::SetLedState { .. } => (0x03, 0x00, 0x03),
            Command::TrinityStatic { .. } => (0x0F, 0x03, 0x0E),
        }
    }

    /// Serialize into a ready-to-send 90-byte frame (CRC included).
    pub fn encode(&self, tx: TransactionId) -> [u8; 90] {
        let mut r = [0u8; 90];
        let (class, id, size) = self.header();
        r[0] = 0x00;                    // status: new command
        r[1] = tx as u8;
        // r[2..4] = remaining_packets 0x0000 (BE), r[4] = protocol 0x00
        r[5] = size;
        r[6] = class;
        r[7] = id;

        let args = &mut r[8..88];
        match *self {
            Command::MatrixEffect(effect) => {
                // args[0]=varstore, args[1]=led, args[2]=effect [ORCHROMA §7.4]
                args[0] = VARSTORE;
                args[1] = LED_BACKLIGHT;
                match effect {
                    Rgb::Static(r, g, b) => {
                        args[2] = 0x01;
                        args[5] = 0x01;
                        args[6..9].copy_from_slice(&[r, g, b]);
                    }
                    Rgb::Spectrum => args[2] = 0x03,
                    Rgb::Wave(dir) => {
                        args[2] = 0x04;
                        args[3] = dir;
                        args[4] = 0x28;
                    }
                    Rgb::Reactive(speed, r, g, b) => {
                        args[2] = 0x05;
                        args[4] = speed;
                        args[5] = 0x01;
                        args[6..9].copy_from_slice(&[r, g, b]);
                    }
                    Rgb::BreathRandom => args[2] = 0x02,
                    Rgb::BreathSingle(r, g, b) => {
                        args[2] = 0x02;
                        args[3] = 0x01;
                        args[5] = 0x01;
                        args[6..9].copy_from_slice(&[r, g, b]);
                    }
                    Rgb::BreathDual(r1, g1, b1, r2, g2, b2) => {
                        args[2] = 0x02;
                        args[3] = 0x02;
                        args[5] = 0x02;
                        args[6..12].copy_from_slice(&[r1, g1, b1, r2, g2, b2]);
                    }
                    Rgb::StarlightRandom(speed) => {
                        args[2] = 0x07;
                        args[4] = speed;
                    }
                    Rgb::StarlightSingle(speed, r, g, b) => {
                        args[2] = 0x07;
                        args[4] = speed;
                        args[5] = 0x01;
                        args[6..9].copy_from_slice(&[r, g, b]);
                    }
                    Rgb::StarlightDual(speed, r1, g1, b1, r2, g2, b2) => {
                        args[2] = 0x07;
                        args[4] = speed;
                        args[5] = 0x02;
                        args[6..12].copy_from_slice(&[r1, g1, b1, r2, g2, b2]);
                    }
                    Rgb::CustomFrameMode => args[2] = 0x08,
                }
            }
            Command::MatrixRow { row, start, stop, rgb } => {
                let len = ((stop - start + 1) as usize) * 3;
                args[2] = row;
                args[3] = start;
                args[4] = stop;
                args[5..5 + len.min(66)].copy_from_slice(&rgb[..len.min(66)]);
            }
            Command::SetBrightness(b) => {
                args[0] = VARSTORE;
                args[1] = LED_BACKLIGHT;
                args[2] = b;
            }
            Command::GetBrightness => {
                args[0] = VARSTORE;
                args[1] = LED_BACKLIGHT;
            }
            Command::SetPollRateMask { varstore_arg, mask } => {
                args[0] = varstore_arg;
                args[1] = mask;
            }
            Command::SetDpi { dpi_x, dpi_y } => {
                args[0] = VARSTORE;
                args[1] = (dpi_x >> 8) as u8;
                args[2] = dpi_x as u8;
                args[3] = (dpi_y >> 8) as u8;
                args[4] = dpi_y as u8;
            }
            Command::GetDpi => args[0] = NOSTORE,
            Command::SetPollRateLegacy(code) => args[0] = code,
            Command::SetLedState { varstore, led, on } => {
                args[0] = varstore;
                args[1] = led;
                args[2] = on as u8;
            }
            Command::TrinityStatic { scroll, logo, side } => {
                args[4] = 0x02;
                args[5..8].copy_from_slice(&scroll);
                args[8..11].copy_from_slice(&logo);
                args[11..14].copy_from_slice(&side);
            }
            Command::SetDeviceMode { mode } => {
                args[0] = mode;
                args[1] = 0x00;
            }
            _ => {}
        }

        let mut frame = r;
        frame[88] = razer_crc(&frame);
        frame
    }
}

/// Transport errors mirroring openrazer's retry-failure modes (§3.3).
#[derive(Debug)]
pub enum ChannelError {
    Io,
    BadResponse,
    NotSupported,
    Timeout,
}

/// Per-device control-channel handle (§6). On Windows each variant maps to the
/// interface path whose MI number equals `interface()` [PROBE].
pub trait ControlChannel {
    fn interface(&self) -> u8;
    /// Frame family: 90-byte (report ID 0x00) or Nari 64-byte (report ID 0xFF).
    fn report_id(&self) -> u8;
    /// SET_REPORT then GET_REPORT with the openrazer wait/retry policy (§3.3).
    fn transaction(&self, request: &[u8]) -> Result<[u8; 90], ChannelError>;
}

pub struct HuntsmanV2;
impl ControlChannel for HuntsmanV2 {
    fn interface(&self) -> u8 { 3 }
    fn report_id(&self) -> u8 { 0x00 }
    fn transaction(&self, _req: &[u8]) -> Result<[u8; 90], ChannelError> {
        // hidapi: open `\\?\hid#vid_1532&pid_026c&mi_03#…`, then
        //   buf[0] = 0x00; buf[1..91] = request;
        //   hid_send_feature_report(dev, buf, 91);
        //   sleep(600 µs);
        //   hid_get_feature_report(dev, buf, 91);
        //   validate: buf[2..4] == req.remaining, buf[6]==class, buf[7]==id,
        //             status 0x02|0x01 (§3.3); retry 5× / 10 ms.
        todo!("impl in transport layer")
    }
}
```

Nari 64-byte frame builder (§8):

```rust
pub const NARI_REPORT_ID: u8 = 0xFF;
pub const NARI_INTERFACE: u8 = 5;

/// 64-byte Nari frame [NARI-PR razernari_driver.h:84-92].
pub struct NariReport(pub [u8; 64]);

#[derive(Debug, Clone, Copy)]
pub enum NariCommand {
    LedInit,
    LedBrightness(u8),
    LedRgb(u8, u8, u8),
    Haptics { enable: bool, intensity: u8 }, // intensity 0..=100
    GetBattery,
    GetIdleTime,
    SetIdleTime { enable: bool, seconds: u16 },
    GetFirmwareVersion,
}

impl NariCommand {
    pub fn encode(&self) -> NariReport {
        let mut d = [0u8; 64];
        d[0] = NARI_REPORT_ID;
        d[1] = 0x0A;
        d[3] = 0xFF; // set
        d[4] = 0x04;
        d[6] = 0xF1;
        match *self {
            NariCommand::LedInit => {
                d[5] = 0x12;
                d[7..10].copy_from_slice(&[0x06, 0x70, 0x08]);
            }
            NariCommand::LedBrightness(b) => {
                d[5] = 0x12;
                d[7..10].copy_from_slice(&[0x03, 0x71, b]);
            }
            NariCommand::LedRgb(r, g, b) => {
                d[5] = 0x12;
                d[7] = 0x05;
                d[8] = 0x72;
                d[9..12].copy_from_slice(&[r, g, b]);
            }
            NariCommand::Haptics { enable, intensity } => {
                d[5] = 0x02;
                d[7] = 0x06;
                d[8] = 0x20;
                d[9] = enable as u8;
                d[10] = intensity.min(100);
            }
            NariCommand::GetBattery => {
                d[3] = 0xFD;
                d[5] = 0x12;
                d[7] = 0x02;
                d[8] = 0x05;
            }
            NariCommand::GetIdleTime => {
                d[3] = 0xFD;
                d[5] = 0x12;
                d[7] = 0x02;
                d[8] = 0x41;
            }
            NariCommand::SetIdleTime { enable, seconds } => {
                let secs = seconds.min(3600);
                d[5] = 0x12;
                d[7] = 0x05;
                d[8] = 0x41;
                d[9] = (secs > 0) as u8;
                d[10] = secs as u8;
                d[11] = (secs >> 8) as u8;
            }
            NariCommand::GetFirmwareVersion => {
                d[3] = 0xFD;
                d[5] = 0x07;
                d[7] = 0x05;
                d[8] = 0x02;
                d[9] = 0x05;
            }
        }
        NariReport(d)
    }
}

/// Battery response parse [NARI-PR razernari_driver.c:627-636].
pub struct NariBattery { pub percent: u8, pub charging: bool }
pub fn parse_nari_battery(d: &[u8; 64]) -> Option<NariBattery> {
    if d[0] == NARI_REPORT_ID && d[1] == 0x0F && d[4] == 0x12 && d[8] == 0x05 {
        let pct = d[14];
        if pct <= 100 {
            return Some(NariBattery {
                percent: pct,
                charging: d[11] == 0x01 || d[9] == 0x01,
            });
        }
    }
    None
}
```

> Note: `Command::encode` intentionally keeps the small inconsistencies of the C builders (e.g. the keyswitch-optimization size quirks from §7.4 are not modeled as commands here since they're Huntsman-only and rarely used; add them verbatim from ORCHROMA:918-985 when needed).

---

## 12. Open questions / UNCERTAIN list

1. **Transaction ID acceptance matrix** — **RESOLVED (v1.1, REA Q4 + live).** Synapse free-runs a 5-bit counter (tx=0 valid, wrap 31→0); devices echo whatever they receive (§4.3). Verified live on Trinity + Huntsman with tx ∈ {00, 04, 1F, 3F, FF}. The §4.2 fixed values are OpenRazer conventions.
2. **Trinity via MI_01 (wIndex=1)** — **MOOT (v1.1).** MI_00 works through the write-only open (§10.2); MI_01 collections have no feature reports and refuse them with Win32 error 1 anyway (verified live).
3. **Trinity spectrum/breath/none** — builders exist [ORCHROMA:1469-1549] but are not wired; behavior unverified. The Synapse region model (`0x0F/0x02` with effect id) is now implemented (`region::chroma_effect`); SETs await UI verification.
4. **Trinity on-device custom frame** — resolved by the RE wave: the 3-zone static packet *is* `0x0F/0x03` with profileId=0/regionId=0 (REA §6.4); generic `region::chroma_frame` implemented.
5. **Huntsman MI_04 col01 (page 0x59)** — writable 64-B feature channel with report IDs 0x01-0x07; purpose unknown (secondary lighting? per-key states?). Reverse-engineering target.
6. **Huntsman V2 Analog 8×22 matrix** — the Analog variant (0x0266) has an 8-row matrix [ORKBD-PY:588-600]; does the standard V2 expose row 6 (underglow)? OpenRazer says 6×22.
7. **Nari mic mute/volume framing** — felix's control-transfer parameter order is spec-inconsistent yet reportedly functional (§8.5). Re-verify.
8. **Nari input-report layout** (32/64 bytes) beyond the 4 event words found by felix.
9. **Synapse-only commands** — **RESOLVED for the Trinity (v1.1).** Per-key remap (0x02), on-device profiles (0x05), macro engine (0x06) and the region lighting model (0x0F) were extracted from Synapse's device library (REA §2/§6) and implemented in rsyn-core (`commands::{obm, region}`). Huntsman V2 (0x026C) still needs one live capture before its OBM tables are assumed (REA §2.4). Nari EQ: still open.
10. **`data_size` in GET responses** — devices echo the *requested* size in most captures; a few commands return shorter payloads. Always validate with the §3.3/§4.3 echo rules, not by trusting data_size alone. (Live example: the Trinity's profile-id list answers `data_size=4` against a declared count of 5 — parsers must clamp to the meaningful size.)
11. **Trinity OBM gating + 0x02/0x8C firmware crash** — **RESOLVED (v1.2, REA findings §9.0 + one authorized live read-back, 2026-11-22).** The v1.1 crash was caused by **wrong request args**, not by an OBM gating state: the first attempt used the pre-§9 layout (`[buttonId, mode]`, no profileId, mode 1/2) and the firmware bus-reset (Win32 1167, re-enumerated, recovered unharmed). With Synapse's own arg shapes everything answers normally, and read-back validation is **unlocked**. Corrected wire layouts (REA §9.0, from Synapse's module 87969 + response parser `Pn`):

    - **SET `0x02/0x0C`**: args `[profileId, buttonId, buttonMode, fnId, fnDataByteSize, fnData[5]]` with **data_size = 0x0A** (10, Synapse's sendCommand override) and **buttonMode 0 = Normal / 1 = Hypershift** (the `zN` enum — *not* 1/2). The actuation-threshold area of the earlier §2.1 reading does not exist. fnId catalog: REA §9.1 (`0` Off, `1` ButtonCode `[Bx]`, `2` KeyCode `[modifierMask, HID usage]`, `3/4/5/15` Macro I/II/III/IV `[BE16 macroId (+count)]`, `6` DPI (`1` up, `2` down, `5,x_hi,x_lo,y_hi,y_lo` clutch, `6/7` cycle), `7` Profile (`1` up, `2` down, `3,profileId` specific, `4/5` cycle), `10` Media `[BE16 consumer usage]`, `11` DoubleClick `[1]`, `12` Hypershift toggle `[1]`, `13/14` Turbo (`…, BE16 interval ms`, 1000/keys-per-second), `17` RazerKey, `18` ScrollWheelMode, `21` Win8, `22` Perfect180; `8` Lighting UNRESOLVED), buttonId space (`Bx`): Trinity side buttons are **64..=75** (`SPad_num1..12`; log proof SPAD_NUM_8 = 71 — *not* 65..=76), HyperShift=57, DPI_Cycle_Up/Down=96/97, ScrollLeft/Right=104/105.
    - **GET `0x02/0x8C`**: request args `[profileId, buttonId, buttonMode]` (data_size 80). **VERIFIED SAFE LIVE (one authorized attempt):** request `[04, 46, 00, 00…]` (profileId 4 = active profile read via `0x05/0x84` first, buttonId 0x46 = 70 = SPad_num7, mode 0) → **status 02**, response `data_size=0x0A`, args `[04, 46, 01, 02, 01, 00, 24, 00, 00, 00]`. `Pn` parse: buttonId=0x46 ✓, fnId=2 (KeyCode), fnData `[00, 0x24]` = keyboard **"7"** with no modifiers — exactly Synapse's default number-row binding for side button 7. `button_action()` is usable again (hazard-documented for bad args).
    - Response byte notes (single observation, semantics TBD): `data[0]`=0x04 echoes the request's **profileId** (Pn labels it "classId" — indistinguishable this run since classId would be 0x02; profile-scoped echo assumed); `data[2]`=0x01 although mode **0** was requested (found-binding layer vs fixed flag — treat as advisory); `data[4]`=0x01 (Pn's "dataSize") although fnData occupies 2 bytes — Pn slices fnData as the full `data[5..9]`, so rsyn-core does the same (`obm::parse_button_action` returns all five bytes + the raw size byte).
    - Safety rule that **still stands**: never send 0x8C with guessed args — read the active profile first (as Synapse does) and use real `Bx` button ids; keep it out of periodic/background polling. The power-on-state `FAILURE` answers of button-list `0x02/0x8F` and mapping-mode `0x02/0xA5` remain unexplained-but-benign (recognized, refused); class 0x05/0x06/0x0F GETs succeed from power-on.
12. **Trinity brightness GET (0x0F/0x84)** answers `FAILURE` live; the SET builder (0x0F/0x04) is untested pending a UI action. OpenRazer pairs both — the GET may simply not be honored by this firmware.

---

*End of document. Sources: see §2. File: `docs/RAZER_PROTOCOL.md` (doc v1.1 — v1.0 §10.2/§4.2 verdicts for the Trinity superseded by the Synapse RE wave + live retests; see the header note and `docs/SYNAPSE_REA_FINDINGS.md`).*
