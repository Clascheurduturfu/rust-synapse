//! Shared engine state: `MappingTable` (ArcSwap, copy-on-write), device
//! registry (interning), device table (from `Control::SyncDevices`), the
//! stuck-key latch, and raw-input path parsing helpers.
//!
//! Thread-safety rules (REMAP_ENGINE_DESIGN §5.3):
//! - the hook thread reads only the ArcSwap snapshot + attribution cache +
//!   latch (`try_lock`, pass-through on contention) — no other locks;
//! - the device registry is append-only, so raw pointers to its `Arc<DeviceId>`
//!   entries stay valid for the engine's lifetime — that's how the hook can
//!   carry a `DeviceId` into a job without touching a lock or allocating.

use crate::engine::{MappingTable, TriggerId};
use arc_swap::ArcSwap;
use rsyn_core::config::{MappingRule, MouseButton};
use rsyn_core::device::{Device, DeviceId, DeviceKind};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

// ---------------------------------------------------------------------------
// Device registry (interning)
// ---------------------------------------------------------------------------

/// Append-only `DeviceId` interner. The hook consumes interned `u32` indices
/// (from the attribution cache / snapshot rules) and raw pointers to the
/// immortal `Arc<DeviceId>` entries; neither needs to lock.
///
/// Soundness: each entry is a leaked `Box<Arc<DeviceId>>` — the box target's
/// address is stable forever (a plain `Vec<Arc<..>>` would reallocate on
/// push and invalidate addresses). Entries are deliberately never freed
/// (bounded by the number of distinct device ids seen in a session), and the
/// registry outlives the hook thread (joined before the `Arc<Shared>` drops).
pub struct DeviceRegistry {
    map: Mutex<HashMap<DeviceId, u32>>,
    /// raw addresses of leaked `Arc<DeviceId>` objects (stable forever)
    list: RwLock<Vec<usize>>,
}

impl DeviceRegistry {
    pub fn new() -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
            list: RwLock::new(Vec::new()),
        }
    }

    /// Intern a device id; the returned index is stable forever.
    pub fn intern(&self, id: &DeviceId) -> u32 {
        let mut map = self.map.lock().unwrap();
        if let Some(&idx) = map.get(id) {
            return idx;
        }
        let arc: Arc<DeviceId> = Arc::new(id.clone());
        let addr = Box::into_raw(Box::new(arc)) as usize; // leaked by design
        let idx = {
            let mut list = self.list.write().unwrap();
            list.push(addr);
            (list.len() - 1) as u32
        };
        map.insert(id.clone(), idx);
        idx
    }

    /// Address of the immortal `Arc<DeviceId>` for this index — safe to
    /// `Arc::clone(&*(ptr as *const Arc<DeviceId>))` while the registry lives.
    pub fn stable_ptr(&self, idx: u32) -> usize {
        self.list.read().unwrap()[idx as usize]
    }

    /// Registry entry by index (append-only list — never shrinks).
    pub fn get(&self, idx: u32) -> Option<Arc<DeviceId>> {
        let addr = *self.list.read().unwrap().get(idx as usize)?;
        // SAFETY: addr is a leaked Box<Arc<DeviceId>> created by intern()
        Some(unsafe { (*(addr as *const Arc<DeviceId>)).clone() })
    }

    pub fn len(&self) -> usize {
        self.list.read().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Default for DeviceRegistry {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Device table (from Control::SyncDevices)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct DeviceEntry {
    pub id: Arc<DeviceId>,
    pub name: String,
    pub kind: DeviceKind,
}

/// Synced devices indexed for raw-input path resolution (design §7.2 step 4).
/// Raw-input paths are lowercased before lookup; SetupAPI-vs-raw-input case
/// and the `\kbd` suffix are normalized.
#[derive(Default)]
pub struct DeviceTable {
    by_path: HashMap<String, DeviceEntry>,
    by_vp: HashMap<(u16, u16), Vec<DeviceEntry>>,
}

impl DeviceTable {
    pub fn from_devices(devices: &[Device]) -> Self {
        let mut t = Self::default();
        for d in devices {
            let entry = DeviceEntry {
                id: Arc::new(d.id.clone()),
                name: d.name.clone(),
                kind: d.kind,
            };
            for ifc in &d.interfaces {
                t.by_path
                    .entry(ifc.path.to_lowercase())
                    .or_insert_with(|| entry.clone());
            }
            t.by_vp
                .entry((d.pid, vid_of(d)))
                .or_default()
                .push(entry);
        }
        t
    }

    pub fn by_path(&self, path_lower: &str) -> Option<&DeviceEntry> {
        self.by_path.get(path_lower).or_else(|| {
            // keyboard-class interface paths may carry a trailing `\kbd`
            let stripped = path_lower.strip_suffix("\\kbd")?;
            self.by_path.get(stripped)
        })
    }

    /// VID/PID fallback (single physical device per PID is the validated case,
    /// design §3).
    pub fn by_vid_pid(&self, vid: u16, pid: u16) -> Option<&DeviceEntry> {
        self.by_vp.get(&(pid, vid)).and_then(|v| v.first())
    }

    pub fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }
}

fn vid_of(d: &Device) -> u16 {
    // Device carries pid explicitly; vid rides the first interface (rsyn-core
    // contract has one VID per physical device).
    d.interfaces.first().map(|i| i.vid).unwrap_or(rsyn_core::device::RAZER_VID)
}

// ---------------------------------------------------------------------------
// Path parsing (raw-input `RIDI_DEVICENAME` / dbcc_name)
// ---------------------------------------------------------------------------

/// Parse `\\?\hid#vid_1532&pid_0067&mi_02#…` → (vid, pid). Case-insensitive;
/// `None` for virtual devices (`\\?\Microsoft Keyboard RID\0` etc.).
pub fn parse_vid_pid(path: &str) -> (Option<u16>, Option<u16>) {
    let lower = path.to_lowercase();
    let vid = find_hex_after(&lower, "vid_");
    let pid = find_hex_after(&lower, "pid_");
    (vid, pid)
}

fn find_hex_after(s: &str, marker: &str) -> Option<u16> {
    let idx = s.find(marker)?;
    let hex = s.get(idx + marker.len()..idx + marker.len() + 4)?;
    u16::from_str_radix(hex, 16).ok()
}

/// Parse the MI_xx interface number from a HID path.
pub fn parse_mi(path: &str) -> Option<u8> {
    let lower = path.to_lowercase();
    let idx = lower.find("&mi_")?;
    let hex = lower.get(idx + 4..idx + 6)?;
    u8::from_str_radix(hex, 16).ok()
}

// ---------------------------------------------------------------------------
// Mapping table build (Control::SetMappings → snapshot)
// ---------------------------------------------------------------------------

/// Global-rule device sentinel: `SetMappings { device: DeviceId(""), … }` (or
/// `"*"`) puts rules into `RuleSet.any` — they apply to any device including
/// unattributed ones (design §6 RuleSet.any; the contract's Control enum has
/// no dedicated global channel — see report "global rules sentinel").
pub fn is_global_device(id: &DeviceId) -> bool {
    let s = id.0.trim();
    s.is_empty() || s == "*"
}

/// Build a fresh snapshot from the accumulated per-device rules.
/// Unmappable trigger codes are reported (not silently dropped).
pub fn build_table(
    rules: &HashMap<DeviceId, Vec<MappingRule>>,
    registry: &DeviceRegistry,
    suspended: bool,
    problems: &mut Vec<String>,
) -> MappingTable {
    let mut table = MappingTable {
        suspended,
        keys: HashMap::new(),
        mouse: HashMap::new(),
    };
    for (device, dev_rules) in rules {
        let global = is_global_device(device);
        let dev_idx = if global { None } else { Some(registry.intern(device)) };
        for rule in dev_rules {
            let trig = match &rule.trigger {
                rsyn_core::config::Trigger::Key { code } => {
                    match crate::keys_map::keycode_to_keyid(*code) {
                        Some(k) => TriggerId::Key(k),
                        None => {
                            problems.push(format!(
                                "trigger KeyCode 0x{code:04X} has no Windows Set-1 scancode; rule dropped"
                            ));
                            continue;
                        }
                    }
                }
                rsyn_core::config::Trigger::Mouse { button } => {
                    TriggerId::Mouse(crate::engine::MouseId::from_button(*button))
                }
            };
            // unmappable *actions* also degrade to pass-through at decide()
            // time; report the notable ones once here.
            if let rsyn_core::config::Action::Key { code } = &rule.action {
                if crate::keys_map::keycode_to_replacement(*code).is_none() {
                    problems.push(format!(
                        "action KeyCode 0x{code:04X} cannot be injected; rule passes through natively"
                    ));
                }
            }
            let rs = match trig {
                TriggerId::Key(k) => table.keys.entry(k).or_default(),
                TriggerId::Mouse(m) => table.mouse.entry(m).or_default(),
            };
            if let Some(idx) = dev_idx {
                rs.devices.insert(idx, rule.action.clone());
            } else {
                rs.any = Some(rule.action.clone());
            }
        }
    }
    table
}

// ---------------------------------------------------------------------------
// Stuck-key latch (design §1 #11, §11.7)
// ---------------------------------------------------------------------------

/// trigger → replacement we injected and are holding. Two writers exist
/// (hook decisions + dispatcher release-all); the hook uses `try_lock` with
/// pass-through on contention per design §5.3.
pub type LatchMap = HashMap<TriggerId, TriggerId>;

/// Release injections for one latched replacement. Wheel/tilt replacements
/// have no Up phase — nothing to inject.
pub fn replacement_release(repl: TriggerId) -> Option<(bool, rsyn_core::config::MouseButton, i16)> {
    match repl {
        TriggerId::Key(_) => None, // injected via inject::send_keycode path
        TriggerId::Mouse(m) => match m {
            crate::engine::MouseId::Wheel(n) => Some((false, MouseButton::WheelUp, n)),
            crate::engine::MouseId::Tilt(n) => Some((false, MouseButton::TiltLeft, n)),
            other => Some((true, other.to_button(), 0)),
        },
    }
}

// ---------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------

/// Everything the engine threads share. The hook thread only touches the
/// `ArcSwap` snapshot, `attrib` (lock-free), and `latch` (`try_lock`).
pub struct Shared {
    pub table: ArcSwap<MappingTable>,
    pub devices: ArcSwap<DeviceTable>,
    pub registry: DeviceRegistry,
    pub latch: Mutex<LatchMap>,
    pub attrib: crate::attrib::AttribCache,

    /// Hook-stamped QPC µs of the last swallowed heartbeat ping (§8.5).
    pub last_ping_us: AtomicU64,
    /// Last ping SendInput attempt succeeded (non-zero return) — if false the
    /// watchdog treats heartbeat staleness as inconclusive (§11.6).
    pub ping_ok: AtomicBool,
    /// Playback cancellation between frames (Suspend(true) / Shutdown).
    pub playback_cancel: AtomicBool,
    /// Recorder armed — hook forwards physical events while set (§9).
    /// Owned by the executor thread.
    pub recording: AtomicBool,
    /// Hook thread id for ReArm / stop posting (0 = not running).
    pub hook_tid: AtomicU64,
    /// Engine-wide stop (dispatcher Drop path).
    pub stop: AtomicBool,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            table: ArcSwap::from_pointee(MappingTable::default()),
            devices: ArcSwap::from_pointee(DeviceTable::default()),
            registry: DeviceRegistry::new(),
            latch: Mutex::new(LatchMap::new()),
            attrib: crate::attrib::AttribCache::new(),
            last_ping_us: AtomicU64::new(0),
            ping_ok: AtomicBool::new(false),
            playback_cancel: AtomicBool::new(false),
            recording: AtomicBool::new(false),
            hook_tid: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        }
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// LRU for hDevice handles (design §7.2 step 4)
// ---------------------------------------------------------------------------

pub struct HandleLru<V> {
    map: HashMap<u64, V>,
    order: VecDeque<u64>,
    cap: usize,
}

impl<V> HandleLru<V> {
    pub fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            cap,
        }
    }

    pub fn get(&self, handle: u64) -> Option<&V> {
        self.map.get(&handle)
    }

    pub fn contains(&self, handle: u64) -> bool {
        self.map.contains_key(&handle)
    }

    pub fn insert(&mut self, handle: u64, value: V) {
        if !self.map.contains_key(&handle) {
            if self.map.len() >= self.cap {
                // evict oldest
                if let Some(oldest) = self.order.pop_front() {
                    self.map.remove(&oldest);
                }
            }
            self.order.push_back(handle);
        }
        self.map.insert(handle, value);
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::MouseId;
    use rsyn_core::config::{Action, Trigger};
    use rsyn_core::keys;

    #[test]
    fn registry_intern_stable_and_append_only() {
        let reg = DeviceRegistry::new();
        let a = reg.intern(&DeviceId("A".into()));
        let b = reg.intern(&DeviceId("B".into()));
        assert_ne!(a, b);
        assert_eq!(reg.intern(&DeviceId("A".into())), a);
        assert_eq!(reg.get(a).unwrap().0, "A");
        assert_eq!(reg.get(b).unwrap().0, "B");
        assert_eq!(reg.len(), 2);
    }

    #[test]
    fn parse_vid_pid_mi() {
        let (vid, pid) = parse_vid_pid(
            r"\\?\hid#vid_1532&pid_026c&mi_02#b&df0cddb&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
        );
        assert_eq!((vid, pid), (Some(0x1532), Some(0x026C)));
        assert_eq!(parse_mi(r"\\?\hid#vid_1532&pid_0067&mi_01&col01#x#{g}"), Some(1));
        assert_eq!(
            parse_vid_pid(r"\\?\Microsoft Keyboard RID\0"),
            (None, None)
        );
    }

    #[test]
    fn device_table_lookup() {
        let dev = Device {
            id: DeviceId(r"USB\VID_1532&PID_0067\00000000001A".into()),
            name: "Razer Naga Trinity".into(),
            kind: DeviceKind::Mouse,
            pid: 0x0067,
            interfaces: vec![rsyn_core::device::HidInterface {
                path: r"\\?\hid#vid_1532&pid_0067&mi_00#b&4cff018&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}".into(),
                vid: 0x1532,
                pid: 0x0067,
                mi: 0,
                usage_page: 1,
                usage: 2,
                product: None,
                write_access: false,
            }],
        };
        let t = DeviceTable::from_devices(&[dev]);
        // raw-input reports lowercase
        let e = t
            .by_path(r"\\?\hid#vid_1532&pid_0067&mi_00#b&4cff018&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}")
            .unwrap();
        assert_eq!(e.name, "Razer Naga Trinity");
        let e2 = t.by_vid_pid(0x1532, 0x0067).unwrap();
        assert_eq!(e2.id.0, r"USB\VID_1532&PID_0067\00000000001A");
        assert!(t.by_vid_pid(0x9999, 1).is_none());
    }

    #[test]
    fn kbd_suffix_normalization() {
        let dev = Device {
            id: DeviceId(r"USB\VID_1532&PID_026C\1".into()),
            name: "Huntsman".into(),
            kind: DeviceKind::Keyboard,
            pid: 0x026C,
            interfaces: vec![rsyn_core::device::HidInterface {
                path: r"\\?\hid#vid_1532&pid_026c&mi_00#b&1a047f58&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}".into(),
                vid: 0x1532,
                pid: 0x026C,
                mi: 0,
                usage_page: 1,
                usage: 6,
                product: None,
                write_access: false,
            }],
        };
        let t = DeviceTable::from_devices(&[dev]);
        // with the \kbd suffix raw input may append
        assert!(t
            .by_path(r"\\?\hid#vid_1532&pid_026c&mi_00#b&1a047f58&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}\kbd")
            .is_some());
    }

    #[test]
    fn build_table_device_and_global_rules() {
        let reg = DeviceRegistry::new();
        let naga = DeviceId(r"USB\VID_1532&PID_0067\00000000001A".into());
        let mut rules = HashMap::new();
        rules.insert(
            naga.clone(),
            vec![MappingRule {
                trigger: Trigger::Mouse { button: MouseButton::X1 },
                action: Action::Key { code: keys::KEY_Q },
            }],
        );
        rules.insert(
            DeviceId("".into()),
            vec![MappingRule {
                trigger: Trigger::Key { code: keys::KEY_F13 },
                action: Action::Disabled,
            }],
        );
        let mut problems = Vec::new();
        let t = build_table(&rules, &reg, false, &mut problems);
        assert!(problems.is_empty());

        let idx = reg.intern(&naga);
        let rs = t.mouse.get(&MouseId::X(1)).unwrap();
        assert!(rs.any.is_none());
        assert!(rs.devices.contains_key(&idx));

        let f13 = crate::keys_map::keycode_to_keyid(keys::KEY_F13).unwrap();
        let rs = t.keys.get(&f13).unwrap();
        assert!(rs.any.is_some());
        assert!(rs.devices.is_empty());
    }

    #[test]
    fn build_table_reports_unmappable() {
        let reg = DeviceRegistry::new();
        let mut rules = HashMap::new();
        rules.insert(
            DeviceId("".into()),
            vec![MappingRule {
                // KP_EQUAL (0x67) has no Set-1 scancode
                trigger: Trigger::Key { code: keys::KEY_KP_EQUAL },
                action: Action::Disabled,
            }],
        );
        let mut problems = Vec::new();
        let t = build_table(&rules, &reg, false, &mut problems);
        assert_eq!(problems.len(), 1);
        assert!(t.keys.is_empty());
    }

    #[test]
    fn lru_eviction() {
        let mut lru = HandleLru::new(2);
        lru.insert(1, "a");
        lru.insert(2, "b");
        lru.insert(3, "c");
        assert!(lru.get(1).is_none());
        assert!(lru.get(2).is_some());
        assert!(lru.get(3).is_some());
        lru.clear();
        assert!(lru.is_empty());
    }

    #[test]
    fn global_device_sentinels() {
        assert!(is_global_device(&DeviceId("".into())));
        assert!(is_global_device(&DeviceId("*".into())));
        assert!(is_global_device(&DeviceId("  ".into())));
        assert!(!is_global_device(&DeviceId("USB\\VID_1532&PID_0067\\1".into())));
    }
}
