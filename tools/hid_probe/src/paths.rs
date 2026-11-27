//! Parsing of HID device interface instance paths.
//!
//! Example:
//! `\\?\hid#vid_1532&pid_026c&mi_01&col01#7&1a2b3c4d&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}`
//!
//! Everything we parse here is redundant with the live HID queries, but it
//! lets us still group/label interfaces that could not be opened at all.

pub fn parse_vid_pid(path: &str) -> (Option<u16>, Option<u16>) {
    let lower = path.to_lowercase();
    (parse_hex_after(&lower, "vid_"), parse_hex_after(&lower, "pid_"))
}

/// USB interface number (`MI_xx` segment), if the device is composite.
pub fn parse_mi(path: &str) -> Option<u8> {
    let lower = path.to_lowercase();
    let idx = lower.find("mi_")?;
    u8::from_str_radix(lower.get(idx + 3..idx + 5)?, 16).ok()
}

/// Multi-collection keyboard/mouse suffix (`col01`, `col02`, ...), if any.
pub fn parse_col(path: &str) -> Option<String> {
    let lower = path.to_lowercase();
    let idx = lower.find("&col")?;
    let rest = &lower[idx + 4..];
    let tag: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .take(4)
        .collect();
    if tag.is_empty() {
        None
    } else {
        Some(tag)
    }
}

fn parse_hex_after(lower: &str, key: &str) -> Option<u16> {
    let idx = lower.find(key)?;
    let rest = &lower[idx + key.len()..];
    let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    u16::from_str_radix(&hex, 16).ok()
}
