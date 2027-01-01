mod diagnostics;
mod drivers;
mod hardware_db;
mod nvapi;
mod openrgb_bridge;
mod util;
mod win32_hid;

use std::io::{self, Write};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let no_pause = args.iter().any(|a| a.eq_ignore_ascii_case("--no-pause"));

    println!("============================================================");
    println!("  SpiderRGB Probe v{}", env!("CARGO_PKG_VERSION"));
    println!("  Passive RGB Hardware Scanner (zero lighting writes)");
    println!("============================================================");
    println!();
    println!("Scanning motherboard, GPU, and USB HID devices...");

    let sys_info = crate::hardware_db::SystemHardwareInfo::detect();
    let (ctrls, tel, candidates) =
        crate::drivers::probe_all_controllers_with_options(&sys_info, None);
    let ready_zones: usize = ctrls.iter().map(|c| c.descriptor().zones.len()).sum();

    let rep = crate::diagnostics::DiagnosticReport {
        version: env!("CARGO_PKG_VERSION"),
        build_type: if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        arch: std::env::consts::ARCH,
        windows_ver: crate::diagnostics::read_windows_version_label(),
        schema_version: 1,
        motherboard: sys_info.motherboard_name.clone(),
        gpu: sys_info.gpu_name.clone(),
        nvapi_available: tel.is_some(),
        controller_count: ctrls.len(),
        ready_zones,
        config_status: "probe-only".into(),
        backup_available: false,
        candidates: candidates.clone(),
        recent_error: None,
        logs: crate::diagnostics::recent_logs(20),
        notes: "Standalone passive probe completed with zero lighting writes.".into(),
    };

    println!();
    println!("System:");
    println!("  Windows:      {}", rep.windows_ver);
    println!("  Motherboard:  {}", rep.motherboard);
    println!("  GPU:          {} (NvAPI: {})", rep.gpu, if rep.nvapi_available { "yes" } else { "no" });
    println!("  Ready:        {} controller(s), {} zone(s)", rep.controller_count, rep.ready_zones);
    println!();

    if candidates.is_empty() {
        println!("Candidates:     None detected.");
    } else {
        println!("Detected RGB candidates ({}):", candidates.len());
        for c in &candidates {
            println!(
                "  - [{}] {} | {} | in:{} out:{} feat:{} | driver: {} ({})",
                c.kind,
                c.identifier,
                c.init_status,
                c.input_len,
                c.output_len,
                c.feature_len,
                c.matched_driver.as_deref().unwrap_or("None"),
                c.compatibility.label()
            );
        }
    }

    println!();
    match crate::diagnostics::export_probe_json(&rep) {
        Ok(p) => println!("Saved JSON probe: {}", p.display()),
        Err(e) => println!("ERROR saving JSON probe: {e}"),
    }
    match crate::diagnostics::export_diagnostic_report(&rep) {
        Ok(p) => println!("Saved text log:   {}", p.display()),
        Err(e) => println!("ERROR saving text log: {e}"),
    }

    println!();
    println!("Privacy note: No usernames, file paths, or serial numbers are saved.");
    println!("Next step:");
    println!("  1. Open https://anirbanbiswasgamer.github.io/SpiderRGB/request.html");
    println!("  2. Drag & drop spiderrgb_probe.json onto the page");
    println!("  3. Click \"Submit to GitHub\" to open a pre-filled hardware request");
    println!();

    if !no_pause {
        print!("Press Enter to close...");
        let _ = io::stdout().flush();
        let mut buf = String::new();
        let _ = io::stdin().read_line(&mut buf);
    }
}
