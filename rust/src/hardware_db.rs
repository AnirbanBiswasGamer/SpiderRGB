use crate::util::{contains_ci, from_wide_slice, to_wide_null};
use serde::{Deserialize, Serialize};
use std::fs;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegGetValueW, RegOpenKeyExW,
};
use windows::core::PCWSTR;

const EMBEDDED_DB_JSON: &str = include_str!("hardware_db.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareModelEntry {
    pub id: String,
    pub brand: String,
    pub model: String,
    pub category: String,
    pub led_count: usize,
    pub default_kind: String,
}

impl HardwareModelEntry {
    pub fn display_name(&self) -> String {
        if self.id == "unused" {
            self.model.clone()
        } else if self.model.contains("LED") {
            format!("{} {}", self.brand, self.model)
        } else {
            format!(
                "{} {} ({} LED{})",
                self.brand,
                self.model,
                self.led_count,
                if self.led_count == 1 { "" } else { "s" }
            )
        }
    }
}

pub struct HardwareDatabase {
    pub entries: Vec<HardwareModelEntry>,
}

impl HardwareDatabase {
    /// Loads embedded catalog, optionally overridden by `hardware_db.json` placed beside SpiderRGB.exe.
    pub fn load() -> Self {
        let external = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("hardware_db.json")))
            .and_then(|p| fs::read_to_string(p).ok());

        let parsed = external
            .as_deref()
            .and_then(|txt| serde_json::from_str::<Vec<HardwareModelEntry>>(txt).ok())
            .filter(|v| !v.is_empty())
            .or_else(|| serde_json::from_str::<Vec<HardwareModelEntry>>(EMBEDDED_DB_JSON).ok())
            .unwrap_or_default();

        Self { entries: parsed }
    }

    pub fn search(&self, query: &str, only_single_led: bool) -> Vec<&HardwareModelEntry> {
        let q = query.trim();
        self.entries
            .iter()
            .filter(|e| {
                if only_single_led && e.id != "unused" && e.led_count != 1 {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                contains_ci(&e.brand, q) || contains_ci(&e.model, q) || contains_ci(&e.category, q)
            })
            .collect()
    }

    pub fn find(&self, id: &str) -> Option<&HardwareModelEntry> {
        self.entries.iter().find(|e| e.id == id)
    }
}

#[derive(Debug, Clone)]
pub struct SystemHardwareInfo {
    pub motherboard_name: String,
    pub gpu_name: String,
}

impl SystemHardwareInfo {
    pub fn detect() -> Self {
        Self {
            motherboard_name: read_motherboard_name(),
            gpu_name: read_primary_gpu_name(),
        }
    }
}

fn read_reg_sz_hklm(subkey: &str, value: &str) -> Option<String> {
    let sk = to_wide_null(subkey);
    let val = to_wide_null(value);
    let mut hk = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(sk.as_ptr()), None, KEY_READ, &mut hk) }
        .is_err()
    {
        return None;
    }
    let mut buf = [0u16; 256];
    let mut size = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(
            hk,
            None,
            PCWSTR(val.as_ptr()),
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
    if ok {
        let s = from_wide_slice(&buf).trim().to_string();
        (!s.is_empty()).then_some(s)
    } else {
        None
    }
}

pub fn read_motherboard_name() -> String {
    const BIOS_KEY: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
    let mfg = read_reg_sz_hklm(BIOS_KEY, "BaseBoardManufacturer").unwrap_or_default();
    let prod = read_reg_sz_hklm(BIOS_KEY, "BaseBoardProduct").unwrap_or_default();
    let mfg_short = if contains_ci(&mfg, "Micro-Star") || contains_ci(&mfg, "MSI") {
        "MSI"
    } else if contains_ci(&mfg, "ASUSTeK") || contains_ci(&mfg, "ASUS") {
        "ASUS"
    } else if contains_ci(&mfg, "Gigabyte") {
        "Gigabyte"
    } else if contains_ci(&mfg, "ASRock") {
        "ASRock"
    } else {
        mfg.as_str()
    };
    let combined = format!("{mfg_short} {prod}").trim().to_string();
    if combined.is_empty() {
        "Motherboard".into()
    } else {
        combined
    }
}

pub fn read_primary_gpu_name() -> String {
    let factory: Result<IDXGIFactory1, _> = unsafe { CreateDXGIFactory1() };
    let Ok(factory) = factory else {
        return "GPU".into();
    };
    let mut idx = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
        idx += 1;
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            // Skip software adapter (Microsoft Basic Render Driver = 0x1414)
            if desc.VendorId == 0x1414 {
                continue;
            }
            let name = from_wide_slice(&desc.Description).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    "GPU".into()
}
