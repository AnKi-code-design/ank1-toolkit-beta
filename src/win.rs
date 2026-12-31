//! Low-level Windows helpers (port of Win.cs): registry in the 64-bit view, process/PowerShell execution,
//! broadcasts and live refresh. Registry value types use the winreg numbers so backup.json stays compatible.

use crate::json::{self, to_long, to_s};
use base64::Engine as _;
use serde_json::Value;
use std::os::windows::process::CommandExt;
use std::process::Command;
use winreg::enums::*;
use winreg::{RegKey, RegValue};

pub const SZ: i64 = 1;
pub const EXPAND: i64 = 2;
pub const BIN: i64 = 3;
pub const DWORD: i64 = 4;
pub const MULTI: i64 = 7;
pub const QWORD: i64 = 11;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ------------------------------------------------------------------ admin
pub fn is_admin() -> bool {
    unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() }
}

// ------------------------------------------------------------------ registry
fn hive(h: &str) -> RegKey {
    let k = match h {
        "HKLM" => HKEY_LOCAL_MACHINE,
        "HKU" => HKEY_USERS,
        _ => HKEY_CURRENT_USER,
    };
    RegKey::predef(k)
}

fn type_code(t: &RegType) -> i64 {
    match t {
        RegType::REG_SZ => SZ,
        RegType::REG_EXPAND_SZ => EXPAND,
        RegType::REG_BINARY => BIN,
        RegType::REG_DWORD => DWORD,
        RegType::REG_MULTI_SZ => MULTI,
        RegType::REG_QWORD => QWORD,
        _ => 0,
    }
}

fn code_type(t: i64) -> RegType {
    match t {
        SZ => RegType::REG_SZ,
        EXPAND => RegType::REG_EXPAND_SZ,
        BIN => RegType::REG_BINARY,
        DWORD => RegType::REG_DWORD,
        MULTI => RegType::REG_MULTI_SZ,
        QWORD => RegType::REG_QWORD,
        _ => RegType::REG_SZ,
    }
}

fn u16s(bytes: &[u8]) -> Vec<u16> {
    bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}
fn wide0(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect()
}
pub fn bytes_to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
pub fn hex_to_bytes(s: &str) -> Vec<u8> {
    let s = s.trim();
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()).collect()
}

/// (exists, type code, value). DWORD/QWORD come back as (unsigned) numbers; BINARY as a hex string;
/// SZ/EXPAND as a string; MULTI_SZ as an array of strings.
pub fn reg_get(h: &str, p: &str, n: &str) -> (bool, i64, Value) {
    let Ok(k) = hive(h).open_subkey_with_flags(p, KEY_READ | KEY_WOW64_64KEY) else {
        return (false, 0, Value::Null);
    };
    let Ok(rv) = k.get_raw_value(n) else { return (false, 0, Value::Null) };
    let t = type_code(&rv.vtype);
    let v = match rv.vtype {
        RegType::REG_DWORD => {
            let mut b = [0u8; 4];
            b.copy_from_slice(&rv.bytes[..4.min(rv.bytes.len())]);
            Value::from(u32::from_le_bytes(b) as u64)
        }
        RegType::REG_QWORD => {
            let mut b = [0u8; 8];
            b[..rv.bytes.len().min(8)].copy_from_slice(&rv.bytes[..rv.bytes.len().min(8)]);
            Value::from(u64::from_le_bytes(b))
        }
        RegType::REG_SZ | RegType::REG_EXPAND_SZ => {
            let s = String::from_utf16_lossy(&u16s(&rv.bytes));
            Value::from(s.trim_end_matches('\0').to_string())
        }
        RegType::REG_MULTI_SZ => {
            let s = String::from_utf16_lossy(&u16s(&rv.bytes));
            Value::from(s.split('\0').filter(|x| !x.is_empty()).map(|x| Value::from(x.to_string())).collect::<Vec<_>>())
        }
        _ => Value::from(bytes_to_hex(&rv.bytes)),
    };
    (true, t, v)
}

pub fn reg_set(h: &str, p: &str, n: &str, t: i64, v: &Value) {
    let Ok((k, _)) = hive(h).create_subkey_with_flags(p, KEY_WRITE | KEY_WOW64_64KEY | KEY_READ) else { return };
    let bytes = match t {
        DWORD => (to_long(v) as u32).to_le_bytes().to_vec(),
        QWORD => (to_long(v) as u64).to_le_bytes().to_vec(),
        BIN => hex_to_bytes(&to_s(v)),
        MULTI => {
            let mut out: Vec<u8> = json::arr(v).iter().flat_map(|x| wide0(&to_s(x))).collect();
            out.extend_from_slice(&[0, 0]);
            out
        }
        _ => wide0(&to_s(v)),
    };
    let _ = k.set_raw_value(n, &RegValue { bytes, vtype: code_type(t) });
}

pub fn reg_del(h: &str, p: &str, n: &str) {
    if let Ok(k) = hive(h).open_subkey_with_flags(p, KEY_SET_VALUE | KEY_WOW64_64KEY) {
        let _ = k.delete_value(n);
    }
}

/// Delete a subkey, but only when it has no values and no subkeys of its own (like Games.cs cleanup).
/// Deletes one key that has no subkeys.
pub fn reg_del_key(h: &str, p: &str) {
    let _ = hive(h).delete_subkey_with_flags(p, KEY_WOW64_64KEY);
}
pub fn reg_del_key_if_empty(h: &str, p: &str) {
    if let Ok(k) = hive(h).open_subkey_with_flags(p, KEY_READ | KEY_WOW64_64KEY) {
        let has_vals = k.enum_values().next().is_some();
        let has_subs = k.enum_keys().next().is_some();
        if has_vals || has_subs {
            return;
        }
    } else {
        return;
    }
    let _ = hive(h).delete_subkey_with_flags(p, KEY_WOW64_64KEY);
}

pub fn reg_subkeys(h: &str, p: &str) -> Vec<String> {
    hive(h)
        .open_subkey_with_flags(p, KEY_READ | KEY_WOW64_64KEY)
        .map(|k| k.enum_keys().filter_map(Result::ok).collect())
        .unwrap_or_default()
}

pub fn ser(v: &Value) -> Value {
    v.clone()
}

pub fn same(t: i64, have: &Value, want: &Value) -> bool {
    if have.is_null() || want.is_null() {
        return false;
    }
    match t {
        DWORD | QWORD => have.is_number() && to_long(have) == to_long(want),
        BIN => to_s(have).eq_ignore_ascii_case(&to_s(want)),
        MULTI => {
            let (ha, wa) = (json::arr(have), json::arr(want));
            ha.len() == wa.len() && ha.iter().zip(&wa).all(|(a, b)| to_s(a) == to_s(b))
        }
        _ => have.is_string() && to_s(have) == to_s(want),
    }
}

pub fn reg_is(h: &str, p: &str, n: &str, t: i64, v: &Value) -> bool {
    let (ex, _, ov) = reg_get(h, p, n);
    ex && same(t, &ov, v)
}

pub fn svc_start(name: &str) -> Option<i64> {
    let (ex, _, v) = reg_get("HKLM", &format!(r"SYSTEM\CurrentControlSet\Services\{name}"), "Start");
    ex.then(|| to_long(&v))
}

// ------------------------------------------------------------------ processes
fn split_cmd(cmd: &str) -> (String, String) {
    let c = cmd.trim();
    if let Some(rest) = c.strip_prefix('"') {
        if let Some(q) = rest.find('"') {
            return (rest[..q].to_string(), rest[q + 1..].trim().to_string());
        }
    }
    match c.find(' ') {
        Some(i) => (c[..i].to_string(), c[i + 1..].trim().to_string()),
        None => (c.to_string(), String::new()),
    }
}

fn run_raw(file: &str, raw_args: &str) -> (i32, String) {
    let mut cmd = Command::new(file);
    cmd.creation_flags(CREATE_NO_WINDOW);
    if !raw_args.is_empty() {
        cmd.raw_arg(raw_args);
    }
    match cmd.output() {
        Ok(o) => {
            let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
            s.push_str(&String::from_utf8_lossy(&o.stderr));
            (o.status.code().unwrap_or(-1), s.trim().to_string())
        }
        Err(e) => (-1, e.to_string()),
    }
}

/// Runs a command line without a shell (like Python's subprocess with a string).
pub fn run(cmd: &str) -> (i32, String) {
    let (f, a) = split_cmd(cmd);
    run_raw(&f, &a)
}

pub fn exec(file: &str, args: &str) -> (i32, String) {
    run_raw(file, args)
}

/// Separate stdout and stderr (PowerShell progress/warnings go to stderr).
pub fn exec3(file: &str, args: &str) -> (i32, String, String) {
    let mut cmd = Command::new(file);
    cmd.creation_flags(CREATE_NO_WINDOW);
    if !args.is_empty() {
        cmd.raw_arg(args);
    }
    match cmd.output() {
        Ok(o) => (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).trim().to_string(),
            String::from_utf8_lossy(&o.stderr).trim().to_string(),
        ),
        Err(e) => (-1, String::new(), e.to_string()),
    }
}

fn ps_encoded(script: &str) -> String {
    let wrapped = format!(
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8; $ProgressPreference='SilentlyContinue'; {script}"
    );
    let utf16: Vec<u8> = wrapped.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    base64::engine::general_purpose::STANDARD.encode(utf16)
}

pub fn ps(script: &str) -> (i32, String) {
    let (c, o, e) = ps3(script);
    (c, format!("{o}{e}").trim().to_string())
}

pub fn ps3(script: &str) -> (i32, String, String) {
    let enc = ps_encoded(script);
    exec3("powershell.exe", &format!("-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {enc}"))
}

/// Starts a PowerShell script without a window and does not wait for it.
pub fn ps_later(script: &str) -> std::io::Result<()> {
    let mut cmd = Command::new("powershell.exe");
    cmd.creation_flags(CREATE_NO_WINDOW).raw_arg(format!("-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}", ps_encoded(script)));
    cmd.current_dir(std::env::temp_dir()).spawn().map(|_| ())
}

/// True if a process with this image name (without ".exe") is running.
pub fn proc_running(exe: &str) -> bool {
    let (_, o) = run(&format!(r#"tasklist /fi "imagename eq {exe}.exe" /nh"#));
    o.to_lowercase().contains(&format!("{}.exe", exe.to_lowercase()))
}

pub fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

pub fn cut(s: &str, n: usize) -> String {
    let t = s.trim();
    if t.chars().count() > n {
        t.chars().take(n).collect()
    } else {
        t.to_string()
    }
}

// ------------------------------------------------------------------ the web browser
/// The program in a registry "open" command line, if it is really there.
fn program_of(command: &str) -> Option<String> {
    let c = command.trim();
    let exe = match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(""),
        None => c.split_inclusive(".exe").next().unwrap_or(""),
    };
    let exe = expand(exe);
    (exe.to_ascii_lowercase().ends_with(".exe") && std::path::Path::new(&exe).is_file()).then_some(exe)
}

fn registered(hive: &str, key: &str) -> Option<String> {
    let (ok, _, v) = reg_get(hive, key, "");
    ok.then(|| v.as_str().and_then(program_of)).flatten()
}

/// The browser to open links in: the one set as default, if it is still installed. A default left over from an
/// uninstalled browser makes Windows show "Get an app to open this link", so then an installed one is used.
pub fn browser() -> Option<String> {
    let (ok, _, id) = reg_get("HKCU", r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice", "ProgId");
    if let Some(id) = id.as_str().filter(|_| ok) {
        let key = format!(r"Software\Classes\{id}\shell\open\command");
        if let Some(exe) = registered("HKCU", &key).or_else(|| registered("HKLM", &key)) {
            return Some(exe);
        }
    }
    let mut found = vec![];
    for hive in ["HKCU", "HKLM"] {
        let list = r"SOFTWARE\Clients\StartMenuInternet";
        for name in reg_subkeys(hive, list) {
            if let Some(exe) = registered(hive, &format!(r"{list}\{name}\shell\open\command")) {
                found.push(exe);
            }
        }
    }
    // the common ones first; Internet Explorer only if there is nothing else
    let rank = |exe: &String| {
        let e = exe.to_ascii_lowercase();
        ["chrome.exe", "brave.exe", "msedge.exe", "firefox.exe", "opera", "vivaldi.exe"].iter().position(|n| e.contains(n)).unwrap_or(if e.ends_with("iexplore.exe") { 99 } else { 50 })
    };
    found.into_iter().min_by_key(rank)
}

/// Opens a web address in the main browser, as the signed-in user. The toolkit runs as administrator and a browser
/// started straight from it would be too (or not start at all), so a shortcut is made and Explorer opens it.
pub fn open_url(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) || !url.chars().all(|c| c.is_ascii_graphic() && c != '"') {
        return;
    }
    let explorer = format!(r"{}\explorer.exe", std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()));
    let link = browser().and_then(|exe| {
        let lnk = format!(r"{}\open-link.lnk", local_data());
        let _ = std::fs::create_dir_all(local_data());
        let _ = std::fs::remove_file(&lnk);
        ps(&format!("$l=(New-Object -ComObject WScript.Shell).CreateShortcut({}); $l.TargetPath={}; $l.Arguments={}; $l.Save()", q(&lnk), q(&exe), q(url)));
        std::path::Path::new(&lnk).is_file().then_some(lnk)
    });
    let _ = Command::new(explorer).arg(link.as_deref().unwrap_or(url)).spawn();
}

// ------------------------------------------------------------------ environment / paths
pub fn expand(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        if let Some(end) = rest[start + 1..].find('%') {
            let name = &rest[start + 1..start + 1 + end];
            match std::env::var(name) {
                Ok(v) => out.push_str(&v),
                Err(_) => {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                }
            }
            rest = &rest[start + 1 + end + 1..];
        } else {
            out.push_str(&rest[start..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

pub fn program_data() -> String {
    format!("{}\\Ank1Toolkit", std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into()))
}
pub fn local_data() -> String {
    format!("{}\\Ank1Toolkit", std::env::var("LOCALAPPDATA").unwrap_or_default())
}

// ------------------------------------------------------------------ live refresh (runtime use)
pub fn ram_kb() -> i64 {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        let _ = GlobalMemoryStatusEx(&mut m);
    }
    (m.ullTotalPhys / 1024) as i64
}

pub fn broadcast(area: Option<&str>) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};
    let hwnd_broadcast = HWND(0xffff_usize as *mut _);
    let lparam = match area {
        Some(a) => {
            let w: Vec<u16> = a.encode_utf16().chain([0]).collect();
            let lp = LPARAM(w.as_ptr() as isize);
            unsafe {
                let _ = SendMessageTimeoutW(hwnd_broadcast, WM_SETTINGCHANGE, WPARAM(0), lp, SMTO_ABORTIFHUNG, 2000, None);
            }
            return;
        }
        None => LPARAM(0),
    };
    unsafe {
        let _ = SendMessageTimeoutW(hwnd_broadcast, WM_SETTINGCHANGE, WPARAM(0), lparam, SMTO_ABORTIFHUNG, 2000, None);
    }
}

pub fn live_refresh(kinds: &std::collections::HashSet<String>) {
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    let reg_int = |p: &str, n: &str| -> Option<i32> {
        let (ex, _, v) = reg_get("HKCU", p, n);
        if ex { to_s(&v).trim().parse().ok() } else { None }
    };
    let upd = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(3); // SPIF_UPDATEINIFILE | SPIF_SENDCHANGE
    if kinds.contains("mouse") {
        let m = r"Control Panel\Mouse";
        let mut v = [reg_int(m, "MouseThreshold1").unwrap_or(0), reg_int(m, "MouseThreshold2").unwrap_or(0), reg_int(m, "MouseSpeed").unwrap_or(0)];
        unsafe {
            let _ = SystemParametersInfoW(SYSTEM_PARAMETERS_INFO_ACTION(0x0004), 0, Some(v.as_mut_ptr() as *mut _), upd); // SPI_SETMOUSE
        }
    }
    if kinds.contains("keyboard") {
        let k = r"Control Panel\Keyboard";
        unsafe {
            if let Some(d) = reg_int(k, "KeyboardDelay") {
                let _ = SystemParametersInfoW(SYSTEM_PARAMETERS_INFO_ACTION(0x0017), d as u32, None, upd); // SPI_SETKEYBOARDDELAY
            }
            if let Some(s) = reg_int(k, "KeyboardSpeed") {
                let _ = SystemParametersInfoW(SYSTEM_PARAMETERS_INFO_ACTION(0x000B), s as u32, None, upd); // SPI_SETKEYBOARDSPEED
            }
        }
    }
    if kinds.contains("settings") || kinds.contains("explorer") {
        for a in ["ImmersiveColorSet", "TraySettings", "Policy", "WindowMetrics"] {
            broadcast(Some(a));
        }
        broadcast(None);
        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
        }
    }
    if kinds.contains("explorer") {
        restart_explorer();
    }
}

/// Copy text to the clipboard the way the Python version did (PowerShell Set-Clipboard; handles Unicode).
pub fn set_clipboard(text: &str) {
    use std::io::Write;
    use std::process::Stdio;
    if let Ok(mut c) = Command::new("powershell")
        .args(["-NoProfile", "-Command", "$input | Set-Clipboard"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .spawn()
    {
        if let Some(si) = c.stdin.as_mut() {
            let _ = si.write_all(text.as_bytes());
        }
        let _ = c.wait();
    }
}

pub fn restart_explorer() {
    run("taskkill /f /im explorer.exe");
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let (_, o) = run(r#"tasklist /fi "imagename eq explorer.exe" /nh"#);
        if o.to_lowercase().contains("explorer.exe") {
            return;
        }
    }
    let _ = Command::new("explorer.exe").creation_flags(CREATE_NO_WINDOW).spawn();
}
