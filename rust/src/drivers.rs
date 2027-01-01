use crate::diagnostics::{
    CompatibilityStatus, ErrorCategory, HardwareCandidateReport, LogLevel, log_event,
};
use crate::hardware_db::SystemHardwareInfo;
use crate::nvapi::NvApiI2c;
use crate::util::{RgbColor, contains_ci};
use crate::win32_hid::{HidDeviceInfo, Win32HidDevice};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ZoneKind {
    #[default]
    Strip,
    Ring,
    Fan,
    Logo,
    GpuBar,
    Mouse,
    Keyboard,
    Board,
    Accent,
}

#[derive(Debug, Clone)]
pub struct ZoneDescriptor {
    pub id: String,
    pub controller_id: String,
    pub default_name: String,
    pub short_label: String,
    pub subtitle: String,
    pub kind: ZoneKind,
    pub default_led_count: usize,
    pub max_led_count: usize,
    pub is_passive_header: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ControllerCapabilities {
    pub direct_rgb: bool,
    pub per_led: bool,
    pub flash_save: bool,
    pub requires_external_service: bool,
}

impl ControllerCapabilities {
    pub fn summary(self) -> String {
        let mut parts = Vec::new();
        if self.direct_rgb { parts.push("Direct"); }
        if self.per_led { parts.push("Per-LED"); }
        if self.flash_save { parts.push("Flash"); }
        if self.requires_external_service { parts.push("External"); }
        if parts.is_empty() { "None".into() } else { parts.join("/") }
    }
}

#[derive(Debug, Clone)]
pub struct ControllerDescriptor {
    pub id: String,
    pub name: String,
    pub driver_family: String,
    pub compatibility: CompatibilityStatus,
    pub capabilities: ControllerCapabilities,
    #[allow(dead_code)]
    pub pill_label: String,
    pub detail: String,
    pub zones: Vec<ZoneDescriptor>,
}

pub trait RgbController: Send {
    fn descriptor(&self) -> &ControllerDescriptor;
    fn invalidate_cache(&mut self);
    fn send_zones(&mut self, frames: &HashMap<String, Vec<RgbColor>>, force: bool) -> bool;
    fn send_all_off(&mut self) -> bool;
    fn last_error(&self) -> Option<String> {
        None
    }
    fn save_flash(&mut self, _zone_id: &str, _color: RgbColor) -> Result<(), (ErrorCategory, String)> {
        Err((
            ErrorCategory::UnsupportedOperation,
            "This controller does not support saving colors to flash memory.".into(),
        ))
    }
}

/// Optional read-only NVIDIA telemetry handle (works on any NVIDIA GPU, regardless of RGB vendor).
pub struct NvTelemetrySource {
    nvapi: NvApiI2c,
    gpu_idx: usize,
}

impl NvTelemetrySource {
    pub fn sample(&self) -> Option<(i32, i32)> {
        self.nvapi.try_get_telemetry(self.gpu_idx)
    }
}

/// Discovers all compatible RGB controllers automatically via HID enumeration, NvAPI I2C,
/// and optionally a local OpenRGB SDK server when enabled by the user.
/// Strictly passive: performs zero lighting writes.
pub fn probe_all_controllers_with_options(
    sys_info: &SystemHardwareInfo,
    openrgb_addr: Option<&str>,
) -> (
    Vec<Box<dyn RgbController>>,
    Option<NvTelemetrySource>,
    Vec<HardwareCandidateReport>,
) {
    let hid = Win32HidDevice::enumerate();
    let mut controllers: Vec<Box<dyn RgbController>> = Vec::new();
    let mut candidates: Vec<HardwareCandidateReport> = Vec::new();

    // 1. MSI Mystic Light 185-byte motherboard controllers (1462:*)
    controllers.extend(MsiMysticController::probe(&hid, sys_info, &mut candidates));

    // 2. AMD Wraith Prism USB coolers (2516:0051)
    if let Some(c) = WraithPrismController::probe(&hid, &mut candidates) {
        controllers.push(Box::new(c));
    }

    // 3. NVIDIA GPUs (telemetry for all NVIDIA cards + GALAX I2C 0x23 RGB)
    let (gpu_ctrls, telemetry) = GalaxGpuController::probe_all(sys_info, &mut candidates);
    for g in gpu_ctrls {
        controllers.push(Box::new(g));
    }

    // 4. Logitech G-Series HID++ 2.0 devices (046D:*, dynamic RGB feature 0x8070/0x8071)
    controllers.extend(LogitechHidppController::probe_all(&hid, &mut candidates));

    // 5. ASUS Aura USB motherboard / addressable controllers (0B05:*, 65-byte 0xEC, Experimental)
    controllers.extend(AsusAuraUsbController::probe_all(&hid, &mut candidates));

    // 6. Optional local OpenRGB SDK bridge (OFF by default - zero network traffic unless enabled!)
    if let Some(addr) = openrgb_addr {
        controllers.extend(crate::openrgb_bridge::OpenRgbBridgeController::probe(
            addr,
            &mut candidates,
        ));
    }

    // 7. Passive awareness of other known RGB vendors (marked DetectedOnly so 0-zone reports are actionable)
    let mut seen_unsup: HashSet<(u16, u16)> = HashSet::new();
    for d in &hid {
        let vendor = match d.vendor_id {
            0x048D => Some("Gigabyte RGB Fusion (use OpenRGB bridge or future adapter)"),
            0x26CE => Some("ASRock Polychrome (use OpenRGB bridge or future adapter)"),
            0x1B1C => Some("Corsair iCUE (use OpenRGB bridge or future adapter)"),
            0x1532 => Some("Razer Chroma (use OpenRGB bridge or future adapter)"),
            0x1E71 => Some("NZXT CAM (use OpenRGB bridge or future adapter)"),
            0x0CF2 => Some("Lian Li L-Connect (use OpenRGB bridge or future adapter)"),
            _ => None,
        };
        if let Some(label) = vendor
            && seen_unsup.insert((d.vendor_id, d.product_id))
        {
            candidates.push(HardwareCandidateReport {
                kind: "HID",
                identifier: format!("{:04X}:{:04X}", d.vendor_id, d.product_id),
                usage_page: d.usage_page,
                usage: d.usage,
                input_len: d.input_length,
                output_len: d.output_length,
                feature_len: d.feature_length,
                matched_driver: None,
                init_status: "unsupported".into(),
                compatibility: CompatibilityStatus::DetectedOnly,
                zones: 0,
                error_category: None,
                note: label.into(),
            });
        }
    }

    log_event(
        LogLevel::Info,
        "drivers",
        "probe_complete",
        None,
        None,
        format!(
            "Found {} controller(s), {} candidate(s), nvapi={}, openrgb={}",
            controllers.len(),
            candidates.len(),
            telemetry.is_some(),
            openrgb_addr.is_some()
        ),
    );
    (controllers, telemetry, candidates)
}

/// Generalized MSI Mystic Light 185-byte HID motherboard controller (1462:*).
pub struct MsiMysticController {
    desc: ControllerDescriptor,
    dev: Win32HidDevice,
    direct_configured: bool,
    pkt725: [u8; 725],
    last725: [u8; 725],
    has_last725: bool,
    id_jrainbow1: String,
    id_jrainbow2: String,
    id_onboard: String,
    id_jrgb1: String,
    id_jrgb2: String,
}

impl MsiMysticController {
    const VID: u16 = 0x1462;
    const OFF_JRGB1: usize = 1;
    const OFF_JPIPE1: usize = 11;
    const OFF_JPIPE2: usize = 21;
    const OFF_JRAINBOW1: usize = 31;
    const OFF_JRAINBOW2: usize = 42;
    const OFF_JCORSAIR: usize = 53;
    const OFF_JCORSAIR_OUTER: usize = 64;
    const OFF_ONBOARD: usize = 74;
    const OFF_JRGB2: usize = 174;
    const OFF_SAVE: usize = 184;

    const IDX_ONBOARD: usize = 0; // 6 LEDs
    const IDX_JRGB1: usize = 6; // 1 LED
    const IDX_JRGB2: usize = 7; // 1 LED
    const IDX_JRAINBOW1: usize = 8; // 40 slots (8..48)
    const IDX_JRAINBOW2: usize = 48; // 40 slots (48..88)

    fn probe(
        hid: &[HidDeviceInfo],
        sys_info: &SystemHardwareInfo,
        candidates_out: &mut Vec<HardwareCandidateReport>,
    ) -> Vec<Box<dyn RgbController>> {
        let mut by_pid: HashMap<u16, Vec<&HidDeviceInfo>> = HashMap::new();
        for d in hid {
            if d.vendor_id == Self::VID && d.feature_length >= 185 {
                by_pid.entry(d.product_id).or_default().push(d);
            }
        }

        let mut out: Vec<Box<dyn RgbController>> = Vec::new();
        for (pid, mut candidates) in by_pid {
            candidates.sort_by(|a, b| {
                let ap = (a.usage_page == 0x0001 && a.usage == 0x0000) as u8;
                let bp = (b.usage_page == 0x0001 && b.usage == 0x0000) as u8;
                bp.cmp(&ap).then_with(|| b.feature_length.cmp(&a.feature_length))
            });

            let mut opened = false;
            for info in candidates {
                let Ok(dev) = Win32HidDevice::open(&info.path) else {
                    candidates_out.push(HardwareCandidateReport {
                        kind: "HID",
                        identifier: format!("{:04X}:{:04X}", Self::VID, pid),
                        usage_page: info.usage_page,
                        usage: info.usage,
                        input_len: info.input_length,
                        output_len: info.output_length,
                        feature_len: info.feature_length,
                        matched_driver: Some("MSI Mystic Light".into()),
                        init_status: "failed".into(),
                        compatibility: CompatibilityStatus::Tested,
                        zones: 0,
                        error_category: Some(ErrorCategory::DeviceBusy),
                        note: "Could not open HID interface (busy or access denied).".into(),
                    });
                    continue;
                };
                let cid = format!("msi_{:04x}_{:04x}", Self::VID, pid);
                let id_jrainbow1 = format!("{cid}:jrainbow1");
                let id_jrainbow2 = format!("{cid}:jrainbow2");
                let id_onboard = format!("{cid}:onboard");
                let id_jrgb1 = format!("{cid}:jrgb1");
                let id_jrgb2 = format!("{cid}:jrgb2");

                let mb_name = if contains_ci(&sys_info.motherboard_name, "MSI") {
                    sys_info.motherboard_name.clone()
                } else {
                    format!("MSI Mystic Light ({:04X}:{:04X})", Self::VID, pid)
                };

                let zones = vec![
                    ZoneDescriptor {
                        id: id_jrainbow2.clone(),
                        controller_id: cid.clone(),
                        default_name: "JRAINBOW2 (5V ARGB)".into(),
                        short_label: "JRAINBOW2".into(),
                        subtitle: "5V 3-Pin ARGB Header • Passive".into(),
                        kind: ZoneKind::Strip,
                        default_led_count: 15,
                        max_led_count: 40,
                        is_passive_header: true,
                    },
                    ZoneDescriptor {
                        id: id_jrainbow1.clone(),
                        controller_id: cid.clone(),
                        default_name: "JRAINBOW1 (5V ARGB)".into(),
                        short_label: "JRAINBOW1".into(),
                        subtitle: "5V 3-Pin ARGB Header • Passive".into(),
                        kind: ZoneKind::Strip,
                        default_led_count: 15,
                        max_led_count: 40,
                        is_passive_header: true,
                    },
                    ZoneDescriptor {
                        id: id_onboard.clone(),
                        controller_id: cid.clone(),
                        default_name: "Motherboard Onboard".into(),
                        short_label: "MB Onboard".into(),
                        subtitle: format!("{mb_name} • 6 LEDs"),
                        kind: ZoneKind::Board,
                        default_led_count: 6,
                        max_led_count: 6,
                        is_passive_header: false,
                    },
                    ZoneDescriptor {
                        id: id_jrgb1.clone(),
                        controller_id: cid.clone(),
                        default_name: "JRGB1 (12V RGB)".into(),
                        short_label: "JRGB1".into(),
                        subtitle: "12V 4-Pin Header • Passive".into(),
                        kind: ZoneKind::Accent,
                        default_led_count: 1,
                        max_led_count: 1,
                        is_passive_header: true,
                    },
                    ZoneDescriptor {
                        id: id_jrgb2.clone(),
                        controller_id: cid.clone(),
                        default_name: "JRGB2 (12V RGB)".into(),
                        short_label: "JRGB2".into(),
                        subtitle: "12V 4-Pin Header • Passive".into(),
                        kind: ZoneKind::Accent,
                        default_led_count: 1,
                        max_led_count: 1,
                        is_passive_header: true,
                    },
                ];

                let desc = ControllerDescriptor {
                    id: cid.clone(),
                    name: format!("{mb_name} ({:04X}:{:04X})", Self::VID, pid),
                    driver_family: "MSI Mystic Light".into(),
                    compatibility: CompatibilityStatus::Tested,
                    capabilities: ControllerCapabilities {
                        direct_rgb: true,
                        per_led: true,
                        flash_save: true,
                        requires_external_service: false,
                    },
                    pill_label: "MSI Board".into(),
                    detail: format!("Connected ({:04X}:{:04X})", Self::VID, pid),
                    zones,
                };
                candidates_out.push(HardwareCandidateReport {
                    kind: "HID",
                    identifier: format!("{:04X}:{:04X}", Self::VID, pid),
                    usage_page: info.usage_page,
                    usage: info.usage,
                    input_len: info.input_length,
                    output_len: info.output_length,
                    feature_len: info.feature_length,
                    matched_driver: Some("MSI Mystic Light".into()),
                    init_status: "ready".into(),
                    compatibility: CompatibilityStatus::Tested,
                    zones: desc.zones.len(),
                    error_category: None,
                    note: "JRAINBOW max 40 LEDs; flash save supported on JRAINBOW1/2 only.".into(),
                });
                log_event(LogLevel::Info, "drivers", "controller_ready", Some(&cid), None, "MSI Mystic Light ready");
                out.push(Box::new(Self {
                    desc,
                    dev,
                    direct_configured: false,
                    pkt725: [0u8; 725],
                    last725: [0u8; 725],
                    has_last725: false,
                    id_jrainbow1,
                    id_jrainbow2,
                    id_onboard,
                    id_jrgb1,
                    id_jrgb2,
                }));
                opened = true;
                break;
            }
            let _ = opened;
        }
        out
    }

    fn build_enable_pkt() -> [u8; 185] {
        let mut pkt = [0u8; 185];
        pkt[0] = 0x52;
        let set_zone = |p: &mut [u8; 185], off: usize, eff: u8, sb: u8, flags: u8, extra: Option<u8>| {
            p[off] = eff;
            p[off + 4] = sb;
            p[off + 8] = flags;
            if let Some(ex) = extra {
                p[off + 10] = ex;
            }
        };
        set_zone(&mut pkt, Self::OFF_JRGB1, 0x01, 0x08, 0x80, None);
        set_zone(&mut pkt, Self::OFF_JPIPE1, 0x01, 0x2A, 0x80, None);
        set_zone(&mut pkt, Self::OFF_JPIPE2, 0x01, 0x2A, 0x80, None);
        set_zone(&mut pkt, Self::OFF_JRAINBOW1, 0x01, 0x29, 0x80, Some(40));
        set_zone(&mut pkt, Self::OFF_JRAINBOW2, 0x01, 0x29, 0x80, Some(40));
        pkt[Self::OFF_JCORSAIR] = 0x01;
        pkt[Self::OFF_JCORSAIR + 4] = 0x29;
        pkt[Self::OFF_JCORSAIR + 8] = 0x82;
        pkt[Self::OFF_JCORSAIR + 10] = 120;
        set_zone(&mut pkt, Self::OFF_JCORSAIR_OUTER, 0x01, 0x28, 0x80, None);
        set_zone(&mut pkt, Self::OFF_ONBOARD, 0x25, 0xA9, 0xBF, None);
        for i in 1..10 {
            set_zone(&mut pkt, Self::OFF_ONBOARD + i * 10, 0x01, 0x28, 0x80, None);
        }
        set_zone(&mut pkt, Self::OFF_JRGB2, 0x01, 0x2A, 0x80, None);
        pkt
    }

    fn write_packet(
        &mut self,
        jr1: &[RgbColor],
        jr2: &[RgbColor],
        onboard: &[RgbColor],
        jrgb1: RgbColor,
        jrgb2: RgbColor,
        force: bool,
    ) -> bool {
        if !self.direct_configured {
            let en = Self::build_enable_pkt();
            if !self.dev.send_feature_report(&en) {
                return false;
            }
            self.direct_configured = true;
            self.has_last725 = false;
        }

        self.pkt725.fill(0);
        self.pkt725[0] = 0x53;
        self.pkt725[1] = 0x25;
        self.pkt725[2] = 0x06;
        let put = |p: &mut [u8; 725], idx: usize, c: RgbColor| {
            let b = 5 + idx * 3;
            p[b] = c.r;
            p[b + 1] = c.g;
            p[b + 2] = c.b;
        };
        for (i, &c) in onboard.iter().take(6).enumerate() {
            put(&mut self.pkt725, Self::IDX_ONBOARD + i, c);
        }
        put(&mut self.pkt725, Self::IDX_JRGB1, jrgb1);
        put(&mut self.pkt725, Self::IDX_JRGB2, jrgb2);
        for (i, &c) in jr1.iter().take(40).enumerate() {
            put(&mut self.pkt725, Self::IDX_JRAINBOW1 + i, c);
        }
        for (i, &c) in jr2.iter().take(40).enumerate() {
            put(&mut self.pkt725, Self::IDX_JRAINBOW2 + i, c);
        }

        if !force && self.has_last725 && self.pkt725 == self.last725 {
            return true;
        }
        let ok = self.dev.send_feature_report(&self.pkt725);
        if ok {
            self.last725.copy_from_slice(&self.pkt725);
            self.has_last725 = true;
        } else {
            self.direct_configured = false;
            self.has_last725 = false;
        }
        ok
    }
}

impl RgbController for MsiMysticController {
    fn descriptor(&self) -> &ControllerDescriptor {
        &self.desc
    }
    fn invalidate_cache(&mut self) {
        self.direct_configured = false;
        self.has_last725 = false;
    }
    fn send_zones(&mut self, frames: &HashMap<String, Vec<RgbColor>>, force: bool) -> bool {
        let jr1 = frames.get(&self.id_jrainbow1).map(Vec::as_slice).unwrap_or(&[]);
        let jr2 = frames.get(&self.id_jrainbow2).map(Vec::as_slice).unwrap_or(&[]);
        let ob = frames.get(&self.id_onboard).map(Vec::as_slice).unwrap_or(&[]);
        let g1 = frames.get(&self.id_jrgb1).and_then(|v| v.first()).copied().unwrap_or(RgbColor::BLACK);
        let g2 = frames.get(&self.id_jrgb2).and_then(|v| v.first()).copied().unwrap_or(RgbColor::BLACK);
        self.write_packet(jr1, jr2, ob, g1, g2, force)
    }
    fn send_all_off(&mut self) -> bool {
        self.write_packet(&[], &[], &[], RgbColor::BLACK, RgbColor::BLACK, true)
    }
    fn last_error(&self) -> Option<String> {
        self.dev.last_error().map(ToOwned::to_owned)
    }
    fn save_flash(&mut self, zone_id: &str, color: RgbColor) -> Result<(), (ErrorCategory, String)> {
        let Some(off) = Self::flash_offset_for_zone(&self.id_jrainbow1, &self.id_jrainbow2, zone_id)
        else {
            log_event(
                LogLevel::Warn,
                "drivers",
                "flash_unsupported_zone",
                Some(&self.desc.id),
                Some(ErrorCategory::UnsupportedOperation),
                format!("Flash save rejected for zone {zone_id}"),
            );
            return Err((
                ErrorCategory::UnsupportedOperation,
                "This controller does not support saving this zone to flash.".into(),
            ));
        };
        let mut pkt = self
            .dev
            .get_feature_report(0x52, 185)
            .filter(|b| b.len() == 185)
            .unwrap_or_else(|| vec![0u8; 185]);
        pkt[0] = 0x52;
        let sb_flags = ((10 & 0x1F) << 2 | 0x01) as u8;
        pkt[off] = 0x01;
        pkt[off + 1] = color.r;
        pkt[off + 2] = color.g;
        pkt[off + 3] = color.b;
        pkt[off + 4] = sb_flags;
        pkt[off + 5] = color.r;
        pkt[off + 6] = color.g;
        pkt[off + 7] = color.b;
        pkt[off + 8] = 0x80;
        pkt[off + 9] = 0;
        pkt[off + 10] = 40;
        pkt[Self::OFF_SAVE] = 0;
        let _ = self.dev.send_feature_report(&pkt);
        pkt[Self::OFF_SAVE] = 1;
        let ok = self.dev.send_feature_report(&pkt);
        self.direct_configured = false;
        if ok {
            log_event(
                LogLevel::Info,
                "drivers",
                "flash_saved",
                Some(&self.desc.id),
                None,
                format!("Saved {zone_id} (offset {off}) to MSI flash"),
            );
            Ok(())
        } else {
            log_event(
                LogLevel::Error,
                "drivers",
                "flash_write_failed",
                Some(&self.desc.id),
                Some(ErrorCategory::WriteTimeout),
                format!("Flash save failed for {zone_id}"),
            );
            Err((
                ErrorCategory::WriteTimeout,
                "Hardware did not accept flash save. Check connection and retry.".into(),
            ))
        }
    }
}

impl MsiMysticController {
    /// Returns the explicit MSI flash report offset for a zone, or None if unsupported.
    pub fn flash_offset_for_zone(id_jrainbow1: &str, id_jrainbow2: &str, zone_id: &str) -> Option<usize> {
        if zone_id == id_jrainbow1 {
            Some(Self::OFF_JRAINBOW1)
        } else if zone_id == id_jrainbow2 {
            Some(Self::OFF_JRAINBOW2)
        } else {
            None
        }
    }
}

/// AMD Wraith Prism (2516:0051) USB HID cooler controller.
pub struct WraithPrismController {
    desc: ControllerDescriptor,
    dev: Win32HidDevice,
    direct_enabled: bool,
    pkt65: [u8; 65],
    last_logo: RgbColor,
    last_fan: RgbColor,
    last_ring: [RgbColor; 15],
    has_last: bool,
    id_ring: String,
    id_fan: String,
    id_logo: String,
}

impl WraithPrismController {
    const VID: u16 = 0x2516;
    const PID: u16 = 0x0051;
    const RING_IDS: [u8; 15] = [
        0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x10, 0x0F, 0x0E, 0x0D, 0x0C, 0x0B, 0x0A, 0x09,
    ];
    const LOGO_FAN_IDS: [u8; 2] = [0x00, 0x01];

    fn probe(
        hid: &[HidDeviceInfo],
        candidates_out: &mut Vec<HardwareCandidateReport>,
    ) -> Option<Self> {
        let mut candidates: Vec<&HidDeviceInfo> = hid
            .iter()
            .filter(|d| d.vendor_id == Self::VID && d.product_id == Self::PID)
            .collect();
        candidates.sort_by(|a, b| {
            let am = contains_ci(&a.path, "mi_01") as u8;
            let bm = contains_ci(&b.path, "mi_01") as u8;
            bm.cmp(&am)
                .then_with(|| (b.usage_page == 0xFF00).cmp(&(a.usage_page == 0xFF00)))
                .then_with(|| (b.output_length >= 65).cmp(&(a.output_length >= 65)))
        });

        for info in candidates {
            let Ok(dev) = Win32HidDevice::open(&info.path) else {
                continue;
            };
            let cid = "wraith_2516_0051".to_string();
            let id_ring = format!("{cid}:ring");
            let id_fan = format!("{cid}:fan");
            let id_logo = format!("{cid}:logo");
            let desc = ControllerDescriptor {
                id: cid.clone(),
                name: "AMD Wraith Prism (2516:0051)".into(),
                driver_family: "AMD Wraith Prism".into(),
                compatibility: CompatibilityStatus::Tested,
                capabilities: ControllerCapabilities {
                    direct_rgb: true,
                    per_led: true,
                    flash_save: false,
                    requires_external_service: false,
                },
                pill_label: "Wraith Prism".into(),
                detail: "Connected (USB HID)".into(),
                zones: vec![
                    ZoneDescriptor {
                        id: id_ring.clone(),
                        controller_id: cid.clone(),
                        default_name: "Wraith Prism - Ring".into(),
                        short_label: "Cooler Ring".into(),
                        subtitle: "USB HID • 15 LEDs".into(),
                        kind: ZoneKind::Ring,
                        default_led_count: 15,
                        max_led_count: 15,
                        is_passive_header: false,
                    },
                    ZoneDescriptor {
                        id: id_fan.clone(),
                        controller_id: cid.clone(),
                        default_name: "Wraith Prism - Fan Hub".into(),
                        short_label: "Cooler Fan".into(),
                        subtitle: "USB HID • 1 LED".into(),
                        kind: ZoneKind::Fan,
                        default_led_count: 1,
                        max_led_count: 1,
                        is_passive_header: false,
                    },
                    ZoneDescriptor {
                        id: id_logo.clone(),
                        controller_id: cid.clone(),
                        default_name: "Wraith Prism - AMD Logo".into(),
                        short_label: "Cooler Logo".into(),
                        subtitle: "USB HID • 1 LED".into(),
                        kind: ZoneKind::Logo,
                        default_led_count: 1,
                        max_led_count: 1,
                        is_passive_header: false,
                    },
                ],
            };
            candidates_out.push(HardwareCandidateReport {
                kind: "HID",
                identifier: "2516:0051".into(),
                usage_page: info.usage_page,
                usage: info.usage,
                input_len: info.input_length,
                output_len: info.output_length,
                feature_len: info.feature_length,
                matched_driver: Some("AMD Wraith Prism".into()),
                init_status: "ready".into(),
                compatibility: CompatibilityStatus::Tested,
                zones: desc.zones.len(),
                error_category: None,
                note: String::new(),
            });
            return Some(Self {
                desc,
                dev,
                direct_enabled: false,
                pkt65: [0u8; 65],
                last_logo: RgbColor::BLACK,
                last_fan: RgbColor::BLACK,
                last_ring: [RgbColor::BLACK; 15],
                has_last: false,
                id_ring,
                id_fan,
                id_logo,
            });
        }
        None
    }

    fn xfer(&mut self, pkt: &[u8]) -> bool {
        if !self.dev.write(pkt, 500) {
            return false;
        }
        let _ = self.dev.read(64, 100);
        true
    }

    fn enable_direct(&mut self) -> bool {
        let mut p = [0u8; 65];
        p[1] = 0x41;
        p[2] = 0x03;
        if !self.xfer(&p) {
            return false;
        }
        let mut a = [0u8; 65];
        a[1] = 0x51;
        a[2] = 0x28;
        a[5] = 0xE0;
        self.direct_enabled = self.xfer(&a);
        self.direct_enabled
    }

    fn send_pkt(&mut self, ids: &[u8], cols: &[RgbColor]) -> bool {
        let count = ids.len().min(cols.len()).min(15);
        self.pkt65.fill(0);
        self.pkt65[1] = 0xC0;
        self.pkt65[2] = 0x01;
        self.pkt65[3] = count as u8;
        for i in 0..count {
            let off = 5 + i * 4;
            self.pkt65[off] = ids[i];
            self.pkt65[off + 1] = cols[i].r;
            self.pkt65[off + 2] = cols[i].g;
            self.pkt65[off + 3] = cols[i].b;
        }
        let buf = self.pkt65;
        self.xfer(&buf)
    }

    fn write_all(&mut self, logo: RgbColor, fan: RgbColor, ring: &[RgbColor], force: bool) -> bool {
        if !self.direct_enabled && !self.enable_direct() {
            return false;
        }
        let rlen = ring.len().min(15);
        let lf_same = self.has_last && self.last_logo == logo && self.last_fan == fan;
        let ring_same = self.has_last && self.last_ring[..rlen] == ring[..rlen];
        if !force && lf_same && ring_same {
            return true;
        }
        let mut ok = true;
        if force || !lf_same {
            ok &= self.send_pkt(&Self::LOGO_FAN_IDS, &[logo, fan]);
            if ok {
                self.last_logo = logo;
                self.last_fan = fan;
            }
        }
        if ok && (force || !ring_same) {
            let mut padded = [RgbColor::BLACK; 15];
            padded[..rlen].copy_from_slice(&ring[..rlen]);
            ok &= self.send_pkt(&Self::RING_IDS, &padded);
            if ok {
                self.last_ring = padded;
            }
        }
        if !ok {
            self.direct_enabled = false;
            self.has_last = false;
            return false;
        }
        self.has_last = true;
        true
    }
}

impl RgbController for WraithPrismController {
    fn descriptor(&self) -> &ControllerDescriptor {
        &self.desc
    }
    fn invalidate_cache(&mut self) {
        self.direct_enabled = false;
        self.has_last = false;
    }
    fn send_zones(&mut self, frames: &HashMap<String, Vec<RgbColor>>, force: bool) -> bool {
        let logo = frames.get(&self.id_logo).and_then(|v| v.first()).copied().unwrap_or(RgbColor::BLACK);
        let fan = frames.get(&self.id_fan).and_then(|v| v.first()).copied().unwrap_or(RgbColor::BLACK);
        let ring = frames.get(&self.id_ring).map(Vec::as_slice).unwrap_or(&[]);
        self.write_all(logo, fan, ring, force)
    }
    fn send_all_off(&mut self) -> bool {
        self.write_all(RgbColor::BLACK, RgbColor::BLACK, &[], true)
    }
    fn last_error(&self) -> Option<String> {
        self.dev.last_error().map(ToOwned::to_owned)
    }
}

/// GALAX / NvAPI I2C 0x23 GPU controller (probes all installed NVIDIA GPUs).
pub struct GalaxGpuController {
    desc: ControllerDescriptor,
    nvapi: NvApiI2c,
    gpu_idx: usize,
    static_set: bool,
    last_color: Option<RgbColor>,
    id_bar: String,
}

impl GalaxGpuController {
    const I2C_ADDR: u8 = 0x23;

    fn probe_all(
        sys_info: &SystemHardwareInfo,
        candidates_out: &mut Vec<HardwareCandidateReport>,
    ) -> (Vec<Self>, Option<NvTelemetrySource>) {
        let mut nvapi = NvApiI2c::new();
        if !nvapi.initialize() || nvapi.gpu_count() == 0 {
            candidates_out.push(HardwareCandidateReport {
                kind: "GPU I2C",
                identifier: sys_info.gpu_name.clone(),
                usage_page: 0,
                usage: 0,
                input_len: 0,
                output_len: 0,
                feature_len: 0,
                matched_driver: None,
                init_status: "not attempted".into(),
                compatibility: CompatibilityStatus::Unsupported,
                zones: 0,
                error_category: None,
                note: "NvAPI unavailable or no NVIDIA GPU found.".into(),
            });
            return (Vec::new(), None);
        }

        let mut ctrls = Vec::new();
        for i in 0..nvapi.gpu_count() {
            let probe_byte = nvapi.read_byte_data(Self::I2C_ADDR, 0x00, i);
            if matches!(probe_byte, Some(0x27 | 0x30)) {
                let mut dev_nvapi = NvApiI2c::new();
                if !dev_nvapi.initialize() {
                    continue;
                }
                let cid = format!("nvapi_galax_{i}");
                let id_bar = format!("{cid}:bar");
                let gpu_name = if contains_ci(&sys_info.gpu_name, "NVIDIA")
                    || contains_ci(&sys_info.gpu_name, "RTX")
                    || contains_ci(&sys_info.gpu_name, "GTX")
                {
                    sys_info.gpu_name.clone()
                } else {
                    format!("NVIDIA GPU #{i} RGB")
                };
                let pill = if gpu_name.len() > 14 {
                    gpu_name
                        .replace("NVIDIA GeForce ", "")
                        .replace(" SUPER", "S")
                        .chars()
                        .take(14)
                        .collect()
                } else {
                    gpu_name.clone()
                };
                let desc = ControllerDescriptor {
                    id: cid.clone(),
                    name: format!("{gpu_name} (I2C 0x23)"),
                    driver_family: "GALAX NvAPI I2C".into(),
                    compatibility: CompatibilityStatus::Tested,
                    capabilities: ControllerCapabilities {
                        direct_rgb: true,
                        per_led: false,
                        flash_save: false,
                        requires_external_service: false,
                    },
                    pill_label: pill,
                    detail: "Connected (I2C 0x23)".into(),
                    zones: vec![ZoneDescriptor {
                        id: id_bar.clone(),
                        controller_id: cid,
                        default_name: gpu_name,
                        short_label: "GPU RGB".into(),
                        subtitle: "NvAPI I2C 0x23 • 1 LED".into(),
                        kind: ZoneKind::GpuBar,
                        default_led_count: 1,
                        max_led_count: 1,
                        is_passive_header: false,
                    }],
                };
                candidates_out.push(HardwareCandidateReport {
                    kind: "GPU I2C",
                    identifier: format!("GPU #{i} (I2C 0x23)"),
                    usage_page: 0,
                    usage: 0,
                    input_len: 0,
                    output_len: 0,
                    feature_len: 0,
                    matched_driver: Some("GALAX NvAPI I2C".into()),
                    init_status: "ready".into(),
                    compatibility: CompatibilityStatus::Tested,
                    zones: 1,
                    error_category: None,
                    note: format!("Probe byte: 0x{:02X}", probe_byte.unwrap_or(0)),
                });
                ctrls.push(Self {
                    desc,
                    nvapi: dev_nvapi,
                    gpu_idx: i,
                    static_set: false,
                    last_color: None,
                    id_bar,
                });
            } else {
                candidates_out.push(HardwareCandidateReport {
                    kind: "GPU I2C",
                    identifier: format!("GPU #{i} (I2C 0x23)"),
                    usage_page: 0,
                    usage: 0,
                    input_len: 0,
                    output_len: 0,
                    feature_len: 0,
                    matched_driver: None,
                    init_status: "unsupported".into(),
                    compatibility: CompatibilityStatus::DetectedOnly,
                    zones: 0,
                    error_category: Some(ErrorCategory::ProbeMismatch),
                    note: "NVIDIA GPU telemetry available; GALAX I2C RGB signature not matched.".into(),
                });
            }
        }

        let tel = Some(NvTelemetrySource { nvapi, gpu_idx: 0 });
        (ctrls, tel)
    }

    fn set_color(&mut self, c: RgbColor, force: bool) -> bool {
        if !force && self.last_color == Some(c) {
            return true;
        }
        if !self.static_set {
            if !self.nvapi.write_byte_data(Self::I2C_ADDR, 0x05, 0x00, self.gpu_idx)
                || !self.nvapi.write_byte_data(Self::I2C_ADDR, 0x06, 0x01, self.gpu_idx)
            {
                return false;
            }
            self.static_set = true;
        }
        let ok = self.nvapi.write_byte_data(Self::I2C_ADDR, 0x02, c.r, self.gpu_idx)
            && self.nvapi.write_byte_data(Self::I2C_ADDR, 0x03, c.g, self.gpu_idx)
            && self.nvapi.write_byte_data(Self::I2C_ADDR, 0x04, c.b, self.gpu_idx);
        if ok {
            self.last_color = Some(c);
        }
        ok
    }
}

impl RgbController for GalaxGpuController {
    fn descriptor(&self) -> &ControllerDescriptor {
        &self.desc
    }
    fn invalidate_cache(&mut self) {
        self.static_set = false;
        self.last_color = None;
    }
    fn send_zones(&mut self, frames: &HashMap<String, Vec<RgbColor>>, force: bool) -> bool {
        let c = frames.get(&self.id_bar).and_then(|v| v.first()).copied().unwrap_or(RgbColor::BLACK);
        self.set_color(c, force)
    }
    fn send_all_off(&mut self) -> bool {
        self.set_color(RgbColor::BLACK, true)
    }
    fn last_error(&self) -> Option<String> {
        self.nvapi.last_error().map(ToOwned::to_owned)
    }
}

/// Generalized Logitech G-Series HID++ 2.0 controller (046D:*, auto-discovers RGB 0x8070/0x8071).
pub struct LogitechHidppController {
    desc: ControllerDescriptor,
    dev: Win32HidDevice,
    device_index: u8,
    rgb_feature_idx: u8,
    rgb_page: u16,
    sw_ctrl_set: bool,
    zone_ids: Vec<String>,
    last_colors: Vec<RgbColor>,
}

impl LogitechHidppController {
    const VID: u16 = 0x046D;

    fn friendly_name(pid: u16) -> (&'static str, &'static str, ZoneKind) {
        match pid {
            0xC08B => ("Logitech G502 HERO", "G502 HERO", ZoneKind::Mouse),
            0xC08D => ("Logitech G502 LIGHTSPEED", "G502 LS", ZoneKind::Mouse),
            0xC332 => ("Logitech G502 Proteus Spectrum", "G502 PS", ZoneKind::Mouse),
            0xC084 => ("Logitech G102 / G203 Prodigy", "G203 Mouse", ZoneKind::Mouse),
            0xC092 => ("Logitech G203 LIGHTSYNC", "G203 Mouse", ZoneKind::Mouse),
            0xC094 => ("Logitech G PRO X Superlight", "G PRO X", ZoneKind::Mouse),
            0xC088 => ("Logitech G PRO Wireless", "G PRO Mouse", ZoneKind::Mouse),
            0xC08C => ("Logitech G PRO Gaming Mouse", "G PRO Mouse", ZoneKind::Mouse),
            0xC081 => ("Logitech G900 Chaos Spectrum", "G900 Mouse", ZoneKind::Mouse),
            0xC086 => ("Logitech G903 Wireless", "G903 Mouse", ZoneKind::Mouse),
            0xC087 => ("Logitech G703 Wireless", "G703 Mouse", ZoneKind::Mouse),
            0xC090 => ("Logitech G703 HERO Wireless", "G703 HERO", ZoneKind::Mouse),
            0xC099 => ("Logitech G502 X Plus", "G502 X", ZoneKind::Mouse),
            0xC335 => ("Logitech G910 Orion Spectrum", "G910 KB", ZoneKind::Keyboard),
            0xC336 => ("Logitech G213 Prodigy", "G213 KB", ZoneKind::Keyboard),
            0xC33C => ("Logitech G512 / G513 RGB", "G513 KB", ZoneKind::Keyboard),
            0xC33F | 0xC33E => ("Logitech G815 / G915", "G Keyboard", ZoneKind::Keyboard),
            0xC339 => ("Logitech G PRO Keyboard", "G PRO KB", ZoneKind::Keyboard),
            _ => ("Logitech G-Series HID++", "Logitech G", ZoneKind::Mouse),
        }
    }

    fn probe_all(
        hid: &[HidDeviceInfo],
        candidates_out: &mut Vec<HardwareCandidateReport>,
    ) -> Vec<Box<dyn RgbController>> {
        let mut seen_pids = HashSet::new();
        let mut out: Vec<Box<dyn RgbController>> = Vec::new();

        for info in hid {
            if info.vendor_id != Self::VID || info.usage_page != 0xFF00 || info.usage != 0x0002 {
                continue;
            }
            if !seen_pids.insert(info.product_id) {
                continue;
            }
            let Ok(mut dev) = Win32HidDevice::open(&info.path) else {
                continue;
            };

            let mut found = None;
            for dev_idx in [0xFFu8, 0x01, 0x02] {
                for page in [0x8070u16, 0x8071] {
                    if let Some(r) = Self::raw_xfer(&mut dev, dev_idx, 0x00, 0x01, &[(page >> 8) as u8, (page & 0xFF) as u8])
                        && r.len() >= 5
                        && r[4] > 0
                        && r[2] != 0x8F
                    {
                        found = Some((dev_idx, r[4], page));
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }

            let Some((dev_idx, feat_idx, page)) = found else {
                candidates_out.push(HardwareCandidateReport {
                    kind: "HID",
                    identifier: format!("{:04X}:{:04X}", Self::VID, info.product_id),
                    usage_page: info.usage_page,
                    usage: info.usage,
                    input_len: info.input_length,
                    output_len: info.output_length,
                    feature_len: info.feature_length,
                    matched_driver: None,
                    init_status: "unsupported".into(),
                    compatibility: CompatibilityStatus::DetectedOnly,
                    zones: 0,
                    error_category: Some(ErrorCategory::ProbeMismatch),
                    note: "Logitech HID++ interface found, no RGB feature 0x8070/0x8071 reported.".into(),
                });
                continue;
            };

            // Query zone count dynamically when supported (defaults cleanly to 2 zones for mice / 1 for unknown)
            let (full_name, pill, kind) = Self::friendly_name(info.product_id);
            let zone_count = Self::raw_xfer(&mut dev, dev_idx, feat_idx, 0x00, &[])
                .and_then(|r| {
                    if r.len() >= 5 && r[2] != 0x8F && (1..=4).contains(&r[4]) {
                        Some(r[4] as usize)
                    } else {
                        None
                    }
                })
                .unwrap_or(if kind == ZoneKind::Mouse { 2 } else { 1 });

            let cid = format!("logitech_{:04x}_{:04x}", Self::VID, info.product_id);
            let mut zones = Vec::with_capacity(zone_count);
            let mut zone_ids = Vec::with_capacity(zone_count);
            for z in 0..zone_count {
                let zid = format!("{cid}:z{z}");
                let (z_name, z_short) = match (kind, z) {
                    (ZoneKind::Mouse, 0) => (format!("{full_name} - Primary / DPI"), "Mouse DPI".into()),
                    (ZoneKind::Mouse, 1) => (format!("{full_name} - Logo"), "Mouse Logo".into()),
                    (ZoneKind::Keyboard, 0) => (format!("{full_name} - Keys"), "KB Keys".into()),
                    _ => (format!("{full_name} - Zone {}", z + 1), format!("G Zone {}", z + 1)),
                };
                zones.push(ZoneDescriptor {
                    id: zid.clone(),
                    controller_id: cid.clone(),
                    default_name: z_name,
                    short_label: z_short,
                    subtitle: format!("HID++ 2.0 ({:04X}) • 1 LED", info.product_id),
                    kind,
                    default_led_count: 1,
                    max_led_count: 1,
                    is_passive_header: false,
                });
                zone_ids.push(zid);
            }

            let desc = ControllerDescriptor {
                id: cid,
                name: format!("{full_name} ({:04X}:{:04X})", Self::VID, info.product_id),
                driver_family: "Logitech HID++ 2.0".into(),
                compatibility: CompatibilityStatus::Experimental,
                capabilities: ControllerCapabilities {
                    direct_rgb: true,
                    per_led: false,
                    flash_save: false,
                    requires_external_service: false,
                },
                pill_label: pill.into(),
                detail: format!("Connected (HID++ {:04X})", page),
                zones,
            };
            candidates_out.push(HardwareCandidateReport {
                kind: "HID",
                identifier: format!("{:04X}:{:04X}", Self::VID, info.product_id),
                usage_page: info.usage_page,
                usage: info.usage,
                input_len: info.input_length,
                output_len: info.output_length,
                feature_len: info.feature_length,
                matched_driver: Some("Logitech HID++ 2.0".into()),
                init_status: "ready".into(),
                compatibility: CompatibilityStatus::Experimental,
                zones: desc.zones.len(),
                error_category: None,
                note: format!("RGB feature page 0x{page:04X}"),
            });
            out.push(Box::new(Self {
                desc,
                dev,
                device_index: dev_idx,
                rgb_feature_idx: feat_idx,
                rgb_page: page,
                sw_ctrl_set: false,
                zone_ids,
                last_colors: vec![RgbColor::BLACK; zone_count],
            }));
        }
        out
    }

    fn raw_xfer(dev: &mut Win32HidDevice, dev_idx: u8, feat: u8, cmd: u8, params: &[u8]) -> Option<Vec<u8>> {
        let mut pkt = [0u8; 20];
        pkt[0] = 0x11;
        pkt[1] = dev_idx;
        pkt[2] = feat;
        pkt[3] = cmd;
        let n = params.len().min(16);
        pkt[4..4 + n].copy_from_slice(&params[..n]);
        if !dev.write(&pkt, 300) {
            return None;
        }
        let r = dev.read(20, 200);
        (!r.is_empty()).then_some(r)
    }

    fn write_zones(&mut self, colors: &[RgbColor], force: bool) -> bool {
        if !force && self.last_colors == colors {
            return true;
        }
        if !self.sw_ctrl_set {
            let p: &[u8] = if self.rgb_page == 0x8070 { &[1, 1] } else { &[1, 3, 5] };
            let c = if self.rgb_page == 0x8070 { 0x80 } else { 0x50 };
            let _ = Self::raw_xfer(&mut self.dev, self.device_index, self.rgb_feature_idx, c, p);
            self.sw_ctrl_set = true;
        }
        let cmd = if self.rgb_page == 0x8070 { 0x30 } else { 0x10 };
        let persist = if self.rgb_page == 0x8070 { 0x00 } else { 0x01 };
        let mut ok = true;
        for (idx, &c) in colors.iter().enumerate() {
            let mut p = [0u8; 16];
            p[0] = idx as u8;
            p[1] = 0x01;
            p[2] = c.r;
            p[3] = c.g;
            p[4] = c.b;
            p[12] = persist;
            if Self::raw_xfer(&mut self.dev, self.device_index, self.rgb_feature_idx, cmd, &p).is_none() {
                ok = false;
            }
        }
        if ok {
            self.last_colors = colors.to_vec();
        }
        ok
    }
}

impl RgbController for LogitechHidppController {
    fn descriptor(&self) -> &ControllerDescriptor {
        &self.desc
    }
    fn invalidate_cache(&mut self) {
        self.sw_ctrl_set = false;
        self.last_colors.clear();
    }
    fn send_zones(&mut self, frames: &HashMap<String, Vec<RgbColor>>, force: bool) -> bool {
        let cols: Vec<RgbColor> = self
            .zone_ids
            .iter()
            .map(|id| frames.get(id).and_then(|v| v.first()).copied().unwrap_or(RgbColor::BLACK))
            .collect();
        self.write_zones(&cols, force)
    }
    fn send_all_off(&mut self) -> bool {
        let zeros = vec![RgbColor::BLACK; self.zone_ids.len()];
        self.write_zones(&zeros, true)
    }
    fn last_error(&self) -> Option<String> {
        self.dev.last_error().map(ToOwned::to_owned)
    }
}

/// Experimental ASUS Aura USB controller (VID 0x0B05, 65-byte HID 0xEC direct protocol).
/// Requires physical motherboard validation before upgrading from Experimental to Tested/Verified.
pub struct AsusAuraUsbController {
    desc: ControllerDescriptor,
    dev: Win32HidDevice,
    direct_init: bool,
    id_onboard: String,
    id_argb1: String,
    id_argb2: String,
    last_hash: u64,
    has_last: bool,
}

impl AsusAuraUsbController {
    const VID: u16 = 0x0B05;
    const KNOWN_PIDS: &[u16] = &[
        0x18F3, 0x1939, 0x19AF, 0x19AC, 0x19AE, 0x18A3, 0x18A5, 0x1872, 0x1867, 0x1889, 0x18DD, 0x1A52,
    ];
    const MAX_LEDS_PER_PKT: usize = 20;

    pub fn build_direct_enable_pkt() -> [u8; 65] {
        let mut p = [0u8; 65];
        p[0] = 0xEC;
        p[1] = 0x35;
        p[5] = 0x01;
        p
    }

    pub fn build_direct_packets(channel: u8, colors: &[RgbColor]) -> Vec<[u8; 65]> {
        let capped = colors.len().min(40);
        if capped == 0 {
            return Vec::new();
        }
        let mut pkts = Vec::new();
        let mut start = 0usize;
        while start < capped {
            let chunk_len = (capped - start).min(Self::MAX_LEDS_PER_PKT);
            let is_last = start + chunk_len >= capped;
            let mut p = [0u8; 65];
            p[0] = 0xEC;
            p[1] = 0x40;
            p[2] = (channel & 0x0F) | if is_last { 0x80 } else { 0x00 };
            p[3] = start as u8;
            p[4] = chunk_len as u8;
            for i in 0..chunk_len {
                let c = colors[start + i];
                let off = 5 + i * 3;
                p[off] = c.r;
                p[off + 1] = c.g;
                p[off + 2] = c.b;
            }
            pkts.push(p);
            start += chunk_len;
        }
        pkts
    }

    fn probe_all(
        hid: &[HidDeviceInfo],
        candidates_out: &mut Vec<HardwareCandidateReport>,
    ) -> Vec<Box<dyn RgbController>> {
        let mut seen = HashSet::new();
        let mut out: Vec<Box<dyn RgbController>> = Vec::new();

        for info in hid {
            if info.vendor_id != Self::VID {
                continue;
            }
            if !Self::KNOWN_PIDS.contains(&info.product_id) {
                if seen.insert(info.product_id) {
                    candidates_out.push(HardwareCandidateReport {
                        kind: "HID",
                        identifier: format!("{:04X}:{:04X}", Self::VID, info.product_id),
                        usage_page: info.usage_page,
                        usage: info.usage,
                        input_len: info.input_length,
                        output_len: info.output_length,
                        feature_len: info.feature_length,
                        matched_driver: None,
                        init_status: "unsupported".into(),
                        compatibility: CompatibilityStatus::DetectedOnly,
                        zones: 0,
                        error_category: Some(ErrorCategory::ProbeMismatch),
                        note: "ASUS HID device found; PID not in Aura USB allow-list. Use OpenRGB bridge if needed.".into(),
                    });
                }
                continue;
            }
            if info.output_length < 65 || !seen.insert(info.product_id) {
                continue;
            }
            let Ok(dev) = Win32HidDevice::open(&info.path) else {
                candidates_out.push(HardwareCandidateReport {
                    kind: "HID",
                    identifier: format!("{:04X}:{:04X}", Self::VID, info.product_id),
                    usage_page: info.usage_page,
                    usage: info.usage,
                    input_len: info.input_length,
                    output_len: info.output_length,
                    feature_len: info.feature_length,
                    matched_driver: Some("ASUS Aura USB".into()),
                    init_status: "failed".into(),
                    compatibility: CompatibilityStatus::Experimental,
                    zones: 0,
                    error_category: Some(ErrorCategory::DeviceBusy),
                    note: "Could not open ASUS Aura HID interface (busy or access denied).".into(),
                });
                continue;
            };

            let cid = format!("asus_{:04x}_{:04x}", Self::VID, info.product_id);
            let id_onboard = format!("{cid}:onboard");
            let id_argb1 = format!("{cid}:argb1");
            let id_argb2 = format!("{cid}:argb2");
            let desc = ControllerDescriptor {
                id: cid.clone(),
                name: format!("ASUS Aura USB ({:04X}:{:04X})", Self::VID, info.product_id),
                driver_family: "ASUS Aura USB".into(),
                compatibility: CompatibilityStatus::Experimental,
                capabilities: ControllerCapabilities {
                    direct_rgb: true,
                    per_led: true,
                    flash_save: false,
                    requires_external_service: false,
                },
                pill_label: "ASUS Aura".into(),
                detail: "USB HID 0xEC (Experimental)".into(),
                zones: vec![
                    ZoneDescriptor {
                        id: id_argb1.clone(),
                        controller_id: cid.clone(),
                        default_name: "Aura Addressable 1".into(),
                        short_label: "ADD_GEN 1".into(),
                        subtitle: "5V ARGB Header • Passive (Experimental)".into(),
                        kind: ZoneKind::Strip,
                        default_led_count: 15,
                        max_led_count: 40,
                        is_passive_header: true,
                    },
                    ZoneDescriptor {
                        id: id_argb2.clone(),
                        controller_id: cid.clone(),
                        default_name: "Aura Addressable 2".into(),
                        short_label: "ADD_GEN 2".into(),
                        subtitle: "5V ARGB Header • Passive (Experimental)".into(),
                        kind: ZoneKind::Strip,
                        default_led_count: 15,
                        max_led_count: 40,
                        is_passive_header: true,
                    },
                    ZoneDescriptor {
                        id: id_onboard.clone(),
                        controller_id: cid,
                        default_name: "ASUS Onboard / Fixed".into(),
                        short_label: "Onboard".into(),
                        subtitle: "Motherboard Zones • 6 LEDs".into(),
                        kind: ZoneKind::Board,
                        default_led_count: 6,
                        max_led_count: 12,
                        is_passive_header: false,
                    },
                ],
            };
            candidates_out.push(HardwareCandidateReport {
                kind: "HID",
                identifier: format!("{:04X}:{:04X}", Self::VID, info.product_id),
                usage_page: info.usage_page,
                usage: info.usage,
                input_len: info.input_length,
                output_len: info.output_length,
                feature_len: info.feature_length,
                matched_driver: Some("ASUS Aura USB".into()),
                init_status: "ready".into(),
                compatibility: CompatibilityStatus::Experimental,
                zones: desc.zones.len(),
                error_category: None,
                note: "Experimental 0xEC 65-byte direct mode; physical validation pending.".into(),
            });
            out.push(Box::new(Self {
                desc,
                dev,
                direct_init: false,
                id_onboard,
                id_argb1,
                id_argb2,
                last_hash: 0,
                has_last: false,
            }));
        }
        out
    }

    fn write_channels(&mut self, ob: &[RgbColor], a1: &[RgbColor], a2: &[RgbColor], force: bool) -> bool {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for slice in [ob, a1, a2] {
            h = (h ^ slice.len() as u64).wrapping_mul(0x100_0000_01b3);
            for c in slice {
                h = (h ^ ((c.r as u64) << 16 | (c.g as u64) << 8 | c.b as u64)).wrapping_mul(0x100_0000_01b3);
            }
        }
        if !force && self.has_last && self.last_hash == h {
            return true;
        }
        if !self.direct_init {
            let init = Self::build_direct_enable_pkt();
            if !self.dev.write(&init, 400) {
                return false;
            }
            self.direct_init = true;
        }
        let mut ok = true;
        for (ch, cols) in [(0u8, ob), (1u8, a1), (2u8, a2)] {
            for pkt in Self::build_direct_packets(ch, cols) {
                if !self.dev.write(&pkt, 400) {
                    ok = false;
                }
            }
        }
        if ok {
            self.last_hash = h;
            self.has_last = true;
        } else {
            self.direct_init = false;
            self.has_last = false;
        }
        ok
    }
}

impl RgbController for AsusAuraUsbController {
    fn descriptor(&self) -> &ControllerDescriptor {
        &self.desc
    }
    fn invalidate_cache(&mut self) {
        self.direct_init = false;
        self.has_last = false;
    }
    fn send_zones(&mut self, frames: &HashMap<String, Vec<RgbColor>>, force: bool) -> bool {
        let ob = frames.get(&self.id_onboard).map(Vec::as_slice).unwrap_or(&[]);
        let a1 = frames.get(&self.id_argb1).map(Vec::as_slice).unwrap_or(&[]);
        let a2 = frames.get(&self.id_argb2).map(Vec::as_slice).unwrap_or(&[]);
        self.write_channels(ob, a1, a2, force)
    }
    fn send_all_off(&mut self) -> bool {
        let ob = [RgbColor::BLACK; 6];
        let a1 = [RgbColor::BLACK; 15];
        let a2 = [RgbColor::BLACK; 15];
        self.write_channels(&ob, &a1, &a2, true)
    }
    fn last_error(&self) -> Option<String> {
        self.dev.last_error().map(ToOwned::to_owned)
    }
}

#[cfg(test)]
pub struct VirtualController {
    desc: ControllerDescriptor,
    pub fail_writes: bool,
    pub disconnected: bool,
    pub write_count: usize,
    pub all_off_count: usize,
    pub last_frames: HashMap<String, Vec<RgbColor>>,
}

#[cfg(test)]
impl VirtualController {
    pub fn new(id: &str, zones: Vec<ZoneDescriptor>) -> Self {
        Self {
            desc: ControllerDescriptor {
                id: id.into(),
                name: format!("Virtual Controller ({id})"),
                driver_family: "Virtual Harness".into(),
                compatibility: CompatibilityStatus::Tested,
                capabilities: ControllerCapabilities {
                    direct_rgb: true,
                    per_led: true,
                    flash_save: false,
                    requires_external_service: false,
                },
                pill_label: "Virtual".into(),
                detail: "Test harness".into(),
                zones,
            },
            fail_writes: false,
            disconnected: false,
            write_count: 0,
            all_off_count: 0,
            last_frames: HashMap::new(),
        }
    }
}

#[cfg(test)]
impl RgbController for VirtualController {
    fn descriptor(&self) -> &ControllerDescriptor {
        &self.desc
    }
    fn invalidate_cache(&mut self) {
        self.last_frames.clear();
    }
    fn send_zones(&mut self, frames: &HashMap<String, Vec<RgbColor>>, _force: bool) -> bool {
        if self.disconnected || self.fail_writes {
            return false;
        }
        self.write_count += 1;
        for z in &self.desc.zones {
            if let Some(cols) = frames.get(&z.id) {
                let capped = cols[..cols.len().min(z.max_led_count)].to_vec();
                self.last_frames.insert(z.id.clone(), capped);
            }
        }
        true
    }
    fn send_all_off(&mut self) -> bool {
        if self.disconnected || self.fail_writes {
            return false;
        }
        self.all_off_count += 1;
        for z in &self.desc.zones {
            self.last_frames.insert(z.id.clone(), vec![RgbColor::BLACK; z.default_led_count]);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msi_flash_rejects_unsupported_zones() {
        assert_eq!(
            MsiMysticController::flash_offset_for_zone("m:jr1", "m:jr2", "m:jr1"),
            Some(MsiMysticController::OFF_JRAINBOW1)
        );
        assert_eq!(
            MsiMysticController::flash_offset_for_zone("m:jr1", "m:jr2", "m:jr2"),
            Some(MsiMysticController::OFF_JRAINBOW2)
        );
        assert_eq!(
            MsiMysticController::flash_offset_for_zone("m:jr1", "m:jr2", "m:onboard"),
            None
        );
        assert_eq!(
            MsiMysticController::flash_offset_for_zone("m:jr1", "m:jr2", "m:jrgb1"),
            None
        );
        assert_eq!(
            MsiMysticController::flash_offset_for_zone("m:jr1", "m:jr2", "m:jrgb2"),
            None
        );
        assert_eq!(
            MsiMysticController::flash_offset_for_zone("m:jr1", "m:jr2", "unknown"),
            None
        );
    }

    #[test]
    fn virtual_controller_harness_disconnect_and_timeout() {
        let mut vc = VirtualController::new(
            "virt_0",
            vec![ZoneDescriptor {
                id: "virt_0:strip".into(),
                controller_id: "virt_0".into(),
                default_name: "Test Strip".into(),
                short_label: "Strip".into(),
                subtitle: "Test".into(),
                kind: ZoneKind::Strip,
                default_led_count: 10,
                max_led_count: 15,
                is_passive_header: false,
            }],
        );
        let mut frames = HashMap::new();
        frames.insert("virt_0:strip".into(), vec![RgbColor::new(255, 0, 0); 20]);
        assert!(vc.send_zones(&frames, true));
        assert_eq!(vc.write_count, 1);
        assert_eq!(vc.last_frames["virt_0:strip"].len(), 15); // bounds check capped at max_led_count

        vc.fail_writes = true;
        assert!(!vc.send_zones(&frames, true));
        vc.fail_writes = false;
        vc.disconnected = true;
        assert!(!vc.send_all_off());
        assert!(vc.save_flash("virt_0:strip", RgbColor::BLACK).is_err());
    }

    #[test]
    fn asus_aura_usb_direct_packet_chunking_and_apply_flag() {
        let init = AsusAuraUsbController::build_direct_enable_pkt();
        assert_eq!(init[0], 0xEC);
        assert_eq!(init[1], 0x35);
        assert_eq!(init[5], 0x01);

        let cols = vec![RgbColor::new(10, 20, 30); 25];
        let pkts = AsusAuraUsbController::build_direct_packets(1, &cols);
        assert_eq!(pkts.len(), 2);
        // Chunk 1: 20 LEDs, apply bit cleared
        assert_eq!(&pkts[0][0..5], &[0xEC, 0x40, 0x01, 0, 20]);
        assert_eq!(&pkts[0][5..8], &[10, 20, 30]);
        // Chunk 2: remaining 5 LEDs, apply bit 0x80 set
        assert_eq!(&pkts[1][0..5], &[0xEC, 0x40, 0x81, 20, 5]);
        assert_eq!(&pkts[1][5..8], &[10, 20, 30]);

        // Bounds cap at 40 LEDs
        let too_many = vec![RgbColor::new(1, 2, 3); 60];
        let capped = AsusAuraUsbController::build_direct_packets(2, &too_many);
        assert_eq!(capped.len(), 2);
        assert_eq!(capped[1][3], 20);
        assert_eq!(capped[1][4], 20);
    }
}
