// Ank1 Toolkit Beta: Windows tweaks. Native x64 binary, WebView2 window.
#![windows_subsystem = "windows"]
#![allow(dead_code, unused_imports, unused_variables)] // shared modules carry helpers only the full edition uses

mod account;
mod activation;
mod api;
mod commands;
mod data;
mod engine;
mod genie;
mod json;
mod pinwheel;
mod posts;
mod procs;
mod routines;
mod setup;
mod startmenu;
mod sysinfo;
mod update;
mod win;
mod window;

use json::Jx;
use serde_json::{json, Map, Value};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // --free: the free Beta, started from the activation screen of a paid build ("Use the free Beta")
    let free = args.iter().any(|a| a == "--free");
    #[cfg(feature = "license")]
    if free {
        license::set_free();
    }
    let mini = true; // this edition always runs its own tweak set

    // the setup and the uninstaller are this same program (setup.rs)
    let setup = setup::init(&args) != setup::Mode::App;

    engine::load(mini, free);
    commands::load();

    // ---- test modes (no window): compare with the Python/C# versions
    if args.len() >= 2 && args[0] == "--dump-status" {
        return dump_status(&args[1]);
    }
    if args.len() >= 3 && args[0] == "--cycle" {
        return cycle(&args[1], &args[2]);
    }
    #[cfg(feature = "license")]
    if args.len() >= 2 && args[0] == "--hw-id" {
        let _ = std::fs::write(&args[1], license::hardware_id()); // test: the hardware hash the site sees
        return;
    }
    if args.len() >= 4 && args[0] == "--call" {
        return call_api(&args[1], &args[2], &args[3]);
    }

    // ---- ask for admin at start-up (like the C# version) unless already elevated or told not to
    // --shots <folder> [names]: take the README/website pictures, read-only and without admin rights
    #[cfg(feature = "shots")]
    let shots = shots::init(&args);
    #[cfg(not(feature = "shots"))]
    let shots = false;
    if !win::is_admin() && !shots && !args.iter().any(|a| a == "--no-elevate") {
        if elevate(&args) {
            return;
        }
    }

    // a Start menu entry, so Windows search finds the toolkit by name (not while taking screenshots)
    if !shots && !setup {
        startmenu::ensure("Ank1 Toolkit");
        setup::refresh();
    }
    if !setup {
        update::settle();
    }
    window::run(mini, &args);
}

fn elevate(args: &[String]) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let Ok(exe) = std::env::current_exe() else { return false };
    let params: String = args.iter().map(|a| format!("\"{a}\"")).chain(["--no-elevate".to_string()]).collect::<Vec<_>>().join(" ");
    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = exe.to_string_lossy().encode_utf16().chain([0]).collect();
    let par: Vec<u16> = params.encode_utf16().chain([0]).collect();
    let rc = unsafe {
        ShellExecuteW(HWND::default(), PCWSTR(verb.as_ptr()), PCWSTR(file.as_ptr()), PCWSTR(par.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL)
    };
    (rc.0 as isize) > 32 // launched elevated: this instance should exit
}

fn dump_status(out_file: &str) {
    let sw = Instant::now();
    let st = engine::statuses(None);
    let mut d = Map::new();
    for t in &st {
        d.insert(t.s("id"), t.g("status").clone());
    }
    json::save(out_file, &json!({ "ms": sw.elapsed().as_millis() as u64, "admin": win::is_admin(), "st": d }));
}

fn cycle(ids_csv: &str, out_file: &str) {
    let noop = |_: &str, _: &str| {};
    let mut res = Map::new();
    for id in ids_csv.split(',') {
        let Some(t) = engine::by_id(id) else { continue };
        let before = engine::status(t);
        let applied = engine::apply(t, &noop);
        let undo_ok = engine::undo(t, &noop);
        let after = engine::status(t);
        res.insert(id.to_string(), json!({ "before": before, "applied": applied, "undoOk": undo_ok, "after": after }));
    }
    json::save(out_file, &json!({ "admin": win::is_admin(), "res": res }));
}

fn call_api(name: &str, args_json: &str, out_file: &str) {
    let args = json::arr(&json::parse(args_json));
    let ctx = api::Ctx::headless();
    let sw = Instant::now();
    // a panic in test mode is written to %TEMP%\ank1-panic.txt instead of vanishing with the (windowless) process
    std::panic::set_hook(Box::new(|i| {
        let _ = std::fs::write(std::env::temp_dir().join("ank1-panic.txt"), i.to_string());
    }));
    let mut r = api::call(&ctx, name, &args);
    // long jobs run on their own thread: ANK1_WAIT=av_state waits for the end and saves that answer
    let mut steps: Vec<Value> = Vec::new();
    if let Ok(state) = std::env::var("ANK1_WAIT") {
        loop {
            r = api::call(&ctx, &state, &[]);
            if steps.last().map(|s| s["step"] != r["step"]).unwrap_or(true) {
                steps.push(json!({ "ms": sw.elapsed().as_millis() as u64, "step": r["step"], "total": r["total"] }));
            }
            if r["running"] != true {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    json::save(out_file, &json!({ "ms": sw.elapsed().as_millis() as u64, "r": r, "steps": steps }));
}
