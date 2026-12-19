// Embeds the application manifest, the icon and version metadata into the exe.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_manifest_file("app.manifest");
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Ank1 Toolkit Beta");
        res.set("FileDescription", "Ank1 Toolkit Beta");
        res.set("CompanyName", "AnKi-code-design");
        res.set("LegalCopyright", "AnKi-code-design");
        res.set("OriginalFilename", "Ank1 Toolkit Beta.exe");
        res.set("InternalName", "Ank1 Toolkit Beta");
        if let Err(e) = res.compile() {
            eprintln!("resource compile skipped: {e}");
        }
    }
}
