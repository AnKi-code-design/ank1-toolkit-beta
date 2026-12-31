//! Everything the page can call as window.pywebview.api.<name>(...).

use crate::json::{self, Jx};
use crate::{commands, engine, win};
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Mutex;

static SYS: Lazy<Mutex<Option<Value>>> = Lazy::new(|| Mutex::new(None));

/// Hooks into the host window. In headless test mode they are all no-ops.
pub struct Ctx {
    pub log: Box<dyn Fn(&str, &str)>,
    pub js: Box<dyn Fn(&str)>,
    pub win_cmd: Box<dyn Fn(&str)>,
    pub copy: Box<dyn Fn(&str)>,
}

impl Ctx {
    pub fn headless() -> Ctx {
        // ANK1_TRACE=<file> records what the page would have been sent (for testing long jobs with --call)
        let trace = |line: String| {
            if let Ok(p) = std::env::var("ANK1_TRACE") {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                    let _ = writeln!(f, "{:?} {line}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0));
                }
            }
        };
        Ctx {
            log: Box::new(move |m, k| trace(format!("log[{k}] {m}"))),
            js: Box::new(move |c| trace(format!("js {}", win::cut(c, 300)))),
            win_cmd: Box::new(|_| {}),
            copy: Box::new(|_| {}),
        }
    }
}

fn s(args: &[Value], i: usize) -> String {
    args.get(i).map(json::to_s).unwrap_or_default()
}
fn arr(args: &[Value], i: usize) -> Vec<Value> {
    args.get(i).map(json::arr).unwrap_or_default()
}
fn ids(args: &[Value], i: usize) -> Vec<String> {
    arr(args, i).iter().map(json::to_s).collect()
}
fn boolarg(args: &[Value], i: usize) -> bool {
    matches!(args.get(i), Some(Value::Bool(true)))
}
fn ok(b: bool) -> Value {
    json!({ "ok": b })
}
fn err(e: impl Into<String>) -> Value {
    json!({ "ok": false, "error": e.into() })
}

/// Dispatch a page call by name. Unknown methods return null.
pub fn call(ctx: &Ctx, name: &str, args: &[Value]) -> Value {
    match name {
        "init" => init(args.first().map(|v| matches!(v, Value::Bool(true))).unwrap_or(false)),
        "refresh" => {
            engine::clear_cache();
            Value::from(engine::statuses(None))
        }
        "apply" => apply(ctx, &ids(args, 0)),
        "undo" => undo(ctx, &ids(args, 0)),
        "restore_point" => {
            let (ok, msg) = engine::restore_point();
            json!({ "ok": ok, "msg": msg })
        }
        "system" => system(args.first().map(|v| matches!(v, Value::Bool(true))).unwrap_or(false)),
        // the last system info saved on disk: shown at once while the fresh one is read (takes a few seconds)
        "system_cached" => std::fs::read_to_string(sys_cache()).ok().map(|t| json::parse(&t)).unwrap_or(Value::Null),
        "cmd_run" => match commands::run(&s(args, 0)) {
            Ok(()) => json!({ "ok": true }),
            Err(e) => json!({ "ok": false, "error": e }),
        },
        "copy_text" => {
            (ctx.copy)(&s(args, 0));
            Value::Bool(true)
        }
        "open_target" => {
            open_target(&s(args, 0));
            Value::Bool(true)
        }
        // the owner's read-only dashboard pass, saved by the terminal launcher only for the site owner's email
        "owner" => std::fs::read_to_string(format!(r"{}\owner.json", win::local_data()))
            .ok()
            .map(|t| json::parse(t.trim_start_matches('\u{feff}')))
            .unwrap_or(Value::Null),
        // ---------------- Windows activation (System page; activation.rs)
        "act_status" => crate::activation::status(),
        "act_key" => crate::activation::enter(&s(args, 0)),
        "act_settings" => crate::activation::settings(),
        // ---------------- Running now (System page): live programs, End task
        "procs" => crate::procs::list(),
        "procs_icons" => crate::procs::icons(&arr(args, 0).iter().filter_map(|v| v.as_str().map(String::from)).collect::<Vec<_>>()),
        "procs_end" => crate::procs::end(&arr(args, 0).iter().filter_map(|v| v.as_u64()).map(|v| v as u32).collect::<Vec<_>>()),
        // ---------------- licence (paid editions only, see license.rs)
        #[cfg(feature = "license")]
        "license" => crate::license::state(),
        #[cfg(feature = "license")]
        "license_check" => crate::license::check(),
        #[cfg(feature = "license")]
        "license_signin" => crate::license::signin_start(),
        #[cfg(feature = "license")]
        "license_poll" => crate::license::signin_poll(),
        // "Use the free Beta": start this same exe in free mode and close this window (nothing is downloaded)
        #[cfg(feature = "license")]
        "license_free" => match std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--free").spawn()) {
            Ok(_) => {
                (ctx.win_cmd)("close");
                json!({ "ok": true })
            }
            Err(e) => json!({ "ok": false, "error": e.to_string() }),
        },
        "minimize" => {
            (ctx.win_cmd)("min");
            Value::Null
        }
        "toggle_max" => {
            (ctx.win_cmd)("max");
            Value::Null
        }
        "close" => {
            (ctx.win_cmd)("close");
            Value::Null
        }

        // ---------------- Pinwheel AI (pinwheel.rs; in every plan)
        "update_check" => crate::update::check(),
        "update_apply" => crate::update::apply(),
        "account_signin" => crate::account::signin(),
        "account_poll" => crate::account::poll(),
        "pinwheel_status" => crate::pinwheel::status(),
        "pinwheel_panel" => crate::pinwheel::panel(),
        "pinwheel_setup" => crate::pinwheel::setup(),
        "pinwheel_key" => crate::pinwheel::key_page(),
        "pinwheel_open" => crate::pinwheel::open(),
        "pinwheel_full" => crate::pinwheel::set_full(boolarg(args, 0)),
        "pinwheel_folder" => crate::pinwheel::folder(),
        "pinwheel_remove" => crate::pinwheel::remove(),
        // ---------------- From Ank1: the owner's signed posts (posts.rs; in every plan)
        "posts_list" => crate::posts::list(),
        "posts_apply" => crate::posts::apply(&s(args, 0), boolarg(args, 1)),
        _ => Value::Null,
    }
}

fn init(fast: bool) -> Value {
    let saved = if fast { engine::saved_statuses() } else { None };
    let stale = saved.is_some();
    let tweaks = match &saved {
        Some(st) => engine::shape(st),
        None => engine::statuses(None),
    };
    let e = engine::get();
    let cats: HashSet<String> = e.cats.iter().cloned().collect();
    let cmds: Vec<Value> = commands::items().iter().filter(|c| cats.contains(&c.s("cat"))).cloned().collect();
    json!({
        "admin": win::is_admin(), "version": engine::VERSION, "cats": e.cats, "info": e.info,
        "gpus": engine::gpu_names(), "tweaks": tweaks, "stale": stale, "commands": cmds,
        "mini": e.mini, "free": e.free, "native": true,
    })
}

fn sys_cache() -> String {
    format!(r"{}\system_cache.json", win::local_data())
}

fn system(fresh: bool) -> Value {
    let mut g = SYS.lock().unwrap();
    if fresh || g.is_none() {
        let v = crate::sysinfo::read();
        let _ = std::fs::create_dir_all(win::local_data());
        let _ = std::fs::write(sys_cache(), json::dump(&v));
        *g = Some(v);
    }
    g.clone().unwrap()
}

fn apply(ctx: &Ctx, list: &[String]) -> Value {
    let log = |m: &str, k: &str| (ctx.log)(m, k);
    let mut ok = 0;
    let mut fail = 0;
    let mut reboot = false;
    let mut signout = false;
    let mut kinds: HashSet<String> = HashSet::new();

    if list.iter().any(|id| engine::by_id(id).is_some()) {
        log(&format!("Creating restore point 'Toolkit Tweaks #{}' (takes a moment)...", engine::rp_count() + 1), "");
        let (rp_ok, rp_msg) = engine::restore_point();
        log(&format!("{}{rp_msg}{}", if rp_ok { "  " } else { "  WARNING: " }, if rp_ok { "" } else { " Applying anyway." }), if rp_ok { "ok" } else { "err" });
    }
    for id in list {
        let Some(t) = engine::by_id(id) else { continue };
        log(&format!("Applying: {}", t.s("name")), "");
        let st = engine::apply(t, &log);
        if t.b("action") {
            ok += 1;
        } else if st == Some(true) {
            ok += 1;
            log("  verified: change is active", "ok");
        } else if st == Some(false) {
            fail += 1;
            log("  NOT verified: Windows reverted or blocked the change (policy or Tamper Protection)", "err");
        }
        reboot |= t.b("reboot");
        signout |= t.b("signout");
        for k in json::arr(t.g("live")) {
            kinds.insert(json::to_s(&k));
        }
    }
    if !kinds.is_empty() {
        log("Refreshing Windows so the changes take effect now...", "");
        win::live_refresh(&kinds);
    }
    let tail = if reboot { " Restart your PC to finish." } else if signout { " Sign out and back in to finish." } else { "" };
    log(&format!("Done: {ok} applied, {fail} failed.{tail}"), if fail == 0 { "ok" } else { "err" });
    let only: HashSet<String> = list.iter().cloned().collect();
    json!({ "ok": ok, "fail": fail, "reboot": reboot, "signout": signout, "tweaks": engine::statuses(Some(&only)) })
}

fn undo(ctx: &Ctx, list: &[String]) -> Value {
    let log = |m: &str, k: &str| (ctx.log)(m, k);
    let mut n = 0;
    let mut kinds: HashSet<String> = HashSet::new();
    for id in list {
        let Some(t) = engine::by_id(id) else { continue };
        if t.b("action") {
            continue;
        }
        log(&format!("Undoing: {}", t.s("name")), "");
        if engine::undo(t, &log) {
            n += 1;
            log("  restored original values", "ok");
        }
        for k in json::arr(t.g("live")) {
            kinds.insert(json::to_s(&k));
        }
    }
    if !kinds.is_empty() {
        win::live_refresh(&kinds);
    }
    log(&format!("Undo finished: {n} restored."), "ok");
    let only: HashSet<String> = list.iter().cloned().collect();
    json!({ "n": n, "tweaks": engine::statuses(Some(&only)) })
}

fn open_target(target: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if target.starts_with("https://") {
        win::open_url(target);
        return;
    }
    if std::path::Path::new(target).exists() {
        let verb: Vec<u16> = "open\0".encode_utf16().collect();
        let file: Vec<u16> = target.encode_utf16().chain([0]).collect();
        unsafe {
            ShellExecuteW(HWND::default(), PCWSTR(verb.as_ptr()), PCWSTR(file.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        }
    }
}

