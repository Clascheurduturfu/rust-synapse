//! Zero-admin Windows USB descriptor + HID report descriptor capture.
//!
//! Mirrors `razer-usbip-emu/capture/capture_descriptors.py`:
//! - Device / Config / String / BOS descriptors via `IOCTL_USB_GET_DESCRIPTOR_FROM_NODE_CONNECTION`
//! - USB speed via `IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX`
//! - Reconstructed multi-collection HID report descriptors (`&colNN` sorted per interface) via `hidapi`

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::schema::{
    UsbProfile, decode_usb_string_descriptor, hex_encode, parse_col_index,
};

#[derive(Clone, Debug)]
pub struct DiscoveredUsbDevice {
    pub vid: u16,
    pub pid: u16,
    pub port: u32,
    pub instance_id: String,
    pub hub_path: String,
    pub product_name: Option<String>,
    pub hid_collections: usize,
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_Device_IDW, CM_Get_Parent, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
        SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA, SPDRP_ADDRESS,
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
        SetupDiGetDeviceInterfaceDetailW, SetupDiGetDeviceRegistryPropertyW,
    };
    use windows::Win32::Devices::HumanInterfaceDevice::{
        HIDP_CAPS, HidD_FreePreparsedData, HidD_GetPreparsedData, HidP_GetCaps,
    };
    use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::core::{GUID, PCWSTR};

    const GUID_DEVINTERFACE_USB_DEVICE: GUID =
        GUID::from_u128(0xA5DCBF10_6530_11D2_901F_00C04FB951ED);
    const GUID_DEVINTERFACE_USB_HUB: GUID =
        GUID::from_u128(0xF18A0E88_C30C_11D0_8815_00A0C906BED8);

    const IOCTL_USB_GET_DESCRIPTOR_FROM_NODE_CONNECTION: u32 = 0x0022_0410;
    const IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX: u32 = 0x0022_0448;
    const GENERIC_WRITE: u32 = 0x4000_0000;

    struct InterfaceEntry {
        path: String,
        devinst: u32,
        instance_id: String,
        port: u32,
    }

    fn enum_interfaces(guid: &GUID) -> Vec<InterfaceEntry> {
        let mut out = Vec::new();
        let h = match unsafe {
            SetupDiGetClassDevsW(Some(guid), None, None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE)
        } {
            Ok(h) => h,
            Err(_) => return out,
        };

        let mut i = 0u32;
        loop {
            let mut ifd = SP_DEVICE_INTERFACE_DATA {
                cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            if unsafe { SetupDiEnumDeviceInterfaces(h, None, guid, i, &mut ifd) }.is_err() {
                break;
            }
            i += 1;

            let mut needed = 0u32;
            let _ = unsafe {
                SetupDiGetDeviceInterfaceDetailW(h, &ifd, None, 0, Some(&mut needed), None)
            };
            if needed < 8 {
                continue;
            }
            let mut buf = vec![0u8; needed as usize];
            #[allow(clippy::cast_ptr_alignment)]
            unsafe {
                let detail = &mut *(buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W);
                detail.cbSize = if cfg!(target_pointer_width = "64") { 8 } else { 6 };
            }
            let mut dev = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    h,
                    &ifd,
                    Some(buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W),
                    needed,
                    None,
                    Some(&mut dev),
                )
            }
            .is_err()
            {
                continue;
            }

            let path = wide_slice_to_string(&buf[4..]);
            let mut id_buf = [0u16; 512];
            let _ = unsafe { CM_Get_Device_IDW(dev.DevInst, &mut id_buf, 0) };
            let nul = id_buf.iter().position(|&c| c == 0).unwrap_or(id_buf.len());
            let instance_id = String::from_utf16_lossy(&id_buf[..nul]);

            let mut addr = 0u32;
            let mut reg_ty = 0u32;
            let addr_bytes =
                unsafe { std::slice::from_raw_parts_mut(&mut addr as *mut u32 as *mut u8, 4) };
            let _ = unsafe {
                SetupDiGetDeviceRegistryPropertyW(
                    h,
                    &dev,
                    SPDRP_ADDRESS,
                    Some(&mut reg_ty),
                    Some(addr_bytes),
                    None,
                )
            };

            out.push(InterfaceEntry {
                path,
                devinst: dev.DevInst,
                instance_id,
                port: addr,
            });
        }

        let _ = unsafe { SetupDiDestroyDeviceInfoList(h) };
        out
    }

    fn wide_slice_to_string(bytes: &[u8]) -> String {
        let mut units = Vec::with_capacity(bytes.len() / 2);
        for chunk in bytes.chunks_exact(2) {
            let u = u16::from_le_bytes([chunk[0], chunk[1]]);
            if u == 0 {
                break;
            }
            units.push(u);
        }
        String::from_utf16_lossy(&units)
    }

    fn parse_vid_pid(instance_id: &str) -> Option<(u16, u16)> {
        let upper = instance_id.to_ascii_uppercase();
        let after_usb = upper.strip_prefix("USB\\")?;
        let vid_pos = after_usb.find("VID_")?;
        let pid_pos = after_usb.find("PID_")?;
        let vid = u16::from_str_radix(after_usb.get(vid_pos + 4..vid_pos + 8)?, 16).ok()?;
        let pid = u16::from_str_radix(after_usb.get(pid_pos + 4..pid_pos + 8)?, 16).ok()?;
        Some((vid, pid))
    }

    fn open_hub(path: &str) -> Result<HANDLE, String> {
        let wide: Vec<u16> = OsStr::new(path).encode_wide().chain(Some(0)).collect();
        let h = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .map_err(|e| format!("CreateFileW({path}): {e}"))?;
        if h == INVALID_HANDLE_VALUE {
            return Err(format!("invalid hub handle for {path}"));
        }
        Ok(h)
    }

    fn hub_get_descriptor(
        hub: HANDLE,
        port: u32,
        dtype: u8,
        index: u8,
        lang: u16,
        length: usize,
    ) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; 12 + length];
        buf[0..4].copy_from_slice(&port.to_le_bytes());
        buf[4] = 0x80; // bmRequest
        buf[5] = 0x06; // bRequest = GET_DESCRIPTOR
        let w_value = (u16::from(dtype) << 8) | u16::from(index);
        buf[6..8].copy_from_slice(&w_value.to_le_bytes());
        buf[8..10].copy_from_slice(&lang.to_le_bytes());
        buf[10..12].copy_from_slice(&(length as u16).to_le_bytes());

        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                hub,
                IOCTL_USB_GET_DESCRIPTOR_FROM_NODE_CONNECTION,
                Some(buf.as_ptr() as *const _),
                buf.len() as u32,
                Some(buf.as_mut_ptr() as *mut _),
                buf.len() as u32,
                Some(&mut returned),
                None,
            )
        };
        if ok.is_err() || (returned as usize) < 12 {
            return None;
        }
        Some(buf[12..returned as usize].to_vec())
    }

    fn hub_speed(hub: HANDLE, port: u32) -> Option<u8> {
        let mut buf = vec![0u8; 1028];
        buf[0..4].copy_from_slice(&port.to_le_bytes());
        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                hub,
                IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX,
                Some(buf.as_ptr() as *const _),
                buf.len() as u32,
                Some(buf.as_mut_ptr() as *mut _),
                buf.len() as u32,
                Some(&mut returned),
                None,
            )
        };
        if ok.is_err() || (returned as usize) <= 23 {
            return None;
        }
        // ConnectionIndex(4) + DeviceDescriptor(18) + CurrentConfigurationValue(1) + Speed(1)
        Some(buf[23])
    }

    pub fn enumerate_usb_devices(vid_filter: Option<u16>) -> Result<Vec<DiscoveredUsbDevice>, String> {
        let hubs: HashMap<u32, String> = enum_interfaces(&GUID_DEVINTERFACE_USB_HUB)
            .into_iter()
            .map(|e| (e.devinst, e.path))
            .collect();

        let api = hidapi::HidApi::new().map_err(|e| format!("HidApi init failed: {e}"))?;
        let mut hid_counts: HashMap<(u16, u16), usize> = HashMap::new();
        let mut hid_names: HashMap<(u16, u16), String> = HashMap::new();
        for info in api.device_list() {
            let key = (info.vendor_id(), info.product_id());
            *hid_counts.entry(key).or_insert(0) += 1;
            if let Some(p) = info.product_string() {
                if !p.trim().is_empty() {
                    hid_names.entry(key).or_insert_with(|| p.trim().to_string());
                }
            }
        }

        let mut list = Vec::new();
        for entry in enum_interfaces(&GUID_DEVINTERFACE_USB_DEVICE) {
            let Some((vid, pid)) = parse_vid_pid(&entry.instance_id) else {
                continue;
            };
            if let Some(filter) = vid_filter {
                if vid != filter {
                    continue;
                }
            }
            let mut parent = 0u32;
            let _ = unsafe { CM_Get_Parent(&mut parent, entry.devinst, 0) };
            let Some(hub_path) = hubs.get(&parent).cloned() else {
                continue;
            };
            list.push(DiscoveredUsbDevice {
                vid,
                pid,
                port: entry.port,
                instance_id: entry.instance_id,
                hub_path,
                product_name: hid_names.get(&(vid, pid)).cloned(),
                hid_collections: hid_counts.get(&(vid, pid)).copied().unwrap_or(0),
            });
        }
        list.sort_by_key(|d| (d.vid, d.pid, d.port));
        Ok(list)
    }

    pub fn capture_usb_profile(target: &DiscoveredUsbDevice) -> Result<(UsbProfile, Option<String>), String> {
        let hub = open_hub(&target.hub_path)?;
        let res = (|| -> Result<(UsbProfile, Option<String>), String> {
            let dev_desc = hub_get_descriptor(hub, target.port, 1, 0, 0, 18)
                .ok_or_else(|| format!("GET_DESCRIPTOR(DEVICE) failed for {}", target.instance_id))?;
            let cfg_hdr = hub_get_descriptor(hub, target.port, 2, 0, 0, 9)
                .ok_or_else(|| format!("GET_DESCRIPTOR(CONFIG header) failed for {}", target.instance_id))?;
            if cfg_hdr.len() < 4 {
                return Err("short config descriptor header".into());
            }
            let total_len = u16::from_le_bytes([cfg_hdr[2], cfg_hdr[3]]) as usize;
            let cfg = hub_get_descriptor(hub, target.port, 2, 0, 0, total_len)
                .ok_or_else(|| format!("GET_DESCRIPTOR(CONFIG {total_len}B) failed"))?;

            let langs = hub_get_descriptor(hub, target.port, 3, 0, 0, 255);
            let lang = langs
                .as_ref()
                .and_then(|l| (l.len() >= 4).then(|| u16::from_le_bytes([l[2], l[3]])))
                .unwrap_or(0x0409);

            let mut strings: BTreeMap<String, Option<String>> = BTreeMap::new();
            strings.insert("0".into(), langs.as_ref().map(|b| hex_encode(b)));

            let mut str_indices = BTreeSet::new();
            if dev_desc.len() >= 17 {
                str_indices.insert(dev_desc[14]);
                str_indices.insert(dev_desc[15]);
                str_indices.insert(dev_desc[16]);
            }
            let mut off = 0usize;
            while off < cfg.len() {
                let dlen = cfg[off] as usize;
                if dlen == 0 || off + dlen > cfg.len() {
                    break;
                }
                let dtype = cfg[off + 1];
                if dtype == 4 && dlen > 8 {
                    str_indices.insert(cfg[off + 8]);
                } else if dtype == 2 && dlen > 6 {
                    str_indices.insert(cfg[off + 6]);
                }
                off += dlen;
            }
            for idx in str_indices.into_iter().filter(|&x| x != 0) {
                if let Some(raw) = hub_get_descriptor(hub, target.port, 3, idx, lang, 255) {
                    strings.insert(idx.to_string(), Some(hex_encode(&raw)));
                }
            }

            let product_from_usb = dev_desc
                .get(15)
                .and_then(|&idx| strings.get(&idx.to_string()))
                .and_then(|opt| opt.as_deref())
                .and_then(decode_usb_string_descriptor);

            let bos = hub_get_descriptor(hub, target.port, 0x0F, 0, 0, 5).and_then(|hdr| {
                if hdr.len() >= 4 {
                    let bos_len = u16::from_le_bytes([hdr[2], hdr[3]]) as usize;
                    hub_get_descriptor(hub, target.port, 0x0F, 0, 0, bos_len)
                } else {
                    None
                }
            });

            let speed = hub_speed(hub, target.port);
            Ok((
                UsbProfile {
                    vid: target.vid,
                    pid: target.pid,
                    instance_id: target.instance_id.clone(),
                    speed,
                    device: hex_encode(&dev_desc),
                    config: hex_encode(&cfg),
                    strings,
                    bos: bos.map(|b| hex_encode(&b)),
                    hid_report_descriptors: capture_hid_report_descriptors(target.vid, target.pid)?,
                    note: "HID report descriptors reconstructed by hidapi from preparsed data; Windows-equivalent but not byte-identical for interfaces with collections Windows splits.".into(),
                },
                product_from_usb.or_else(|| target.product_name.clone()),
            ))
        })();
        let _ = unsafe { CloseHandle(hub) };
        res
    }

    fn capture_hid_report_descriptors(
        vid: u16,
        pid: u16,
    ) -> Result<BTreeMap<String, String>, String> {
        let api = hidapi::HidApi::new().map_err(|e| format!("HidApi init failed: {e}"))?;
        let mut per_mi: BTreeMap<i32, Vec<(u32, std::ffi::CString)>> = BTreeMap::new();
        for info in api.device_list() {
            if info.vendor_id() == vid && info.product_id() == pid {
                let path_str = info.path().to_string_lossy();
                let col = parse_col_index(&path_str);
                per_mi
                    .entry(info.interface_number())
                    .or_default()
                    .push((col, info.path().to_owned()));
            }
        }

        let mut reports = BTreeMap::new();
        for (mi, mut cols) in per_mi {
            cols.sort_by_key(|(col, _)| *col);
            let mut combined = Vec::new();
            for (col, path) in cols {
                match api.open_path(&path) {
                    Ok(dev) => {
                        let mut desc = [0u8; 4096];
                        match dev.get_report_descriptor(&mut desc) {
                            Ok(n) => {
                                let mut chunk = desc[..n].to_vec();
                                append_missing_const_feature(&path.to_string_lossy(), &mut chunk);
                                combined.extend_from_slice(&chunk);
                            }
                            Err(e) => eprintln!(
                                "  warning: pid {:04x} mi {} col {}: get_report_descriptor failed: {}",
                                pid, mi, col, e
                            ),
                        }
                    }
                    Err(e) => eprintln!(
                        "  warning: pid {:04x} mi {} col {}: open_path failed: {}",
                        pid, mi, col, e
                    ),
                }
            }
            reports.insert(mi.to_string(), hex_encode(&combined));
        }
        Ok(reports)
    }

    /// Older `hidapi` releases omit unnamed constant Feature padding blocks
    /// (e.g., Razer's 90-byte `Feature (Const)` `75 08 95 5a b1 03` on MI_00/MI_03).
    /// When Windows `HIDP_CAPS` reports `FeatureReportByteLength > 1` with zero feature
    /// value/button caps and `chunk` ends with `0xC0`, restore the constant Feature item.
    fn append_missing_const_feature(path: &str, chunk: &mut Vec<u8>) {
        if chunk.last() != Some(&0xC0) {
            return;
        }
        let wide: Vec<u16> = OsStr::new(path).encode_wide().chain(Some(0)).collect();
        let Ok(h) = (unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }) else {
            return;
        };
        if h == INVALID_HANDLE_VALUE {
            return;
        }
        let mut preparsed = Default::default();
        if unsafe { HidD_GetPreparsedData(h, &mut preparsed) } {
            let mut caps = HIDP_CAPS::default();
            if unsafe { HidP_GetCaps(preparsed, &mut caps) }.is_ok()
                && caps.FeatureReportByteLength > 1
                && caps.NumberFeatureButtonCaps == 0
                && caps.NumberFeatureValueCaps == 0
            {
                let payload = (caps.FeatureReportByteLength - 1) as usize;
                let insert_at = chunk.len() - 1;
                if payload <= 255 {
                    chunk.splice(
                        insert_at..insert_at,
                        [0x75, 0x08, 0x95, payload as u8, 0xB1, 0x03],
                    );
                }
            }
            let _ = unsafe { HidD_FreePreparsedData(preparsed) };
        }
        let _ = unsafe { CloseHandle(h) };
    }
}

#[cfg(not(windows))]
mod win_impl {
    use super::*;

    pub fn enumerate_usb_devices(_vid_filter: Option<u16>) -> Result<Vec<DiscoveredUsbDevice>, String> {
        Err("USB descriptor capture requires Windows".into())
    }

    pub fn capture_usb_profile(
        _target: &DiscoveredUsbDevice,
    ) -> Result<(UsbProfile, Option<String>), String> {
        Err("USB descriptor capture requires Windows".into())
    }
}

pub use win_impl::{capture_usb_profile, enumerate_usb_devices};
