//! Windows HID plumbing: interface enumeration, staged open-access probing,
//! parent device-instance resolution and feature-report channels.
//!
//! Enumeration/open methodology lifted from `tools/hid_probe` (windows-rs
//! 0.62, probe-verified in `docs/HID_PROBE_RESULTS.md`). Parent resolution
//! walks the ConfigManager devnode tree so interfaces of one composite USB
//! device share a canonical `DeviceId` (`USB\VID_..&PID_..\serial`).
//!
//! Channel access (docs/RAZER_PROTOCOL.md §10.2; REA findings Q2): Windows
//! denies `GENERIC_READ | GENERIC_WRITE` on mouse/keyboard top-level
//! collections but **grants `GENERIC_WRITE` alone** — [`HidChannel::open`]
//! falls back to a write-only handle on `ERROR_ACCESS_DENIED`. Feature SET
//! and GET, and the preparsed-data caps reads, all work on such handles
//! (verified live on the Naga Trinity MI_00: `live_trinity_mi00_retest`
//! read `feature_len=91` from one and the mouse answered GET_FIRMWARE
//! "v1.2" through it).
//!
//! On non-Windows targets everything degrades to graceful stubs so the crate
//! still compiles (tests of the pure layers keep running).

#![allow(unused_variables)]

/// Report-length capabilities of one top-level collection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChannelCaps {
    pub usage_page: u16,
    pub usage: u16,
    pub input_len: u16,
    pub output_len: u16,
    /// `HIDP_CAPS.FeatureReportByteLength` — includes the report-ID byte.
    /// 91 = classic Razer Chroma channel (90-byte frame + `0x00` ID), 64 =
    /// Nari family (64-byte frame with `0xFF` ID included, §8.1-§8.2).
    pub feature_len: u16,
}

/// True when the path is a Windows keyboard-exclusively-claimed collection
/// (`...\#{guid}\kbd` suffix) — those can never be opened for write access.
pub(crate) fn is_keyboard_collection_path(path: &str) -> bool {
    path.to_lowercase().ends_with("\\kbd")
}

/// Win32 `ERROR_ACCESS_DENIED` — what `CreateFileW` returns for a
/// mouse/keyboard top-level collection opened with
/// `GENERIC_READ | GENERIC_WRITE` (the read half is what Windows denies on
/// those collections; docs/RAZER_PROTOCOL.md §10.2).
#[cfg(windows)]
pub(crate) const ERROR_ACCESS_DENIED: i32 = 5;

/// Whether a failed read-write open should fall back to a write-only open
/// (docs §10.2, REA findings Q2). Only access-denied triggers the fallback:
/// "device absent" errors (FILE_NOT_FOUND, DEVICE_NOT_CONNECTED) and sharing
/// violations (another process holds the handle exclusively) would fail the
/// write-only attempt too, and are reported as-is instead.
#[cfg(windows)]
pub(crate) fn should_fallback_write_only(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(ERROR_ACCESS_DENIED)
}

// ---------------------------------------------------------------------------
// Windows implementation
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod imp {
    use std::io;
    use std::iter::once;

    use windows::core::PCWSTR;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_Device_IDW, CM_Get_Device_Interface_PropertyW, CM_Get_Parent, CM_Locate_DevNodeW,
        CM_LOCATE_DEVNODE_FLAGS, CM_LOCATE_DEVNODE_NORMAL, CR_BUFFER_SMALL, CR_SUCCESS,
        DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
        SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
    };
    use windows::Win32::Devices::Properties::{
        DEVPROPTYPE, DEVPROP_TYPE_STRING, DEVPKEY_Device_InstanceId,
    };
    use windows::Win32::Devices::HumanInterfaceDevice::{
        HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetPreparsedData,
        HidD_GetProductString, HidD_SetFeature, HidP_GetCaps, HIDP_CAPS, HIDP_STATUS_SUCCESS,
        HIDD_ATTRIBUTES, PHIDP_PREPARSED_DATA,
    };
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };

    use super::{should_fallback_write_only, ChannelCaps};
    use crate::device::ProbedInterface;

    /// Map a windows-core error to its Win32 error code (0 when unmappable).
    fn win32_code(e: &windows::core::Error) -> u32 {
        let c = e.code().0 as u32;
        c & 0xFFFF
    }

    fn io_err_last() -> io::Error {
        io::Error::last_os_error()
    }

    // -- path parsing (lifted from tools/hid_probe/src/paths.rs) -------------

    fn parse_hex_after(lower: &str, key: &str) -> Option<u16> {
        let idx = lower.find(key)?;
        let rest = &lower[idx + key.len()..];
        let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        u16::from_str_radix(&hex, 16).ok()
    }

    fn parse_vid_pid(path: &str) -> (Option<u16>, Option<u16>) {
        let lower = path.to_lowercase();
        (parse_hex_after(&lower, "vid_"), parse_hex_after(&lower, "pid_"))
    }

    fn parse_mi(path: &str) -> Option<u8> {
        let lower = path.to_lowercase();
        let idx = lower.find("mi_")?;
        u8::from_str_radix(lower.get(idx + 3..idx + 5)?, 16).ok()
    }

    fn parse_col(path: &str) -> Option<u8> {
        let lower = path.to_lowercase();
        let idx = lower.find("&col")?;
        let rest = &lower[idx + 4..];
        let tag: String = rest.chars().take_while(|c| c.is_ascii_digit()).take(2).collect();
        if tag.is_empty() { None } else { u8::from_str_radix(&tag, 10).ok() }
    }

    // -- enumeration (lifted from tools/hid_probe/src/enumerate.rs) ----------

    /// Every present HID device interface path on the system.
    pub(crate) fn enumerate_hid_interface_paths() -> io::Result<Vec<String>> {
        unsafe {
            let hdev = SetupDiGetClassDevsW(
                Some(&windows::Win32::Devices::HumanInterfaceDevice::GUID_DEVINTERFACE_HID),
                PCWSTR::null(),
                None,
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
            .map_err(|e| io::Error::from_raw_os_error(win32_code(&e) as i32))?;

            let mut paths = Vec::new();
            let mut index: u32 = 0;
            loop {
                let mut ifc = SP_DEVICE_INTERFACE_DATA::default();
                ifc.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;

                match SetupDiEnumDeviceInterfaces(
                    hdev,
                    None,
                    &windows::Win32::Devices::HumanInterfaceDevice::GUID_DEVINTERFACE_HID,
                    index,
                    &mut ifc,
                ) {
                    Ok(()) => {
                        // First call with a null buffer: learn the required size.
                        let mut required: u32 = 0;
                        let _ = SetupDiGetDeviceInterfaceDetailW(
                            hdev,
                            &ifc,
                            None,
                            0,
                            Some(&mut required),
                            None,
                        );
                        if required > 0 {
                            let mut buf = vec![0u8; required as usize];
                            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
                            // cbSize must be the size of the fixed part of the
                            // struct (8 bytes on x64); the path follows it.
                            (*detail).cbSize =
                                std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
                            if SetupDiGetDeviceInterfaceDetailW(
                                hdev,
                                &ifc,
                                Some(detail),
                                required,
                                None,
                                None,
                            )
                            .is_ok()
                            {
                                // DevicePath starts right after the cbSize DWORD.
                                let path_ptr = (buf.as_ptr() as *const u16).add(2);
                                let mut len = 0usize;
                                while *path_ptr.add(len) != 0 {
                                    len += 1;
                                }
                                paths.push(String::from_utf16_lossy(
                                    std::slice::from_raw_parts(path_ptr, len),
                                ));
                            }
                        }
                    }
                    Err(e) => {
                        let code = win32_code(&e);
                        // 258 = ERROR_NO_MORE_ITEMS; 259 = ERROR_NO_MORE_DATA
                        // (also observed as end marker on recent builds).
                        if code == 258 || code == 259 || !paths.is_empty() {
                            break;
                        }
                        SetupDiDestroyDeviceInfoList(hdev).ok();
                        return Err(io::Error::from_raw_os_error(code as i32));
                    }
                }
                index += 1;
            }

            SetupDiDestroyDeviceInfoList(hdev).ok();
            Ok(paths)
        }
    }

    // -- open + caps ---------------------------------------------------------

    /// Open one device path with the given desired access; sharing read+write.
    fn open_with(path_wide: &[u16], desired_access: u32) -> Result<HANDLE, io::Error> {
        unsafe {
            CreateFileW(
                PCWSTR(path_wide.as_ptr()),
                desired_access,
                FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0),
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
            .map_err(|e| io::Error::from_raw_os_error(win32_code(&e) as i32))
        }
    }

    /// Usage page/usage and report lengths from the preparsed data.
    ///
    /// # Safety
    /// `handle` must be a valid open HID handle.
    unsafe fn read_caps(handle: HANDLE) -> io::Result<ChannelCaps> {
        unsafe {
            let mut preparsed = PHIDP_PREPARSED_DATA(0);
            if !HidD_GetPreparsedData(handle, &mut preparsed) || preparsed.0 == 0 {
                return Err(io_err_last());
            }
            let mut caps = HIDP_CAPS::default();
            let ok = HidP_GetCaps(preparsed, &mut caps) == HIDP_STATUS_SUCCESS;
            let _ = HidD_FreePreparsedData(preparsed);
            if !ok {
                return Err(io_err_last());
            }
            Ok(ChannelCaps {
                usage_page: caps.UsagePage,
                usage: caps.Usage,
                input_len: caps.InputReportByteLength,
                output_len: caps.OutputReportByteLength,
                feature_len: caps.FeatureReportByteLength,
            })
        }
    }

    // -- per-interface probe -------------------------------------------------

    /// Staged open-access probe of one interface (probe methodology):
    /// RW → write=true; W-only → write=true (Windows denies the read half on
    /// mouse/keyboard top-level collections but grants `GENERIC_WRITE`
    /// alone, which is all `HidD_SetFeature` needs — docs §10.2, the probe
    /// tool's original RW→R→zero ladder missed this and mislabeled Trinity
    /// MI_00 as QUERY_ONLY); R → false; else zero-access (metadata only).
    /// No feature reports are read — enumeration stays pure metadata.
    pub(crate) fn probe_interface(path: &str) -> Option<ProbedInterface> {
        let (mut vid, mut pid) = parse_vid_pid(path);
        let mi = parse_mi(path).unwrap_or(0);
        let col = parse_col(path);
        let path_wide: Vec<u16> = path.encode_utf16().chain(once(0)).collect();

        const ATTEMPTS: [(u32, bool); 4] = [
            (GENERIC_READ.0 | GENERIC_WRITE.0, true),
            (GENERIC_WRITE.0, true),
            (GENERIC_READ.0, false),
            (0, false),
        ];

        let mut handle = HANDLE::default();
        let mut write_access = false;
        for &(desired, can_write) in &ATTEMPTS {
            match open_with(&path_wide, desired) {
                Ok(h) => {
                    handle = h;
                    write_access = can_write;
                    break;
                }
                Err(_) => continue,
            }
        }

        let mut caps = ChannelCaps::default();
        let mut product: Option<String> = None;

        if !handle.is_invalid() {
            unsafe {
                if vid.is_none() || pid.is_none() {
                    let mut attrs = HIDD_ATTRIBUTES::default();
                    attrs.Size = std::mem::size_of::<HIDD_ATTRIBUTES>() as u32;
                    if HidD_GetAttributes(handle, &mut attrs) {
                        vid = Some(attrs.VendorID);
                        pid = Some(attrs.ProductID);
                    }
                }
                if let Ok(c) = read_caps(handle) {
                    caps = c;
                }
                let mut wbuf = [0u16; 520];
                if HidD_GetProductString(handle, wbuf.as_mut_ptr().cast(), (wbuf.len() * 2) as u32)
                {
                    let len = wbuf.iter().position(|&c| c == 0).unwrap_or(wbuf.len());
                    let s = String::from_utf16_lossy(&wbuf[..len]);
                    if !s.is_empty() {
                        product = Some(s);
                    }
                }
                let _ = CloseHandle(handle);
            }
        }

        Some(ProbedInterface {
            path: path.to_string(),
            vid: vid.unwrap_or(0),
            pid: pid.unwrap_or(0),
            mi,
            col,
            usage_page: caps.usage_page,
            usage: caps.usage,
            product,
            write_access,
            parent_id: parent_device_instance_id(path),
        })
    }

    /// Probe every present HID interface. Robust against misbehaving devices:
    /// per-interface panics are contained and failures are skipped.
    pub(crate) fn probe_all_interfaces() -> Vec<ProbedInterface> {
        let paths = match enumerate_hid_interface_paths() {
            Ok(p) => p,
            Err(_) => return Vec::new(),
        };
        let mut out = Vec::with_capacity(paths.len());
        for path in paths {
            let probed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                probe_interface(&path)
            }))
            .ok()
            .flatten();
            if let Some(p) = probed {
                out.push(p);
            }
        }
        out
    }

    // -- parent device instance (ConfigManager walk) --------------------------

    fn device_instance_id(devinst: u32) -> Option<String> {
        // MAX_DEVICE_ID_LEN is 200 on Windows; 260 gives comfortable headroom.
        let mut buf = [0u16; 260];
        unsafe {
            let cr = CM_Get_Device_IDW(devinst, &mut buf, 0);
            if cr != CR_SUCCESS {
                return None;
            }
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    /// Resolve the parent (physical device) instance id of an HID interface
    /// path, e.g. `USB\VID_1532&PID_026C\00000000001A`.
    ///
    /// Walks up from the HID devnode until the first `USB\...` ancestor
    /// without an `&MI_` segment (the composite device). On non-USB buses
    /// (Bluetooth etc.) the first non-HID ancestor is used as a stable
    /// grouping key instead. Returns `None` when the ConfigManager cannot
    /// resolve the path (caller falls back to VID:PID grouping).
    pub(crate) fn parent_device_instance_id(interface_path: &str) -> Option<String> {
        let wide: Vec<u16> = interface_path.encode_utf16().chain(once(0)).collect();
        unsafe {
            // 1) Instance id of the HID devnode behind this interface path.
            let mut ptype = DEVPROPTYPE(0);
            let mut size: u32 = 0;
            let cr = CM_Get_Device_Interface_PropertyW(
                PCWSTR(wide.as_ptr()),
                &DEVPKEY_Device_InstanceId,
                &mut ptype,
                None,
                &mut size,
                0,
            );
            // First (size-query) call returns CR_BUFFER_SMALL with the
            // required size — that is the expected outcome, not a failure.
            if cr != CR_BUFFER_SMALL || size == 0 || ptype != DEVPROP_TYPE_STRING {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            let cr = CM_Get_Device_Interface_PropertyW(
                PCWSTR(wide.as_ptr()),
                &DEVPKEY_Device_InstanceId,
                &mut ptype,
                Some(buf.as_mut_ptr()),
                &mut size,
                0,
            );
            if cr != CR_SUCCESS {
                return None;
            }
            let wlen = buf.len() / 2;
            let w16: Vec<u16> = buf
                .chunks_exact(2)
                .take(wlen)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&c| c != 0)
                .collect();
            if w16.is_empty() {
                return None;
            }
            let dev_id = String::from_utf16_lossy(&w16);

            // 2) Locate the devnode and walk up the parent chain.
            let id_wide: Vec<u16> = dev_id.encode_utf16().chain(once(0)).collect();
            let mut devinst: u32 = 0;
            if CM_Locate_DevNodeW(
                &mut devinst,
                PCWSTR(id_wide.as_ptr()),
                CM_LOCATE_DEVNODE_FLAGS(CM_LOCATE_DEVNODE_NORMAL.0),
            ) != CR_SUCCESS
            {
                return None;
            }

            let mut first_non_hid: Option<String> = None;
            for _ in 0..8 {
                let mut parent: u32 = 0;
                if CM_Get_Parent(&mut parent, devinst, 0) != CR_SUCCESS {
                    break;
                }
                devinst = parent;
                let Some(id) = device_instance_id(devinst) else { break };
                let upper = id.to_uppercase();
                if first_non_hid.is_none() && !upper.starts_with("HID\\") {
                    first_non_hid = Some(id.clone());
                }
                if upper.starts_with("USB\\") && !upper.contains("&MI_") {
                    return Some(id);
                }
            }
            first_non_hid
        }
    }

    // -- feature-report channel ----------------------------------------------

    /// An open HID interface handle for feature-report I/O.
    ///
    /// `Send` is safe: the raw HANDLE is only ever used for `HidD_*` calls,
    /// which are free-threaded and carry no COM apartment state; the handle
    /// is closed exactly once (in `Drop`).
    pub(crate) struct HidChannel {
        handle: HANDLE,
        caps: ChannelCaps,
        /// Opened with `GENERIC_WRITE` alone (docs §10.2 fallback). All the
        /// I/O paths used here work regardless — `HidD_SetFeature`,
        /// `HidD_GetFeature` and the preparsed-data caps reads were all
        /// verified live on a write-only handle (Trinity MI_00,
        /// `live_trinity_mi00_retest`) — so this is purely informational.
        write_only: bool,
    }

    unsafe impl Send for HidChannel {}

    impl HidChannel {
        /// Open one device path for feature-report I/O.
        ///
        /// Access strategy (docs/RAZER_PROTOCOL.md §10.2, verified live on
        /// the Naga Trinity MI_00 — REA findings Q2):
        ///
        /// 1. `GENERIC_READ | GENERIC_WRITE` — the normal case (Huntsman
        ///    MI_03, Nari MI_05 col03, every unrestricted collection).
        /// 2. On `ERROR_ACCESS_DENIED` — the Windows rule for mouse/keyboard
        ///    top-level collections, whose read half is blocked to user mode
        ///    — retry with `GENERIC_WRITE` alone. Feature SETs work, and so
        ///    do the read paths we use: `HidD_GetFeature` answered
        ///    GET_FIRMWARE ("v1.2") and the caps reads returned
        ///    `feature_len=91` through a write-only handle in the live
        ///    retest. No code path needs to special-case this; `write_only`
        ///    is exposed purely for diagnostics.
        pub(crate) fn open(path: &str) -> io::Result<Self> {
            let wide: Vec<u16> = path.encode_utf16().chain(once(0)).collect();
            match open_with(&wide, GENERIC_READ.0 | GENERIC_WRITE.0) {
                Ok(handle) => Self::from_handle(handle, false),
                Err(e) if should_fallback_write_only(&e) => {
                    // Write-only fallback (share read+write, like Synapse's
                    // node-rz-hid fork does). Surface its error if it also
                    // fails — the device exists but is unreachable.
                    open_with(&wide, GENERIC_WRITE.0).and_then(|h| Self::from_handle(h, true))
                }
                Err(e) => Err(e),
            }
        }

        fn from_handle(handle: HANDLE, write_only: bool) -> io::Result<Self> {
            match unsafe { read_caps(handle) } {
                Ok(caps) => Ok(Self { handle, caps, write_only }),
                Err(e) => {
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                    Err(e)
                }
            }
        }

        pub(crate) fn caps(&self) -> &ChannelCaps {
            &self.caps
        }

        /// True when the handle was opened with `GENERIC_WRITE` alone
        /// (§10.2 fallback; SET/GET feature and caps reads verified working).
        pub(crate) fn write_only(&self) -> bool {
            self.write_only
        }

        /// Raw handle (diagnostics and probe tooling; the transport itself
        /// never needs it).
        #[allow(dead_code)]
        pub(crate) fn as_handle(&self) -> HANDLE {
            self.handle
        }

        /// `HidD_SetFeature` with a caps-length-checked buffer.
        pub(crate) fn set_feature(&self, report: &[u8]) -> io::Result<()> {
            if report.len() != self.caps.feature_len as usize {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "feature report must be exactly {} bytes (caps), got {}",
                        self.caps.feature_len,
                        report.len()
                    ),
                ));
            }
            self.set_feature_raw(report)
        }

        /// Unchecked `HidD_SetFeature` — used by the Trinity experiment, which
        /// deliberately sends 91-byte frames to collections whose caps
        /// advertise no feature reports (doc §10.2 experiment 1).
        pub(crate) fn set_feature_raw(&self, report: &[u8]) -> io::Result<()> {
            let ok = unsafe {
                HidD_SetFeature(self.handle, report.as_ptr().cast_mut().cast(), report.len() as u32)
            };
            if ok { Ok(()) } else { Err(io_err_last()) }
        }

        /// `HidD_GetFeature` with a caps-length-checked buffer (the driver
        /// fills the report; byte 0 carries the requested report ID).
        pub(crate) fn get_feature(&self, report: &mut [u8]) -> io::Result<()> {
            if report.len() != self.caps.feature_len as usize {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "feature buffer must be exactly {} bytes (caps), got {}",
                        self.caps.feature_len,
                        report.len()
                    ),
                ));
            }
            self.get_feature_raw(report)
        }

        /// Unchecked `HidD_GetFeature` (experiment / probe use).
        pub(crate) fn get_feature_raw(&self, report: &mut [u8]) -> io::Result<()> {
            let ok =
                unsafe { HidD_GetFeature(self.handle, report.as_mut_ptr().cast(), report.len() as u32) };
            if ok { Ok(()) } else { Err(io_err_last()) }
        }
    }

    impl Drop for HidChannel {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(windows)]
pub(crate) use imp::{probe_all_interfaces, HidChannel};

// ---------------------------------------------------------------------------
// Non-Windows stubs (graceful degradation; the crate stays compilable)
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
mod imp {
    use std::io;

    use super::ChannelCaps;
    use crate::device::ProbedInterface;

    pub(crate) fn enumerate_hid_interface_paths() -> io::Result<Vec<String>> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "HID enumeration requires Windows"))
    }

    pub(crate) fn probe_all_interfaces() -> Vec<ProbedInterface> {
        Vec::new()
    }

    pub(crate) fn parent_device_instance_id(_interface_path: &str) -> Option<String> {
        None
    }

    pub struct HidChannel;

    impl HidChannel {
        pub(crate) fn open(_path: &str) -> io::Result<Self> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "HID channels require Windows"))
        }
        pub(crate) fn caps(&self) -> &ChannelCaps {
            static ZERO: ChannelCaps = ChannelCaps::default();
            &ZERO
        }
        pub(crate) fn write_only(&self) -> bool {
            false
        }
        pub(crate) fn set_feature(&self, _report: &[u8]) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "HID requires Windows"))
        }
        pub(crate) fn set_feature_raw(&self, _report: &[u8]) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "HID requires Windows"))
        }
        pub(crate) fn get_feature(&self, _report: &mut [u8]) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "HID requires Windows"))
        }
        pub(crate) fn get_feature_raw(&self, _report: &mut [u8]) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "HID requires Windows"))
        }
    }
}

#[cfg(not(windows))]
pub(crate) use imp::{probe_all_interfaces, HidChannel};

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// The W-only fallback decision (docs §10.2): access-denied only.
    #[test]
    fn write_only_fallback_only_on_access_denied() {
        assert!(should_fallback_write_only(&std::io::Error::from_raw_os_error(
            ERROR_ACCESS_DENIED
        )));
        // ERROR_FILE_NOT_FOUND / ERROR_SHARING_VIOLATION / non-OS errors stay
        // fatal — a write-only retry cannot succeed for those.
        assert!(!should_fallback_write_only(&std::io::Error::from_raw_os_error(2)));
        assert!(!should_fallback_write_only(&std::io::Error::from_raw_os_error(32)));
        assert!(!should_fallback_write_only(&std::io::Error::other("not an os error")));
    }
}
