//! Per-interface inspection: staged open-access test, HID attributes,
//! top-level collection caps, product string and feature report-ID discovery.
//!
//! windows-rs 0.62 note: `HidD_*` wrappers return plain `bool` (last error via
//! `GetLastError`), the preparsed-data handle is `PHIDP_PREPARSED_DATA`, and
//! `CreateFileW` returns `windows_core::Result<HANDLE>`.

use windows::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetProductString, HidD_GetPreparsedData,
    HidP_GetButtonCaps, HidP_GetCaps, HidP_GetValueCaps, HidP_Feature, HIDP_STATUS_SUCCESS,
    PHIDP_PREPARSED_DATA, HIDD_ATTRIBUTES, HIDP_BUTTON_CAPS, HIDP_CAPS, HIDP_VALUE_CAPS,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};

use crate::enumerate::win32_code;
use crate::feature;
use crate::paths;
use crate::report::{Access, InterfaceProbe};

/// Open one device path with the given desired access; sharing read+write.
/// Returns the handle or the Win32 error code of the failure.
fn open_with(path_wide: &[u16], desired_access: u32) -> Result<HANDLE, u32> {
    unsafe {
        CreateFileW(
            windows::core::PCWSTR(path_wide.as_ptr()),
            desired_access,
            FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0),
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .map_err(|e| win32_code(&e))
    }
}

/// Full read-only probe of one interface path.
pub fn probe_interface(path: &str) -> InterfaceProbe {
    let path_wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();

    // --- Staged open-access test ------------------------------------------
    // 1. GENERIC_READ|GENERIC_WRITE  -> FULL_RW
    // 2. GENERIC_READ                -> READ_ONLY
    // 3. desired access 0            -> QUERY_ONLY (metadata readable, no I/O)
    // else                           -> CANNOT_OPEN
    const ATTEMPTS: [(u32, Access); 3] = [
        (GENERIC_READ.0 | GENERIC_WRITE.0, Access::FullRw),
        (GENERIC_READ.0, Access::ReadOnly),
        (0, Access::QueryOnly),
    ];

    let mut handle = HANDLE::default();
    let mut access = Access::None;
    let mut open_error: Option<u32> = None;
    for &(desired, level) in &ATTEMPTS {
        match open_with(&path_wide, desired) {
            Ok(h) => {
                handle = h;
                access = level;
                break;
            }
            Err(code) => open_error = Some(code),
        }
    }

    // --- Info gathering ----------------------------------------------------
    let (mut vid, mut pid) = paths::parse_vid_pid(path);
    let mut version: u16 = 0;
    let mut usage_page: u16 = 0;
    let mut usage: u16 = 0;
    let mut input_len: u16 = 0;
    let mut output_len: u16 = 0;
    let mut feature_len: u16 = 0;
    let mut n_value_caps: u16 = 0;
    let mut n_button_caps: u16 = 0;
    let mut feature_report_ids: Vec<u8> = Vec::new();
    let mut product = String::new();

    if !handle.is_invalid() {
        unsafe {
            let mut attrs = HIDD_ATTRIBUTES::default();
            attrs.Size = std::mem::size_of::<HIDD_ATTRIBUTES>() as u32;
            if HidD_GetAttributes(handle, &mut attrs) {
                vid = Some(attrs.VendorID);
                pid = Some(attrs.ProductID);
                version = attrs.VersionNumber;
            }

            let mut preparsed = PHIDP_PREPARSED_DATA(0);
            if HidD_GetPreparsedData(handle, &mut preparsed) && preparsed.0 != 0 {
                let mut caps = HIDP_CAPS::default();
                if HidP_GetCaps(preparsed, &mut caps) == HIDP_STATUS_SUCCESS {
                    usage_page = caps.UsagePage;
                    usage = caps.Usage;
                    input_len = caps.InputReportByteLength;
                    output_len = caps.OutputReportByteLength;
                    feature_len = caps.FeatureReportByteLength;
                    n_value_caps = caps.NumberFeatureValueCaps;
                    n_button_caps = caps.NumberFeatureButtonCaps;
                    feature_report_ids = collect_feature_report_ids(preparsed, &caps);
                }
                let _ = HidD_FreePreparsedData(preparsed);
            }

            let mut wbuf = [0u16; 520];
            if HidD_GetProductString(
                handle,
                wbuf.as_mut_ptr().cast(),
                (wbuf.len() * 2) as u32,
            ) {
                let len = wbuf.iter().position(|&c| c == 0).unwrap_or(wbuf.len());
                product = String::from_utf16_lossy(&wbuf[..len]);
            }
        }
    }

    // --- Read-only feature report attempts (HidD_GetFeature only!) ---------
    let can_read = matches!(access, Access::FullRw | Access::ReadOnly);
    let feature_reads = if can_read && feature_len > 0 {
        feature::read_feature_reports(handle, feature_len, &feature_report_ids)
    } else {
        Vec::new()
    };

    if !handle.is_invalid() {
        unsafe {
            let _ = CloseHandle(handle);
        }
    }

    InterfaceProbe {
        path: path.to_string(),
        mi: paths::parse_mi(path),
        col: paths::parse_col(path),
        vid: vid.unwrap_or(0),
        pid: pid.unwrap_or(0),
        version,
        usage_page,
        usage,
        input_len,
        output_len,
        feature_len,
        n_feature_value_caps: n_value_caps,
        n_feature_button_caps: n_button_caps,
        feature_report_ids,
        product,
        access,
        open_error,
        feature_reads,
    }
}

/// Feature report IDs advertised by the feature value/button caps of the
/// preparsed data, always including ID 0x00 (default / no report ID).
unsafe fn collect_feature_report_ids(preparsed: PHIDP_PREPARSED_DATA, caps: &HIDP_CAPS) -> Vec<u8> {
    let mut ids: Vec<u8> = vec![0x00];
    const MAX_CAPS: usize = 128;

    unsafe {
        let mut vc = [HIDP_VALUE_CAPS::default(); MAX_CAPS];
        let mut n = caps.NumberFeatureValueCaps.min(MAX_CAPS as u16);
        if n > 0
            && HidP_GetValueCaps(HidP_Feature, vc.as_mut_ptr(), &mut n, preparsed)
                == HIDP_STATUS_SUCCESS
        {
            for c in &vc[..n as usize] {
                if c.ReportID != 0 && !ids.contains(&c.ReportID) {
                    ids.push(c.ReportID);
                }
            }
        }

        let mut bc = [HIDP_BUTTON_CAPS::default(); MAX_CAPS];
        let mut nb = caps.NumberFeatureButtonCaps.min(MAX_CAPS as u16);
        if nb > 0
            && HidP_GetButtonCaps(HidP_Feature, bc.as_mut_ptr(), &mut nb, preparsed)
                == HIDP_STATUS_SUCCESS
        {
            for c in &bc[..nb as usize] {
                if c.ReportID != 0 && !ids.contains(&c.ReportID) {
                    ids.push(c.ReportID);
                }
            }
        }
    }
    ids
}
