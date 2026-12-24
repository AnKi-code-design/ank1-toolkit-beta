#![allow(dead_code)] // the ISO mount repair routines are only used by the full edition
//! Tweaks that need more than a registry value (port of Routines.cs). Each op in tweaks.json names its
//! routine ("fn") and carries its parameters. Backup records use the same keys as the Python/C# versions.

use crate::engine;
use crate::json::{self, Jx};
use crate::win;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn note(rec: &mut Vec<Value>, msg: &str) {
    rec.push(json!({ "k": "note", "msg": msg }));
}

pub fn apply(op: &Value, rec: &mut Vec<Value>) {
    match op.s("fn").as_str() {
        "pwr" => pwr_apply(op, rec),
        "dxf" => dx_apply(op, rec),
        "appx" => appx_remove(&op.s("pkg"), rec),
        "clean" => clean(op, rec),
        "cmds" => {
            for c in json::arr(op.g("cmds")).iter().map(json::to_s) {
                let (code, _) = win::run(&c);
                note(rec, &format!("{c} -> {}", if code == 0 { "ok".into() } else { format!("exit {code}") }));
            }
            let n = op.s("note");
            if !n.is_empty() {
                note(rec, &n);
            }
        }
        "ultimate" => ultimate_apply(rec),
        "msi" => {
            for i in display_instances() {
                engine::rset(rec, "HKLM", &format!(r"SYSTEM\CurrentControlSet\Enum\{i}\{MSI}"), "MSISupported", win::DWORD, &json!(1));
            }
        }
        "memcomp" => {
            rec.push(json!({ "k": "memcomp", "old": mem_comp() }));
            win::ps("Disable-MMAgent -MemoryCompression");
        }
        "trim" => {
            rec.push(json!({ "k": "trim", "old": trim() }));
            win::run("fsutil behavior set DisableDeleteNotify NTFS 0");
        }
        "ntfsmem" => {
            rec.push(json!({ "k": "ntfsmem", "old": ntfs_mem() }));
            win::run("fsutil behavior set memoryusage 2");
        }
        "keepcache" => keep_cache_apply(rec),
        "tcp" => {
            for g in win::reg_subkeys("HKLM", IF_ROOT) {
                engine::rset(rec, "HKLM", &format!("{IF_ROOT}\\{g}"), "TcpAckFrequency", win::DWORD, &json!(1));
                engine::rset(rec, "HKLM", &format!("{IF_ROOT}\\{g}"), "TCPNoDelay", win::DWORD, &json!(1));
            }
        }
        "nic" => {
            for (p, n, _) in nic_hits() {
                engine::rset(rec, "HKLM", &p, &n, win::SZ, &json!("0"));
            }
        }
        "dns" => dns_apply(rec),
        "svchost" => engine::rset(rec, "HKLM", r"SYSTEM\CurrentControlSet\Control", "SvcHostSplitThresholdInKB", win::DWORD, &json!(win::ram_kb())),
        "onedrive" => onedrive_uninstall(rec),
        "clean_wu" => {
            win::run("net stop wuauserv");
            win::run("net stop bits");
            let freed = rm_contents(r"C:\Windows\SoftwareDistribution\Download", None);
            win::run("net start bits");
            win::run("net start wuauserv");
            note(rec, &format!("Freed {}", fmt(freed)));
        }
        "clear_logs" => {
            let (_, logs) = win::exec("wevtutil", "el");
            let mut cleared = 0;
            for name in logs.lines().map(|l| l.trim()).filter(|l| !l.is_empty()) {
                if win::exec("wevtutil", &format!("cl \"{name}\"")).0 == 0 {
                    cleared += 1;
                }
            }
            note(rec, &format!("Cleared {cleared} event logs"));
        }
        "explorer" => {
            win::restart_explorer();
            note(rec, "Explorer restarted");
        }
        "iso_repair" => {
            let r = iso_repair();
            note(rec, &r);
        }
        other => note(rec, &format!("unknown routine {other}")),
    }
}

pub fn undo(op: &Value, rec: &[Value]) {
    match op.s("fn").as_str() {
        "pwr" => {
            for r in rec.iter().filter(|r| r.s("k") == "pwr" && r.s("g") == op.s("g")) {
                if !r.g("ac").is_null() {
                    win::run(&format!("powercfg /setacvalueindex SCHEME_CURRENT {} {} {}", op.s("sub"), op.s("g"), r.long("ac")));
                }
                if !r.g("dc").is_null() {
                    win::run(&format!("powercfg /setdcvalueindex SCHEME_CURRENT {} {} {}", op.s("sub"), op.s("g"), r.long("dc")));
                }
            }
            win::run("powercfg /setactive SCHEME_CURRENT");
        }
        "dxf" => {
            for r in rec.iter().filter(|r| r.s("k") == "dx" && r.s("flag") == op.s("flag")) {
                let mut d = dx();
                let flag = op.s("flag");
                if r.g("old").is_null() {
                    d.retain(|(k, _)| k != &flag);
                } else {
                    set_pair(&mut d, &flag, &r.s("old"));
                }
                dx_write(&d);
            }
        }
        "ultimate" => {
            let prev = rec
                .iter()
                .filter(|r| r.s("k") == "plan")
                .map(|r| r.s("prev"))
                .find(|p| !p.is_empty())
                .unwrap_or_else(|| "381b4222-f694-41f0-9685-ff5bb260df2e".into());
            win::run(&format!("powercfg /setactive {prev}"));
            if prev != QUAKED_GUID {
                win::run(&format!("powercfg /delete {QUAKED_GUID}"));
            }
        }
        "memcomp" => {
            if rec.iter().any(|r| r.s("k") == "memcomp" && !(r.g("old").is_boolean() && r.g("old").as_bool() == Some(false))) {
                win::ps("Enable-MMAgent -MemoryCompression");
            }
        }
        "trim" => {
            for r in rec.iter().filter(|r| r.s("k") == "trim" && !r.g("old").is_null() && r.long("old") != 0) {
                win::run(&format!("fsutil behavior set DisableDeleteNotify NTFS {}", r.long("old")));
            }
        }
        "ntfsmem" => {
            for r in rec.iter().filter(|r| r.s("k") == "ntfsmem" && !r.g("old").is_null() && matches!(r.long("old"), 0 | 1)) {
                win::run(&format!("fsutil behavior set memoryusage {}", r.long("old")));
            }
        }
        "keepcache" => {
            for r in rec.iter().filter(|r| r.s("k") == "bcache" && Path::new(&r.s("pf")).exists()) {
                set_cache_on_exit(&r.s("pf"), r.b("old"));
            }
        }
        "dns" => {
            for r in rec.iter().filter(|r| r.s("k") == "dns") {
                let s: Vec<String> = json::arr(r.g("s")).iter().map(json::to_s).collect();
                if s.is_empty() {
                    win::ps(&format!("Set-DnsClientServerAddress -InterfaceAlias {} -ResetServerAddresses", win::q(&r.s("a"))));
                } else {
                    let addrs = s.iter().map(|x| win::q(x)).collect::<Vec<_>>().join(",");
                    win::ps(&format!("Set-DnsClientServerAddress -InterfaceAlias {} -ServerAddresses {addrs}", win::q(&r.s("a"))));
                }
            }
            win::run("ipconfig /flushdns");
        }
        _ => {} // registry-based routines (msi, tcp, nic, svchost) are restored from their "reg" records by the engine
    }
}

pub fn check(op: &Value) -> Option<bool> {
    match op.s("fn").as_str() {
        "pwr" => {
            let (ac, dc) = pwr_get(&op.s("sub"), &op.s("g"));
            let val = op.long("val");
            ac.map(|ac| ac == val && (!op.b("dc") || dc.is_none() || dc == Some(val)))
        }
        "dxf" => Some(dx().iter().any(|(k, v)| k == &op.s("flag") && v == &op.s("val"))),
        "appx" => Some(!appx_names(false).contains(&op.s("pkg").to_lowercase())),
        "ultimate" => {
            let (_, o) = win::run("powercfg /getactivescheme");
            Some(o.contains(QUAKED_GUID))
        }
        "msi" => {
            let inst = display_instances();
            if inst.is_empty() {
                None
            } else {
                Some(inst.iter().all(|i| win::reg_is("HKLM", &format!(r"SYSTEM\CurrentControlSet\Enum\{i}\{MSI}"), "MSISupported", win::DWORD, &json!(1))))
            }
        }
        "memcomp" => mem_comp().map(|m| !m),
        "trim" => trim().map(|t| t == 0),
        "ntfsmem" => ntfs_mem().map(|n| n == 2),
        "keepcache" => {
            let vals: Vec<bool> = browser_prefs().iter().filter_map(|(_, _, pf)| cache_on_exit(pf)).collect();
            if vals.is_empty() {
                None
            } else {
                Some(!vals.iter().any(|&x| x))
            }
        }
        "tcp" => {
            let keys = win::reg_subkeys("HKLM", IF_ROOT);
            Some(!keys.is_empty() && keys.iter().all(|g| win::reg_is("HKLM", &format!("{IF_ROOT}\\{g}"), "TCPNoDelay", win::DWORD, &json!(1))))
        }
        "nic" => {
            let hits = nic_hits();
            if hits.is_empty() {
                None
            } else {
                Some(hits.iter().all(|(_, _, v)| v == "0"))
            }
        }
        "dns" => dns_check(),
        "svchost" => Some(win::reg_is("HKLM", r"SYSTEM\CurrentControlSet\Control", "SvcHostSplitThresholdInKB", win::DWORD, &json!(win::ram_kb()))),
        _ => None,
    }
}

pub fn cmd_check(name: &str) -> Option<bool> {
    match name {
        "lastaccess" => {
            let (_, o) = win::run("fsutil behavior query disablelastaccess");
            Some(o.contains("= 1") || o.contains("= 3"))
        }
        "bcd" => {
            let (_, b) = win::run("bcdedit /enum {current}");
            let b = b.to_lowercase();
            Some(b.contains("disabledynamictick") && b.contains("useplatformtick"))
        }
        "nohiberfile" => Some(!Path::new(r"C:\hiberfil.sys").exists()),
        "teredo" => Some(win::run("netsh interface teredo show state").1.to_lowercase().contains("disabled")),
        "reservedstorage" => Some(win::run("DISM /Online /Get-ReservedStorageState").1.to_lowercase().contains("disabled")),
        _ => None,
    }
}

// ------------------------------------------------------------------ power plan
fn hex_after(o: &str, key: &str) -> Option<i64> {
    for line in o.lines() {
        if let Some(pos) = line.find(key) {
            if let Some(hp) = line[pos..].find("0x") {
                let rest = &line[pos + hp + 2..];
                let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                if !hex.is_empty() {
                    return i64::from_str_radix(&hex, 16).ok();
                }
            }
        }
    }
    None
}
fn pwr_get(sub: &str, g: &str) -> (Option<i64>, Option<i64>) {
    let (_, o) = win::run(&format!("powercfg /qh SCHEME_CURRENT {sub} {g}"));
    (hex_after(&o, "AC Power Setting Index"), hex_after(&o, "DC Power Setting Index"))
}
fn pwr_apply(op: &Value, rec: &mut Vec<Value>) {
    let (sub, g, val) = (op.s("sub"), op.s("g"), op.long("val"));
    let (ac, dc) = pwr_get(&sub, &g);
    rec.push(json!({ "k": "pwr", "sub": sub, "g": g, "ac": ac, "dc": dc }));
    win::run(&format!("powercfg /setacvalueindex SCHEME_CURRENT {sub} {g} {val}"));
    if op.b("dc") {
        win::run(&format!("powercfg /setdcvalueindex SCHEME_CURRENT {sub} {g} {val}"));
    }
    win::run("powercfg /setactive SCHEME_CURRENT");
}
fn ultimate_apply(rec: &mut Vec<Value>) {
    let (_, before) = win::run("powercfg /getactivescheme");
    let prev = before.split_once(':').map(|(_, r)| r.trim().split(' ').next().unwrap_or("").to_string()).unwrap_or_default();
    rec.push(json!({ "k": "plan", "prev": prev }));
    match quaked_import() {
        Ok(()) => {
            win::run(&format!("powercfg /setactive {QUAKED_GUID}"));
        }
        Err(e) => note(rec, &e),
    }
}

// "Quaked Ultimate Performance" by QuakedK (https://github.com/QuakedK/Oneclick, GPL-3.0).
// Fetched from the author's repo when applied, not shipped inside the app. Pinned to one commit and hash.
const QUAKED_ZIP: &str = "https://github.com/QuakedK/Oneclick/raw/4a447a4f510898801027a8f1095ca6d9635e99eb/Downloads/V8.0/PowerPlans.zip";
const QUAKED_SHA: &str = "6bb495c29b71fae00716bbc31f4abce1a379d889d23bc61a61bc59138e60f2e9";
const QUAKED_GUID: &str = "a4c1b7e2-9d3f-4b6a-8c51-7e2f0d9a1b64";

fn quaked_import() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("ank1-quaked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).map_err(|e| format!("Could not make a temp folder: {e}"))?;
    let done = (|| {
        let zip = dir.join("PowerPlans.zip");
        crate::update::download(QUAKED_ZIP, &zip)?;
        if crate::update::sha(&zip).as_deref() != Some(QUAKED_SHA) {
            return Err("The downloaded power plan did not match the expected file.".to_string());
        }
        let tar = format!(r"{}\System32\tar.exe", std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()));
        win::exec(&tar, &format!(r#"-xf "{}" -C "{}""#, zip.display(), dir.display()));
        let pow = dir.join("PowerPlans").join("Quaked Ultimate Performance.pow");
        // Delete first so applying twice does not fail on the fixed id.
        win::run(&format!("powercfg /delete {QUAKED_GUID}"));
        let (code, o) = win::run(&format!(r#"powercfg /import "{}" {QUAKED_GUID}"#, pow.display()));
        if code == 0 { Ok(()) } else { Err(format!("Could not import the power plan: {o}")) }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    done
}

// ------------------------------------------------------------------ DirectX per-user flags
const DX_KEY: &str = r"Software\Microsoft\DirectX\UserGpuPreferences";
fn dx() -> Vec<(String, String)> {
    let (_, _, s) = win::reg_get("HKCU", DX_KEY, "DirectXUserGlobalSettings");
    json::to_s(&s)
        .split(';')
        .filter_map(|x| x.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
        .collect()
}
fn set_pair(d: &mut Vec<(String, String)>, k: &str, v: &str) {
    if let Some(e) = d.iter_mut().find(|(ek, _)| ek == k) {
        e.1 = v.to_string();
    } else {
        d.push((k.to_string(), v.to_string()));
    }
}
fn dx_write(d: &[(String, String)]) {
    if d.is_empty() {
        win::reg_del("HKCU", DX_KEY, "DirectXUserGlobalSettings");
    } else {
        let s: String = d.iter().map(|(k, v)| format!("{k}={v};")).collect();
        win::reg_set("HKCU", DX_KEY, "DirectXUserGlobalSettings", win::SZ, &json!(s));
    }
}
fn dx_apply(op: &Value, rec: &mut Vec<Value>) {
    let mut d = dx();
    let flag = op.s("flag");
    let old = d.iter().find(|(k, _)| k == &flag).map(|(_, v)| Value::from(v.clone())).unwrap_or(Value::Null);
    rec.push(json!({ "k": "dx", "flag": flag, "old": old }));
    set_pair(&mut d, &flag, &op.s("val"));
    dx_write(&d);
}

// ------------------------------------------------------------------ Store apps
static APPX: Lazy<Mutex<(Option<HashSet<String>>, Instant)>> =
    Lazy::new(|| Mutex::new((None, Instant::now() - Duration::from_secs(60))));
fn appx_names(fresh: bool) -> HashSet<String> {
    let mut g = APPX.lock().unwrap();
    if fresh || g.0.is_none() || g.1.elapsed().as_secs() > 30 {
        let (_, o) = win::ps(
            "Get-AppxPackage -AllUsers -ErrorAction SilentlyContinue | ForEach-Object { $_.Name }; \
             Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue | ForEach-Object { $_.DisplayName }",
        );
        let mut names: HashSet<String> = o.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect();
        if names.is_empty() {
            let (_, o2) = win::ps("Get-AppxPackage | ForEach-Object { $_.Name }");
            names = o2.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect();
        }
        *g = (Some(names), Instant::now());
    }
    g.0.clone().unwrap_or_default()
}
fn appx_remove(pkg: &str, rec: &mut Vec<Value>) {
    let q = win::q(pkg);
    win::ps(&format!(
        "Get-AppxPackage -AllUsers -Name {q} | Remove-AppxPackage -AllUsers -ErrorAction SilentlyContinue; \
         Get-AppxProvisionedPackage -Online | Where-Object DisplayName -eq {q} | Remove-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue"
    ));
    let gone = !appx_names(true).contains(&pkg.to_lowercase());
    note(rec, &if gone { format!("{pkg} removed") } else { format!("{pkg} could not be removed") });
}

// ------------------------------------------------------------------ cleaners
fn dir_size(p: &Path) -> u64 {
    let mut total = 0;
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            let path = e.path();
            match std::fs::symlink_metadata(&path) {
                Ok(m) if m.is_dir() && !m.file_type().is_symlink() => total += dir_size(&path),
                Ok(m) if m.is_file() => total += m.len(),
                _ => {}
            }
        }
    }
    total
}
fn rm_contents(path: &str, pattern: Option<&str>) -> u64 {
    let p = Path::new(path);
    if path.is_empty() || !p.is_dir() {
        return 0;
    }
    let mut freed = 0;
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(pat) = pattern {
                if !name.starts_with(pat) {
                    continue;
                }
            }
            let path = e.path();
            let Ok(m) = std::fs::symlink_metadata(&path) else { continue };
            if m.is_dir() && !m.file_type().is_symlink() {
                let size = dir_size(&path);
                let _ = std::fs::remove_dir_all(&path);
                if !path.exists() {
                    freed += size;
                }
            } else if m.is_file() {
                let size = m.len();
                if std::fs::remove_file(&path).is_ok() {
                    freed += size;
                }
            }
        }
    }
    freed
}
fn fmt(b: u64) -> String {
    if b > 1 << 30 {
        format!("{:.2} GB", b as f64 / (1u64 << 30) as f64)
    } else {
        format!("{:.0} MB", b as f64 / (1u64 << 20) as f64)
    }
}
fn clean(op: &Value, rec: &mut Vec<Value>) {
    let pat = op.s("pattern");
    let pat = if pat.is_empty() { None } else { Some(pat.as_str()) };
    let total: u64 = json::arr(op.g("paths")).iter().map(|p| rm_contents(&win::expand(&json::to_s(p)), pat)).sum();
    note(rec, &format!("Freed {}", fmt(total)));
}

// ------------------------------------------------------------------ network
const IF_ROOT: &str = r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces";
const NIC_CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}";
const NIC_VALS: [&str; 17] = [
    "*EEE", "EEELinkAdvertisement", "EeePhyEnable", "EnableGreenEthernet", "GigaLite", "PowerSavingMode", "ULPMode",
    "AutoPowerSaveModeEnabled", "*WakeOnMagicPacket", "*WakeOnPattern", "*SelectiveSuspend", "*DeviceSleepOnDisconnect",
    "WakeOnLink", "S5WakeOnLan", "ReduceSpeedOnPowerDown", "PowerDownPll", "SavePowerNowEnabled",
];
fn nic_hits() -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for sub in win::reg_subkeys("HKLM", NIC_CLASS) {
        if !sub.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let path = format!("{NIC_CLASS}\\{sub}");
        for n in NIC_VALS {
            let (ex, t, v) = win::reg_get("HKLM", &path, n);
            if ex && t == win::SZ {
                out.push((path.clone(), n.to_string(), json::to_s(&v)));
            }
        }
    }
    out
}
const DNS: [&str; 2] = ["1.1.1.1", "1.0.0.1"];
fn dns_apply(rec: &mut Vec<Value>) {
    let (_, o) = win::ps(
        "Get-NetIPConfiguration | Where-Object { $_.IPv4DefaultGateway -and $_.NetAdapter.Status -eq 'Up' } | \
         ForEach-Object { [pscustomobject]@{a=$_.InterfaceAlias; s=@((Get-DnsClientServerAddress -InterfaceAlias \
         $_.InterfaceAlias -AddressFamily IPv4).ServerAddresses)} } | ConvertTo-Json -Compress",
    );
    let parsed = json::parse(&o);
    let list = if parsed.is_object() { vec![parsed] } else { json::arr(&parsed) };
    let addrs = DNS.iter().map(|d| win::q(d)).collect::<Vec<_>>().join(",");
    for i in &list {
        let s: Vec<Value> = json::arr(i.g("s"));
        rec.push(json!({ "k": "dns", "a": i.s("a"), "s": s }));
        win::ps(&format!("Set-DnsClientServerAddress -InterfaceAlias {} -ServerAddresses {addrs}", win::q(&i.s("a"))));
    }
    win::run("ipconfig /flushdns");
}
fn dns_check() -> Option<bool> {
    let (_, o) = win::ps("Get-NetAdapter | Where-Object Status -eq 'Up' | ForEach-Object { $_.InterfaceGuid }");
    let up: HashSet<String> = o.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect();
    let mut seen = false;
    for g in win::reg_subkeys("HKLM", IF_ROOT) {
        if !up.contains(&g.to_lowercase()) {
            continue;
        }
        let p = format!("{IF_ROOT}\\{g}");
        let has_gw = ["DefaultGateway", "DhcpDefaultGateway"].iter().any(|n| {
            let (_, _, x) = win::reg_get("HKLM", &p, n);
            !json::to_s(&x).trim().is_empty() || json::arr(&x).iter().any(|v| !json::to_s(v).trim().is_empty())
        });
        if !has_gw {
            continue;
        }
        seen = true;
        let (ex, _, ns) = win::reg_get("HKLM", &p, "NameServer");
        let first = if ex {
            json::to_s(&ns).replace(',', " ").split_whitespace().next().map(|s| s.to_string())
        } else {
            None
        };
        if first.as_deref() != Some(DNS[0]) {
            return Some(false);
        }
    }
    if seen {
        Some(true)
    } else {
        None
    }
}

// ------------------------------------------------------------------ GPU interrupts (MSI)
const MSI: &str = r"Device Parameters\Interrupt Management\MessageSignaledInterruptProperties";
fn display_instances() -> Vec<String> {
    let mut o = Vec::new();
    const ROOT: &str = r"SYSTEM\CurrentControlSet\Enum\PCI";
    for dev in win::reg_subkeys("HKLM", ROOT) {
        for inst in win::reg_subkeys("HKLM", &format!("{ROOT}\\{dev}")) {
            let p = format!("{ROOT}\\{dev}\\{inst}");
            let (ex, _, cls) = win::reg_get("HKLM", &p, "ClassGUID");
            if ex && json::to_s(&cls).to_lowercase() == "{4d36e968-e325-11ce-bfc1-08002be10318}" {
                let (ex2, _, svc) = win::reg_get("HKLM", &p, "Service");
                let s = json::to_s(&svc).to_lowercase();
                if ex2 && s != "basicdisplay" && !s.is_empty() {
                    o.push(format!("PCI\\{dev}\\{inst}"));
                }
            }
        }
    }
    o
}

// ------------------------------------------------------------------ memory / storage
fn mem_comp() -> Option<bool> {
    let (_, v) = win::ps("(Get-MMAgent).MemoryCompression");
    match v.trim() {
        "True" => Some(true),
        "False" => Some(false),
        _ => None,
    }
}
fn digit_after(o: &str, key: &str) -> Option<i64> {
    for line in o.lines() {
        if let Some(pos) = line.find(key) {
            if let Some(eq) = line[pos..].find('=') {
                let rest = &line[pos + eq + 1..];
                if let Some(d) = rest.trim().chars().next().filter(|c| c.is_ascii_digit()) {
                    return d.to_digit(10).map(|x| x as i64);
                }
            }
        }
    }
    None
}
fn trim() -> Option<i64> {
    digit_after(&win::run("fsutil behavior query DisableDeleteNotify").1, "DisableDeleteNotify")
}
fn ntfs_mem() -> Option<i64> {
    digit_after(&win::run("fsutil behavior query memoryusage").1, "MemoryUsage")
}

// ------------------------------------------------------------------ browsers (Chromium profiles)
const BROWSERS: [(&str, &str, &str); 3] = [
    ("Chrome", "chrome", r"%LOCALAPPDATA%\Google\Chrome\User Data"),
    ("Edge", "msedge", r"%LOCALAPPDATA%\Microsoft\Edge\User Data"),
    ("Brave", "brave", r"%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data"),
];
fn browser_prefs() -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for (name, exe, r) in BROWSERS {
        let root = win::expand(r);
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        for d in rd.flatten() {
            let dn = d.file_name().to_string_lossy().into_owned();
            let pf = d.path().join("Preferences");
            if (dn == "Default" || dn.starts_with("Profile ")) && pf.is_file() {
                out.push((name.to_string(), exe.to_string(), pf.to_string_lossy().into_owned()));
            }
        }
    }
    out
}
fn cache_on_exit(pf: &str) -> Option<bool> {
    let v = json::parse(&std::fs::read_to_string(pf).ok()?);
    match v.g("browser").g("clear_data").g("cache_on_exit") {
        Value::Bool(b) => Some(*b),
        _ => Some(false),
    }
}
fn set_cache_on_exit(pf: &str, value: bool) {
    let Ok(txt) = std::fs::read_to_string(pf) else { return };
    let mut d = json::parse(&txt);
    let obj = d.as_object_mut().unwrap();
    let browser = obj.entry("browser").or_insert_with(|| json!({})).as_object_mut().unwrap();
    let clear = browser.entry("clear_data").or_insert_with(|| json!({})).as_object_mut().unwrap();
    clear.insert("cache_on_exit".into(), json!(value));
    let _ = std::fs::write(pf, json::dump(&d));
}
fn proc_running(exe: &str) -> bool {
    let (_, o) = win::run(&format!(r#"tasklist /fi "imagename eq {exe}.exe" /nh"#));
    o.to_lowercase().contains(&format!("{}.exe", exe.to_lowercase()))
}
fn keep_cache_apply(rec: &mut Vec<Value>) {
    for (name, exe, pf) in browser_prefs() {
        if proc_running(&exe) {
            note(rec, &format!("{name} is open: close it and apply again (it rewrites its settings on exit)"));
            continue;
        }
        if cache_on_exit(&pf) == Some(true) {
            set_cache_on_exit(&pf, false);
            rec.push(json!({ "k": "bcache", "pf": pf, "old": true }));
            note(rec, &format!("{name}: cache is no longer deleted on exit"));
        }
    }
}

// ------------------------------------------------------------------ OneDrive
fn onedrive_uninstall(rec: &mut Vec<Value>) {
    win::run("taskkill /f /im OneDrive.exe");
    for p in [win::expand(r"%SystemRoot%\System32\OneDriveSetup.exe"), win::expand(r"%SystemRoot%\SysWOW64\OneDriveSetup.exe")] {
        if Path::new(&p).exists() {
            let (code, _) = win::exec(&p, "/uninstall");
            note(rec, &if code == 0 { "OneDrive uninstalled".into() } else { format!("OneDrive uninstaller exit {code}") });
            return;
        }
    }
    note(rec, "OneDrive installer not found (already removed?)");
}

// ------------------------------------------------------------------ ISO mounting (Microsoft Virtual Drive Enumerator)
pub fn mount_state() -> String {
    let (_, o) = win::ps(
        "& { $d = @(Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\\VDRVROOT' }); \
         if (-not $d.Count) { 'missing' } elseif ($d | Where-Object Status -eq 'OK') { 'ok' } else { 'disabled|' + $d[0].InstanceId } }",
    );
    let o = o.trim();
    if o.is_empty() {
        "missing".into()
    } else {
        o.to_string()
    }
}

pub fn iso_repair() -> String {
    use windows::core::{GUID, PCWSTR};
    use windows::Win32::Devices::DeviceAndDriverInstallation::*;
    use windows::Win32::Foundation::{BOOL, HWND};

    let st = mount_state();
    if st == "ok" {
        return "ISO support already works.".into();
    }
    if let Some(inst) = st.strip_prefix("disabled|") {
        win::exec("pnputil", &format!("/enable-device \"{inst}\""));
        if mount_state() == "ok" {
            return "Turned the Virtual Drive Enumerator back on.".into();
        }
        let key = format!(r"SYSTEM\CurrentControlSet\Enum\{inst}");
        let (ex, _, flags) = win::reg_get("HKLM", &key, "ConfigFlags");
        if ex {
            win::reg_set("HKLM", &key, "ConfigFlags", win::DWORD, &json!(json::to_long(&flags) & !1i64));
        }
        win::exec("pnputil", "/scan-devices");
        win::exec("pnputil", &format!("/enable-device \"{inst}\""));
        return if mount_state() == "ok" {
            "Turned the Virtual Drive Enumerator back on.".into()
        } else {
            "Turned back on. Restart the PC once, then ISO files open again.".into()
        };
    }
    let inf = format!(r"{}\INF\vdrvroot.inf", std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()));
    if !Path::new(&inf).exists() {
        return "vdrvroot.inf is missing from Windows. Run 'Repair Windows files' in Troubleshooting.".into();
    }
    let system = GUID::from_values(0x4D36E97D, 0xE325, 0x11CE, [0xBF, 0xC1, 0x08, 0x00, 0x2B, 0xE1, 0x03, 0x18]);
    let name: Vec<u16> = "VDRVROOT\0".encode_utf16().collect();
    let hwid: Vec<u16> = "Root\\VDRVROOT\0\0".encode_utf16().collect();
    let hwid_bytes: Vec<u8> = hwid.iter().flat_map(|u| u.to_le_bytes()).collect();
    let infw: Vec<u16> = format!("{inf}\0").encode_utf16().collect();
    let hwidw: Vec<u16> = "Root\\VDRVROOT\0".encode_utf16().collect();

    unsafe {
        let Ok(set) = SetupDiCreateDeviceInfoList(Some(&system), HWND::default()) else {
            return "create device list failed".into();
        };
        let mut d = SP_DEVINFO_DATA { cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        let result = (|| {
            if SetupDiCreateDeviceInfoW(set, PCWSTR(name.as_ptr()), &system, PCWSTR::null(), HWND::default(), DICD_GENERATE_ID, Some(&mut d)).is_err() {
                return "create device failed".to_string();
            }
            if SetupDiSetDeviceRegistryPropertyW(set, &mut d, SPDRP_HARDWAREID, Some(&hwid_bytes)).is_err() {
                return "set hardware id failed".to_string();
            }
            if SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set, Some(&d)).is_err() {
                return "register device failed".to_string();
            }
            String::new()
        })();
        let _ = SetupDiDestroyDeviceInfoList(set);
        if !result.is_empty() {
            return result;
        }
        let mut reboot = BOOL(0);
        if UpdateDriverForPlugAndPlayDevicesW(HWND::default(), PCWSTR(hwidw.as_ptr()), PCWSTR(infw.as_ptr()), INSTALLFLAG_FORCE, Some(&mut reboot)).is_err() {
            return "driver install failed".into();
        }
        if mount_state() == "ok" {
            "Recreated the Virtual Drive Enumerator: ISO files open again.".into()
        } else if reboot.as_bool() {
            "Recreated. Restart the PC once.".into()
        } else {
            "Recreated, but Windows did not start it yet.".into()
        }
    }
}
