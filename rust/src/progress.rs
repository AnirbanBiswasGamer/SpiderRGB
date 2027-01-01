use crate::system_monitor::query_process_info;
use crate::util::{RgbColor, contains_ci, to_wide_null};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::System::Threading::{
    GetProcessIoCounters, IO_COUNTERS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationRangeValuePattern, TreeScope_Descendants,
    UIA_ControlTypePropertyId, UIA_ProgressBarControlTypeId, UIA_RangeValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, SendMessageW,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BOOL, PCWSTR, PWSTR};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProgressCategory {
    #[default]
    None,
    Download,
    FileTransfer,
    Render,
    Archive,
    General,
}

impl ProgressCategory {
    pub fn from_str_ci(s: &str) -> Self {
        if s.eq_ignore_ascii_case("download") {
            Self::Download
        } else if s.eq_ignore_ascii_case("filetransfer") || s.eq_ignore_ascii_case("copy") {
            Self::FileTransfer
        } else if s.eq_ignore_ascii_case("render") {
            Self::Render
        } else if s.eq_ignore_ascii_case("archive") {
            Self::Archive
        } else if s.eq_ignore_ascii_case("none") {
            Self::None
        } else {
            Self::General
        }
    }

    pub fn badge_label(self) -> &'static str {
        match self {
            Self::Download => "DL",
            Self::FileTransfer => "COPY",
            Self::Render => "RENDER",
            Self::Archive => "ZIP",
            Self::General => "TASK",
            Self::None => "IDLE",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProgressSnapshot {
    pub is_active: bool,
    pub is_completed_pulse: bool,
    pub percent: f64,
    pub category: ProgressCategory,
    #[allow(dead_code)]
    pub source_app: String,
    pub description: String,
    pub is_indeterminate: bool,
}

impl Default for ProgressSnapshot {
    fn default() -> Self {
        Self::idle()
    }
}

impl ProgressSnapshot {
    pub fn idle() -> Self {
        Self {
            is_active: false,
            is_completed_pulse: false,
            percent: 0.0,
            category: ProgressCategory::None,
            source_app: "Idle".into(),
            description: "No active download, copy, or render detected".into(),
            is_indeterminate: false,
        }
    }
}

struct SteamAnchor {
    phase: &'static str,
    last_acf_bytes: u64,
    estimated_bytes: u64,
}

struct SharedState {
    monitoring_enabled: bool,
    current: ProgressSnapshot,
    demo_start_sec: f64,
    demo_category: ProgressCategory,
    external_snap: Option<ProgressSnapshot>,
    external_expires_sec: f64,
    stop: bool,
}

pub struct ProgressMonitor {
    start_instant: Instant,
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Default for ProgressMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl ProgressMonitor {
    pub fn new() -> Self {
        Self {
            start_instant: Instant::now(),
            shared: Arc::new((
                Mutex::new(SharedState {
                    monitoring_enabled: false,
                    current: ProgressSnapshot::idle(),
                    demo_start_sec: -100.0,
                    demo_category: ProgressCategory::Download,
                    external_snap: None,
                    external_expires_sec: -100.0,
                    stop: false,
                }),
                Condvar::new(),
            )),
            stopped: Arc::new(AtomicBool::new(false)),
            thread: None,
        }
    }

    pub fn current(&self) -> ProgressSnapshot {
        self.shared
            .0
            .lock()
            .map(|s| s.current.clone())
            .unwrap_or_default()
    }

    pub fn set_monitoring_enabled(&self, enabled: bool) {
        if let Ok(mut s) = self.shared.0.lock() {
            s.monitoring_enabled = enabled;
            self.shared.1.notify_all();
        }
    }

    pub fn start(&mut self) {
        if self.thread.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let origin = self.start_instant;
        let stopped = Arc::clone(&self.stopped);
        self.thread = Some(
            thread::Builder::new()
                .name("SpiderRGB.Progress".into())
                .spawn(move || poll_loop(shared, origin, stopped))
                .expect("failed to spawn progress thread"),
        );
    }

    pub fn trigger_demo(&self, category: ProgressCategory) {
        let now = self.start_instant.elapsed().as_secs_f64();
        if let Ok(mut s) = self.shared.0.lock() {
            s.demo_category = category;
            s.demo_start_sec = now;
            self.shared.1.notify_all();
        }
    }

    pub fn stop_demo(&self) {
        if let Ok(mut s) = self.shared.0.lock() {
            s.demo_start_sec = -100.0;
            self.shared.1.notify_all();
        }
    }

    pub fn set_external_progress(
        &self,
        percent: f64,
        label: Option<&str>,
        category: ProgressCategory,
        is_done: bool,
    ) {
        let clamped = percent.clamp(0.0, 100.0);
        let done = is_done || clamped >= 99.99;
        let desc = match label.map(str::trim).filter(|s| !s.is_empty()) {
            Some(lbl) => format!("{lbl} • {clamped:.1}%"),
            None if done => "Script Completed (100%)".into(),
            None => format!("External Script • {clamped:.1}%"),
        };
        let snap = ProgressSnapshot {
            is_active: true,
            is_completed_pulse: done,
            percent: if done { 100.0 } else { clamped },
            category: if category == ProgressCategory::None {
                ProgressCategory::General
            } else {
                category
            },
            source_app: "CLI / Script".into(),
            description: desc,
            is_indeterminate: false,
        };
        let now = self.start_instant.elapsed().as_secs_f64();
        if let Ok(mut s) = self.shared.0.lock() {
            s.external_snap = Some(snap.clone());
            s.external_expires_sec = now + if done { 4.0 } else { 20.0 };
            s.current = snap;
            self.shared.1.notify_all();
        }
    }

    pub fn clear_external_progress(&self) {
        if let Ok(mut s) = self.shared.0.lock() {
            s.external_snap = None;
            s.external_expires_sec = -100.0;
            if s.current.source_app == "CLI / Script" {
                s.current = ProgressSnapshot::idle();
            }
            self.shared.1.notify_all();
        }
    }
}

impl Drop for ProgressMonitor {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Ok(mut s) = self.shared.0.lock() {
            s.stop = true;
            self.shared.1.notify_all();
        }
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

struct Scanner {
    last_real_task: Option<ProgressSnapshot>,
    last_real_seen_sec: f64,
    completed_until_sec: f64,
    steam_anchors: HashMap<String, SteamAnchor>,
    prev_nic_rx: Option<u64>,
    prev_steam_write: Option<u64>,
    prev_steam_total_io: Option<u64>,
    pid_cache: HashMap<u32, String>,
    next_cache_prune_sec: f64,
    cached_steam_libs: Option<Vec<PathBuf>>,
    steam_libs_expiry_sec: f64,
    uia: Option<IUIAutomation>,
}

impl Scanner {
    fn new() -> Self {
        let uia: Option<IUIAutomation> =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() };
        Self {
            last_real_task: None,
            last_real_seen_sec: -100.0,
            completed_until_sec: -100.0,
            steam_anchors: HashMap::new(),
            prev_nic_rx: None,
            prev_steam_write: None,
            prev_steam_total_io: None,
            pid_cache: HashMap::new(),
            next_cache_prune_sec: 20.0,
            cached_steam_libs: None,
            steam_libs_expiry_sec: -100.0,
            uia,
        }
    }

    fn evaluate(&mut self, now: f64) -> ProgressSnapshot {
        if now >= self.next_cache_prune_sec {
            self.pid_cache.clear();
            self.next_cache_prune_sec = now + 20.0;
        }

        let (high_win, low_win) = self.detect_window_progress();
        let detected = high_win
            .or_else(|| self.detect_steam_download(now))
            .or(low_win);

        if let Some(mut det) = detected {
            if !det.is_indeterminate && det.percent >= 99.9 {
                self.completed_until_sec = now + 4.0;
                det.is_completed_pulse = true;
                det.percent = 100.0;
                self.last_real_task = Some(det.clone());
                self.last_real_seen_sec = now;
                return det;
            }
            self.last_real_task = Some(det.clone());
            self.last_real_seen_sec = now;
            return det;
        }

        if let Some(last) = self.last_real_task.as_ref()
            && !last.is_indeterminate
            && last.percent >= 88.0
            && (now - self.last_real_seen_sec) < 4.5
            && self.completed_until_sec < now
        {
            self.completed_until_sec = now + 3.8;
        }

        if now < self.completed_until_sec {
            let (cat, src) = self
                .last_real_task
                .as_ref()
                .map(|t| (t.category, t.source_app.clone()))
                .unwrap_or((ProgressCategory::General, "Task".into()));
            return ProgressSnapshot {
                is_active: true,
                is_completed_pulse: true,
                percent: 100.0,
                category: cat,
                source_app: src,
                description: "Task Finished! (100%)".into(),
                is_indeterminate: false,
            };
        }

        self.last_real_task = None;
        ProgressSnapshot::idle()
    }

    fn detect_steam_download(&mut self, now: f64) -> Option<ProgressSnapshot> {
        let steam_pids = find_pids_by_name("steam.exe");
        if steam_pids.is_empty() {
            self.steam_anchors.clear();
            self.prev_nic_rx = None;
            self.prev_steam_write = None;
            self.prev_steam_total_io = None;
            return None;
        }

        let (updating_apps, known_states, app_names) = read_steam_registry_apps();
        if updating_apps.is_empty() && self.steam_anchors.is_empty() {
            self.prev_nic_rx = None;
            self.prev_steam_write = None;
            self.prev_steam_total_io = None;
            return None;
        }

        let (nic_rx_delta, steam_write_delta, steam_io_active) =
            self.sample_bandwidth_and_steam_io(&steam_pids);

        if now >= self.steam_libs_expiry_sec || self.cached_steam_libs.is_none() {
            let libs = get_steam_install_path()
                .filter(|p| p.exists())
                .map(|root| get_steam_library_paths(&root))
                .unwrap_or_default();
            self.cached_steam_libs = Some(libs);
            self.steam_libs_expiry_sec = now + 30.0;
        }

        let libs = self.cached_steam_libs.as_deref()?;
        if libs.is_empty() {
            return None;
        }

        let sys_now = SystemTime::now();
        for lib in libs {
            let steam_apps = lib.join("steamapps");
            let Ok(entries) = fs::read_dir(&steam_apps) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !(fname.len() > 16
                    && fname[..12].eq_ignore_ascii_case("appmanifest_")
                    && fname[fname.len() - 4..].eq_ignore_ascii_case(".acf"))
                {
                    continue;
                }
                let quick_id = &fname[12..fname.len() - 4];
                let reg_active = known_states
                    .get(&quick_id.to_ascii_lowercase())
                    .copied()
                    .unwrap_or(false);

                let recently_modified = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| sys_now.duration_since(t).ok())
                    .map(|d| d.as_secs_f64() < 120.0)
                    .unwrap_or(false);

                if !reg_active && !recently_modified {
                    continue;
                }

                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                let app_id = parse_acf_string(&text, "appid").unwrap_or_else(|| quick_id.to_string());
                let key_id = app_id.to_ascii_lowercase();
                let name = parse_acf_string(&text, "name")
                    .or_else(|| app_names.get(&key_id).cloned())
                    .unwrap_or_else(|| format!("App {app_id}"));
                let flags = parse_acf_u64(&text, "StateFlags");
                let bytes_down = parse_acf_u64(&text, "BytesDownloaded");
                let bytes_total = parse_acf_u64(&text, "BytesToDownload");
                let staged = parse_acf_u64(&text, "BytesStaged");
                let to_stage = parse_acf_u64(&text, "BytesToStage");

                let has_reg = known_states.contains_key(&key_id);
                let reg_upd = known_states.get(&key_id).copied().unwrap_or(false);
                let is_dl_flag = (flags & (0x02 | 0x400 | 0x100000)) != 0;
                let is_active = if has_reg {
                    reg_upd
                } else {
                    is_dl_flag && recently_modified
                };
                if !is_active {
                    self.steam_anchors.remove(&key_id);
                    continue;
                }

                let (phase, acf_done, total) = if bytes_total > 0 && bytes_down < bytes_total {
                    ("Downloading", bytes_down, bytes_total)
                } else if to_stage > 0 && staged < to_stage {
                    ("Installing", staged, to_stage)
                } else if has_reg && reg_upd {
                    return Some(ProgressSnapshot {
                        is_active: true,
                        is_completed_pulse: false,
                        percent: 0.0,
                        category: ProgressCategory::Download,
                        source_app: "Steam".into(),
                        description: format!("Preparing {name}..."),
                        is_indeterminate: true,
                    });
                } else {
                    continue;
                };

                let anchor = self.steam_anchors.entry(key_id).or_insert(SteamAnchor {
                    phase,
                    last_acf_bytes: acf_done,
                    estimated_bytes: acf_done,
                });
                if anchor.phase != phase || acf_done != anchor.last_acf_bytes {
                    anchor.phase = phase;
                    anchor.last_acf_bytes = acf_done;
                    anchor.estimated_bytes = acf_done;
                } else {
                    let cap = (total as f64 * 0.992) as u64;
                    if phase == "Downloading"
                        && (nic_rx_delta > 8192 || (steam_io_active && nic_rx_delta > 0))
                    {
                        anchor.estimated_bytes = anchor.estimated_bytes.saturating_add(nic_rx_delta).min(cap);
                    } else if phase == "Installing" && steam_write_delta > 8192 {
                        anchor.estimated_bytes =
                            anchor.estimated_bytes.saturating_add(steam_write_delta).min(cap);
                    }
                }

                let pct = ((anchor.estimated_bytes as f64 / total as f64) * 100.0).clamp(0.0, 99.8);
                return Some(ProgressSnapshot {
                    is_active: true,
                    is_completed_pulse: false,
                    percent: pct,
                    category: ProgressCategory::Download,
                    source_app: "Steam".into(),
                    description: format!("{phase} {name} • {pct:.1}%"),
                    is_indeterminate: false,
                });
            }
        }

        if let Some(app_id) = updating_apps.first() {
            let name = app_names
                .get(&app_id.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| format!("Steam App {app_id}"));
            return Some(ProgressSnapshot {
                is_active: true,
                is_completed_pulse: false,
                percent: 0.0,
                category: ProgressCategory::Download,
                source_app: "Steam".into(),
                description: format!("Starting {name}..."),
                is_indeterminate: true,
            });
        }
        None
    }

    fn sample_bandwidth_and_steam_io(&mut self, steam_pids: &[u32]) -> (u64, u64, bool) {
        let mut nic_rx_delta = 0u64;
        let mut total_rx = 0u64;
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if unsafe { GetIfTable2(&mut table) }.is_ok() && !table.is_null() {
            unsafe {
                let count = (*table).NumEntries as usize;
                let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), count);
                for row in rows {
                    // Exclude loopback (24) and tunnel (131)
                    if row.OperStatus == IfOperStatusUp && row.Type != 24 && row.Type != 131 {
                        total_rx = total_rx.saturating_add(row.InOctets);
                    }
                }
                FreeMibTable(table.cast());
            }
            if let Some(prev) = self.prev_nic_rx
                && total_rx >= prev
            {
                nic_rx_delta = total_rx - prev;
            }
            self.prev_nic_rx = Some(total_rx);
        }

        let mut write_sum = 0u64;
        let mut total_io_sum = 0u64;
        for &pid in steam_pids {
            if let Ok(h) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
                && !h.is_invalid()
            {
                let mut io = IO_COUNTERS::default();
                if unsafe { GetProcessIoCounters(h, &mut io) }.is_ok() {
                    write_sum = write_sum.saturating_add(io.WriteTransferCount);
                    total_io_sum = total_io_sum
                        .saturating_add(io.WriteTransferCount)
                        .saturating_add(io.ReadTransferCount);
                }
                unsafe {
                    let _ = CloseHandle(h);
                }
            }
        }
        let steam_write_delta = self
            .prev_steam_write
            .filter(|&p| write_sum >= p)
            .map(|p| write_sum - p)
            .unwrap_or(0);
        let steam_io_active = self
            .prev_steam_total_io
            .map(|p| total_io_sum > p.saturating_add(16384))
            .unwrap_or(false);
        self.prev_steam_write = Some(write_sum);
        self.prev_steam_total_io = Some(total_io_sum);

        (nic_rx_delta, steam_write_delta, steam_io_active)
    }

    fn detect_window_progress(&mut self) -> (Option<ProgressSnapshot>, Option<ProgressSnapshot>) {
        struct EnumCtx<'a> {
            self_pid: u32,
            pid_cache: &'a mut HashMap<u32, String>,
            high: Vec<WinCandidate>,
            low: Vec<WinCandidate>,
        }

        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx<'_>) };
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return BOOL(1);
            }
            let title_len = unsafe { GetWindowTextLengthW(hwnd) };
            let cls = get_class_name(hwnd);
            let special = cls == "OperationStatusWindow" || cls == "#32770";
            if !special && title_len == 0 {
                return BOOL(1);
            }
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            if pid == 0 || pid == ctx.self_pid {
                return BOOL(1);
            }
            let title = if title_len > 0 {
                get_window_text(hwnd, title_len)
            } else {
                String::new()
            };
            let proc_name = ctx
                .pid_cache
                .entry(pid)
                .or_insert_with(|| query_process_info(pid).0)
                .clone();
            if proc_name.is_empty() {
                return BOOL(1);
            }
            let cat = classify_process(&proc_name, &cls, &title);
            if cat == ProgressCategory::None {
                return BOOL(1);
            }
            let cand = WinCandidate {
                hwnd,
                title,
                class_name: cls,
                proc_name,
                cat,
            };
            if matches!(cat, ProgressCategory::FileTransfer | ProgressCategory::Render) {
                ctx.high.push(cand);
            } else {
                ctx.low.push(cand);
            }
            BOOL(1)
        }

        let mut ctx = EnumCtx {
            self_pid: std::process::id(),
            pid_cache: &mut self.pid_cache,
            high: Vec::new(),
            low: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut _ as isize));
        }
        let uia = self.uia.as_ref();
        (
            evaluate_candidates(&ctx.high, uia),
            evaluate_candidates(&ctx.low, uia),
        )
    }
}

struct WinCandidate {
    hwnd: HWND,
    title: String,
    class_name: String,
    proc_name: String,
    cat: ProgressCategory,
}

fn evaluate_candidates(
    list: &[WinCandidate],
    uia: Option<&IUIAutomation>,
) -> Option<ProgressSnapshot> {
    if list.is_empty() {
        return None;
    }
    for w in list {
        if let Some(pct) = try_read_win32_progress_bar(w.hwnd) {
            let label = if w.title.trim().is_empty() {
                format_proc_name(&w.proc_name).to_string()
            } else {
                w.title.clone()
            };
            return Some(ProgressSnapshot {
                is_active: true,
                is_completed_pulse: false,
                percent: pct,
                category: w.cat,
                source_app: format_proc_name(&w.proc_name).into(),
                description: format!("{label} • {pct:.1}%"),
                is_indeterminate: false,
            });
        }
        if let Some(pct) = try_extract_percent_from_title(&w.title, &w.proc_name, &w.class_name) {
            return Some(ProgressSnapshot {
                is_active: true,
                is_completed_pulse: false,
                percent: pct,
                category: w.cat,
                source_app: format_proc_name(&w.proc_name).into(),
                description: w.title.clone(),
                is_indeterminate: false,
            });
        }
    }

    if let Some(uia) = uia {
        for w in list {
            let allow_zero = w.class_name == "OperationStatusWindow";
            if !allow_zero && !is_uia_target(&w.proc_name) {
                continue;
            }
            if let Some(pct) = try_read_uia_progress(uia, w.hwnd, allow_zero) {
                let label = if w.title.trim().is_empty() {
                    format_proc_name(&w.proc_name).to_string()
                } else {
                    w.title.clone()
                };
                return Some(ProgressSnapshot {
                    is_active: true,
                    is_completed_pulse: false,
                    percent: pct,
                    category: w.cat,
                    source_app: format_proc_name(&w.proc_name).into(),
                    description: format!("{label} • {pct:.1}%"),
                    is_indeterminate: false,
                });
            }
        }
    }
    None
}

fn try_read_win32_progress_bar(parent: HWND) -> Option<f64> {
    unsafe extern "system" fn child_cb(child: HWND, lparam: LPARAM) -> BOOL {
        let out = unsafe { &mut *(lparam.0 as *mut Option<f64>) };
        if get_class_name(child).eq_ignore_ascii_case("msctls_progress32") {
            let min = unsafe { SendMessageW(child, 0x0407, Some(WPARAM(1)), Some(LPARAM(0))).0 } as i32;
            let max = unsafe { SendMessageW(child, 0x0407, Some(WPARAM(0)), Some(LPARAM(0))).0 } as i32;
            let pos = unsafe { SendMessageW(child, 0x0408, Some(WPARAM(0)), Some(LPARAM(0))).0 } as i32;
            if max > min && pos >= min && pos <= max {
                let p = ((pos - min) as f64 / (max - min) as f64) * 100.0;
                if p > 0.0 && p <= 100.0 {
                    *out = Some(p);
                    return BOOL(0);
                }
            }
        }
        BOOL(1)
    }
    let mut found = None;
    unsafe {
        let _ = EnumChildWindows(Some(parent), Some(child_cb), LPARAM(&mut found as *mut _ as isize));
    }
    found
}

fn try_read_uia_progress(uia: &IUIAutomation, hwnd: HWND, allow_zero: bool) -> Option<f64> {
    unsafe {
        let root = uia.ElementFromHandle(hwnd).ok()?;
        let val = VARIANT::from(UIA_ProgressBarControlTypeId.0);
        let cond = uia
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &val)
            .ok()?;
        let arr = root.FindAll(TreeScope_Descendants, &cond).ok()?;
        let len = arr.Length().ok()?;
        for i in 0..len {
            let Ok(el) = arr.GetElement(i) else {
                continue;
            };
            let Ok(pat_obj) = el.GetCurrentPattern(UIA_RangeValuePatternId) else {
                continue;
            };
            let Ok(rvp): Result<IUIAutomationRangeValuePattern, _> =
                windows::core::Interface::cast(&pat_obj)
            else {
                continue;
            };
            let (Ok(min), Ok(max), Ok(cur)) = (
                rvp.CurrentMinimum(),
                rvp.CurrentMaximum(),
                rvp.CurrentValue(),
            ) else {
                continue;
            };
            if max > min && cur >= min && cur <= max {
                let p = ((cur - min) / (max - min)) * 100.0;
                if p > 0.1 || (allow_zero && p >= 0.0) {
                    return Some(p.clamp(0.0, 100.0));
                }
            }
        }
    }
    None
}

fn is_uia_target(proc: &str) -> bool {
    const TARGETS: &[&str] = &[
        "explorer",
        "adobe premiere pro",
        "adobe media encoder",
        "afterfx",
        "resolve",
        "handbrake",
        "blender",
        "7zg",
        "7zfm",
        "winrar",
        "teracopy",
        "qbittorrent",
        "epicgameslauncher",
        "eadesktop",
        "battle.net",
        "galaxyclient",
        "xboxpcapp",
    ];
    TARGETS.iter().any(|t| proc.eq_ignore_ascii_case(t))
}

fn is_browser(proc: &str) -> bool {
    const BROWSERS: &[&str] = &["chrome", "msedge", "firefox", "brave", "opera", "vivaldi"];
    BROWSERS.iter().any(|t| proc.eq_ignore_ascii_case(t))
}

fn contains_any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| contains_ci(text, w))
}

fn classify_process(proc: &str, cls: &str, title: &str) -> ProgressCategory {
    if cls == "OperationStatusWindow" || proc.eq_ignore_ascii_case("TeraCopy") {
        return ProgressCategory::FileTransfer;
    }
    if proc.eq_ignore_ascii_case("explorer") {
        return if contains_any(title, &["copy", "mov", "delet", "complete", "transfer"]) {
            ProgressCategory::FileTransfer
        } else {
            ProgressCategory::None
        };
    }
    if proc.eq_ignore_ascii_case("Adobe Premiere Pro")
        || proc.eq_ignore_ascii_case("Adobe Media Encoder")
        || proc.eq_ignore_ascii_case("AfterFX")
        || proc.eq_ignore_ascii_case("Resolve")
        || proc.eq_ignore_ascii_case("HandBrake")
        || proc.eq_ignore_ascii_case("blender")
        || proc.eq_ignore_ascii_case("ffmpeg")
    {
        return ProgressCategory::Render;
    }
    if proc.eq_ignore_ascii_case("7zG")
        || proc.eq_ignore_ascii_case("7zFM")
        || proc.eq_ignore_ascii_case("WinRAR")
    {
        return ProgressCategory::Archive;
    }
    if proc.eq_ignore_ascii_case("qbittorrent")
        || proc.eq_ignore_ascii_case("EpicGamesLauncher")
        || proc.eq_ignore_ascii_case("EADesktop")
        || proc.eq_ignore_ascii_case("Battle.net")
        || proc.eq_ignore_ascii_case("GalaxyClient")
        || proc.eq_ignore_ascii_case("XboxPcApp")
    {
        return ProgressCategory::Download;
    }
    if is_browser(proc) {
        return if contains_any(title, &["download", "upload", "saving"]) {
            ProgressCategory::Download
        } else {
            ProgressCategory::None
        };
    }
    const TASK_KW: &[&str] = &[
        "copy", "moving", "move ", "deleting", "complete", "download", "export", "render",
        "encod", "compress", "extract", "install", "updat", "verify",
    ];
    if cls == "#32770" && contains_any(title, TASK_KW) {
        return ProgressCategory::General;
    }
    ProgressCategory::None
}

fn try_extract_percent_from_title(title: &str, proc: &str, cls: &str) -> Option<f64> {
    if title.trim().is_empty() {
        return None;
    }
    if is_browser(proc) && !contains_any(title, &["download", "upload"]) {
        return None;
    }
    if proc.eq_ignore_ascii_case("explorer")
        && cls != "OperationStatusWindow"
        && !contains_any(title, &["complete", "copy", "mov"])
    {
        return None;
    }
    extract_percent(title)
}

/// Zero-dependency equivalent of `(?<!\d)(\d{1,3}(?:[.,]\d{1,2})?)\s*%`.
pub fn extract_percent(s: &str) -> Option<f64> {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if !bytes[i].is_ascii_digit() {
            continue;
        }
        if i > 0 && bytes[i - 1].is_ascii_digit() {
            continue;
        }
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_digit() && j - i < 3 {
            j += 1;
        }
        if j < bytes.len() && (bytes[j] == b'.' || bytes[j] == b',') {
            let dot = j;
            let mut k = dot + 1;
            while k < bytes.len() && bytes[k].is_ascii_digit() && k - (dot + 1) < 2 {
                k += 1;
            }
            if k > dot + 1 {
                j = k;
            }
        }
        let mut m = j;
        while m < bytes.len() && bytes[m].is_ascii_whitespace() {
            m += 1;
        }
        if m < bytes.len() && bytes[m] == b'%' {
            let norm: String = s[i..j].replace(',', ".");
            if let Ok(v) = norm.parse::<f64>()
                && (0.0..=100.0).contains(&v)
            {
                return Some(v);
            }
        }
    }
    None
}

fn format_proc_name(proc: &str) -> &str {
    if proc.eq_ignore_ascii_case("explorer") {
        "Windows Explorer"
    } else if proc.eq_ignore_ascii_case("Adobe Premiere Pro") {
        "Premiere Pro"
    } else if proc.eq_ignore_ascii_case("Adobe Media Encoder") {
        "Media Encoder"
    } else if proc.eq_ignore_ascii_case("AfterFX") {
        "After Effects"
    } else if proc.eq_ignore_ascii_case("7zG") || proc.eq_ignore_ascii_case("7zFM") {
        "7-Zip"
    } else {
        proc
    }
}

fn poll_loop(shared: Arc<(Mutex<SharedState>, Condvar)>, origin: Instant, stopped: Arc<AtomicBool>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut scanner = Scanner::new();

    while !stopped.load(Ordering::Relaxed) {
        let now = origin.elapsed().as_secs_f64();
        let (monitoring, ext_snap, demo_cat, demo_elapsed) = {
            let Ok(mut s) = shared.0.lock() else { break };
            if s.stop {
                break;
            }
            let ext = if now < s.external_expires_sec {
                s.external_snap.clone()
            } else {
                s.external_snap = None;
                None
            };
            let demo_el = now - s.demo_start_sec;
            let demo = if s.demo_start_sec > 0.0 && (0.0..=10.5).contains(&demo_el) {
                Some((s.demo_category, demo_el))
            } else {
                None
            };
            (s.monitoring_enabled, ext, demo.map(|d| d.0), demo.map(|d| d.1))
        };

        let next = if let Some(ext) = ext_snap {
            ext
        } else if let (Some(cat), Some(el)) = (demo_cat, demo_elapsed) {
            if el <= 7.0 {
                let pct = ((el / 7.0) * 100.0).clamp(0.0, 100.0);
                ProgressSnapshot {
                    is_active: true,
                    is_completed_pulse: false,
                    percent: pct,
                    category: cat,
                    source_app: "Preview Demo".into(),
                    description: format!("Simulating {cat:?} Progress • {pct:.0}%"),
                    is_indeterminate: false,
                }
            } else {
                ProgressSnapshot {
                    is_active: true,
                    is_completed_pulse: true,
                    percent: 100.0,
                    category: cat,
                    source_app: "Preview Demo".into(),
                    description: "Completed! Restoring ambient lighting...".into(),
                    is_indeterminate: false,
                }
            }
        } else if monitoring {
            scanner.evaluate(now)
        } else {
            ProgressSnapshot::idle()
        };

        let delay = if demo_elapsed.is_some() {
            Duration::from_millis(100)
        } else if next.is_active {
            Duration::from_millis(600)
        } else {
            Duration::from_millis(1250)
        };

        if let Ok(mut s) = shared.0.lock() {
            s.current = next;
            if s.stop {
                break;
            }
            let _ = shared.1.wait_timeout(s, delay);
        }
    }

    drop(scanner);
    unsafe {
        CoUninitialize();
    }
}

pub fn render_led_progress_bar(
    out: &mut [RgbColor],
    snap: &ProgressSnapshot,
    time_sec: f64,
    bottom_to_top: bool,
    brightness_pct: i32,
) {
    let led_count = out.len();
    if led_count == 0 {
        return;
    }
    let bright = brightness_pct.clamp(0, 100) as f64 / 100.0;

    if snap.is_completed_pulse {
        let pulse = 0.35 + 0.65 * (time_sec * PI * 2.5).sin().abs();
        out.fill(RgbColor::new(16, 255, 110).scale(pulse * bright));
        return;
    }

    let (c_start, c_end) = match snap.category {
        ProgressCategory::Download => (RgbColor::new(0, 175, 255), RgbColor::new(0, 245, 220)),
        ProgressCategory::FileTransfer => (RgbColor::new(12, 215, 95), RgbColor::new(120, 255, 165)),
        ProgressCategory::Render => (RgbColor::new(255, 105, 0), RgbColor::new(255, 24, 125)),
        ProgressCategory::Archive => (RgbColor::new(150, 55, 255), RgbColor::new(0, 215, 255)),
        _ => (RgbColor::new(255, 35, 65), RgbColor::new(0, 220, 255)),
    };
    let track_bg = c_start.scale(0.05 * bright);

    if snap.is_indeterminate {
        let ping = 0.5 + 0.5 * (time_sec * 3.2).sin();
        let center = ping * (led_count - 1) as f64;
        for logical in 0..led_count {
            let dist = (logical as f64 - center).abs();
            let intensity = (-(dist * dist) / 4.5).exp();
            let col = track_bg.lerp(c_start.lerp(c_end, ping).scale(bright), intensity);
            let phys = if bottom_to_top {
                led_count - 1 - logical
            } else {
                logical
            };
            out[phys] = col;
        }
        return;
    }

    let filled = (snap.percent / 100.0).clamp(0.0, 1.0) * led_count as f64;
    let eff_filled = (0.45 + 0.35 * (0.5 + 0.5 * (time_sec * 5.0).sin())).max(filled);
    let scan_pos = (time_sec * 3.8) % (eff_filled + 1.5).max(1.0);

    for logical in 0..led_count {
        let grad_t = if led_count <= 1 {
            0.0
        } else {
            logical as f64 / (led_count - 1) as f64
        };
        let bar_col = c_start.lerp(c_end, grad_t);
        let cov = (eff_filled - logical as f64).clamp(0.0, 1.0);
        let pixel = if cov <= 0.0 {
            track_bg
        } else {
            let dist_scan = (logical as f64 - scan_pos).abs();
            let shimmer = if dist_scan < 1.6 {
                ((dist_scan / 1.6) * (PI / 2.0)).cos() * 0.45
            } else {
                0.0
            };
            let boosted = bar_col.lerp(RgbColor::new(255, 255, 255), shimmer * cov);
            track_bg.lerp(boosted.scale(bright), cov)
        };
        let phys = if bottom_to_top {
            led_count - 1 - logical
        } else {
            logical
        };
        out[phys] = pixel;
    }
}

fn find_pids_by_name(exe_name: &str) -> Vec<u32> {
    let mut pids = Vec::new();
    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) if !h.is_invalid() => h,
        _ => return pids,
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            let name = crate::util::from_wide_slice(&entry.szExeFile);
            if name.eq_ignore_ascii_case(exe_name) {
                pids.push(entry.th32ProcessID);
            }
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    unsafe {
        let _ = CloseHandle(snap);
    }
    pids
}

fn read_steam_registry_apps() -> (Vec<String>, HashMap<String, bool>, HashMap<String, String>) {
    let mut active_ids = Vec::new();
    let mut known_states = HashMap::new();
    let mut app_names = HashMap::new();

    let key_path = to_wide_null(r"Software\Valve\Steam\Apps");
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key_path.as_ptr()), None, KEY_READ, &mut hkey) }.is_err() {
        return (active_ids, known_states, app_names);
    }

    let mut idx = 0u32;
    let mut name_buf = [0u16; 128];
    loop {
        let mut name_len = name_buf.len() as u32;
        if unsafe {
            RegEnumKeyExW(
                hkey,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        }
        .is_err()
        {
            break;
        }
        idx += 1;
        let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let key_lower = sub_name.to_ascii_lowercase();
        let sub_wide = to_wide_null(&sub_name);
        let mut sub_key = HKEY::default();
        if unsafe { RegOpenKeyExW(hkey, PCWSTR(sub_wide.as_ptr()), None, KEY_READ, &mut sub_key) }.is_ok() {
            if let Some(game) = reg_read_string(sub_key, "Name")
                && !game.trim().is_empty()
            {
                app_names.insert(key_lower.clone(), game);
            }
            if let Some(upd) = reg_read_dword(sub_key, "Updating") {
                let is_upd = upd != 0;
                known_states.insert(key_lower, is_upd);
                if is_upd {
                    active_ids.push(sub_name);
                }
            }
            unsafe {
                let _ = RegCloseKey(sub_key);
            }
        }
    }

    unsafe {
        let _ = RegCloseKey(hkey);
    }
    (active_ids, known_states, app_names)
}

fn reg_read_string(hkey: HKEY, value: &str) -> Option<String> {
    let val_w = to_wide_null(value);
    let mut buf = [0u16; 260];
    let mut size = (buf.len() * 2) as u32;
    let res = unsafe {
        RegGetValueW(
            hkey,
            None,
            PCWSTR(val_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if res.is_ok() {
        Some(crate::util::from_wide_slice(&buf))
    } else {
        None
    }
}

fn reg_read_dword(hkey: HKEY, value: &str) -> Option<u32> {
    let val_w = to_wide_null(value);
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let res = unsafe {
        RegGetValueW(
            hkey,
            None,
            PCWSTR(val_w.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if res.is_ok() { Some(data) } else { None }
}

fn get_steam_install_path() -> Option<PathBuf> {
    let cu_path = to_wide_null(r"Software\Valve\Steam");
    let mut hk = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(cu_path.as_ptr()), None, KEY_READ, &mut hk) }.is_ok() {
        let v = reg_read_string(hk, "SteamPath");
        unsafe {
            let _ = RegCloseKey(hk);
        }
        if let Some(p) = v
            && !p.trim().is_empty()
        {
            return Some(PathBuf::from(p.replace('/', "\\")));
        }
    }
    let lm_path = to_wide_null(r"SOFTWARE\WOW6432Node\Valve\Steam");
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(lm_path.as_ptr()), None, KEY_READ, &mut hk) }.is_ok() {
        let v = reg_read_string(hk, "InstallPath");
        unsafe {
            let _ = RegCloseKey(hk);
        }
        if let Some(p) = v
            && !p.trim().is_empty()
        {
            return Some(PathBuf::from(p));
        }
    }
    None
}

fn get_steam_library_paths(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    let vdf = root.join("steamapps").join("libraryfolders.vdf");
    let Ok(text) = fs::read_to_string(vdf) else {
        return out;
    };
    for line in text.lines() {
        if let Some(val) = parse_acf_string(line, "path") {
            let norm = val.replace(r"\\", r"\");
            let pb = PathBuf::from(&norm);
            if pb.exists() && !out.iter().any(|p| p.to_string_lossy().eq_ignore_ascii_case(&norm)) {
                out.push(pb);
            }
        }
    }
    out
}

fn parse_acf_string(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut search = text;
    while let Some(pos) = search.find(&needle) {
        let after = search[pos + needle.len()..].trim_start();
        if let Some(rest) = after.strip_prefix('"')
            && let Some(end) = rest.find('"')
        {
            return Some(rest[..end].to_string());
        }
        search = &search[pos + needle.len()..];
    }
    None
}

fn parse_acf_u64(text: &str, key: &str) -> u64 {
    parse_acf_string(text, key)
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0)
}

fn get_window_text(hwnd: HWND, pre_len: i32) -> String {
    if pre_len <= 0 || pre_len > 512 {
        return String::new();
    }
    let mut buf = vec![0u16; pre_len as usize + 1];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if n <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

fn get_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    if n <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..n as usize])
    }
}
