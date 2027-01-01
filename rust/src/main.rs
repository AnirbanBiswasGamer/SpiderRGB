#![windows_subsystem = "windows"]

mod audio;
mod diagnostics;
mod drivers;
mod engine;
mod hardware_db;
mod nvapi;
mod openrgb_bridge;
mod progress;
mod system_monitor;
mod tray_pipe;
mod ui;
mod updater;
mod util;
mod win32_hid;

use crate::tray_pipe::{CliCommand, try_send_to_running_instance};
use crate::ui::{AppState, wnd_proc};
use crate::util::to_wide_null;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DispatchMessageW,
    GetMessageW, GetSystemMetrics, IDC_ARROW, LoadCursorW, LoadIconW, MSG, RegisterClassExW,
    SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_SHOW, ShowWindow, TranslateMessage, WNDCLASSEXW,
    WS_CLIPCHILDREN, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::PCWSTR;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let is_diag = args.iter().any(|a| a.eq_ignore_ascii_case("--diag"));
    let is_probe = args.iter().any(|a| a.eq_ignore_ascii_case("--probe"));
    if is_diag || is_probe {
        let sys_info = crate::hardware_db::SystemHardwareInfo::detect();
        let state_path = crate::util::default_state_path();
        let backup_path = state_path.with_extension("json.bak");
        let (cfg_status, openrgb_addr) = if !state_path.exists() {
            ("not found (unconfigured)".to_string(), None)
        } else if let Ok(txt) = std::fs::read_to_string(&state_path) {
            match serde_json::from_str::<crate::engine::StateFileModel>(&txt) {
                Ok(m) => (
                    "valid".to_string(),
                    if m.openrgb_bridge_enabled { Some(m.openrgb_host) } else { None },
                ),
                Err(_) => ("invalid".to_string(), None),
            }
        } else {
            ("unreadable".to_string(), None)
        };
        let (ctrls, tel, candidates) =
            crate::drivers::probe_all_controllers_with_options(&sys_info, openrgb_addr.as_deref());
        let ready_zones: usize = ctrls.iter().map(|c| c.descriptor().zones.len()).sum();
        let rep = crate::diagnostics::DiagnosticReport {
            version: env!("CARGO_PKG_VERSION"),
            build_type: if cfg!(debug_assertions) { "debug" } else { "release" },
            arch: std::env::consts::ARCH,
            windows_ver: crate::diagnostics::read_windows_version_label(),
            schema_version: crate::engine::CURRENT_SCHEMA_VERSION,
            motherboard: sys_info.motherboard_name,
            gpu: sys_info.gpu_name,
            nvapi_available: tel.is_some(),
            controller_count: ctrls.len(),
            ready_zones,
            config_status: cfg_status,
            backup_available: backup_path.exists(),
            candidates,
            recent_error: None,
            logs: crate::diagnostics::recent_logs(20),
            notes: "Passive diagnostic scan completed with zero lighting writes.".into(),
        };
        if is_probe {
            let _ = crate::diagnostics::export_probe_json(&rep);
        } else {
            let _ = crate::diagnostics::export_diagnostic_report(&rep);
        }
        return;
    }
    let start_minimized = args.iter().any(|a| a.eq_ignore_ascii_case("--minimized"));
    let cli_cmd = CliCommand::parse_args(&args);

    let mutex_name = to_wide_null(r"Local\SpiderRGB.SingleInstance.Mutex");
    let mutex = unsafe { CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr())) };
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;

    if already_exists {
        let send_cmd = cli_cmd.unwrap_or_else(CliCommand::show);
        let _ = try_send_to_running_instance(&send_cmd);
        if let Ok(h) = mutex {
            unsafe { let _ = CloseHandle(h); }
        }
        return;
    }

    crate::tray_pipe::sync_auto_start_path_if_enabled();

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map(Into::into)
        .unwrap_or_default();
    let class_name = to_wide_null("SpiderRGBStudioWindow");
    let title = to_wide_null("SpiderRGB Studio");

    let hicon = unsafe { LoadIconW(Some(hinst), PCWSTR(1 as *const u16)) }.unwrap_or_default();
    let hcursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        hIcon: hicon,
        hIconSm: hicon,
        hCursor: hcursor,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let w = 1260i32;
    let h = 800i32;
    let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let x = if sw > w { (sw - w) / 2 } else { 0 };
    let y = if sh > h { (sh - h) / 2 } else { 0 };

    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst),
            None,
        )
    }
    .expect("CreateWindowExW failed");

    let mut state = AppState::new(hwnd, start_minimized);
    if !start_minimized {
        let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) }.max(96) as i32;
        let scaled_w = (w * dpi / 96).min(sw);
        let scaled_h = (h * dpi / 96).min(sh);
        let cx = ((sw - scaled_w) / 2).max(0);
        let cy = ((sh - scaled_h) / 2).max(0);
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                hwnd,
                None,
                cx,
                cy,
                scaled_w,
                scaled_h,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
                    | windows::Win32::UI::WindowsAndMessaging::SWP_FRAMECHANGED,
            );
        }
    }

    unsafe {
        let _ = ShowWindow(hwnd, if start_minimized { SW_HIDE } else { SW_SHOW });
    }
    if let Some(cmd) = cli_cmd {
        state.handle_cli(cmd);
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    drop(state);
    unsafe {
        CoUninitialize();
        if let Ok(h) = mutex {
            let _ = CloseHandle(h);
        }
    }
}
