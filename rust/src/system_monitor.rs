use crate::drivers::NvTelemetrySource;
use crate::util::{RgbColor, contains_ci, from_wide_slice};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::path::Path;
use windows::Win32::Foundation::{CloseHandle, FILETIME, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    GetSystemTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId,
};
use windows::core::PWSTR;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum IdleTelemetryMode {
    #[default]
    Off,
    GpuTemp,
    GpuLoad,
    CpuLoad,
    SmartMax,
}

impl IdleTelemetryMode {
    pub const ALL: [IdleTelemetryMode; 5] = [
        Self::Off,
        Self::GpuTemp,
        Self::GpuLoad,
        Self::CpuLoad,
        Self::SmartMax,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (Normal Case Effect)",
            Self::GpuTemp => "GPU Temp (35°C Blue → 85°C Red)",
            Self::GpuLoad => "GPU Load (0% → 100%)",
            Self::CpuLoad => "CPU Load (0% → 100%)",
            Self::SmartMax => "Smart Combo (Max GPU/CPU Load)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusScene {
    #[default]
    Normal,
    MediaFullscreen,
    GamingOrRender,
}

#[derive(Debug, Clone, Default)]
pub struct SystemTelemetrySnapshot {
    pub has_gpu: bool,
    pub gpu_temp_c: i32,
    pub gpu_load_pct: i32,
    pub cpu_load_pct: i32,
    pub active_focus: FocusScene,
    #[allow(dead_code)]
    pub foreground_app: String,
}

const MEDIA_PROCS: &[&str] = &[
    "vlc", "mpc-hc64", "mpc-be64", "mpc-hc", "potplayermini64", "potplayermini", "mpv", "kodi",
    "video.ui", "kmplayer",
];
const BROWSER_PROCS: &[&str] = &["chrome", "msedge", "firefox", "brave", "opera", "vivaldi"];
const CREATIVE_PROCS: &[&str] = &[
    "adobe premiere pro",
    "adobe media encoder",
    "afterfx",
    "resolve",
    "blender",
    "photoshop",
    "unrealeditor",
];
const GAME_PROCS: &[&str] = &[
    "cs2",
    "dota2",
    "valorant-win64-shipping",
    "gta5",
    "rdr2",
    "cyberpunk2077",
    "eldenring",
    "r5apex",
    "overwatch",
    "forzahorizon5",
    "helldivers2",
    "bf2042",
    "witcher3",
    "minecraft.windows",
    "javaw",
    "rocketleague",
    "ffxiv_dx11",
    "monsterhunterwilds",
    "blackmythwukong-win64-shipping",
];
const BROWSER_MEDIA_HINTS: &[&str] = &[
    "youtube",
    "netflix",
    "prime video",
    "disney+",
    "plex",
    "crunchyroll",
    "twitch",
    "hulu",
    "vimeo",
    "max",
];

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

pub struct SystemMonitor {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    has_prev_cpu: bool,
    last_fg_pid: u32,
    last_fg_proc: String,
    last_fg_exe: String,
}

impl Default for SystemMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemMonitor {
    pub fn new() -> Self {
        Self {
            prev_idle: 0,
            prev_kernel: 0,
            prev_user: 0,
            has_prev_cpu: false,
            last_fg_pid: 0,
            last_fg_proc: String::new(),
            last_fg_exe: String::new(),
        }
    }

    pub fn sample(&mut self, nv_tel: Option<&NvTelemetrySource>) -> SystemTelemetrySnapshot {
        let cpu_load_pct = self.sample_cpu_percent();
        let (has_gpu, gpu_temp_c, gpu_load_pct) = match nv_tel.and_then(NvTelemetrySource::sample) {
            Some((t, l)) => (true, t, l),
            None => (false, 0, 0),
        };
        let (active_focus, foreground_app) = self.detect_foreground_scene();
        SystemTelemetrySnapshot {
            has_gpu,
            gpu_temp_c,
            gpu_load_pct,
            cpu_load_pct,
            active_focus,
            foreground_app,
        }
    }

    fn sample_cpu_percent(&mut self) -> i32 {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
            return 0;
        }
        let idle_v = ft_to_u64(idle);
        let kernel_v = ft_to_u64(kernel);
        let user_v = ft_to_u64(user);
        if !self.has_prev_cpu {
            self.prev_idle = idle_v;
            self.prev_kernel = kernel_v;
            self.prev_user = user_v;
            self.has_prev_cpu = true;
            return 0;
        }
        let d_idle = idle_v.saturating_sub(self.prev_idle);
        let d_kernel = kernel_v.saturating_sub(self.prev_kernel);
        let d_user = user_v.saturating_sub(self.prev_user);
        self.prev_idle = idle_v;
        self.prev_kernel = kernel_v;
        self.prev_user = user_v;

        let total = d_kernel + d_user;
        if total == 0 {
            return 0;
        }
        let busy = total.saturating_sub(d_idle) as f64 / total as f64 * 100.0;
        (busy.round() as i32).clamp(0, 100)
    }

    fn detect_foreground_scene(&mut self) -> (FocusScene, String) {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return (FocusScene::Normal, String::new());
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || pid == std::process::id() {
            return (FocusScene::Normal, String::new());
        }

        if pid != self.last_fg_pid || self.last_fg_proc.is_empty() {
            let (name, exe) = query_process_info(pid);
            self.last_fg_pid = pid;
            self.last_fg_proc = name;
            self.last_fg_exe = exe;
        }
        if self.last_fg_proc.is_empty() {
            return (FocusScene::Normal, String::new());
        }

        let proc_name = &self.last_fg_proc;
        if proc_name.eq_ignore_ascii_case("explorer")
            || proc_name.eq_ignore_ascii_case("ShellExperienceHost")
            || proc_name.eq_ignore_ascii_case("SearchHost")
        {
            return (FocusScene::Normal, proc_name.clone());
        }

        let is_fs = is_window_fullscreen(hwnd);
        let title = get_window_text_safe(hwnd);

        if is_fs && MEDIA_PROCS.iter().any(|p| proc_name.eq_ignore_ascii_case(p)) {
            return (FocusScene::MediaFullscreen, proc_name.clone());
        }
        if is_fs && BROWSER_PROCS.iter().any(|p| proc_name.eq_ignore_ascii_case(p)) {
            for hint in BROWSER_MEDIA_HINTS {
                if contains_ci(&title, hint) {
                    return (
                        FocusScene::MediaFullscreen,
                        format!("{proc_name} ({hint})"),
                    );
                }
            }
        }
        if CREATIVE_PROCS
            .iter()
            .any(|p| proc_name.eq_ignore_ascii_case(p))
            || GAME_PROCS.iter().any(|p| proc_name.eq_ignore_ascii_case(p))
        {
            return (FocusScene::GamingOrRender, proc_name.clone());
        }
        if is_fs && !self.last_fg_exe.is_empty() {
            let exe = &self.last_fg_exe;
            if contains_ci(exe, r"\steamapps\common\")
                || contains_ci(exe, r"\Epic Games\")
                || contains_ci(exe, r"\Riot Games\")
                || contains_ci(exe, r"\XboxGames\")
            {
                return (FocusScene::GamingOrRender, proc_name.clone());
            }
        }

        (FocusScene::Normal, proc_name.clone())
    }
}

fn is_window_fullscreen(hwnd: windows::Win32::Foundation::HWND) -> bool {
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return false;
    }
    let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if mon.is_invalid() {
        return false;
    }
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(mon, &mut mi) }.as_bool() {
        return false;
    }
    rect.left <= mi.rcMonitor.left + 2
        && rect.top <= mi.rcMonitor.top + 2
        && rect.right >= mi.rcMonitor.right - 2
        && rect.bottom >= mi.rcMonitor.bottom - 2
}

fn get_window_text_safe(hwnd: windows::Win32::Foundation::HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 || len > 512 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..copied as usize])
}

pub fn query_process_info(pid: u32) -> (String, String) {
    let h = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) if !h.is_invalid() => h,
        _ => return (String::new(), String::new()),
    };
    let mut buf = [0u16; 320];
    let mut cap = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut cap)
    }
    .is_ok();
    unsafe {
        let _ = CloseHandle(h);
    }
    if !ok || cap == 0 {
        return (String::new(), String::new());
    }
    let path = from_wide_slice(&buf[..cap as usize]);
    let name = Path::new(&path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    (name, path)
}

pub fn render_telemetry_gauge(
    out: &mut [RgbColor],
    mode: IdleTelemetryMode,
    snap: &SystemTelemetrySnapshot,
    time_sec: f64,
    bottom_to_top: bool,
    brightness_pct: i32,
) {
    let led_count = out.len();
    if led_count == 0 {
        return;
    }

    let ratio = match mode {
        IdleTelemetryMode::GpuTemp => {
            if snap.has_gpu {
                ((snap.gpu_temp_c as f64 - 35.0) / 50.0).clamp(0.06, 1.0)
            } else {
                0.05
            }
        }
        IdleTelemetryMode::GpuLoad => {
            if snap.has_gpu {
                (snap.gpu_load_pct as f64 / 100.0).clamp(0.05, 1.0)
            } else {
                0.05
            }
        }
        IdleTelemetryMode::CpuLoad => (snap.cpu_load_pct as f64 / 100.0).clamp(0.05, 1.0),
        _ => {
            let t_ratio = if snap.has_gpu {
                (snap.gpu_temp_c as f64 - 35.0) / 50.0
            } else {
                0.0
            };
            let g_ratio = if snap.has_gpu {
                snap.gpu_load_pct as f64 / 100.0
            } else {
                0.0
            };
            let c_ratio = snap.cpu_load_pct as f64 / 100.0;
            t_ratio.max(g_ratio).max(c_ratio).clamp(0.06, 1.0)
        }
    };

    let bright = brightness_pct.clamp(0, 100) as f64 / 100.0;
    let filled_units = ratio * led_count as f64;
    let track_bg = RgbColor::new(0, 75, 130).scale(0.06 * bright);
    let high_pulse = if ratio >= 0.80 {
        0.72 + 0.28 * (time_sec * 6.0).sin()
    } else {
        1.0
    };

    for logical_idx in 0..led_count {
        let heat_pos = if led_count <= 1 {
            ratio
        } else {
            logical_idx as f64 / (led_count - 1) as f64
        };
        let zone_color = sample_thermal_gradient(heat_pos);
        let cov = (filled_units - logical_idx as f64).clamp(0.0, 1.0);
        let pixel = if cov <= 0.0 {
            track_bg
        } else {
            track_bg.lerp(zone_color.scale(bright * high_pulse), cov)
        };
        let phys_idx = if bottom_to_top {
            led_count - 1 - logical_idx
        } else {
            logical_idx
        };
        out[phys_idx] = pixel;
    }
}

pub fn render_thermal_alert_ring(
    out: &mut [RgbColor],
    gpu_temp_c: i32,
    time_sec: f64,
    brightness_pct: i32,
) {
    let led_count = out.len();
    let bright = brightness_pct.clamp(0, 100) as f64 / 100.0;
    let urgency = if gpu_temp_c >= 86 { 8.0 } else { 5.0 };
    let strobe = 0.25 + 0.75 * (time_sec * urgency).sin().abs();

    for (i, dst) in out.iter_mut().enumerate() {
        let wave = 0.45
            + 0.55 * (0.5 + 0.5 * ((i as f64 / led_count as f64) * PI * 4.0 - time_sec * 7.0).sin());
        let c = RgbColor::new(180, 0, 12).lerp(RgbColor::new(255, 45, 0), wave);
        *dst = c.scale(bright * strobe);
    }
}

fn sample_thermal_gradient(t: f64) -> RgbColor {
    let x = t.clamp(0.0, 1.0);
    if x < 0.35 {
        RgbColor::new(0, 155, 255).lerp(RgbColor::new(0, 235, 195), x / 0.35)
    } else if x < 0.72 {
        RgbColor::new(0, 235, 195).lerp(RgbColor::new(255, 150, 0), (x - 0.35) / 0.37)
    } else {
        RgbColor::new(255, 150, 0).lerp(RgbColor::new(255, 20, 38), (x - 0.72) / 0.28)
    }
}
