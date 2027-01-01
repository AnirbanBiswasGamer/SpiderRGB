use crate::util::{from_wide_slice, to_wide_null};
use std::ffi::c_void;
use std::mem::size_of;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature,
    HidD_GetHidGuid, HidD_GetPreparsedData, HidD_SetFeature, HidP_GetCaps,
    PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows::core::PCWSTR;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;

#[derive(Debug, Clone)]
pub struct HidDeviceInfo {
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    #[allow(dead_code)]
    pub version_number: u16,
    pub usage_page: u16,
    pub usage: u16,
    #[allow(dead_code)]
    pub input_length: u16,
    pub output_length: u16,
    pub feature_length: u16,
}

/// Pure Win32 overlapped HID device wrapper over setupapi.dll, hid.dll, and kernel32.dll.
pub struct Win32HidDevice {
    handle: HANDLE,
    io_event: HANDLE,
    io_buf: Vec<u8>,
    last_error: Option<String>,
}

unsafe impl Send for Win32HidDevice {}

impl Win32HidDevice {
    pub fn open(path: &str) -> Result<Self, String> {
        let wide = to_wide_null(path);
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .map_err(|e| format!("Failed to open HID device ({e})"))?;

        if handle == INVALID_HANDLE_VALUE || handle.is_invalid() {
            return Err("Failed to open HID device (invalid handle)".into());
        }

        let io_event = unsafe { CreateEventW(None, true, false, None) }.map_err(|e| {
            unsafe {
                let _ = CloseHandle(handle);
            }
            format!("CreateEventW failed ({e})")
        })?;

        Ok(Self {
            handle,
            io_event,
            io_buf: Vec::with_capacity(128),
            last_error: None,
        })
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn enumerate() -> Vec<HidDeviceInfo> {
        let mut results = Vec::new();
        let hid_guid = unsafe { HidD_GetHidGuid() };

        let dev_info = match unsafe {
            SetupDiGetClassDevsW(
                Some(&hid_guid),
                None,
                None,
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        } {
            Ok(h) if !h.is_invalid() => h,
            _ => return results,
        };

        let mut idx = 0u32;
        loop {
            let mut iface_data = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };

            let ok = unsafe {
                SetupDiEnumDeviceInterfaces(dev_info, None, &hid_guid, idx, &mut iface_data)
            };
            idx += 1;
            if ok.is_err() {
                break;
            }

            let mut req_size = 0u32;
            let _ = unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    dev_info,
                    &iface_data,
                    None,
                    0,
                    Some(&mut req_size),
                    None,
                )
            };
            if req_size < size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 {
                continue;
            }

            let mut buf = vec![0u8; req_size as usize];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            unsafe {
                (*detail).cbSize = if size_of::<usize>() == 8 { 8 } else { 6 };
            }

            if unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    dev_info,
                    &iface_data,
                    Some(detail),
                    req_size,
                    None,
                    None,
                )
            }
            .is_err()
            {
                continue;
            }

            // DevicePath starts at byte offset 4 in SP_DEVICE_INTERFACE_DETAIL_DATA_W
            let path_ptr = unsafe { buf.as_ptr().add(4) as *const u16 };
            let max_u16 = (req_size as usize).saturating_sub(4) / 2;
            let path_slice = unsafe { std::slice::from_raw_parts(path_ptr, max_u16) };
            let path = from_wide_slice(path_slice);
            if path.is_empty() {
                continue;
            }

            let wide_path = to_wide_null(&path);
            let h = match unsafe {
                CreateFileW(
                    PCWSTR(wide_path.as_ptr()),
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    Default::default(),
                    None,
                )
            } {
                Ok(h) if !h.is_invalid() => h,
                _ => continue,
            };

            let mut attrs = HIDD_ATTRIBUTES {
                Size: size_of::<HIDD_ATTRIBUTES>() as u32,
                ..Default::default()
            };

            let got_attrs = unsafe { HidD_GetAttributes(h, &mut attrs) };
            if got_attrs {
                let mut caps = HIDP_CAPS::default();
                let mut pp_data = PHIDP_PREPARSED_DATA::default();
                if unsafe { HidD_GetPreparsedData(h, &mut pp_data) } {
                    unsafe {
                        let _ = HidP_GetCaps(pp_data, &mut caps);
                        let _ = HidD_FreePreparsedData(pp_data);
                    }
                }

                results.push(HidDeviceInfo {
                    path,
                    vendor_id: attrs.VendorID,
                    product_id: attrs.ProductID,
                    version_number: attrs.VersionNumber,
                    usage_page: caps.UsagePage,
                    usage: caps.Usage,
                    input_length: caps.InputReportByteLength,
                    output_length: caps.OutputReportByteLength,
                    feature_length: caps.FeatureReportByteLength,
                });
            }

            unsafe {
                let _ = CloseHandle(h);
            }
        }

        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(dev_info);
        }

        results
    }

    pub fn send_feature_report(&mut self, data: &[u8]) -> bool {
        if self.handle.is_invalid() || data.is_empty() {
            self.last_error = Some("Invalid HID handle or empty feature report".into());
            return false;
        }
        let ok = unsafe {
            HidD_SetFeature(
                self.handle,
                data.as_ptr() as *const c_void,
                data.len() as u32,
            )
        };
        if ok {
            self.last_error = None;
        } else {
            let err = unsafe { GetLastError().0 };
            self.last_error = Some(format!(
                "HidD_SetFeature(0x{:02X}, {}B) failed (Win32 {err})",
                data[0],
                data.len()
            ));
        }
        ok
    }

    pub fn get_feature_report(&mut self, report_id: u8, len: usize) -> Option<Vec<u8>> {
        if self.handle.is_invalid() || len == 0 {
            self.last_error = Some("Invalid HID handle or empty feature length".into());
            return None;
        }
        let mut buf = vec![0u8; len];
        buf[0] = report_id;
        let ok = unsafe {
            HidD_GetFeature(
                self.handle,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
            )
        };
        if ok {
            self.last_error = None;
            Some(buf)
        } else {
            let err = unsafe { GetLastError().0 };
            self.last_error = Some(format!(
                "HidD_GetFeature(0x{report_id:02X}, {len}B) failed (Win32 {err})"
            ));
            None
        }
    }

    fn complete_overlapped(
        &mut self,
        op: &str,
        ov: &mut OVERLAPPED,
        res: windows::core::Result<()>,
        sync_bytes: u32,
        timeout_ms: u32,
    ) -> Option<u32> {
        if res.is_ok() {
            self.last_error = None;
            return Some(sync_bytes);
        }
        const HRESULT_IO_PENDING: i32 = 0x8007_03E5u32 as i32;
        let code = res.err().map(|e| e.code().0).unwrap_or(0);
        let gle = unsafe { GetLastError() };
        if code != HRESULT_IO_PENDING && gle != ERROR_IO_PENDING {
            self.last_error = Some(format!("{op} failed (Win32 {} / HRESULT 0x{code:08X})", gle.0));
            return None;
        }
        let wait = unsafe { WaitForSingleObject(self.io_event, timeout_ms) };
        if wait != WAIT_OBJECT_0 {
            // Drain cancelled IRP before returning so kernel never touches freed/reused buffer
            let mut drained = 0u32;
            unsafe {
                let _ = CancelIoEx(self.handle, Some(ov));
                let _ = GetOverlappedResult(self.handle, ov, &mut drained, true);
            }
            self.last_error = Some(format!("{op} timed out after {timeout_ms}ms (wait=0x{:X})", wait.0));
            return None;
        }
        let mut transferred = 0u32;
        match unsafe { GetOverlappedResult(self.handle, ov, &mut transferred, false) } {
            Ok(()) => {
                self.last_error = None;
                Some(transferred)
            }
            Err(e) => {
                self.last_error = Some(format!("{op} overlapped error (HRESULT 0x{:08X})", e.code().0));
                None
            }
        }
    }

    pub fn write(&mut self, data: &[u8], timeout_ms: u32) -> bool {
        if self.handle.is_invalid() || self.io_event.is_invalid() {
            self.last_error = Some("Invalid HID handle on write".into());
            return false;
        }
        unsafe {
            let _ = ResetEvent(self.io_event);
        }
        self.io_buf.clear();
        self.io_buf.extend_from_slice(data);
        let mut ov = OVERLAPPED {
            hEvent: self.io_event,
            ..Default::default()
        };
        let mut written = 0u32;
        let res = unsafe {
            WriteFile(
                self.handle,
                Some(&self.io_buf),
                Some(&mut written),
                Some(&mut ov),
            )
        };
        self.complete_overlapped("WriteFile", &mut ov, res, written, timeout_ms)
            .is_some()
    }

    pub fn read(&mut self, len: usize, timeout_ms: u32) -> Vec<u8> {
        if self.handle.is_invalid() || self.io_event.is_invalid() || len == 0 {
            return Vec::new();
        }
        unsafe {
            let _ = ResetEvent(self.io_event);
        }
        if self.io_buf.len() < len {
            self.io_buf.resize(len.max(128), 0);
        }
        let mut ov = OVERLAPPED {
            hEvent: self.io_event,
            ..Default::default()
        };
        let mut read_bytes = 0u32;
        let res = unsafe {
            ReadFile(
                self.handle,
                Some(&mut self.io_buf[..len]),
                Some(&mut read_bytes),
                Some(&mut ov),
            )
        };
        match self.complete_overlapped("ReadFile", &mut ov, res, read_bytes, timeout_ms) {
            Some(done) if done > 0 => self.io_buf[..done as usize].to_vec(),
            _ => Vec::new(),
        }
    }
}

impl Drop for Win32HidDevice {
    fn drop(&mut self) {
        unsafe {
            if !self.handle.is_invalid() {
                let _ = CloseHandle(self.handle);
            }
            if !self.io_event.is_invalid() {
                let _ = CloseHandle(self.io_event);
            }
        }
    }
}
