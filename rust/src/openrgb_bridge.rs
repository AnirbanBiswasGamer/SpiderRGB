use crate::diagnostics::{
    CompatibilityStatus, ErrorCategory, HardwareCandidateReport, LogLevel, log_event,
};
use crate::drivers::{
    ControllerCapabilities, ControllerDescriptor, RgbController, ZoneDescriptor, ZoneKind,
};
use crate::util::RgbColor;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const ORGB_MAGIC: &[u8; 4] = b"ORGB";
const PROTO_VERSION: u32 = 3;

const PKT_REQUEST_CONTROLLER_COUNT: u32 = 0;
const PKT_REQUEST_CONTROLLER_DATA: u32 = 1;
const PKT_REQUEST_PROTOCOL_VERSION: u32 = 40;
const PKT_SET_CLIENT_NAME: u32 = 50;
const PKT_RGBCONTROLLER_UPDATE_LEDS: u32 = 1050;
const PKT_RGBCONTROLLER_SET_CUSTOM_MODE: u32 = 1100;

pub const DEFAULT_OPENRGB_ADDR: &str = "127.0.0.1:6742";

fn write_packet(stream: &mut TcpStream, dev_idx: u32, pkt_id: u32, payload: &[u8]) -> bool {
    let mut hdr = [0u8; 16];
    hdr[0..4].copy_from_slice(ORGB_MAGIC);
    hdr[4..8].copy_from_slice(&dev_idx.to_le_bytes());
    hdr[8..12].copy_from_slice(&pkt_id.to_le_bytes());
    hdr[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    stream.write_all(&hdr).is_ok() && (payload.is_empty() || stream.write_all(payload).is_ok())
}

fn read_packet(stream: &mut TcpStream) -> Option<(u32, u32, Vec<u8>)> {
    let mut hdr = [0u8; 16];
    stream.read_exact(&mut hdr).ok()?;
    if &hdr[0..4] != ORGB_MAGIC {
        return None;
    }
    let dev_idx = u32::from_le_bytes(hdr[4..8].try_into().ok()?);
    let pkt_id = u32::from_le_bytes(hdr[8..12].try_into().ok()?);
    let size = u32::from_le_bytes(hdr[12..16].try_into().ok()?) as usize;
    if size > 1024 * 1024 {
        return None;
    }
    let mut payload = vec![0u8; size];
    if size > 0 {
        stream.read_exact(&mut payload).ok()?;
    }
    Some((dev_idx, pkt_id, payload))
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    fn u16_le(&mut self) -> Option<u16> {
        let s = self.buf.get(self.pos..self.pos + 2)?;
        self.pos += 2;
        Some(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32_le(&mut self) -> Option<u32> {
        let s = self.buf.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32_le(&mut self) -> Option<i32> {
        self.u32_le().map(|v| v as i32)
    }
    fn skip(&mut self, n: usize) -> Option<()> {
        let end = self.pos.checked_add(n)?;
        if end > self.buf.len() {
            return None;
        }
        self.pos = end;
        Some(())
    }
    fn string_u16(&mut self) -> Option<String> {
        let len = self.u16_le()? as usize;
        let bytes = self.buf.get(self.pos..self.pos + len)?;
        self.pos += len;
        let trimmed = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        Some(String::from_utf8_lossy(trimmed).into_owned())
    }
}

struct ParsedZone {
    name: String,
    zone_type: u32,
    led_count: usize,
}

struct ParsedDevice {
    device_type: i32,
    name: String,
    zones: Vec<ParsedZone>,
    total_leds: usize,
}

/// Parses OpenRGB SDK protocol v3 `REQUEST_CONTROLLER_DATA` payload (read-only metadata).
fn parse_controller_data_v3(payload: &[u8]) -> Option<ParsedDevice> {
    let mut c = Cursor::new(payload);
    let _data_size = c.u32_le()?;
    let device_type = c.i32_le()?;
    let name = c.string_u16()?;
    let _vendor = c.string_u16()?;
    let _desc = c.string_u16()?;
    let _version = c.string_u16()?;
    let _serial = c.string_u16()?;
    let _location = c.string_u16()?;

    let num_modes = c.u16_le()? as usize;
    let _active_mode = c.i32_le()?;
    for _ in 0..num_modes {
        let _m_name = c.string_u16()?;
        let _m_val = c.i32_le()?;
        let _m_flags = c.u32_le()?;
        let _m_smin = c.u32_le()?;
        let _m_smax = c.u32_le()?;
        let _m_bmin = c.u32_le()?;
        let _m_bmax = c.u32_le()?;
        let _m_cmin = c.u32_le()?;
        let _m_cmax = c.u32_le()?;
        let _m_speed = c.u32_le()?;
        let _m_bright = c.u32_le()?;
        let _m_dir = c.u32_le()?;
        let _m_cmode = c.u32_le()?;
        let num_colors = c.u16_le()? as usize;
        c.skip(num_colors.checked_mul(4)?)?;
    }

    let num_zones = c.u16_le()? as usize;
    let mut zones = Vec::with_capacity(num_zones);
    let mut total_leds = 0usize;
    for _ in 0..num_zones {
        let z_name = c.string_u16()?;
        let z_type = c.u32_le()?;
        let _min = c.u32_le()?;
        let _max = c.u32_le()?;
        let count = c.u32_le()? as usize;
        let matrix_len = c.u16_le()? as usize;
        c.skip(matrix_len)?;
        total_leds = total_leds.saturating_add(count);
        zones.push(ParsedZone {
            name: z_name,
            zone_type: z_type,
            led_count: count,
        });
    }

    Some(ParsedDevice {
        device_type,
        name,
        zones,
        total_leds,
    })
}

fn map_zone_kind(dev_type: i32, zone_type: u32) -> ZoneKind {
    // OpenRGB zone_type: 0=SINGLE, 1=LINEAR, 2=MATRIX
    if zone_type == 1 {
        return ZoneKind::Strip;
    }
    // OpenRGB device_type: 0=MB, 1=DRAM, 2=GPU, 3=COOLER, 4=LEDSTRIP, 5=KB, 6=MOUSE
    match dev_type {
        0 | 1 => ZoneKind::Board,
        2 => ZoneKind::GpuBar,
        3 => ZoneKind::Fan,
        4 => ZoneKind::Strip,
        5 => ZoneKind::Keyboard,
        6 => ZoneKind::Mouse,
        _ => ZoneKind::Accent,
    }
}

pub fn build_update_leds_payload(colors: &[RgbColor]) -> Vec<u8> {
    let count = colors.len().min(u16::MAX as usize);
    let data_size = (4 + 2 + count * 4) as u32;
    let mut out = Vec::with_capacity(data_size as usize);
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&(count as u16).to_le_bytes());
    for &c in &colors[..count] {
        out.push(c.r);
        out.push(c.g);
        out.push(c.b);
        out.push(0);
    }
    out
}

pub struct OpenRgbBridgeController {
    desc: ControllerDescriptor,
    addr: String,
    dev_idx: u32,
    zone_slices: Vec<(String, usize)>, // (zone_id, led_count)
    total_leds: usize,
    stream: Option<TcpStream>,
    custom_mode_set: bool,
    last_colors: Vec<RgbColor>,
}

impl OpenRgbBridgeController {
    fn connect(addr: &str) -> Option<TcpStream> {
        let sock_addr: SocketAddr = addr.parse().ok()?;
        let stream = TcpStream::connect_timeout(&sock_addr, Duration::from_millis(350)).ok()?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(450)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(450)));
        let _ = stream.set_nodelay(true);
        Some(stream)
    }

    pub fn probe(
        addr: &str,
        candidates_out: &mut Vec<HardwareCandidateReport>,
    ) -> Vec<Box<dyn RgbController>> {
        let Some(mut stream) = Self::connect(addr) else {
            candidates_out.push(HardwareCandidateReport {
                kind: "OpenRGB SDK",
                identifier: addr.to_string(),
                usage_page: 0,
                usage: 0,
                input_len: 0,
                output_len: 0,
                feature_len: 0,
                matched_driver: Some("OpenRGB SDK".into()),
                init_status: "unavailable".into(),
                compatibility: CompatibilityStatus::Experimental,
                zones: 0,
                error_category: Some(ErrorCategory::DeviceNotFound),
                note: "OpenRGB SDK Server not reachable. Start OpenRGB and enable SDK Server.".into(),
            });
            return Vec::new();
        };

        // Negotiate protocol v3 and identify client
        if !write_packet(&mut stream, 0, PKT_REQUEST_PROTOCOL_VERSION, &PROTO_VERSION.to_le_bytes()) {
            return Vec::new();
        }
        let server_ver = read_packet(&mut stream)
            .and_then(|(_, pid, p)| {
                if pid == PKT_REQUEST_PROTOCOL_VERSION && p.len() >= 4 {
                    Some(u32::from_le_bytes(p[0..4].try_into().ok()?))
                } else {
                    None
                }
            })
            .unwrap_or(0);
        let use_ver = server_ver.min(PROTO_VERSION);
        let client_name = b"SpiderRGB Studio\0";
        let _ = write_packet(&mut stream, 0, PKT_SET_CLIENT_NAME, client_name);

        if !write_packet(&mut stream, 0, PKT_REQUEST_CONTROLLER_COUNT, &[]) {
            return Vec::new();
        }
        let Some((_, _, cnt_payload)) = read_packet(&mut stream) else {
            return Vec::new();
        };
        if cnt_payload.len() < 4 {
            return Vec::new();
        }
        let count = u32::from_le_bytes(cnt_payload[0..4].try_into().unwrap_or([0; 4])).min(32);

        let mut out: Vec<Box<dyn RgbController>> = Vec::new();
        for idx in 0..count {
            if !write_packet(&mut stream, idx, PKT_REQUEST_CONTROLLER_DATA, &use_ver.to_le_bytes()) {
                break;
            }
            let Some((_, pid, payload)) = read_packet(&mut stream) else {
                break;
            };
            if pid != PKT_REQUEST_CONTROLLER_DATA {
                continue;
            }
            let Some(dev) = parse_controller_data_v3(&payload) else {
                continue;
            };
            if dev.total_leds == 0 {
                continue;
            }

            let cid = format!("openrgb_{idx}");
            let mut zones = Vec::new();
            let mut zone_slices = Vec::new();
            for (zi, z) in dev.zones.iter().enumerate() {
                if z.led_count == 0 {
                    continue;
                }
                let zid = format!("{cid}:z{zi}");
                let zname = if dev.zones.len() == 1 {
                    dev.name.clone()
                } else {
                    format!("{} - {}", dev.name, z.name)
                };
                zones.push(ZoneDescriptor {
                    id: zid.clone(),
                    controller_id: cid.clone(),
                    default_name: zname,
                    short_label: z.name.clone(),
                    subtitle: format!("OpenRGB SDK • {} LED{}", z.led_count, if z.led_count == 1 { "" } else { "s" }),
                    kind: map_zone_kind(dev.device_type, z.zone_type),
                    default_led_count: z.led_count,
                    max_led_count: z.led_count,
                    is_passive_header: false,
                });
                zone_slices.push((zid, z.led_count));
            }
            if zones.is_empty() {
                continue;
            }

            let desc = ControllerDescriptor {
                id: cid.clone(),
                name: format!("{} (OpenRGB)", dev.name),
                driver_family: "OpenRGB SDK".into(),
                compatibility: CompatibilityStatus::Experimental,
                capabilities: ControllerCapabilities {
                    direct_rgb: true,
                    per_led: dev.total_leds > 1,
                    flash_save: false,
                    requires_external_service: true,
                },
                pill_label: "OpenRGB".into(),
                detail: format!("TCP {addr} • proto v{use_ver}"),
                zones,
            };
            candidates_out.push(HardwareCandidateReport {
                kind: "OpenRGB SDK",
                identifier: format!("{addr} #{idx}"),
                usage_page: 0,
                usage: 0,
                input_len: 0,
                output_len: 0,
                feature_len: 0,
                matched_driver: Some("OpenRGB SDK".into()),
                init_status: "ready".into(),
                compatibility: CompatibilityStatus::Experimental,
                zones: desc.zones.len(),
                error_category: None,
                note: format!("{} ({} LEDs, proto v{use_ver})", dev.name, dev.total_leds),
            });
            log_event(
                LogLevel::Info,
                "openrgb",
                "bridge_controller_ready",
                Some(&cid),
                None,
                format!("Bridged {} ({} LEDs)", dev.name, dev.total_leds),
            );
            out.push(Box::new(Self {
                desc,
                addr: addr.to_string(),
                dev_idx: idx,
                zone_slices,
                total_leds: dev.total_leds,
                stream: None, // lazily reconnected per-controller on first write
                custom_mode_set: false,
                last_colors: Vec::new(),
            }));
        }
        out
    }

    fn send_colors(&mut self, colors: &[RgbColor], force: bool) -> bool {
        if !force && self.last_colors == colors {
            return true;
        }
        if self.stream.is_none() {
            let Some(mut s) = Self::connect(&self.addr) else {
                return false;
            };
            let _ = write_packet(&mut s, 0, PKT_REQUEST_PROTOCOL_VERSION, &PROTO_VERSION.to_le_bytes());
            let _ = read_packet(&mut s);
            let _ = write_packet(&mut s, 0, PKT_SET_CLIENT_NAME, b"SpiderRGB Studio\0");
            self.stream = Some(s);
            self.custom_mode_set = false;
        }
        let Some(stream) = self.stream.as_mut() else { return false };
        if !self.custom_mode_set {
            let _ = write_packet(stream, self.dev_idx, PKT_RGBCONTROLLER_SET_CUSTOM_MODE, &[]);
            self.custom_mode_set = true;
        }
        let payload = build_update_leds_payload(colors);
        if write_packet(stream, self.dev_idx, PKT_RGBCONTROLLER_UPDATE_LEDS, &payload) {
            self.last_colors = colors.to_vec();
            true
        } else {
            self.stream = None;
            self.custom_mode_set = false;
            false
        }
    }
}

impl RgbController for OpenRgbBridgeController {
    fn descriptor(&self) -> &ControllerDescriptor {
        &self.desc
    }
    fn invalidate_cache(&mut self) {
        self.custom_mode_set = false;
        self.last_colors.clear();
    }
    fn send_zones(&mut self, frames: &HashMap<String, Vec<RgbColor>>, force: bool) -> bool {
        let mut flat = Vec::with_capacity(self.total_leds);
        for (zid, count) in &self.zone_slices {
            let src = frames.get(zid).map(Vec::as_slice).unwrap_or(&[]);
            for i in 0..*count {
                flat.push(src.get(i).copied().unwrap_or(RgbColor::BLACK));
            }
        }
        self.send_colors(&flat, force)
    }
    fn send_all_off(&mut self) -> bool {
        let zeros = vec![RgbColor::BLACK; self.total_leds];
        self.send_colors(&zeros, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn encode_str(out: &mut Vec<u8>, s: &str) {
        let bytes = s.as_bytes();
        out.extend_from_slice(&((bytes.len() + 1) as u16).to_le_bytes());
        out.extend_from_slice(bytes);
        out.push(0);
    }

    fn mock_controller_data_v3(name: &str, led_count: u32) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&1i32.to_le_bytes()); // DRAM
        encode_str(&mut body, name);
        encode_str(&mut body, "MockVendor");
        encode_str(&mut body, "Mock Desc");
        encode_str(&mut body, "1.0");
        encode_str(&mut body, "SN001");
        encode_str(&mut body, "SMBus");
        body.extend_from_slice(&0u16.to_le_bytes()); // num_modes
        body.extend_from_slice(&0i32.to_le_bytes()); // active_mode
        body.extend_from_slice(&1u16.to_le_bytes()); // num_zones
        encode_str(&mut body, "Stick");
        body.extend_from_slice(&1u32.to_le_bytes()); // LINEAR
        body.extend_from_slice(&led_count.to_le_bytes()); // min
        body.extend_from_slice(&led_count.to_le_bytes()); // max
        body.extend_from_slice(&led_count.to_le_bytes()); // count
        body.extend_from_slice(&0u16.to_le_bytes()); // matrix_len

        let mut full = Vec::with_capacity(body.len() + 4);
        full.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
        full.extend_from_slice(&body);
        full
    }

    #[test]
    fn openrgb_bridge_handshake_parse_and_update_leds() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();

        let srv = thread::spawn(move || {
            // Connection 1: probe
            let (mut s1, _) = listener.accept().unwrap();
            let (_, id, _) = read_packet(&mut s1).unwrap();
            assert_eq!(id, PKT_REQUEST_PROTOCOL_VERSION);
            write_packet(&mut s1, 0, PKT_REQUEST_PROTOCOL_VERSION, &3u32.to_le_bytes());
            let (_, id, _) = read_packet(&mut s1).unwrap();
            assert_eq!(id, PKT_SET_CLIENT_NAME);
            let (_, id, _) = read_packet(&mut s1).unwrap();
            assert_eq!(id, PKT_REQUEST_CONTROLLER_COUNT);
            write_packet(&mut s1, 0, PKT_REQUEST_CONTROLLER_COUNT, &1u32.to_le_bytes());
            let (dev, id, _) = read_packet(&mut s1).unwrap();
            assert_eq!(dev, 0);
            assert_eq!(id, PKT_REQUEST_CONTROLLER_DATA);
            let data = mock_controller_data_v3("G.Skill Trident Z", 5);
            write_packet(&mut s1, 0, PKT_REQUEST_CONTROLLER_DATA, &data);

            // Connection 2: lazy frame write
            let (mut s2, _) = listener.accept().unwrap();
            let _ = read_packet(&mut s2).unwrap(); // proto req
            write_packet(&mut s2, 0, PKT_REQUEST_PROTOCOL_VERSION, &3u32.to_le_bytes());
            let _ = read_packet(&mut s2).unwrap(); // client name
            let (_, id, _) = read_packet(&mut s2).unwrap();
            assert_eq!(id, PKT_RGBCONTROLLER_SET_CUSTOM_MODE);
            let (dev, id, payload) = read_packet(&mut s2).unwrap();
            assert_eq!(dev, 0);
            assert_eq!(id, PKT_RGBCONTROLLER_UPDATE_LEDS);
            // Payload: 4B data_size + 2B count(5) + 5*4B colors
            assert_eq!(u16::from_le_bytes([payload[4], payload[5]]), 5);
            assert_eq!(&payload[6..10], &[255, 10, 20, 0]);
        });

        let mut cands = Vec::new();
        let mut ctrls = OpenRgbBridgeController::probe(&addr, &mut cands);
        assert_eq!(ctrls.len(), 1);
        assert_eq!(ctrls[0].descriptor().zones[0].default_led_count, 5);
        assert!(ctrls[0].descriptor().capabilities.requires_external_service);

        let mut frames = HashMap::new();
        frames.insert("openrgb_0:z0".into(), vec![RgbColor::new(255, 10, 20); 5]);
        assert!(ctrls[0].send_zones(&frames, true));
        srv.join().unwrap();
    }
}
