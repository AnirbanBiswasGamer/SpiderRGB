# SpiderRGB Studio — Driver Adapter Contract & Compatibility Matrix

## 1. Driver Adapter Contract (`RgbController`)

Every hardware backend implements `crate::drivers::RgbController`:

```rust
pub trait RgbController: Send {
    fn descriptor(&self) -> &ControllerDescriptor;
    fn invalidate_cache(&mut self);
    fn send_zones(&mut self, frames: &HashMap<String, Vec<RgbColor>>, force: bool) -> bool;
    fn send_all_off(&mut self) -> bool;
    fn save_flash(&mut self, zone_id: &str, color: RgbColor) -> Result<(), (ErrorCategory, String)>;
}
```

### Capability Model (`ControllerCapabilities`)
| Field | Meaning |
| :--- | :--- |
| `direct_rgb` | Supports live direct RGB streaming from SpiderRGB |
| `per_led` | Supports individual per-LED addressing on ≥1 zone |
| `flash_save` | Supports explicit non-volatile flash save for supported zone(s) |
| `requires_external_service` | Depends on an optional local background service (e.g., OpenRGB SDK) |

### Adapter Safety Rules
1. **Passive probe only:** Discovery must never send lighting writes, flash commits, or turn LEDs on.
2. **Explicit unsupported errors:** Never fall back to a different header offset or silent success when a requested operation (like `save_flash`) is unsupported.
3. **Bounds clamping:** Always cap incoming frame slices to each zone's `max_led_count`.
4. **Dirty-frame caching:** Skip redundant writes when identical bytes were already acknowledged; re-send on `force == true` (`3.0s` keepalive).
5. **Honest status labels:** Never mark an adapter `Verified` without repeatable physical hardware test logs.

---

## 2. Compatibility Matrix (Embedded `src/compatibility.json`)

An optional `compatibility.json` placed beside `SpiderRGB.exe` overrides metadata without recompiling.

| Driver Family | Match Rule | Status | Capabilities | Known Limitations |
| :--- | :--- | :--- | :--- | :--- |
| **MSI Mystic Light** | VID `0x1462`, FeatureReport ≥ `185B` (`0x52`/`0x53`) | **Tested** | Direct, Per-LED, Flash (`JRAINBOW1/2`) | ARGB headers capped at 40 LEDs; flash save rejects non-JRAINBOW zones |
| **AMD Wraith Prism** | VID `0x2516`, PID `0x0051` (`MI_01`, `65B`) | **Tested** | Direct, Per-LED | No onboard flash save |
| **GALAX NvAPI I2C** | NVIDIA GPU via `nvapi64.dll`, I2C `0x23` reg `0x00` ∈ `{0x27, 0x30}` | **Tested** | Direct, Telemetry | Single RGB bar zone; read-only telemetry works on all NVIDIA GPUs |
| **Logitech HID++ 2.0** | VID `0x046D`, `0xFF00:0x0002`, feature `0x8070`/`0x8071` | **Experimental** | Direct | Needs validation across additional wireless receiver PIDs |
| **ASUS Aura USB** | VID `0x0B05`, Aura USB PIDs, OutputReport ≥ `65B` (`0xEC`) | **Experimental** | Direct, Per-LED | Awaiting physical ASUS motherboard verification; headers capped at 40 LEDs |
| **OpenRGB SDK Bridge** | Local TCP `127.0.0.1:6742` (`ORGB` protocol v3) | **Experimental** | Direct, Per-LED, External | **OFF by default**; requires OpenRGB running with SDK Server enabled |
| ASUS/Gigabyte/ASRock/Corsair/Razer/NZXT/Lian Li (unmatched direct USB) | Known vendor IDs listed in diagnostics | **Detected only** | Passive report | Use the optional OpenRGB SDK Bridge until native adapters are validated |

---

## 3. Using the Optional OpenRGB SDK Bridge

SpiderRGB bundles **no kernel drivers** and performs **zero network activity** by default. To control 500+ additional devices (ASUS, Gigabyte, ASRock, Corsair iCUE, Razer Chroma, G.Skill/Kingston/Crucial RAM, Sapphire/EVGA/Zotac GPUs, etc.):

1. Start **OpenRGB** locally and enable **SDK Server** (default `127.0.0.1:6742`).
2. Open **SpiderRGB Studio → Settings** and toggle **OpenRGB SDK bridge (optional)** **ON**.
3. Bridged devices appear under **Devices** and can be used with themes, per-LED painting, music sync, progress bars, and telemetry gauges just like native controllers.

---

## 4. Physical Validation Checklist (Promoting `Experimental` → `Verified`)

For every candidate controller family:
- Confirm `SpiderRGB.exe --diag` matches the exact VID/PID, usage page, report lengths, and driver family.
- Verify passive launch writes zero lighting changes.
- Verify solid Red, Green, Blue, White, and All Off match physical LED channels (watch for GRB/BRG swaps!).
- Verify per-LED index direction and white-tip counter accuracy up to `max_led_count`.
- Verify USB disconnect/reconnect during animation and during calibration recovers cleanly.
- Record model, firmware version, and Windows build before updating `compatibility.json` status to `verified`.
