//! "Running now" on the System page: a live list of the programs running on this PC, like Task Manager's
//! Processes tab: CPU and memory per program, the PC's total CPU and memory, and End task.
//! Everything is read with plain Windows calls (Toolhelp snapshot, process times, memory counters); nothing leaves the PC.
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::{GetSystemInfo, GetSystemTimeAsFileTime, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO};
use windows::Win32::System::Threading::{
    GetProcessHandleCount, GetProcessTimes, GetSystemTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};

/// Programs Windows needs to keep running: End task is refused for these.
const CRITICAL: &[&str] = &[
    "system", "registry", "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe", "lsaiso.exe",
    "svchost.exe", "fontdrvhost.exe", "dwm.exe", "memory compression", "secure system", "system idle process", "sihost.exe",
];

struct Prev {
    wall: u64,
    sys: (u64, u64, u64), // idle, kernel, user
    cpu: HashMap<u32, u64>,
}
static PREV: Lazy<Mutex<Option<Prev>>> = Lazy::new(|| Mutex::new(None));
/// exe path -> (description, company), read once per program from its version information
static INFO: Lazy<Mutex<HashMap<String, (String, String)>>> = Lazy::new(|| Mutex::new(HashMap::new()));

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

fn cores() -> u64 {
    let mut si = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut si) };
    (si.dwNumberOfProcessors as u64).max(1)
}

#[link(name = "version")]
extern "system" {
    fn GetFileVersionInfoSizeW(f: *const u16, h: *mut u32) -> u32;
    fn GetFileVersionInfoW(f: *const u16, h: u32, len: u32, buf: *mut c_void) -> i32;
    fn VerQueryValueW(buf: *const c_void, sub: *const u16, out: *mut *mut c_void, len: *mut u32) -> i32;
}

fn w0(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// FileDescription and CompanyName from the exe's version information (what Task Manager shows as the name).
fn version_info(path: &str) -> (String, String) {
    if let Some(v) = INFO.lock().unwrap().get(path) {
        return v.clone();
    }
    let mut out = (String::new(), String::new());
    unsafe {
        let wp = w0(path);
        let n = GetFileVersionInfoSizeW(wp.as_ptr(), std::ptr::null_mut());
        if n > 0 {
            let mut buf = vec![0u8; n as usize];
            if GetFileVersionInfoW(wp.as_ptr(), 0, n, buf.as_mut_ptr() as *mut c_void) != 0 {
                let mut langs: Vec<String> = vec![];
                let mut p: *mut c_void = std::ptr::null_mut();
                let mut len = 0u32;
                let tr = w0(r"\VarFileInfo\Translation");
                if VerQueryValueW(buf.as_ptr() as *const c_void, tr.as_ptr(), &mut p, &mut len) != 0 && len >= 4 {
                    langs.push(format!("{:04x}{:04x}", *(p as *const u16), *((p as *const u16).add(1))));
                }
                let get = |key: &str| -> String {
                    for lang in langs.iter().map(String::as_str).chain(["040904b0", "040904e4", "000004b0"]) {
                        let sub = w0(&format!(r"\StringFileInfo\{lang}\{key}"));
                        let mut vp: *mut c_void = std::ptr::null_mut();
                        let mut vl = 0u32;
                        if VerQueryValueW(buf.as_ptr() as *const c_void, sub.as_ptr(), &mut vp, &mut vl) != 0 && vl > 0 {
                            let s = std::slice::from_raw_parts(vp as *const u16, vl as usize);
                            let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                            return String::from_utf16_lossy(&s[..end]).trim().to_string();
                        }
                    }
                    String::new()
                };
                out = (get("FileDescription"), get("CompanyName"));
            }
        }
    }
    INFO.lock().unwrap().insert(path.to_string(), out.clone());
    out
}

fn image_path(h: HANDLE) -> String {
    let mut buf = [0u16; 1024];
    let mut n = buf.len() as u32;
    unsafe {
        if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok() {
            return String::from_utf16_lossy(&buf[..n as usize]);
        }
    }
    String::new()
}

/// One snapshot: the PC's CPU and memory use, and every running program with its CPU % since the last call.
pub fn list() -> Value {
    let ncpu = cores();
    let wall = ft(unsafe { GetSystemTimeAsFileTime() });
    let (mut idle, mut kern, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe {
        let _ = GetSystemTimes(Some(&mut idle), Some(&mut kern), Some(&mut user));
    }
    let sys = (ft(idle), ft(kern), ft(user));
    let mut prev = PREV.lock().unwrap();
    let total_cpu = match prev.as_ref() {
        Some(p) => {
            let (di, dk, du) = (sys.0.saturating_sub(p.sys.0), sys.1.saturating_sub(p.sys.1), sys.2.saturating_sub(p.sys.2));
            let all = dk + du; // kernel time includes idle time
            if all > 0 { (all.saturating_sub(di)) as f64 * 100.0 / all as f64 } else { 0.0 }
        }
        None => 0.0,
    };
    let dt = prev.as_ref().map(|p| wall.saturating_sub(p.wall)).unwrap_or(0);
    let mut cpu_now: HashMap<u32, u64> = HashMap::new();
    let mut procs = vec![];
    let (mut threads_total, mut handles_total) = (0u64, 0u64);
    let me = std::process::id();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(snap, &mut e).is_ok();
            while ok {
                let pid = e.th32ProcessID;
                let end = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                let name = String::from_utf16_lossy(&e.szExeFile[..end]);
                let threads = e.cntThreads as u64;
                threads_total += threads;
                let (mut mem, mut cpu, mut path, mut handles) = (0u64, 0.0f64, String::new(), 0u32);
                if pid != 0 {
                    if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                        let (mut c, mut x, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
                        if GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u).is_ok() {
                            let t = ft(k) + ft(u);
                            cpu_now.insert(pid, t);
                            if let (Some(p), true) = (prev.as_ref(), dt > 0) {
                                if let Some(&before) = p.cpu.get(&pid) {
                                    cpu = t.saturating_sub(before) as f64 * 100.0 / (dt * ncpu) as f64;
                                }
                            }
                        }
                        let mut pmc = PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
                        if K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb).as_bool() {
                            mem = pmc.WorkingSetSize as u64;
                        }
                        let _ = GetProcessHandleCount(h, &mut handles);
                        handles_total += handles as u64;
                        path = image_path(h);
                        let _ = CloseHandle(h);
                    }
                }
                let (desc, company) = if path.is_empty() { (String::new(), String::new()) } else { version_info(&path) };
                let lname = name.to_lowercase();
                let display = if pid == 0 { "System Idle Process".to_string() } else if desc.is_empty() { name.trim_end_matches(".exe").to_string() } else { desc.clone() };
                procs.push(json!({
                    "pid": pid, "ppid": e.th32ParentProcessID, "name": name, "title": display, "company": company, "path": path,
                    "cpu": (cpu.min(100.0) * 10.0).round() / 10.0, "mem": mem, "threads": threads, "handles": handles,
                    "critical": pid <= 4 || CRITICAL.contains(&lname.as_str()), "self": pid == me,
                }));
                ok = Process32NextW(snap, &mut e).is_ok();
            }
            let _ = CloseHandle(snap);
        }
    }
    let first = prev.is_none();
    *prev = Some(Prev { wall, sys, cpu: cpu_now });
    let mut ms = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        let _ = GlobalMemoryStatusEx(&mut ms);
    }
    json!({
        "first": first, // the first call has no CPU numbers yet (they need two samples)
        "cpu": (total_cpu * 10.0).round() / 10.0,
        "memTotal": ms.ullTotalPhys, "memUsed": ms.ullTotalPhys - ms.ullAvailPhys,
        "count": procs.len(), "threads": threads_total, "handles": handles_total, "cores": ncpu,
        "procs": procs,
    })
}

/// End task for the given process ids. Windows' own critical programs and the toolkit itself are refused.
pub fn end(pids: &[u32]) -> Value {
    let snapshot = list();
    let by_pid: HashMap<u64, &Value> = snapshot["procs"].as_array().map(|a| a.iter().map(|p| (p["pid"].as_u64().unwrap_or(0), p)).collect()).unwrap_or_default();
    let mut ended = 0;
    let mut errors = vec![];
    for &pid in pids {
        let Some(p) = by_pid.get(&(pid as u64)) else { continue };
        let name = p["name"].as_str().unwrap_or("").to_string();
        if p["critical"] == true || p["self"] == true {
            errors.push(format!("{name}: Windows needs it, so it can't be ended here"));
            continue;
        }
        unsafe {
            match OpenProcess(PROCESS_TERMINATE, false, pid) {
                Ok(h) => {
                    if TerminateProcess(h, 1).is_ok() {
                        ended += 1;
                    } else {
                        errors.push(format!("{name}: access denied (run the toolkit as administrator)"));
                    }
                    let _ = CloseHandle(h);
                }
                Err(_) => errors.push(format!("{name}: access denied (run the toolkit as administrator)")),
            }
        }
    }
    json!({ "ok": errors.is_empty(), "ended": ended, "errors": errors })
}

// ------------------------------------------------------------------ program icons
/// exe path -> "data:image/png;base64,..." (empty when the exe has no icon), read once per program
static ICONS: Lazy<Mutex<HashMap<String, String>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// The icons of these programs (their exe's own icon, 32 x 32), as PNG data links the page can show directly.
pub fn icons(paths: &[String]) -> Value {
    let mut out = serde_json::Map::new();
    for p in paths.iter().take(400) {
        let cached = ICONS.lock().unwrap().get(p).cloned();
        let url = cached.unwrap_or_else(|| {
            let u = exe_icon(p).map(|png| format!("data:image/png;base64,{}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, png))).unwrap_or_default();
            ICONS.lock().unwrap().insert(p.clone(), u.clone());
            u
        });
        out.insert(p.clone(), Value::String(url));
    }
    Value::Object(out)
}

/// The exe's first icon as 32 x 32 RGBA pixels, encoded as PNG.
fn exe_icon(path: &str) -> Option<Vec<u8>> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::Shell::ExtractIconExW;
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
    unsafe {
        let wp = w0(path);
        let mut large = HICON::default();
        if ExtractIconExW(PCWSTR(wp.as_ptr()), 0, Some(&mut large), None, 1) == 0 || large.is_invalid() {
            return None;
        }
        let mut ii = ICONINFO::default();
        let ok = GetIconInfo(large, &mut ii).is_ok();
        let mut rgba = None;
        if ok {
            let dc = CreateCompatibleDC(None);
            let mut bm = BITMAP::default();
            GetObjectW(ii.hbmColor, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
            let (w, h) = (bm.bmWidth.max(1), bm.bmHeight.max(1));
            let mut bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
                ..Default::default()
            };
            let mut px = vec![0u8; (w * h * 4) as usize];
            if !ii.hbmColor.is_invalid() && GetDIBits(dc, ii.hbmColor, 0, h as u32, Some(px.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS) > 0 {
                // old icons have no alpha channel: take transparency from the mask instead
                if px.chunks_exact(4).all(|p| p[3] == 0) {
                    let mut mask = vec![0u8; (w * h * 4) as usize];
                    GetDIBits(dc, ii.hbmMask, 0, h as u32, Some(mask.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
                    for (p, m) in px.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
                        p[3] = if m[0] == 0 { 255 } else { 0 };
                    }
                }
                for p in px.chunks_exact_mut(4) {
                    p.swap(0, 2); // BGRA -> RGBA
                }
                rgba = Some((w as u32, h as u32, px));
            }
            let _ = DeleteDC(dc);
            let _ = DeleteObject(ii.hbmColor);
            let _ = DeleteObject(ii.hbmMask);
        }
        let _ = DestroyIcon(large);
        rgba.map(|(w, h, px)| png(w, h, &px))
    }
}

/// A minimal PNG encoder (stored, uncompressed deflate blocks): icons are tiny, so no compression library is needed.
fn png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(data);
        let crc = crc32(&out[start..]);
        out.extend(crc.to_be_bytes());
    }
    let mut raw = Vec::with_capacity((w * h * 4 + h) as usize);
    for row in rgba.chunks_exact((w * 4) as usize) {
        raw.push(0); // filter: none
        raw.extend(row);
    }
    let mut z = vec![0x78, 0x01];
    for (i, block) in raw.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= raw.len();
        z.push(last as u8);
        z.extend((block.len() as u16).to_le_bytes());
        z.extend((!(block.len() as u16)).to_le_bytes());
        z.extend(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = vec![];
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]); // 8-bit RGBA
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}
