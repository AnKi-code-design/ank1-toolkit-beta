//! The Commands on every category page (port of Commands.cs). The page only sends an id; the command text
//! always comes from the embedded table, never from the page.

use crate::data;
use crate::json::{self, Jx};
use crate::win;
use base64::Engine as _;
use once_cell::sync::OnceCell;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

static ITEMS: OnceCell<Vec<Value>> = OnceCell::new();
static BY_ID: OnceCell<HashMap<String, Value>> = OnceCell::new();

pub fn load() {
    let items = json::arr(&json::parse(data::COMMANDS));
    let by_id = items.iter().map(|i| (i.s("id"), i.clone())).collect();
    let _ = ITEMS.set(items);
    let _ = BY_ID.set(by_id);
}

pub fn items() -> &'static [Value] {
    ITEMS.get().map(|v| v.as_slice()).unwrap_or(&[])
}

fn root_name(h: &str) -> &'static str {
    match h {
        "HKLM" => "HKEY_LOCAL_MACHINE",
        "HKCU" => "HKEY_CURRENT_USER",
        "HKCR" => "HKEY_CLASSES_ROOT",
        "HKU" => "HKEY_USERS",
        _ => "HKEY_CURRENT_USER",
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn shell(file: &str, args: Option<&str>, admin: bool) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb = wide(if admin && !win::is_admin() { "runas" } else { "open" });
    let file_w = wide(file);
    let args_w = args.map(wide);
    let rc = unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(file_w.as_ptr()),
            args_w.as_ref().map(|a| PCWSTR(a.as_ptr())).unwrap_or(PCWSTR::null()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let rc = rc.0 as isize;
    if rc <= 32 {
        return Err(match rc {
            2 => "Not on this PC (removed, or not in this Windows edition)".into(),
            3 => "Not on this PC".into(),
            5 => "Administrator rights were refused".into(),
            _ => "Windows could not start it".into(),
        });
    }
    Ok(())
}

pub fn run(id: &str) -> Result<(), String> {
    let x = BY_ID.get().and_then(|m| m.get(id)).ok_or("unknown command")?;
    let (kind, c, admin) = (x.s("kind"), x.s("cmd"), x.b("admin"));
    match kind.as_str() {
        "run" => {
            let target = win::expand(&c);
            if c.starts_with('%') && !Path::new(&target).exists() {
                return Err(format!("Not on this PC: {target}"));
            }
            let low = c.to_lowercase();
            if Path::new(&target).exists() || c.starts_with('%') || low.starts_with("shell:") || low.starts_with("ms-settings:") {
                return shell(&target, None, false);
            }
            match target.find(' ') {
                Some(sp) => shell(&target[..sp], Some(&target[sp + 1..]), admin),
                None => shell(&target, None, admin),
            }
        }
        "cmd" => shell("cmd.exe", Some(&format!("/k {c}")), admin),
        "ps" => {
            let enc = base64::engine::general_purpose::STANDARD.encode(c.encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>());
            shell("powershell.exe", Some(&format!("-NoExit -NoProfile -EncodedCommand {enc}")), admin)
        }
        "reg" => {
            let (h, rest) = c.split_once('\\').unwrap_or((c.as_str(), ""));
            // regedit would silently open the nearest key that does exist, and that is confusing
            let hive = match h { "HKLM" => winreg::enums::HKEY_LOCAL_MACHINE, "HKCR" => winreg::enums::HKEY_CLASSES_ROOT, "HKU" => winreg::enums::HKEY_USERS, _ => winreg::enums::HKEY_CURRENT_USER };
            if let Err(e) = winreg::RegKey::predef(hive).open_subkey(rest) {
                if e.kind() == std::io::ErrorKind::NotFound {
                    return Err("This key is not on your PC: nothing is set there, and that is normal.".into());
                }
            }
            let last = format!("Computer\\{}\\{}", root_name(h), rest);
            win::reg_set("HKCU", r"Software\Microsoft\Windows\CurrentVersion\Applets\Regedit", "LastKey", win::SZ, &Value::from(last));
            shell("regedit.exe", Some("/m"), false)
        }
        other => Err(format!("unknown command kind {other}")),
    }
}
