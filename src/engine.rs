//! The tweak engine (port of Engine.cs). Tweaks come from the embedded tweaks.json; every change is recorded
//! in %ProgramData%\Ank1Toolkit\backup.json in the same format as the Python/C# versions, so Undo works across all three.

use crate::json::{self, Jx};
use crate::routines;
use crate::{data, win};
use once_cell::sync::{Lazy, OnceCell};
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GPU_CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

/// A callback the engine uses to report progress to the UI (or to nothing, in test mode).
/// Only apply/undo use it, and both run single-threaded, so no Sync bound is needed.
pub type Log<'a> = &'a dyn Fn(&str, &str);

pub struct Engine {
    pub mini: bool,
    /// the free Beta inside a paid build (`--free`): its 20 tweaks, no tools, no licence
    pub free: bool,
    pub cats: Vec<String>,
    pub info: Value,
    pub tweaks: Vec<Value>,
    pub by_id: HashMap<String, Value>,
}

static ENGINE: OnceCell<Engine> = OnceCell::new();
static BK_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));
static CACHE: Lazy<Mutex<HashMap<String, Option<bool>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn get() -> &'static Engine {
    ENGINE.get().expect("engine not loaded")
}
pub fn by_id(id: &str) -> Option<&'static Value> {
    get().by_id.get(id)
}

fn backup_file() -> String {
    format!("{}\\backup.json", win::program_data())
}
fn rp_count_file() -> String {
    format!("{}\\restore_points.json", win::program_data())
}
fn cache_file() -> String {
    let name = "status_cache_beta.json";
    format!("{}\\{name}", win::local_data())
}

pub fn load(mini: bool, free: bool) {
    let d = json::parse(data::TWEAKS);
    let mut cats: Vec<String> = json::arr(d.g("cats")).iter().map(json::to_s).collect();
    let info = d.g("info").clone();
    let mut tweaks: Vec<Value> = json::arr(d.g("tweaks"));
    if mini {
        // free mode uses the Beta's list when the build has one (Toolkit), else the Mini list (Pro, Beta)
        let key = if free && !d.g("beta").is_null() { "beta" } else { "mini" };
        let ids: HashSet<String> = json::arr(d.g(key)).iter().map(json::to_s).collect();
        tweaks.retain(|t| ids.contains(&t.s("id")));
        cats.retain(|c| tweaks.iter().any(|t| &t.s("cat") == c));
    }
    let by_id = tweaks.iter().map(|t| (t.s("id"), t.clone())).collect();
    let _ = ENGINE.set(Engine { mini, free, cats, info, tweaks, by_id });
}

fn ops(t: &Value) -> Vec<Value> {
    json::arr(t.g("ops"))
}
fn is_action(t: &Value) -> bool {
    t.b("action")
}

// ------------------------------------------------------------------ GPU driver keys
pub fn gpu_keys(vendor: &str) -> Vec<String> {
    let mut out = Vec::new();
    for sub in win::reg_subkeys("HKLM", GPU_CLASS) {
        if !sub.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let key = format!("{GPU_CLASS}\\{sub}");
        let (ex, _, prov) = win::reg_get("HKLM", &key, "ProviderName");
        let p = if ex { json::to_s(&prov).to_lowercase() } else { String::new() };
        if vendor == "nvidia" && p.contains("nvidia") {
            out.push(key);
        } else if vendor == "amd" && (p.contains("advanced micro devices") || p.starts_with("ati") || p == "amd") {
            out.push(key);
        } else if vendor == "intel" && p.contains("intel") {
            out.push(key);
        }
    }
    out
}

/// For a "bit" operation the driver's value is a set of switches: the value now, and with this one turned on.
/// None when the driver has no such value, then there is nothing to change.
fn bits(key: &str, op: &Value) -> Option<(i64, i64)> {
    let (ex, _, v) = win::reg_get("HKLM", key, &op.s("n"));
    ex.then(|| (json::to_long(&v), json::to_long(&v) | op.long("v")))
}

pub fn gpu_names() -> Value {
    let mut r = Map::new();
    for v in ["nvidia", "amd", "intel"] {
        let names: Vec<Value> = gpu_keys(v)
            .iter()
            .filter_map(|k| {
                let (ex, _, d) = win::reg_get("HKLM", k, "DriverDesc");
                ex.then(|| Value::from(json::to_s(&d)))
            })
            .collect();
        r.insert(v.to_string(), Value::from(names));
    }
    Value::Object(r)
}

// ------------------------------------------------------------------ backup
fn load_bk() -> Value {
    let v = json::load(&backup_file());
    if v.is_object() {
        v
    } else {
        Value::Object(Map::new())
    }
}
fn save_bk(b: &Value) {
    let _g = BK_LOCK.lock().unwrap();
    json::save(&backup_file(), b);
}

// ------------------------------------------------------------------ status
/// Some(true) = applied, Some(false) = not applied, None = unknown / not applicable.
pub fn status(tw: &Value) -> Option<bool> {
    if is_action(tw) {
        return None;
    }
    let mut res: Vec<Option<bool>> = Vec::new();
    for op in ops(tw) {
        let r = match op.s("k").as_str() {
            // "win_default": Windows already behaves like this when the value isn't set (a fresh PC has Game Mode on
            // with no AutoGameModeEnabled value), so a missing value counts as on instead of off
            "reg" => Some(
                win::reg_is(&op.s("h"), &op.s("p"), &op.s("n"), op.long("t"), op.g("v"))
                    || (op.g("win_default").as_bool() == Some(true) && !win::reg_get(&op.s("h"), &op.s("p"), &op.s("n")).0),
            ),
            "gpu" => {
                let keys = gpu_keys(&op.s("vendor"));
                if keys.is_empty() || (op.b("bit") && keys.iter().all(|p| bits(p, &op).is_none())) {
                    None
                } else {
                    Some(keys.iter().all(|p| match op.b("bit") {
                        true => bits(p, &op).is_none_or(|(now, want)| now == want),
                        false => win::reg_is("HKLM", p, &op.s("n"), op.long("t"), op.g("v")),
                    }))
                }
            }
            "svc" => win::svc_start(&op.s("n")).map(|s| s == 4),
            "cmd" => {
                if op.g("check").is_null() {
                    None
                } else {
                    routines::cmd_check(&op.s("check"))
                }
            }
            "fn" => routines::check(&op),
            _ => None,
        };
        res.push(r);
    }
    let vendor = tw.s("vendor");
    if !vendor.is_empty() && gpu_keys(&vendor).is_empty() {
        return None;
    }
    let known: Vec<bool> = res.into_iter().flatten().collect();
    if known.is_empty() {
        None
    } else {
        Some(known.iter().all(|&r| r))
    }
}

// ------------------------------------------------------------------ apply / undo
pub fn rset(rec: &mut Vec<Value>, h: &str, p: &str, n: &str, t: i64, v: &Value) {
    let (ex, ot, ov) = win::reg_get(h, p, n);
    rec.push(json!({
        "k": "reg", "h": h, "p": p, "n": n, "ex": ex,
        "t": if ex { json!(ot) } else { Value::Null },
        "v": win::ser(&ov),
    }));
    win::reg_set(h, p, n, t, v);
}

pub fn apply(tw: &Value, log: Log) -> Option<bool> {
    let vendor = tw.s("vendor");
    if !vendor.is_empty() && gpu_keys(&vendor).is_empty() {
        log(&format!("  skipped: no {} driver detected", vendor.to_uppercase()), "");
        return None;
    }
    let mut rec: Vec<Value> = Vec::new();
    for op in ops(tw) {
        match op.s("k").as_str() {
            "reg" => rset(&mut rec, &op.s("h"), &op.s("p"), &op.s("n"), op.long("t"), op.g("v")),
            "gpu" => {
                for p in gpu_keys(&op.s("vendor")) {
                    if !op.b("bit") {
                        rset(&mut rec, "HKLM", &p, &op.s("n"), op.long("t"), op.g("v"));
                    } else if let Some((_, want)) = bits(&p, &op) {
                        rset(&mut rec, "HKLM", &p, &op.s("n"), op.long("t"), &json!(want));
                    }
                }
            }
            "svc" => {
                let name = op.s("n");
                match win::svc_start(&name) {
                    None => log(&format!("  service {name} not installed, skipped"), ""),
                    Some(s) => {
                        rec.push(json!({ "k": "svc", "n": name, "prev": s }));
                        let (code, outp) = win::run(&format!("sc config \"{name}\" start= disabled"));
                        if code != 0 {
                            log(&format!("  ! could not disable {name}: {}", win::cut(&outp, 100)), "err");
                        }
                        win::run(&format!("sc stop \"{name}\""));
                    }
                }
            }
            "cmd" => {
                for c in json::arr(op.g("apply")).iter().map(json::to_s) {
                    let (cc, co) = win::run(&c);
                    if cc != 0 {
                        log(&format!("  ! {c} -> {}", win::cut(&co, 120)), "err");
                    }
                }
            }
            "fn" => routines::apply(&op, &mut rec),
            _ => {}
        }
    }
    for r in rec.iter().filter(|r| r.s("k") == "note") {
        log(&format!("  {}", r.s("msg")), "");
    }
    if is_action(tw) {
        return None;
    }
    {
        let _g = BK_LOCK.lock().unwrap();
        let mut bk = load_bk();
        let id = tw.s("id");
        if !bk.as_object().map(|o| o.contains_key(&id)).unwrap_or(false) {
            let kept: Vec<Value> = rec.iter().filter(|r| r.s("k") != "note").cloned().collect();
            bk.as_object_mut().unwrap().insert(id, Value::from(kept));
        }
        json::save(&backup_file(), &bk);
    }
    status(tw)
}

pub fn undo(tw: &Value, log: Log) -> bool {
    let rec: Vec<Value> = {
        let _g = BK_LOCK.lock().unwrap();
        json::arr(load_bk().g(&tw.s("id")))
    };
    let ops_v = ops(tw);
    if rec.is_empty() && ops_v.iter().any(|o| matches!(o.s("k").as_str(), "reg" | "svc" | "gpu")) {
        log("  nothing to undo: this tweak was not applied by the toolkit", "");
        return false;
    }
    for r in rec.iter().rev() {
        match r.s("k").as_str() {
            "reg" => {
                if r.b("ex") {
                    win::reg_set(&r.s("h"), &r.s("p"), &r.s("n"), r.long("t"), r.g("v"));
                } else {
                    win::reg_del(&r.s("h"), &r.s("p"), &r.s("n"));
                }
            }
            "svc" => {
                let prev = r.long("prev");
                let mode = match prev {
                    2 => "auto",
                    3 => "demand",
                    4 => "disabled",
                    1 => "system",
                    0 => "boot",
                    _ => "demand",
                };
                win::run(&format!("sc config \"{}\" start= {mode}", r.s("n")));
                if prev == 2 {
                    win::run(&format!("sc start \"{}\"", r.s("n")));
                }
            }
            _ => {}
        }
    }
    for op in &ops_v {
        match op.s("k").as_str() {
            "cmd" => {
                for c in json::arr(op.g("undo")).iter().map(json::to_s) {
                    win::run(&c);
                }
            }
            "fn" => routines::undo(op, &rec),
            _ => {}
        }
    }
    {
        let _g = BK_LOCK.lock().unwrap();
        let mut bk = load_bk();
        if let Some(o) = bk.as_object_mut() {
            o.remove(&tw.s("id"));
        }
        json::save(&backup_file(), &bk);
    }
    true
}

// ------------------------------------------------------------------ restore point "Toolkit Tweaks #N"
const RESTORE_PS: &str = r#"
$ErrorActionPreference = 'Stop'
foreach ($s in 'VSS', 'swprv') {
  if ((Get-Service $s).StartType -eq 'Disabled') { Set-Service $s -StartupType Manual; "ENABLED $s" }
}
New-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\SystemRestore' -Name SystemRestorePointCreationFrequency -Value 0 -PropertyType DWord -Force | Out-Null
Enable-ComputerRestore -Drive "$env:SystemDrive\"
$last = { (@(Get-ComputerRestorePoint) | Measure-Object SequenceNumber -Maximum).Maximum }
$before = & $last
Checkpoint-Computer -Description '__NAME__' -RestorePointType MODIFY_SETTINGS
$after = & $last
if ($after -gt $before) { "RP_OK $(@(Get-ComputerRestorePoint).Count)" } else { 'RP_SKIPPED' }
"#;

pub fn rp_count() -> i64 {
    json::load(&rp_count_file()).long("count")
}

pub fn restore_point() -> (bool, String) {
    let n = rp_count() + 1;
    let name = format!("Toolkit Tweaks #{n}");
    let (_, o) = win::ps(&RESTORE_PS.replace("__NAME__", &name));
    let fixed: Vec<&str> = o
        .lines()
        .filter_map(|l| l.trim().strip_prefix("ENABLED ").map(|s| s.trim()))
        .collect();
    let note = if fixed.is_empty() {
        String::new()
    } else {
        format!(
            " (turned the {} service{} back on: restore points need them)",
            fixed.join(" and "),
            if fixed.len() > 1 { "s" } else { "" }
        )
    };
    if let Some(line) = o.lines().find(|l| l.trim().starts_with("RP_OK ")) {
        let cnt = line.trim().trim_start_matches("RP_OK ").trim().to_string();
        let _ = std::panic::catch_unwind(|| json::save(&rp_count_file(), &json!({ "count": n })));
        let plural = if cnt != "1" { "s" } else { "" };
        return (true, format!("Restore point '{name}' created. Windows now keeps {cnt} restore point{plural}.{note}"));
    }
    let err = if o.contains("RP_SKIPPED") {
        "Windows skipped it".to_string()
    } else {
        o.lines()
            .map(|l| l.trim())
            .find(|l| !l.is_empty() && !l.starts_with("ENABLED") && !l.starts_with('+') && !l.starts_with("At line"))
            .unwrap_or("unknown error")
            .to_string()
    };
    (false, format!("Restore point not created: {}{note}", win::cut(&err, 160)))
}

// ------------------------------------------------------------------ statuses (parallel, cached)
const SHAPE_KEYS: [&str; 11] =
    ["id", "cat", "grp", "name", "desc", "risk", "reboot", "action", "rec", "vendor", "signout"];

pub fn shape(st: &HashMap<String, Option<bool>>) -> Vec<Value> {
    get()
        .tweaks
        .iter()
        .map(|t| {
            let mut d = Map::new();
            for k in SHAPE_KEYS {
                d.insert(k.to_string(), t.g(k).clone());
            }
            let status = if is_action(t) {
                Value::Null
            } else {
                match st.get(&t.s("id")) {
                    Some(Some(b)) => Value::from(*b),
                    _ => Value::Null,
                }
            };
            d.insert("status".to_string(), status);
            Value::Object(d)
        })
        .collect()
}

pub fn statuses(only: Option<&HashSet<String>>) -> Vec<Value> {
    let todo: Vec<Value> = {
        let cache = CACHE.lock().unwrap();
        get()
            .tweaks
            .iter()
            .filter(|t| {
                !is_action(t)
                    && (only.map(|o| o.contains(&t.s("id"))).unwrap_or(false) || !cache.contains_key(&t.s("id")))
            })
            .cloned()
            .collect()
    };
    let results: Vec<(String, Option<bool>)> =
        todo.par_iter().map(|t| (t.s("id"), status(t))).collect();
    let mut cache = CACHE.lock().unwrap();
    for (id, r) in results.iter() {
        cache.insert(id.clone(), *r);
    }
    if !results.is_empty() {
        let st: Map<String, Value> = cache
            .iter()
            .map(|(k, v)| (k.clone(), v.map(Value::from).unwrap_or(Value::Null)))
            .collect();
        let _ = std::panic::catch_unwind(|| json::save(&cache_file(), &json!({ "ver": VERSION, "st": st })));
    }
    shape(&cache)
}

pub fn clear_cache() {
    CACHE.lock().unwrap().clear();
}

/// The statuses saved by the last run, so the window can show every page at once; the live statuses replace them
/// a moment later (init returns stale=true and the page calls refresh). Used whatever version saved them, and with no
/// saved file at all the statuses are simply unknown until that refresh: the pages never wait for the 2-second full read.
pub fn saved_statuses() -> Option<HashMap<String, Option<bool>>> {
    let d = json::load(&cache_file());
    let st = json::obj(d.g("st"));
    Some(
        st.iter()
            .map(|(k, v)| (k.clone(), if let Value::Bool(b) = v { Some(*b) } else { None }))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A "bit" operation adds its switch to what the driver already has, and leaves a missing value alone.
    #[test]
    fn bit_operations_keep_the_other_switches() {
        let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let (now, want) = bits(key, &json!({ "n": "CurrentMajorVersionNumber", "v": 16 })).unwrap();
        assert_eq!((now, want), (10, 26));
        assert!(bits(key, &json!({ "n": "Ank1NoSuchValue", "v": 16 })).is_none());
    }
}
