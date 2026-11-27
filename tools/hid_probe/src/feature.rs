//! Read-only feature report retrieval through `HidD_GetFeature`.
//! This module never issues a write (`HidD_SetFeature` is not referenced).

use windows::Win32::Devices::HumanInterfaceDevice::HidD_GetFeature;
use windows::Win32::Foundation::HANDLE;

use crate::report::FeatureRead;

/// Attempt `HidD_GetFeature` with each report ID, using buffers sized exactly
/// `feature_len` (`HIDP_CAPS.FeatureReportByteLength`) with the report ID in
/// byte 0. `report_ids` must be non-empty (ID 0x00 at minimum).
pub fn read_feature_reports(
    handle: HANDLE,
    feature_len: u16,
    report_ids: &[u8],
) -> Vec<FeatureRead> {
    let mut results = Vec::new();
    if feature_len == 0 || report_ids.is_empty() {
        return results;
    }
    unsafe {
        for &id in report_ids {
            let mut buf = vec![0u8; feature_len as usize];
            buf[0] = id;
            if HidD_GetFeature(handle, buf.as_mut_ptr().cast(), feature_len as u32) {
                results.push(FeatureRead {
                    report_id: id,
                    success: true,
                    error: None,
                    data: Some(buf),
                });
            } else {
                let err =
                    std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
                results.push(FeatureRead {
                    report_id: id,
                    success: false,
                    error: Some(err),
                    data: None,
                });
            }
        }
    }
    results
}
