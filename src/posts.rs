//! "From Ank1": new commands and tweaks the owner posts, each with its script. A post is only accepted when it carries
//! the owner's signature (checked here, not just on the website), the page only ever names a post by its id, and the
//! script that runs is the one that was checked and shown.
use crate::win;
use base64::Engine as _;
use ed25519_dalek::{Signature, VerifyingKey};
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::sync::Mutex;

pub const SITE: &str = "https://ank1toolkit.net";
/// The plan this build is for; the edition generator changes it for the Toolkit and the Beta.
pub const PLAN: &str = "beta";
const PUBLIC_KEY: &str = "0a26b06ff71521a52f7719f92597001bb2d3665ec3c8acad0d0e0a3776774adf";

static CACHE: Lazy<Mutex<HashMap<String, Value>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn agent() -> ureq::Agent {
    let tls = native_tls::TlsConnector::new().expect("tls");
    ureq::AgentBuilder::new().tls_connector(std::sync::Arc::new(tls)).user_agent("Ank1Toolkit").timeout(std::time::Duration::from_secs(15)).build()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()).collect()
}

/// The post inside a {payload, sig} row, only if the owner signed exactly that text.
pub fn open(row: &Value) -> Option<Value> {
    let payload = row.get("payload")?.as_str()?;
    let sig = base64::engine::general_purpose::STANDARD.decode(row.get("sig")?.as_str()?).ok()?;
    let key: [u8; 32] = unhex(PUBLIC_KEY).try_into().ok()?;
    VerifyingKey::from_bytes(&key).ok()?.verify_strict(payload.as_bytes(), &Signature::from_slice(&sig).ok()?).ok()?;
    let p: Value = serde_json::from_str(payload).ok()?;
    (p["op"] == "publish" && p["id"].is_string()).then_some(p)
}

#[cfg(feature = "license")]
fn my_plan() -> &'static str {
    if crate::license::free() {
        "beta"
    } else {
        PLAN
    }
}
#[cfg(not(feature = "license"))]
fn my_plan() -> &'static str {
    "beta"
}

/// A Pro copy also shows what is posted for the Toolkit and the Beta; a Toolkit copy also what is for the Beta.
fn for_me(post: &Value, plan: &str) -> bool {
    post["plans"].as_array().map(|a| a.iter().any(|p| p == plan || p == "beta")).unwrap_or(false)
}

fn fetch() -> Result<Value, String> {
    let answer = |r: Result<ureq::Response, ureq::Error>| -> Result<Value, String> {
        match r {
            Ok(r) => serde_json::from_str(&r.into_string().map_err(|e| e.to_string())?).map_err(|_| "The website sent something unexpected.".into()),
            Err(ureq::Error::Status(c, _)) => Err(format!("The website answered {c}.")),
            Err(_) => Err("No connection to ank1toolkit.net.".into()),
        }
    };
    #[cfg(feature = "license")]
    if my_plan() != "beta" {
        let body = json!({ "token": crate::license::token(), "device": crate::license::device_id() });
        return answer(agent().post(&format!("{SITE}/api/posts/mine")).set("content-type", "application/json").send_string(&body.to_string()));
    }
    answer(agent().get(&format!("{SITE}/api/posts")).call())
}

pub fn list() -> Value {
    let rows = match fetch() {
        Ok(v) => v,
        Err(e) => return json!({ "error": e }),
    };
    let plan = my_plan();
    let posts: Vec<Value> = rows["posts"].as_array().into_iter().flatten().filter_map(open).filter(|p| for_me(p, plan)).collect();
    let mut cache = CACHE.lock().unwrap();
    cache.clear();
    for p in &posts {
        cache.insert(p["id"].as_str().unwrap_or("").to_string(), p.clone());
    }
    json!({ "posts": posts })
}

/// Runs a checked post's script (or its undo script). The page sends only the id.
pub fn apply(id: &str, undo: bool) -> Value {
    if !win::is_admin() {
        return json!({ "ok": false, "error": "Run the toolkit as administrator first." });
    }
    let Some(post) = CACHE.lock().unwrap().get(id).cloned() else {
        return json!({ "ok": false, "error": "Refresh the page and try again." });
    };
    let script = &post[if undo { "undo" } else { "script" }];
    let (Some(name), Some(text)) = (script["name"].as_str(), script["text"].as_str()) else {
        return json!({ "ok": false, "error": "This post has no such script." });
    };
    match run(name, text) {
        Ok((code, out)) => json!({ "ok": code == 0, "code": code, "output": win::cut(&out, 6000), "error": if code == 0 { String::new() } else { format!("The script ended with code {code}.") } }),
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

fn run(name: &str, text: &str) -> Result<(i32, String), String> {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if !["ps1", "cmd", "bat", "reg"].contains(&ext.as_str()) {
        return Err("Only .ps1, .cmd, .bat and .reg files can run.".into());
    }
    // Windows\Temp: ordinary programs can neither list it nor change a file an administrator made there
    let root = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let file = format!(r"{root}\Temp\ank1-post-{}-{stamp}.{ext}", std::process::id());
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&file).map_err(|e| e.to_string())?;
    let bom: &[u8] = if ext == "ps1" { b"\xEF\xBB\xBF" } else { b"" }; // so Windows PowerShell reads it as UTF-8
    let body = if ext == "ps1" { text.to_string() } else { text.replace("\r\n", "\n").replace('\n', "\r\n") };
    f.write_all(bom).and_then(|_| f.write_all(body.as_bytes())).map_err(|e| e.to_string())?;
    drop(f);
    let (code, out, err) = match ext.as_str() {
        "ps1" => win::exec3("powershell.exe", &format!("-NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"{file}\"")),
        "reg" => win::exec3("reg.exe", &format!("import \"{file}\"")),
        _ => win::exec3("cmd.exe", &format!("/d /c \"\"{file}\" <nul\"")),
    };
    let _ = std::fs::remove_file(&file);
    Ok((code, format!("{out}\n{err}").trim().to_string()))
}
