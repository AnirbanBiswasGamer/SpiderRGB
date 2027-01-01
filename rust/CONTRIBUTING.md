# Contributing Hardware Compatibility (Tier 3)

SpiderRGB Studio is designed to stay **lightweight, fast, and driver-free** while growing broad hardware compatibility through three tiers:

1. **Native user-space Rust drivers** (`src/drivers.rs`) — USB HID & NvAPI I2C controllers with no bundled kernel drivers.
2. **Optional OpenRGB SDK Bridge** (`src/openrgb_bridge.rs`) — OFF by default; bridges OpenRGB-supported devices (including RAM/SMBus hardware) into SpiderRGB's UI, effects, music sync, and **light strip progress bar**.
3. **Community compatibility & hardware model catalogs** (`src/compatibility.json` and `src/hardware_db.json`) — drop-in JSON files beside `SpiderRGB.exe` can override the embedded catalogs without recompiling.

---

## Submitting a Device Report

1. Run a passive scan (zero lighting writes):
   ```powershell
   .\SpiderRGB.exe --diag
   ```
   Or click **Help & diagnostics → Export report** inside the app.
2. Open the generated `spiderrgb_diag.txt` and share:
   - Motherboard / GPU model and Windows build
   - Exact VID/PID, Usage Page, Usage, and Input/Output/Feature report lengths
   - Whether any controller shows a write error code (`Win32` / `HRESULT` / `NvAPI`)
3. Reports exclude personal usernames and user profile paths automatically.

---

## Adding or Overriding Catalog Entries Locally

Place either file next to `SpiderRGB.exe` to override the built-in copy at launch:
- `compatibility.json` — driver match rules, honest status (`verified`, `tested`, `experimental`, `detected_only`), supported features, and limitations.
- `hardware_db.json` — ARGB fan/strip/AIO/case LED counts for the **Header setup & LED counter** wizard.

---

## Testing the Universal Light Strip Progress Bar

The progress bar overlay (`src/progress.rs`) is completely decoupled from hardware drivers — **any** native zone, ARGB header, or OpenRGB-bridged device can be selected in **Automation → Primary target zone** (and **Secondary mirror zone**).

To verify a new controller works cleanly with loading bars:
1. Select the zone under **Automation → Primary target zone**.
2. Click **Download**, **File copy**, or **Render** under **Test animation** (or run `SpiderRGB.exe --progress 60 --label "Test"` with CLI pipe listener enabled).
3. Confirm:
   - The progress bar overrides the zone's base effect cleanly.
   - Fill direction matches **Fill from bottom to top**.
   - Color channels match (`Download` cyan/blue, `File copy` green, `Render` orange/pink).
   - Clearing/finishing restores the zone's original color and effect automatically.
