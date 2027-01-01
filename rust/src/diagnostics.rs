use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_ENTRIES: usize = 256;
const EMBEDDED_COMPAT_JSON: &str = include_str!("compatibility.json");

#[derive(Debug, Clone, serde::Deserialize)]
#[allow(dead_code)]
pub struct CompatibilityEntry {
    pub id: String,
    pub display_name: String,
    pub driver_family: String,
    #[serde(rename = "match")]
    pub match_rule: String,
    pub status: String,
    pub supported_features: Vec<String>,
    pub known_limitations: Vec<String>,
}

/// Loads embedded compatibility metadata (optionally overridden by `compatibility.json` beside EXE).
pub fn load_compatibility_db() -> Vec<CompatibilityEntry> {
    let external = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("compatibility.json")))
        .and_then(|p| fs::read_to_string(p).ok());
    external
        .as_deref()
        .and_then(|t| serde_json::from_str::<Vec<CompatibilityEntry>>(t).ok())
        .filter(|v| !v.is_empty())
        .or_else(|| serde_json::from_str::<Vec<CompatibilityEntry>>(EMBEDDED_COMPAT_JSON).ok())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ErrorCategory {
    DeviceNotFound,
    DeviceBusy,
    AccessDenied,
    ProbeMismatch,
    InitFailed,
    WriteTimeout,
    InvalidZone,
    UnsupportedOperation,
    ConfigInvalid,
}

impl ErrorCategory {
    pub fn code(self) -> &'static str {
        match self {
            Self::DeviceNotFound => "DEVICE_NOT_FOUND",
            Self::DeviceBusy => "DEVICE_BUSY",
            Self::AccessDenied => "ACCESS_DENIED",
            Self::ProbeMismatch => "PROBE_MISMATCH",
            Self::InitFailed => "INIT_FAILED",
            Self::WriteTimeout => "WRITE_TIMEOUT",
            Self::InvalidZone => "INVALID_ZONE",
            Self::UnsupportedOperation => "UNSUPPORTED_OPERATION",
            Self::ConfigInvalid => "CONFIG_INVALID",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum CompatibilityStatus {
    Verified,
    Tested,
    Experimental,
    DetectedOnly,
    Unsupported,
}

impl CompatibilityStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Verified => "Verified",
            Self::Tested => "Tested",
            Self::Experimental => "Experimental",
            Self::DetectedOnly => "Detected only",
            Self::Unsupported => "Unsupported",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub timestamp_secs: u64,
    pub level: LogLevel,
    pub module: &'static str,
    pub event: &'static str,
    pub controller_id: Option<String>,
    pub category: Option<ErrorCategory>,
    pub message: String,
}

static LOG_RING: OnceLock<Mutex<VecDeque<LogEntry>>> = OnceLock::new();

fn ring() -> &'static Mutex<VecDeque<LogEntry>> {
    LOG_RING.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_LOG_ENTRIES)))
}

pub fn log_event(
    level: LogLevel,
    module: &'static str,
    event: &'static str,
    controller_id: Option<&str>,
    category: Option<ErrorCategory>,
    message: impl Into<String>,
) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let entry = LogEntry {
        timestamp_secs: ts,
        level,
        module,
        event,
        controller_id: controller_id.map(str::to_string),
        category,
        message: message.into(),
    };
    if let Ok(mut q) = ring().lock() {
        if q.len() >= MAX_LOG_ENTRIES {
            q.pop_front();
        }
        q.push_back(entry);
    }
}

pub fn recent_logs(limit: usize) -> Vec<LogEntry> {
    let Ok(q) = ring().lock() else {
        return Vec::new();
    };
    q.iter().rev().take(limit).cloned().collect()
}

#[derive(Debug, Clone)]
pub struct HardwareCandidateReport {
    pub kind: &'static str, // "HID" or "GPU I2C"
    pub identifier: String, // e.g., "1462:7C95" or "GPU #0"
    pub usage_page: u16,
    pub usage: u16,
    pub input_len: u16,
    pub output_len: u16,
    pub feature_len: u16,
    pub matched_driver: Option<String>,
    pub init_status: String, // "ready" / "failed" / "not attempted" / "unsupported"
    pub compatibility: CompatibilityStatus,
    pub zones: usize,
    pub error_category: Option<ErrorCategory>,
    pub note: String,
}

#[derive(Debug, Clone)]
pub struct DiagnosticReport {
    pub version: &'static str,
    pub build_type: &'static str,
    pub arch: &'static str,
    pub windows_ver: String,
    pub schema_version: u32,
    pub motherboard: String,
    pub gpu: String,
    pub nvapi_available: bool,
    pub controller_count: usize,
    pub ready_zones: usize,
    pub config_status: String,
    pub backup_available: bool,
    pub candidates: Vec<HardwareCandidateReport>,
    pub recent_error: Option<String>,
    pub logs: Vec<LogEntry>,
    pub notes: String,
}

impl DiagnosticReport {
    /// Formats a privacy-safe plain-text report (omits usernames, personal paths, and unrelated processes).
    pub fn format_text(&self) -> String {
        let mut out = String::with_capacity(2048);
        out.push_str("SpiderRGB Studio Diagnostic Report\n");
        out.push_str("==================================\n");
        out.push_str("Application\n");
        out.push_str(&format!("  Version:             {}\n", self.version));
        out.push_str(&format!("  Build:               {}\n", self.build_type));
        out.push_str(&format!("  Architecture:        {}\n", self.arch));
        out.push_str(&format!("  Windows:             {}\n", self.windows_ver));
        out.push_str(&format!("  Config schema:       v{}\n\n", self.schema_version));

        out.push_str("System\n");
        out.push_str(&format!("  Motherboard:         {}\n", self.motherboard));
        out.push_str(&format!("  GPU:                 {}\n", self.gpu));
        out.push_str(&format!(
            "  NvAPI telemetry:     {}\n\n",
            if self.nvapi_available { "available" } else { "unavailable" }
        ));

        out.push_str("Hardware candidates\n");
        if self.candidates.is_empty() {
            out.push_str("  (none matching vendor RGB or GPU I2C signatures)\n\n");
        } else {
            for (i, c) in self.candidates.iter().enumerate() {
                out.push_str(&format!("  [{}] {} candidate\n", i + 1, c.kind));
                out.push_str(&format!("      Identifier:       {}\n", c.identifier));
                if c.kind == "HID" {
                    out.push_str(&format!("      Usage page:       0x{:04X}\n", c.usage_page));
                    out.push_str(&format!("      Usage:            0x{:04X}\n", c.usage));
                    out.push_str(&format!("      Input length:     {} bytes\n", c.input_len));
                    out.push_str(&format!("      Output length:    {} bytes\n", c.output_len));
                    out.push_str(&format!("      Feature length:   {} bytes\n", c.feature_len));
                }
                out.push_str(&format!(
                    "      Matched driver:   {}\n",
                    c.matched_driver.as_deref().unwrap_or("none")
                ));
                out.push_str(&format!("      Compatibility:    {}\n", c.compatibility.label()));
                out.push_str(&format!("      Init status:      {}\n", c.init_status));
                out.push_str(&format!("      Zones:            {}\n", c.zones));
                if let Some(err) = c.error_category {
                    out.push_str(&format!("      Error category:   {}\n", err.code()));
                }
                if !c.note.is_empty() {
                    out.push_str(&format!("      Note:             {}\n", c.note));
                }
            }
            out.push('\n');
        }

        out.push_str("Runtime\n");
        out.push_str(&format!("  Controller count:    {}\n", self.controller_count));
        out.push_str(&format!("  Ready zones:         {}\n", self.ready_zones));
        out.push_str(&format!(
            "  Recent error:        {}\n\n",
            self.recent_error.as_deref().unwrap_or("none")
        ));

        out.push_str("Configuration\n");
        out.push_str(&format!("  Parse status:        {}\n", self.config_status));
        out.push_str(&format!(
            "  Backup available:    {}\n\n",
            if self.backup_available { "yes" } else { "no" }
        ));

        if !self.logs.is_empty() {
            out.push_str("Recent events (newest first)\n");
            for entry in self.logs.iter().take(20) {
                let cid = entry
                    .controller_id
                    .as_deref()
                    .map(|s| format!(" [{s}]"))
                    .unwrap_or_default();
                let cat = entry
                    .category
                    .map(|c| format!(" ({})", c.code()))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "  {} [{}] {}/{}{}{}: {}\n",
                    entry.timestamp_secs,
                    entry.level.as_str(),
                    entry.module,
                    entry.event,
                    cid,
                    cat,
                    entry.message
                ));
            }
            out.push('\n');
        }

        out.push_str("Notes\n");
        out.push_str(&format!("  {}\n", self.notes));
        out
    }
}

pub fn default_diag_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        return dir.join("spiderrgb_diag.txt");
    }
    PathBuf::from("spiderrgb_diag.txt")
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProbeCandidateJson {
    pub kind: &'static str,
    pub identifier: String,
    pub usage_page: String,
    pub usage: String,
    pub input_len: u16,
    pub output_len: u16,
    pub feature_len: u16,
    pub matched_driver: Option<String>,
    pub status: String,
    pub compatibility: &'static str,
    pub zones: usize,
    pub error_category: Option<&'static str>,
    pub note: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProbeReportJson {
    pub format: &'static str,
    pub schema_version: u32,
    pub app_version: &'static str,
    pub arch: &'static str,
    pub windows: String,
    pub motherboard: String,
    pub gpu: String,
    pub nvapi_available: bool,
    pub controller_count: usize,
    pub ready_zones: usize,
    pub candidates: Vec<ProbeCandidateJson>,
}

impl DiagnosticReport {
    pub fn to_probe_json(&self) -> ProbeReportJson {
        ProbeReportJson {
            format: "spiderrgb_probe",
            schema_version: 1,
            app_version: self.version,
            arch: self.arch,
            windows: self.windows_ver.clone(),
            motherboard: self.motherboard.clone(),
            gpu: self.gpu.clone(),
            nvapi_available: self.nvapi_available,
            controller_count: self.controller_count,
            ready_zones: self.ready_zones,
            candidates: self
                .candidates
                .iter()
                .map(|c| ProbeCandidateJson {
                    kind: c.kind,
                    identifier: c.identifier.clone(),
                    usage_page: format!("0x{:04X}", c.usage_page),
                    usage: format!("0x{:04X}", c.usage),
                    input_len: c.input_len,
                    output_len: c.output_len,
                    feature_len: c.feature_len,
                    matched_driver: c.matched_driver.clone(),
                    status: c.init_status.clone(),
                    compatibility: c.compatibility.label(),
                    zones: c.zones,
                    error_category: c.error_category.map(|e| e.code()),
                    note: c.note.clone(),
                })
                .collect(),
        }
    }
}

pub fn default_probe_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        return dir.join("spiderrgb_probe.json");
    }
    PathBuf::from("spiderrgb_probe.json")
}

pub fn export_probe_json(report: &DiagnosticReport) -> Result<PathBuf, String> {
    let path = default_probe_path();
    let json = serde_json::to_string_pretty(&report.to_probe_json())
        .map_err(|e| format!("Serialize failed: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json.as_bytes()).map_err(|e| format!("Write failed: {e}"))?;
    if fs::rename(&tmp, &path).is_err() {
        fs::write(&path, json.as_bytes()).map_err(|e| format!("Write failed: {e}"))?;
        let _ = fs::remove_file(&tmp);
    }
    Ok(path)
}

pub fn export_diagnostic_report(report: &DiagnosticReport) -> Result<PathBuf, String> {
    let path = default_diag_path();
    let txt = report.format_text();
    let tmp = path.with_extension("txt.tmp");
    fs::write(&tmp, txt.as_bytes()).map_err(|e| format!("Write failed: {e}"))?;
    if fs::rename(&tmp, &path).is_err() {
        fs::write(&path, txt.as_bytes()).map_err(|e| format!("Write failed: {e}"))?;
        let _ = fs::remove_file(&tmp);
    }
    let _ = export_probe_json(report);
    Ok(path)
}

pub fn read_windows_version_label() -> String {
    use crate::util::{from_wide_slice, to_wide_null};
    use windows::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegGetValueW, RegOpenKeyExW,
    };
    use windows::core::PCWSTR;

    let sk = to_wide_null(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let mut hk = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(sk.as_ptr()), None, KEY_READ, &mut hk) }
        .is_err()
    {
        return "Windows (unavailable)".into();
    }
    let read_val = |name: &str| -> String {
        let vw = to_wide_null(name);
        let mut buf = [0u16; 128];
        let mut sz = (buf.len() * 2) as u32;
        let ok = unsafe {
            RegGetValueW(
                hk,
                None,
                PCWSTR(vw.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut sz),
            )
        }
        .is_ok();
        if ok {
            from_wide_slice(&buf).trim().to_string()
        } else {
            String::new()
        }
    };
    let prod = read_val("ProductName");
    let disp = read_val("DisplayVersion");
    let build = read_val("CurrentBuild");
    unsafe {
        let _ = RegCloseKey(hk);
    }
    if prod.is_empty() && build.is_empty() {
        "Windows (unavailable)".into()
    } else {
        format!("{prod} {disp} (build {build})").trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_report_formats_and_excludes_username() {
        let user = std::env::var("USERNAME").unwrap_or_default();
        let rep = DiagnosticReport {
            version: "2.0.0",
            build_type: "test",
            arch: "x86_64",
            windows_ver: "Windows 11 (build 26100)".into(),
            schema_version: 1,
            motherboard: "MSI B550M-P".into(),
            gpu: "NVIDIA RTX 2070 SUPER".into(),
            nvapi_available: true,
            controller_count: 1,
            ready_zones: 3,
            config_status: "valid".into(),
            backup_available: true,
            candidates: vec![HardwareCandidateReport {
                kind: "HID",
                identifier: "1462:7C95".into(),
                usage_page: 0x0001,
                usage: 0x0000,
                input_len: 185,
                output_len: 185,
                feature_len: 185,
                matched_driver: Some("MSI Mystic Light".into()),
                init_status: "ready".into(),
                compatibility: CompatibilityStatus::Tested,
                zones: 5,
                error_category: None,
                note: String::new(),
            }],
            recent_error: None,
            logs: Vec::new(),
            notes: "Passive scan completed without lighting writes.".into(),
        };
        let txt = rep.format_text();
        assert!(txt.contains("1462:7C95"));
        assert!(txt.contains("MSI Mystic Light"));
        assert!(txt.contains("Config schema:       v1"));
        assert!(txt.contains("Backup available:    yes"));
        if !user.is_empty() && user.len() > 2 {
            assert!(!txt.contains(&user), "diagnostic output must not leak USERNAME");
        }
        let compat = load_compatibility_db();
        assert!(compat.len() >= 6);
        assert!(compat.iter().any(|e| e.id == "asus_aura_usb"));
        assert!(compat.iter().any(|e| e.id == "openrgb_sdk_bridge"));
    }
}
