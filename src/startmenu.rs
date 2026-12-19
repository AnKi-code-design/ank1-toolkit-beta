//! A Start menu entry for the toolkit, so typing its name in Windows search finds it like any installed app.
//! Created (or pointed at the exe that is running now) at start; it is only a shortcut: nothing is installed.
use windows::core::{Interface, HSTRING};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

/// The Start menu shortcut: %APPDATA%\Microsoft\Windows\Start Menu\Programs\<name>.lnk
fn link_path(name: &str) -> String {
    format!(r"{}\Microsoft\Windows\Start Menu\Programs\{name}.lnk", std::env::var("APPDATA").unwrap_or_default())
}

/// Make sure the Start menu entry exists and starts this exe. Runs on its own thread; any failure is ignored.
pub fn ensure(name: &'static str) {
    std::thread::spawn(move || {
        let Ok(exe) = std::env::current_exe() else { return };
        let exe_s = exe.to_string_lossy().to_string();
        let lnk = link_path(name);
        // remember which exe the entry points at, so it is only written when that changes
        let note = format!(r"{}\startmenu.txt", crate::win::local_data());
        if std::path::Path::new(&lnk).exists() && std::fs::read_to_string(&note).map(|t| t == exe_s).unwrap_or(false) {
            return;
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) else { return };
            let dir = exe.parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
            let _ = link.SetPath(&HSTRING::from(exe_s.as_str()));
            let _ = link.SetWorkingDirectory(&HSTRING::from(dir.as_str()));
            let _ = link.SetDescription(&HSTRING::from("Windows tweaks you can undo"));
            let _ = link.SetIconLocation(&HSTRING::from(exe_s.as_str()), 0);
            let Ok(file) = link.cast::<IPersistFile>() else { return };
            if file.Save(&HSTRING::from(lnk.as_str()), true).is_ok() {
                let _ = std::fs::create_dir_all(crate::win::local_data());
                let _ = std::fs::write(&note, &exe_s);
            }
        }
    });
}
