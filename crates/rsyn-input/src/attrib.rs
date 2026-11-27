//! Per-device attribution — the engine's differentiator (REMAP_ENGINE_DESIGN §7).
//!
//! Raw input carries `hDevice`; LL hooks don't. Delivery order between the
//! hook callback and `WM_INPUT` is genuinely unordered (both directions
//! measured, §12.7), so the hook decides using the **previous** raw event of
//! the same `(trigger, phase)` shape, inside a 250 ms staleness window.
//!
//! Cache: fixed-size open-addressing table of atomic slots — written by the
//! rawin thread, read by the hook thread, no locks. Writer publishes with a
//! release store of the nonzero key last; a reader seeing the key has a
//! consistent `(dev, t_us)` pair; a key of 0 is "empty/being written".
//!
//! Device values are the interned registry index (+1, so 0 = Unknown) plus a
//! raw pointer to the immortal registry `Arc<DeviceId>` entry, letting the
//! hook forward a `DeviceId` into executor jobs without locking or
//! allocating.
//!
//! A special "mouse-any" slot is refreshed by *every* mouse raw event
//! (including moves), so mouse button attribution is effectively live even
//! before a button's second event (§7.3 "mice are self-healing").

use crate::engine::{MouseId, Phase, TriggerId};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// Staleness window: "device of the most recent raw event with the same
/// (TriggerId, Phase) within the last 250 ms" (§7.2).
pub const STALENESS_US: u64 = 250_000;

const SLOTS: usize = 512;

#[derive(Debug)]
struct Slot {
    /// 0 = empty / write in progress; else nonzero trigger hash.
    key: AtomicU64,
    /// interned registry index + 1 (0 = Unknown).
    dev_idx: AtomicU32,
    /// raw pointer to the registry's immortal `Arc<DeviceId>` (0 = none).
    dev_ptr: AtomicUsize,
    /// QPC µs of the raw observation.
    t_us: AtomicU64,
}

impl Slot {
    const fn new() -> Self {
        Self {
            key: AtomicU64::new(0),
            dev_idx: AtomicU32::new(0),
            dev_ptr: AtomicUsize::new(0),
            t_us: AtomicU64::new(0),
        }
    }
}

/// What the hook gets from the cache.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CacheDev {
    Unknown,
    /// interned index and registry Arc pointer.
    Device { idx: u32, ptr: usize },
}

impl CacheDev {
    #[allow(dead_code)]
    pub fn encode(idx: u32, _ptr: usize) -> u32 {
        idx + 1
    }
    pub fn decode(raw_idx: u32, ptr: usize) -> CacheDev {
        if raw_idx == 0 {
            CacheDev::Unknown
        } else {
            CacheDev::Device {
                idx: raw_idx - 1,
                ptr,
            }
        }
    }
}

pub struct AttribCache {
    slots: Box<[Slot]>,
}

impl AttribCache {
    pub fn new() -> Self {
        Self {
            slots: (0..SLOTS).map(|_| Slot::new()).collect(),
        }
    }

    fn probe_start(hash: u64) -> usize {
        (hash as usize) % SLOTS
    }

    fn write_hash(&self, hash: u64, dev: CacheDev, t_us: u64) {
        let (idx, ptr) = match dev {
            CacheDev::Unknown => (0u32, 0usize),
            CacheDev::Device { idx, ptr } => (idx + 1, ptr),
        };
        let start = Self::probe_start(hash);
        let mut slot = &self.slots[start];
        // find an existing entry for this hash to reuse; else overwrite start
        for i in 0..8 {
            let s = &self.slots[(start + i) % SLOTS];
            if s.key.load(Ordering::Relaxed) == hash {
                slot = s;
                break;
            }
            if i == 0 {
                slot = s;
            }
        }
        // publish: invalidate → data → timestamp → key (release)
        slot.key.store(0, Ordering::Relaxed);
        slot.dev_idx.store(idx, Ordering::Relaxed);
        slot.dev_ptr.store(ptr, Ordering::Relaxed);
        slot.t_us.store(t_us, Ordering::Release);
        slot.key.store(hash, Ordering::Release);
    }

    fn read_hash(&self, hash: u64, now_us: u64) -> Option<CacheDev> {
        let start = Self::probe_start(hash);
        for i in 0..8 {
            let s = &self.slots[(start + i) % SLOTS];
            let k = s.key.load(Ordering::Acquire);
            if k == hash {
                let t = s.t_us.load(Ordering::Acquire);
                if t == 0 || now_us < t || now_us - t > STALENESS_US {
                    return Some(CacheDev::Unknown); // present but stale/empty
                }
                let idx = s.dev_idx.load(Ordering::Acquire);
                let ptr = s.dev_ptr.load(Ordering::Acquire);
                return Some(CacheDev::decode(idx, ptr));
            }
            if k == 0 {
                // empty slot: key not present (probing past it could miss
                // concurrent relocations, but the writer overwrites slot[start]
                // on miss, so entries effectively live at start or one of the
                // first 8 hashes — probing further is pointless)
                return None;
            }
        }
        None
    }

    /// Record a raw observation for a specific trigger shape.
    pub fn write(&self, trigger: TriggerId, phase: Phase, dev: CacheDev, t_us: u64) {
        self.write_hash(trigger_hash(trigger, phase), dev, t_us);
    }

    /// Record any mouse event (incl. moves) to the shared mouse-any slot.
    pub fn write_mouse_any(&self, dev: CacheDev, t_us: u64) {
        self.write_hash(MOUSE_ANY_HASH, dev, t_us);
    }

    /// Hook-side query: latest observation for this exact shape.
    pub fn latest(&self, trigger: TriggerId, phase: Phase, now_us: u64) -> CacheDev {
        self.read_hash(trigger_hash(trigger, phase), now_us)
            .unwrap_or(CacheDev::Unknown)
    }

    /// Hook-side query with mouse-any fallback (mouse buttons before their
    /// second event, §7.3).
    pub fn latest_mouse(&self, mouse: MouseId, phase: Phase, now_us: u64) -> CacheDev {
        if let Some(d) = self.read_hash(trigger_hash(TriggerId::Mouse(mouse), phase), now_us) {
            if !matches!(d, CacheDev::Unknown) {
                return d;
            }
        }
        self.read_hash(MOUSE_ANY_HASH, now_us)
            .unwrap_or(CacheDev::Unknown)
    }

    /// Test/inspection hook: raw slot presence.
    #[cfg(test)]
    pub fn peek(&self, trigger: TriggerId, phase: Phase) -> Option<(u32, usize, u64)> {
        let hash = trigger_hash(trigger, phase);
        let start = Self::probe_start(hash);
        for i in 0..8 {
            let s = &self.slots[(start + i) % SLOTS];
            if s.key.load(Ordering::Relaxed) == hash {
                return Some((
                    s.dev_idx.load(Ordering::Relaxed),
                    s.dev_ptr.load(Ordering::Relaxed),
                    s.t_us.load(Ordering::Relaxed),
                ));
            }
        }
        None
    }
}

impl Default for AttribCache {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// FNV-1a hashing of trigger shapes
// ---------------------------------------------------------------------------

pub fn fnv64(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = OFFSET;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(PRIME);
    }
    h
}

/// Stable hash of `(trigger, phase)` for the cache.
pub fn trigger_hash(trigger: TriggerId, phase: Phase) -> u64 {
    let mut buf = [0u8; 16];
    match trigger {
        TriggerId::Key(k) => {
            buf[0] = 1;
            buf[1] = k.extended as u8;
            buf[2..4].copy_from_slice(&k.make_code.to_le_bytes());
        }
        TriggerId::Mouse(m) => {
            buf[0] = 2;
            match m {
                MouseId::Left => buf[1] = 1,
                MouseId::Right => buf[1] = 2,
                MouseId::Middle => buf[1] = 3,
                MouseId::X(x) => {
                    buf[1] = 4;
                    buf[2] = x;
                }
                MouseId::Wheel(n) => {
                    buf[1] = 5;
                    buf[2..4].copy_from_slice(&n.to_le_bytes());
                }
                MouseId::Tilt(n) => {
                    buf[1] = 6;
                    buf[2..4].copy_from_slice(&n.to_le_bytes());
                }
            }
        }
    }
    buf[4] = match phase {
        Phase::Down => 0xD,
        Phase::Up => 0xE,
    };
    fnv64(&buf)
}

/// Shared slot refreshed by every mouse raw event (moves included).
/// Distinct from any `trigger_hash` output (those always hash 16 structured
/// bytes; this is a reserved sentinel hash).
const MOUSE_ANY_HASH: u64 = 0x5253_0000_0000_0001;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{KeyId, MouseId, Phase, TriggerId};

    fn key(sc: u16) -> TriggerId {
        TriggerId::Key(KeyId {
            make_code: sc,
            extended: false,
        })
    }

    #[test]
    fn write_read_roundtrip() {
        let c = AttribCache::new();
        let trig = key(0x67); // F13
        c.write(trig, Phase::Down, CacheDev::Device { idx: 3, ptr: 0xDEAD }, 1_000_000);
        let d = c.latest(trig, Phase::Down, 1_000_100);
        assert_eq!(d, CacheDev::Device { idx: 3, ptr: 0xDEAD });
    }

    #[test]
    fn phases_are_separate_slots() {
        let c = AttribCache::new();
        let trig = key(0x67);
        c.write(trig, Phase::Down, CacheDev::Device { idx: 3, ptr: 0 }, 1_000_000);
        assert_eq!(c.latest(trig, Phase::Up, 1_000_100), CacheDev::Unknown);
        c.write(trig, Phase::Up, CacheDev::Device { idx: 5, ptr: 0 }, 1_000_200);
        assert_eq!(c.latest(trig, Phase::Down, 1_000_300), CacheDev::Device { idx: 3, ptr: 0 });
        assert_eq!(c.latest(trig, Phase::Up, 1_000_300), CacheDev::Device { idx: 5, ptr: 0 });
    }

    #[test]
    fn staleness_window() {
        let c = AttribCache::new();
        let trig = key(0x67);
        c.write(trig, Phase::Down, CacheDev::Device { idx: 3, ptr: 0 }, 1_000_000);
        // fresh inside 250 ms
        assert_eq!(c.latest(trig, Phase::Down, 1_000_000 + 249_999), CacheDev::Device { idx: 3, ptr: 0 });
        // stale past 250 ms
        assert_eq!(c.latest(trig, Phase::Down, 1_000_000 + 250_001), CacheDev::Unknown);
    }

    #[test]
    fn unknown_writes_are_observable() {
        let c = AttribCache::new();
        let trig = key(0x01);
        c.write(trig, Phase::Down, CacheDev::Unknown, 5_000);
        // present-but-unknown and present-but-stale both read as Unknown
        assert_eq!(c.latest(trig, Phase::Down, 5_100), CacheDev::Unknown);
        assert_eq!(c.latest(trig, Phase::Down, 5_000 + STALENESS_US + 1), CacheDev::Unknown);
    }

    #[test]
    fn mouse_any_fallback() {
        let c = AttribCache::new();
        let x1 = TriggerId::Mouse(MouseId::X(1));
        // no X1 history, but mouse-any is live (moves flood it)
        c.write_mouse_any(CacheDev::Device { idx: 7, ptr: 0 }, 2_000_000);
        assert_eq!(
            c.latest_mouse(MouseId::X(1), Phase::Down, 2_000_100),
            CacheDev::Device { idx: 7, ptr: 0 }
        );
        // explicit X1 entry wins over mouse-any
        c.write(x1, Phase::Down, CacheDev::Device { idx: 9, ptr: 0 }, 2_000_200);
        assert_eq!(
            c.latest_mouse(MouseId::X(1), Phase::Down, 2_000_300),
            CacheDev::Device { idx: 9, ptr: 0 }
        );
        // stale X1 falls back to mouse-any only if mouse-any is fresher
        c.write_mouse_any(CacheDev::Device { idx: 7, ptr: 0 }, 2_000_400);
        c.write(x1, Phase::Down, CacheDev::Device { idx: 9, ptr: 0 }, 1_000_000);
        assert_eq!(
            c.latest_mouse(MouseId::X(1), Phase::Down, 2_000_500),
            CacheDev::Device { idx: 7, ptr: 0 }
        );
    }

    #[test]
    fn hash_separation() {
        // distinct shapes must not collide on the same slot byte pattern
        let a = trigger_hash(key(0x45), Phase::Down);
        let b = trigger_hash(
            TriggerId::Key(KeyId {
                make_code: 0x45,
                extended: true,
            }),
            Phase::Down,
        );
        assert_ne!(a, b);
        let c = trigger_hash(TriggerId::Mouse(MouseId::Left), Phase::Down);
        assert_ne!(a, c);
        assert_ne!(b, c);
    }

    #[test]
    fn concurrent_smoke() {
        // hammer writer/reader from two threads; must not deadlock or panic
        let c = std::sync::Arc::new(AttribCache::new());
        let cw = c.clone();
        let w = std::thread::spawn(move || {
            for i in 0..20_000u64 {
                cw.write(key(0x67), Phase::Down, CacheDev::Device { idx: (i % 4) as u32, ptr: 0 }, i * 100);
            }
        });
        let r = std::thread::spawn(move || {
            let mut hits = 0u32;
            for i in 0..20_000u64 {
                if let CacheDev::Device { .. } = c.latest(key(0x67), Phase::Down, i * 100 + 50) {
                    hits += 1;
                }
            }
            hits
        });
        w.join().unwrap();
        let _hits = r.join().unwrap();
    }
}
