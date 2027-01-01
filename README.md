<p align="center">
  <img src="Assets/SpiderRGB.png" width="104" alt="SpiderRGB Studio Logo" />
</p>

<h1 align="center">SpiderRGB Studio</h1>

<p align="center">
  A lightweight, native Rust + Win32/Direct2D RGB controller with universal <strong>light strip progress bars</strong>, audio sync, telemetry gauges, and an optional OpenRGB SDK bridge.
</p>

---

## Highlights

- **Ultra-lightweight native Windows binary:** Single standalone ~1.04 MB executable (`+crt-static`, no runtime DLLs, no bundled kernel drivers).
- **Low resource usage:** ~14 MB RAM minimized to tray (`--minimized`), ~42 MB RAM with the UI open.
- **Universal Light Strip Progress Bar:** Turn *any* RGB zone (native header, strip, or OpenRGB-bridged device) into a live loading bar for Steam downloads, file copies, renders, or custom CLI scripts (`--progress 65 --label "FFmpeg"`). Automatically restores your zone's original color and effect when finished.
- **Optional OpenRGB SDK v3 Bridge:** Off by default (zero network traffic unless enabled). Connect to a local OpenRGB SDK Server (`127.0.0.1:6742`) to control additional devices through SpiderRGB's UI, effects, music sync, and progress bars.
- **Built-in Automation & Effects:** 12 effects (including per-LED paint & 3 WASAPI loopback music modes), CPU/GPU telemetry gauges, 80°C thermal alerts, and foreground app-focus auto-profiles.
- **Safe & Transparent Diagnostics:** Passive `SpiderRGB.exe --diag` report (excludes personal usernames/paths), atomic config saves with `.bak` recovery, and an in-app **Help & diagnostics** compatibility matrix backed by drop-in `compatibility.json` and `hardware_db.json` files.

---

## Compatibility Summary

See [rust/COMPATIBILITY.md](rust/COMPATIBILITY.md) for the full adapter contract and validation checklist.

| Backend | Match | Status |
| :--- | :--- | :--- |
| MSI Mystic Light (185B HID) | `VID 0x1462`, FeatureReport ≥ 185B | **Tested** |
| AMD Wraith Prism | `VID 0x2516`, `PID 0x0051` (`MI_01`) | **Tested** |
| GALAX NVIDIA GPU | `nvapi64.dll`, I2C `0x23` (`0x27`/`0x30`) | **Tested** |
| Logitech G-Series HID++ 2.0 | `VID 0x046D`, `0xFF00:0x0002`, `0x8070`/`0x8071` | **Experimental** |
| ASUS Aura USB | `VID 0x0B05`, OutputReport ≥ 65B (`0xEC`) | **Experimental** |
| OpenRGB SDK Bridge | Local TCP `127.0.0.1:6742` (`ORGB` v3) | **Experimental** |

> **Honest status note:** `Experimental` adapters are covered by packet/loopback tests and still need physical validation reports before being promoted to `Verified`.

---

## Build From Source (Windows)

Requirements: Rust toolchain (`x86_64-pc-windows-msvc`).

```powershell
cd rust
cargo test --release
cargo build --release
```

The standalone executable is output to `rust\target\release\SpiderRGB.exe`.

---

## CLI Usage

```powershell
SpiderRGB.exe --minimized
SpiderRGB.exe --progress 65 --label "FFmpeg"
SpiderRGB.exe --progress-done
SpiderRGB.exe --preset "Music Party"
SpiderRGB.exe --diag
```

*(Enable **Settings → CLI pipe listener** to push `--progress` / `--preset` commands to a running instance.)*

---

## Contributing Hardware Support

Have an untested or unsupported RGB device? Follow [rust/CONTRIBUTING.md](rust/CONTRIBUTING.md) and submit a **Hardware Compatibility Report** issue with the output of `SpiderRGB.exe --diag`.

---

## License

Licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)**. See [LICENSE](LICENSE).
