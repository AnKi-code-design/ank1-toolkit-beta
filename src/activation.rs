//! Windows activation on the System page: shows the status and enters the user's own product key, through Windows'
//! own licensing service (what Settings does).
use crate::json::Jx;
use crate::{json as jx, win};
use serde_json::{json, Value};

pub fn status() -> Value {
    let (_, o, _) = win::ps3(
        "$p=Get-CimInstance SoftwareLicensingProduct -Filter \"ApplicationID='55c92734-d682-4d71-983e-d6ec3f16059f' AND PartialProductKey IS NOT NULL\" | Sort-Object LicenseStatus -Descending | Select-Object -First 1; \
         $c=(Get-CimInstance Win32_OperatingSystem).Caption; ConvertTo-Json -Compress @{os=\"$c\";state=[int]$p.LicenseStatus;key=\"$($p.PartialProductKey)\";about=\"$($p.Description)\";minutes=[long]$p.GracePeriodRemaining}",
    );
    let r = jx::parse(&o);
    if !r.is_object() {
        return json!({ "error": "Windows did not answer." });
    }
    let about = r.s("about").to_uppercase();
    let kind = if about.contains("VOLUME_KMS") { "Company licence (KMS)" } else if about.contains("VOLUME_MAK") { "Company licence (MAK)" } else if about.contains("OEM") { "Came with the PC (OEM)" } else if about.contains("RETAIL") { "Retail or digital licence" } else { "" };
    json!({ "os": r.s("os"), "active": r["state"].as_i64() == Some(1), "key": r.s("key"), "kind": kind, "days": jx::to_long(&r["minutes"]) / 1440, "admin": win::is_admin() })
}

/// Enters a product key and asks Microsoft to activate. The key is checked for its form, is never stored or logged.
pub fn enter(key: &str) -> Value {
    let key = key.trim().to_uppercase();
    let parts: Vec<&str> = key.split('-').collect();
    if parts.len() != 5 || parts.iter().any(|p| p.len() != 5 || !p.bytes().all(|b| b.is_ascii_alphanumeric())) {
        return json!({ "ok": false, "error": "A key looks like XXXXX-XXXXX-XXXXX-XXXXX-XXXXX." });
    }
    if !win::is_admin() {
        return json!({ "ok": false, "error": "Run the toolkit as administrator first." });
    }
    let (_, o) = win::ps(&format!(
        "$ErrorActionPreference='Stop'; try{{ $s=Get-CimInstance SoftwareLicensingService; $null=Invoke-CimMethod $s InstallProductKey -Arguments @{{ProductKey={}}}; $null=Invoke-CimMethod $s RefreshLicenseStatus; \
         $p=Get-CimInstance SoftwareLicensingProduct -Filter \"ApplicationID='55c92734-d682-4d71-983e-d6ec3f16059f' AND PartialProductKey IS NOT NULL\" | Select-Object -First 1; if($p.LicenseStatus -ne 1){{ $null=Invoke-CimMethod $p Activate }}; 'ok' }}catch{{ '{{0:X8}}' -f $_.Exception.HResult }}",
        win::q(&key)
    ));
    if o.ends_with("ok") {
        return json!({ "ok": status()["active"] == true, "error": "Windows took the key, but is not activated yet. Open the activation settings to see why." });
    }
    let why = match win::cut(&o, 8).as_str() {
        "C004F050" | "C004E016" | "80070057" => "Windows says this key is not valid for this edition.".to_string(),
        "C004C008" | "C004C020" => "This key is already used on too many PCs.".into(),
        "C004C003" => "Microsoft has blocked this key.".into(),
        "8007232B" | "C004F074" => "No activation server answered.".into(),
        c => format!("Windows refused it (code {c})."),
    };
    json!({ "ok": false, "error": why })
}

/// Windows' own activation page, with Microsoft's troubleshooter on it.
pub fn settings() -> Value {
    crate::pinwheel::shell_open("ms-settings:activation");
    json!({ "ok": true })
}
