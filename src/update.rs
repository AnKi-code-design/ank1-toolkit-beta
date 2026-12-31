//! The Update button: finds a newer version of this edition, and when the user presses it, downloads it, checks its
//! SHA-256, puts it where this program is and starts it. Nothing is installed by itself.
use crate::posts::{agent, SITE};
use crate::win;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The edition this build is; the edition generator changes it for the Toolkit and the Beta.
const EDITION: &str = "beta";

pub(crate) fn sha(p: &Path) -> Option<String> {
    Some(Sha256::digest(std::fs::read(p).ok()?).iter().map(|b| format!("{b:02x}")).collect())
}

fn newer(theirs: &str, mine: &str) -> bool {
    let n = |v: &str| v.trim_start_matches('v').split('.').map(|x| x.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    n(theirs) > n(mine)
}

fn released() -> Result<Value, String> {
    let mut body = json!({ "edition": EDITION });
    #[cfg(feature = "license")]
    {
        if crate::license::free() {
            return Err(String::new()); // --free runs the paid program as the Beta: nothing to swap it for
        }
        body["token"] = json!(crate::license::token());
        body["device"] = json!(crate::license::device_id());
    }
    let r = agent().post(&format!("{SITE}/api/app/latest")).set("content-type", "application/json").send_string(&body.to_string()).map_err(|_| "No answer from ank1toolkit.net.".to_string())?;
    serde_json::from_str(&r.into_string().map_err(|e| e.to_string())?).map_err(|_| "The website sent something unexpected.".into())
}

/// Right after an update the old version is still closing. It holds the licence and the browser folder, so the new one
/// waits until it is gone: its file (.old) can be deleted then. Runs before the window is made, and also helps when the
/// update was started by an older version that knows nothing of this.
pub fn settle() {
    let Ok(me) = std::env::current_exe() else { return };
    let old = me.with_extension("old");
    let just_now = std::fs::metadata(&me).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() < 180);
    if !just_now {
        return;
    }
    for _ in 0..60 {
        if !old.exists() || std::fs::remove_file(&old).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

pub fn check() -> Value {
    // what an earlier update left behind
    if let Ok(me) = std::env::current_exe() {
        let _ = std::fs::remove_file(me.with_extension("old"));
    }
    match released() {
        Ok(v) => {
            let version = v["version"].as_str().unwrap_or("").to_string();
            json!({ "available": newer(&version, env!("CARGO_PKG_VERSION")), "version": version.trim_start_matches('v') })
        }
        Err(e) => json!({ "available": false, "error": e }),
    }
}

pub(crate) fn download(url: &str, to: &Path) -> Result<(), String> {
    let host = url.strip_prefix("https://").and_then(|r| r.split('/').next()).unwrap_or("");
    if !(host == "github.com" || host.ends_with(".githubusercontent.com")) {
        return Err("The download link is not from GitHub.".into());
    }
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    let web = ureq::AgentBuilder::new().tls_connector(std::sync::Arc::new(tls)).user_agent("Ank1Toolkit").timeout(std::time::Duration::from_secs(180)).build();
    let mut data = Vec::new();
    web.get(url).call().map_err(|_| "The download failed. Check the internet and try again.".to_string())?.into_reader().take(60_000_000).read_to_end(&mut data).map_err(|e| e.to_string())?;
    std::fs::write(to, data).map_err(|e| format!("Could not save the download: {e}"))
}

/// Puts the new program where this one is and starts it. The page closes this one afterwards.
pub fn apply() -> Value {
    let fail = |m: String| json!({ "ok": false, "error": m });
    let Ok(me) = std::env::current_exe() else { return fail("Could not find this program.".into()) };
    let (new, old) = (me.with_extension("new"), me.with_extension("old"));
    let got = released().and_then(|v| {
        let want = v["sha256"].as_str().unwrap_or("").to_ascii_lowercase();
        if want.len() != 64 || !newer(v["version"].as_str().unwrap_or(""), env!("CARGO_PKG_VERSION")) {
            return Err(v["error"].as_str().unwrap_or("There is no newer version.").to_string());
        }
        download(v["url"].as_str().unwrap_or(""), &new)?;
        if sha(&new).as_deref() != Some(want.as_str()) {
            return Err("The download did not match its fingerprint, so it was not installed.".into());
        }
        Ok(())
    });
    if let Err(e) = got {
        let _ = std::fs::remove_file(&new);
        return fail(e);
    }
    // a running program can be renamed, not overwritten
    let _ = std::fs::remove_file(&old);
    if let Err(e) = std::fs::rename(&me, &old) {
        return fail(format!("Could not move the old version aside: {e}"));
    }
    if let Err(e) = std::fs::rename(&new, &me) {
        let _ = std::fs::rename(&old, &me);
        return fail(format!("Could not put the new version in place: {e}"));
    }
    let mut run = std::process::Command::new(&me);
    if !win::is_admin() {
        run.arg("--no-elevate");
    }
    match run.spawn() {
        Ok(_) => json!({ "ok": true }),
        Err(e) => fail(format!("Updated, but it did not start by itself: {e}. Open it again.")),
    }
}
