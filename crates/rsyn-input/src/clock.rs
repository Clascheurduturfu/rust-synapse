//! QPC-based microsecond clock shared by every engine thread.
//!
//! `std::time::Instant` uses QPC under the hood on Windows but cannot be read
//! as a raw cross-thread microsecond value, and the design doc's `InputEvent
//! .t_us` / attribution staleness windows need comparable u64 µs stamps
//! (REMAP_ENGINE_DESIGN §6, §7.4). One `QueryPerformanceFrequency` read,
//! cached process-wide.

#[cfg(windows)]
pub fn qpc_us() -> u64 {
    use std::sync::OnceLock;
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

    static FREQ: OnceLock<i64> = OnceLock::new();
    let freq = *FREQ.get_or_init(|| {
        unsafe {
            let mut f = 0i64;
            let _ = QueryPerformanceFrequency(&mut f);
            if f <= 0 { 10_000_000 } else { f }
        }
    });
    let mut c = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
    }
    ((c as u128 * 1_000_000) / (freq as u128)) as u64
}

#[cfg(not(windows))]
pub fn qpc_us() -> u64 {
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    let start = *START.get_or_init(Instant::now);
    start.elapsed().as_micros() as u64
}
