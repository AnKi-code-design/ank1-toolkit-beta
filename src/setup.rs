//! The setup and the uninstaller. Both are the toolkit's own exe: under a name with "setup" in it (Ank1Toolkit-Setup.exe)
//! or with --setup it opens as the installer and copies itself to Program Files; Windows' app list starts the installed
//! one with --uninstall. Each plan has its own setup because each plan has its own exe. The page is setup.html.
use crate::json as jx;
use crate::posts::PLAN;
use crate::{update, win};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    App,
    Install,
    Uninstall,
}
static MODE: OnceLock<Mode> = OnceLock::new();

const EXE: &str = "Ank1Toolkit.exe";
const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Ank1Toolkit";
const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SIZE: (f64, f64) = (760.0, 500.0);

/// Decides once, at the start, what this run is.
pub fn init(args: &[String]) -> Mode {
    let name = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|n| n.to_string_lossy().to_lowercase())).unwrap_or_default();
    let has = |a: &str| args.iter().any(|x| x == a);
    let m = if has("--uninstall") { Mode::Uninstall } else if has("--setup") || (name.contains("setup") && !has("--free")) { Mode::Install } else { Mode::App };
    *MODE.get_or_init(|| m)
}
pub fn mode() -> Mode {
    MODE.get().copied().unwrap_or(Mode::App)
}
pub fn active() -> bool {
    mode() != Mode::App
}
pub fn title() -> &'static str {
    if mode() == Mode::Uninstall { "Remove Ank1 Toolkit" } else { "Ank1 Toolkit Setup" }
}

fn plan_name() -> &'static str {
    match PLAN { "pro" => "Toolkit Pro", "toolkit" => "Toolkit", _ => "Free Beta" }
}
/// Program Files with administrator rights; without them the user's own programs folder.
fn hive() -> &'static str {
    if win::is_admin() { "HKLM" } else { "HKCU" }
}
fn target() -> PathBuf {
    let base = if win::is_admin() { win::expand("%ProgramFiles%") } else { win::expand(r"%LOCALAPPDATA%\Programs") };
    PathBuf::from(base).join("Ank1Toolkit")
}
/// (where registered, folder, version, plan) of an installed toolkit.
fn installed() -> Option<(&'static str, PathBuf, String, String)> {
    ["HKLM", "HKCU"].into_iter().find_map(|h| {
        let get = |n: &str| { let (ok, _, v) = win::reg_get(h, KEY, n); if ok { jx::to_s(&v) } else { String::new() } };
        let dir = PathBuf::from(get("InstallLocation"));
        (!dir.as_os_str().is_empty() && dir.join(EXE).exists()).then(|| (h, dir, get("DisplayVersion"), get("Plan")))
    })
}

/// What the page may call; everything else of the toolkit is out of reach here.
pub fn call(ctx: &crate::api::Ctx, name: &str, args: &[Value]) -> Value {
    match name {
        "setup_info" => {
            let old = installed();
            json!({
                "remove": mode() == Mode::Uninstall, "plan": PLAN, "plan_name": plan_name(), "version": VERSION, "admin": win::is_admin(),
                "folder": old.as_ref().filter(|o| o.0 == hive()).map(|o| o.1.clone()).unwrap_or_else(target).to_string_lossy(),
                "old": old.map(|o| json!({ "version": o.2, "plan": o.3 })),
            })
        }
        "setup_install" if mode() == Mode::Install => {
            let say = |id: &str, pct: u32| (ctx.js)(&format!("onStep({},{pct})", json!(id)));
            match install(&say) { Ok(()) => json!({ "ok": true }), Err(e) => json!({ "ok": false, "error": e }) }
        }
        "setup_open" => {
            let Some((_, dir, ..)) = installed() else { return json!({ "ok": false }) };
            let mut run = std::process::Command::new(dir.join(EXE));
            run.current_dir(&dir);
            if !win::is_admin() {
                run.arg("--no-elevate");
            }
            json!({ "ok": run.spawn().is_ok() })
        }
        "setup_remove" if mode() == Mode::Uninstall => match remove(args.first() == Some(&json!(true))) {
            Ok(()) => json!({ "ok": true }),
            Err(e) => json!({ "ok": false, "error": e }),
        },
        "setup_terms" => { win::open_url("https://ank1toolkit.net/terms/"); json!(true) }
        "minimize" => { (ctx.win_cmd)("min"); json!(true) }
        "close" => { (ctx.win_cmd)("close"); json!(true) }
        _ => json!({ "ok": false, "error": "Not part of the setup." }),
    }
}

/// Runs one step and lets it stay on screen for a moment, so the list can be read.
fn stage<T>(say: &dyn Fn(&str, u32), id: &str, pct: u32, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    say(id, pct);
    let t = Instant::now();
    let r = work()?;
    std::thread::sleep(Duration::from_millis(450).saturating_sub(t.elapsed()));
    Ok(r)
}

fn install(say: &dyn Fn(&str, u32)) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let h = hive();
    let dir = installed().filter(|o| o.0 == h).map(|o| o.1).unwrap_or_else(target);
    let exe = dir.join(EXE);
    stage(say, "copy", 10, || {
        std::fs::create_dir_all(&dir).map_err(|e| format!("The folder could not be made: {e}"))?;
        put(&me, &exe)
    })?;
    stage(say, "check", 40, || {
        let (a, b) = (update::sha(&me), update::sha(&exe));
        if a.is_some() && a == b { Ok(()) } else { Err("The copy is damaged. Check the drive and try again.".into()) }
    })?;
    stage(say, "shortcut", 65, || {
        let desk = desktop().ok_or("Windows did not say where the desktop is.")?;
        // shortcuts the terminal command or an older version made are replaced, not doubled
        for old in ["Ank1 Toolkit.lnk", "Ank1Toolkit.lnk"] {
            let _ = std::fs::remove_file(desk.join(old));
        }
        if !crate::startmenu::shortcut(&desk.join("Ank1Toolkit.lnk"), &exe) {
            return Err("The desktop shortcut could not be made.".into());
        }
        crate::startmenu::point_to("Ank1 Toolkit", &exe);
        Ok(())
    })?;
    stage(say, "register", 85, || {
        register(h, &dir, &exe);
        win::reg_get(h, KEY, "UninstallString").0.then_some(()).ok_or_else(|| "Windows' app list could not be changed.".to_string())
    })?;
    say("done", 100);
    Ok(())
}

/// Copies a program over another one. One that is running can't be overwritten, but it can be renamed.
fn put(from: &Path, to: &Path) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    let (new, old) = (to.with_extension("new"), to.with_extension("old"));
    std::fs::copy(from, &new).map_err(|e| format!("The program could not be copied: {e}"))?;
    let _ = std::fs::remove_file(&old);
    if to.exists() {
        std::fs::rename(to, &old).map_err(|e| format!("The old version is in the way: {e}. Close the toolkit and try again."))?;
    }
    if let Err(e) = std::fs::rename(&new, to) {
        let _ = std::fs::rename(&old, to);
        return Err(format!("The program could not be put in place: {e}"));
    }
    let _ = std::fs::remove_file(&old); // stays when it is still running; the toolkit removes it at its next start
    Ok(())
}

fn register(h: &str, dir: &Path, exe: &Path) {
    let exe_s = exe.to_string_lossy();
    let text = |n: &str, v: String| win::reg_set(h, KEY, n, win::SZ, &json!(v));
    text("DisplayName", "Ank1 Toolkit".into());
    text("DisplayVersion", VERSION.into());
    text("Plan", PLAN.into());
    text("Publisher", "AnKi".into());
    text("DisplayIcon", format!("{exe_s},0"));
    text("InstallLocation", dir.to_string_lossy().into_owned());
    text("UninstallString", format!("\"{exe_s}\" --uninstall"));
    text("URLInfoAbout", "https://ank1toolkit.net".into());
    let kb = std::fs::metadata(exe).map(|m| m.len() / 1024).unwrap_or(0);
    for (n, v) in [("EstimatedSize", kb), ("NoModify", 1), ("NoRepair", 1)] {
        win::reg_set(h, KEY, n, win::DWORD, &json!(v));
    }
}

/// The Update button swaps the exe: at its next start the installed toolkit tells Windows' app list its new version.
pub fn refresh() {
    let Ok(me) = std::env::current_exe() else { return };
    if let Some((h, dir, ver, plan)) = installed() {
        if me == dir.join(EXE) && (ver != VERSION || plan != PLAN) {
            register(h, &dir, &me);
        }
    }
}

fn desktop() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}

fn remove(settings: bool) -> Result<(), String> {
    let (h, dir, ..) = installed().ok_or("Ank1 Toolkit is not installed any more.")?;
    if h == "HKLM" && !win::is_admin() {
        return Err("Windows needs administrator rights for this. Start it again and choose Yes.".into());
    }
    let exe = dir.join(EXE);
    // only shortcuts that open this copy
    for l in desktop().map(|d| d.join("Ank1Toolkit.lnk")).into_iter().chain([PathBuf::from(crate::startmenu::link_path("Ank1 Toolkit"))]) {
        if crate::startmenu::target_of(&l).is_some_and(|t| t.to_string_lossy().eq_ignore_ascii_case(&exe.to_string_lossy())) {
            let _ = std::fs::remove_file(l);
        }
    }
    win::reg_del_key(h, KEY);
    let mut gone = vec![exe.clone(), exe.with_extension("old"), exe.with_extension("new")];
    let mut folders = vec![];
    if settings {
        // this toolkit's own data: status caches, undo history, licence. The quarantine stays: it holds the user's files
        folders.push(PathBuf::from(win::local_data()));
        if let Ok(rd) = std::fs::read_dir(win::program_data()) {
            gone.extend(rd.flatten().filter(|e| e.path().is_file()).map(|e| e.path()));
        }
    }
    // a program can't delete itself: a hidden helper waits until this window is closed. Named files, then the empty folder
    let list = |v: &[PathBuf]| v.iter().map(|p| win::q(&p.to_string_lossy())).collect::<Vec<_>>().join(",");
    let script = format!(
        "Wait-Process -Id {} -ErrorAction SilentlyContinue; Start-Sleep 1; {}; {} if(Test-Path -LiteralPath {d}){{ if(-not (Get-ChildItem -LiteralPath {d} -Force)){{ Remove-Item -LiteralPath {d} -Force }} }}",
        std::process::id(),
        format!("Remove-Item -LiteralPath {} -Force -ErrorAction SilentlyContinue", list(&gone)),
        if folders.is_empty() { String::new() } else { format!("Remove-Item -LiteralPath {} -Recurse -Force -ErrorAction SilentlyContinue;", list(&folders)) },
        d = win::q(&dir.to_string_lossy()),
    );
    win::ps_later(&script).map_err(|e| format!("The files could not be removed: {e}"))
}
