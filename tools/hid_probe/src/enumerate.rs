//! Enumeration of present HID device interfaces through the SetupAPI
//! (`SetupDiGetClassDevsW` + `SetupDiEnumDeviceInterfaces` +
//! `SetupDiGetDeviceInterfaceDetailW`).
//!
//! windows-rs 0.62 note: the SetupDI wrapper functions return
//! `windows_core::Result` and carry the Win32 last error, and
//! `GUID_DEVINTERFACE_HID` lives in `HumanInterfaceDevice`.

use std::io;

use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
};
use windows::Win32::Devices::HumanInterfaceDevice::GUID_DEVINTERFACE_HID;

/// Map a windows-core error to its Win32 error code (0 when unmappable).
pub fn win32_code(e: &windows::core::Error) -> u32 {
    let c = e.code().0 as u32;
    c & 0xFFFF
}

/// Every present HID device interface path on the system.
pub fn enumerate_hid_interfaces() -> io::Result<Vec<String>> {
    unsafe {
        let hdev = SetupDiGetClassDevsW(
            Some(&GUID_DEVINTERFACE_HID),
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

            match SetupDiEnumDeviceInterfaces(hdev, None, &GUID_DEVINTERFACE_HID, index, &mut ifc)
            {
                Ok(()) => {
                    // First call with a null buffer: learn the required size.
                    let mut required: u32 = 0;
                    let _ =
                        SetupDiGetDeviceInterfaceDetailW(hdev, &ifc, None, 0, Some(&mut required), None);
                    if required > 0 {
                        let mut buf = vec![0u8; required as usize];
                        let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
                        // cbSize must be the size of the fixed part of the struct
                        // (8 bytes on x64); the variable-length path follows it.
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
                            paths.push(String::from_utf16_lossy(std::slice::from_raw_parts(
                                path_ptr, len,
                            )));
                        }
                    }
                }
                Err(e) => {
                    let code = win32_code(&e);
                    // 258 = ERROR_NO_MORE_ITEMS (classic end of enumeration);
                    // 259 = ERROR_NO_MORE_DATA (also observed as end marker on
                    // recent Windows builds). Only fail hard when we have not
                    // collected anything yet.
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
