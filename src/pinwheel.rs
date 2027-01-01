//! Pinwheel AI: a personal AI assistant for Windows, set up and started from the toolkit's Pinwheel AI page.
//!
//! Pinwheel itself is a Node.js app (server.js + a window in Chrome or Edge). Its program files are packed into this
//! exe (pinwheel/files.rs, made by `cargo tasks pinwheel`), so it is updated together with the toolkit. Setup installs
//! what it needs: Node.js and uv with winget, then free-claude-code with uv (the local server on port 8082 that talks
//! to the free NVIDIA models). The user pastes their own free NVIDIA key on that server's settings page.
//!
//! It starts in "asks first" mode. Full access (Pinwheel's full-access.txt: never asks) is only switched on by the
//! user on the page, after a warning.
use crate::win;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

include!(concat!(env!("CARGO_MANIFEST_DIR"), "/pinwheel/files.rs"));

/// Marks a folder the toolkit set up. A Pinwheel folder without it was set up by Pinwheel's own setup (it updates
/// itself from GitHub), so the toolkit starts it but never replaces its files.
const MARK: &str = "ank1-toolkit.txt";
const PORT: u16 = 8765;
const MODEL_PORT: u16 = 8082;
const NODE: &str = r"C:\Program Files\nodejs\node.exe";
const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Default)]
struct Job {
    busy: bool,
    step: String,
    error: String,
}
static JOB: Lazy<Mutex<Job>> = Lazy::new(|| Mutex::new(Job::default()));

fn home() -> PathBuf {
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default())
}

fn desktop() -> PathBuf {
    let (ok, _, v) = win::reg_get("HKCU", r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders", "Desktop");
    match v.as_str() {
        Some(s) if ok && !s.is_empty() => PathBuf::from(s),
        _ => home().join("Desktop"),
    }
}

/// Where Pinwheel lives. His own setup installs him in %LOCALAPPDATA%\Programs\Pinwheel AI: when he is there, that is
/// the one to start (never a second copy, which would fight over his port). Otherwise the toolkit's own folder,
/// "Pinwheel AI Code" on the desktop, so chats and the projects he writes are easy to find.
fn dir() -> PathBuf {
    let installed = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join(r"Programs\Pinwheel AI");
    if installed.join("server.js").exists() {
        installed
    } else {
        desktop().join("Pinwheel AI Code")
    }
}

fn model_server() -> PathBuf {
    home().join(r".local\bin\fcc-server.exe")
}

fn has_key() -> bool {
    std::fs::read_to_string(home().join(r".fcc\.env")).map(|t| t.contains("nvapi-")).unwrap_or(false)
}

fn listening(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(250)).is_ok()
}

/// A fingerprint of the packed files (FNV-1a): when a toolkit update changes Pinwheel, Open replaces its files.
fn stamp() -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (name, bytes) in FILES {
        for b in name.bytes().chain(bytes.iter().copied()) {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
    }
    format!("{h:016x}")
}

fn own(d: &Path) -> bool {
    d.join("server.js").exists() && !d.join(MARK).exists()
}

fn current(d: &Path) -> bool {
    std::fs::read_to_string(d.join(MARK)).map(|t| t.trim() == stamp()).unwrap_or(false)
}

/// Writes the program files only. Chats, memory, projects, settings, the token and full-access.txt are never touched.
fn write_files(d: &Path) -> Result<(), String> {
    for (name, bytes) in FILES {
        let p = d.join(name.replace('/', "\\"));
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        put(&p, bytes).map_err(|e| format!("{name}: {e}"))?;
    }
    // updates come with the toolkit; a settings file that is already there is the user's and stays as it is
    // no looking for updates on GitHub (they come with the toolkit), and he does not add himself to the programs that
    // start with Windows; both can be switched on in his Settings
    let set = d.join("settings.json");
    let mut now = match std::fs::read_to_string(&set) {
        Ok(t) => serde_json::from_str::<Value>(&t).ok(),
        Err(_) => Some(json!({ "autoUpdate": false })),
    };
    if let Some(o) = now.as_mut().and_then(Value::as_object_mut) {
        if o.insert("startSet".into(), json!(true)) != Some(json!(true)) {
            std::fs::write(&set, now.unwrap().to_string()).map_err(|e| e.to_string())?;
        }
    }
    std::fs::write(d.join(MARK), stamp()).map_err(|e| e.to_string())
}

/// Writes one program file, only when it is different. A program that runs (Pinwheel.exe) can't be overwritten but can be
/// renamed: the old one steps aside and is deleted the next time.
fn put(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let old = PathBuf::from(format!("{}.old", p.display()));
    let _ = std::fs::remove_file(&old);
    if std::fs::read(p).is_ok_and(|now| now == bytes) {
        return Ok(());
    }
    std::fs::write(p, bytes).or_else(|_| {
        std::fs::rename(p, &old)?;
        std::fs::write(p, bytes)
    })
}

/// Brings an installed copy up to date. He is asked to quit first: he watches his own files and puts back what changes.
fn renew(d: &Path) -> Result<(), String> {
    stop(d);
    write_files(d).map_err(|e| format!("Could not update Pinwheel AI: {e}"))
}

fn shortcuts(d: &Path) {
    let script = format!(
        "$d = {}; $s = New-Object -ComObject WScript.Shell
         foreach ($f in [Environment]::GetFolderPath('Desktop'), [Environment]::GetFolderPath('Programs')) {{
           $l = $s.CreateShortcut((Join-Path $f 'Pinwheel AI.lnk'))
           $l.TargetPath = \"$env:SystemRoot\\System32\\wscript.exe\"; $l.Arguments = '\"' + (Join-Path $d 'Start Pinwheel AI.vbs') + '\"'
           $l.WorkingDirectory = $d; $l.IconLocation = (Join-Path $d 'pinwheel.ico') + ',0'; $l.Save() }}",
        win::q(&d.to_string_lossy())
    );
    let _ = win::ps(&script);
}

/// Everything the page shows.
pub fn status() -> Value {
    let d = dir();
    let j = JOB.lock().unwrap();
    json!({
        "dir": d.to_string_lossy(), "installed": d.join("server.js").exists(), "own": own(&d), "current": current(&d),
        "node": Path::new(NODE).exists(), "server": model_server().exists(), "key": has_key(),
        "running": listening(PORT), "full": d.join("full-access.txt").exists(),
        "busy": j.busy, "step": j.step, "error": j.error, "files": FILES.len(),
    })
}

fn set_step(s: &str) {
    JOB.lock().unwrap().step = s.to_string();
}

/// Runs one install step in PowerShell; its last output line is the error when it fails.
fn ps_step(script: &str) -> Result<(), String> {
    let (code, out, err) = win::ps3(script);
    if code == 0 {
        return Ok(());
    }
    let last = out.lines().chain(err.lines()).map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").to_string();
    Err(if last.is_empty() { "The step failed.".into() } else { win::cut(&last, 300) })
}

const WINGET: &str = "--accept-package-agreements --accept-source-agreements --disable-interactivity --silent";

fn install() -> Result<(), String> {
    let need_tools = !Path::new(NODE).exists() || !model_server().exists();
    if need_tools && win::run("where.exe winget").0 != 0 {
        return Err("winget is missing. Install \"App Installer\" from the Microsoft Store, then press Set up again.".into());
    }
    if !Path::new(NODE).exists() {
        set_step("Installing Node.js (runs Pinwheel AI)...");
        ps_step(&format!(
            "winget install --id OpenJS.NodeJS.LTS -e --source winget {WINGET} | Out-Null
             if (-not (Test-Path '{NODE}')) {{ 'Node.js was not installed. Restart the PC and try again.'; exit 1 }}"
        ))?;
    }
    if !model_server().exists() {
        set_step("Installing the model server (connects Pinwheel AI to the free NVIDIA models)... this takes a few minutes");
        ps_step(&format!(
            "function Find-Uv {{
               $env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')
               $c = Get-Command uv.exe -ErrorAction SilentlyContinue; if ($c) {{ return $c.Source }}
               $f = Get-ChildItem \"$env:LOCALAPPDATA\\Microsoft\\WinGet\\Packages\\astral-sh.uv_*\" -Recurse -Filter uv.exe -ErrorAction SilentlyContinue | Select-Object -First 1
               if ($f) {{ return $f.FullName }} }}
             $uv = Find-Uv
             if (-not $uv) {{ winget install --id astral-sh.uv -e --source winget {WINGET} | Out-Null; $uv = Find-Uv }}
             if (-not $uv) {{ 'uv was not installed. Restart the PC and try again.'; exit 1 }}
             & $uv tool install --python 3.14.10 free-claude-code==6.20.1 *> $null
             if (-not (Test-Path (Join-Path $env:USERPROFILE '.local\\bin\\fcc-server.exe'))) {{ 'The model server was not installed. Check the internet connection and try again.'; exit 1 }}"
        ))?;
    }
    let d = dir();
    if !own(&d) {
        set_step("Putting Pinwheel AI on the desktop...");
        renew(&d)?;
        shortcuts(&d);
    }
    Ok(())
}

/// Starts setup in the background; the page polls status() for the step and the result.
pub fn setup() -> Value {
    if !win::is_admin() {
        return json!({ "ok": false, "error": "Run the toolkit as administrator to set up Pinwheel AI." });
    }
    {
        let mut j = JOB.lock().unwrap();
        if j.busy {
            return json!({ "ok": true });
        }
        *j = Job { busy: true, step: "Starting...".into(), error: String::new() };
    }
    std::thread::spawn(|| {
        let r = install();
        let mut j = JOB.lock().unwrap();
        j.busy = false;
        j.step.clear();
        j.error = r.err().unwrap_or_default();
    });
    json!({ "ok": true })
}

/// Gets Pinwheel ready for the toolkit's side panel: model server and assistant running, without opening a browser.
/// `need` says what the page has to ask for first.
pub fn panel() -> Value {
    if crate::account::email().is_none() {
        return json!({ "ok": false, "need": "signin" });
    }
    let d = dir();
    if !d.join("server.js").exists() || !Path::new(NODE).exists() || !model_server().exists() {
        return json!({ "ok": false, "need": "setup" });
    }
    if !has_key() {
        return json!({ "ok": false, "need": "key" });
    }
    if !own(&d) && !current(&d) {
        if let Err(e) = renew(&d) {
            return json!({ "ok": false, "error": e });
        }
    }
    if !listening(MODEL_PORT) {
        // through Explorer, so the model server runs as the normal user (as Pinwheel's own start script does)
        shell_open(&d.join("Start model server.vbs").to_string_lossy());
        wait_for(MODEL_PORT, 60);
    }
    // Pinwheel's own check: 0 = nothing there, 3 = this version is running, 4 = something else has the port.
    // The panel's address carries his token, so it is only ever opened on a server that passed this.
    let check = format!("-NoProfile -ExecutionPolicy Bypass -File \"{}\"", d.join("running.ps1").display());
    match win::exec("powershell.exe", &check).0 {
        3 => {}
        0 => {
            if let Err(e) = start_server(&d) {
                return json!({ "ok": false, "error": format!("Pinwheel AI did not start: {e}") });
            }
            wait_for(PORT, 20);
        }
        _ => return json!({ "ok": false, "error": "Another program is using Pinwheel AI's port (8765). Close it or restart the PC." }),
    }
    if panel_url().is_none() || !listening(PORT) {
        return json!({ "ok": false, "error": "Pinwheel AI did not start. Press Open Pinwheel AI on its page to see why." });
    }
    json!({ "ok": true })
}

/// The side panel's address. Only window.rs uses it: the page never chooses what the panel loads.
pub fn panel_url() -> Option<String> {
    let t = std::fs::read_to_string(dir().join("token.txt")).ok()?;
    let t = t.trim();
    (!t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then(|| format!("{PANEL_ORIGIN}#{t}"))
}

pub const PANEL_ORIGIN: &str = "http://127.0.0.1:8765/";

fn wait_for(port: u16, seconds: u32) {
    for _ in 0..seconds * 4 {
        if listening(port) {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Starts the assistant as the signed-in user, never as administrator. The toolkit itself runs elevated and a direct
/// child would inherit that, so Explorer runs a small script that starts Node with no window.
fn start_server(d: &Path) -> Result<(), String> {
    let data = win::local_data();
    std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    let script = format!("{data}\\start-pinwheel.vbs");
    // a Windows path cannot hold a quote, so it goes into the VBScript strings as it is
    let text = format!(
        "CreateObject(\"WScript.Shell\").Run \"\"\"{NODE}\"\" \"\"{}\"\" --no-browser\", 0, False\r\n",
        d.join("server.js").display()
    );
    // UTF-16 with a byte order mark: a user name outside the ANSI code page still works
    let bytes: Vec<u8> = std::iter::once(0xFEFF).chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    std::fs::write(&script, bytes).map_err(|e| e.to_string())?;
    shell_open(&script);
    Ok(())
}

/// Opens a local page or a file as the signed-in user (not as administrator), through Explorer.
pub fn shell_open(target: &str) {
    let explorer = format!(r"{}\explorer.exe", std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()));
    let _ = std::process::Command::new(explorer).arg(target).spawn();
}

/// Starts the model server if needed and opens its settings page, where the user pastes the free NVIDIA key.
pub fn key_page() -> Value {
    let exe = model_server();
    if !exe.exists() {
        return json!({ "ok": false, "error": "Set up Pinwheel AI first." });
    }
    if !listening(MODEL_PORT) {
        // as the normal user, like the panel does
        let script = dir().join("Start model server.vbs");
        if script.exists() {
            shell_open(&script.to_string_lossy());
        } else if let Err(e) = std::process::Command::new(&exe).creation_flags(NO_WINDOW).spawn() {
            return json!({ "ok": false, "error": format!("The model server did not start: {e}") });
        }
        for _ in 0..240 {
            if listening(MODEL_PORT) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    if !listening(MODEL_PORT) {
        return json!({ "ok": false, "error": "The model server did not start. Restart the PC and try again." });
    }
    win::open_url(&format!("http://127.0.0.1:{MODEL_PORT}/admin"));
    json!({ "ok": true })
}

/// Opens Pinwheel AI the way its desktop shortcut does: the start script runs it as the normal user and opens its
/// window. It asks for admin rights only for a single command that needs them.
pub fn open() -> Value {
    if crate::account::email().is_none() {
        return json!({ "ok": false, "error": "Sign in first, in the Pinwheel panel on the right." });
    }
    let d = dir();
    if !d.join("server.js").exists() || !Path::new(NODE).exists() || !model_server().exists() {
        return json!({ "ok": false, "error": "Set up Pinwheel AI first." });
    }
    // a newer Pinwheel came with a toolkit update: the start script closes the old one, then starts the new one
    if !own(&d) && !current(&d) {
        if let Err(e) = renew(&d) {
            return json!({ "ok": false, "error": e });
        }
    }
    shell_open(&d.join("Start Pinwheel AI.vbs").to_string_lossy());
    json!({ "ok": true })
}

/// Asks a running Pinwheel to quit (its own /api/quit, with its token) and waits until it has.
fn stop(d: &Path) {
    if !listening(PORT) {
        return;
    }
    let _ = win::ps(&format!(
        "$t = [IO.File]::ReadAllText((Join-Path {} 'token.txt')).Trim()
         Invoke-WebRequest 'http://127.0.0.1:{PORT}/api/quit' -Method Post -Headers @{{ 'x-token' = $t }} -Body '{{}}' -UseBasicParsing -TimeoutSec 5 | Out-Null",
        win::q(&d.to_string_lossy())
    ));
    for _ in 0..90 {
        if !listening(PORT) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Full access on (Pinwheel never asks) or off (asks first). A running Pinwheel is restarted so it takes effect.
pub fn set_full(on: bool) -> Value {
    if !win::is_admin() {
        return json!({ "ok": false, "error": "Run the toolkit as administrator first." });
    }
    let d = dir();
    if !d.join("server.js").exists() {
        return json!({ "ok": false, "error": "Set up Pinwheel AI first." });
    }
    let f = d.join("full-access.txt");
    let r = if on {
        std::fs::write(
            &f,
            "The owner of this PC switched on full access in Ank1 Toolkit: Pinwheel AI never asks for permission. Switch it off on the toolkit's Pinwheel AI page, or delete this file and restart him.",
        )
    } else if f.exists() {
        std::fs::remove_file(&f)
    } else {
        Ok(())
    };
    if let Err(e) = r {
        return json!({ "ok": false, "error": e.to_string() });
    }
    let was = listening(PORT);
    if was {
        stop(&d);
        shell_open(&d.join("Start Pinwheel AI.vbs").to_string_lossy());
    }
    json!({ "ok": true, "restarted": was })
}

pub fn folder() -> Value {
    let d = dir();
    if d.exists() {
        shell_open(&d.to_string_lossy());
    }
    Value::Bool(d.exists())
}

/// Moves the folder the toolkit set up to the Recycle Bin (chats included) and removes the shortcuts.
/// Node.js, the model server and the key stay: other apps may use them.
pub fn remove() -> Value {
    if !win::is_admin() {
        return json!({ "ok": false, "error": "Run the toolkit as administrator first." });
    }
    let d = dir();
    if own(&d) {
        return json!({ "ok": false, "error": "This Pinwheel AI was set up by its own setup, so the toolkit leaves it alone." });
    }
    stop(&d);
    let (code, out) = win::ps(&format!(
        "foreach ($f in [Environment]::GetFolderPath('Desktop'), [Environment]::GetFolderPath('Programs')) {{ Remove-Item -LiteralPath (Join-Path $f 'Pinwheel AI.lnk') -ErrorAction SilentlyContinue }}
         $d = {}; if (Test-Path -LiteralPath $d) {{ Add-Type -AssemblyName Microsoft.VisualBasic
           [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory($d, 'OnlyErrorDialogs', 'SendToRecycleBin') }}",
        win::q(&d.to_string_lossy())
    ));
    if code != 0 || d.exists() {
        return json!({ "ok": false, "error": if out.is_empty() { "Could not remove the folder. Is a file in it open?".to_string() } else { win::cut(&out, 300) } });
    }
    json!({ "ok": true })
}
