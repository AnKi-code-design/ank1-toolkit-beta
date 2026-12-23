//! The user's ank1toolkit.net account, needed before Pinwheel AI is used. The paid editions already signed in to
//! activate the PC; the free Beta signs in here, with the same "approve this code in your browser" step, but without
//! naming a PC, so no licence is involved.
use crate::posts::{agent, SITE};
use crate::win;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::sync::Mutex;

static PENDING: Lazy<Mutex<Option<(String, String)>>> = Lazy::new(|| Mutex::new(None));

fn file() -> String {
    format!(r"{}\account.json", win::local_data())
}

/// The signed-in email, if any.
pub fn email() -> Option<String> {
    #[cfg(feature = "license")]
    if let Some(e) = crate::license::email() {
        return Some(e);
    }
    let v: Value = serde_json::from_str(&std::fs::read_to_string(file()).ok()?).ok()?;
    v["email"].as_str().filter(|e| e.contains('@')).map(String::from)
}

fn post(path: &str, body: Value) -> Option<Value> {
    let r = agent().post(&format!("{SITE}{path}")).set("content-type", "application/json").send_string(&body.to_string()).ok()?;
    serde_json::from_str(&r.into_string().ok()?).ok()
}

/// Starts a sign-in and opens the approval page in the browser. The page shows the returned code.
pub fn signin() -> Value {
    let name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
    let Some(v) = post("/api/cli/start", json!({ "deviceName": name, "app": true })) else {
        return json!({ "ok": false, "error": "No connection to ank1toolkit.net. Try again in a moment." });
    };
    let (Some(code), Some(secret), Some(url)) = (v["code"].as_str(), v["secret"].as_str(), v["url"].as_str()) else {
        return json!({ "ok": false, "error": "The website did not answer." });
    };
    *PENDING.lock().unwrap() = Some((code.into(), secret.into()));
    win::open_url(url);
    json!({ "ok": true, "code": code })
}

/// One look at the sign-in: saves the account once it is approved.
pub fn poll() -> Value {
    let Some((code, secret)) = PENDING.lock().unwrap().clone() else { return json!({ "status": "none" }) };
    let Some(v) = post("/api/cli/poll", json!({ "code": code, "secret": secret })) else { return json!({ "status": "pending" }) };
    let status = v["status"].as_str().unwrap_or("pending").to_string();
    if status == "approved" {
        let _ = std::fs::create_dir_all(win::local_data());
        let _ = std::fs::write(file(), json!({ "email": v["email"] }).to_string());
    }
    if status != "pending" {
        *PENDING.lock().unwrap() = None;
    }
    json!({ "status": status })
}
