# REMAP_ENGINE_DESIGN — `rsyn-input` (remap engine)

Status: **design 0.3, implementation-ready** — validated by a compiled/run PoC on the
dev machine (Win11 build 26300.9974, rustc 1.100.0, windows crate 0.62.2).
Implements the engine contract in `docs/ARCHITECTURE.md` §"Engine — `rsyn-input"`
(`InputEngine::start(ctrl_rx, ev_tx, dpi_stage_cb)`); canonical types live in
`rsyn-core`. Protocol details are owned by `docs/RAZER_PROTOCOL.md`; this doc
references, never redefines, them.

**Evidence tags used throughout:**
- **[VERIFIED]** — observed in the PoC built and run for this design (see §12).
- **[DOCS]** — from Microsoft Learn / AutoHotkey / openrazer sources (linked in §15).
- **[DESIGN]** — our choice, reasoned but not OS-guaranteed.

---

## 1. TL;DR — the decisions

| # | Decision | Choice | One-line why |
|---|----------|--------|--------------|
| 1 | Hook crate | **`windows` crate (0.62) direct, no `rdev`** | rdev 0.5.3 cannot detect injected events, has no clean shutdown, no device info (§4) |
| 2 | Interception mechanism | `WH_KEYBOARD_LL` + `WH_MOUSE_LL`, suppress = return 1 | Only user-mode way to block input; verified to kill the event end-to-end incl. raw input |
| 3 | Injection mechanism | `SendInput` with `dwExtraInfo` magic marker + `LLKHF_INJECTED` filter | Verified ~25 µs round trip; marker distinguishes our echoes from other apps' input |
| 4 | Per-device attribution | **Raw input sink (`RIDEV_INPUTSINK`) + latest-matching-event cache**; hook decides with the device of the most recent same-code raw event | LL hooks carry no device info; raw input does (`RAWINPUTHEADER.hDevice`); ordering is genuinely unordered (measured both directions), so we correlate by event shape, not by sequence guarantees |
| 5 | Thread topology | 3 engine threads: `hook` (both LL hooks + pump), `rawin` (raw input window + device monitor), `executor` (actions/macros) + watchdog | Hook thread does *nothing* but decide — never blocks, never allocates (§5) |
| 6 | Shared state | `arc_swap::ArcSwap<MappingTable>` (read in hook) + lock-free attribution cache (seqcell/atomics) | No lock may ever be taken inside the hook proc |
| 7 | Fast-path actions (remap to key/button/media) | injected synchronously inside the hook callback | verified 24–37 µs total; everything else (macro/launch/DPI) goes to the executor channel |
| 8 | Injection reentry guard | two levels: `LLKHF_INJECTED` (any synthetic) + `dwExtraInfo` marker `0x5253594E` ("RSYN") for *ours*; heartbeat pings carry a second marker and are swallowed | verified no loops; makes self-ping invisible to the OS |
| 9 | Hook robustness | heartbeat ping (marker key injected, swallowed by own hook) + stale detection → re-arm via `UnhookWindowsHookEx`/`SetWindowsHookEx` on the hook thread | hooks are silently removed on callback timeout (Win7+); verified pump gotchas (§8.6) |
| 10 | Trigger identity | **scancode-first**: `KeyCode = (make_code, extended)` from `KBDLLHOOKSTRUCT.scanCode` + `LLKHF_EXTENDED`, normalized per `rsyn-core::keys` | VK alone can't tell left/right Shift, numpad vs row, media keys |
| 11 | Stuck-key safety | injected-latch table (`trigger → replacement`) + release-all on mapping change / suspend / shutdown | a remapped key must release its replacement even if the mapping disappeared mid-press |
| 12 | Macros | record physical events (QPC µs) on a recorder flag; playback on executor thread (`SendInput` + inter-frame delay), `timeBeginPeriod(1)` while playing | verified injection works; frame delay in ms per contract `MacroFrame` |
| 13 | DPI stage action | vendor protocol first (`dpi_stage_cb` → rsyn-core `set_dpi_stage`), OS pointer speed as global fallback, synthetic move-scaling rejected | Windows has no per-device pointer speed [DOCS]; move injection is broken on this OS build anyway [VERIFIED] |
| 14 | Per-device stretch goal | optional `Interception` driver backend behind the same decision trait | kernel-level per-device truth; user-mode attribution is heuristic (§7.6) |
| 15 | Honest limits | secure desktop, elevated-focus UIPI, Ctrl+Alt+Del, direct-HID readers, anti-cheat visibility — documented, surfaced in UI (§11) | matches ARCHITECTURE.md §"Honest limitations" |

---

## 2. Windows input pipeline — the mental model (and what's actually true)

For every physical (or synthetic) keyboard/mouse event, win32k's raw input thread (RIT):

1. Invokes each installed **low-level hook** (`WH_KEYBOARD_LL` / `WH_MOUSE_LL`) and
   **waits** (bounded by `LowLevelHooksTimeout`) for the hook thread to pump the
   callback. Returning 1 (nonzero, without calling `CallNextHookEx`) **deletes the
   event for the entire system** — foreground window, other hooks, **and raw input**.
2. If not suppressed: posts `WM_INPUT` to every window registered via
   `RegisterRawInputDevices` (with `RIDEV_INPUTSINK` even when not focused), and
   delivers legacy input (`WM_KEYDOWN`/`WM_MOUSEMOVE`…) to the foreground thread.

**Verified orderings** (PoC, single process, hook + sink on separate threads):
- injected keyboard event: hook callback **before** `WM_INPUT` by ~250–300 µs
- physical mouse button: `WM_INPUT` **before** hook callback by ~45–50 µs
- physical wheel: hook callback **before** `WM_INPUT` by ~55 µs
- physical mouse *moves*: `WM_INPUT` delivery is **coalesced** (fewer `WM_INPUT`
  than hook events; deltas accumulate), hook events are 1:1.

Conclusion **[VERIFIED]**: there is **no ordering guarantee** between "hook callback
for event N" and "WM_INPUT for event N". Any per-device decision made inside the
hook must therefore use **previous** raw-input observations of the same event shape,
not the current event. §7 builds the whole attribution strategy on that measured fact.

Other verified pipeline facts:

- Injected (`SendInput`) keyboard events arrive at LL hooks with `LLKHF_INJECTED`
  (`flags = 0x10` down, `0x90` up) and in raw input with `RAWINPUTHEADER.hDevice == NULL`.
- Physical events arrive with `hDevice != NULL`; `GetRawInputDeviceInfoW(RIDI_DEVICENAME)`
  maps the handle to the interface path (`\\?\HID#VID_1532&PID_0067&MI_00#…#{378de44c-…}`).
- Injection **inherits physically held modifiers**: an F16 injected while the user held
  Alt arrived as `WM_SYSKEYDOWN`. Inherent to the pipeline; document, don't fight it.
- Suppressed events generate **no** raw input and reach **no** window — used by the
  heartbeat ping to be invisible (§8.5).

## 3. Scope

In scope: everything `rsyn-input` owns — LL hook engine, raw-input attribution, mapping
decision core, action executor, macro recorder/player, heartbeat/re-arm, channel wiring
per the ARCHITECTURE contract. Out of scope: device enumeration & USB protocol
(`rsyn-core`), persistence format & file layout (`rsyn-core::ConfigStore`), GUI (`rsyn-app`).

Devices this design is validated against (live enumeration on the dev machine, PoC §12.5):

| Device | PID | Raw-input interfaces seen |
|---|---|---|
| Razer Huntsman V2 | 0x026C | **KBD** `MI_00`, **KBD** `MI_01&Col01`, **MOU** `MI_02`, vendor `MI_01&Col02/04/05`, `MI_04&Col02` |
| Razer Naga Trinity | 0x0067 | **MOU** `MI_00`, **KBD** `MI_01&Col01`, **KBD** `MI_02`, vendor `MI_01&Col02/04/05` |
| Razer Nari Ultimate | 0x051A | vendor `MI_05&Col01-03` only (no keyboard/mouse input) |
| (also present) | 0x2F4C 0x1018 | **KBD** `MI_00` + vendor `MI_01/MI_02` — a second keyboard-class device, ideal attribution test case |
| (virtual) | — | `\\?\Microsoft Keyboard RID\0` — RDP/virtual keyboard, **no VID/PID** → attribution "Unknown" |

The Huntsman exposing a **mouse** interface and the Naga exposing **two keyboard**
collections is normal for Razer composite devices; the Naga thumb grid surfaces as keys
on its `MI_01&Col01` keyboard collection. Rules engine must therefore treat "keyboard"
and "mouse" triggers as properties of the *trigger code*, not of the *device model*
(a rule may bind a `KeyCode` to the Naga because the Naga emits that code from its pad).

## 4. Crate decision: `windows` (direct) vs `rdev`

**Decision: no `rdev`; call `SetWindowsHookExW`/`SendInput`/`RegisterRawInputDevices`
directly via the `windows` crate 0.62.** Evidence from actually reading
`rustdesk/rdev` master `src/windows/{grab.rs,simulate.rs,listen.rs}` and
docs.rs for the published 0.5.3:

1. **No injected-event detection** — `raw_callback` in grab.rs reads only
   `dwExtraInfo`; the strings `LLKHF_INJECTED` / `LLMHF_INJECTED` appear **nowhere**
   in the Windows backend. grab + simulate is a re-trigger loop waiting to happen;
   published 0.5.3 doesn't even expose `extra_data` on `Event`
   (`Event { time, name, event_type }` per docs.rs 0.5.3) so users can't filter either.
2. **grab is structurally wrong for a remapper** — `grab()` blocks forever in a
   `GetMessageA` loop; on 0.5.3 it's feature-gated `unstable_grab` and has **no exit**
   (`exit_grab`/`is_grabbed` exist only on unreleased master, version `0.5.0-2`).
   We need hot-swappable mappings, suspend, clean shutdown — i.e. install/uninstall
   on demand.
3. **Blocking work inside the hook callback** — master calls
   `KEYBOARD.lock()` + `ToUnicode` (`get_unicode`) *inside* the LL hook proc for
   every key press: mutex + layout work on the hottest path in the system; a
   `LowLevelHooksTimeout` hit silently kills the hook (§8.5). Also `static mut
   GLOBAL_CALLBACK` (unsound) and `SystemTime::now()` per event (non-monotonic, slow).
4. **No device information** — `usb_hid: 0` hardcoded; `hDevice` never read. The
   core feature of this project (per-device remap) is impossible on rdev.
5. What rdev *does* get right we keep as design references: suppress by returning 1
   when callback says so; exit via `PostThreadMessageW(WM_USER+…)` checked **in the
   pump loop** (thread messages never reach `wndproc` — verified, §8.6);
   `KEYEVENTF_SCANCODE` injection with `KEYEVENTF_EXTENDEDKEY` for E0/E1 scan codes;
   `MOUSEEVENTF_WHEEL|MOUSEEVENTF_HWHEEL` with `delta*WHEEL_DELTA`;
   `MOVE|ABSOLUTE|VIRTUALDESK` normalized coordinates.

PoC used `windows = "0.62"` (0.62.2) with features `Win32_Foundation`,
`Win32_Graphics_Gdi` (for `WNDCLASSW`), `Win32_System_LibraryLoader`,
`Win32_System_Threading`, `Win32_UI_Input`, `Win32_UI_Input_KeyboardAndMouse`,
`Win32_UI_WindowsAndMessaging` — compiles and runs (§12).

Exact API shapes under 0.62 (learned the hard way in the PoC):

```rust
SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0) -> Result<HHOOK> // idHook: WINDOWS_HOOK_ID
GetRawInputData(HRAWINPUT, RID_INPUT, Option<*mut c_void>, &mut u32, sizeof(RAWINPUTHEADER) as u32) -> u32 // u32::MAX on error
GetRawInputDeviceInfoW(Some(HANDLE), RIDI_DEVICENAME, Option<*mut c_void>, &mut size) -> u32
RegisterRawInputDevices(&[RAWINPUTDEVICE; 2], sizeof(RAWINPUTDEVICE) as u32) -> Result<()>
GetRawInputDeviceList(Option<*mut RAWINPUTDEVICELIST>, &mut count, sizeof(..) as u32) -> u32
KBDLLHOOKSTRUCT.flags.contains(LLKHF_INJECTED)      // KBDLLHOOKSTRUCT_FLAGS
st.flags & LLMHF_INJECTED != 0                      // MSLLHOOKSTRUCT.flags is plain u32
```

## 5. Architecture

### 5.1 Modules (`crates/rsyn-input/src/`)

```
lib.rs        InputEngine facade: start(ctrl_rx, ev_tx, dpi_stage_cb) per contract;
              owns JoinHandles, wires channels, clean Shutdown
hook.rs       LL hook install/uninstall, keyboard+mouse HOOKPROC, fast-path decision,
              heartbeat swallowing, re-arm; owns the pump (GetMessageW loop)
rawin.rs      raw input thread: hidden sink window, RegisterRawInputDevices,
              WM_INPUT handler, WM_DEVICECHANGE / RegisterDeviceNotification(HID)
attrib.rs     attribution cache (lock-free, written by rawin, read by hook) +
              hDevice → interface path → DeviceId resolution (LRU handle map)
engine.rs     decision core: MappingTable lookup, device scoping, latch table,
              suppress/reinject policy — the only place policy lives
inject.rs     SendInput wrappers: keys (VK/scancode/extended), buttons, wheel/tilt,
              moves (best-effort, §10), magic markers; INJECTED-flag knowledge lives here
executor.rs   worker thread: macros playback, Launch, Media, DpiStage callback,
              engine events, macro recorder state machine
state.rs      MappingTable + ArcSwap container, built from Control::SetMappings
macros.rs     MacroRecorder: capture frames, stop conditions, normalization
```

### 5.2 Threads & channels

```
 rsyn-app (GUI)                      rsyn-input
 ┌────────────┐   Control (mpsc)   ┌──────────────────────────────────────────────┐
 │ ConfigStore├───────────────────►│ lib.rs dispatcher (owns ctrl_rx)             │
 │ protocols  │                    │  SetMappings ─► state.rs: ArcSwap swap       │
 │ profile UI │                    │  SyncDevices ─► attrib.rs: device table      │
 └────────────┘                    │  Suspend     ─► state.rs + latch release     │
        ▲                          │  Record…     ─► macros.rs                    │
        │ EngineEvent (mpsc)       │  Shutdown    ─► unhook + quit pumps          │
        │          ┌───────────────┤                                              │
        └──────────┤ executor thread: Macro/Launch/DpiStage_cb/Media playback,  │
                   │   macro recorder, EngineEvent emission, heartbeat pinger   │
                   ├──────────────────────────────────────────────────────────────┤
                   │ hook thread:   WH_KEYBOARD_LL + WH_MOUSE_LL + pump           │
                   │   reads: ArcSwap snapshot + attrib cache + latch (atomics)   │
                   │   fast-path SendInput inline; else try_send to executor      │
                   ├──────────────────────────────────────────────────────────────┤
                   │ rawin thread:  sink window + WM_INPUT + device hotplug       │
                   │   writes: attrib cache (per-event-shape latest device)       │
                   └──────────────────────────────────────────────────────────────┘
```

Channel inventory (all `std::sync::mpsc`, per contract signatures):
- `ctrl_rx: Receiver<Control>` — app → engine (contract).
- `ev_tx: Sender<EngineEvent>` — engine → app (contract); **only the executor sends**,
  with `try_send`-style never-block semantics; hook thread never touches it.
- `action_tx: Sender<ActionJob>` — hook → executor (`try_send`; on full queue the
  action is suppressed but logged as `HookProblem` — deterministic beats leak-through).
- `rearm_tx: Sender<ReArm>` — watchdog → hook thread (posted as a pump-loop message).

### 5.3 Thread-safety rules (hard constraints)

1. **The hook proc may not lock, allocate (hot path), or do I/O.** It loads an
   `Arc<MappingTable>` snapshot (atomic), reads the attribution cache (atomics),
   reads the latch table (`RwLock` replaced by a lock-free `DashMap`-style shard or
   a small atomic-slot array; v1: `Mutex` *only if* `try_lock` with pass-through on
   contention — [DESIGN] prefer precomputed `HashMap` in the snapshot so lookup is
   two hash probes).
2. Executor is the single writer of `EngineEvent`; UI never blocks the engine.
3. Mapping swaps are **copy-on-write**: build a fresh `MappingTable`, one atomic
   store; readers never see partial tables.
4. All OS handles (HHOOK, HWND, device notifications) are owned by the thread that
   created them; cleanup messages go through that thread's pump.

## 6. Core types

Contract types (`Trigger`, `Action`, `MappingRule`, `Profile`, `DeviceId`, `MacroFrame`)
come from `rsyn-core` unchanged. These are the engine-internal runtime types:

```rust
/// Normalized trigger identity — scancode-first [DESIGN, justified §8.2].
/// KeyCode in rsyn-core::keys maps 1:1 to this.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct KeyId { pub make_code: u16, pub extended: bool }   // extended = E0/E1 prefix

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MouseId { Left, Right, Middle, X(u8), Wheel(i16), Tilt(i16) } // X(1|2); Wheel ±1 notch

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TriggerId { Key(KeyId), Mouse(MouseId) }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase { Down, Up }

/// One observed input event, normalized across both observation points.
#[derive(Clone, Copy, Debug)]
pub struct InputEvent {
    pub trigger: TriggerId,
    pub phase: Phase,
    pub vk: u16,               // as reported (may be L/R-agnostic)
    pub device: DeviceSlot,    // attribution at decision time
    pub injected: bool,        // LLKHF_INJECTED / LLMHF_INJECTED
    pub ours: bool,            // dwExtraInfo == RSYN marker
    pub t_us: u64,             // QPC microseconds (std Instant)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeviceSlot {
    /// resolved through attrib cache, high confidence
    Device(DeviceId),
    /// no matching raw-input observation (first press / virtual device / coalesced)
    Unknown,
    /// synthetic (SendInput) — hDevice == NULL [VERIFIED]
    Synthetic,
}

/// Decision-time view of the rules (built from contract MappingRules).
pub struct MappingTable {
    keys:   HashMap<KeyId, RuleSet>,
    mouse:  HashMap<MouseId, RuleSet>,
}
pub struct RuleSet {
    /// applies to any device (incl. Unknown)
    pub any: Option<Action>,
    /// applies only when attributed to this device; wins over `any`
    pub devices: HashMap<DeviceId, Action>,
}

/// trigger → replacement we injected and are holding (stuck-key guard)
pub struct LatchTable { /* lock-free slots: TriggerId -> (replacement TriggerId, t_us) */ }
```

Decision algorithm (engine.rs, runs inside the hook proc):

```
fn decide(ev: &InputEvent) -> Decision {
    if ev.ours && marker == RSYN_PING  { return Swallow; }          // heartbeat echo [VERIFIED invisible]
    if ev.injected                     { return Pass; }             // never remap synthetic input [VERIFIED 0x10]
    if let Some(repl) = LATCH.get(ev.trigger, ev.phase) { ... }     // ups for held replacements bypass rules
    let rules = SNAPSHOT.lookup(ev.trigger)?;                       // ArcSwap load, 2 hash probes
    let dev = ATTRIB.latest(ev);                                    // §7
    let action = rules.devices.get(dev).or(rules.any)?;             // device-scoped wins
    match action { ... }                                            // §8.4 policy
}
```

## 7. Per-device attribution — the differentiator

### 7.1 The problem

`KBDLLHOOKSTRUCT` / `MSLLHOOKSTRUCT` carry **no** device information. Two keyboards
pressing the same key are indistinguishable at hook time. The Naga's thumb buttons must
remap while identical Huntsman keys stay native. Prior art:

- **Interception driver** (AutoHotInterception et al.): per-device truth at kernel
  level; requires installing a kernel driver; the 10-device-class limit; anti-cheat
  visibility. Gold standard, heavy dependency [DOCS].
- **PowerToys Keyboard Manager**: LL hooks, remaps are **global across all keyboards**
  by design; per-device is an open feature request since 2021 (microsoft/PowerToys#13918)
  [DOCS] — confirms global-only is the industry baseline we must beat.
- **hidMacros/LuaMacros / AHKHID**: attribute via `WM_INPUT` `hDevice`; user-mode HID
  reads cannot *suppress* kbdclass delivery [DOCS] — detection-only.
- **AutoHotkey LL hooks**: no device info; community workaround is exactly the
  "correlate hotkey with most recent WM_INPUT" technique [DOCS].

### 7.2 Strategy (v1): raw-input sink + latest-matching-event cache

A dedicated thread owns a hidden top-level window (PoC-verified; message-only windows
are *expected* to also work but are untested — [DESIGN] use a plain hidden window) with
two `RAWINPUTDEVICE` registrations:

```rust
RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_INPUTSINK, hwndTarget } // keyboards
RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_INPUTSINK, hwndTarget } // mice
```

`RIDEV_INPUTSINK` = receive `WM_INPUT` even when unfocused; we do **not** set
`RIDEV_NOLEGACY` (it would break normal input for the whole session) and never
consume the events — observation only. The `WM_INPUT` handler:

1. `GetRawInputData(RID_INPUT)` → `RAWINPUTHEADER.hDevice` + `RAWKEYBOARD`/`RAWMOUSE`.
2. Normalize to `TriggerId`+`Phase` (same normalization as the hook — scancode-first;
   raw gives `MakeCode` + `RI_KEY_E0/E1`, hook gives `scanCode` + `LLKHF_EXTENDED`).
3. Update the **attribution cache**: `cache[(TriggerId, Phase)] = (hDevice, t_us)`
   plus a small ring of the last 32 events (for moves/burst debugging).
4. Resolve `hDevice → path → DeviceId` lazily with an LRU map
   (`GetRawInputDeviceInfoW(RIDI_DEVICENAME)`), parse `VID_…&PID_…&MI_…`
   [VERIFIED format], group by VID/PID per `rsyn-core`'s device table
   (`Control::SyncDevices` provides the model names; single-physical-device-per-PID is
   our validated case). hDevice handles are unstable across replugs [DOCS] — the
   LRU is invalidated on `WM_DEVICECHANGE` (+ `RegisterDeviceNotification` for
   `GUID_DEVINTERFACE_HID` arrivals on the same thread).

The hook, at decision time, asks: *"device of the most recent raw event with the same
`(TriggerId, Phase)` within the last 250 ms?"*

### 7.3 Why this works despite unordered delivery

The measured facts (§2) kill any "same-event" correlation. But input is sparse at
human timescales, and every press produces a down/up **pair from the same device**:

- Steady state: pressing F13 on the Huntsman → the *previous* F13 event in the cache
  (its up, or an earlier down) came from the same physical device. Attribution is
  correct from the **second** event of each key onward.
- Mice are self-healing: movement floods the cache, so the mouse's `DeviceId` is
  effectively live; button attribution for mice is near-instant.
- First-ever press of a key after replug/pairing may be **Unknown** → engine falls
  back to the rule's `any` action if present, else passes through. One event at risk,
  then correct forever. Documented behavior; `InputObserved { device: None }` reports
  it honestly to the UI ("press again to identify" flow in the GUI covers it).
- **[VERIFIED]** ordering chaos (raw-before-hook *and* hook-before-raw, both measured)
  and `WM_INPUT` move-coalescing are the reasons the cache is keyed by *event shape*
  with a staleness window rather than a strict sequence.

### 7.4 Cross-thread cache

Hook thread reads, rawin thread writes → no locks. Implementation: fixed-size array of
`(AtomicU64 packed-hDevice, AtomicU64 t_us)` indexed by a perfect-hash of the ~250
possible `(TriggerId, Phase)` shapes, seqlock-style: writer writes `t_us = 0`,
data, `t_us = now`; reader retries on `t_us == 0`. Overkill-but-cheap; a single
`AtomicU64` per slot storing `(handle_low_bits, epoch)` with a side epoch table also
suffices **[DESIGN]**.

### 7.5 Multi-interface composite devices

The Naga emits keys from `MI_01&Col01`/`MI_02` and buttons from `MI_00`. Interfaces of
one physical device map to one `DeviceId` (VID/PID grouping, §7.2 step 4). A rule may
target `TriggerId::Key(KeyId{0x3A..})` scoped to `DeviceId(Naga)` — the engine does not
care that the *kind* is "keyboard". [VERIFIED interface enumeration]

### 7.6 Stretch (v2): Interception driver backend

Same `decide()` trait, different oracle: the Interception driver delivers device-tagged
events and can block them pre-delivery, turning attribution from heuristic to fact and
removing the Unknown-first-press caveat. Kept behind a runtime capability flag; the
user-mode engine stays the default (no driver install, no anti-cheat surface).
**[DESIGN]** — do not block v1 on it.

## 8. Suppression correctness & pitfalls

### 8.1 The injection reentry guard

Two-tier [VERIFIED mechanics]:

```rust
const RSYN_PING:  usize = 0x5253594E_00000001; // heartbeat echo — swallow entirely
const RSYN_REMAP: usize = 0x5253594E_00000002; // our remap/macro output — never re-decide
```

- Every `SendInput` we issue sets `dwExtraInfo` accordingly.
- Hook proc: `if injected && !ours → Pass` (other apps' synthetic input is never
  remapped); `if ours && RSYN_PING → Swallow (return 1)`; `if ours && RSYN_REMAP →
  Pass` (it must reach apps).
- `LLKHF_INJECTED` (`0x10`) / `LLKHF_LOWER_IL_INJECTED` (`0x02`),
  `LLMHF_INJECTED` / `LLMHF_LOWER_IL_INJECTED` are the underlying flags
  [VERIFIED values 0x10 down / 0x90 up for keyboard].

### 8.2 Scancodes vs virtual keys (extended keys, media keys, right modifiers)

- **Decide on scancode, inject with both.** LL hook gives `vkCode` + `scanCode` +
  `LLKHF_EXTENDED`; raw input gives `MakeCode` + `RI_KEY_E0/E1`. Normalize to
  `KeyId { make_code, extended }`. VK alone conflates L/R Shift (0x2A/0x36 → both
  `VK_SHIFT`), numpad vs top-row digits, and loses media keys.
- Extended set (E0): arrows, RCtrl/RAlt (VK_RCONTROL/RMENU come out as L-VKs +
  extended flag), Ins/Del/Home/End/PgUp/PgDn, Numpad-/Enter, media/browser keys
  (`VK_VOLUME_*` 0xAD–0xAF, `VK_MEDIA_*` 0xA6–0xB3), `RWin`. E1 prefix exists
  (Pause/Break, sc 0xE1 0x1D/0x45) — treat Pause as its own `KeyId` with
  `extended=false, make_code=0xE1_1D` sentinel normalized in `rsyn-core::keys`
  **[DESIGN]**.
- **Injection**: prefer `KEYEVENTF_SCANCODE` + `KEYEVENTF_EXTENDEDKEY` for E0 keys;
  media keys inject cleanly as plain VKs. PoC verified VK-based injection arrives at
  hooks and raw input with correct scancode visible (`vk=0x7f sc=0x67`).
- Held physical modifiers combine with injected keys (**[VERIFIED]** — F16 under held
  Alt arrived as `WM_SYSKEYDOWN`). Synapse-inherent; macro playback inherits it too.

### 8.3 Mouse specifics

| Trigger | LL hook message | notes |
|---|---|---|
| XBUTTON1/2 | `WM_XBUTTONDOWN/UP` (0x20B/0x20C) | `MSLLHOOKSTRUCT.mouseData` HIWORD = 1/2 — **must** read mouseData, not flags |
| Wheel | `WM_MOUSEWHEEL` (0x20A) | HIWORD(mouseData) = delta, ±120/notch; high-res wheels can report multiples of 1 — normalize to ±1 notch in `MouseId::Wheel` |
| Tilt | `WM_MOUSEHWHEEL` (0x20E) | same encoding, sign = direction |
| Buttons | 0x201–0x205 | injected equivalents: `MOUSEEVENTF_XDOWN/XUP` with `mouseData = 1|2`, `MOUSEEVENTF_WHEEL`/`HWHEEL` with `mouseData = delta*WHEEL_DELTA` **[VERIFIED wheel round trip]** |

Raw mouse side: `RAWMOUSE.Anonymous.ulButtons` low word = `RI_MOUSE_*` flags,
`usButtonData` = wheel delta; `lLastX/lLastY` are device deltas (acceleration NOT
applied at raw level). Move `WM_INPUT` is coalesced [VERIFIED] — never build
per-event logic on moves.

### 8.4 Action policy in the hook (suppress + what)

| Action | suppression | execution | notes |
|---|---|---|---|
| `Disabled` | return 1 | — | [VERIFIED invisible to everything incl. raw input] |
| `Key`/`Mouse`/`Media` | return 1 + inject replacement synchronously | inline | [VERIFIED 24–37 µs full round trip]; latch replacement on Down, release on Up; media keys = VK injection |
| `Macro` | return 1 | executor (`try_send`) | playback on executor thread, §9 |
| `Launch` | return 1 | executor | `ShellExecuteW` on executor — never in hook |
| `DpiStage` | return 1 (mouse device) | executor → `dpi_stage_cb(device, index)` | §10 |
| no rule / Unknown device & no `any` | pass (`CallNextHookEx`) | — | the common path; cost = 2 hash probes |

Down-phase actions trigger on `Phase::Down`; repeat behavior (`disabled` repeat,
turbo) is v2. A trigger mapped per-device that resolves `Unknown` on its first press
falls back to `any`; with no `any` it passes through **once** (§7.3).

### 8.5 Hook death & the heartbeat

Failure modes [DOCS + verified pump behaviors]:

1. **Callback timeout → silent removal.** `LowLevelHooksTimeout` (HKCU\Control
   Panel\Desktop, default 300 ms, capped at 1000 ms; not set on this machine).
   Windows 7+ silently stops calling a hook that times out — no notification.
   PowerToys documents the same failure. ⇒ hook proc must be microsecond-scale
   (this design: no locks, no I/O, verified-path only).
2. **Pump starvation.** LL callbacks are delivered only while the hook thread pumps.
   A busy pump = system-wide input lag. ⇒ dedicated thread, zero UI work,
   control messages via pump-loop checks.
3. **Session changes.** Secure desktop, lock screen, RDP disconnect: hooks simply
   don't fire (§11). On session restore, hooks generally survive but not guaranteed.

**Heartbeat [DESIGN, mechanics VERIFIED]:** every 1 s the executor injects
F15 down+up with `dwExtraInfo = RSYN_PING`; the hook swallows RSYN_PING events
(return 1) and stamps `LAST_PING: AtomicU64`. Suppressed events produce no
`WM_INPUT` and reach no application [VERIFIED] — the ping is invisible. A watchdog
thread: if `now - LAST_PING > 5 s` twice consecutively → post `ReArm` to the hook
thread (unhook + rehook inside the pump loop, like rdev's exit path) → emit
`HookProblem { "hook re-armed" }`. If the pump itself is dead (ReArm unprocessed
after a further 5 s) → emit `Fatal` and let the app decide (restart process is the
honest fix — [DESIGN]).

### 8.6 Pump pitfalls (verified the hard way)

- `GetMessageW(Some(hwnd), …)` **filters out thread messages** — `PostThreadMessageW`
  control messages are never seen; use `GetMessageW(None, …)`.
- Thread messages (`hwnd == NULL`) never reach `wndproc` — handle them **in the pump
  loop** (`if msg.message == WM_APP_STOP { break }`), exactly like rdev's
  `WM_USER_EXIT_HOOK`. [VERIFIED: wndproc-based stop never fired]
- SendInput from *within* the hook callback is safe and fast [VERIFIED] — the injected
  event is processed on a later pump iteration (~25 µs later observed).
- `KEYEVENTF_…`-less wheel+move in one `INPUT` fails; MOVE and WHEEL are separate
  `INPUT`s [VERIFIED].

## 9. Macros

### Recording (`macros.rs`, runs on executor thread, flag-driven)

- Arm via `Control::StartMacroRecord { device }`; capture **physical** events only
  (`!injected`, §8.1) with QPC µs deltas; the *trigger* key that started recording is
  excluded from frames.
- **Stop conditions** [DESIGN]: (a) trigger re-pressed, (b) `Esc` (physical, any
  device), (c) 60 s or 512 frames cap → auto-stop, (d) `Control::CancelMacroRecord`.
- Normalize: first frame delay = 0; collapse pure-move bursts (v1 macros are
  key/button frames per contract `MacroFrame { action, delay_ms }`).
- Emit `EngineEvent::MacroRecorded { device, frames }` → app persists via ConfigStore.

### Playback (executor thread)

- Per frame: `SendInput` (with `RSYN_REMAP` marker) then sleep `delay_ms`.
- `timeBeginPeriod(1)` (winmm, `Win32_Media` feature) around playback for ~1–2 ms
  timer granularity; optional `spin_sleep` hybrid for sub-ms frames [DESIGN].
- Timing is relative to previous frame (drift-free by construction); document that
  frame 0 executes immediately after the hook hop (~sub-ms).
- Cancellation: `Suspend(true)`, `Shutdown`, or a "stop on trigger re-press" option
  (checked between frames). Never cancel mid-frame-set between down and up —
  always close open downs on cancel (reuse latch-release machinery).

## 10. DPI stage switch action

| Option | mechanism | verdict |
|---|---|---|
| (a) **Vendor protocol** | `dpi_stage_cb(DeviceId, index)` → rsyn-core `DeviceProtocol::set_dpi_stage` (90-byte control report per openrazer: `razer_report { status, transaction_id, …, command_class, command_id, arguments[80], crc }`, VARSTORE/NOSTORE, get=0x80/set=0x00, ≤5 stages; exact bytes = `docs/RAZER_PROTOCOL.md`) | **primary** — real DPI change on the device, survives OS reboot, matches Synapse semantics. Requires a writable control interface (capability-gated per contract). |
| (b) OS pointer speed | `SystemParametersInfoW(SPI_SETMOUSESPEED, 1..=20)` | fallback only when no protocol access; **global** (all mice), coarse, no Windows per-device speed exists [DOCS] |
| (c) Synthetic scaling | suppress moves + re-inject scaled deltas | **rejected** — move injection is broken on this build (below), adds latency/jitter, coalescing fights it |

**[VERIFIED anomaly]**: on this machine (Win11 build 26300.9974), `SendInput` with
`MOUSEEVENTF_MOVE` (relative dx/dy, absolute, with/without our LL mouse hook) returns 0
— every variant — while `MOUSEEVENTF_WHEEL`, buttons and keyboard injection succeed.
`GetLastError` reports 87 (possibly stale; SendInput's UIPI failure mode sets no
error). Treat mouse-move injection as **best-effort**: try `SendInput`, on failure use
`SetCursorPos` for absolute targets, log once. Re-test on release builds of Windows;
if fixed, re-enable move-scaling as a v2 idea (still not recommended for DPI).

DPI stage as an engine concern is tiny: suppress the trigger, enqueue, done. The
"current stage" tracking lives in rsyn-core (device state), not here.

## 11. Honest limits (ship these strings in the UI)

1. **Secure desktop** (UAC consent, Ctrl+Alt+Del, login): hooks don't fire there;
   input passes through untouched. Cannot be fixed from user mode [DOCS].
2. **Elevated focus (UIPI)**: with an elevated window focused, our unelevated LL hooks
   don't receive those events and our `SendInput` is silently dropped — **return value
   0, no error** [DOCS + verified return-value semantics]. Detection: check foreground
   window IL before claiming success; recommended app-level mitigation: offer
   "run as admin" relaunch.
3. **Games & anti-cheat**: LL-hook suppression *does* remove events from raw input
   [VERIFIED] — DirectInput-era and `WM_INPUT` games see the remapped reality. But:
   games reading HID directly (CreateFile/ReadFile) bypass user mode entirely; kernel
   anti-cheats observe `LLKHF_INJECTED`/injection at kernel level regardless of what
   user mode does [DOCS]. Our injected input is synthetic by definition — profiles
   should carry a "game-safe" note; no promises in cheat-protected titles.
4. **Per-device attribution is heuristic in v1** (§7.3): first press of a key after
   replug may be unattributed; simultaneous identical codes from two devices within
   one staleness window can misattribute. Interception backend removes this (§7.6).
5. **`\\?\Microsoft Keyboard RID\0`** and similar virtual devices have no VID/PID
   [VERIFIED] → always `Unknown` → only `any` rules apply. Correct, not a bug.
6. **RDP/disconnected sessions**: no input flows; heartbeat pings fail — engine must
   treat "SendInput returned 0" as *inconclusive* (verified gle unreliable), not
   "hook dead" (§8.5 watchdog handles this by requiring repeated failure).
7. **Stuck keys**: mitigated by latch table + release-all on `SetMappings`,
   `Suspend(true)`, `Shutdown` (§5.2). A hard kill leaves OS-side stuck keys —
   document "toggle the affected key to clear".
8. **Move injection broken on build 26300** [VERIFIED] — affects macros containing
   mouse moves and any future move-scaling; wheels/buttons/keys unaffected.

## 12. PoC — what was built, run, and proven

Throwaway crate `%TEMP%\remap_poc` (windows 0.62.2, ~350 lines), self-contained:
LL keyboard+mouse hooks, `RIDEV_INPUTSINK` raw-input sink window, device enumeration;
injects **only F13/F16** (dead keys) + a wheel notch; 20 s watchdog hard-exit; hooks
unhooked before exit. Six iterations; every claim below is from its logs.

| # | Claim | Result |
|---|---|---|
| 12.1 | Injected keys arrive at `WH_KEYBOARD_LL` flagged | **VERIFIED** — `flags=0x10` (down), `0x90` (up) on SendInput F13 |
| 12.2 | `return 1` suppresses end-to-end | **VERIFIED** — test B: hook saw F13 down+up and returned 1; **zero** `WM_INPUT` for F13 (pass-through test A showed the `WM_INPUT` appearing ~270 µs after the callback) |
| 12.3 | Remap pattern works, loop-free | **VERIFIED** — test C: F13 suppressed (no raw trace), F16 injected inside the callback, hook observed F16 `inj=1` 24 µs later and did not re-remap; raw input received F16 with `hDevice=0x0` |
| 12.4 | Synthetic wheel round trip | **VERIFIED** — hook `msg=0x20A mouseData=0x00780000 inj=1`; raw `RI_MOUSE_WHEEL(0x0400) delta=120 hDev=0x0` |
| 12.5 | Device enumeration → VID/PID/MI | **VERIFIED** — full interface table of §3 incl. Huntsman `MI_00` KBD, Naga `MI_00` MOU + `MI_01&Col01` KBD, Nari vendor-only, virtual no-VID device |
| 12.6 | Physical events carry real `hDevice` | **VERIFIED live** — user's real mouse moves/clicks: `hDev=0xbc0783 → \\?\HID#VID_1532&PID_0067&MI_00#…#{378de44c-…}`; real keyboard Tab/Alt: `hDev=0x57099f → …#{884b96c3-…}` |
| 12.7 | Ordering hook vs `WM_INPUT` | **VERIFIED unordered** — keyboard-injected: hook first (+250–300 µs); physical mouse buttons: raw first (+45–50 µs); physical wheel: hook first (+55 µs); moves coalesced in raw |
| 12.8 | Thread-message pump gotchas | **VERIFIED** — `GetMessageW(Some(hwnd))` filters thread messages; thread messages skip `wndproc`; fixed pump = clean unhook + exit |
| 12.9 | Injection inherits held modifiers | **VERIFIED** — F16 injected while Alt held arrived as `WM_SYSKEYDOWN` |
| 12.10 | `MOUSEEVENTF_MOVE` injection | **VERIFIED BROKEN on this build** — relative & absolute, with and without our hooks, all `return 0`; wheel fine (§10) |

Key PoC snippets (same code compiles in `rsyn-input` — 0.62 API forms in §4):

```rust
// hook decision core (test C path)
if st.vkCode == VK_F13.0 as u32 && matches!(MODE.load(..), 1|2) {
    if MODE.load(..) == 2 { let up = msg == 0x101 || msg == 0x105; send_key(VK_F16, 0x67, up); }
    return LRESULT(1);                       // suppress trigger — VERIFIED: no WM_INPUT follows
}
CallNextHookEx(None, ncode, wparam, lparam)
```

```rust
// raw input sink registration — VERIFIED delivering WM_INPUT while unfocused
let rid = [
    RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd },
    RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd },
];
RegisterRawInputDevices(&rid, std::mem::size_of::<RAWINPUTDEVICE>() as u32)?;
```

```rust
// pump — the only correct shape (VERIFIED §8.6)
loop {
    let r = GetMessageW(&mut msg, None, 0, 0);
    if !r.as_bool() || r.0 == -1 { break; }
    if msg.message == WM_APP_STOP { break; }      // thread messages NEVER hit wndproc
    TranslateMessage(&msg); DispatchMessageW(&msg);
}
let _ = UnhookWindowsHookEx(hook_kb); let _ = UnhookWindowsHookEx(hook_mouse);
```

### 12.x Manual checklist to close the loop on this machine

1. Build a tiny `rsyn-input` test binary logging `InputObserved`; press F13 on the
   Huntsman → expect `DeviceId(Huntsman)` after the second event; press the same key on
   the VID_2F4C keyboard → expect its DeviceId (proves §7.2 scoping).
2. Press Naga XBUTTON1/2, tilt, wheel → attribution + `MouseId` normalization.
3. Set a device-scoped `Disabled` on one Naga button; confirm the Huntsman is untouched.
4. Focus an elevated Notepad, press a mapped key → record actual behavior (UIPI §11.2)
   for the UI string.
5. UAC prompt → hooks silent (§11.1).
6. Sleep/resume → heartbeat re-arm log within ~10 s.
7. Replug the Naga mid-session → hDevice LRU invalidated via `WM_DEVICECHANGE`, next
   events re-resolve.

## 13. Risks & mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Hook silently removed after callback timeout | med | remap stops working | zero-blocking hook (§5.3) + heartbeat + auto re-arm (§8.5) |
| Pump starvation by UI/control work | low | system-wide input lag | dedicated thread; executor does all heavy lifting; pump handles 2 message kinds |
| First-press attribution miss | certain (rare) | one event passthrough/misfire | `any` fallback + documented + GUI "press again" flow (§7.3) |
| Attribution race (two devices, same code, <250 ms) | low | wrong device mapping fires | staleness window + pair-stability; Interception backend as opt-in (§7.6) |
| UIPI silent SendInput drop (elevated focus) | med | action lost, no error | return-value check + foreground-IL detection + "run as admin" path (§11.2) |
| Anti-cheat flags injected input | med (games) | user banned in worst case | document, no remapping claims for protected titles (§11.3) |
| Stuck keys on mapping change/suspend/kill | med | stuck modifier chaos | latch table + release-all on all transitions (§11.7) |
| `MOUSEEVENTF_MOVE` broken on 26300 | certain (this build) | macro moves fail | SetCursorPos fallback + capability probe at startup (§10) |
| Wheel ≠ ±120 (high-res wheels) | med | wrong notch counting | normalize by sign/delta in MouseId (§8.3) |
| hDevice churn on replug | certain | attribution blackhole | WM_DEVICECHANGE invalidation + lazy re-resolve (§7.2) |
| Macro timing jitter (15.6 ms timer) | med | sloppy macros | timeBeginPeriod(1) + drift-free relative delays (§9) |
| Executor queue overflow | low | action dropped | `try_send` + HookProblem log; fast-path keeps queue short |
| Razer Synapse (real) also running | med | double remap/injection storms | detect vendor service at startup; UI warning; our INJECTED filter already prevents *our* loops |
| Debug builds too slow in hook | low | timeout cascade | release-profile perf test in CI checklist; hook path has no formatting/allocs |

## 14. Implementation milestones (suggested order)

1. `inject.rs` + `hook.rs` skeleton: hooks install/uninstall, INJECTED+marker filter,
   suppress/pass verified against PoC expectations (§12 tests re-run in-crate).
2. `state.rs` + `engine.rs`: MappingTable, decision, latch release — no attribution
   (all `any`), end-to-end remap + Disabled.
3. `rawin.rs` + `attrib.rs`: sink, cache, path→DeviceId, WM_DEVICECHANGE.
4. `executor.rs`: media/launch/DPI callback + `EngineEvent` emission.
5. `macros.rs`: record/playback.
6. Heartbeat + watchdog + re-arm.
7. Manual checklist (§12.x) sign-off, perf pass (release build, hook ≤ 5 µs p99),
   then wire into `rsyn-app` via the contract channels.

## 15. References

- rdev sources read: `rustdesk/rdev` master `src/windows/grab.rs` / `simulate.rs` /
  `listen.rs`, `src/lib.rs`, `Cargo.toml` (0.5.0-2); docs.rs rdev 0.5.3 (Event fields,
  `unstable_grab`, no exit_grab).
- Microsoft Learn: LowLevelKeyboardProc (LowLevelHooksTimeout, 1000 ms cap),
  SendInput (UIPI silent failure), SetWindowsHookExW, RegisterRawInputDevices /
  GetRawInputData / GetRawInputDeviceInfoW.
- Silent hook removal & re-install practice: SO "What can cause Windows to unhook a
  low level global keyboard hook", microsoft/PowerToys#638.
- Per-device state of the art: evilC/AutoHotInterception (Interception driver, per-device
  VID/PID), microsoft/PowerToys#13918 (KBM is global-only, per-device = open request),
  AHKHID / AHK raw-input device-identification threads (hDevice→path, handle instability).
- UIPI & synthetic input: SendInput docs; Macro-Deck#1721; classic SendInput-fails SO
  threads (elevated focus, silent drop).
- Anti-cheat visibility of injected input: Guided Hacking thread on SendInput detection
  (LLKHF_INJECTED visible in kernel regardless of user-mode flag stripping).
- openrazer: `razercommon.h` (`struct razer_report` 90 B, RAZER_CMD_*, VARSTORE/NOSTORE,
  get=0x80/set=0x00), `razermouse_driver.h` (`RAZER_MOUSE_MAX_DPI_STAGES 5`), DPI
  staging functions in `razermouse_driver.c` — byte-level detail delegated to
  `docs/RAZER_PROTOCOL.md`.
- Windows per-device pointer speed: absent (Microsoft Q&A / Support docs) — DPI stage
  action must go through device protocol (§10).
