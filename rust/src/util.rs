use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const BLACK: Self = Self { r: 0, g: 0, b: 0 };

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn scale(self, factor: f64) -> Self {
        let f = factor.clamp(0.0, 1.0);
        Self {
            r: (self.r as f64 * f).round().clamp(0.0, 255.0) as u8,
            g: (self.g as f64 * f).round().clamp(0.0, 255.0) as u8,
            b: (self.b as f64 * f).round().clamp(0.0, 255.0) as u8,
        }
    }

    pub fn lerp(self, other: Self, t: f64) -> Self {
        let k = t.clamp(0.0, 1.0);
        Self {
            r: (self.r as f64 + (other.r as f64 - self.r as f64) * k)
                .round()
                .clamp(0.0, 255.0) as u8,
            g: (self.g as f64 + (other.g as f64 - self.g as f64) * k)
                .round()
                .clamp(0.0, 255.0) as u8,
            b: (self.b as f64 + (other.b as f64 - self.b as f64) * k)
                .round()
                .clamp(0.0, 255.0) as u8,
        }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    pub fn to_colorref(self) -> u32 {
        (self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16)
    }

    pub fn from_colorref(cref: u32) -> Self {
        Self {
            r: (cref & 0xFF) as u8,
            g: ((cref >> 8) & 0xFF) as u8,
            b: ((cref >> 16) & 0xFF) as u8,
        }
    }
}

pub fn frac(x: f64) -> f64 {
    x - x.floor()
}

pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> RgbColor {
    let hh = frac(h) * 6.0;
    let sector = hh.floor() as i32;
    let f = hh - sector as f64;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    let (r, g, b) = match sector {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    RgbColor::new(
        (r * 255.0).round().clamp(0.0, 255.0) as u8,
        (g * 255.0).round().clamp(0.0, 255.0) as u8,
        (b * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn from_wide_slice(slice: &[u16]) -> String {
    let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..len])
}

pub fn default_state_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        return dir.join("spiderrgb_state.json");
    }
    PathBuf::from("spiderrgb_state.json")
}

/// Fast ASCII case-insensitive substring check (zero heap allocations).
pub fn contains_ci(haystack: &str, needle: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() {
        return true;
    }
    if nb.len() > hb.len() {
        return false;
    }
    hb.windows(nb.len())
        .any(|w| w.eq_ignore_ascii_case(nb))
}
