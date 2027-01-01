use crate::util::to_wide_null;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeHighQualityCubic,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_GENERIC_WRITE, OPEN_EXISTING, PIPE_ACCESS_INBOUND,
    ReadFile, WriteFile,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW,
    RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    HICON, ICONINFO, MF_SEPARATOR, MF_STRING, PostMessageW, SetForegroundWindow, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_NULL,
};
use windows::core::{PCWSTR};

pub const PIPE_PATH: &str = r"\\.\pipe\SpiderRGB.ControlPipe";
const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_APPROVED_KEY_PATH: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const APP_VALUE_NAME: &str = "SpiderRGB";

pub const WM_APP_TRAY: u32 = 0x8000 + 101;
pub const WM_APP_CLI: u32 = 0x8000 + 102;

pub const TRAY_CMD_SHOW: u32 = 1001;
pub const TRAY_CMD_SPIDER: u32 = 1002;
pub const TRAY_CMD_MUSIC: u32 = 1003;
pub const TRAY_CMD_CYBER: u32 = 1004;
pub const TRAY_CMD_STEALTH: u32 = 1005;
pub const TRAY_CMD_ALL_OFF: u32 = 1006;
pub const TRAY_CMD_EXIT: u32 = 1099;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CliCommand {
    pub action: String,
    pub percent: f64,
    pub label: Option<String>,
    pub category: Option<String>,
    pub preset: Option<String>,
}

impl Default for CliCommand {
    fn default() -> Self {
        Self {
            action: "show".into(),
            percent: 0.0,
            label: None,
            category: None,
            preset: None,
        }
    }
}

impl CliCommand {
    pub fn show() -> Self {
        Self::default()
    }

    pub fn parse_args(args: &[String]) -> Option<Self> {
        if args.is_empty() {
            return None;
        }
        let mut cmd = CliCommand::default();
        let mut has_action = false;
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if a.eq_ignore_ascii_case("--progress") && i + 1 < args.len() {
                i += 1;
                if let Ok(pct) = args[i].parse::<f64>() {
                    cmd.action = "progress".into();
                    cmd.percent = pct;
                    has_action = true;
                }
            } else if a.eq_ignore_ascii_case("--progress-done") {
                cmd.action = "progress-done".into();
                cmd.percent = 100.0;
                has_action = true;
            } else if a.eq_ignore_ascii_case("--progress-off") {
                cmd.action = "progress-off".into();
                has_action = true;
            } else if a.eq_ignore_ascii_case("--label") && i + 1 < args.len() {
                i += 1;
                cmd.label = Some(args[i].clone());
            } else if a.eq_ignore_ascii_case("--category") && i + 1 < args.len() {
                i += 1;
                cmd.category = Some(args[i].clone());
            } else if a.eq_ignore_ascii_case("--preset") && i + 1 < args.len() {
                i += 1;
                cmd.action = "preset".into();
                cmd.preset = Some(args[i].clone());
                has_action = true;
            } else if a.eq_ignore_ascii_case("--show") {
                cmd.action = "show".into();
                has_action = true;
            }
            i += 1;
        }
        has_action.then_some(cmd)
    }
}

fn read_run_command() -> Option<String> {
    let key_w = to_wide_null(RUN_KEY_PATH);
    let val_w = to_wide_null(APP_VALUE_NAME);
    let mut hk = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key_w.as_ptr()), None, KEY_READ, &mut hk) }
        .is_err()
    {
        return None;
    }
    let mut buf = [0u16; 520];
    let mut size = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(
            hk,
            None,
            PCWSTR(val_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .is_ok();
    unsafe {
        let _ = RegCloseKey(hk);
    }
    if !ok {
        return None;
    }
    let s = crate::util::from_wide_slice(&buf).trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn is_disabled_by_startup_approved() -> bool {
    let key_w = to_wide_null(STARTUP_APPROVED_KEY_PATH);
    let val_w = to_wide_null(APP_VALUE_NAME);
    let mut hk = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key_w.as_ptr()), None, KEY_READ, &mut hk) }
        .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 16];
    let mut size = buf.len() as u32;
    let ok = unsafe {
        RegGetValueW(
            hk,
            None,
            PCWSTR(val_w.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .is_ok();
    unsafe {
        let _ = RegCloseKey(hk);
    }
    // Windows Task Manager Startup Apps marks an entry disabled when byte 0 is odd (e.g., 0x03).
    ok && size >= 1 && (buf[0] & 1) == 1
}

fn parse_run_command_exe_path(raw: &str) -> Option<&str> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"')?;
        let p = rest[..end].trim();
        return (!p.is_empty()).then_some(p);
    }
    if let Some(idx) = s.to_ascii_lowercase().find(" --") {
        let p = s[..idx].trim();
        return (!p.is_empty()).then_some(p);
    }
    Some(s)
}

fn clear_startup_approved_override() {
    let key_w = to_wide_null(STARTUP_APPROVED_KEY_PATH);
    let val_w = to_wide_null(APP_VALUE_NAME);
    let mut hk = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_w.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut hk,
        )
    }
    .is_ok()
    {
        let _ = unsafe { RegDeleteValueW(hk, PCWSTR(val_w.as_ptr())) };
        unsafe {
            let _ = RegCloseKey(hk);
        }
    }
}

pub fn is_auto_start_enabled() -> bool {
    read_run_command().is_some() && !is_disabled_by_startup_approved()
}

pub fn set_auto_start_enabled(enable: bool) -> bool {
    let key_w = to_wide_null(RUN_KEY_PATH);
    let val_w = to_wide_null(APP_VALUE_NAME);
    let mut hk = HKEY::default();
    let res = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_w.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hk,
            None,
        )
    };
    if res.is_err() {
        return false;
    }
    let ok = if enable {
        if let Ok(exe) = std::env::current_exe() {
            let cmd = format!("\"{}\" --minimized", exe.display());
            let data = to_wide_null(&cmd);
            let bytes = unsafe {
                std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2)
            };
            let wrote =
                unsafe { RegSetValueExW(hk, PCWSTR(val_w.as_ptr()), None, REG_SZ, Some(bytes)) }
                    .is_ok();
            if wrote {
                clear_startup_approved_override();
            }
            wrote
        } else {
            false
        }
    } else {
        let _ = unsafe { RegDeleteValueW(hk, PCWSTR(val_w.as_ptr())) };
        clear_startup_approved_override();
        true
    };
    unsafe {
        let _ = RegCloseKey(hk);
    }
    ok
}

/// If the user already permitted Start-with-Windows and later moved this portable EXE,
/// heal the broken registry path without touching startup when disabled.
pub fn sync_auto_start_path_if_enabled() {
    if is_disabled_by_startup_approved() {
        return;
    }
    let Some(raw) = read_run_command() else { return };
    let Some(reg_exe) = parse_run_command_exe_path(&raw) else { return };
    if !std::path::Path::new(reg_exe).exists() {
        let _ = set_auto_start_enabled(true);
    }
}

pub fn try_send_to_running_instance(cmd: &CliCommand) -> bool {
    let pipe_w = to_wide_null(PIPE_PATH);
    let _ = unsafe { WaitNamedPipeW(PCWSTR(pipe_w.as_ptr()), 700) };
    let h = match unsafe {
        CreateFileW(
            PCWSTR(pipe_w.as_ptr()),
            FILE_GENERIC_WRITE.0,
            Default::default(),
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )
    } {
        Ok(h) if !h.is_invalid() && h != INVALID_HANDLE_VALUE => h,
        _ => return false,
    };

    let mut payload = serde_json::to_vec(cmd).unwrap_or_default();
    let _ = writeln!(&mut payload);
    let mut written = 0u32;
    let ok = unsafe { WriteFile(h, Some(&payload), Some(&mut written), None) }.is_ok();
    unsafe {
        let _ = CloseHandle(h);
    }
    ok
}

pub struct PipeIpcServer {
    stop_flag: Arc<AtomicBool>,
    stop_event: HANDLE,
    thread: Option<JoinHandle<()>>,
}

unsafe impl Send for PipeIpcServer {}

impl PipeIpcServer {
    pub fn start(on_cmd: impl Fn(CliCommand) + Send + 'static) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_event = unsafe { CreateEventW(None, true, false, None) }.unwrap_or(HANDLE::default());
        let sf = Arc::clone(&stop_flag);
        let ev_raw = stop_event.0 as usize;

        let thread = thread::Builder::new()
            .name("SpiderRGB.Pipe".into())
            .spawn(move || {
                let stop_ev = HANDLE(ev_raw as *mut _);
                let io_ev = unsafe { CreateEventW(None, true, false, None) }.unwrap_or(HANDLE::default());
                let pipe_w = to_wide_null(PIPE_PATH);

                while !sf.load(Ordering::Relaxed) {
                    let h = unsafe {
                        CreateNamedPipeW(
                            PCWSTR(pipe_w.as_ptr()),
                            PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED,
                            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                            1,
                            4096,
                            4096,
                            0,
                            None,
                        )
                    };
                    if h.is_invalid() || h == INVALID_HANDLE_VALUE {
                        thread::sleep(Duration::from_millis(150));
                        continue;
                    }

                    unsafe {
                        let _ = ResetEvent(io_ev);
                    }
                    let mut ov = OVERLAPPED {
                        hEvent: io_ev,
                        ..Default::default()
                    };
                    let conn_res = unsafe { ConnectNamedPipe(h, Some(&mut ov)) };
                    let connected = if conn_res.is_ok() {
                        true
                    } else if unsafe { GetLastError() } == ERROR_IO_PENDING {
                        let handles = [io_ev, stop_ev];
                        let wait = unsafe {
                            windows::Win32::System::Threading::WaitForMultipleObjects(
                                &handles,
                                false,
                                u32::MAX,
                            )
                        };
                        if wait == WAIT_OBJECT_0 {
                            let mut tr = 0u32;
                            unsafe { GetOverlappedResult(h, &ov, &mut tr, false) }.is_ok()
                        } else {
                            let mut tr = 0u32;
                            unsafe {
                                let _ = CancelIoEx(h, Some(&ov));
                                let _ = GetOverlappedResult(h, &ov, &mut tr, true);
                            }
                            false
                        }
                    } else {
                        // ERROR_PIPE_CONNECTED (535) means client connected right between create and connect
                        unsafe { GetLastError() }.0 == 535
                    };

                    if connected && !sf.load(Ordering::Relaxed) {
                        let mut acc = Vec::with_capacity(256);
                        let mut chunk = [0u8; 1024];
                        loop {
                            unsafe {
                                let _ = ResetEvent(io_ev);
                            }
                            let mut ovr = OVERLAPPED {
                                hEvent: io_ev,
                                ..Default::default()
                            };
                            let mut read = 0u32;
                            let r = unsafe { ReadFile(h, Some(&mut chunk), Some(&mut read), Some(&mut ovr)) };
                            let got = if r.is_ok() {
                                read as usize
                            } else if unsafe { GetLastError() } == ERROR_IO_PENDING {
                                if unsafe { WaitForSingleObject(io_ev, 500) } == WAIT_OBJECT_0 {
                                    let mut tr = 0u32;
                                    if unsafe { GetOverlappedResult(h, &ovr, &mut tr, false) }.is_ok() {
                                        tr as usize
                                    } else {
                                        0
                                    }
                                } else {
                                    let mut tr = 0u32;
                                    unsafe {
                                        let _ = CancelIoEx(h, Some(&ovr));
                                        let _ = GetOverlappedResult(h, &ovr, &mut tr, true);
                                    }
                                    0
                                }
                            } else {
                                0
                            };
                            if got == 0 {
                                break;
                            }
                            acc.extend_from_slice(&chunk[..got]);
                            if chunk[..got].contains(&b'\n') || acc.len() >= 8192 {
                                break;
                            }
                        }
                        if let Ok(line) = std::str::from_utf8(&acc)
                            && let Some(first) = line.lines().next()
                            && let Ok(cmd) = serde_json::from_str::<CliCommand>(first.trim())
                        {
                            on_cmd(cmd);
                        }
                        unsafe {
                            let _ = DisconnectNamedPipe(h);
                        }
                    }

                    unsafe {
                        let _ = CloseHandle(h);
                    }
                }

                unsafe {
                    if !io_ev.is_invalid() {
                        let _ = CloseHandle(io_ev);
                    }
                }
            })
            .expect("failed to spawn pipe thread");

        Self {
            stop_flag,
            stop_event,
            thread: Some(thread),
        }
    }
}

impl Drop for PipeIpcServer {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        unsafe {
            if !self.stop_event.is_invalid() {
                let _ = SetEvent(self.stop_event);
            }
        }
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
        unsafe {
            if !self.stop_event.is_invalid() {
                let _ = CloseHandle(self.stop_event);
            }
        }
    }
}

pub struct TrayIcon {
    hwnd: windows::Win32::Foundation::HWND,
    hicon: HICON,
    active: bool,
}

impl TrayIcon {
    pub fn add(hwnd: windows::Win32::Foundation::HWND, png_bytes: &[u8]) -> Self {
        let hicon = create_hicon_from_png(png_bytes, 32).unwrap_or_else(create_fallback_ring_icon);
        let nid = build_nid(hwnd, hicon, "SpiderRGB Studio", NIF_MESSAGE | NIF_ICON | NIF_TIP);
        let active = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
        Self { hwnd, hicon, active }
    }

    pub fn re_add(&mut self) {
        let nid = build_nid(self.hwnd, self.hicon, "SpiderRGB Studio", NIF_MESSAGE | NIF_ICON | NIF_TIP);
        self.active = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
    }

    pub fn update_tooltip(&self, tip: &str) {
        if !self.active {
            return;
        }
        let nid = build_nid(self.hwnd, self.hicon, tip, NIF_TIP);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_context_menu(&self) -> u32 {
        let menu = match unsafe { CreatePopupMenu() } {
            Ok(m) if !m.is_invalid() => m,
            _ => return 0,
        };

        let items: &[(u32, Option<&str>)] = &[
            (TRAY_CMD_SHOW, Some("Open SpiderRGB Studio")),
            (0, None),
            (TRAY_CMD_SPIDER, Some("Preset: Spider Red & Cyan")),
            (TRAY_CMD_MUSIC, Some("Preset: Music Party")),
            (TRAY_CMD_CYBER, Some("Preset: Cyberpunk Neon")),
            (TRAY_CMD_STEALTH, Some("Preset: Stealth White")),
            (TRAY_CMD_ALL_OFF, Some("All Lights Off")),
            (0, None),
            (TRAY_CMD_EXIT, Some("Exit SpiderRGB")),
        ];

        for &(id, label) in items {
            if let Some(txt) = label {
                let w = to_wide_null(txt);
                unsafe {
                    let _ = AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(w.as_ptr()));
                }
            } else {
                unsafe {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                }
            }
        }

        let mut pt = windows::Win32::Foundation::POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
        }
        let cmd = unsafe {
            TrackPopupMenuEx(
                menu,
                (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            )
        };
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0));
            let _ = DestroyMenu(menu);
        }
        cmd.0 as u32
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.active {
            let nid = build_nid(self.hwnd, self.hicon, "", windows::Win32::UI::Shell::NOTIFY_ICON_DATA_FLAGS(0));
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.active = false;
        }
        if !self.hicon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.hicon);
            }
        }
    }
}

fn build_nid(
    hwnd: windows::Win32::Foundation::HWND,
    hicon: HICON,
    tip: &str,
    flags: windows::Win32::UI::Shell::NOTIFY_ICON_DATA_FLAGS,
) -> NOTIFYICONDATAW {
    let mut tip_buf = [0u16; 128];
    let encoded: Vec<u16> = tip.encode_utf16().take(127).collect();
    tip_buf[..encoded.len()].copy_from_slice(&encoded);
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: flags,
        uCallbackMessage: WM_APP_TRAY,
        hIcon: hicon,
        szTip: tip_buf,
        ..Default::default()
    }
}

/// Decodes embedded PNG bytes using Windows Imaging Component (zero extra crate overhead).
pub fn decode_png_bgra(png_bytes: &[u8], target_size: u32) -> Option<Vec<u8>> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(png_bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(
                &frame,
                target_size,
                target_size,
                WICBitmapInterpolationModeHighQualityCubic,
            )
            .ok()?;
        let conv = factory.CreateFormatConverter().ok()?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
        let stride = target_size * 4;
        let mut pixels = vec![0u8; (stride * target_size) as usize];
        conv.CopyPixels(std::ptr::null(), stride, &mut pixels).ok()?;
        Some(pixels)
    }
}

fn create_hicon_from_png(png_bytes: &[u8], size: u32) -> Option<HICON> {
    let pixels = decode_png_bgra(png_bytes, size)?;
    create_icon_from_bgra(&pixels, size as i32, true)
}

fn create_fallback_ring_icon() -> HICON {
    let size = 16usize;
    let mut bgra = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let dx = x as f64 - 7.5;
            let dy = y as f64 - 7.5;
            let r = (dx * dx + dy * dy).sqrt();
            let idx = ((size - 1 - y) * size + x) * 4;
            if (3.2..=7.2).contains(&r) {
                let t = (x + y) as f64 / 30.0;
                bgra[idx] = (48.0 + 207.0 * t).round() as u8;
                bgra[idx + 1] = (22.0 + 205.0 * t).round() as u8;
                bgra[idx + 2] = (255.0 * (1.0 - t)).round() as u8;
                bgra[idx + 3] = 255;
            } else if r < 3.2 {
                bgra[idx] = 24;
                bgra[idx + 1] = 18;
                bgra[idx + 2] = 14;
                bgra[idx + 3] = 255;
            }
        }
    }
    create_icon_from_bgra(&bgra, size as i32, false).unwrap_or_default()
}

fn create_icon_from_bgra(bgra: &[u8], size: i32, top_down: bool) -> Option<HICON> {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: if top_down { -size } else { size },
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits_ptr = std::ptr::null_mut();
    let hbm_color = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) }.ok()?;
    let hbm_mask = unsafe { CreateBitmap(size, size, 1, 1, None) };
    if !bits_ptr.is_null() {
        unsafe {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits_ptr as *mut u8, bgra.len());
        }
    }
    let info = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: hbm_mask,
        hbmColor: hbm_color,
    };
    let icon = unsafe { CreateIconIndirect(&info) }.ok();
    unsafe {
        let _ = DeleteObject(hbm_color.into());
        let _ = DeleteObject(hbm_mask.into());
    }
    icon
}

#[cfg(test)]
mod tests {
    use super::parse_run_command_exe_path;

    #[test]
    fn parse_run_cmd_handles_quotes_and_args() {
        assert_eq!(
            parse_run_command_exe_path(r#""C:\My Apps\SpiderRGB.exe" --minimized"#),
            Some(r"C:\My Apps\SpiderRGB.exe")
        );
        assert_eq!(
            parse_run_command_exe_path(r"C:\Tools\SpiderRGB.exe --minimized"),
            Some(r"C:\Tools\SpiderRGB.exe")
        );
        assert_eq!(parse_run_command_exe_path("   "), None);
    }
}
