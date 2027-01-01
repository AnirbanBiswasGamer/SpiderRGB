use crate::audio::{self, AudioFrameSnapshot, AudioVisualizer};
use crate::diagnostics::{
    self, CompatibilityStatus, DiagnosticReport, ErrorCategory, HardwareCandidateReport, LogLevel,
    log_event,
};
use crate::drivers::{
    ControllerCapabilities, ControllerDescriptor, NvTelemetrySource, RgbController, ZoneDescriptor,
    ZoneKind, probe_all_controllers_with_options,
};
use crate::hardware_db::{HardwareDatabase, SystemHardwareInfo};
use crate::progress::{self, ProgressCategory, ProgressMonitor, ProgressSnapshot};
use crate::system_monitor::{self, FocusScene, IdleTelemetryMode, SystemMonitor, SystemTelemetrySnapshot};
use crate::util::{RgbColor, default_state_path, frac, hsv_to_rgb};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum EffectType {
    Custom,
    #[default]
    Solid,
    RainbowWave,
    TwoToneFlow,
    Breathing,
    Comet,
    CyberPulse,
    Fire,
    MusicSpectrum,
    MusicBassPulse,
    MusicMeter,
    Off,
}

impl EffectType {
    pub const ALL: &[(EffectType, &str)] = &[
        (Self::Custom, "Custom / Paint"),
        (Self::Solid, "Solid Color"),
        (Self::RainbowWave, "Rainbow Wave"),
        (Self::TwoToneFlow, "Two-Tone Flow"),
        (Self::Breathing, "Breathing"),
        (Self::Comet, "Comet / Meteor"),
        (Self::CyberPulse, "Cyber Pulse"),
        (Self::Fire, "Fire"),
        (Self::MusicSpectrum, "Music: 15-Band Spectrum"),
        (Self::MusicBassPulse, "Music: Bass Beat Pulse"),
        (Self::MusicMeter, "Music: Volume VU Meter"),
        (Self::Off, "Off"),
    ];

    pub fn label(self) -> &'static str {
        for &(m, l) in Self::ALL {
            if m == self {
                return l;
            }
        }
        "Solid Color"
    }

    pub fn is_music(self) -> bool {
        matches!(
            self,
            Self::MusicSpectrum | Self::MusicBassPulse | Self::MusicMeter
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ComponentConfig {
    pub mode: EffectType,
    pub primary_color: RgbColor,
    pub secondary_color: RgbColor,
    pub brightness: i32,
    pub speed: i32,
    pub reverse: bool,
    pub custom_leds: Vec<RgbColor>,
}

impl Default for ComponentConfig {
    fn default() -> Self {
        Self {
            mode: EffectType::Off,
            primary_color: RgbColor::new(255, 24, 48),
            secondary_color: RgbColor::new(0, 220, 255),
            brightness: 100,
            speed: 45,
            reverse: false,
            custom_leds: Vec::new(),
        }
    }
}

impl ComponentConfig {
    fn new(mode: EffectType, p: RgbColor, s: RgbColor, brightness: i32, speed: i32) -> Self {
        Self {
            mode,
            primary_color: p,
            secondary_color: s,
            brightness,
            speed,
            reverse: false,
            custom_leds: Vec::new(),
        }
    }

    fn off() -> Self {
        Self::default()
    }

    pub fn ensure_led_count(&mut self, led_count: usize) {
        if self.custom_leds.len() == led_count {
            return;
        }
        let mut next = Vec::with_capacity(led_count);
        for i in 0..led_count {
            next.push(
                self.custom_leds
                    .get(i)
                    .copied()
                    .unwrap_or(self.primary_color),
            );
        }
        self.custom_leds = next;
    }
}

/// User configuration saved per passive header / zone (from the Setup Wizard).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct ZoneOverride {
    pub display_name: Option<String>,
    pub model_id: Option<String>,
    pub model_label: Option<String>,
    pub led_count: Option<usize>,
    pub per_unit_leds: usize,
    pub quantity: usize,
    pub daisy_chained: bool,
    pub kind: Option<ZoneKind>,
    pub hidden: bool,
    pub configured: bool,
}

/// Effective runtime info for a detected RGB zone (hardware descriptor merged with user override).
#[derive(Debug, Clone)]
pub struct ZoneInfo {
    pub id: String,
    pub controller_id: String,
    pub name: String,
    pub short_label: String,
    pub subtitle: String,
    pub kind: ZoneKind,
    pub led_count: usize,
    pub max_led_count: usize,
    pub is_passive_header: bool,
    pub configured: bool,
    pub hidden: bool,
    #[allow(dead_code)]
    pub model_label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigLoadStatus {
    NotFound,
    Valid,
    RecoveredFromBackup,
    Invalid,
}

impl ConfigLoadStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::NotFound => "not found (unconfigured)",
            Self::Valid => "valid",
            Self::RecoveredFromBackup => "recovered from backup",
            Self::Invalid => "invalid",
        }
    }
}

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone)]
pub struct ControllerInfo {
    pub id: String,
    pub name: String,
    pub driver_family: String,
    pub compatibility: CompatibilityStatus,
    pub capabilities: ControllerCapabilities,
    pub detail: String,
    pub enabled: bool,
    pub zone_count: usize,
    pub configured_zones: usize,
    pub needs_setup: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct StateFileModel {
    pub schema_version: u32,
    pub auto_case_progress_overlay: bool,
    pub progress_bottom_to_top: bool,
    pub idle_telemetry_mode: IdleTelemetryMode,
    pub mirror_progress_to_cooler_ring: bool,
    pub gpu_thermal_alert_on_ring: bool,
    // Universal user-selectable target zones (None = regular RGB mode / disabled)
    pub progress_zone_id: Option<String>,
    pub progress_mirror_zone_id: Option<String>,
    pub telemetry_zone_id: Option<String>,
    pub thermal_alert_zone_id: Option<String>,
    pub auto_focus_profiles: bool,
    pub media_fullscreen_preset: String,
    pub gaming_preset: String,
    pub minimize_to_tray_on_close: bool,
    pub lighting_enabled: bool,
    pub music_reactive_enabled: bool,
    pub telemetry_enabled: bool,
    pub pipe_server_enabled: bool,
    pub openrgb_bridge_enabled: bool,
    pub openrgb_host: String,
    pub auto_update_check: bool,
    pub last_seen_version: Option<String>,
    pub has_configured_controllers: bool,
    pub enabled_controllers: HashMap<String, bool>,
    pub zone_overrides: HashMap<String, ZoneOverride>,
    pub components: HashMap<String, ComponentConfig>,
    pub custom_presets: HashMap<String, HashMap<String, ComponentConfig>>,
    pub active_profile_name: Option<String>,
}

impl Default for StateFileModel {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            auto_case_progress_overlay: false,
            progress_bottom_to_top: true,
            idle_telemetry_mode: IdleTelemetryMode::Off,
            mirror_progress_to_cooler_ring: false,
            gpu_thermal_alert_on_ring: false,
            progress_zone_id: None,
            progress_mirror_zone_id: None,
            telemetry_zone_id: None,
            thermal_alert_zone_id: None,
            auto_focus_profiles: false,
            media_fullscreen_preset: "All Off".into(),
            gaming_preset: "Cyberpunk Neon".into(),
            minimize_to_tray_on_close: false,
            lighting_enabled: false,
            music_reactive_enabled: false,
            telemetry_enabled: false,
            pipe_server_enabled: false,
            openrgb_bridge_enabled: false,
            openrgb_host: crate::openrgb_bridge::DEFAULT_OPENRGB_ADDR.into(),
            auto_update_check: true,
            last_seen_version: None,
            has_configured_controllers: false,
            enabled_controllers: HashMap::new(),
            zone_overrides: HashMap::new(),
            components: HashMap::new(),
            custom_presets: HashMap::new(),
            active_profile_name: None,
        }
    }
}

pub const BUILT_IN_PRESET_NAMES: &[&str] = &[
    "Spider Red & Cyan",
    "Music Party",
    "Cyberpunk Neon",
    "Aurora Borealis",
    "Solar Flare",
    "Stealth White",
    "All Off",
];

fn make_dynamic_preset(name: &str, zones: &[ZoneInfo]) -> Option<HashMap<String, ComponentConfig>> {
    if !BUILT_IN_PRESET_NAMES.contains(&name) {
        return None;
    }
    let mut map = HashMap::new();
    for z in zones {
        let mut cfg = match (name, z.kind) {
            ("All Off", _) => ComponentConfig::off(),
            ("Spider Red & Cyan", ZoneKind::Strip) => ComponentConfig::new(EffectType::Solid, RgbColor::new(255, 22, 42), RgbColor::new(0, 220, 255), 100, 45),
            ("Spider Red & Cyan", ZoneKind::Ring) => ComponentConfig::new(EffectType::Comet, RgbColor::new(0, 220, 255), RgbColor::new(255, 22, 42), 100, 50),
            ("Spider Red & Cyan", ZoneKind::Logo) => ComponentConfig::new(EffectType::Solid, RgbColor::new(255, 255, 255), RgbColor::new(255, 22, 42), 100, 45),
            ("Spider Red & Cyan", ZoneKind::Mouse) => ComponentConfig::new(EffectType::Solid, RgbColor::new(0, 220, 255), RgbColor::new(255, 22, 42), 100, 40),
            ("Spider Red & Cyan", ZoneKind::Board | ZoneKind::Accent) => ComponentConfig::off(),
            ("Spider Red & Cyan", _) => ComponentConfig::new(EffectType::Solid, RgbColor::new(255, 22, 42), RgbColor::new(0, 220, 255), 100, 45),

            ("Cyberpunk Neon", ZoneKind::Ring) => ComponentConfig::new(EffectType::RainbowWave, RgbColor::new(0, 240, 255), RgbColor::new(255, 0, 128), 100, 60),
            ("Cyberpunk Neon", ZoneKind::Fan) => ComponentConfig::new(EffectType::Breathing, RgbColor::new(255, 0, 128), RgbColor::new(0, 240, 255), 100, 50),
            ("Cyberpunk Neon", ZoneKind::GpuBar) => ComponentConfig::new(EffectType::TwoToneFlow, RgbColor::new(255, 0, 128), RgbColor::new(0, 240, 255), 100, 45),
            ("Cyberpunk Neon", ZoneKind::Logo | ZoneKind::Mouse | ZoneKind::Keyboard) => ComponentConfig::new(EffectType::Solid, RgbColor::new(0, 240, 255), RgbColor::new(255, 0, 128), 100, 45),
            ("Cyberpunk Neon", ZoneKind::Board | ZoneKind::Accent) => ComponentConfig::off(),
            ("Cyberpunk Neon", _) => ComponentConfig::new(EffectType::CyberPulse, RgbColor::new(255, 0, 128), RgbColor::new(0, 240, 255), 100, 55),

            ("Aurora Borealis", ZoneKind::Ring) => ComponentConfig::new(EffectType::TwoToneFlow, RgbColor::new(90, 80, 255), RgbColor::new(0, 255, 160), 100, 40),
            ("Aurora Borealis", ZoneKind::Fan) => ComponentConfig::new(EffectType::Breathing, RgbColor::new(0, 255, 160), RgbColor::new(90, 80, 255), 95, 30),
            ("Aurora Borealis", ZoneKind::Logo) => ComponentConfig::new(EffectType::Solid, RgbColor::new(180, 255, 240), RgbColor::new(90, 80, 255), 100, 30),
            ("Aurora Borealis", ZoneKind::Mouse | ZoneKind::Keyboard) => ComponentConfig::new(EffectType::Solid, RgbColor::new(0, 255, 160), RgbColor::new(90, 80, 255), 100, 30),
            ("Aurora Borealis", ZoneKind::Board | ZoneKind::Accent) => ComponentConfig::off(),
            ("Aurora Borealis", _) => ComponentConfig::new(EffectType::TwoToneFlow, RgbColor::new(0, 255, 160), RgbColor::new(90, 80, 255), 100, 35),

            ("Solar Flare", ZoneKind::Fan) => ComponentConfig::new(EffectType::Breathing, RgbColor::new(255, 120, 10), RgbColor::new(255, 40, 0), 100, 50),
            ("Solar Flare", ZoneKind::Logo) => ComponentConfig::new(EffectType::Solid, RgbColor::new(255, 210, 80), RgbColor::new(255, 80, 0), 100, 50),
            ("Solar Flare", ZoneKind::Mouse | ZoneKind::Keyboard) => ComponentConfig::new(EffectType::Solid, RgbColor::new(255, 120, 10), RgbColor::new(255, 210, 80), 100, 50),
            ("Solar Flare", ZoneKind::Board | ZoneKind::Accent) => ComponentConfig::off(),
            ("Solar Flare", _) => ComponentConfig::new(EffectType::Fire, RgbColor::new(255, 95, 10), RgbColor::new(255, 200, 30), 100, 55),

            ("Music Party", ZoneKind::Ring) => ComponentConfig::new(EffectType::MusicSpectrum, RgbColor::new(165, 50, 255), RgbColor::new(0, 255, 180), 100, 50),
            ("Music Party", ZoneKind::Fan | ZoneKind::GpuBar) => ComponentConfig::new(EffectType::MusicBassPulse, RgbColor::new(0, 220, 255), RgbColor::new(255, 0, 128), 100, 50),
            ("Music Party", ZoneKind::Logo) => ComponentConfig::new(EffectType::Solid, RgbColor::new(255, 255, 255), RgbColor::new(0, 220, 255), 100, 50),
            ("Music Party", ZoneKind::Mouse | ZoneKind::Keyboard) => ComponentConfig::new(EffectType::MusicMeter, RgbColor::new(0, 255, 160), RgbColor::new(255, 40, 90), 100, 50),
            ("Music Party", ZoneKind::Accent) => ComponentConfig::off(),
            ("Music Party", _) => ComponentConfig::new(EffectType::MusicSpectrum, RgbColor::new(0, 220, 255), RgbColor::new(255, 0, 128), 100, 50),

            ("Stealth White", ZoneKind::Board | ZoneKind::Accent) => ComponentConfig::off(),
            ("Stealth White", ZoneKind::Logo) => ComponentConfig::new(EffectType::Solid, RgbColor::new(255, 255, 255), RgbColor::new(235, 240, 255), 95, 45),
            ("Stealth White", _) => ComponentConfig::new(EffectType::Solid, RgbColor::new(235, 240, 255), RgbColor::new(210, 225, 255), 85, 45),
            _ => ComponentConfig::off(),
        };
        cfg.ensure_led_count(z.led_count);
        map.insert(z.id.clone(), cfg);
    }
    Some(map)
}

fn build_zone_info(desc: &ZoneDescriptor, ov: Option<&ZoneOverride>) -> ZoneInfo {
    let custom_name = ov.and_then(|o| o.display_name.as_deref()).map(str::trim).filter(|s| !s.is_empty());
    let name = custom_name.unwrap_or(&desc.default_name).to_string();
    let short_label = if let Some(cn) = custom_name {
        cn.chars().take(16).collect()
    } else {
        desc.short_label.clone()
    };
    let led_count = ov
        .and_then(|o| o.led_count)
        .unwrap_or(desc.default_led_count)
        .clamp(1, desc.max_led_count.max(1));
    let kind = ov.and_then(|o| o.kind).unwrap_or(desc.kind);
    let model_label = ov.and_then(|o| o.model_label.clone());
    let subtitle = if let Some(ml) = &model_label {
        format!("{ml} • {led_count} LED{}", if led_count == 1 { "" } else { "s" })
    } else if desc.is_passive_header && !ov.map(|o| o.configured).unwrap_or(false) {
        format!("Passive • {led_count} LED{} • Needs setup", if led_count == 1 { "" } else { "s" })
    } else {
        desc.subtitle.clone()
    };
    ZoneInfo {
        id: desc.id.clone(),
        controller_id: desc.controller_id.clone(),
        name,
        short_label,
        subtitle,
        kind,
        led_count,
        max_led_count: desc.max_led_count,
        is_passive_header: desc.is_passive_header,
        configured: ov.map(|o| o.configured).unwrap_or(!desc.is_passive_header),
        hidden: ov.map(|o| o.hidden).unwrap_or(false),
        model_label,
    }
}

struct EngineCore {
    state: StateFileModel,
    config_status: ConfigLoadStatus,
    sys_info: SystemHardwareInfo,
    raw_controllers: Vec<ControllerDescriptor>,
    candidates: Vec<HardwareCandidateReport>,
    nvapi_available: bool,
    pending_new_controllers: Vec<(String, String)>,
    controller_errors: HashMap<String, String>,
    zones: Vec<ZoneInfo>,
    undo_stack: Vec<HashMap<String, ComponentConfig>>,
    last_notice: Option<(String, bool)>,
    last_error: Option<String>,
    focus_override: Option<HashMap<String, ComponentConfig>>,
    active_focus_label: String,
    last_focus_scene: FocusScene,
    latest_frames: HashMap<String, Vec<RgbColor>>,
    latest_telemetry: SystemTelemetrySnapshot,
    off_sent: HashMap<String, bool>,
    identify_zone: Option<(String, f64)>,      // (zone_id, expires_sec)
    calibration_zone: Option<(String, usize)>, // (zone_id, lit_count)
    state_dirty: bool,
    last_mutation_sec: f64,
    wake_seq: u64,
    stop: bool,
}

impl EngineCore {
    fn rebuild_zones(&mut self) {
        let mut zones = Vec::new();
        for c in &self.raw_controllers {
            for zd in &c.zones {
                let ov = self.state.zone_overrides.get(&zd.id);
                let zi = build_zone_info(zd, ov);
                let entry = self
                    .state
                    .components
                    .entry(zi.id.clone())
                    .or_insert_with(ComponentConfig::off);
                entry.brightness = entry.brightness.clamp(0, 100);
                entry.speed = entry.speed.clamp(1, 100);
                entry.ensure_led_count(zi.led_count);
                let buf = self
                    .latest_frames
                    .entry(zi.id.clone())
                    .or_insert_with(|| vec![RgbColor::BLACK; zi.led_count]);
                if buf.len() != zi.led_count {
                    buf.resize(zi.led_count, RgbColor::BLACK);
                }
                zones.push(zi);
            }
        }
        self.zones = zones;
    }

    fn resolve_preset(&self, name: &str) -> Option<HashMap<String, ComponentConfig>> {
        make_dynamic_preset(name, &self.zones)
            .or_else(|| self.state.custom_presets.get(name).cloned())
    }

    fn refresh_focus_override(&mut self) {
        if !self.state.auto_focus_profiles || self.last_focus_scene == FocusScene::Normal {
            self.focus_override = None;
            self.active_focus_label.clear();
            return;
        }
        let target = if self.last_focus_scene == FocusScene::MediaFullscreen {
            self.state.media_fullscreen_preset.clone()
        } else {
            self.state.gaming_preset.clone()
        };
        let Some(resolved) = self.resolve_preset(&target) else {
            self.focus_override = None;
            self.active_focus_label.clear();
            return;
        };
        let mut cloned = HashMap::new();
        for z in &self.zones {
            let mut c = resolved
                .get(&z.id)
                .or_else(|| self.state.components.get(&z.id))
                .cloned()
                .unwrap_or_else(ComponentConfig::off);
            c.ensure_led_count(z.led_count);
            cloned.insert(z.id.clone(), c);
        }
        let tag = if self.last_focus_scene == FocusScene::MediaFullscreen {
            "Media Fullscreen"
        } else {
            "Game / Render"
        };
        self.active_focus_label = format!("{tag} → {target}");
        self.focus_override = Some(cloned);
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= 10 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.state.components.clone());
    }

    fn apply_discovered_controllers(&mut self, descs: Vec<ControllerDescriptor>) {
        self.raw_controllers = descs;
        self.off_sent.clear();
        self.pending_new_controllers.clear();
        self.controller_errors.clear();
        for d in &self.raw_controllers {
            let known = self.state.enabled_controllers.contains_key(&d.id);
            let en = self.is_controller_enabled(&d.id);
            if self.state.has_configured_controllers && !known {
                self.pending_new_controllers.push((d.id.clone(), d.name.clone()));
                log_event(
                    LogLevel::Info,
                    "engine",
                    "hotplug_new_controller",
                    Some(&d.id),
                    None,
                    format!("Detected new controller: {}", d.name),
                );
            }
            self.off_sent.insert(d.id.clone(), !en);
        }
        self.rebuild_zones();
        // Cancel active calibration or identify flash safely if its zone disconnected!
        if let Some((ref cal_zid, _)) = self.calibration_zone
            && !self.zones.iter().any(|z| &z.id == cal_zid)
        {
            self.calibration_zone = None;
            self.last_notice = Some(("Calibration stopped - controller disconnected.".into(), false));
            log_event(LogLevel::Warn, "engine", "calibration_cancelled", None, Some(ErrorCategory::DeviceNotFound), "Disconnected during calibration");
        }
        if let Some((ref id_zid, _)) = self.identify_zone
            && !self.zones.iter().any(|z| &z.id == id_zid)
        {
            self.identify_zone = None;
        }
    }

    fn save_snapshot(&mut self, state_path: &PathBuf) {
        if let Some(active) = self.state.active_profile_name.clone()
            && self.state.custom_presets.contains_key(&active)
        {
            self.state.custom_presets.insert(active, self.state.components.clone());
        }
        self.state_dirty = false;
        self.state.schema_version = CURRENT_SCHEMA_VERSION;
        let Ok(json) = serde_json::to_string_pretty(&self.state) else {
            self.last_error = Some("Failed to serialize config.".into());
            log_event(LogLevel::Error, "engine", "config_serialize_fail", None, Some(ErrorCategory::ConfigInvalid), "Failed to serialize state JSON");
            return;
        };
        if let Some(dir) = state_path.parent()
            && !dir.as_os_str().is_empty()
        {
            let _ = fs::create_dir_all(dir);
        }
        let tmp = state_path.with_extension("json.tmp");
        let bak = state_path.with_extension("json.bak");
        // 1. Write & flush temp file in same directory/volume
        let write_ok = (|| -> std::io::Result<()> {
            use std::io::Write;
            let mut f = fs::File::create(&tmp)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_ok {
            let _ = fs::remove_file(&tmp);
            self.last_error = Some(format!("Could not save config: {e}"));
            log_event(LogLevel::Error, "engine", "config_tmp_write_fail", None, Some(ErrorCategory::AccessDenied), format!("{e}"));
            return;
        }
        // 2. Keep last known-good backup before replacing target
        if state_path.exists() {
            let _ = fs::copy(state_path, &bak);
        }
        // 3. Atomic same-volume replace via MoveFileExW
        let src_w = crate::util::to_wide_null(&tmp.to_string_lossy());
        let dst_w = crate::util::to_wide_null(&state_path.to_string_lossy());
        let replaced = unsafe {
            windows::Win32::Storage::FileSystem::MoveFileExW(
                windows::core::PCWSTR(src_w.as_ptr()),
                windows::core::PCWSTR(dst_w.as_ptr()),
                windows::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING
                    | windows::Win32::Storage::FileSystem::MOVEFILE_WRITE_THROUGH,
            )
        }
        .is_ok();
        if !replaced {
            let _ = fs::remove_file(&tmp);
            self.last_error = Some("Could not replace config file; previous file preserved.".into());
            log_event(LogLevel::Error, "engine", "config_replace_fail", None, Some(ErrorCategory::AccessDenied), "MoveFileExW failed; kept existing config");
            return;
        }
        self.config_status = ConfigLoadStatus::Valid;
    }

    fn ensure_controllers_defaulted(&mut self) -> bool {
        if self.state.has_configured_controllers
            || self.state.enabled_controllers.values().any(|&v| v)
        {
            return false;
        }
        self.state.has_configured_controllers = true;
        for c in &self.raw_controllers {
            self.state.enabled_controllers.insert(c.id.clone(), true);
            self.off_sent.insert(c.id.clone(), false);
        }
        true
    }

    fn is_controller_enabled(&self, cid: &str) -> bool {
        self.state.enabled_controllers.get(cid).copied().unwrap_or(false)
    }

    fn needs_progress_monitoring(&self) -> bool {
        (self.state.auto_case_progress_overlay && self.state.progress_zone_id.is_some())
            || (self.state.mirror_progress_to_cooler_ring && self.state.progress_mirror_zone_id.is_some())
    }
}

struct HwState {
    controllers: Vec<Box<dyn RgbController>>,
    nv_telemetry: Option<NvTelemetrySource>,
    system: SystemMonitor,
}

impl Default for HwState {
    fn default() -> Self {
        Self {
            controllers: Vec::new(),
            nv_telemetry: None,
            system: SystemMonitor::new(),
        }
    }
}

pub struct RgbEngine {
    state_path: PathBuf,
    clock: Instant,
    core: Arc<(Mutex<EngineCore>, Condvar)>,
    hw: Arc<Mutex<HwState>>,
    audio: Arc<Mutex<AudioVisualizer>>,
    progress: Arc<ProgressMonitor>,
    pub db: HardwareDatabase,
    stopped: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl RgbEngine {
    pub fn new(state_path: Option<PathBuf>) -> Self {
        let path = state_path.unwrap_or_else(default_state_path);
        let bak = path.with_extension("json.bak");
        let mut state = StateFileModel::default();
        let mut config_status = ConfigLoadStatus::NotFound;
        let mut last_notice = None;
        if path.exists() {
            match fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<StateFileModel>(&t).ok()) {
                Some(parsed) => {
                    state = parsed;
                    if state.schema_version == 0 {
                        state.schema_version = CURRENT_SCHEMA_VERSION;
                    }
                    config_status = ConfigLoadStatus::Valid;
                }
                None => {
                    if let Some(bp) = fs::read_to_string(&bak).ok().and_then(|t| serde_json::from_str::<StateFileModel>(&t).ok()) {
                        state = bp;
                        config_status = ConfigLoadStatus::RecoveredFromBackup;
                        last_notice = Some(("Config was invalid - loaded last backup. Save or reset in Settings.".into(), false));
                        log_event(LogLevel::Warn, "engine", "config_recovered", None, Some(ErrorCategory::ConfigInvalid), "Loaded last-known-good backup");
                    } else {
                        config_status = ConfigLoadStatus::Invalid;
                        last_notice = Some(("Saved config could not be read. Use Reset config in Settings.".into(), false));
                        log_event(LogLevel::Error, "engine", "config_invalid", None, Some(ErrorCategory::ConfigInvalid), "Corrupt config with no valid backup");
                    }
                }
            }
        }

        let progress = Arc::new(ProgressMonitor::new());
        let db = HardwareDatabase::load();
        let sys_info = SystemHardwareInfo::detect();

        let core = Arc::new((
            Mutex::new(EngineCore {
                state,
                config_status,
                sys_info,
                raw_controllers: Vec::new(),
                candidates: Vec::new(),
                nvapi_available: false,
                pending_new_controllers: Vec::new(),
                controller_errors: HashMap::new(),
                zones: Vec::new(),
                undo_stack: Vec::new(),
                last_notice,
                last_error: None,
                focus_override: None,
                active_focus_label: String::new(),
                last_focus_scene: FocusScene::Normal,
                latest_frames: HashMap::new(),
                latest_telemetry: SystemTelemetrySnapshot::default(),
                off_sent: HashMap::new(),
                identify_zone: None,
                calibration_zone: None,
                state_dirty: false,
                last_mutation_sec: -10.0,
                wake_seq: 0,
                stop: false,
            }),
            Condvar::new(),
        ));

        Self {
            state_path: path,
            clock: Instant::now(),
            core,
            hw: Arc::new(Mutex::new(HwState::default())),
            audio: Arc::new(Mutex::new(AudioVisualizer::new())),
            progress,
            db,
            stopped: Arc::new(AtomicBool::new(false)),
            worker: None,
        }
    }

    pub fn start(&mut self) {
        self.scan_hardware();
        if let Some(p) = Arc::get_mut(&mut self.progress) {
            p.start();
        }
        let core = Arc::clone(&self.core);
        let hw = Arc::clone(&self.hw);
        let audio = Arc::clone(&self.audio);
        let progress = Arc::clone(&self.progress);
        let stopped = Arc::clone(&self.stopped);
        let clock = self.clock;
        let state_path = self.state_path.clone();

        self.worker = Some(
            thread::Builder::new()
                .name("SpiderRGB.Engine".into())
                .spawn(move || {
                    run_hardware_loop(core, hw, audio, progress, stopped, clock, state_path)
                })
                .expect("failed to spawn engine thread"),
        );
    }

    fn wake(&self) {
        if let Ok(mut c) = self.core.0.lock() {
            c.wake_seq = c.wake_seq.wrapping_add(1);
            self.core.1.notify_all();
        }
    }

    pub fn scan_hardware(&self) {
        let sys_info = SystemHardwareInfo::detect();
        let openrgb_addr = {
            let c = self.core.0.lock().unwrap();
            if c.state.openrgb_bridge_enabled {
                Some(c.state.openrgb_host.clone())
            } else {
                None
            }
        };
        let (ctrls, nv_tel, candidates) =
            probe_all_controllers_with_options(&sys_info, openrgb_addr.as_deref());
        let nvapi_ok = nv_tel.is_some();
        let descs: Vec<ControllerDescriptor> = ctrls.iter().map(|c| c.descriptor().clone()).collect();

        {
            let mut h = self.hw.lock().unwrap();
            h.controllers = ctrls;
            h.nv_telemetry = nv_tel;
        }

        let mon_enabled = {
            let mut c = self.core.0.lock().unwrap();
            c.sys_info = sys_info;
            c.candidates = candidates;
            c.nvapi_available = nvapi_ok;
            c.apply_discovered_controllers(descs);
            c.wake_seq = c.wake_seq.wrapping_add(1);
            self.core.1.notify_all();
            c.needs_progress_monitoring()
        };
        self.progress.set_monitoring_enabled(mon_enabled);
    }

    pub fn sys_info(&self) -> SystemHardwareInfo {
        self.core.0.lock().unwrap().sys_info.clone()
    }

    pub fn controllers(&self) -> Vec<ControllerInfo> {
        let c = self.core.0.lock().unwrap();
        c.raw_controllers
            .iter()
            .map(|d| {
                let configured_zones = c
                    .zones
                    .iter()
                    .filter(|z| z.controller_id == d.id && z.configured && !z.hidden)
                    .count();
                let needs_setup = c
                    .zones
                    .iter()
                    .any(|z| z.controller_id == d.id && z.is_passive_header && !z.configured && !z.hidden);
                ControllerInfo {
                    id: d.id.clone(),
                    name: d.name.clone(),
                    driver_family: d.driver_family.clone(),
                    compatibility: d.compatibility,
                    capabilities: d.capabilities,
                    detail: d.detail.clone(),
                    enabled: c.is_controller_enabled(&d.id),
                    zone_count: d.zones.len(),
                    configured_zones,
                    needs_setup,
                    last_error: c.controller_errors.get(&d.id).cloned(),
                }
            })
            .collect()
    }

    pub fn set_notice(&self, msg: impl Into<String>, ok: bool) {
        self.core.0.lock().unwrap().last_notice = Some((msg.into(), ok));
    }

    pub fn all_zones_off(&self) -> bool {
        let c = self.core.0.lock().unwrap();
        let visible: Vec<&ZoneInfo> = c.zones.iter().filter(|z| !z.hidden).collect();
        !visible.is_empty()
            && visible.iter().all(|z| {
                c.state
                    .components
                    .get(&z.id)
                    .map(|cfg| cfg.mode == EffectType::Off)
                    .unwrap_or(true)
            })
    }

    pub fn pending_new_controllers(&self) -> Vec<(String, String)> {
        self.core.0.lock().unwrap().pending_new_controllers.clone()
    }

    pub fn dismiss_new_controller(&self, cid: &str, enable: bool) {
        let mut c = self.core.0.lock().unwrap();
        c.pending_new_controllers.retain(|(id, _)| id != cid);
        c.state.has_configured_controllers = true;
        c.state.enabled_controllers.insert(cid.to_string(), enable);
        c.off_sent.insert(cid.to_string(), false);
        c.save_snapshot(&self.state_path);
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
    }

    pub fn config_load_status(&self) -> ConfigLoadStatus {
        self.core.0.lock().unwrap().config_status
    }

    pub fn backup_exists(&self) -> bool {
        self.state_path.with_extension("json.bak").exists()
    }

    pub fn last_notice(&self) -> Option<(String, bool)> {
        self.core.0.lock().unwrap().last_notice.clone()
    }

    pub fn clear_notice(&self) {
        self.core.0.lock().unwrap().last_notice = None;
    }

    pub fn restore_backup(&self) -> bool {
        let bak = self.state_path.with_extension("json.bak");
        let Ok(txt) = fs::read_to_string(&bak) else { return false };
        let Ok(parsed) = serde_json::from_str::<StateFileModel>(&txt) else { return false };
        let mut c = self.core.0.lock().unwrap();
        c.state = parsed;
        c.rebuild_zones();
        c.config_status = ConfigLoadStatus::Valid;
        c.last_notice = Some(("Restored configuration from backup.".into(), true));
        c.save_snapshot(&self.state_path);
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
        true
    }

    pub fn reset_config(&self) {
        let mut c = self.core.0.lock().unwrap();
        c.state = StateFileModel::default();
        c.undo_stack.clear();
        c.calibration_zone = None;
        c.identify_zone = None;
        c.rebuild_zones();
        c.config_status = ConfigLoadStatus::Valid;
        c.last_notice = Some(("Configuration reset to defaults (all off).".into(), true));
        c.save_snapshot(&self.state_path);
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
    }

    pub fn can_undo(&self) -> bool {
        !self.core.0.lock().unwrap().undo_stack.is_empty()
    }

    pub fn undo_last_edit(&self) -> bool {
        let mut c = self.core.0.lock().unwrap();
        let Some(prev) = c.undo_stack.pop() else { return false };
        c.state.components = prev;
        c.last_notice = Some(("Undid last lighting change.".into(), true));
        c.save_snapshot(&self.state_path);
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
        true
    }

    pub fn reset_zone(&self, zone_id: &str) {
        let mut c = self.core.0.lock().unwrap();
        c.push_undo();
        let led_count = c.zones.iter().find(|z| z.id == zone_id).map(|z| z.led_count).unwrap_or(1);
        let mut def = ComponentConfig::off();
        def.ensure_led_count(led_count);
        c.state.components.insert(zone_id.to_string(), def);
        c.last_notice = Some(("Zone reset to defaults.".into(), true));
        c.save_snapshot(&self.state_path);
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
    }

    pub fn delete_custom_preset(&self, name: &str) -> bool {
        if BUILT_IN_PRESET_NAMES.contains(&name) {
            return false;
        }
        let mut c = self.core.0.lock().unwrap();
        if c.state.custom_presets.remove(name).is_some() {
            c.last_notice = Some((format!("Deleted profile \"{name}\"."), true));
            c.save_snapshot(&self.state_path);
            true
        } else {
            false
        }
    }

    pub fn rename_custom_preset(&self, old_name: &str, new_name: &str) -> bool {
        let trimmed = new_name.trim();
        if trimmed.is_empty() || BUILT_IN_PRESET_NAMES.contains(&old_name) || BUILT_IN_PRESET_NAMES.contains(&trimmed) {
            return false;
        }
        let mut c = self.core.0.lock().unwrap();
        if trimmed == old_name {
            return true;
        }
        if c.state.custom_presets.contains_key(trimmed) {
            return false;
        }
        let Some(data) = c.state.custom_presets.remove(old_name) else { return false };
        c.state.custom_presets.insert(trimmed.to_string(), data);
        if c.state.active_profile_name.as_deref() == Some(old_name) {
            c.state.active_profile_name = Some(trimmed.to_string());
        }
        c.save_snapshot(&self.state_path);
        true
    }

    pub fn duplicate_preset(&self, src_name: &str, new_name: &str) -> bool {
        let trimmed = new_name.trim();
        if trimmed.is_empty() || BUILT_IN_PRESET_NAMES.contains(&trimmed) {
            return false;
        }
        let mut c = self.core.0.lock().unwrap();
        let Some(data) = c.resolve_preset(src_name) else { return false };
        c.state.custom_presets.insert(trimmed.to_string(), data);
        c.save_snapshot(&self.state_path);
        true
    }

    pub fn user_profile_names(&self) -> Vec<String> {
        let c = self.core.0.lock().unwrap();
        let mut names: Vec<String> = c
            .state
            .custom_presets
            .keys()
            .filter(|k| !BUILT_IN_PRESET_NAMES.contains(&k.as_str()))
            .cloned()
            .collect();
        names.sort_by_key(|a| a.to_ascii_lowercase());
        names
    }

    pub fn profile_preview_colors(&self, name: &str) -> Vec<RgbColor> {
        let c = self.core.0.lock().unwrap();
        let Some(map) = c.state.custom_presets.get(name) else {
            return vec![self.preset_preview_color_locked(&c, name)];
        };
        let mut cols = Vec::new();
        for z in &c.zones {
            if let Some(cfg) = map.get(&z.id)
                && cfg.mode != EffectType::Off
            {
                cols.push(cfg.primary_color);
                if cols.len() >= 6 {
                    break;
                }
            }
        }
        if cols.is_empty() {
            cols.push(RgbColor::new(72, 82, 102));
        }
        cols
    }

    fn preset_preview_color_locked(&self, c: &EngineCore, name: &str) -> RgbColor {
        if let Some(p) = c.resolve_preset(name) {
            for z in &c.zones {
                if let Some(cfg) = p.get(&z.id)
                    && cfg.mode != EffectType::Off
                {
                    return cfg.primary_color;
                }
            }
        }
        RgbColor::new(92, 106, 128)
    }

    pub fn create_profile(&self, raw_name: &str) -> String {
        let mut c = self.core.0.lock().unwrap();
        let trimmed = raw_name.trim();
        let base = if trimmed.is_empty() || BUILT_IN_PRESET_NAMES.contains(&trimmed) {
            let mut n = 1usize;
            loop {
                let cand = if n == 1 { "Default".to_string() } else { format!("Profile {n}") };
                if !c.state.custom_presets.contains_key(&cand) {
                    break cand;
                }
                n += 1;
            }
        } else {
            trimmed.to_string()
        };
        let snap = c.state.components.clone();
        c.state.custom_presets.insert(base.clone(), snap);
        c.state.active_profile_name = Some(base.clone());
        c.save_snapshot(&self.state_path);
        base
    }

    pub fn load_profile_for_edit(&self, name: &str) -> bool {
        let mut c = self.core.0.lock().unwrap();
        let Some(data) = c.state.custom_presets.get(name).cloned() else {
            return false;
        };
        let zones_snap: Vec<(String, usize)> = c.zones.iter().map(|z| (z.id.clone(), z.led_count)).collect();
        for (zid, count) in zones_snap {
            if let Some(src) = data.get(&zid) {
                let mut clone = src.clone();
                clone.ensure_led_count(count);
                c.state.components.insert(zid, clone);
            }
        }
        c.state.active_profile_name = Some(name.to_string());
        c.save_snapshot(&self.state_path);
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
        true
    }

    pub fn toggle_profile_active(&self, name: &str) {
        let is_currently_on = {
            let c = self.core.0.lock().unwrap();
            c.state.lighting_enabled && c.state.active_profile_name.as_deref() == Some(name)
        };
        if is_currently_on {
            let mut c = self.core.0.lock().unwrap();
            c.state.lighting_enabled = false;
            for v in c.off_sent.values_mut() {
                *v = false;
            }
            c.save_snapshot(&self.state_path);
            c.wake_seq = c.wake_seq.wrapping_add(1);
            self.core.1.notify_all();
            if let Ok(mut a) = self.audio.lock() {
                a.stop();
            }
            return;
        }
        if !self.load_profile_for_edit(name) {
            return;
        }
        self.ensure_lighting_ready(false);
        if self.all_zones_off() {
            let _ = self.apply_preset("Spider Red & Cyan");
            let mut c = self.core.0.lock().unwrap();
            c.state.active_profile_name = Some(name.to_string());
            c.save_snapshot(&self.state_path);
        }
    }

    pub fn duplicate_profile(&self, src: &str) -> Option<String> {
        let mut c = self.core.0.lock().unwrap();
        let data = c.state.custom_presets.get(src)?.clone();
        let mut n = 1usize;
        let name = loop {
            let cand = if n == 1 { format!("{src} Copy") } else { format!("{src} Copy {n}") };
            if !c.state.custom_presets.contains_key(&cand) {
                break cand;
            }
            n += 1;
        };
        c.state.custom_presets.insert(name.clone(), data);
        c.save_snapshot(&self.state_path);
        Some(name)
    }

    pub fn delete_profile(&self, name: &str) -> bool {
        let mut c = self.core.0.lock().unwrap();
        let removed = c.state.custom_presets.remove(name).is_some();
        if removed {
            if c.state.active_profile_name.as_deref() == Some(name) {
                c.state.active_profile_name = None;
                c.state.lighting_enabled = false;
            }
            c.save_snapshot(&self.state_path);
            c.wake_seq = c.wake_seq.wrapping_add(1);
            self.core.1.notify_all();
        }
        removed
    }

    pub fn preset_preview_color(&self, name: &str) -> RgbColor {
        let c = self.core.0.lock().unwrap();
        if let Some(p) = c.resolve_preset(name) {
            for z in &c.zones {
                if let Some(cfg) = p.get(&z.id)
                    && cfg.mode != EffectType::Off
                {
                    return cfg.primary_color;
                }
            }
        }
        match name {
            "Spider Red & Cyan" => RgbColor::new(235, 58, 86),
            "Music Party" => RgbColor::new(178, 88, 252),
            "Cyberpunk Neon" => RgbColor::new(244, 72, 160),
            "Aurora Borealis" => RgbColor::new(45, 212, 160),
            "Solar Flare" => RgbColor::new(245, 132, 36),
            "Stealth White" => RgbColor::new(200, 214, 232),
            _ => RgbColor::new(92, 106, 128),
        }
    }

    pub fn build_diagnostic_report(&self) -> DiagnosticReport {
        let c = self.core.0.lock().unwrap();
        let ready_zones = c.zones.iter().filter(|z| !z.hidden).count();
        DiagnosticReport {
            version: env!("CARGO_PKG_VERSION"),
            build_type: if cfg!(debug_assertions) { "debug" } else { "release" },
            arch: std::env::consts::ARCH,
            windows_ver: diagnostics::read_windows_version_label(),
            schema_version: CURRENT_SCHEMA_VERSION,
            motherboard: c.sys_info.motherboard_name.clone(),
            gpu: c.sys_info.gpu_name.clone(),
            nvapi_available: c.nvapi_available,
            controller_count: c.raw_controllers.len(),
            ready_zones,
            config_status: c.config_status.label().into(),
            backup_available: self.state_path.with_extension("json.bak").exists(),
            candidates: c.candidates.clone(),
            recent_error: c.last_error.clone(),
            logs: diagnostics::recent_logs(20),
            notes: if c.raw_controllers.is_empty() {
                "No compatible RGB controller is ready yet. Inspect hardware candidates above.".into()
            } else {
                "Passive hardware scan complete. No lighting writes performed by diagnostics.".into()
            },
        }
    }

    pub fn hardware_candidates(&self) -> Vec<HardwareCandidateReport> {
        self.core.0.lock().unwrap().candidates.clone()
    }

    pub fn zones(&self, include_hidden: bool) -> Vec<ZoneInfo> {
        let c = self.core.0.lock().unwrap();
        c.zones
            .iter()
            .filter(|z| include_hidden || !z.hidden)
            .cloned()
            .collect()
    }

    pub fn zone_info(&self, id: &str) -> Option<ZoneInfo> {
        self.core
            .0
            .lock()
            .unwrap()
            .zones
            .iter()
            .find(|z| z.id == id)
            .cloned()
    }

    pub fn unconfigured_passive_headers(&self) -> Vec<ZoneInfo> {
        self.core
            .0
            .lock()
            .unwrap()
            .zones
            .iter()
            .filter(|z| z.is_passive_header && !z.configured && !z.hidden)
            .cloned()
            .collect()
    }

    pub fn snapshot_state(&self) -> StateFileModel {
        self.core.0.lock().unwrap().state.clone()
    }

    pub fn current_progress(&self) -> ProgressSnapshot {
        self.progress.current()
    }

    pub fn current_telemetry(&self) -> SystemTelemetrySnapshot {
        self.core.0.lock().unwrap().latest_telemetry.clone()
    }

    pub fn active_focus_label(&self) -> String {
        self.core.0.lock().unwrap().active_focus_label.clone()
    }

    pub fn copy_latest_frames(&self) -> HashMap<String, Vec<RgbColor>> {
        self.core.0.lock().unwrap().latest_frames.clone()
    }

    pub fn get_config(&self, id: &str) -> ComponentConfig {
        self.core
            .0
            .lock()
            .unwrap()
            .state
            .components
            .get(id)
            .cloned()
            .unwrap_or_else(ComponentConfig::off)
    }

    pub fn get_preset_names(&self) -> Vec<String> {
        let mut names: Vec<String> = BUILT_IN_PRESET_NAMES.iter().map(|s| s.to_string()).collect();
        let c = self.core.0.lock().unwrap();
        let mut custom: Vec<String> = c
            .state
            .custom_presets
            .keys()
            .filter(|k| !BUILT_IN_PRESET_NAMES.contains(&k.as_str()))
            .cloned()
            .collect();
        custom.sort_by_key(|a| a.to_ascii_lowercase());
        names.extend(custom);
        names
    }

    pub fn set_controller_enabled(&self, cid: &str, enabled: bool) {
        {
            let mut c = self.core.0.lock().unwrap();
            c.state.has_configured_controllers = true;
            c.state.enabled_controllers.insert(cid.to_string(), enabled);
            c.off_sent.insert(cid.to_string(), false);
            c.save_snapshot(&self.state_path);
            c.wake_seq = c.wake_seq.wrapping_add(1);
            self.core.1.notify_all();
        }
        if enabled
            && let Ok(mut h) = self.hw.lock()
        {
            for ctrl in &mut h.controllers {
                if ctrl.descriptor().id == cid {
                    ctrl.invalidate_cache();
                }
            }
        }
    }

    pub fn save_zone_override(&self, zone_id: &str, ov: ZoneOverride) {
        let mut c = self.core.0.lock().unwrap();
        c.state.zone_overrides.insert(zone_id.to_string(), ov);
        c.rebuild_zones();
        c.save_snapshot(&self.state_path);
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
    }

    pub fn reset_hidden_zones(&self) {
        let mut c = self.core.0.lock().unwrap();
        for ov in c.state.zone_overrides.values_mut() {
            ov.hidden = false;
        }
        c.rebuild_zones();
        c.save_snapshot(&self.state_path);
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
    }

    pub fn identify_zone(&self, zone_id: &str) {
        let until = self.clock.elapsed().as_secs_f64() + 2.6;
        let mut c = self.core.0.lock().unwrap();
        c.identify_zone = Some((zone_id.to_string(), until));
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
    }

    pub fn set_calibration(&self, target: Option<(String, usize)>) {
        let mut c = self.core.0.lock().unwrap();
        c.calibration_zone = target;
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
    }

    pub fn update_state(&self, f: impl FnOnce(&mut StateFileModel)) {
        let (mon_enabled, stop_audio);
        {
            let mut c = self.core.0.lock().unwrap();
            let prev_light = c.state.lighting_enabled;
            let prev_music = c.state.music_reactive_enabled;
            let prev_focus = c.state.auto_focus_profiles;

            f(&mut c.state);

            if c.state.lighting_enabled != prev_light {
                for k in c.off_sent.values_mut() {
                    *k = false;
                }
            }
            if !c.state.auto_focus_profiles && prev_focus {
                c.focus_override = None;
                c.active_focus_label.clear();
                c.last_focus_scene = FocusScene::Normal;
            } else {
                c.refresh_focus_override();
            }

            stop_audio = (!c.state.lighting_enabled && prev_light)
                || (!c.state.music_reactive_enabled && prev_music);
            mon_enabled = c.needs_progress_monitoring();
            c.save_snapshot(&self.state_path);
            c.wake_seq = c.wake_seq.wrapping_add(1);
            self.core.1.notify_all();
        }
        self.progress.set_monitoring_enabled(mon_enabled);
        if stop_audio
            && let Ok(mut a) = self.audio.lock()
        {
            a.stop();
        }
    }

    pub fn ensure_lighting_ready(&self, enable_music: bool) {
        let defaulted = {
            let mut c = self.core.0.lock().unwrap();
            let def = c.ensure_controllers_defaulted();
            let mut changed = def;
            if !c.state.lighting_enabled {
                c.state.lighting_enabled = true;
                for v in c.off_sent.values_mut() {
                    *v = false;
                }
                changed = true;
            }
            if enable_music && !c.state.music_reactive_enabled {
                c.state.music_reactive_enabled = true;
                changed = true;
            }
            if changed {
                c.save_snapshot(&self.state_path);
                c.wake_seq = c.wake_seq.wrapping_add(1);
                self.core.1.notify_all();
            }
            def
        };
        if defaulted
            && let Ok(mut h) = self.hw.lock()
        {
            for ctrl in &mut h.controllers {
                ctrl.invalidate_cache();
            }
        }
    }

    pub fn update_component(&self, id: &str, persist: bool, f: impl FnOnce(&mut ComponentConfig)) {
        let now = self.clock.elapsed().as_secs_f64();
        let mut c = self.core.0.lock().unwrap();
        let led_count = c.zones.iter().find(|z| z.id == id).map(|z| z.led_count).unwrap_or(1);
        if let Some(cfg) = c.state.components.get_mut(id) {
            f(cfg);
            cfg.brightness = cfg.brightness.clamp(0, 100);
            cfg.speed = cfg.speed.clamp(1, 100);
            cfg.ensure_led_count(led_count);
        }
        if persist {
            c.save_snapshot(&self.state_path);
        } else {
            c.state_dirty = true;
            c.last_mutation_sec = now;
        }
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
    }

    pub fn paint_led(&self, id: &str, led_index: usize, color: RgbColor) {
        let mut c = self.core.0.lock().unwrap();
        let Some(led_count) = c.zones.iter().find(|z| z.id == id).map(|z| z.led_count) else {
            return;
        };
        if led_index >= led_count {
            return;
        }
        c.push_undo();
        let current_frame = c.latest_frames.get(id).cloned().unwrap_or_default();
        if let Some(cfg) = c.state.components.get_mut(id) {
            if cfg.mode != EffectType::Custom {
                cfg.custom_leds = current_frame;
                cfg.mode = EffectType::Custom;
            }
            cfg.ensure_led_count(led_count);
            cfg.custom_leds[led_index] = color;
        }
        c.save_snapshot(&self.state_path);
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
    }

    pub fn paint_gradient(&self, id: &str, start: RgbColor, end: RgbColor) {
        let mut c = self.core.0.lock().unwrap();
        let Some(led_count) = c.zones.iter().find(|z| z.id == id).map(|z| z.led_count) else {
            return;
        };
        c.push_undo();
        let mut leds = Vec::with_capacity(led_count);
        for i in 0..led_count {
            let t = if led_count <= 1 { 0.0 } else { i as f64 / (led_count - 1) as f64 };
            leds.push(start.lerp(end, t));
        }
        if let Some(cfg) = c.state.components.get_mut(id) {
            cfg.mode = EffectType::Custom;
            cfg.primary_color = start;
            cfg.secondary_color = end;
            cfg.custom_leds = leds;
        }
        c.save_snapshot(&self.state_path);
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
    }

    pub fn apply_style_to_all(&self, src_id: &str) {
        let mut c = self.core.0.lock().unwrap();
        let Some(src) = c.state.components.get(src_id).cloned() else {
            return;
        };
        c.push_undo();
        let targets: Vec<(String, usize)> = c
            .zones
            .iter()
            .filter(|z| z.id != src_id && !z.hidden)
            .map(|z| (z.id.clone(), z.led_count))
            .collect();
        for (id, count) in targets {
            if let Some(dst) = c.state.components.get_mut(&id) {
                dst.mode = src.mode;
                dst.primary_color = src.primary_color;
                dst.secondary_color = src.secondary_color;
                dst.brightness = src.brightness;
                dst.speed = src.speed;
                dst.reverse = src.reverse;
                dst.custom_leds = resample_colors(&src.custom_leds, count, src.primary_color);
            }
        }
        c.save_snapshot(&self.state_path);
        c.wake_seq = c.wake_seq.wrapping_add(1);
        self.core.1.notify_all();
    }

    pub fn apply_preset(&self, name: &str) -> bool {
        let is_off = name.eq_ignore_ascii_case("All Off");
        let defaulted;
        {
            let mut c = self.core.0.lock().unwrap();
            let Some(preset) = c.resolve_preset(name) else {
                return false;
            };
            c.push_undo();
            let mut uses_music = false;
            let zones_snap: Vec<(String, usize)> =
                c.zones.iter().map(|z| (z.id.clone(), z.led_count)).collect();
            for (zid, count) in zones_snap {
                if let Some(src) = preset.get(&zid) {
                    let mut clone = src.clone();
                    clone.ensure_led_count(count);
                    if clone.mode.is_music() {
                        uses_music = true;
                    }
                    c.state.components.insert(zid, clone);
                }
            }
            c.state.lighting_enabled = !is_off;
            defaulted = if !is_off { c.ensure_controllers_defaulted() } else { false };
            if uses_music {
                c.state.music_reactive_enabled = true;
            }
            for v in c.off_sent.values_mut() {
                *v = false;
            }
            c.save_snapshot(&self.state_path);
            c.wake_seq = c.wake_seq.wrapping_add(1);
            self.core.1.notify_all();
        }
        if defaulted
            && let Ok(mut h) = self.hw.lock()
        {
            for ctrl in &mut h.controllers {
                ctrl.invalidate_cache();
            }
        }
        if is_off
            && let Ok(mut a) = self.audio.lock()
        {
            a.stop();
        }
        true
    }

    pub fn apply_effect_to_all(&self, mode: EffectType) {
        let is_off = mode == EffectType::Off;
        let is_music = mode.is_music();
        let defaulted;
        {
            let mut c = self.core.0.lock().unwrap();
            c.push_undo();
            let targets: Vec<(String, usize)> = c
                .zones
                .iter()
                .filter(|z| !z.hidden)
                .map(|z| (z.id.clone(), z.led_count))
                .collect();
            for (zid, count) in targets {
                let entry = c
                    .state
                    .components
                    .entry(zid)
                    .or_insert_with(ComponentConfig::off);
                entry.mode = mode;
                entry.ensure_led_count(count);
            }
            c.state.lighting_enabled = !is_off;
            defaulted = if !is_off { c.ensure_controllers_defaulted() } else { false };
            if is_music {
                c.state.music_reactive_enabled = true;
            }
            for v in c.off_sent.values_mut() {
                *v = false;
            }
            c.save_snapshot(&self.state_path);
            c.wake_seq = c.wake_seq.wrapping_add(1);
            self.core.1.notify_all();
        }
        if defaulted
            && let Ok(mut h) = self.hw.lock()
        {
            for ctrl in &mut h.controllers {
                ctrl.invalidate_cache();
            }
        }
        if is_off
            && let Ok(mut a) = self.audio.lock()
        {
            a.stop();
        }
    }

    pub fn set_all_off(&self) {
        self.progress.stop_demo();
        {
            let mut c = self.core.0.lock().unwrap();
            c.state.lighting_enabled = false;
            c.calibration_zone = None;
            c.identify_zone = None;
            for v in c.off_sent.values_mut() {
                *v = false;
            }
            let ids: Vec<String> = c.zones.iter().map(|z| z.id.clone()).collect();
            for id in ids {
                if let Some(cfg) = c.state.components.get_mut(&id) {
                    cfg.mode = EffectType::Off;
                }
            }
            c.save_snapshot(&self.state_path);
            c.wake_seq = c.wake_seq.wrapping_add(1);
            self.core.1.notify_all();
        }
        if let Ok(mut a) = self.audio.lock() {
            a.stop();
        }
    }

    pub fn save_custom_preset(&self, name: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut c = self.core.0.lock().unwrap();
        let snap = c.state.components.clone();
        c.state.custom_presets.insert(trimmed.to_string(), snap);
        c.save_snapshot(&self.state_path);
    }

    pub fn save_zone_to_flash(&self, zone_id: &str, color: RgbColor) -> Result<(), (ErrorCategory, String)> {
        let cid = self
            .zone_info(zone_id)
            .map(|z| z.controller_id)
            .unwrap_or_default();
        let mut h = self.hw.lock().unwrap();
        for ctrl in &mut h.controllers {
            if ctrl.descriptor().id == cid {
                return ctrl.save_flash(zone_id, color);
            }
        }
        Err((
            ErrorCategory::DeviceNotFound,
            "Controller not found. Rescan and try again.".into(),
        ))
    }

    pub fn set_external_progress(&self, percent: f64, label: Option<&str>, cat: ProgressCategory, is_done: bool) {
        self.progress.set_external_progress(percent, label, cat, is_done);
        self.wake();
    }

    pub fn clear_external_progress(&self) {
        self.progress.clear_external_progress();
        self.wake();
    }

    pub fn trigger_progress_demo(&self, cat: ProgressCategory) {
        self.progress.trigger_demo(cat);
        self.wake();
    }

    pub fn stop_progress_demo(&self) {
        self.progress.stop_demo();
        self.progress.clear_external_progress();
        self.wake();
    }

    pub fn refresh_frames_now(&self) {
        let _ = compute_frames(&self.core, &self.audio, &self.progress, self.clock.elapsed().as_secs_f64());
    }

    pub fn flush_pending_save(&self) {
        if let Ok(mut c) = self.core.0.lock()
            && c.state_dirty
        {
            c.save_snapshot(&self.state_path);
        }
    }

    #[cfg(test)]
    pub fn inject_mock_controllers(&self, descs: Vec<ControllerDescriptor>, sys_info: SystemHardwareInfo) {
        let mut c = self.core.0.lock().unwrap();
        c.sys_info = sys_info;
        c.apply_discovered_controllers(descs);
    }
}

impl Drop for RgbEngine {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Ok(mut c) = self.core.0.lock() {
            c.stop = true;
            c.wake_seq = c.wake_seq.wrapping_add(1);
            self.core.1.notify_all();
        }
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        if let Ok(mut a) = self.audio.lock() {
            a.stop();
        }
    }
}

fn compute_frames(
    core: &Arc<(Mutex<EngineCore>, Condvar)>,
    audio: &Arc<Mutex<AudioVisualizer>>,
    progress: &Arc<ProgressMonitor>,
    t_sec: f64,
) -> bool {
    let prog = progress.current();
    let need_audio = {
        let c = core.0.lock().unwrap();
        if !c.state.lighting_enabled || !c.state.music_reactive_enabled {
            false
        } else {
            let active = if c.state.auto_focus_profiles {
                c.focus_override.as_ref().unwrap_or(&c.state.components)
            } else {
                &c.state.components
            };
            active.values().any(|cfg| cfg.mode.is_music())
        }
    };

    let audio_snap = if need_audio {
        if let Ok(mut a) = audio.lock() {
            a.ensure_started();
            a.current()
        } else {
            AudioFrameSnapshot::silent()
        }
    } else {
        if let Ok(mut a) = audio.lock() {
            a.stop();
        }
        AudioFrameSnapshot::silent()
    };

    let mut is_animated = false;
    let mut c = core.0.lock().unwrap();

    // Expire finished identify flash
    if let Some((_, until)) = &c.identify_zone
        && t_sec >= *until
    {
        c.identify_zone = None;
    }

    let EngineCore {
        ref state,
        ref zones,
        ref focus_override,
        last_focus_scene,
        ref mut latest_frames,
        ref latest_telemetry,
        ref identify_zone,
        ref calibration_zone,
        ..
    } = *c;

    let active_configs = if state.auto_focus_profiles {
        focus_override.as_ref().unwrap_or(&state.components)
    } else {
        &state.components
    };

    let high_gpu_alert = state.telemetry_enabled
        && state.gpu_thermal_alert_on_ring
        && latest_telemetry.has_gpu
        && latest_telemetry.gpu_temp_c >= 80;
    let prog_target = state.progress_zone_id.as_deref();
    let mirror_target = state.progress_mirror_zone_id.as_deref();
    let tel_target = state.telemetry_zone_id.as_deref();
    let alert_target = state.thermal_alert_zone_id.as_deref();
    let media_fs = state.auto_focus_profiles && last_focus_scene == FocusScene::MediaFullscreen;

    for z in zones {
        let Some(dst) = latest_frames.get_mut(&z.id) else {
            continue;
        };
        // 1. Live LED Counter Calibration override
        if let Some((cal_id, lit_count)) = calibration_zone
            && cal_id == &z.id
        {
            is_animated = true;
            dst.fill(RgbColor::BLACK);
            let n = (*lit_count).min(dst.len());
            for (i, px) in dst.iter_mut().take(n).enumerate() {
                *px = if i + 1 == n {
                    RgbColor::new(255, 255, 255) // crisp white marker on last LED!
                } else {
                    RgbColor::new(0, 210, 255)
                };
            }
            continue;
        }
        // 2. Blink to Identify override
        if let Some((id_target, _)) = identify_zone {
            is_animated = true;
            if id_target == &z.id {
                let on = ((t_sec * 6.0).sin()) > 0.0;
                dst.fill(if on { RgbColor::new(0, 240, 255) } else { RgbColor::new(255, 255, 255) });
            } else {
                dst.fill(RgbColor::BLACK);
            }
            continue;
        }

        if !state.lighting_enabled || z.hidden {
            dst.fill(RgbColor::BLACK);
            continue;
        }

        let cfg = active_configs.get(&z.id);
        let bright = cfg.map(|x| x.brightness).unwrap_or(100);
        let is_prog_primary = state.auto_case_progress_overlay && prog.is_active && prog_target == Some(z.id.as_str());
        let is_tel = !is_prog_primary && state.telemetry_enabled && state.idle_telemetry_mode != IdleTelemetryMode::Off && tel_target == Some(z.id.as_str()) && !media_fs;
        let is_alert = high_gpu_alert && alert_target == Some(z.id.as_str());
        let is_mirror = state.mirror_progress_to_cooler_ring && prog.is_active && mirror_target == Some(z.id.as_str());

        if is_prog_primary {
            is_animated = true;
            progress::render_led_progress_bar(dst, &prog, t_sec, state.progress_bottom_to_top, bright);
        } else if is_tel {
            is_animated = true;
            system_monitor::render_telemetry_gauge(dst, state.idle_telemetry_mode, latest_telemetry, t_sec, state.progress_bottom_to_top, bright);
        } else if is_alert {
            is_animated = true;
            system_monitor::render_thermal_alert_ring(dst, latest_telemetry.gpu_temp_c, t_sec, bright);
        } else if is_mirror {
            is_animated = true;
            progress::render_led_progress_bar(dst, &prog, t_sec, false, bright);
        } else if let Some(cfg) = cfg {
            if cfg.mode.is_music() {
                if !state.music_reactive_enabled {
                    dst.fill(RgbColor::BLACK);
                } else {
                    is_animated = true;
                    let rev = if z.kind == ZoneKind::Strip { !state.progress_bottom_to_top } else { cfg.reverse };
                    audio::render_music_frame(cfg.mode, dst, cfg.primary_color, cfg.secondary_color, rev, &audio_snap, cfg.brightness as f64 / 100.0);
                }
            } else {
                if !matches!(cfg.mode, EffectType::Solid | EffectType::Custom | EffectType::Off) {
                    is_animated = true;
                }
                compute_frame_into(cfg, dst, t_sec);
            }
        } else {
            dst.fill(RgbColor::BLACK);
        }
    }
    is_animated
}

fn run_hardware_loop(
    core: Arc<(Mutex<EngineCore>, Condvar)>,
    hw: Arc<Mutex<HwState>>,
    audio: Arc<Mutex<AudioVisualizer>>,
    progress: Arc<ProgressMonitor>,
    stopped: Arc<AtomicBool>,
    clock: Instant,
    state_path: PathBuf,
) {
    let mut last_tel_sec = -10.0f64;
    let mut last_keepalive_sec = -10.0f64;

    while !stopped.load(Ordering::Relaxed) {
        let t_sec = clock.elapsed().as_secs_f64();

        let (sample_sys, auto_focus) = {
            let c = core.0.lock().unwrap();
            (
                c.state.lighting_enabled && (c.state.telemetry_enabled || c.state.auto_focus_profiles),
                c.state.auto_focus_profiles,
            )
        };
        if sample_sys && (t_sec - last_tel_sec) >= 1.0 {
            last_tel_sec = t_sec;
            let tel = {
                let mut h = hw.lock().unwrap();
                let ptr = h.nv_telemetry.as_ref().map(|x| x as *const NvTelemetrySource);
                unsafe { h.system.sample(ptr.map(|p| &*p)) }
            };
            let mut c = core.0.lock().unwrap();
            c.latest_telemetry = tel.clone();
            if auto_focus && tel.active_focus != c.last_focus_scene {
                c.last_focus_scene = tel.active_focus;
                c.refresh_focus_override();
            }
        }

        let is_animated = compute_frames(&core, &audio, &progress, t_sec);

        let keepalive = (t_sec - last_keepalive_sec) >= 3.0;
        if keepalive {
            last_keepalive_sec = t_sec;
        }

        let (frames, ctrl_flags, override_cid, seq) = {
            let c = core.0.lock().unwrap();
            let ov_cid = c
                .calibration_zone
                .as_ref()
                .map(|(zid, _)| zid.as_str())
                .or_else(|| c.identify_zone.as_ref().map(|(zid, _)| zid.as_str()))
                .and_then(|zid| c.zones.iter().find(|z| z.id == zid))
                .map(|z| z.controller_id.clone());
            let mut flags = Vec::with_capacity(c.raw_controllers.len());
            for cd in &c.raw_controllers {
                let en = c.is_controller_enabled(&cd.id);
                let off_pending = !en && !c.off_sent.get(&cd.id).copied().unwrap_or(true);
                flags.push((cd.id.clone(), en, off_pending));
            }
            (c.latest_frames.clone(), flags, ov_cid, c.wake_seq)
        };

        let mut marked_off = Vec::new();
        let mut outcomes: Vec<(String, String, Option<String>)> = Vec::new();
        {
            let mut h = hw.lock().unwrap();
            for ctrl in &mut h.controllers {
                let cid = ctrl.descriptor().id.clone();
                let cname = ctrl.descriptor().name.clone();
                let Some((_, en, off_pending)) = ctrl_flags.iter().find(|(id, _, _)| id == &cid) else {
                    continue;
                };
                if *en || override_cid.as_deref() == Some(cid.as_str()) {
                    if ctrl.send_zones(&frames, keepalive) {
                        outcomes.push((cid, cname, None));
                    } else {
                        let msg = ctrl
                            .last_error()
                            .unwrap_or_else(|| "Hardware write returned false".into());
                        outcomes.push((cid, cname, Some(msg)));
                    }
                } else if *off_pending {
                    if ctrl.send_all_off() {
                        marked_off.push(cid.clone());
                        outcomes.push((cid, cname, None));
                    } else {
                        let msg = ctrl
                            .last_error()
                            .unwrap_or_else(|| "All-off write returned false".into());
                        outcomes.push((cid, cname, Some(msg)));
                    }
                }
            }
        }

        let wait_ms = if is_animated { 36 } else { 220 };
        let mut c = core.0.lock().unwrap();
        for cid in marked_off {
            c.off_sent.insert(cid, true);
        }
        for (cid, cname, err_opt) in outcomes {
            match err_opt {
                Some(msg) => {
                    let changed = c.controller_errors.get(&cid).map(String::as_str) != Some(msg.as_str());
                    if changed {
                        log_event(
                            LogLevel::Error,
                            "drivers",
                            "write_failed",
                            Some(&cid),
                            Some(ErrorCategory::WriteTimeout),
                            format!("{cname}: {msg}"),
                        );
                    }
                    c.last_error = Some(format!("{cname}: {msg}"));
                    c.controller_errors.insert(cid, msg);
                }
                None => {
                    if c.controller_errors.remove(&cid).is_some() {
                        log_event(
                            LogLevel::Info,
                            "drivers",
                            "write_recovered",
                            Some(&cid),
                            None,
                            format!("{cname} writes recovered"),
                        );
                    }
                }
            }
        }
        if c.controller_errors.is_empty()
            && c.last_error
                .as_deref()
                .is_some_and(|e| !e.contains("config"))
        {
            c.last_error = None;
        }
        if c.state_dirty && (t_sec - c.last_mutation_sec) >= 1.5 {
            c.save_snapshot(&state_path);
        }
        if c.stop {
            break;
        }
        if c.wake_seq == seq {
            let _ = core.1.wait_timeout(c, Duration::from_millis(wait_ms));
        }
    }
}

pub fn compute_frame_into(cfg: &ComponentConfig, out: &mut [RgbColor], t_sec: f64) {
    let led_count = out.len();
    if cfg.mode == EffectType::Off || cfg.brightness <= 0 {
        out.fill(RgbColor::BLACK);
        return;
    }
    let bright = cfg.brightness.clamp(0, 100) as f64 / 100.0;
    let speed_hz = 0.15 + (cfg.speed.clamp(1, 100) as f64 / 100.0) * 1.85;
    let phase = t_sec * speed_hz * if cfg.reverse { -1.0 } else { 1.0 };

    for (i, dst) in out.iter_mut().enumerate() {
        let u = if led_count <= 1 { 0.0 } else { i as f64 / led_count as f64 };
        let raw = match cfg.mode {
            EffectType::Custom => cfg.custom_leds.get(i).copied().unwrap_or(cfg.primary_color),
            EffectType::Solid => cfg.primary_color,
            EffectType::RainbowWave => hsv_to_rgb(frac(u - phase * 0.5), 1.0, 1.0),
            EffectType::TwoToneFlow => {
                let wave = 0.5 + 0.5 * ((u - phase * 0.6) * PI * 2.0).sin();
                cfg.primary_color.lerp(cfg.secondary_color, wave)
            }
            EffectType::Breathing => {
                cfg.primary_color.scale(0.08 + 0.92 * (0.5 + 0.5 * (phase * PI * 2.0).sin()))
            }
            EffectType::Comet => {
                if led_count <= 1 {
                    let pulse = 0.25 + 0.75 * (0.5 + 0.5 * (phase * PI * 2.0).sin());
                    cfg.secondary_color.scale(0.15).lerp(cfg.primary_color, pulse)
                } else {
                    let head = frac(phase * 0.75) * led_count as f64;
                    let mut dist = i as f64 - head;
                    if dist > 0.0 {
                        dist -= led_count as f64;
                    }
                    let tail = (dist * 0.65).exp().clamp(0.0, 1.0);
                    cfg.secondary_color.scale(0.12).lerp(cfg.primary_color, tail)
                }
            }
            EffectType::CyberPulse => {
                let mix = (0.5 + 0.5 * ((u * 2.0 - phase * 1.1) * PI).cos()).powf(2.2);
                cfg.primary_color.lerp(cfg.secondary_color, mix)
            }
            EffectType::Fire => {
                let flick = 0.55
                    + 0.25 * (t_sec * speed_hz * 7.3 + i as f64 * 1.9).sin()
                    + 0.20 * (t_sec * speed_hz * 11.1 - i as f64 * 2.7).cos();
                let heat = (flick * (0.75 + 0.25 * (1.0 - i as f64 / led_count.max(1) as f64)))
                    .clamp(0.12, 1.0);
                RgbColor::new(
                    (255.0 * (heat * 1.25).min(1.0)).clamp(0.0, 255.0) as u8,
                    (150.0 * heat.powi(2)).clamp(0.0, 255.0) as u8,
                    (24.0 * heat.powi(4)).clamp(0.0, 255.0) as u8,
                )
            }
            _ => RgbColor::BLACK,
        };
        *dst = raw.scale(bright);
    }
}

fn resample_colors(src: &[RgbColor], target: usize, fallback: RgbColor) -> Vec<RgbColor> {
    if src.is_empty() {
        return vec![fallback; target];
    }
    if src.len() == target {
        return src.to_vec();
    }
    let mut dst = Vec::with_capacity(target);
    for i in 0..target {
        let pos = if target <= 1 { 0.0 } else { (i as f64 / (target - 1) as f64) * (src.len() - 1) as f64 };
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(src.len() - 1);
        dst.push(src[lo].lerp(src[hi], pos - lo as f64));
    }
    dst
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_pipe::CliCommand;

    fn temp_state(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("spiderrgb_univ_{name}_{}.json", std::process::id()))
    }

    pub fn sample_mock_descs() -> Vec<ControllerDescriptor> {
        vec![
            ControllerDescriptor {
                id: "msi_1462_7c95".into(),
                name: "MSI PRO B550M-P WIFI6E (1462:7C95)".into(),
                driver_family: "MSI Mystic Light".into(),
                compatibility: CompatibilityStatus::Tested,
                capabilities: ControllerCapabilities { direct_rgb: true, per_led: true, flash_save: true, requires_external_service: false },
                pill_label: "MSI Board".into(),
                detail: "Connected (1462:7C95)".into(),
                zones: vec![
                    ZoneDescriptor { id: "msi_1462_7c95:jrainbow2".into(), controller_id: "msi_1462_7c95".into(), default_name: "JRAINBOW2 (5V ARGB)".into(), short_label: "JRAINBOW2".into(), subtitle: "5V 3-Pin ARGB Header • Passive".into(), kind: ZoneKind::Strip, default_led_count: 15, max_led_count: 40, is_passive_header: true },
                    ZoneDescriptor { id: "msi_1462_7c95:jrainbow1".into(), controller_id: "msi_1462_7c95".into(), default_name: "JRAINBOW1 (5V ARGB)".into(), short_label: "JRAINBOW1".into(), subtitle: "5V 3-Pin ARGB Header • Passive".into(), kind: ZoneKind::Strip, default_led_count: 12, max_led_count: 40, is_passive_header: true },
                    ZoneDescriptor { id: "msi_1462_7c95:onboard".into(), controller_id: "msi_1462_7c95".into(), default_name: "Motherboard Onboard".into(), short_label: "MB Onboard".into(), subtitle: "6 LEDs".into(), kind: ZoneKind::Board, default_led_count: 6, max_led_count: 6, is_passive_header: false },
                ],
            },
            ControllerDescriptor {
                id: "wraith_2516_0051".into(),
                name: "AMD Wraith Prism (2516:0051)".into(),
                driver_family: "AMD Wraith Prism".into(),
                compatibility: CompatibilityStatus::Tested,
                capabilities: ControllerCapabilities { direct_rgb: true, per_led: true, flash_save: false, requires_external_service: false },
                pill_label: "Wraith Prism".into(),
                detail: "Connected (USB HID)".into(),
                zones: vec![
                    ZoneDescriptor { id: "wraith_2516_0051:ring".into(), controller_id: "wraith_2516_0051".into(), default_name: "Wraith Prism - Ring".into(), short_label: "Cooler Ring".into(), subtitle: "USB HID • 15 LEDs".into(), kind: ZoneKind::Ring, default_led_count: 15, max_led_count: 15, is_passive_header: false },
                    ZoneDescriptor { id: "wraith_2516_0051:fan".into(), controller_id: "wraith_2516_0051".into(), default_name: "Wraith Prism - Fan Hub".into(), short_label: "Cooler Fan".into(), subtitle: "USB HID • 1 LED".into(), kind: ZoneKind::Fan, default_led_count: 1, max_led_count: 1, is_passive_header: false },
                ],
            },
            ControllerDescriptor {
                id: "nvapi_galax_0".into(),
                name: "NVIDIA GeForce RTX 2070 SUPER (I2C 0x23)".into(),
                driver_family: "GALAX NvAPI I2C".into(),
                compatibility: CompatibilityStatus::Tested,
                capabilities: ControllerCapabilities { direct_rgb: true, per_led: false, flash_save: false, requires_external_service: false },
                pill_label: "RTX 2070S".into(),
                detail: "Connected (I2C 0x23)".into(),
                zones: vec![
                    ZoneDescriptor { id: "nvapi_galax_0:bar".into(), controller_id: "nvapi_galax_0".into(), default_name: "NVIDIA GeForce RTX 2070 SUPER".into(), short_label: "GPU RGB".into(), subtitle: "NvAPI I2C 0x23 • 1 LED".into(), kind: ZoneKind::GpuBar, default_led_count: 1, max_led_count: 1, is_passive_header: false },
                ],
            },
            ControllerDescriptor {
                id: "logitech_046d_c08b".into(),
                name: "Logitech G502 HERO (046D:C08B)".into(),
                driver_family: "Logitech HID++ 2.0".into(),
                compatibility: CompatibilityStatus::Experimental,
                capabilities: ControllerCapabilities { direct_rgb: true, per_led: false, flash_save: false, requires_external_service: false },
                pill_label: "G502 HERO".into(),
                detail: "Connected (HID++ 8070)".into(),
                zones: vec![
                    ZoneDescriptor { id: "logitech_046d_c08b:z0".into(), controller_id: "logitech_046d_c08b".into(), default_name: "Logitech G502 HERO - Primary / DPI".into(), short_label: "Mouse DPI".into(), subtitle: "HID++ 2.0 • 1 LED".into(), kind: ZoneKind::Mouse, default_led_count: 1, max_led_count: 1, is_passive_header: false },
                    ZoneDescriptor { id: "logitech_046d_c08b:z1".into(), controller_id: "logitech_046d_c08b".into(), default_name: "Logitech G502 HERO - Logo".into(), short_label: "Mouse Logo".into(), subtitle: "HID++ 2.0 • 1 LED".into(), kind: ZoneKind::Mouse, default_led_count: 1, max_led_count: 1, is_passive_header: false },
                ],
            },
        ]
    }

    #[test]
    fn unconfigured_all_off_no_state_written() {
        let path = temp_state("fresh");
        let _ = fs::remove_file(&path);
        {
            let eng = RgbEngine::new(Some(path.clone()));
            eng.inject_mock_controllers(sample_mock_descs(), SystemHardwareInfo { motherboard_name: "MSI B550M".into(), gpu_name: "RTX 2070S".into() });
            let st = eng.snapshot_state();
            assert!(!st.lighting_enabled);
            assert!(st.progress_zone_id.is_none());
            assert!(st.telemetry_zone_id.is_none());
            assert_eq!(eng.unconfigured_passive_headers().len(), 2);
            eng.flush_pending_save();
        }
        assert!(!path.exists());
    }

    #[test]
    fn dynamic_header_setup_calibration_and_custom_progress_target() {
        let path = temp_state("setup");
        let _ = fs::remove_file(&path);
        {
            let eng = RgbEngine::new(Some(path.clone()));
            eng.inject_mock_controllers(sample_mock_descs(), SystemHardwareInfo { motherboard_name: "Test MB".into(), gpu_name: "Test GPU".into() });
            eng.save_zone_override("msi_1462_7c95:jrainbow1", ZoneOverride {
                display_name: Some("Top AIO Fans".into()),
                model_id: Some("arctic_p12_argb".into()),
                model_label: Some("3× ARCTIC P12 A-RGB".into()),
                led_count: Some(36),
                per_unit_leds: 12,
                quantity: 3,
                daisy_chained: true,
                kind: Some(ZoneKind::Ring),
                hidden: false,
                configured: true,
            });
            assert_eq!(eng.zone_info("msi_1462_7c95:jrainbow1").unwrap().led_count, 36);
            assert_eq!(eng.unconfigured_passive_headers().len(), 1);

            // Live LED Counter calibration: 10 lit, tip LED #10 (idx 9) pure white, idx 10 black
            eng.set_calibration(Some(("msi_1462_7c95:jrainbow1".into(), 10)));
            eng.refresh_frames_now();
            let fr = eng.copy_latest_frames();
            assert_eq!(fr["msi_1462_7c95:jrainbow1"][9], RgbColor::new(255, 255, 255));
            assert_eq!(fr["msi_1462_7c95:jrainbow1"][10], RgbColor::BLACK);
            eng.set_calibration(None);

            // Assign Steam / Copy / Render progress bar to user-selected header
            assert!(eng.apply_preset("Spider Red & Cyan"));
            eng.update_state(|s| {
                s.auto_case_progress_overlay = true;
                s.progress_zone_id = Some("msi_1462_7c95:jrainbow2".into());
                s.telemetry_enabled = true;
                s.idle_telemetry_mode = IdleTelemetryMode::GpuLoad;
                s.telemetry_zone_id = Some("msi_1462_7c95:jrainbow1".into());
            });
            eng.set_external_progress(50.0, Some("Steam"), ProgressCategory::Download, false);
            eng.refresh_frames_now();
            let fr2 = eng.copy_latest_frames();
            assert!(fr2["msi_1462_7c95:jrainbow2"][14].b > 120);
        }
        assert!(path.exists());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn audio_fft_db_and_cli_parse() {
        let db = HardwareDatabase::load();
        assert!(db.entries.len() >= 25);
        assert!(!db.search("arctic", false).is_empty());

        let sr = 48000;
        let bass: Vec<f32> = (0..2048).map(|i| 0.7 * (2.0 * PI * 65.0 * i as f64 / sr as f64).sin() as f32).collect();
        let a1 = AudioVisualizer::new();
        let s1 = a1.process_mono_samples(&bass, sr);
        assert!(s1.bass > s1.treble && s1.bass >= 0.25);

        let cmd = CliCommand::parse_args(&["--progress".into(), "45".into(), "--label".into(), "Steam".into()]).unwrap();
        assert_eq!(cmd.action, "progress");
        assert_eq!(cmd.label.as_deref(), Some("Steam"));
        assert_eq!(progress::extract_percent("Downloading 73.2%"), Some(73.2));
    }

    #[test]
    fn atomic_save_backup_and_corrupt_recovery() {
        let path = temp_state("atomic");
        let bak = path.with_extension("json.bak");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&bak);
        {
            let eng = RgbEngine::new(Some(path.clone()));
            eng.update_state(|s| s.lighting_enabled = true);
            assert_eq!(eng.config_load_status(), ConfigLoadStatus::Valid);
            eng.update_state(|s| s.progress_bottom_to_top = false);
            assert!(bak.exists());
        }
        fs::write(&path, "{ not valid json").unwrap();
        {
            let eng = RgbEngine::new(Some(path.clone()));
            assert_eq!(eng.config_load_status(), ConfigLoadStatus::RecoveredFromBackup);
            assert!(eng.snapshot_state().lighting_enabled);
            assert!(eng.restore_backup());
            assert_eq!(eng.config_load_status(), ConfigLoadStatus::Valid);
        }
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&bak);
    }

    #[test]
    fn paint_preserves_base_color_profile_ops_and_hotplug_calibration() {
        let path = temp_state("ux_safety");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("json.bak"));
        {
            let eng = RgbEngine::new(Some(path.clone()));
            eng.inject_mock_controllers(sample_mock_descs(), SystemHardwareInfo { motherboard_name: "MSI".into(), gpu_name: "RTX".into() });
            eng.apply_preset("Spider Red & Cyan");
            let base_before = eng.get_config("msi_1462_7c95:jrainbow2").primary_color;
            let painted = RgbColor::new(12, 240, 88);
            eng.paint_led("msi_1462_7c95:jrainbow2", 0, painted);
            let after = eng.get_config("msi_1462_7c95:jrainbow2");
            assert_eq!(after.mode, EffectType::Custom);
            assert_eq!(after.custom_leds[0], painted);
            assert_eq!(after.primary_color, base_before);

            assert!(eng.undo_last_edit());
            assert_ne!(eng.get_config("msi_1462_7c95:jrainbow2").mode, EffectType::Custom);

            eng.save_custom_preset("Night");
            assert!(eng.duplicate_preset("Night", "Night Copy"));
            assert!(eng.rename_custom_preset("Night Copy", "Late Night"));
            assert!(eng.delete_custom_preset("Late Night"));
            assert!(!eng.delete_custom_preset("Spider Red & Cyan"));
            assert!(eng.snapshot_state().lighting_enabled);

            eng.set_calibration(Some(("msi_1462_7c95:jrainbow2".into(), 5)));
            let mut only_wraith = sample_mock_descs();
            only_wraith.retain(|d| d.id == "wraith_2516_0051");
            eng.inject_mock_controllers(only_wraith, SystemHardwareInfo { motherboard_name: "MSI".into(), gpu_name: "RTX".into() });
            assert!(eng.last_notice().unwrap().0.contains("disconnected"));

            eng.update_state(|s| { s.enabled_controllers.remove("logitech_046d_c08b"); });
            eng.inject_mock_controllers(sample_mock_descs(), SystemHardwareInfo { motherboard_name: "MSI".into(), gpu_name: "RTX".into() });
            assert!(eng.pending_new_controllers().iter().any(|(id, _)| id == "logitech_046d_c08b"));
            eng.dismiss_new_controller("logitech_046d_c08b", true);
            assert!(eng.pending_new_controllers().is_empty());

            eng.reset_zone("wraith_2516_0051:ring");
            assert_eq!(eng.get_config("wraith_2516_0051:ring").mode, EffectType::Off);
        }
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("json.bak"));
    }

    #[test]
    fn progress_overlay_overrides_and_restores_any_zone() {
        let path = temp_state("prog_restore");
        let _ = fs::remove_file(&path);
        {
            let eng = RgbEngine::new(Some(path.clone()));
            let strip_id = "openrgb_0:strip".to_string();
            let desc = ControllerDescriptor {
                id: "openrgb_0".into(),
                name: "OpenRGB Generic Strip".into(),
                driver_family: "OpenRGB SDK".into(),
                compatibility: CompatibilityStatus::Experimental,
                capabilities: ControllerCapabilities {
                    direct_rgb: true,
                    per_led: true,
                    flash_save: false,
                    requires_external_service: true,
                },
                pill_label: "Strip".into(),
                detail: "Mock bridged controller".into(),
                zones: vec![ZoneDescriptor {
                    id: strip_id.clone(),
                    controller_id: "openrgb_0".into(),
                    default_name: "Generic 15-LED Strip".into(),
                    short_label: "Strip".into(),
                    subtitle: "OpenRGB Bridge • 15 LEDs".into(),
                    kind: ZoneKind::Strip,
                    default_led_count: 15,
                    max_led_count: 60,
                    is_passive_header: false,
                }],
            };
            eng.inject_mock_controllers(
                vec![desc],
                SystemHardwareInfo {
                    motherboard_name: "Generic PC".into(),
                    gpu_name: "Generic GPU".into(),
                },
            );
            eng.ensure_lighting_ready(false);
            let base = RgbColor::new(255, 40, 20);
            eng.update_component(&strip_id, true, |c| {
                c.mode = EffectType::Solid;
                c.primary_color = base;
            });
            eng.update_state(|s| {
                s.auto_case_progress_overlay = true;
                s.progress_zone_id = Some(strip_id.clone());
            });
            eng.set_external_progress(50.0, Some("Build"), ProgressCategory::Download, false);
            eng.refresh_frames_now();
            let active = eng.copy_latest_frames();
            // Bottom-to-top fill renders cyan/blue at the start edge (index 14) instead of solid red
            assert!(active[&strip_id][14].b > active[&strip_id][14].r);

            eng.clear_external_progress();
            eng.refresh_frames_now();
            let restored = eng.copy_latest_frames();
            assert_eq!(restored[&strip_id][0], base);
            assert_eq!(restored[&strip_id][14], base);
        }
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("json.bak"));
    }
}
