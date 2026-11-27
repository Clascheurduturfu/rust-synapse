//! Probe data model, console output and markdown report generation.

use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

pub const RAZER_VID: u16 = 0x1532;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Access {
    FullRw,
    ReadOnly,
    QueryOnly,
    None,
}

impl Access {
    pub fn label(&self) -> &'static str {
        match self {
            Access::FullRw => "FULL_RW",
            Access::ReadOnly => "READ_ONLY",
            Access::QueryOnly => "QUERY_ONLY",
            Access::None => "CANNOT_OPEN",
        }
    }
}

#[derive(Debug, Clone)]
pub struct FeatureRead {
    pub report_id: u8,
    pub success: bool,
    pub error: Option<u32>,
    pub data: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct InterfaceProbe {
    pub path: String,
    pub mi: Option<u8>,
    pub col: Option<String>,
    pub vid: u16,
    pub pid: u16,
    pub version: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub input_len: u16,
    pub output_len: u16,
    pub feature_len: u16,
    pub n_feature_value_caps: u16,
    pub n_feature_button_caps: u16,
    pub feature_report_ids: Vec<u8>,
    pub product: String,
    pub access: Access,
    pub open_error: Option<u32>,
    pub feature_reads: Vec<FeatureRead>,
}

impl InterfaceProbe {
    pub fn interface_label(&self) -> String {
        let mi = self.mi.map_or("MI_--".to_string(), |m| format!("MI_{m:02X}"));
        match &self.col {
            Some(c) => format!("{mi} col{c}"),
            None => mi,
        }
    }

    pub fn product_display(&self) -> String {
        if self.product.is_empty() {
            "<no product string>".to_string()
        } else {
            self.product.clone()
        }
    }

    /// True if any feature GET succeeded and returned non-zero bytes.
    pub fn has_readable_feature_data(&self) -> bool {
        self.feature_reads
            .iter()
            .any(|f| f.success && f.data.as_ref().is_some_and(|d| d.iter().any(|&b| b != 0)))
    }
}

// ---------------------------------------------------------------------------
// Console output
// ---------------------------------------------------------------------------

pub fn print_blocks(probes: &[InterfaceProbe]) {
    for p in probes {
        println!("== {} ==", p.path);
        println!(
            "  interface: {}  VID:PID {:04X}:{:04X} rev 0x{:04X}",
            p.interface_label(),
            p.vid,
            p.pid,
            p.version
        );
        println!("  product: {}", p.product_display());
        println!(
            "  usage page {} ({})  usage {}",
            hex16(p.usage_page),
            usage_page_name(p.usage_page),
            hex16(p.usage)
        );
        println!(
            "  report sizes: input {}  output {}  feature {} bytes; feature caps: {} values, {} buttons",
            p.input_len, p.output_len, p.feature_len, p.n_feature_value_caps, p.n_feature_button_caps
        );
        let err_note = p
            .open_error
            .map(|e| format!(" (last attempt failed with error {e})"))
            .unwrap_or_default();
        println!("  access: {}{}", p.access.label(), err_note);
        if p.feature_len > 0 && !p.feature_report_ids.is_empty() {
            println!(
                "  feature report IDs considered: {}",
                p.feature_report_ids
                    .iter()
                    .map(|i| format!("0x{i:02X}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        for f in &p.feature_reads {
            match (&f.data, f.error) {
                (Some(d), _) => {
                    if d.iter().any(|&b| b != 0) {
                        println!("  feature GET ID 0x{:02X}: OK, non-zero:", f.report_id);
                        print!("{}", hexdump(d, 96));
                    } else {
                        println!("  feature GET ID 0x{:02X}: OK (all zeros)", f.report_id);
                    }
                }
                (None, Some(e)) => {
                    println!("  feature GET ID 0x{:02X}: failed (error {e})", f.report_id)
                }
                (None, None) => println!("  feature GET ID 0x{:02X}: failed", f.report_id),
            }
        }
        println!();
    }
}

// ---------------------------------------------------------------------------
// Markdown report
// ---------------------------------------------------------------------------

pub fn build_markdown(probes: &[InterfaceProbe], version: &str) -> String {
    let mut s = String::new();

    let razer: Vec<&InterfaceProbe> = probes.iter().filter(|p| p.vid == RAZER_VID).collect();
    let non_razer: Vec<&InterfaceProbe> = probes.iter().filter(|p| p.vid != RAZER_VID).collect();

    let _ = writeln!(s, "# HID Probe Results — Rust Synapse");
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "_Generated {} by `hid_probe` v{version} (`tools/hid_probe`) on Windows ({})._",
        utc_now(),
        std::env::consts::ARCH
    );
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "**Read-only probe.** The probe only opens devices (`CreateFileW`) and issues queries \
         (`HidD_GetAttributes`, `HidP_GetCaps`, `HidD_GetProductString`, `HidD_GetFeature`). \
         `HidD_SetFeature` / `HidD_SetOutputReport` / `WriteFile` were **never** called — \
         no data was written to any device."
    );
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "Enumeration: `SetupDiGetClassDevsW(GUID_DEVINTERFACE_HID)` + \
         `SetupDiEnumDeviceInterfaces` + `SetupDiGetDeviceInterfaceDetailW`, \
         flags `DIGCF_PRESENT | DIGCF_DEVICEINTERFACE`."
    );
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "**Totals:** {} HID interface(s) across {} distinct VID:PID device(s) — {} Razer, {} non-Razer.",
        probes.len(),
        distinct_vidpid(probes),
        razer.len(),
        non_razer.len()
    );
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "Access levels: **FULL_RW** = opened with `GENERIC_READ|GENERIC_WRITE`; \
         **READ_ONLY** = write denied (usually error 5 `ERROR_ACCESS_DENIED`); \
         **QUERY_ONLY** = only a zero-access open succeeds (attributes/caps readable, no I/O); \
         **CANNOT_OPEN** = even a zero-access open failed."
    );
    let _ = writeln!(s);

    // The three target Razer devices, in the task-defined order.
    for (pid, name) in [
        (0x026C_u16, "Huntsman V2"),
        (0x0067, "Naga Trinity"),
        (0x051A, "Nari Ultimate"),
    ] {
        let group: Vec<&InterfaceProbe> =
            razer.iter().copied().filter(|p| p.pid == pid).collect();
        let _ = writeln!(s, "## Razer {name} — VID 0x{RAZER_VID:04X}, PID 0x{pid:04X}");
        let _ = writeln!(s);
        if group.is_empty() {
            let _ = writeln!(s, "_No HID interfaces found for this device on this machine._");
        } else {
            device_table(&mut s, &group);
            let _ = writeln!(s);
            control_candidates(&mut s, &group);
        }
        let _ = writeln!(s);
    }

    // Any other Razer VID that shows up.
    let other: Vec<&InterfaceProbe> = razer
        .iter()
        .copied()
        .filter(|p| !matches!(p.pid, 0x026C | 0x0067 | 0x051A))
        .collect();
    if !other.is_empty() {
        let _ = writeln!(s, "## Other Razer interfaces (VID 0x1532, unexpected PID)");
        let _ = writeln!(s);
        device_table(&mut s, &other);
        let _ = writeln!(s);
    }

    let _ = writeln!(s, "## Non-Razer HID devices present");
    let _ = writeln!(s);
    if non_razer.is_empty() {
        let _ = writeln!(s, "_None._");
    } else {
        let _ = writeln!(s, "| VID:PID | Interface | Usage page/usage | Access | Product |");
        let _ = writeln!(s, "|---|---|---|---|---|");
        for p in &non_razer {
            let _ = writeln!(
                s,
                "| {:04X}:{:04X} | {} | {} / {} | {} | {} |",
                p.vid,
                p.pid,
                p.interface_label(),
                hex16(p.usage_page),
                hex16(p.usage),
                p.access.label(),
                p.product_display()
            );
        }
    }
    let _ = writeln!(s);

    let _ = writeln!(s, "## Appendix — method and Windows restrictions");
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "- Error 5 = `ERROR_ACCESS_DENIED`; error 32 = `ERROR_SHARING_VIOLATION`; \
         error 1 = `ERROR_INVALID_FUNCTION` (typical for a feature GET the device rejects)."
    );
    let _ = writeln!(
        s,
        "- Windows hard-blocks user-mode read/write opens of top-level collections whose \
         usage page is 0x01 (Generic Desktop) with usage 0x06 (Keyboard) or 0x02 (Mouse) \
         — that is why keyboard/mouse collections show up as QUERY_ONLY here."
    );
    let _ = writeln!(
        s,
        "- Feature GETs use buffers sized exactly `HIDP_CAPS.FeatureReportByteLength` with the \
         report ID in byte 0 (0x00 = default/no report ID). Candidate IDs come from \
         `HidP_GetValueCaps`/`HidP_GetButtonCaps` (`HidP_Feature`) plus ID 0x00."
    );
    let _ = writeln!(
        s,
        "- Control-channel candidate ranking heuristic: vendor-defined usage page (>= 0xFF00), \
         \"Control\" in the product string, 91-byte feature report (classic Razer command \
         channel size), full read/write open, readable non-zero feature reports, \
         non-collection interface, feature reports present."
    );
    let _ = writeln!(s);

    s
}

fn device_table(s: &mut String, group: &[&InterfaceProbe]) {
    let _ = writeln!(
        s,
        "| Interface | Usage page | Usage | Access | In/Out/Feature (bytes) | Feature report IDs tried | Feature GET results | Product |"
    );
    let _ = writeln!(s, "|---|---|---|---|---|---|---|---|");
    for p in group {
        let ids = if p.feature_report_ids.is_empty() {
            "—".to_string()
        } else {
            p.feature_report_ids
                .iter()
                .map(|i| format!("0x{i:02X}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let _ = writeln!(
            s,
            "| {} | {} {} | {} | {} | {} / {} / {} | {} | {} | {} |",
            p.interface_label(),
            hex16(p.usage_page),
            usage_page_name(p.usage_page),
            hex16(p.usage),
            p.access.label(),
            p.input_len,
            p.output_len,
            p.feature_len,
            ids,
            feature_get_summary(p),
            p.product_display()
        );
    }
    let _ = writeln!(s);
    let _ = writeln!(s, "Interface paths:");
    let _ = writeln!(s);
    let _ = writeln!(s, "```text");
    for p in group {
        let _ = writeln!(s, "{}", p.path);
    }
    let _ = writeln!(s, "```");
    let _ = writeln!(s);

    for p in group {
        for f in &p.feature_reads {
            if let Some(d) = &f.data {
                if d.iter().any(|&b| b != 0) {
                    let n = d.len().min(96);
                    let _ = writeln!(
                        s,
                        "Feature GET on {} with report ID 0x{:02X} returned {} bytes (first {n} shown):",
                        p.interface_label(),
                        f.report_id,
                        d.len()
                    );
                    let _ = writeln!(s);
                    let _ = writeln!(s, "```text");
                    let _ = write!(s, "{}", hexdump(d, 96));
                    let _ = writeln!(s, "```");
                    let _ = writeln!(s);
                }
            }
        }
    }
}

fn control_candidates(s: &mut String, group: &[&InterfaceProbe]) {
    let _ = writeln!(s, "### Control interface candidates");
    let _ = writeln!(s);
    let mut ranked: Vec<(u32, &InterfaceProbe, Vec<String>)> = group
        .iter()
        .map(|p| (candidate_score(p), *p, candidate_reasons(p)))
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.path.cmp(&b.1.path)));
    for (i, (score, p, reasons)) in ranked.iter().enumerate().take(3) {
        let _ = writeln!(
            s,
            "{}. **{}** (score {score}) — {} — {}",
            i + 1,
            p.interface_label(),
            p.product_display(),
            p.access.label()
        );
        if reasons.is_empty() {
            let _ = writeln!(s, "   - no strong vendor-channel indicators");
        } else {
            for r in reasons {
                let _ = writeln!(s, "   - {r}");
            }
        }
    }
    let _ = writeln!(s);
}

fn candidate_score(p: &InterfaceProbe) -> u32 {
    let mut s = 0;
    if p.usage_page >= 0xFF00 {
        s += 4;
    }
    if p.product.to_lowercase().contains("control") {
        s += 3;
    }
    if p.feature_len == 91 {
        // 90-byte payload + report ID byte = classic Razer command channel.
        s += 3;
    }
    if p.access == Access::FullRw {
        s += 2;
    }
    if p.has_readable_feature_data() {
        s += 2;
    }
    if p.col.is_none() {
        s += 1;
    }
    if p.feature_len > 1 {
        s += 1;
    }
    s
}

fn candidate_reasons(p: &InterfaceProbe) -> Vec<String> {
    let mut r = Vec::new();
    if p.usage_page >= 0xFF00 {
        r.push(format!("vendor-defined usage page {}", hex16(p.usage_page)));
    }
    if p.product.to_lowercase().contains("control") {
        r.push("product string says \"Control Device\"".to_string());
    }
    if p.feature_len == 91 {
        r.push(
            "91-byte feature report — classic Razer command channel (razer_report) size"
                .to_string(),
        );
    }
    if p.access == Access::FullRw {
        r.push("full read/write open works".to_string());
    }
    if p.has_readable_feature_data() {
        r.push("feature reports readable with non-zero data".to_string());
    } else if p.feature_len > 1 {
        let flen = p.feature_len;
        r.push(format!("feature reports exist ({flen} bytes)"));
    }
    if p.col.is_none() {
        r.push("not a keyboard/mouse sub-collection".to_string());
    }
    r
}

fn feature_get_summary(p: &InterfaceProbe) -> String {
    if p.feature_len == 0 {
        return "no feature reports (len 0)".to_string();
    }
    if p.feature_reads.is_empty() {
        return "blocked (no read access)".to_string();
    }
    let mut parts = Vec::new();
    for f in &p.feature_reads {
        match (&f.data, f.error) {
            (Some(d), _) => {
                let nonzero = d.iter().any(|&b| b != 0);
                parts.push(format!(
                    "0x{:02X}: OK {}B{}",
                    f.report_id,
                    d.len(),
                    if nonzero { " non-zero" } else { " (zeros)" }
                ));
            }
            (None, Some(e)) => parts.push(format!("0x{:02X}: err {e}", f.report_id)),
            (None, None) => parts.push(format!("0x{:02X}: err", f.report_id)),
        }
    }
    parts.join("; ")
}

// ---------------------------------------------------------------------------
// Small formatting helpers
// ---------------------------------------------------------------------------

fn hex16(v: u16) -> String {
    format!("0x{v:04X}")
}

pub fn hexdump(data: &[u8], max: usize) -> String {
    let n = data.len().min(max);
    let mut out = String::new();
    for (row, chunk) in data[..n].chunks(16).enumerate() {
        let _ = write!(out, "  {:04X}  ", row * 16);
        for b in chunk {
            let _ = write!(out, "{b:02X} ");
        }
        out.push('\n');
    }
    out
}

fn usage_page_name(page: u16) -> &'static str {
    match page {
        0x01 => "Generic Desktop",
        0x02 => "Simulation",
        0x03 => "VR",
        0x04 => "Sport",
        0x05 => "Game",
        0x08 => "Telephony",
        0x09 => "Button",
        0x0C => "Consumer",
        0x0D => "Digitizer",
        0x0F => "PID/ForceFeedback",
        0x14 => "Sensor",
        0x59 => "Lighting And Illumination",
        p if p >= 0xFF00 => "Vendor-defined",
        _ => "Reserved/other",
    }
}

fn distinct_vidpid(probes: &[InterfaceProbe]) -> usize {
    let mut v: Vec<(u16, u16)> = probes.iter().map(|p| (p.vid, p.pid)).collect();
    v.sort();
    v.dedup();
    v.len()
}

/// UTC timestamp without pulling in a date crate (Howard Hinnant's
/// civil-from-days algorithm).
fn utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
